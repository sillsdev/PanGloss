import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { PanGlossClient, PanGlossError, createClient } from "../dist/index.js";

function makeReady(overrides = {}) {
  return {
    type: "ready",
    schema: "pangloss.serve",
    schemaVersion: 4,
    capabilities: ["parse", "suggest", "check", "cancel"],
    configHash: "cfg123",
    diagnostics: {},
    engine: { version: "0.67.0", build: "test" },
    grammarId: "pg1:sem:ws:0.67.0",
    grammarIdParts: { semantic: "sem", writingSystems: "ws", engine: "0.67.0" },
    hasScriptInventory: true,
    inputsStamp: "stamp",
    limits: { memMib: 64, workSteps: 10000 },
    loadMs: 1,
    suggestStaging: { firstAnswerMs: 50, timeoutMs: 500 },
    ...overrides,
  };
}

function makeMockTransport(handler, ready = makeReady()) {
  let started = false;
  let disposed = false;
  const calls = [];
  return {
    calls,
    get ready() {
      return started ? ready : undefined;
    },
    get alive() {
      return started && !disposed;
    },
    async start() {
      started = true;
      return ready;
    },
    async send(request, opts) {
      calls.push({ request, opts });
      return handler(request, opts);
    },
    async dispose() {
      disposed = true;
    },
  };
}

describe("PanGlossClient & PanGlossError", () => {
  it("starts, checks supportsOp, generates monotonic ids, and returns OpAnswer", async () => {
    const transport = makeMockTransport((req) => ({
      type: "result",
      id: req.id,
      op: req.op,
      grammarId: "pg1:sem:ws:0.67.0",
      configHash: "cfg123",
      word: req.word,
      status: "ok",
    }));

    const client = createClient(transport);
    assert.ok(client instanceof PanGlossClient);
    assert.equal(client.ready, undefined);
    assert.equal(client.alive, false);
    assert.equal(client.supportsOp("parse"), false);

    const ready = await client.start();
    assert.equal(ready.schemaVersion, 4);
    assert.equal(client.alive, true);
    assert.equal(client.supportsOp("parse"), true);
    assert.equal(client.supportsOp("unknownOp"), false);

    const answer1 = await client.call("parse", { word: "kato" });
    const answer2 = await client.call("parse", { word: "bato" }, { id: "custom-9" });

    assert.equal(answer1.id, "1");
    assert.equal(answer1.op, "parse");
    assert.equal(answer1.word, "kato");
    assert.equal("type" in answer1, false);
    assert.equal(answer2.id, "custom-9");
    assert.equal(transport.calls[0].request.op, "parse");
    assert.equal(transport.calls[0].request.id, "1");

    await client.dispose();
    assert.equal(client.alive, false);
  });

  it("call() rejects with PanGlossError preserving code, hint, and details", async () => {
    const transport = makeMockTransport((req) => ({
      type: "error",
      id: req.id,
      code: "bad_request",
      message: "unknown field foo",
      hint: "Remove foo",
      reason: "unexpected_field",
      field: "foo",
    }));

    const client = new PanGlossClient(transport);
    await client.start();

    await assert.rejects(
      () => client.call("parse", { word: "x" }),
      (err) => {
        assert.ok(err instanceof PanGlossError);
        assert.equal(err.name, "PanGlossError");
        assert.equal(err.code, "bad_request");
        assert.equal(err.message, "unknown field foo");
        assert.equal(err.hint, "Remove foo");
        assert.deepEqual(err.details, { reason: "unexpected_field", field: "foo" });
        return true;
      },
    );
  });

  it("callRaw() returns error responses without throwing", async () => {
    const errorFrame = {
      type: "error",
      id: "1",
      code: "unknown_op",
      message: "no such op",
    };
    const transport = makeMockTransport(() => errorFrame);
    const client = new PanGlossClient(transport);
    await client.start();

    const raw = await client.callRaw("parse", { word: "x" });
    assert.deepEqual(raw, errorFrame);
  });

  it("treats protocol stopReason: 'cancelled' as a normal resolved result", async () => {
    const transport = makeMockTransport((req) => ({
      type: "result",
      id: req.id,
      op: "suggest",
      word: req.word,
      maxEditsApplied: 1,
      results: [
        {
          candidatesTried: 3,
          complete: false,
          countsLoaded: false,
          maxEditsApplied: 1,
          scoringBasis: {
            documentShape: false,
            documentWords: false,
            morphLm: false,
            trainingShape: false,
            wordCounts: false,
          },
          screenedOut: 0,
          source: "grammar",
          status: "none",
          stopReason: "cancelled",
          suggestions: [],
          verified: 0,
          weights: { language: "und", sha256: "00" },
        },
      ],
    }));

    const client = new PanGlossClient(transport);
    await client.start();
    const res = await client.call("suggest", { word: "kato" });
    assert.equal(res.results[0].complete, false);
    assert.equal(res.results[0].stopReason, "cancelled");
  });

  it("forwards lane, signal, and onPartial options and guards bad final replies", async () => {
    const partials = [];
    const controller = new AbortController();
    const transport = makeMockTransport((req, opts) => {
      assert.equal(opts.lane, "background");
      assert.equal(opts.signal, controller.signal);
      opts.onPartial?.({ type: "partial", id: req.id, op: "suggest", stage: 1, word: "x", maxEditsApplied: 1, results: [] });
      return { type: "bye", id: req.id };
    });

    const client = new PanGlossClient(transport);
    await client.start();
    await assert.rejects(
      () =>
        client.call(
          "suggest",
          { word: "x" },
          { lane: "background", signal: controller.signal, onPartial: (f) => partials.push(f) },
        ),
      (err) => err instanceof PanGlossError && err.code === "bad_reply",
    );
    assert.equal(partials.length, 1);
    assert.equal(partials[0].stage, 1);
  });

  it("prevents params from clobbering id or op", async () => {
    const transport = makeMockTransport((req) => ({
      type: "result",
      id: req.id,
      op: req.op,
    }));
    const client = new PanGlossClient(transport);
    await client.start();
    await client.call("inventory", /** @type {any} */ ({ id: "bad", op: "parse" }), { id: "ok-1" });
    assert.equal(transport.calls[0].request.id, "ok-1");
    assert.equal(transport.calls[0].request.op, "inventory");
  });

  it("PanGlossError.fromBody omits null hint and empty details and preserves cause", () => {
    const cause = new Error("root");
    const err = PanGlossError.fromBody({
      code: "internal",
      message: "boom",
      hint: null,
      id: "7",
    });
    assert.equal(err.code, "internal");
    assert.equal("hint" in err, false);
    assert.equal("details" in err, false);

    const withCause = new PanGlossError("bad_reply", "parse failed", { cause });
    assert.equal(withCause.cause, cause);
  });

  it("rejects with bad_reply when response op mismatches or type is partial", async () => {
    const mismatch = makeMockTransport((req) => ({ type: "result", id: req.id, op: "inventory" }));
    const c1 = new PanGlossClient(mismatch);
    await c1.start();
    await assert.rejects(
      () => c1.call("parse", { word: "x" }),
      (err) => err instanceof PanGlossError && err.code === "bad_reply",
    );

    const strayPartial = makeMockTransport((req) => ({ type: "partial", id: req.id, op: "suggest" }));
    const c2 = new PanGlossClient(strayPartial);
    await c2.start();
    await assert.rejects(
      () => c2.call("suggest", { word: "x" }),
      (err) => err instanceof PanGlossError && err.code === "bad_reply",
    );
  });
});
