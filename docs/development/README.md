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

Run the idempotent setup script once per clone (it sets `git config core.hooksPath .githooks`, installs cached `packages/service-types` dependencies when `npm` is present, and checks `cargo`, `rustfmt`, `pwsh`, `node`, `npm`, and `sha256sum`):

```
bash rust/tools/setup.sh
```

The tracked `.githooks/pre-commit` hook formats staged Rust files (edition 2021, without touching unstaged hunks or sibling modules; partially staged files fail if their staged blob is unformatted), runs `rust/tools/gen-service-types.sh` (via `stile run --class normal` when available and not already admitted) when `rust/crates/pg-service/*` is staged, and runs `gen-service-types.sh --ts-only` when only a schema file or `packages/service-types/index.d.ts` is staged (refusing if `pg-service` or any generated output has unstaged edits). `.stile/on-worktree-new` and `rust/tools/pg.ps1` (outside `doctor`/`gc`/CI) set `core.hooksPath` when locally unset, respecting an explicit `""` opt-out, and `pg.ps1 -Mode check` runs `gen-service-types.sh --check` on Linux when service contract files changed.

```
cd rust
cargo build --release
cargo test
cargo clippy --workspace --all-targets
```

On Windows the MSVC toolchain (`x86_64-pc-windows-msvc`) is required.

Do not call `cargo` directly in an agent workflow: use `pwsh -NoProfile -File rust/tools/pg.ps1 -Mode build` or
`-Mode test`. See the doc comment at the top of the script.

## Other guides

- [`agent-build-loop.md`](agent-build-loop.md): the build and test loop for agents.
- [`releasing.md`](releasing.md): cutting a release.
- [`../development-workflow.md`](../development-workflow.md): PR and Jira guidance.
