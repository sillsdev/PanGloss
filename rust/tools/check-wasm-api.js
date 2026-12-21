const fs = require("fs");
const path = require("path");

const EXPECTED = {
  ClassificationGuide: {
    allUsefulForms: "allUsefulForms\\(\\): any;",
    answer: "answer\\(form_id: string, judgment: any\\): any;",
    finalSelection: "finalSelection\\(\\): any;",
    matrix: "matrix\\(\\): any;",
    nextForm: "nextForm\\(\\): any;",
    remainingSignatures: "remainingSignatures\\(\\): any;",
    undo: "undo\\(\\): boolean;",
  },
  PanGlossGrammar: {
    addSuppliedEntry: "addSuppliedEntry\\(request: any\\): any;",
    call: "call\\(request_json: string, on_partial\\?: Function \\| null\\): string;",
    callWithCancel: "callWithCancel\\(request_json: string, cancel_view\\?: Int32Array \\| null, on_partial\\?: Function \\| null\\): string;",
    classCatalog: "classCatalog\\(\\): any;",
    classificationMatrix: "classificationMatrix\\(request: any\\): any;",
    clearSuppliedEntries: "clearSuppliedEntries\\(request: any\\): any;",
    exportSuppliedLexicon: "exportSuppliedLexicon\\(\\): any;",
    getSuppliedEntry: "getSuppliedEntry\\(id: string\\): any;",
    importSuppliedLexicon: "importSuppliedLexicon\\(request: any\\): any;",
    listSuppliedEntries: "listSuppliedEntries\\(\\): any;",
    ready: "ready\\(\\): string;",
    removeSuppliedEntry: "removeSuppliedEntry\\(request: any\\): any;",
    searchSuppliedEntries: "searchSuppliedEntries\\(request: any\\): any;",
    setEntryAuthority: "setEntryAuthority\\(request: any\\): any;",
    setGlossLanguage: "setGlossLanguage\\(request: any\\): any;",
    updateSuppliedEntry: "updateSuppliedEntry\\(request: any\\): any;",
    withDocumentStatsLimits: "withDocumentStatsLimits\\(max_bytes: number, max_docs: number\\): PanGlossGrammar;",
    withSources: "withSources\\(sources_json: string\\): PanGlossGrammar;",
  },
  PanGlossSession: {
    call: "call\\(request_json: string, on_partial\\?: Function \\| null\\): string;",
    callWithCancel: "callWithCancel\\(request_json: string, cancel_view\\?: Int32Array \\| null, on_partial\\?: Function \\| null\\): string;",
    ready: "ready\\(\\): string;",
  },
  PanGlossSessionBuilder: {
    addDictionary: "addDictionary\\(language: string, aff: string, dic: string, pgdict_json: string, word_list\\?: string \\| null\\): PanGlossSessionBuilder;",
    addGrammarXml: "addGrammarXml\\(xml: string, language_override\\?: string \\| null\\): PanGlossSessionBuilder;",
    addPack: "addPack\\(bytes: Uint8Array, language_override\\?: string \\| null\\): PanGlossSessionBuilder;",
    build: "build\\(\\): PanGlossSession;",
    withDocumentStatsLimits: "withDocumentStatsLimits\\(max_bytes: number, max_docs: number\\): PanGlossSessionBuilder;",
    withSources: "withSources\\(sources_json: string\\): PanGlossSessionBuilder;",
    withTextPolicy: "withTextPolicy\\(text_policy_toml: string\\): PanGlossSessionBuilder;",
    withWordMemCapMib: "withWordMemCapMib\\(mib: number\\): PanGlossSessionBuilder;",
    withoutWorkLimits: "withoutWorkLimits\\(\\): PanGlossSessionBuilder;",
  },
};
const LEGACY = ["candidateClasses", "disambiguatingForms", "applyUserLexicon"];

function checkGeneratedWasmApi(root, pkgDir) {
  const targetDir = pkgDir || process.env.PANGLOSS_WASM_PACKAGE_DIR;
  const pkg = targetDir ? path.resolve(targetDir) : path.join(root, "crates/pg-wasm/pkg");
  const jsPath = path.join(pkg, "pg_wasm.js");
  const dtsPath = path.join(pkg, "pg_wasm.d.ts");
  const wasmPath = path.join(pkg, "pg_wasm_bg.wasm");
  for (const file of [jsPath, dtsPath, wasmPath]) {
    if (!fs.existsSync(file)) throw new Error(`missing generated binding: ${file}`);
  }
  const sourceMtime = Math.max(
    fs.statSync(path.join(root, "crates/pg-wasm/src/lib.rs")).mtimeMs,
    fs.statSync(path.join(root, "crates/pg-wasm/Cargo.toml")).mtimeMs,
  );
  for (const file of [jsPath, dtsPath, wasmPath]) {
    if (fs.statSync(file).mtimeMs < sourceMtime) {
      throw new Error(`stale generated binding: ${file}; run tools/wasm-package.sh or wasm-bindgen first`);
    }
  }
  const js = fs.readFileSync(jsPath, "utf8");
  const dts = fs.readFileSync(dtsPath, "utf8");
  function classBody(text, declaration) {
    const start = text.indexOf(`${declaration} `);
    if (start < 0) throw new Error(`missing generated class ${declaration}`);
    const open = text.indexOf("{", start);
    let depth = 0;
    for (let i = open; i < text.length; i++) {
      if (text[i] === "{") depth++;
      if (text[i] === "}" && --depth === 0) return text.slice(open + 1, i);
    }
    throw new Error(`unterminated generated class ${declaration}`);
  }
  for (const [className, methods] of Object.entries(EXPECTED)) {
    const dtsClass = classBody(dts, `export class ${className}`);
    const jsClass = classBody(js, `class ${className}`);
    for (const [method, signature] of Object.entries(methods)) {
      if (!new RegExp(signature).test(dtsClass)) throw new Error(`bad/missing .d.ts signature: ${className}.${method}`);
      if (!new RegExp(`\\n    ${method}\\(`).test(jsClass)) throw new Error(`missing generated JS method: ${className}.${method}`);
    }
  }
  for (const legacy of LEGACY) {
    if (js.includes(legacy) || dts.includes(legacy)) throw new Error(`legacy generated API remains: ${legacy}`);
  }
}

module.exports = { checkGeneratedWasmApi };

if (require.main === module) {
  checkGeneratedWasmApi(path.resolve(__dirname, ".."), process.argv[2]);
  console.log("WASM generated JS/.d.ts API: PASS");
}
