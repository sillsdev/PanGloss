import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { PanGlossClient, PanGlossError } from "../dist/index.js";
import { createWasmTransport, openWasmSession } from "../dist/wasm.js";

function makeReadyJson(overrides = {}) {
  return JSON.stringify({
    type: "ready",
    schema: "pangloss.serve",
    schemaVersion: 4,
    capabilities: ["parse", "suggest"],
    configHash: "wasmcfg",
    diagnostics: {},
    engine: { version: "0.67.0", build: "wasm" },
    grammarId: "pg1:w:w:0.67.0",
    grammarIdParts: { semantic: "w", writingSystems: "w", engine: "0.67.0" },
    hasScriptInventory: true,
    inputsStamp: "stamp",
    limits: { memMib: 32, workSteps: 1000 },
    loadMs: 2,
    suggestStaging: { firstAnswerMs: 25, timeoutMs: 250 },
    ...overrides,
  });
}

describe("createWasmTransport", () => {
  it("caches ready(), routes onPartial, uses callWithCancel, and disposes once", async () => {
    let readyCalls = 0;
    let freeCalls = 0;
    let cancelUsed = null;
    const cancelView = new Int32Array(new SharedArrayBuffer(4));
    const logs = [];
    const partials = [];

    const session = {
      ready() {
        readyCalls += 1;
        return makeReadyJson();
      },
      call() {
        throw new Error("expected callWithCancel");
      },
      callWithCancel(requestJson, view, onPartial) {
        const req = JSON.parse(requestJson);
        cancelUsed = view;
        onPartial?.("not-json");
        onPartial?.(JSON.stringify({ type: "partial", id: req.id, op: "parse", stage: 1 }));
        onPartial?.(JSON.stringify({ type: "partial", id: "other", op: "suggest", stage: 1 }));
        onPartial?.(
          JSON.stringify({
            type: "partial",
            id: req.id,
            op: "suggest",
            stage: 1,
            word: req.word,
            maxEditsApplied: 1,
            results: [],
          }),
        );
        return JSON.stringify({
          type: "result",
          id: req.id,
          op: "suggest",
          word: req.word,
          maxEditsApplied: 1,
          results: [],
        });
      },
      free() {
        freeCalls += 1;
      },
    };

    const transport = createWasmTransport(session, {
      cancelView: () => cancelView,
      onLog: (m) => logs.push(m),
    });
    const client = new PanGlossClient(transport);

    await assert.rejects(
      () => client.call("suggest", { word: "kato" }),
      (err) => err instanceof PanGlossError && err.code === "not_started",
    );

    const r1 = await client.start();
    const r2 = await client.start();
    assert.equal(r1, r2);
    assert.equal(readyCalls, 1);

    const res = await client.call(
      "suggest",
      { word: "kato" },
      { onPartial: (f) => partials.push(f) },
    );
    assert.equal(res.word, "kato");
    assert.equal(cancelUsed, cancelView);
    assert.equal(partials.length, 1);
    assert.equal(logs.length, 3);
    assert.ok(logs.slice(1).every((l) => l.includes("Ignored mismatched partial frame")));

    const controller = new AbortController();
    controller.abort();
    await assert.rejects(
      () => client.call("suggest", { word: "kato" }, { signal: controller.signal }),
      (err) => err instanceof PanGlossError && err.code === "cancelled",
    );

    await client.dispose();
    await client.dispose();
    assert.equal(freeCalls, 1);
    assert.equal(client.alive, false);
    await assert.rejects(
      () => client.call("suggest", { word: "kato" }),
      (err) => err instanceof PanGlossError && err.code === "disposed",
    );
  });

  it("falls back to call() when callWithCancel is absent and handles bad JSON", async () => {
    const transport = createWasmTransport({
      ready: () => makeReadyJson(),
      call: () => "{bad",
    });
    await transport.start();
    await assert.rejects(
      () => transport.send({ id: "1", op: "inventory" }),
      (err) => err instanceof PanGlossError && err.code === "bad_reply",
    );
  });

  it("rejects malformed ready() records and schema mismatches", async () => {
    const badType = createWasmTransport({
      ready: () => JSON.stringify({ type: "nope" }),
      call: () => "{}",
    });
    await assert.rejects(
      () => badType.start(),
      (err) => err instanceof PanGlossError && err.code === "bad_reply",
    );

    const badSchema = createWasmTransport({
      ready: () => makeReadyJson({ schemaVersion: 99 }),
      call: () => "{}",
    });
    await assert.rejects(
      () => badSchema.start(),
      (err) => err instanceof PanGlossError && err.code === "schema_mismatch",
    );
  });
});

