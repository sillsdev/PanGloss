#!/usr/bin/env bash
# Builds the browser wasm the way a host ships it and checks its brotli size against tools/wasm-size-budget.json (#1267).
# Run from rust/. Needs wasm-bindgen-cli (version of Cargo.lock), wasm-opt (binaryen) and node on PATH.
#   bash tools/wasm-size-budget.sh [check|write|size]
set -euo pipefail
mode=${1:-check}
out=${PANGLOSS_WASM_SIZE_DIR:-target/wasm-size}
rm -rf "$out"; mkdir -p "$out"

cargo build --release --locked -p pg-wasm --target wasm32-unknown-unknown
# --remove-name-section drops the ~840 KB of function names; the host never reads them.
wasm-bindgen target/wasm32-unknown-unknown/release/pg_wasm.wasm --target web --remove-name-section --out-dir "$out"
cp "$out/pg_wasm_bg.wasm" "$out/unoptimized.wasm"
# -O1, not -Oz: measured on the transferred size, -Oz shrinks raw bytes 7% but grows brotli 2.6% (1,249,281 -> 1,282,002); -Os and -O2 also grow it, -O1 trims it 0.6% (#1267).
wasm-opt -O1 --enable-bulk-memory --enable-sign-ext --enable-nontrapping-float-to-int \
  --enable-mutable-globals --enable-reference-types --enable-multivalue \
  "$out/unoptimized.wasm" -o "$out/pg_wasm_bg.wasm"

echo "before wasm-opt:"; node tools/wasm-size-budget.js size "$out/unoptimized.wasm"
echo "shipped (after wasm-opt -O1):"; node tools/wasm-size-budget.js "$mode" "$out/pg_wasm_bg.wasm"
