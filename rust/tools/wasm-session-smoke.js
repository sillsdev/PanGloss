// Node smoke for `PanGlossSession` on the built wasm package: .pgpack with and without SCRN, packs beside dictionaries, refusals, and `callWithCancel`.
// Loaded by f4-wasm-smoke.js, which passes the package and its `check`. The packs under tools/fixtures/wasm-session are made by `pangloss pack` (see that folder's README).
const fs = require("fs");
const path = require("path");
const { Worker } = require("worker_threads");

const FIXTURES = path.join(__dirname, "fixtures/wasm-session");
const DICT = path.resolve(__dirname, "../crates/pg-service/tests/data/dict");
const pack = (name) => new Uint8Array(fs.readFileSync(path.join(FIXTURES, name)));
const call = (session, request, ...rest) => JSON.parse(session.call(JSON.stringify(request), ...rest));
const thrown = (action) => {
  try { action(); return null; } catch (error) { return error; }
};

function open(pkg, name, language) {
  return new pkg.PanGlossSessionBuilder().addPack(pack(name), language).build();
}
const words = (answer) => (answer.results[0].suggestions || []).map((s) => s.word);

// A worker that sets cancelView[0] after `delayMs`, while the caller is inside a synchronous `callWithCancel`.
function cancelLater(shared, delayMs) {
  return new Worker(
    "const {workerData:{shared,delayMs}}=require('worker_threads');const v=new Int32Array(shared);" +
      "const end=Date.now()+delayMs;while(Date.now()<end);Atomics.store(v,0,1);",
    { eval: true, workerData: { shared, delayMs } },
  );
}

