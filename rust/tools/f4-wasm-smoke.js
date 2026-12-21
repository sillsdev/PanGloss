// Usage: from rust/, build the package and run:
//   bash tools/wasm-package.sh target/wasm-size && PANGLOSS_WASM_PACKAGE_DIR=target/wasm-size/node node tools/f4-wasm-smoke.js
// (Expects the reference grammars under ../samples/data — skips a grammar if absent.)
const fs = require("fs");
const path = require("path");

const ROOT = path.resolve(__dirname, "..");
const PKG_DIR = process.env.PANGLOSS_WASM_PACKAGE_DIR
  ? path.resolve(process.env.PANGLOSS_WASM_PACKAGE_DIR)
  : path.join(ROOT, "crates/pg-wasm/pkg");
const PKG = path.join(PKG_DIR, "pg_wasm.js");
const DATA = path.resolve(ROOT, "../samples/data");
const BINDING_FIXTURE = JSON.parse(fs.readFileSync(path.join(ROOT, "tools/fixtures/supplied-lexicon-binding.json"), "utf8"));
const { checkGeneratedWasmApi } = require("./check-wasm-api.js");

if (!fs.existsSync(PKG)) {
  console.error(`missing ${PKG}\nbuild first from rust/: bash tools/wasm-package.sh target/wasm-size (or set PANGLOSS_WASM_PACKAGE_DIR)`);
  process.exit(2);
}
const pkg = require(PKG);

function loadGrammar(xmlName) {
  const xmlPath = path.join(DATA, xmlName);
  if (!fs.existsSync(xmlPath)) return null;
  return new pkg.PanGlossGrammar(fs.readFileSync(xmlPath, "utf8"));
}
// One word's `check` answer through the browser's `call`, the same op `pangloss serve` answers.
function checkWord(runtime, word) {
  const response = JSON.parse(runtime.call(JSON.stringify({id: "1", op: "check", checks: [{word}]})));
  return response.type === "result" ? response.results[0] : response;
}

let failures = 0;
function check(name, cond, detail) {
  console.log(`${cond ? "PASS" : "FAIL"}  ${name}${detail ? "  -- " + detail : ""}`);
  if (!cond) failures++;
}
function expandRefs(value, fragments) {
  if (Array.isArray(value)) return value.map(v => expandRefs(v, fragments));
  if (value && typeof value === "object") {
    if (Object.keys(value).length === 1 && value.$ref) return expandRefs(fragments[value.$ref], fragments);
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, expandRefs(v, fragments)]));
  }
  return value;
}
function normalizeBinding(value, signature, key) {
  if (typeof value === "string") {
    if (value === signature) return "$signature";
    if (value.startsWith("pgl_")) return "$entry";
    if (key === "dateCreated" || key === "dateModified") return "$date";
    if (key === "grammarFingerprint" || key === "sourceGrammarFingerprint") return "$grammarFingerprint";
    return value;
  }
  if (Array.isArray(value)) return value.map(v => normalizeBinding(v, signature));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([k, v]) =>
    [k === signature ? "$signature" : k, normalizeBinding(v, signature, k === signature ? "$signature" : k)]));
  return value;
}
function captureError(action) {
  try { action(); return null; }
  catch (error) { return {code: error.code, message: error.message, details: error.details}; }
}
function canonical(value) {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") return `{${Object.keys(value).sort().map(k => `${JSON.stringify(k)}:${canonical(value[k])}`).join(",")}}`;
  return JSON.stringify(value);
}

