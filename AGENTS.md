# PanGloss instructions

PanGloss is a Rust reimplementation of HermitCrab, the morphological parser in `sillsdev/machine`'s `SIL.Machine.Morphology.HermitCrab` (C#; local checkout `C:\Users\johnm\Documents\repos\machine`), extended with FST proposing/screening, spell checking, and FieldWorks import.

## Oracle hierarchy and conformance

- **Founding oracle:** C# `hc.dll` (at the `machine` pin) is the founding oracle; `pg_parse::Morpher` (HC-Rust) is a port under test. HC-Rust must never produce a different parse than C#: speedups need a parity argument, and algorithmic improvements go to a `sillsdev/machine` issue/PR—never keep behavioral improvements in Rust alone.
- **Confirmed reference defects (#725):** `hc.dll` stays the oracle except on a confirmed `reference-defect` row (`sillsdev/machine` issue plus `reference-defect` row in conformance `status.yaml`). PanGloss gives the intended answer (fixture first, graded against `intended` per `conformance/PROTOCOL.md` §12) and never reproduces the defect; keep a temporary `docs/divergences/` entry naming the row on `Reference-defect rows:` until Machine is fixed and the pin moves.
- **Scope and degradation:** The hierarchy governs only FieldWorks-producible constructs (`HCLoader.cs`/`HCParser.cs`), not hand-written-XML-only constructs (`docs/adr/0014-fieldworks-producible-scope.md`). Bad grammars degrade like `HCLoader` (drop smallest unit, one structured warning per drop, never fail load; `docs/adr/0018-bad-grammars-degrade-and-warn.md`). Underdefined projects (`CONTEXT.md`) run on provisional definitions (`docs/adr/0008-provisional-definitions.md`); each introduced behavior needs a `docs/divergences/` entry and gated fixture. Planned divergences go in `docs/divergences/`; planned fixes or speedups go in GitHub issues.
- **Every parse bug gets a C# verdict and conformance case:** Replay on C# `hc.dll` (`rust/tools/oracle-conformance.ps1`; reading C# source is not confirmation), classify the source (misunderstanding, HC algorithm -> also file `sillsdev/machine` issue, Rust port, or fixture/data), and add a synthetic-only conformance fixture (`conformance/` upstream PR linked in the fix PR before READY; only FieldWorks-unproducible shapes stay in `conformance-staging/` with an `upstream:` reason). A fixture authored against HC-Rust must say so on `STAGING.md`'s `Oracle:` line.
- **Synthetic fixtures only:** Conformance grammars use invented lexemes—never real-language data, and no language named outside a comment.

## Memoization and optimizations

- **No memo, cache, or retained state** keyed by word, shape, or request without prior owner approval. Only five owner-approved exceptions exist, and the owner's standing approval (2026-12-21) covers memos capped at 1 MiB real bytes or less, each still listed in `docs/development/memoization-exceptions.md` (each bounded, scoped to one word/expansion/loop, and discarded at scope end): root-trie cache (1 MiB, immutable index results; filtering/dedup/materialization still run), analysis affix/realizational **shape graph** (`#481`; compounding excluded), cascade **ways-down table** (`#854`, `rust/crates/pg-cascade/src/product.rs`), template-battery **twin replay log** (`#890`, 256 KiB/word, `rust/crates/pg-rules/src/stratum/analyzer/twins.rs`), and free-rule **cascade twin replay** (`#1344`, replays the accumulator's own items, no log; `rust/crates/pg-rules/src/cascade.rs`).
- **Boundary with Motif:** PanGloss owns everything a deployed app needs (text intake and normalization, tokenizing, classification, parsing, spelling and suggestions, caches, the user-word format, run-time statistical/phonetic text tools); Motif owns grammar building (Proposals, Trials, the Guide, the FieldWorks project and store, author corpus reports) and calls PanGloss rather than re-implementing it. Test: would Vern, Paratext or a web app need it? Then it belongs here (`docs/adr/0027-deployable-tech-lives-in-pangloss.md`).
- **Landing an optimization** requires all four steps in `.claude/skills/land-an-optimization/SKILL.md`: `sillsdev/machine` issue, breakage analysis + edge-case fixtures, every grammar + conformance (`parse_compare.py --multiset`), and Windows `rust/tools/instruction-compare.ps1` (`herdr-x run win` from WSL) + `retune-parser-work`. Semantic/parity changes also report Ir before/after on tam and vern `check` replay, not steps alone (`.claude/skills/oracle-alignment/SKILL.md`).

## Managed builds, tests, and gates

