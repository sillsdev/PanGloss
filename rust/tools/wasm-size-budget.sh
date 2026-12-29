#!/usr/bin/env bash
# Builds the shipped browser wasm (tools/wasm-package.sh), checks that it links no snapshot compiler, runs the f4 smoke on it, and checks its brotli size against tools/wasm-size-budget.json (#1267).
# Run from rust/.   bash tools/wasm-size-budget.sh [check|write|size]
set -euo pipefail
mode=${1:-check}
out=target/wasm-size
bash tools/wasm-package.sh "$out"
# cargo's own output, which still has the function names that wasm-bindgen removes.
node tools/wasm-size-budget.js guard "${PANGLOSS_WASM_RAW:-${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/pg_wasm.wasm}"
echo "before wasm-opt:"; node tools/wasm-size-budget.js size "$out/unoptimized.wasm"
echo "f4 smoke on the optimised wasm:"; PANGLOSS_WASM_PACKAGE_DIR="$out/node" node tools/f4-wasm-smoke.js
echo "shipped (after wasm-opt -O1):"; node tools/wasm-size-budget.js "$mode" "$out/web/pg_wasm_bg.wasm"
