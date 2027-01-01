import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { PanGlossClient, PanGlossError } from "../dist/index.js";
import { MAX_REQUEST_LINE_BYTES, createServeTransport } from "../dist/node.js";

const FAKE_SERVER_SCRIPT = String.raw`
const readline = require("node:readline");
const mode = process.env.FAKE_MODE || "normal";

if (mode === "bad-schema") {
  process.stdout.write(JSON.stringify({ type: "ready", schema: "pangloss.serve", schemaVersion: 99 }) + "\n");
  process.exit(0);
}
if (mode === "fatal") {
  process.stdout.write(JSON.stringify({ type: "fatal", code: "grammar_load_failed", message: "bad config" }) + "\n");
  process.exit(1);
}

const ready = {
  type: "ready",
  schema: "pangloss.serve",
  schemaVersion: 4,
  capabilities: ["parse", "suggest", "cancel"],
  configHash: "fake",
  diagnostics: {},
  engine: { version: "0.67.0", build: "fake" },
  grammarId: "pg1:f:f:0.67.0",
  grammarIdParts: { semantic: "f", writingSystems: "f", engine: "0.67.0" },
  hasScriptInventory: true,
  inputsStamp: "fake",
  limits: { memMib: 64, workSteps: 10000 },
  loadMs: 1,
  suggestStaging: { firstAnswerMs: 10, timeoutMs: 100 },
};

process.stdout.write(JSON.stringify(ready) + "\n");
process.stderr.write("fake-serve started\n");

let activeSlow = null;
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  const req = JSON.parse(line);
  if (req.op === "shutdown") {
    if (mode === "ignore-shutdown") {
      return;
    }
    process.stdout.write(JSON.stringify({ type: "bye", id: req.id }) + "\n");
    process.exit(0);
  }
  if (req.op === "cancel") {
    process.stdout.write(JSON.stringify({ type: "result", id: req.id, op: "cancel", state: activeSlow ? "running" : "finished", target: req.target }) + "\n");
    if (activeSlow && activeSlow.id === req.target) {
      clearTimeout(activeSlow.timer);
      const pending = activeSlow;
      activeSlow = null;
      process.stdout.write(JSON.stringify({
        type: "result",
        id: pending.id,
        op: "suggest",
        word: pending.word,
        maxEditsApplied: 1,
        results: [{
          candidatesTried: 1,
          complete: false,
          countsLoaded: false,
          maxEditsApplied: 1,
          scoringBasis: { documentShape: false, documentWords: false, morphLm: false, trainingShape: false, wordCounts: false },
          screenedOut: 0,
          source: "grammar",
          status: "none",
          stopReason: "cancelled",
          suggestions: [],
          verified: 0,
          weights: { language: "und", sha256: "00" },
        }],
      }) + "\n");
    }
    return;
  }
  if (req.word === "null-error") {
    process.stdout.write(JSON.stringify({ type: "error", id: null, code: "malformed_json", message: "corrupt line" }) + "\n");
    return;
  }
  if (req.word === "separators") {
    // Emit unescaped U+2028 and U+2029 (as serde_json does), split mid-UTF-8 across chunks.
    const payload = Buffer.from(
      JSON.stringify({
        type: "result",
        id: req.id,
        op: req.op,
        word: "a\u2028b\u2029c",
        status: "ok",
      }).replace(/\\u2028/g, "\u2028").replace(/\\u2029/g, "\u2029") + "\n",
      "utf8",
    );
    const splitAt = payload.indexOf(0xe2) + 1;
    process.stdout.write(payload.subarray(0, splitAt), () => {
      process.stdout.write(payload.subarray(splitAt));
    });
    return;
  }
  if (req.word === "mismatched-partial-op") {
    process.stdout.write(JSON.stringify({ type: "partial", id: req.id, op: "parse", stage: 1 }) + "\n");
    process.stdout.write(JSON.stringify({ type: "partial", id: req.id, op: "suggest", stage: 1, word: req.word, maxEditsApplied: 1, results: [] }) + "\n");
    process.stdout.write(JSON.stringify({ type: "result", id: req.id, op: "suggest", stage: 2, word: req.word, maxEditsApplied: 1, results: [] }) + "\n");
    return;
  }
  if (req.word === "die-now") {
    process.stdin.destroy();
    process.exit(1);
  }
  if (req.word === "slow-partial") {
    process.stdout.write(JSON.stringify({ type: "partial", id: req.id, op: "suggest", stage: 1, word: req.word, maxEditsApplied: 1, results: [] }) + "\n");
    const timer = setTimeout(() => {
      activeSlow = null;
      process.stdout.write(JSON.stringify({ type: "result", id: req.id, op: "suggest", stage: 2, word: req.word, maxEditsApplied: 1, results: [] }) + "\n");
    }, 80);
    activeSlow = { id: req.id, word: req.word, timer };
    return;
  }
  if (req.word === "hold-cancel") {
    const timer = setTimeout(() => {
      activeSlow = null;
      process.stdout.write(JSON.stringify({ type: "result", id: req.id, op: "suggest", word: req.word, maxEditsApplied: 1, results: [] }) + "\n");
    }, 5000);
    activeSlow = { id: req.id, word: req.word, timer };
    return;
  }
  process.stdout.write(JSON.stringify({ type: "result", id: req.id, op: req.op, word: req.word, status: "ok" }) + "\n");
});
`;

