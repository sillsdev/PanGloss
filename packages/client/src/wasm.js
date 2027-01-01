import { PanGlossError } from "./error.js";

const VALID_FINAL_TYPES = new Set(["result", "error", "bye"]);
const DEFAULT_SCHEMA_VERSION = 4;

/**
 * Wraps a synchronous `pg-wasm` session (`PanGlossSession` or `PanGlossGrammar`)
 * behind the async `PanGlossTransport` interface.
 *
 * @param {import("./wasm.d.ts").WasmSessionLike} session
 * @param {import("./wasm.d.ts").WasmTransportOptions} [opts]
 * @returns {import("./types.d.ts").PanGlossTransport}
 */
export function createWasmTransport(session, opts) {
  const expectedSchemaVersion = opts?.expectedSchemaVersion ?? DEFAULT_SCHEMA_VERSION;
  /** @type {import("./service-types.d.ts").Ready | undefined} */
  let cachedReady = undefined;
  let disposed = false;

  /**
   * @param {string} json
   * @param {string} label
   * @returns {Record<string, unknown>}
   */
  function parseObject(json, label) {
    let parsed;
    try {
      parsed = JSON.parse(json);
    } catch (cause) {
      throw new PanGlossError("bad_reply", `Invalid JSON in WASM ${label}`, { cause });
    }
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new PanGlossError("bad_reply", `Expected JSON object in WASM ${label}`);
    }
    return /** @type {Record<string, unknown>} */ (parsed);
  }

  return {
    get ready() {
      return cachedReady;
    },

    get alive() {
      return !disposed;
    },

    start() {
      if (disposed) {
        return Promise.reject(new PanGlossError("disposed", "WASM transport is disposed"));
      }
      if (cachedReady !== undefined) {
        return Promise.resolve(cachedReady);
      }
      try {
        const record = parseObject(session.ready(), "ready() response");
        if (record.type !== "ready") {
          throw new PanGlossError(
            "bad_reply",
            `Expected WASM ready() type "ready", got "${String(record.type)}"`,
          );
        }
        if (record.schema !== "pangloss.serve" || record.schemaVersion !== expectedSchemaVersion) {
          throw new PanGlossError(
            "schema_mismatch",
            `Expected pangloss.serve schemaVersion ${expectedSchemaVersion}, got ${String(record.schema)}@${String(record.schemaVersion)}`,
          );
        }
        cachedReady = /** @type {import("./service-types.d.ts").Ready} */ (record);
        return Promise.resolve(cachedReady);
      } catch (err) {
        if (err instanceof PanGlossError) {
          return Promise.reject(err);
        }
        return Promise.reject(
          new PanGlossError("bad_reply", err instanceof Error ? err.message : String(err), {
            cause: err,
          }),
        );
      }
    },

    send(request, sendOpts) {
      if (disposed) {
        return Promise.reject(new PanGlossError("disposed", "WASM transport is disposed"));
      }
      if (cachedReady === undefined) {
        return Promise.reject(
          new PanGlossError("not_started", "WASM transport must be started before send()"),
        );
      }
      if (sendOpts?.signal?.aborted) {
        return Promise.reject(new PanGlossError("cancelled", "Request aborted before dispatch"));
      }

      /** @type {((frameJson: string) => void) | null} */
      const onPartialAdapter = sendOpts?.onPartial
        ? (frameJson) => {
            try {
              const frame = parseObject(frameJson, "partial frame");
              if (frame.type === "partial") {
                if (frame.id !== request.id || frame.op !== request.op) {
                  opts?.onLog?.(
                    `Ignored mismatched partial frame for "${request.id}" (${request.op}): ${frameJson}`,
                  );
                  return;
                }
                sendOpts.onPartial?.(
                  /** @type {Parameters<NonNullable<import("./types.d.ts").TransportSendOptions["onPartial"]>>[0]} */ (
                    frame
                  ),
                );
              }
            } catch (err) {
              opts?.onLog?.(err instanceof Error ? err.message : String(err));
            }
          }
        : null;

      try {
        const requestJson = JSON.stringify(request);
        const cancelView =
          typeof opts?.cancelView === "function" ? opts.cancelView() : opts?.cancelView ?? null;
        const raw =
          cancelView != null && typeof session.callWithCancel === "function"
            ? session.callWithCancel(requestJson, cancelView, onPartialAdapter)
            : session.call(requestJson, onPartialAdapter);

        const parsed = parseObject(raw, "call() response");
        if (typeof parsed.type !== "string" || !VALID_FINAL_TYPES.has(parsed.type)) {
          throw new PanGlossError(
            "bad_reply",
            `Unexpected WASM response type "${String(parsed.type)}"`,
          );
        }
        return Promise.resolve(/** @type {import("./service-types.d.ts").Response} */ (parsed));
      } catch (err) {
        if (err instanceof PanGlossError) {
          return Promise.reject(err);
        }
        return Promise.reject(
          new PanGlossError("bad_reply", err instanceof Error ? err.message : String(err), {
            cause: err,
          }),
        );
      }
    },

    dispose() {
      if (disposed) {
        return Promise.resolve();
      }
      disposed = true;
      session.free?.();
      return Promise.resolve();
    },
  };
}

