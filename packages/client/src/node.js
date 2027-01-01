import { Buffer } from "node:buffer";
import { spawn } from "node:child_process";
import { PanGlossError } from "./error.js";

/** Maximum UTF-8 byte length of one request line accepted by `pangloss serve` (1 MiB). */
export const MAX_REQUEST_LINE_BYTES = 1_048_576;

/** Default `pangloss.serve` contract schema version. */
export const DEFAULT_SCHEMA_VERSION = 4;

const DEFAULT_READY_TIMEOUT_MS = 60_000;
const DEFAULT_REQUEST_TIMEOUT_MS = 120_000;
const DEFAULT_DISPOSE_GRACE_MS = 5_000;

/**
 * Attaches a strict `0x0A`-byte line framer to a readable stream. Unlike
 * `node:readline`, this never splits on U+2028/U+2029 (which `serde_json`
 * emits unescaped inside JSON strings) and concatenates raw byte chunks before
 * UTF-8 decoding so multi-byte characters split across chunks stay intact.
 *
 * @param {import("node:stream").Readable} stream
 * @param {(line: string) => void} onLine
 * @returns {() => void}
 */
function attachLineReader(stream, onLine) {
  /** @type {Buffer[]} */
  let pending = [];

  /** @param {Buffer} lineBuf */
  function emit(lineBuf) {
    const end = lineBuf.length > 0 && lineBuf[lineBuf.length - 1] === 0x0d
      ? lineBuf.length - 1
      : lineBuf.length;
    onLine(lineBuf.subarray(0, end).toString("utf8"));
  }

  /** @param {Buffer | string} chunk */
  const onData = (chunk) => {
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    let start = 0;
    while (start < buf.length) {
      const nl = buf.indexOf(0x0a, start);
      if (nl === -1) {
        pending.push(buf.subarray(start));
        return;
      }
      const slice = buf.subarray(start, nl);
      if (pending.length === 0) {
        emit(slice);
      } else {
        pending.push(slice);
        const combined = Buffer.concat(pending);
        pending = [];
        emit(combined);
      }
      start = nl + 1;
    }
  };

  const onEnd = () => {
    if (pending.length > 0) {
      const combined = Buffer.concat(pending);
      pending = [];
      emit(combined);
    }
  };

  stream.on("data", onData);
  stream.once("end", onEnd);
  return () => {
    stream.removeListener("data", onData);
    stream.removeListener("end", onEnd);
    pending = [];
  };
}

const CANCEL_ID_PREFIX = "__pangloss_cancel_";
const SHUTDOWN_ID_PREFIX = "__pangloss_shutdown_";

/**
 * Spawns a `pangloss serve` subprocess communicating over stdio JSONL and
 * exposes it as a `PanGlossTransport`.
 *
 * Features:
 * - `ready`/`fatal` startup handshake and `schemaVersion` validation
 * - Serial FIFO dispatch with `interactive` lane ahead of `background`
 * - `AbortSignal` support (drops queued requests with `PanGlossError("cancelled")`
 *   or sends concurrent `op: "cancel"` with a disjoint internal id prefix for in-flight work)
 * - Strict `0x0A`-byte stdout framing (never splits on unescaped U+2028/U+2029)
 * - `onPartial` delivery (verifies `id`/`op`; exceptions caught and logged)
 * - `id: null` error recovery (fails the in-flight request and continues)
 * - `MAX_REQUEST_LINE_BYTES` pre-send guard
 * - Graceful `shutdown` with `SIGKILL` fallback after `disposeGraceMs`
 *
 * @param {import("./node.d.ts").ServeTransportOptions} opts
 * @returns {import("./types.d.ts").PanGlossTransport}
 */