function checkWasmAuthoredText() {
  const charsXml = BINDING_FIXTURE.grammarXml.replace(
    "</SegmentDefinitions>",
    '<SegmentDefinition id="e-acute"><Representations><Representation>é</Representation></Representations></SegmentDefinition>' +
      '<SegmentDefinition id="bang"><Representations><Representation>!</Representation></Representations></SegmentDefinition>' +
      "</SegmentDefinitions>",
  );
  const grammarXml = charsXml.replace(
    "</LexicalEntries>",
    '<LexicalEntry id="authored-e-acute" partOfSpeech="posN"><Allomorphs><Allomorph id="e-acute-root"><PhoneticShape>é</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>' +
      '<LexicalEntry id="authored-bang" partOfSpeech="posN"><Allomorphs><Allomorph id="bang-root"><PhoneticShape>!</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>' +
      "</LexicalEntries>",
  );
  const runtime = new pkg.PanGlossGrammar(grammarXml);
  const nfc = checkWord(runtime, "é");
  const nfd = checkWord(runtime, "e\u0301");
  const bang = checkWord(runtime, "!");
  // "!" has no letter, so the default no_letter rule (#1528) ignores it before the grammar is asked.
  check("WASM authored NFC/NFD roots are accepted and a letterless root is ignored by the default policy through call",
    nfc.status === "accepted" && nfd.status === "accepted" && bang.status === "ignored" && bang.ruleId === "policy.no-letter",
    JSON.stringify({nfc, nfd, bang}));
  check("WASM NFC and NFD spellings get the same verdict", canonical(nfc) === canonical(nfd), JSON.stringify({nfc, nfd}));
  const unknownCombining = checkWord(runtime, "e\u0300");
  check("WASM unknown combining mark rejects the whole word",
    unknownCombining.status !== "accepted" && JSON.stringify(unknownCombining).includes("invalid_shape"),
    JSON.stringify(unknownCombining));
}

// A staged `suggest`: `call(request, onPartial)` hands each `partial` frame to the callback and returns the final `result`; `call(request)` alone is unchanged.
// The smoke cannot force a partial (the browser build sends it at the search's first poll after firstAnswerMs), so any frame that arrives is checked and none is required.
function checkWasmStagedSuggest() {
  const xml = fs.readFileSync(path.join(ROOT, "crates/pg-service/tests/data/suggest-diacritic.xml"), "utf8");
  const request = {id: "7", op: "suggest", word: "kem", timeoutMs: 3000};
  const plain = JSON.parse(new pkg.PanGlossGrammar(xml).call(JSON.stringify(request)));
  check("call(request) with one argument answers one result without a stage",
    plain.type === "result" && plain.id === "7" && plain.stage === undefined, JSON.stringify(plain).slice(0, 160));
  const frames = [];
  const staged = JSON.parse(new pkg.PanGlossGrammar(xml).call(
    JSON.stringify({...request, firstAnswerMs: 1}), frame => frames.push(JSON.parse(frame))));
  check("call(request, onPartial) returns the final result at stage 2",
    staged.type === "result" && staged.id === "7" && staged.stage === 2, JSON.stringify(staged).slice(0, 160));
  check("every frame onPartial received is a suggest partial with the request id at stage 1",
    frames.every(f => f.type === "partial" && f.id === "7" && f.op === "suggest" && f.stage === 1), `${frames.length} frame(s)`);
  check("the final answer is the unstaged answer's suggestions",
    JSON.stringify(staged.results.map(g => g.suggestions)) === JSON.stringify(plain.results.map(g => g.suggestions)));
}

function checkWasmSpellingMarks() {
  const xml = fs.readFileSync(path.join(ROOT, "crates/pg-parse/tests/data/trace-family.xml"), "utf8");
  const marks = fs.readFileSync(path.join(ROOT, "crates/pg-service/tests/data/marks-trace-family.pgmarks.json"), "utf8");
  const request = JSON.stringify({id: "1", op: "check", checks: [{word: "vem"}]});
  const plain = JSON.parse(new pkg.PanGlossGrammar(xml).call(request));
  const marked = new pkg.PanGlossGrammar(xml).withSources(`{"spellingMarks":[${marks}]}`);
  const ready = JSON.parse(marked.ready());
  check("withSources: ready.spellingMarks[0].sourceSha256 present",
    Array.isArray(ready.spellingMarks) && typeof ready.spellingMarks[0].sourceSha256 === "string" && ready.spellingMarks[0].sourceSha256.length > 0);
  const answer = JSON.parse(marked.call(request));
  check("call honours the mark (accepted without marks, misspelled with)",
    plain.results[0].status === "accepted" && answer.results[0].status === "misspelled",
    `${plain.results[0].status} -> ${answer.results[0].status}`);
  const refused = captureError(() => new pkg.PanGlossGrammar(xml).withSources('{"packs":[]}'));
  check("withSources refusal is a typed error", refused && typeof refused.code === "string" && /withSources/.test(refused.message), JSON.stringify(refused));
}

