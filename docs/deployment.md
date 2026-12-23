# Deployment

PanGloss is delivered in several capability profiles.

- **Inference.** Browser/WASM, word processors and native C hosts load a precompiled one-file
  analysis package for bounded analysis, spell checking and glossing.
- **Native build and diagnostics.** FieldWorks and AI frameworks use the C ABI or the CLI to import
  grammars, compile FST packages, audit compiler health, and read existing assessment artifacts
  with the `pg-assess` library.
- **Reference development tooling.** Source in this repository can compare selected words with the
  pinned C# Machine HermitCrab oracle for HC XML. It supports conformance investigation and is not
  distributed in the Runtime or SDK.

The crate-level view of the same profiles is in [`rust/README.md`](../rust/README.md).

## Developer-only diagnostic policy (current policy)

`--allow-unproven` is a developer-build and test control, not a production CLI capability. A
production build must hide and reject it. It may omit valid parses, so its output is not certified
or published. Capability enforcement, managed internal budgets, worker isolation, bounded I/O and
the non-disableable absolute ceiling stay active for every compile. `Error` health evidence is
production-unready, and `Critical` denotes a correctness gap.

## WASM and the C# authority

WASM contains no grammar or FST compiler. It consumes artifacts produced by native tooling. The
analysis runtime targets `wasm32-unknown-unknown`; that build loads a precompiled analysis package
and excludes grammar and FST compilation. C# HermitCrab is an explicit build-time authority check
and is not a runtime fallback. PanGloss emits structured reports and FieldWorks investigation
handoffs. Consuming applications own history, publication decisions, UI and interactive debugging,
and PanGloss does not launch FieldWorks.

A target without threads (the browser build, screening from a pack's layers) cannot run the screen's background build.
There the first request that needs the screen builds it synchronously, with no request deadline, instead of
waiting on a thread up to its deadline (`docs/formats/serve-protocol.md`, `suggest`).

## Code, build, test and release

PanGloss treats a linguistic grammar like source code.

| Development step | PanGloss |
|---|---|
| Code | LibLCM/HermitCrab grammar and stems |
| Build | Compile an FST and bind matching Rust-HermitCrab data |
| Compiler output | A build report with FST warnings, errors, thresholds, and resource evidence |
| Test | Run a caller-supplied word set against that compiled model |
| Test output | An immutable assessment report; the `pg-assess` library and schemas process existing artifacts (the `compare`, `golden-diff` and `investigate` commands were removed) |
| Release | Optionally write one `.pgpack` PanGloss Language Pack |
| Deploy | Load the Language Pack into PanGloss Runtime |

A Language Pack is a data-only plugin and has no executable extension code. It contains the
precompiled FST and matching runtime grammar data; the fixed Runtime supplies all behavior.
Compilation can stay in memory for iterative assessment, and writing a release artifact is
optional. Build and assessment reports are separate. Applications own baselines, test policy,
history, installers and UI.

How PanGloss itself is released (version tags, release files) is in
[`development/releasing.md`](development/releasing.md).