export function createServeTransport(opts) {
  const readyTimeoutMs = opts.readyTimeoutMs ?? DEFAULT_READY_TIMEOUT_MS;
  const requestTimeoutMs = opts.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS;
  const disposeGraceMs = opts.disposeGraceMs ?? DEFAULT_DISPOSE_GRACE_MS;
  const expectedSchemaVersion = opts.expectedSchemaVersion ?? DEFAULT_SCHEMA_VERSION;
  const onLog = opts.onLog;

  /** @type {import("node:child_process").ChildProcessWithoutNullStreams | null} */
  let child = null;
  /** @type {(() => void) | null} */
  let closeStdout = null;
  /** @type {(() => void) | null} */
  let closeStderr = null;
  /** @type {import("./service-types.d.ts").Ready | undefined} */
  let cachedReady = undefined;
  let started = false;
  let alive = false;
  let disposed = false;
  /** @type {Promise<void> | null} */
  let disposePromise = null;
  let nextCancelId = 1;
  /** @type {Set<string>} */
  const cancelIds = new Set();
  /** @type {string | null} */
  let shutdownId = null;

  /** @type {ReturnType<typeof setTimeout> | null} */
  let readyTimer = null;
  /** @type {((ready: import("./service-types.d.ts").Ready) => void) | null} */
  let resolveStart = null;
  /** @type {((err: PanGlossError) => void) | null} */
  let rejectStart = null;
  /** @type {Promise<void> | null} */
  let exitPromise = null;
  /** @type {(() => void) | null} */
  let resolveExit = null;

  /**
   * @typedef {{
   *   id: string;
   *   op: string;
   *   line: string;
   *   lane: "interactive" | "background";
   *   signal: AbortSignal | undefined;
   *   onPartial: import("./types.d.ts").TransportSendOptions["onPartial"];
   *   resolve: (response: import("./service-types.d.ts").Response) => void;
   *   reject: (err: PanGlossError) => void;
   *   timer: ReturnType<typeof setTimeout> | null;
   *   onAbort: (() => void) | null;
   *   cancelSent: boolean;
   * }} Job
   */

  /** @type {Job[]} */
  const interactiveQueue = [];
  /** @type {Job[]} */
  const backgroundQueue = [];
  /** @type {Job | null} */
  let active = null;

  /** @param {string} message */
  function log(message) {
    try {
      onLog?.(message);
    } catch {
      // Never let a log callback destabilize the transport.
    }
  }

  function clearReadyTimer() {
    if (readyTimer !== null) {
      clearTimeout(readyTimer);
      readyTimer = null;
    }
  }

  function closeReaders() {
    closeStdout?.();
    closeStderr?.();
    closeStdout = null;
    closeStderr = null;
  }

  /** @param {string} line */
  function writeLine(line) {
    if (child === null || child.stdin.destroyed || !child.stdin.writable) {
      return false;
    }
    try {
      child.stdin.write(`${line}\n`);
      return true;
    } catch (err) {
      log(`stdin write failed: ${err instanceof Error ? err.message : String(err)}`);
      return false;
    }
  }

  /** @param {Job} job */
  function cleanupJob(job) {
    if (job.timer !== null) {
      clearTimeout(job.timer);
      job.timer = null;
    }
    if (job.onAbort !== null && job.signal !== undefined) {
      job.signal.removeEventListener("abort", job.onAbort);
      job.onAbort = null;
    }
  }

  /** @param {Job} job */
  function sendCancelFor(job) {
    if (job.cancelSent || !alive) {
      return;
    }
    job.cancelSent = true;
    let cid;
    do {
      cid = `${CANCEL_ID_PREFIX}${nextCancelId++}`;
    } while (cid === job.id || cancelIds.has(cid));
    cancelIds.add(cid);
    const written = writeLine(JSON.stringify({ id: cid, op: "cancel", target: job.id }));
    if (!written) {
      cancelIds.delete(cid);
    }
  }

  /** @param {PanGlossError} err */
  function failAllJobs(err) {
    if (active !== null) {
      const job = active;
      active = null;
      cleanupJob(job);
      job.reject(err);
    }
    while (interactiveQueue.length > 0) {
      const job = /** @type {Job} */ (interactiveQueue.shift());
      cleanupJob(job);
      job.reject(err);
    }
    while (backgroundQueue.length > 0) {
      const job = /** @type {Job} */ (backgroundQueue.shift());
      cleanupJob(job);
      job.reject(err);
    }
  }

  /** @param {PanGlossError} err */
  function failStartup(err) {
    clearReadyTimer();
    const rej = rejectStart;
    resolveStart = null;
    rejectStart = null;
    rej?.(err);
  }

  /** @param {Job} job */
  function removeQueued(job) {
    const queue = job.lane === "interactive" ? interactiveQueue : backgroundQueue;
    const idx = queue.indexOf(job);
    if (idx !== -1) {
      queue.splice(idx, 1);
      return true;
    }
    return false;
  }

  function pump() {
    if (active !== null || !alive || disposed) {
      return;
    }
    const next = interactiveQueue.shift() ?? backgroundQueue.shift();
    if (next === undefined) {
      return;
    }
    cleanupJob(next);

    if (next.signal?.aborted) {
      next.reject(new PanGlossError("cancelled", "Request aborted before dispatch"));
      pump();
      return;
    }

    active = next;
    if (next.signal !== undefined) {
      next.onAbort = () => {
        if (active === next) {
          sendCancelFor(next);
        }
      };
      next.signal.addEventListener("abort", next.onAbort, { once: true });
    }

    if (requestTimeoutMs > 0) {
      next.timer = setTimeout(() => {
        if (active !== next) {
          return;
        }
        active = null;
        cleanupJob(next);
        const err = new PanGlossError(
          "request_timeout",
          `Request "${next.id}" timed out after ${requestTimeoutMs} ms`,
        );
        next.reject(err);
        alive = false;
        failAllJobs(err);
        killChild();
      }, requestTimeoutMs);
    }

    if (!writeLine(next.line)) {
      alive = false;
      failAllJobs(new PanGlossError("exited", "Failed to write request to serve stdin"));
    }
  }

  function killChild() {
    if (child !== null && child.exitCode === null && child.signalCode === null) {
      try {
        child.kill("SIGKILL");
      } catch {
        // Process already exited.
      }
    }
  }

  /** @param {string} rawLine */
  function handleStdoutLine(rawLine) {
    if (rawLine.trim() === "") {
      return;
    }
    let parsed;
    try {
      parsed = JSON.parse(rawLine);
    } catch (cause) {
      const err = new PanGlossError("bad_reply", `Invalid JSON from serve: ${rawLine}`, { cause });
      if (resolveStart !== null) {
        failStartup(err);
        alive = false;
        killChild();
      } else if (active !== null) {
        const job = active;
        active = null;
        cleanupJob(job);
        job.reject(err);
        pump();
      } else {
        log(err.message);
      }
      return;
    }

    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      const err = new PanGlossError("bad_reply", "Expected JSON object line from serve");
      if (resolveStart !== null) {
        failStartup(err);
        alive = false;
        killChild();
      } else if (active !== null) {
        const job = active;
        active = null;
        cleanupJob(job);
        job.reject(err);
        pump();
      } else {
        log(err.message);
      }
      return;
    }

    const msg = /** @type {Record<string, unknown>} */ (parsed);

    // Startup handshake: expect `ready` or `fatal`.
    if (resolveStart !== null) {
      if (msg.type === "ready") {
        clearReadyTimer();
        if (msg.schema !== "pangloss.serve" || msg.schemaVersion !== expectedSchemaVersion) {
          const err = new PanGlossError(
            "schema_mismatch",
            `Expected pangloss.serve schemaVersion ${expectedSchemaVersion}, got ${String(msg.schema)}@${String(msg.schemaVersion)}`,
          );
          failStartup(err);
          alive = false;
          killChild();
          return;
        }
        cachedReady = /** @type {import("./service-types.d.ts").Ready} */ (msg);
        alive = true;
        const res = resolveStart;
        resolveStart = null;
        rejectStart = null;
        res(cachedReady);
        pump();
        return;
      }
      if (msg.type === "fatal") {
        const code = typeof msg.code === "string" ? msg.code : "spawn_failed";
        const message = typeof msg.message === "string" ? msg.message : "serve failed to start";
        failStartup(
          new PanGlossError(
            /** @type {import("./types.d.ts").PanGlossErrorCode} */ (code),
            message,
            { details: msg },
          ),
        );
        alive = false;
        killChild();
        return;
      }
      failStartup(
        new PanGlossError(
          "bad_reply",
          `Expected "ready" or "fatal" on startup, got "${String(msg.type)}"`,
        ),
      );
      alive = false;
      killChild();
      return;
    }

    // Internal cancel acknowledgements (disjoint prefix + non-active id + op/type guard).
    if (
      typeof msg.id === "string" &&
      cancelIds.has(msg.id) &&
      (active === null || msg.id !== active.id) &&
      (msg.op === "cancel" || msg.type === "error")
    ) {
      cancelIds.delete(msg.id);
      return;
    }

    // Shutdown acknowledgement.
    if (msg.type === "bye" && shutdownId !== null && msg.id === shutdownId) {
      return;
    }

    // `id: null` / missing `id` error frame fails the active job and recovers.
    if (msg.type === "error" && (msg.id === null || msg.id === undefined)) {
      if (active !== null) {
        const job = active;
        active = null;
        cleanupJob(job);
        job.reject(
          PanGlossError.fromBody(
            /** @type {import("./service-types.d.ts").ErrorBody} */ (msg),
          ),
        );
        pump();
      } else {
        log(`Unattributed error from serve: ${rawLine}`);
      }
      return;
    }

    if (active === null || msg.id !== active.id) {
      log(`Ignored unmatched serve message: ${rawLine}`);
      return;
    }

    if (msg.type === "partial") {
      if (msg.id !== active.id || msg.op !== active.op) {
        log(`Ignored mismatched partial frame for active "${active.id}" (${active.op}): ${rawLine}`);
        return;
      }
      try {
        active.onPartial?.(
          /** @type {Parameters<NonNullable<import("./types.d.ts").TransportSendOptions["onPartial"]>>[0]} */ (
            msg
          ),
        );
      } catch (err) {
        log(`onPartial callback threw: ${err instanceof Error ? err.message : String(err)}`);
      }
      return;
    }

    if (msg.type === "result" || msg.type === "error" || msg.type === "bye") {
      const job = active;
      active = null;
      cleanupJob(job);
      job.resolve(/** @type {import("./service-types.d.ts").Response} */ (msg));
      pump();
      return;
    }

    const job = active;
    active = null;
    cleanupJob(job);
    job.reject(
      new PanGlossError("bad_reply", `Unexpected serve message type "${String(msg.type)}"`),
    );
    pump();
  }

  return {
    get ready() {
      return cachedReady;
    },

    get alive() {
      return alive && !disposed;
    },

    start() {
      if (disposed) {
        return Promise.reject(new PanGlossError("disposed", "Serve transport is disposed"));
      }
      if (started) {
        return Promise.reject(
          new PanGlossError("already_started", "Serve transport has already been started"),
        );
      }
      started = true;

      return new Promise((resolve, reject) => {
        resolveStart = resolve;
        rejectStart = reject;

        exitPromise = new Promise((resExit) => {
          resolveExit = resExit;
        });

        try {
          child = spawn(opts.command, opts.args ? [...opts.args] : [], {
            stdio: ["pipe", "pipe", "pipe"],
            ...(opts.cwd !== undefined ? { cwd: opts.cwd } : {}),
            ...(opts.env !== undefined ? { env: opts.env } : {}),
          });
        } catch (cause) {
          resolveExit?.();
          failStartup(
            new PanGlossError(
              "spawn_failed",
              `Failed to spawn "${opts.command}": ${cause instanceof Error ? cause.message : String(cause)}`,
              { cause },
            ),
          );
          return;
        }

        if (readyTimeoutMs > 0) {
          readyTimer = setTimeout(() => {
            failStartup(
              new PanGlossError(
                "ready_timeout",
                `serve did not emit "ready" within ${readyTimeoutMs} ms`,
              ),
            );
            alive = false;
            killChild();
          }, readyTimeoutMs);
        }

        child.stdin.on("error", (cause) => {
          log(`stdin error: ${cause.message}`);
          if (!alive && resolveStart === null) {
            return;
          }
          alive = false;
          const err = disposed
            ? new PanGlossError("disposed", "Serve transport disposed", { cause })
            : new PanGlossError("exited", `serve stdin closed (${cause.message})`, { cause });
          if (resolveStart !== null) {
            failStartup(err);
          } else {
            failAllJobs(err);
          }
        });

        child.once("error", (cause) => {
          clearReadyTimer();
          alive = false;
          closeReaders();
          const err = new PanGlossError(
            "spawn_failed",
            `Failed to spawn "${opts.command}": ${cause.message}`,
            { cause },
          );
          if (resolveStart !== null) {
            failStartup(err);
          } else {
            failAllJobs(err);
          }
          resolveExit?.();
        });

        child.once("close", (code, signal) => {
          clearReadyTimer();
          alive = false;
          closeReaders();
          const reason = signal ? `signal ${signal}` : `code ${String(code)}`;
          const err = disposed
            ? new PanGlossError("disposed", "Serve transport disposed")
            : new PanGlossError("exited", `serve process exited (${reason})`);
          if (resolveStart !== null) {
            failStartup(err);
          } else {
            failAllJobs(err);
          }
          resolveExit?.();
        });

        closeStdout = attachLineReader(child.stdout, handleStdoutLine);
        closeStderr = attachLineReader(child.stderr, (line) => {
          log(line);
        });
      });
    },

    send(request, sendOpts) {
      if (disposed) {
        return Promise.reject(new PanGlossError("disposed", "Serve transport is disposed"));
      }
      if (!started) {
        return Promise.reject(
          new PanGlossError("not_started", "Serve transport must be started before send()"),
        );
      }
      if (!alive || child === null || child.stdin.destroyed || !child.stdin.writable) {
        alive = false;
        return Promise.reject(new PanGlossError("exited", "serve process is not running"));
      }
      if (sendOpts?.signal?.aborted) {
        return Promise.reject(new PanGlossError("cancelled", "Request aborted before dispatch"));
      }

      let line;
      try {
        line = JSON.stringify(request);
      } catch (cause) {
        return Promise.reject(
          new PanGlossError("bad_request", "Failed to serialize request JSON", { cause }),
        );
      }

      const byteLen = Buffer.byteLength(line, "utf8");
      if (byteLen > MAX_REQUEST_LINE_BYTES) {
        return Promise.reject(
          new PanGlossError(
            "request_too_large",
            `Request line is ${byteLen} bytes, exceeding limit of ${MAX_REQUEST_LINE_BYTES}`,
            { details: { bytes: byteLen, maxBytes: MAX_REQUEST_LINE_BYTES } },
          ),
        );
      }

      const lane = sendOpts?.lane === "background" ? "background" : "interactive";

      return new Promise((resolve, reject) => {
        /** @type {Job} */
        const job = {
          id: request.id,
          op: request.op,
          line,
          lane,
          signal: sendOpts?.signal,
          onPartial: sendOpts?.onPartial,
          resolve,
          reject,
          timer: null,
          onAbort: null,
          cancelSent: false,
        };

        if (job.signal !== undefined) {
          job.onAbort = () => {
            if (removeQueued(job)) {
              cleanupJob(job);
              job.reject(new PanGlossError("cancelled", "Request aborted while queued"));
            }
          };
          job.signal.addEventListener("abort", job.onAbort, { once: true });
        }

        if (lane === "background") {
          backgroundQueue.push(job);
        } else {
          interactiveQueue.push(job);
        }
        pump();
      });
    },

    dispose() {
      if (disposePromise !== null) {
        return disposePromise;
      }
      disposed = true;
      disposePromise = (async () => {
        clearReadyTimer();

        const disposedErr = new PanGlossError("disposed", "Serve transport disposed");
        if (resolveStart !== null) {
          failStartup(disposedErr);
        }
        // Reject queued requests immediately; in-flight work finishes or is rejected on exit.
        while (interactiveQueue.length > 0) {
          const job = /** @type {Job} */ (interactiveQueue.shift());
          cleanupJob(job);
          job.reject(disposedErr);
        }
        while (backgroundQueue.length > 0) {
          const job = /** @type {Job} */ (backgroundQueue.shift());
          cleanupJob(job);
          job.reject(disposedErr);
        }

        if (child !== null && child.exitCode === null && child.signalCode === null) {
          if (active !== null) {
            sendCancelFor(active);
          }
          shutdownId = `${SHUTDOWN_ID_PREFIX}${nextCancelId++}`;
          writeLine(JSON.stringify({ id: shutdownId, op: "shutdown" }));

          /** @type {ReturnType<typeof setTimeout> | null} */
          let killTimer = null;
          const grace = new Promise((res) => {
            killTimer = setTimeout(() => {
              killChild();
              res(undefined);
            }, disposeGraceMs);
          });
          await Promise.race([exitPromise ?? Promise.resolve(), grace]);
          if (killTimer !== null) {
            clearTimeout(killTimer);
          }
          if (child.exitCode === null && child.signalCode === null) {
            await (exitPromise ?? Promise.resolve());
          }
        }

        alive = false;
        closeReaders();
        failAllJobs(disposedErr);
      })();
      return disposePromise;
    },
  };
}
