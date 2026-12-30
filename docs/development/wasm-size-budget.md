# Browser wasm size budget

The browser wasm (`pg-wasm`) is built by `rust/tools/wasm-package.sh`: release build, `wasm-bindgen --remove-name-section`, then `wasm-opt -O1` (binaryen 132). `release.yml` publishes the `pack-gzip` build (`pangloss-wasm-web.tar.gz`) after running `wasm-size-budget.js guard` and `rust/tools/f4-wasm-smoke.js`. The `wasm-js-smoke` CI job builds the default-feature package, runs `wasm-size-budget.js guard` and `rust/tools/f4-wasm-smoke.js` on it, and fails when its brotli q11 size exceeds `brotliBytes` in `rust/tools/wasm-size-budget.json` (while warning when headroom gets tight).

Why `-O1`: measured on brotli size, `-Oz` shrinks raw bytes 7% but grows the compressed size 2.6%; `-O1` is the smallest compressed result. A missing or wrong-version `wasm-opt` fails the build with an install hint, so no unoptimised wasm is shipped or measured by accident.

Locally (from `rust/`, with `wasm-bindgen`, `wasm-opt` and `node` on PATH): `bash tools/wasm-size-budget.sh check`.

## No snapshot compiler

No browser call takes a FieldWorks project or snapshot, so both `wasm-size-budget.sh` and `release.yml`'s `pack-gzip` build also fail when cargo's wasm, read before `wasm-bindgen` removes the function names, links any guarded snapshot-compiler symbol (`pg_grammar::compile::pipeline`, `entry::compile_project`, `lexicon`, `affixes`, `rules`, `templates`, `compile_project`, or `pg_load::load::compile_snapshot`, #1905). `pg-service` reaches HermitCrab XML through `pg_load::load_hc_xml`; `pg_load::load` takes every source kind, so calling it links the compiler.

## Raising the budget on purpose

1. Run `bash tools/wasm-size-budget.sh write` from `rust/`. It stores the current brotli size plus 20% in `rust/tools/wasm-size-budget.json`, along with `measuredBrotliBytes`.
2. Commit the JSON and state the reason for the growth in the PR description.

The 20% write margin gives concurrent PRs ample room to land without stalling the merge queue on routine feature and fix growth, while still catching accidental multi-megabyte bloat (and the snapshot-compiler symbol guard remains a hard failure). A rustc, `wasm-bindgen` or binaryen bump can still shift the baseline; rebuild the budget in that PR and say which tool moved it.
