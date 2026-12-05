# Rust toolchain pin

The compiler version is pinned to an exact release so sccache and rust-cache keys survive between Rust releases. A
floating `stable` changes the compiler hash on every release and invalidates every cached crate (the CoW lead measured a
56.6% sccache hit rate under it).

**One source of truth:** `channel` in `rust/rust-toolchain.toml`. Local builds (rustup) read it directly. Every workflow
installs Rust through `.github/actions/rust-toolchain`, which reads that same `channel` and passes it to
`dtolnay/rust-toolchain@master`; no workflow names a version. Cache keys follow the toolchain file: `rust-ci` and
`cache-warm` already trigger on it, and rust-cache keys on the rustc version.

**To bump:** edit `channel` in `rust/rust-toolchain.toml` to the new exact `x.y.z`, run `rustup show` locally, and run
`pwsh rust/tools/pg.ps1 -Mode check`. Raise `rust-version` in `rust/Cargo.toml` only if the code now needs it (the MSRV may
trail the pin, never exceed it). Merging on main re-warms the caches once.

**Guard:** `rust/tools/rust-toolchain-guard.sh` (run in the Rust lint gate) fails on a non-exact channel, a second
`rust-toolchain` file, a workflow that installs Rust without the local action, or an MSRV newer than the pin.
