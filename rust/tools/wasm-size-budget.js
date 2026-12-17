// Brotli size gate for the shipped browser wasm (#1267, #1420).
//   node tools/wasm-size-budget.js check <file.wasm>   fail when brotli(file) > the budget or a growing build leaves < 0.5% headroom
//   node tools/wasm-size-budget.js write <file.wasm>   store the current size plus the 2% margin as the new budget
//   node tools/wasm-size-budget.js size  <file.wasm>   print raw and brotli sizes
// The budget lives in tools/wasm-size-budget.json (override with WASM_SIZE_BUDGET_FILE). To raise it on purpose:
// build the wasm the way tools/wasm-size-budget.sh does (docs/development/wasm-size-budget.md), run `write`, and state the reason for the growth in the PR description.
const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

const BUDGET_FILE = process.env.WASM_SIZE_BUDGET_FILE || path.join(__dirname, "wasm-size-budget.json");
const MARGIN = 0.02;
const MIN_HEADROOM = 0.005;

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
if (!["check", "write", "size"].includes(mode) || !file) {
  console.error("usage: wasm-size-budget.js check|write|size <file.wasm>");
  process.exit(2);
}
const raw = fs.readFileSync(file);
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
  console.log(`ok: ${pct}% of the ${brotliBytes} byte budget (${headroom} bytes headroom)`);
}
