# HermitCrab Rust engine

Native Rust port of the low-level HermitCrab morphological parser — *words in, morphemes
out* — callable from .NET Framework 4.8 (FieldWorks) and switchable at runtime with the
managed engine. See [`../docs/history/rust-conversion.md`](../docs/history/rust-conversion.md) for the full plan.

## Capability profiles

The native C ABI supports inference and, in build-capable distributions, grammar/FST compilation,
health diagnostics, and grammar comparison for FieldWorks and AI-framework hosts. WASM is
inference-only: it loads a native-produced analysis package and exports no compiler. The pinned C#
Machine oracle is invoked only by the separate native CLI/PowerShell validation utility and is
never linked into either runtime. Hosts query capabilities and receive a typed
`unsupported_capability` result for operations absent from their build.

The distributions are **PanGloss Runtime** (`pangloss-runtime`) and the additive **PanGloss SDK**,
which supplies `pangloss-build` beside and dependent on the exact same runtime library. A build may
remain in memory for word assessment or optionally serialize one data-only `.pgpack` PanGloss
Language Pack. Build reports and word-assessment reports are separate immutable artifacts.

## Layout (crate map — plan §5.1)

| Crate | Role |
|---|---|
| `pg-grammar-model` | Immutable grammar runtime data model, feature tables, and segmentation |
| `pg-grammar` | HC XML load + lint + compile → immutable `GrammarTables` |
| `pg-featstruct` | bit-vector feature structures, interner, DAG unifier, variable bindings |
| `pg-shape` | shapes (struct-of-arrays), annotation spans, builders |
| `pg-fst` | pattern compile, FSA traversal, registers (CSR arc storage) |
| `pg-rules` | phonological + morphological rules, templates, strata, cascades |
| `pg-parse` | Morpher pipeline: segment → analyze → lookup → synthesize → dedup |
| `pg-cost` | Deterministic parse cost: fixed weights over work units, bytes allocated and allocator calls |
| `pg-ffi` | C ABI (`cdylib`) with `catch_unwind` boundary |
| `pg-cli` | `pangloss` binary: batch, parity-diff, bench (mirrors C# `hc batch` TSV) |
| `pg-snapshot` | PanGloss's owned, versioned JSON project-snapshot format (serde model + IO + validation) |
| `pg-fwdata` | streaming `.fwdata` (FieldWorks project file) reader → `pg-snapshot::Snapshot` |
| `pg-load` | the one source-to-`Grammar` entry: `load(Source, &LoadOptions)` sniffs, imports, validates and compiles, returning diagnostics in ADR 0008 order (never prints) |

## Direct FieldWorks project import (`.fwdata` → `Grammar`)

Alongside the legacy HermitCrab-XML-export path, PanGloss can ingest a FieldWorks project file
(`.fwdata`) directly — no FieldWorks-side export tooling involved:

```
.fwdata  ──pg-fwdata──►  Snapshot (pg-snapshot JSON)  ──pg_grammar::compile_project──►  Grammar
```

- `pg-fwdata::import_file(path) -> Result<(Snapshot, ImportReport), ImportError>` streams the
  `.fwdata` XML (never a whole-file DOM — real projects run tens of MB) into a `Snapshot`, an
  engine-agnostic, PanGloss-owned JSON format (`pg-snapshot`; format doc:
  [`../docs/snapshot-format.md`](../docs/snapshot-format.md)). Tolerant by design: dangling
  references, unrecognized morph types, and stale ad-hoc rules become `ImportReport` warnings,
  never a hard error or a panic (a real motivating case: FieldWorks' own C# HC exporter crashes on
  a stale `MoMorphAdhocProhib` that this importer just logs and skips).
- `pg_grammar::compile_project(&Snapshot, &CompileOptions) -> Result<CompileOutput, GrammarError>` compiles
  a snapshot into the same `Grammar` the legacy XML loader (`pg_grammar::load`) produces — a Rust
  port of FieldWorks' `HCLoader.cs` (LCM → HermitCrab semantics), sibling to `load.rs` and reusing
  its char-def/feature-system/segment machinery.
- `pangloss import <project.fwdata> --out <out.json>` runs the importer and writes `Snapshot::to_json()`;
  `pangloss parse|batch|fst-stats|generate` all accept a grammar path of any of three shapes,
  dispatched by extension: `.xml` (legacy HC-XML), `.json` (a `pg-snapshot` Snapshot,
  `from_json` + `compile_project`), or `.fwdata` (imported in-memory and compiled on the fly, no
  intermediate file). Import/compile warnings print to stderr, labeled, never to stdout (`batch`'s
  TSV rows are parity-sensitive).

See [`../docs/fwdata-import-plan.md`](../docs/fwdata-import-plan.md) for the full architecture,
the `HCLoader.cs` compilation-semantics mapping, and the oracle conformance gate
(`pg-cli/tests/fwdata_conformance_gate.rs`) that checks the new pipeline's parse results against
the legacy XML oracle behaviorally (morpheme-gloss sequences + surface forms; ids aren't
comparable across the two paths since the legacy export keys morphemes by session-scoped `Hvo`
while the new pipeline keys everything by FieldWorks GUID).

## Build

```
cargo build --release      # optimized cdylib + CLI
cargo test                 # unit + parity fixture tests
cargo clippy -- -D warnings
```

Requires the MSVC toolchain (`x86_64-pc-windows-msvc`); the linker is auto-located via
Visual Studio's vswhere.

On a machine running many parallel worktrees (e.g. `.claude/worktrees/*`), prefer
`rust/tools/build.ps1` and `rust/tools/test.ps1` over calling `cargo` directly: they redirect
`CARGO_TARGET_DIR` off the system drive, wire in `sccache`/`cargo-nextest` when installed, and
gate concurrent builds across worktrees. See the doc comment at the top of each script.

## Testing

`rust/tools/pg.ps1 -Mode test` runs the suite with [cargo-nextest](https://nexte.st) when it is
installed, then `cargo test --doc` (nextest does not run doctests). Without nextest it falls back to
plain `cargo test` and says so, so nobody is blocked.

Install (CI pins the same version; the prebuilt binary avoids a compile):

```
cargo install cargo-nextest --version 0.9.100 --locked
# or, no compile (Linux):  curl -LsSf https://get.nexte.st/0.9.100/linux | tar zxf - -C ~/.cargo/bin
```

Profiles live in `rust/.config/nextest.toml`:

| Profile | Use | Behaviour |
|---|---|---|
| `default` | local runs | all failures reported; a test is killed after 10 min (60s period x 10); `pg-worker-containment` tests run one at a time |
| `ci` | GitHub Actions | `default` plus a JUnit report (`target/nextest/ci/junit.xml`), one process per CPU, no retries |
| `ci-fst` | the FST job | `ci` without the pg-cli tests the default job already runs (762 duplicates), so each test runs in one job (`rust/tools/fst-job-coverage-guard.sh`, its own CI job, fails if a test then runs in neither) |
| `census` | `--profile census` | 30 min ceiling for the deliberately long measurement tests |

Rust CI and Release share an explicit `FST build + test (required)` check in
`.github/workflows/rust-gates.yml`: one build job archives the test binaries, four shard jobs run a quarter of the tests each, and the check fails unless all of them pass. Together they run `pg-foma`, `pg-foma-runtime`, `pg-foma-backend`,
`pg-cascade-gates` and `pg-cli` with `pg-cli/foma-tools`, including doctests, against both synthetic fixture roots.
This reaches the backend scoreboard, faithfulness ratchet, capability and seam gates even though
the three FST crates are outside `default-members`. Failures fail the workflow; each shard uploads
its own `fst-nextest-junit-N` artifact (`target/nextest/ci-fst/junit.xml`). The heavy cascade fuzz sweeps
(`cascade_w5/w6/w9_fuzz` and the 16 `w6_nets_contain_single_rule_synthesis_shard*` tests) follow
`PANGLOSS_FUZZ_SCALE`: `full` in the merge queue, otherwise every eighth seed (and two of the 16 shards), the offset set by
`small@<commit>`. An unset `PANGLOSS_FUZZ_SCALE` means `small` (offset 0), so a plain local `cargo nextest run` runs the small sample; set `PANGLOSS_FUZZ_SCALE=full` for the whole sweep.
These are finite regression gates, not a claim that every
production grammar has zero missing or extra analyses.

The repository currently has no server-side branch protection, required-check setting or rulesets.
The `(required)` label records the merge convention: every check must be green before merging.
An FST test failure fails the Rust CI workflow conclusion; the label does not configure server enforcement.

Ordinary CI selects the job's tests when Rust sources/build inputs, synthetic fixtures, their
suite pin, the Machine pin, or gate workflows/actions change. It also selects checked repository
inputs: `docs/` (including `docs/research/subrecipes/` and divergence evidence), `CLAUDE.md`,
`.claude/`, `openspec/`, `samples/` and `tools/underdefined-identity-capture/`. These inputs are
read, included at compile time or checked for path existence by the selected tests. Release always
runs them, and an unavailable comparison base conservatively runs them. A measured four-job cold
managed run took 12m33s (6m13s compilation, 5m58s test execution), so documentation-only edits
outside these inputs, such as the root `README.md`, can skip these tests.

Concurrency is capped at 6 test processes (override: `-TestThreads N` or `PANGLOSS_MAX_TEST_THREADS`).
Ignored tests: `-- --ignored` and `-- --include-ignored` are translated to nextest's
`--run-ignored ignored-only|all`; `-Mode corpus-test` always runs them.

Rerun one test:

```
rust\tools\pg.ps1 -Mode test -Package pg-foma -Filter f5_diacritics
rust\tools\pg.ps1 -Mode test -Package pg-foma-backend -TestTarget backend_scoreboard_gate
rust\tools\pg.ps1 -Mode test -NoNextest        # force plain cargo test
```

Each nextest test is its own process, so statics and `OnceLock` caches are not shared between tests.
A failure that appears only under nextest is a test relying on cross-test state; give the test its
own setup, or add it to a `max-threads = 1` test group in the config.

## Status

Under active construction per the milestone plan. See `../docs/history/rust-conversion.md` §10 and the
session task list for current milestone.
