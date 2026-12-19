---
status: accepted (the quarantined code was removed in #1270; this record stays for why)
---

# Quarantine the compiled foma proposer

Owner decision, 2026-12-04. The old FST backend stays in the tree behind the off-by-default `old-fst`
cargo feature. It is not built, linted or tested by default, by CI, by the local gates or in a release.
The lazy cascade and `pangloss screen` (ADR 0017) are the FST work that ships and stays fully gated.

## Context

The old backend compiled a whole grammar into one foma proposer (`TunedSurfaceProbed`), had HermitCrab
confirm its proposals (ADR 0013's propose-then-confirm), and carried a family of tools around it: the
admission prefilter (`batch --prefilter`), `batch --engine fst`, `make-report`, `recipe-optimize`,
readiness and health reports, and the backend report. The lazy cascade replaced it as the speller and
screen direction: it rejects first and runs HermitCrab only on survivors. The old path was most of the
FST test and compile cost and had no live caller.

FieldWorks does not use PanGloss, so the `pg-ffi` `FomaProposer` path serves no host. Packs are not a
product we build, so building one (which runs the old compiler) serves no one either.

## Decision

- Everything that needs the old proposer is gated by `old-fst`: the `pg-foma` and `pg-foma-runtime`
  proposer modules and the `admission` prefilter, the whole `pg-foma-backend` crate, the `pg-ffi`
  `FomaProposer` path, pack building in `pg-pack`, and in `pg-cli` the `--engine fst` and `--prefilter`
  flags and the `make-report`, `recipe-optimize`, readiness, health and backend-report commands.
  `developer-tools` and `cost-calibration` imply `old-fst`.
- Pieces the cascade needs stay ungated and moved out of the old modules: `Meter` (`pg_foma::meter`),
  `confirm_pin_groups` (`pg_foma_runtime::pin_confirm`), the multiset differential helpers, `lower`,
  `replace`, `construction` and `compose_budget`.
- With the feature off the flags and commands do not exist. There are no stubs, aliases or tombstones.
  Pack loading stays; it does not need the old compiler.
- CI runs `ci-fst` only for the cascade and screen tests. The old-only tests, their clippy examples and
  the preland scoreboard step are gone from the gates. The nightly cascade fuzz stays.

## The live cascade has its own crate

The cascade half that ships is the `pg-cascade` crate (layers, product, screen, query screen). It
depends on neither `pg-foma`, `pg-foma-runtime` nor `foma`, and a graph test
(`rust/crates/pg-cascade/tests/dependency_graph.rs`) keeps it so on every platform and on wasm32.
`pg-foma` builds the layers, `pg-foma-runtime` keeps the confirm side (`pin_confirm`,
`CascadeAnalyzer`) and the proposer behind `old-fst`, with `foma` and `rayon` optional there. The
live gate tests sit in `pg-cascade-gates`, next to the runtime crate rather than inside it, because
they need the build half. A layer-stack artifact (the future serialised `CascadeLayers`) is not a
pack: packs hold grammars for loading, a layer stack holds what the screen runs, and neither format
reads the other.

## Consequences

- Code under `old-fst` is not compiled by any gate and will rot. Clippy and the test profiles lint the
  feature only when asked (`--features pg-cli/old-fst`). Reviving the backend means making it pass
  those first.
- Nothing is deleted, so a later decision can remove it outright or revive it.
- `ADR 0013` describes the quarantined path. Its target architecture is not the deployable path.

## Removal

Issue #1270 removed the quarantined code: the `old-fst` feature, the `pg-foma-backend` crate, the proposer
modules in `pg-foma` and `pg-foma-runtime`, and the dependent `pg-cli` commands and flags. The cascade pieces
named above stayed. The consequences above no longer apply; this record stays for why the proposer was dropped.
Subsequently, Epic #1485 (PR #1502) retired `pg-foma-runtime` itself and moved `cascade_analyzer` and
`pin_confirm` into `pg-foma`; see [ADR 0026](0026-cascade-runtime-compiler-seam.md) for the current seam.
