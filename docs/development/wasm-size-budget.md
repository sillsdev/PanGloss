# Browser wasm size budget

The browser wasm (`pg-wasm`) is built by `rust/tools/wasm-package.sh`: `wasm-release` build, `wasm-bindgen --remove-name-section`, then `wasm-opt -O1` (binaryen 132). The Release workflow publishes that package as `pangloss-wasm.tgz`, and the `wasm-js-smoke` CI job builds the same package, runs `rust/tools/f4-wasm-smoke.js` on it and fails when its brotli q11 size exceeds `brotliBytes` in `rust/tools/wasm-size-budget.json`, or when a build that grew above `measuredBrotliBytes` leaves less than 0.5% headroom.

Why `-O1`: measured on brotli size, `-Oz` shrinks raw bytes 7% but grows the compressed size 2.6%; `-O1` is the smallest compressed result. A missing or wrong-version `wasm-opt` fails the build with an install hint, so no unoptimised wasm is shipped or measured by accident.

Locally (from `rust/`, with `wasm-bindgen`, `wasm-opt` and `node` on PATH): `bash tools/wasm-size-budget.sh check`.

## Which crates build for size

`[profile.wasm-release]` in `rust/Cargo.toml` inherits `release` (so fat LTO and `panic = "unwind"`), sets `opt-level = "s"`, and keeps at `3` the crates a word passes through while it is parsed, checked or classified. Native builds use `release` and are unaffected. To change the list, compare both the brotli size and the CPU time of `parse`, `check` and `classify` (with `similarity` on, which is where `pg-service` costs most) in node, over alternating runs of the two packages.

## Raising the budget on purpose

1. Run `bash tools/wasm-size-budget.sh write` from `rust/`. It stores the current brotli size plus 2% in `rust/tools/wasm-size-budget.json`, along with `measuredBrotliBytes`.
2. Commit the JSON and state the reason for the growth in the PR description.

The 2% write margin (~25 KB at 1.25 MB) gives concurrent PRs room to land without colliding on the cap. `check` also enforces a 0.5% minimum-headroom ratchet: if a build grows past `measuredBrotliBytes` and leaves fewer than `ceil(measuredBrotliBytes * 0.005)` bytes of headroom under `brotliBytes`, `check` fails so the growing PR refreshes the baseline instead of exhausting headroom for downstream PRs. Non-growing builds (`brotli <= measuredBrotliBytes`) are never failed by the headroom floor. A rustc, `wasm-bindgen` or binaryen bump can still trip the margin; rebuild the budget in that PR and say which tool moved it.