/**
 * Converts a wasm-bindgen structured error (`{ code, message, details }`) into
 * a `PanGlossError` when possible.
 * @param {unknown} err
 * @returns {Error}
 */
function normalizeBuildError(err) {
  if (err instanceof PanGlossError) {
    return err;
  }
  if (err !== null && typeof err === "object") {
    const record = /** @type {Record<string, unknown>} */ (err);
    if (typeof record.code === "string" && typeof record.message === "string") {
      /** @type {import("./error.d.ts").PanGlossErrorInit} */
      const init = { cause: err };
      if (record.details !== null && typeof record.details === "object" && !Array.isArray(record.details)) {
        init.details = /** @type {Record<string, unknown>} */ (record.details);
      }
      return new PanGlossError(
        /** @type {import("./types.d.ts").PanGlossErrorCode} */ (record.code),
        record.message,
        init,
      );
    }
  }
  if (err instanceof Error) {
    return err;
  }
  return new Error(String(err));
}

/**
 * Builds a `PanGlossSession` using `mod.PanGlossSessionBuilder` without
 * hand-rolled `nextBuilder || builder` shims.
 *
 * @template {import("./wasm.d.ts").WasmSessionLike} S
 * @param {import("./wasm.d.ts").WasmSessionModuleLike<S>} mod
 * @param {import("./wasm.d.ts").OpenWasmSessionInputs} inputs
 * @returns {S}
 */
export function openWasmSession(mod, inputs) {
  if (inputs.withoutWorkLimits && inputs.wordMemCapMib !== undefined) {
    throw new PanGlossError(
      "bad_request",
      "openWasmSession: withoutWorkLimits and wordMemCapMib are mutually exclusive",
    );
  }
  try {
    let builder = new mod.PanGlossSessionBuilder();
    for (const pack of inputs.packs ?? []) {
      if (pack instanceof Uint8Array) {
        builder = builder.addPack(pack, null);
      } else {
        builder = builder.addPack(pack.bytes, pack.language ?? null);
      }
    }
    for (const grammar of inputs.grammarsXml ?? []) {
      if (typeof grammar === "string") {
        builder = builder.addGrammarXml(grammar, null);
      } else {
        builder = builder.addGrammarXml(grammar.xml, grammar.language ?? null);
      }
    }
    for (const dict of inputs.dictionaries ?? []) {
      builder = builder.addDictionary(
        dict.language,
        dict.aff,
        dict.dic,
        dict.pgdictJson,
        dict.wordList ?? null,
      );
    }
    if (inputs.sourcesJson !== undefined) {
      builder = builder.withSources(inputs.sourcesJson);
    }
    if (inputs.textPolicyToml !== undefined) {
      builder = builder.withTextPolicy(inputs.textPolicyToml);
    }
    if (inputs.withoutWorkLimits) {
      builder = builder.withoutWorkLimits();
    } else if (inputs.wordMemCapMib !== undefined) {
      builder = builder.withWordMemCapMib(inputs.wordMemCapMib);
    }
    if (inputs.documentStatsLimits !== undefined) {
      builder = builder.withDocumentStatsLimits(
        inputs.documentStatsLimits.maxBytes,
        inputs.documentStatsLimits.maxDocs,
      );
    }
    return builder.build();
  } catch (err) {
    throw normalizeBuildError(err);
  }
}