async function run(pkg, check) {
  const screened = open(pkg, "screen.pgpack");
  const plain = open(pkg, "plain.pgpack");
  const refused = open(pkg, "refused.pgpack");
  const suggest = { id: "1", op: "suggest", word: "dax" };
  const suggestEdit2 = { id: "2", op: "suggest", word: "ddat" };
  const withScreen = call(screened, suggest);
  const withScreenEdit2 = call(screened, suggestEdit2);
  const without = call(plain, suggest);
  const withoutEdit2 = call(plain, suggestEdit2);
  check("session: a pack with SCRN suggests from its layers", withScreen.screen === "used" &&
    JSON.stringify(words(withScreen)) === '["da"]' && withScreenEdit2.maxEditsApplied === 2 &&
    words(withScreenEdit2).includes("dada"), JSON.stringify({ withScreen, withScreenEdit2 }));
  check("session: a pack without SCRN falls back to parse-and-filter", without.screen !== "used" &&
    JSON.stringify(words(without)) === '["da"]' && without.maxEditsApplied === 1 &&
    withoutEdit2.screen === "absent" && withoutEdit2.maxEditsApplied === 1 &&
    (withoutEdit2.results[0].suggestions || []).some((s) => s.word === "da" && s.edits === 2),
    JSON.stringify({ without, withoutEdit2 }));
  const far = call(plain, { id: "c", op: "classify", words: ["aaaa"], similarity: { enabled: true, maxCandidates: 256 } });
  check("session: without layers classify searches one edit only", far.results && far.results[0].bucket === "unknown",
    JSON.stringify(far));
  const refusedAnswer = call(refused, { id: "1", op: "suggest", word: "kemm" });
  check("session: a pack whose cascade build was refused opens and answers", refusedAnswer.type === "result" &&
    refusedAnswer.screen !== "used", JSON.stringify(refusedAnswer));
  const ready = JSON.parse(screened.ready());
  check("session: ready is the serve record", ready.type === "ready" && ready.schema === "pangloss.serve" &&
    ready.grammarId === screened.grammarId && ready.configHash === screened.configHash, JSON.stringify(ready).slice(0, 300));
  check("session: the screen op stays native-only", call(screened, { id: "s", op: "screen", words: ["da"] }).code === "unknown_op");

  const compressed = thrown(() => open(pkg, "screen-compressed.pgpack"));
  if (compressed === null) {
    const answer = call(open(pkg, "screen-compressed.pgpack"), suggest);
    check("session: a --compress pack answers like its uncompressed twin", answer.screen === "used" &&
      JSON.stringify(words(answer)) === JSON.stringify(words(withScreen)), JSON.stringify(answer));
  } else if ((process.env.PG_WASM_FEATURES || "").includes("pack-gzip")) {
    check("session: a pack-gzip build opens a --compress pack", false, `${compressed.code}: ${compressed.message}`);
  } else {
    check("session: a --compress pack is refused with a code naming the missing gzip check", compressed.code === "pack_container_invalid" &&
      /foma-gzip-check/.test(compressed.message), `${compressed.code}: ${compressed.message}`);
  }

  const multi = new pkg.PanGlossSessionBuilder().addPack(pack("screen.pgpack"), "aa").addPack(pack("plain.pgpack"), "bb").build();
  const multiReady = JSON.parse(multi.ready());
  const checked = call(multi, { id: "m", op: "check", checks: [{ word: "tada", languages: ["aa"] }, { word: "tada", languages: ["bb"] }] });
  check("session: two packs hold two languages", multiReady.grammars.length === 2 &&
    checked.results.every((r) => r.status === "accepted"), JSON.stringify(multiReady.grammars));

  const text = (name) => fs.readFileSync(path.join(DICT, name), "utf8");
  const spelled = new pkg.PanGlossSessionBuilder().addPack(pack("screen.pgpack"), "aa")
    .addDictionary("zz", text("zz.aff"), text("zz.dic"), text("zz.pgdict.json")).build();
  const dictionary = call(spelled, { id: "d", op: "suggest", word: "tabel", languages: ["zz"] });
  check("session: a dictionary pack suggests beside a grammar pack", dictionary.results[0].source === "dictionary" &&
    JSON.parse(spelled.ready()).dictionaries[0].language === "zz", JSON.stringify(dictionary));
  const checkDictionary = call(spelled, { id: "e", op: "check", checks: [{ word: "table", languages: ["zz"] }] });
  check("session: a dictionary pack checks", checkDictionary.results[0].status === "accepted", JSON.stringify(checkDictionary));

  const garbage = thrown(() => new pkg.PanGlossSessionBuilder().addPack(new Uint8Array([1, 2, 3])));
  check("session: bytes that are no pack throw a coded error", garbage && garbage.code === "pack_container_invalid", JSON.stringify(garbage));
  const none = thrown(() => new pkg.PanGlossSessionBuilder().build());
  check("session: no grammar throws bad_request", none && none.code === "bad_request", JSON.stringify(none));
  const clash = thrown(() => new pkg.PanGlossSessionBuilder().addPack(pack("screen.pgpack"), "zz")
    .addDictionary("zz", text("zz.aff"), text("zz.dic"), text("zz.pgdict.json")).build());
  check("session: one language, one spelling source", clash && /zz/.test(clash.message), JSON.stringify(clash));

  // callWithCancel: a flag set before the call, over an ArrayBuffer and a SharedArrayBuffer, and none.
  const checks = [];
  for (let i = 0; i < 300; i++) checks.push({ word: "da" + "ta".repeat(1 + (i % 5)) + (i % 7 ? "d" : "") });
  const big = { id: "c", op: "check", checks };
  const skipped = (answer) => answer.results.filter((r) => r.status === "skipped").length;
  for (const [label, buffer] of [["ArrayBuffer", new ArrayBuffer(4)], ["SharedArrayBuffer", new SharedArrayBuffer(4)]]) {
    const view = new Int32Array(buffer);
    view[0] = 1;
    const answer = JSON.parse(screened.callWithCancel(JSON.stringify(big), view));
    check(`callWithCancel: a ${label} flag set before the call cancels it cleanly`, answer.type === "result" &&
      answer.stopReason === "cancelled" && skipped(answer) === checks.length, JSON.stringify(answer).slice(0, 200));
    view[0] = 0;
    const open = JSON.parse(screened.callWithCancel(JSON.stringify(big), view));
    check(`callWithCancel: a clear ${label} flag changes nothing`, open.stopReason === undefined && skipped(open) === 0);
  }
  const noView = JSON.parse(screened.callWithCancel(JSON.stringify(big)));
  check("callWithCancel: no view is call", noView.stopReason === undefined && JSON.stringify(noView) === screened.call(JSON.stringify(big)));
  const empty = JSON.parse(screened.callWithCancel(JSON.stringify(big), new Int32Array(0)));
  check("callWithCancel: an empty view is a bad_request response", empty.type === "error" && empty.code === "bad_request", JSON.stringify(empty));
  const grammar = new pkg.PanGlossGrammar(fs.readFileSync(path.join(__dirname, "../crates/pg-parse/tests/data/trace-family.xml"), "utf8"));
  const cancelledView = new Int32Array(new SharedArrayBuffer(4));
  cancelledView[0] = 1;
  const grammarAnswer = JSON.parse(grammar.callWithCancel(JSON.stringify({ id: "g", op: "parse", word: "vem" }), cancelledView));
  check("callWithCancel: PanGlossGrammar takes a cancel view too", grammarAnswer.stopReason === "cancelled", JSON.stringify(grammarAnswer).slice(0, 200));

  // Mid-flight: a worker thread sets the flag while this thread is inside the call.
  const shared = new SharedArrayBuffer(4);
  // A second batch of other words for the timed run: the first run warms the session's word caches, so the same words again would finish before the flag lands.
  const batch = (prefix) => {
    const words = [];
    for (let i = 0; i < 40000; i++) words.push({ word: prefix + i.toString(3).replace(/0/g, "d").replace(/1/g, "t").replace(/2/g, "a") });
    return JSON.stringify({ id: "long", op: "check", checks: words });
  };
  const request = batch("da");
  const requestMid = batch("tt");
  const started = Date.now();
  const unbounded = JSON.parse(screened.callWithCancel(request, new Int32Array(new SharedArrayBuffer(4))));
  const fullMs = Date.now() - started;
  const worker = cancelLater(shared, Math.max(5, Math.floor(fullMs / 6)));
  const midStart = Date.now();
  const mid = JSON.parse(screened.callWithCancel(requestMid, new Int32Array(shared)));
  const midMs = Date.now() - midStart;
  await new Promise((resolve) => worker.on("exit", resolve));
  const histogram = (answer) => answer.results.reduce((h, r) => ({ ...h, [r.status]: (h[r.status] || 0) + 1 }), {});
  const unfinished = mid.results.length - (histogram(mid).accepted || 0) - (histogram(mid).misspelled || 0);
  const fullUnfinished = unbounded.results.length - (histogram(unbounded).accepted || 0) - (histogram(unbounded).misspelled || 0);
  check("callWithCancel: another thread's flag stops a running call", mid.stopReason === "cancelled" && unbounded.stopReason === undefined &&
    midMs < fullMs * 0.75 && unfinished > fullUnfinished,
  `cancelled ${midMs} ms of ${fullMs} ms; unfinished ${unfinished} vs ${fullUnfinished}; ${JSON.stringify(histogram(mid))}`);
}

module.exports = { run };