function spawnFake(extraEnv = {}, opts = {}) {
  return createServeTransport({
    command: process.execPath,
    args: ["-e", FAKE_SERVER_SCRIPT],
    env: { ...process.env, ...extraEnv },
    readyTimeoutMs: 5000,
    requestTimeoutMs: 5000,
    disposeGraceMs: 300,
    ...opts,
  });
}

describe("createServeTransport", () => {
  it("dispatches interactive ahead of background, delivers onPartial, recovers from id: null, and guards oversized lines", async () => {
    const logs = [];
    const transport = spawnFake({}, { onLog: (line) => logs.push(line) });
    const client = new PanGlossClient(transport);

    const ready = await client.start();
    assert.equal(ready.schemaVersion, 4);
    await assert.rejects(
      () => client.start(),
      (err) => err instanceof PanGlossError && err.code === "already_started",
    );

    const order = [];
    const partials = [];
    const pSlow = client
      .call(
        "suggest",
        { word: "slow-partial" },
        {
          lane: "interactive",
          onPartial: (frame) => {
            partials.push(frame);
            throw new Error("listener boom");
          },
        },
      )
      .then((res) => {
        order.push(res.word);
        return res;
      });

    const pBg = client
      .call("parse", { word: "bg-1" }, { lane: "background" })
      .then((res) => order.push(res.word));

    const pInter = client
      .call("parse", { word: "inter-1" }, { lane: "interactive" })
      .then((res) => order.push(res.word));

    const queuedAbort = new AbortController();
    const pAbortedQueued = client.call(
      "parse",
      { word: "never-sent" },
      { lane: "background", signal: queuedAbort.signal },
    );
    queuedAbort.abort();

    await assert.rejects(
      () => pAbortedQueued,
      (err) => err instanceof PanGlossError && err.code === "cancelled",
    );

    await Promise.all([pSlow, pBg, pInter]);
    assert.deepEqual(order, ["slow-partial", "inter-1", "bg-1"]);
    assert.equal(partials.length, 1);
    assert.equal(partials[0].stage, 1);
    assert.ok(logs.some((l) => l.includes("fake-serve started")));
    assert.ok(logs.some((l) => l.includes("listener boom")));

    // Oversized line rejected locally (both ASCII and multi-byte UTF-8 whose char count < limit).
    const huge = "a".repeat(MAX_REQUEST_LINE_BYTES + 10);
    await assert.rejects(
      () => client.call("parse", { word: huge }),
      (err) => err instanceof PanGlossError && err.code === "request_too_large",
    );
    const hugeUtf8 = "é".repeat(Math.floor(MAX_REQUEST_LINE_BYTES / 2) + 10);
    assert.ok(hugeUtf8.length < MAX_REQUEST_LINE_BYTES);
    await assert.rejects(
      () => client.call("parse", { word: hugeUtf8 }),
      (err) => err instanceof PanGlossError && err.code === "request_too_large",
    );

    // `id: null` error fails the active request and allows subsequent work to proceed.
    await assert.rejects(
      () => client.call("parse", { word: "null-error" }),
      (err) => err instanceof PanGlossError && err.code === "malformed_json",
    );
    const recovered = await client.call("parse", { word: "after-null-error" });
    assert.equal(recovered.word, "after-null-error");

    await client.dispose();
    await client.dispose();
    assert.equal(client.alive, false);
  });

  it("preserves unescaped U+2028/U+2029 and split UTF-8 chunks, and filters mismatched partial op", async () => {
    const logs = [];
    const transport = spawnFake({}, { onLog: (line) => logs.push(line) });
    const client = new PanGlossClient(transport);
    await client.start();

    const sep = await client.call("parse", { word: "separators" });
    assert.equal(sep.word, "a\u2028b\u2029c");

    const partials = [];
    const res = await client.call(
      "suggest",
      { word: "mismatched-partial-op" },
      { onPartial: (f) => partials.push(f) },
    );
    assert.equal(res.stage, 2);
    assert.equal(partials.length, 1);
    assert.equal(partials[0].op, "suggest");
    assert.ok(logs.some((l) => l.includes("Ignored mismatched partial frame")));

    await client.dispose();
  });

  it("cancels an in-flight request via disjoint internal id without colliding with caller id c1 or __pangloss_cancel_1", async () => {
    const transport = spawnFake();
    const client = new PanGlossClient(transport);
    await client.start();

    for (const callerId of ["c1", "__pangloss_cancel_1"]) {
      const controller = new AbortController();
      const pending = client.call(
        "suggest",
        { word: "hold-cancel" },
        { id: callerId, signal: controller.signal },
      );
      setTimeout(() => controller.abort(), 30);

      const res = await pending;
      assert.equal(res.id, callerId);
      assert.equal(res.results[0].complete, false);
      assert.equal(res.results[0].stopReason, "cancelled");
    }

    await client.dispose();
  });

  it("handles async EPIPE on stdin and fails both active and queued requests promptly", async () => {
    const transport = spawnFake();
    const client = new PanGlossClient(transport);
    await client.start();

    const pActive = client.call("parse", { word: "die-now" });
    const pQueued = client.call("parse", { word: "after-death" });

    await assert.rejects(
      () => pActive,
      (err) => err instanceof PanGlossError && err.code === "exited",
    );
    await assert.rejects(
      () => pQueued,
      (err) => err instanceof PanGlossError && err.code === "exited",
    );
    assert.equal(client.alive, false);
    await client.dispose();
  });

  it("fails startup on schema mismatch and fatal lines", async () => {
    const badSchema = spawnFake({ FAKE_MODE: "bad-schema" });
    await assert.rejects(
      () => badSchema.start(),
      (err) => err instanceof PanGlossError && err.code === "schema_mismatch",
    );

    const fatal = spawnFake({ FAKE_MODE: "fatal" });
    await assert.rejects(
      () => fatal.start(),
      (err) =>
        err instanceof PanGlossError &&
        err.code === "grammar_load_failed" &&
        err.message === "bad config",
    );
  });

  it("falls back to SIGKILL when shutdown is ignored", async () => {
    const transport = spawnFake({ FAKE_MODE: "ignore-shutdown" }, { disposeGraceMs: 120 });
    await transport.start();
    const start = Date.now();
    await transport.dispose();
    const elapsed = Date.now() - start;
    assert.ok(elapsed >= 90, `expected grace window before SIGKILL, got ${elapsed}ms`);
    assert.equal(transport.alive, false);
  });
});
