#!/usr/bin/env bash
# Builds the browser wasm package a host ships: release build, wasm-bindgen with the name section removed, wasm-opt -O1 (#1267).
# The release workflow, the CI size budget and the smoke all use this one script. The release adds PG_WASM_FEATURES=pack-gzip,
# so its bytes differ from the default-feature build that CI measures.
# Run from rust/. Needs wasm-bindgen-cli (version of Cargo.lock), wasm-opt (binaryen 132) and node on PATH.
#   bash tools/wasm-package.sh <out-dir>     writes <out-dir>/web (ES module package) and <out-dir>/node (CommonJS glue, same wasm)
#   PG_WASM_FEATURES=pack-gzip ...           optionally passes --features "$PG_WASM_FEATURES" to cargo build
set -euo pipefail
out=${1:?usage: wasm-package.sh <out-dir>}
want_binaryen=132

# A missing wasm-opt fails the build instead of shipping an unoptimised wasm that the size budget would then measure as if it were the release.
wasm_opt=$(command -v wasm-opt || true)
if [[ -z "$wasm_opt" && -n "${HOME:-}" && -x "$HOME/.local/binaryen/node_modules/binaryen/bin/wasm-opt" ]]; then
  wasm_opt="$HOME/.local/binaryen/node_modules/binaryen/bin/wasm-opt"
fi
if [[ -z "$wasm_opt" ]]; then
  echo "wasm-opt is required: npm install --prefix ~/.local/binaryen binaryen@${want_binaryen}.0.0 and put ~/.local/binaryen/node_modules/binaryen/bin on PATH" >&2
  exit 1
fi
have=$("$wasm_opt" --version | sed -n 's/.*version \([0-9]*\).*/\1/p')
[[ "$have" == "$want_binaryen" ]] || { echo "wasm-opt version $have found, binaryen $want_binaryen required (the size budget is measured with it)" >&2; exit 1; }
command -v wasm-bindgen >/dev/null || { echo "wasm-bindgen is required: cargo install wasm-bindgen-cli --version 0.2.126 --locked" >&2; exit 1; }

rm -rf "$out"; mkdir -p "$out"
if [[ -n "${PANGLOSS_WASM_RAW:-}" ]]; then
  raw=$PANGLOSS_WASM_RAW
  [[ -f "$raw" ]] || { echo "PANGLOSS_WASM_RAW does not exist: $raw" >&2; exit 1; }
else
  extra_features=()
  if [[ -n "${PG_WASM_FEATURES:-}" ]]; then
    extra_features=(--features "$PG_WASM_FEATURES")
  fi
  cargo build --release --locked -p pg-wasm --target wasm32-unknown-unknown ${extra_features[@]+"${extra_features[@]}"}
  raw=${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/pg_wasm.wasm
fi
# --remove-name-section drops about 840 KB of function names; the host never reads them.
wasm-bindgen "$raw" --target web --remove-name-section --out-dir "$out/web"
wasm-bindgen "$raw" --target nodejs --remove-name-section --out-dir "$out/node"
cmp "$out/web/pg_wasm_bg.wasm" "$out/node/pg_wasm_bg.wasm" || { echo "web and node wasm differ before wasm-opt" >&2; exit 1; }
cp "$out/web/pg_wasm_bg.wasm" "$out/unoptimized.wasm"
# -O1, not -Oz: on the transferred size -Oz shrinks raw bytes 7% but grows brotli 2.6% (1,249,281 -> 1,282,002); -Os and -O2 also grow it, -O1 trims it 0.6%.
"$wasm_opt" -O1 --enable-bulk-memory --enable-sign-ext --enable-nontrapping-float-to-int \
  --enable-mutable-globals --enable-reference-types --enable-multivalue \
  "$out/unoptimized.wasm" -o "$out/web/pg_wasm_bg.wasm"
cp "$out/web/pg_wasm_bg.wasm" "$out/node/pg_wasm_bg.wasm"
# The English word-form table is for the compiler only; its header line marks it.
if grep -aq 'PanGloss English word-form exceptions' "$out/web/pg_wasm_bg.wasm"; then
  echo "the wasm holds the English word-form table, which only the compiler may carry" >&2
  exit 1
fi
