# Developing PanGloss

## Layout

- `rust/`: the engine workspace (crate map in [`rust/README.md`](../../rust/README.md)). Key crates:
  `pg-grammar` (XML/snapshot to `Grammar`), `pg-fwdata` + `pg-snapshot` (FieldWorks import), `pg-load` (the one source-to-`Grammar` entry: sniff, import, validate, compile),
  `pg-foma` (lexc emit, FST propose, confirm orchestration), `pg-parse`/`pg-rules`/`pg-fst`
  (the HermitCrab engine, used both standalone and as the confirmer), `pg-cli` (the `pangloss`
  binary), `pg-wasm` (browser build). `pg-foma` pins the official `foma` crate (crates.io,
  [divvun/foma-rs](https://github.com/divvun/foma-rs)) directly. The wasm32 `SystemTime::now()`
  abort this repo used to work around with an in-tree vendored copy is fixed upstream as of 0.4.0.
- `conformance/`: the pinned clone of `sillsdev/fieldworks-parser-conformance` (the conformance
  suite), fetched at the commit in `conformance.commit` by `rust/tools/conformance.ps1`; gitignored.
- `machine/`: the `sillsdev/machine` submodule, pinned for the C# `hc.dll` founding oracle that
  replays the suite. It no longer holds the fixtures.
- `samples/data/`: reference grammars (for example Amharic, Indonesian, Sena, Aweti and Mbugwe; the
  set varies by machine). They are local-only and gitignored, because real language data is not
  committed. The test suite skips corpus tests when they are absent.
- `docs/`: active plans (`docs/fst-plan/`, `docs/fwdata-import-plan.md`, `docs/superpowers/specs/`),
  the port audit (`docs/hermitcrab-rust-port-audit.md`), and historical planning documents under
  `docs/history/`.

## Building

```
cd rust
cargo build --release
cargo test
cargo clippy --workspace --all-targets
```

On Windows the MSVC toolchain (`x86_64-pc-windows-msvc`) is required.

On a machine running many parallel worktrees (for example `.claude/worktrees/*`), use
`rust/tools/build.ps1` and `rust/tools/test.ps1` (PowerShell) instead of calling `cargo` directly.
They redirect `CARGO_TARGET_DIR` off the system drive, wire in `sccache` and `cargo-nextest` when
installed, and gate concurrent builds across worktrees so many agents building at once do not
thrash the machine. See the doc comment at the top of each script.

## Other guides

- [`agent-build-loop.md`](agent-build-loop.md): the build and test loop for agents.
- [`releasing.md`](releasing.md): cutting a release.
- [`../development-workflow.md`](../development-workflow.md): PR and Jira guidance.
