// Brotli size gate for the shipped browser wasm (#1267, #1420).
//   node tools/wasm-size-budget.js check <file.wasm>   fail when brotli(file) > the budget or a growing build leaves < 0.5% headroom; warn when headroom < 25 KiB or growth > 10 KiB above baseline
//   node tools/wasm-size-budget.js write <file.wasm>   store the current size plus the 2% margin as the new budget
//   node tools/wasm-size-budget.js size  <file.wasm>   print raw and brotli sizes
//   node tools/wasm-size-budget.js guard <file.wasm>   fail when a build that still has function names links the snapshot compiler (#1905)
// The budget lives in tools/wasm-size-budget.json (override with WASM_SIZE_BUDGET_FILE). To raise it on purpose:
// build the wasm the way tools/wasm-size-budget.sh does (docs/development/wasm-size-budget.md), run `write`, and state the reason for the growth in the PR description.
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

const BUDGET_FILE = process.env.WASM_SIZE_BUDGET_FILE || path.join(__dirname, "wasm-size-budget.json");
const MARGIN = 0.02;
const MIN_HEADROOM = 0.005;
const WARN_HEADROOM_BYTES = 25600;
const WARN_GROWTH_BYTES = 10240;
// Module paths as they appear inside mangled function names: the compiler's, and the XML loader every build links.
const COMPILER_SYMBOL = "10pg_grammar7compile8pipeline";
const LOADER_SYMBOL = "10pg_grammar4load";
const COMPILER_SOURCE = path.join(__dirname, "..", "crates", "pg-grammar", "src", "compile", "pipeline.rs");

function brotliSize(buf) {
  return zlib.brotliCompressSync(buf, {
    params: {
      [zlib.constants.BROTLI_PARAM_QUALITY]: 11,
      [zlib.constants.BROTLI_PARAM_LGWIN]: 24,
      [zlib.constants.BROTLI_PARAM_SIZE_HINT]: buf.length,
    },
  }).length;
}

const [mode, file] = process.argv.slice(2);
if (!["check", "write", "size", "guard"].includes(mode) || !file) {
  console.error("usage: wasm-size-budget.js check|write|size|guard <file.wasm>");
  process.exit(2);
}
const raw = fs.readFileSync(file);
function fail(message) {
  console.error(`FAIL: ${message}`);
  process.exit(1);
}
function warn(message) {
  if (process.env.GITHUB_ACTIONS === "true") {
    console.log(`::warning::${message}`);
  } else {
    console.warn(`WARNING: ${message}`);
  }
}
if (mode === "guard") {
  if (!fs.existsSync(COMPILER_SOURCE)) fail(`${COMPILER_SOURCE} is gone, so the compiler guard looks for a module that no longer exists; update COMPILER_SYMBOL.`);
  if (!raw.includes(LOADER_SYMBOL)) fail(`${file} has no function names (${LOADER_SYMBOL} is absent), so the compiler guard cannot see what it links.`);
  if (raw.includes(COMPILER_SYMBOL)) fail(`${file} links the snapshot compiler (pg_grammar::compile::pipeline), which no browser call can reach (#1905). A host that reads HermitCrab XML calls pg_load::load_hc_xml, not pg_load::load.`);
  console.log(`ok: ${file} does not link the snapshot compiler`);
  process.exit(0);
}
const brotli = brotliSize(raw);
console.log(`${file}: raw ${raw.length} bytes, brotli q11 ${brotli} bytes`);

if (mode === "write") {
  const budget = { brotliBytes: Math.ceil(brotli * (1 + MARGIN)), measuredBrotliBytes: brotli, measuredRawBytes: raw.length };
  fs.writeFileSync(BUDGET_FILE, `${JSON.stringify(budget, null, 2)}\n`);
  console.log(`wrote ${BUDGET_FILE}: budget ${budget.brotliBytes}`);
} else if (mode === "check") {
  const { brotliBytes, measuredBrotliBytes } = JSON.parse(fs.readFileSync(BUDGET_FILE, "utf8"));
  const pct = ((brotli / brotliBytes) * 100).toFixed(1);
  if (brotli > brotliBytes) {
    console.error(`FAIL: brotli ${brotli} exceeds the budget ${brotliBytes} by ${brotli - brotliBytes} bytes. If the growth is intended, run \`node tools/wasm-size-budget.js write ${file}\` and say why in the PR description.`);
    process.exit(1);
  }
  const headroom = brotliBytes - brotli;
  if (typeof measuredBrotliBytes === "number" && brotli > measuredBrotliBytes) {
    const minHeadroom = Math.ceil(measuredBrotliBytes * MIN_HEADROOM);
    if (headroom < minHeadroom) {
      console.error(`FAIL: brotli ${brotli} grew above baseline ${measuredBrotliBytes} (+${brotli - measuredBrotliBytes} bytes) and leaves only ${headroom} bytes headroom under budget ${brotliBytes} (minimum ${minHeadroom} bytes). Run \`node tools/wasm-size-budget.js write ${file}\` to refresh the baseline and say why in the PR description.`);
      process.exit(1);
    }
  }
  if (headroom < WARN_HEADROOM_BYTES) {
    warn(`brotli headroom is ${headroom} bytes (< ${WARN_HEADROOM_BYTES} bytes / 25 KiB) under budget ${brotliBytes}; refresh or trim before hitting the cliff.`);
  }
  if (typeof measuredBrotliBytes === "number" && brotli - measuredBrotliBytes > WARN_GROWTH_BYTES) {
    warn(`brotli ${brotli} exceeds baseline ${measuredBrotliBytes} by ${brotli - measuredBrotliBytes} bytes (> ${WARN_GROWTH_BYTES} bytes / 10 KiB); check for accidental bloat.`);
  }
  console.log(`ok: ${pct}% of the ${brotliBytes} byte budget (${headroom} bytes headroom)`);
}