function checkWasmDocumentStats() {
  const xml = fs.readFileSync(path.join(ROOT, "crates/pg-parse/tests/data/trace-family.xml"), "utf8");
  const runtime = new pkg.PanGlossGrammar(xml);
  const open = JSON.parse(runtime.call(JSON.stringify({
    id: "ds1",
    op: "documentStats",
    documentId: "d1",
    replace: "vem zzzz",
    include: "stats",
  })));
  check("WASM documentStats opens, counts and returns stats",
    open.type === "result" && open.open === true && open.coverage.state === "complete" && open.totals.tokens === 2 && open.stats.schema === "pangloss.morpheme-stats",
    JSON.stringify(open));
  const disabled = new pkg.PanGlossGrammar(xml).withDocumentStatsLimits(0, 0);
  const refused = JSON.parse(disabled.call(JSON.stringify({
    id: "ds2",
    op: "documentStats",
    documentId: "d1",
    replace: "vem",
  })));
  check("WASM withDocumentStatsLimits(0, 0) refuses explicitly with documents_full",
    refused.type === "error" && refused.code === "bad_request" && refused.reason === "documents_full",
    JSON.stringify(refused));
}

try {
  if (!process.env.PANGLOSS_WASM_PACKAGE_DIR) {
    checkGeneratedWasmApi(ROOT);
    console.log("generated JS/.d.ts API surface ok");
  }
  pkg.start();
  console.log("start() ok (module loaded, panic hook installed)");
  checkWasmAuthoredText();
  checkWasmSpellingMarks();
  checkWasmDocumentStats();
  checkWasmStagedSuggest();

  const runtime = new pkg.PanGlossGrammar(BINDING_FIXTURE.grammarXml);
  const catalog = runtime.classCatalog();
  const signature = catalog.signatures[0].id;
  const invalidAdd = captureError(() => runtime.addSuppliedEntry({stem: "", gloss: "", signatures: [signature]}));
  const gloss = runtime.setGlossLanguage({glossLanguage: BINDING_FIXTURE.glossLanguage});
  const added = runtime.addSuppliedEntry({stem: BINDING_FIXTURE.stem, gloss: BINDING_FIXTURE.gloss,
    signatures: [signature], expectedRevision: gloss.revision});
  const get = runtime.getSuppliedEntry(added.value.id);
  const list = runtime.listSuppliedEntries();
  const search = runtime.searchSuppliedEntries({query: "bee", signature, state: "active", pos: "posN"});
  const revisionConflict = captureError(() => runtime.updateSuppliedEntry({id: added.value.id, stem: "b",
    gloss: "letter bee", signatures: [signature], expectedRevision: "rev_0"}));
  const updated = runtime.updateSuppliedEntry({id: added.value.id, stem: BINDING_FIXTURE.stem,
    gloss: "letter bee", signatures: [signature], expectedRevision: added.revision});
  const authority = runtime.setEntryAuthority({id: added.value.id, authority: "supplied", expectedRevision: updated.revision});
  const exported = runtime.exportSuppliedLexicon();
  const matrix = runtime.classificationMatrix({stem: BINDING_FIXTURE.stem});
  const guideMatrix = structuredClone(matrix);
  guideMatrix.forms = [{id: "form-1", surface: "bs", predictions: [{signatureId: signature,
    derivations: [[{id: "rule-pl", label: "plural"}]]}]}];
  const guide = new pkg.ClassificationGuide(guideMatrix);
  const guideResult = {remaining: guide.remainingSignatures(), next: guide.nextForm(), useful: guide.allUsefulForms(),
    selection: guide.finalSelection()};
  guideResult.answer = guide.answer("form-1", "yes");
  guideResult.afterAnswer = guide.remainingSignatures();
  guideResult.undo = guide.undo();
  guideResult.invalidAnswer = captureError(() => guide.answer("missing", "yes"));
  const suppliedVerdict = checkWord(runtime, BINDING_FIXTURE.stem);
  const grammarVerdict = checkWord(runtime, "a");
  const removed = runtime.removeSuppliedEntry({id: added.value.id, expectedRevision: authority.revision});
  const imported = runtime.importSuppliedLexicon({document: exported});
  const afterImport = runtime.listSuppliedEntries();
  const cleared = runtime.clearSuppliedEntries({expectedRevision: imported.revision});
  const afterClear = runtime.listSuppliedEntries();
  const restored = runtime.importSuppliedLexicon({document: exported});
  const afterRestore = runtime.listSuppliedEntries();

  const caseRuntime = new pkg.PanGlossGrammar(BINDING_FIXTURE.grammarXml);
  const caseSignature = caseRuntime.classCatalog().signatures[0].id;
  const caseAdded = caseRuntime.addSuppliedEntry({stem: "B", gloss: "", signatures: [caseSignature]});
  const caseGet = caseRuntime.getSuppliedEntry(caseAdded.value.id);
  const caseList = caseRuntime.listSuppliedEntries();
  const caseSearch = caseRuntime.searchSuppliedEntries({query: "B"});
  const caseExport = caseRuntime.exportSuppliedLexicon();
  const transcript = {catalog, invalidAdd, setGlossLanguage: gloss, add: added, get, list, search,
    revisionConflict, update: updated, setAuthority: authority, export: exported,
    classificationMatrix: matrix, guide: guideResult,
    remove: removed, import: imported, afterImport,
    clear: cleared, afterClear, restore: restored, afterRestore,
    authoredCase: {add: caseAdded, get: caseGet, list: caseList, search: caseSearch, export: caseExport}};
  const normalized = normalizeBinding(transcript, signature);
  const expected = expandRefs(BINDING_FIXTURE.expectedTranscript, BINDING_FIXTURE.fragments);
  // The fixture's word verdicts are the C ABI's `hc_analyze_word_json` answers; the browser answers words through `call`, checked below.
  delete expected.analysis;
  delete expected.authoredCase.analysis;
  check("WASM check answers the supplied stem and a grammar word",
    suppliedVerdict.status === "accepted" && grammarVerdict.status === "accepted", JSON.stringify({suppliedVerdict, grammarVerdict}));
  const transcriptMatches = canonical(normalized) === canonical(expected);
  check("WASM/native full normalized JSON transcript", transcriptMatches,
    transcriptMatches ? undefined : JSON.stringify({normalized, expected}));

  const caseGloss = caseRuntime.setGlossLanguage({glossLanguage: "en", expectedRevision: caseAdded.revision});
  const caseUpdated = caseRuntime.updateSuppliedEntry({id: caseAdded.value.id, stem: "B", gloss: "updated capital bee",
    signatures: [caseSignature], expectedRevision: caseGloss.revision});
  check("WASM check follows the lexicon after a gloss-only edit", checkWord(caseRuntime, "B").status === "accepted" &&
    caseUpdated.revision !== caseAdded.revision);

  for (const [file, word] of [["indonesian-hc.xml", "ajar"], ["sena-hc.xml", "mbali"]]) {
    const sample = loadGrammar(file);
    if (sample) {
      const verdict = checkWord(sample, word);
      check(`${file} '${word}' is accepted through call`, verdict.status === "accepted", JSON.stringify(verdict));
    } else console.log(`SKIP  ${file} (sample data absent)`);
  }

  require("./wasm-session-smoke.js").run(pkg, check).then(() => {
    console.log(failures === 0 ? "\nF4 SMOKE: ALL PASS" : `\nF4 SMOKE: ${failures} FAILURE(S)`);
    process.exit(failures === 0 ? 0 : 1);
  }).catch((e) => {
    console.error("F4 SMOKE CRASHED:", e && e.stack ? e.stack : e);
    process.exit(2);
  });
} catch (e) {
  console.error("F4 SMOKE CRASHED:", e && e.stack ? e.stack : e);
  process.exit(2);
}
