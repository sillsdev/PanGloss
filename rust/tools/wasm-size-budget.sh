#!/usr/bin/env bash
# Builds the shipped browser wasm (tools/wasm-package.sh), runs the f4 smoke on it, and checks its brotli size against tools/wasm-size-budget.json (#1267).
# Run from rust/.   bash tools/wasm-size-budget.sh [check|write|size]
set -euo pipefail
mode=${1:-check}
out=${PANGLOSS_WASM_SIZE_DIR:-target/wasm-size}
bash tools/wasm-package.sh "$out"
echo "before wasm-opt:"; node tools/wasm-size-budget.js size "$out/unoptimized.wasm"
echo "f4 smoke on the optimised wasm:"; PANGLOSS_WASM_PACKAGE_DIR="$out/node" node tools/f4-wasm-smoke.js
echo "shipped (after wasm-opt -O1):"; node tools/wasm-size-budget.js "$mode" "$out/web/pg_wasm_bg.wasm"
