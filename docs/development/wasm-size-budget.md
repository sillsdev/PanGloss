# Browser wasm size budget

The browser wasm (`pg-wasm`) is built by `rust/tools/wasm-package.sh`: release build, `wasm-bindgen --remove-name-section`, then `wasm-opt -O1` (binaryen 132). The Release workflow publishes that package as `pangloss-wasm.tgz`, and the `wasm-js-smoke` CI job builds the same package, runs `rust/tools/f4-wasm-smoke.js` on it and fails when its brotli q11 size is over `rust/tools/wasm-size-budget.json`.

Why `-O1`: measured on brotli size, `-Oz` shrinks raw bytes 7% but grows the compressed size 2.6%; `-O1` is the smallest compressed result. A missing or wrong-version `wasm-opt` fails the build with an install hint, so no unoptimised wasm is shipped or measured by accident.

Locally (from `rust/`, with `wasm-bindgen`, `wasm-opt` and `node` on PATH): `bash tools/wasm-size-budget.sh check`.

## Raising the budget on purpose

1. Run `bash tools/wasm-size-budget.sh write` from `rust/`. It stores the current brotli size plus 1% in `rust/tools/wasm-size-budget.json`.
2. Commit the JSON and state the reason for the growth in the PR description.

The 1% margin (about 12 KB) is small: a rustc, `wasm-bindgen` or binaryen bump can trip it. Rebuild the budget in that PR and say which tool moved it.