describe("openWasmSession", () => {
  it("threads consumed builder instances across every input option", () => {
    const log = [];
    function makeBuilder(step) {
      return {
        addPack(bytes, lang) {
          log.push(["addPack", step, bytes.byteLength, lang]);
          return makeBuilder(step + 1);
        },
        addGrammarXml(xml, lang) {
          log.push(["addGrammarXml", step, xml, lang]);
          return makeBuilder(step + 1);
        },
        addDictionary(lang, aff, dic, pgdict, wordList) {
          log.push(["addDictionary", step, lang, aff, dic, pgdict, wordList]);
          return makeBuilder(step + 1);
        },
        withSources(json) {
          log.push(["withSources", step, json]);
          return makeBuilder(step + 1);
        },
        withTextPolicy(toml) {
          log.push(["withTextPolicy", step, toml]);
          return makeBuilder(step + 1);
        },
        withoutWorkLimits() {
          log.push(["withoutWorkLimits", step]);
          return makeBuilder(step + 1);
        },
        withWordMemCapMib(mib) {
          log.push(["withWordMemCapMib", step, mib]);
          return makeBuilder(step + 1);
        },
        withDocumentStatsLimits(maxBytes, maxDocs) {
          log.push(["withDocumentStatsLimits", step, maxBytes, maxDocs]);
          return makeBuilder(step + 1);
        },
        build() {
          log.push(["build", step]);
          return {
            ready: () => makeReadyJson(),
            call: () => JSON.stringify({ type: "result", id: "1", op: "inventory" }),
          };
        },
      };
    }

    const session = openWasmSession(
      { PanGlossSessionBuilder: function () { return makeBuilder(0); } },
      {
        packs: [new Uint8Array([1, 2, 3]), { bytes: new Uint8Array([4]), language: "und" }],
        grammarsXml: ["<hc/>", { xml: "<hc2/>", language: "eng" }],
        dictionaries: [
          { language: "fra", aff: "A", dic: "D", pgdictJson: "{}", wordList: "bonjour\n" },
        ],
        sourcesJson: "{}",
        textPolicyToml: "[case]\n",
        wordMemCapMib: 16,
        documentStatsLimits: { maxBytes: 1024, maxDocs: 4 },
      },
    );

    assert.equal(typeof session.ready, "function");
    assert.deepEqual(log, [
      ["addPack", 0, 3, null],
      ["addPack", 1, 1, "und"],
      ["addGrammarXml", 2, "<hc/>", null],
      ["addGrammarXml", 3, "<hc2/>", "eng"],
      ["addDictionary", 4, "fra", "A", "D", "{}", "bonjour\n"],
      ["withSources", 5, "{}"],
      ["withTextPolicy", 6, "[case]\n"],
      ["withWordMemCapMib", 7, 16],
      ["withDocumentStatsLimits", 8, 1024, 4],
      ["build", 9],
    ]);
  });

  it("refuses mutually exclusive withoutWorkLimits + wordMemCapMib and normalizes build errors", () => {
    assert.throws(
      () =>
        openWasmSession(
          { PanGlossSessionBuilder: class {} },
          { withoutWorkLimits: true, wordMemCapMib: 8 },
        ),
      (err) => err instanceof PanGlossError && err.code === "bad_request",
    );

    assert.throws(
      () =>
        openWasmSession(
          {
            PanGlossSessionBuilder: class {
              build() {
                throw { code: "bad_request", message: "invalid pack", details: { pos: 3 } };
              }
            },
          },
          {},
        ),
      (err) =>
        err instanceof PanGlossError &&
        err.code === "bad_request" &&
        err.message === "invalid pack" &&
        err.details?.pos === 3,
    );
  });
});