- **One worktree per lane:** keep it and switch branches in it; a new one costs about 512 MB and 4 to 5 minutes the first time.
- **Bare `cargo build`, `cargo test`, `cargo check`, `cargo clippy`, `cargo run`, and `cargo nextest run` are PROHIBITED** (`.claude/hooks/block-bare-cargo.py`). Run Rust builds/tests via `pwsh -NoProfile -File rust/tools/pg.ps1` (`cd` to the worktree first or pass an absolute `-File` path). Never use `PANGLOSS_ALLOW_*` escape hatches to route around a working guard.
- **Modes:** `-Mode check` (applies rustfmt; enforces comment hygiene exit 41, clippy `-D warnings` exit 40, then the `pg-repo-guards` tests—run before every commit and commit `rustfmt: applied` reflows), `-Mode test` (authoritative), `-Mode test -Affected` (the changed crates, plus the conformance program when it is built from one; crates that only depend on a change are left to CI; so a green local run leaves out the crates that use the changed one and the crates that read its test data, which the merge queue runs), `-Mode conformance-test -Scope local|all` (required `-Scope`), `-Mode corpus-test`, `-Mode doc` (`broken_intra_doc_links`), `-Mode gc` (reap targets; orphan processes on Windows). There is no local full check: test the changed crates, then CI decides: a pull request runs lint (and the Linux script tests when scripts or the files they read change) and the merge queue runs the rest; add the `full-ci` label before pushing to run it all on the pull request (do so for analysis, work-counter, or FST changes).
- **Flags and admission:** `-Package`/`-TestTarget` narrow compilation; `-Filter` narrows execution only; `--no-fail-fast` is default. Heavy modes wrap themselves in `stile run --class <urgent|normal|background>` (`-Class`, default `normal`); never wrap `pg.ps1` in `stile run` yourself.
- **Stopping a run:** stop the whole command (its process group, or the `stile run`), not the `pwsh` pid alone, which leaves the run going. If processes are left behind (`stile` was KILLed, or a child outlived a finished run), `systemctl --user list-units 'stile-*'` names the unit and `systemctl --user stop <unit>` ends it.
- **`conformance/` pin:** `pg.ps1` and `rust/tools/conformance.ps1` sync `conformance/` to `conformance.commit`. Never clone, fetch, checkout, or edit `conformance/` by hand (`HC_CONFORMANCE_SUITE=<path>` overrides).
- **Build and test cost is bounded** (`docs/adr/0028-build-and-test-cost-is-bounded.md`): `pg-repo-guards` warns on a count over its table (`tests/cost_bounds.rs`) and fails a test file no program includes. A bound only goes down.
- **Limits:** Product Rust files >1,500 lines and test files >3,000 lines may not grow (`rust/tools/oversized-gate.ps1`, `rust/tools/oversized-files.txt`, exit 45). Probe heavy grammars single-threaded (`pangloss batch --threads 1 --word-timeout-ms ...`) to avoid OOM.

## Architecture and landing rules

- **A control that cannot act must say so:** Refuse, panic, or error naming what failed (`None`, `false`, `"skipped"`, or an unused parameter read as success), and verify mechanisms by effect, not message (`docs/design/controls-that-cannot-act.md`).
- **Never re-derive another module's decision:** Call or extract the owning function, and build differential measurements first (`.claude/skills/module-seams/SKILL.md`).
- **Classify FST evidence** as representability, readiness, or containment before changing limits (`.claude/skills/fst-limits/SKILL.md`).
- **Merging and releases:** Squash merge only (`gh pr merge <n> --squash`, PR title = commit subject); rebase onto `main`, never merge `main` into a branch, never commit to local `main`. User-visible changes add a `changes/unreleased/` fragment (never edit `CHANGELOG.md`); set `semantics: true` for compounding, stem-name, allomorph-validity, analysis, or synthesis changes, and `breaking: true` for wire/flag/op/export/ABI/schema changes. Releases follow `docs/development/releasing.md`.

## Before doing X, read Y

- Build failures, launcher errors, sccache -> `docs/development/agent-build-loop.md`
- Modifying/proposing memos or caches -> `docs/development/memoization-exceptions.md`, `.claude/skills/optimization-research/SKILL.md`
- Parse semantics, Machine ports, `docs/divergences/` -> `.claude/skills/oracle-alignment/SKILL.md`
- Conformance fixtures or `conformance.commit` -> `.claude/skills/conformance-grammars/SKILL.md`, `docs/design/conformance-suite.md`
- Speedups and cost retuning -> `.claude/skills/optimization-research/SKILL.md`, `.claude/skills/land-an-optimization/SKILL.md`, `.claude/skills/retune-parser-work/SKILL.md`
- CLI/serve/schema/env/error surface changes -> `.claude/skills/pangloss-api-design/SKILL.md`
- FST limits or diagnosing a slow/refused grammar -> `.claude/skills/fst-limits/SKILL.md`, `.claude/skills/fix-a-grammar/SKILL.md`
- Checking/duplicating another module's condition -> `.claude/skills/module-seams/SKILL.md`
- Code comments -> `.claude/skills/code-comments/SKILL.md`
- PR prep, pitches, reviews, Jira -> `docs/development-workflow.md`, `docs/code-review-standards.md`
- Gate, resource, fixture-pin, parse-cost designs -> `docs/design/agent-doc-gates.md`, `docs/design/build-resource-governance.md`, `docs/design/fixture-pins.md`, `docs/design/parse-cost.md`
