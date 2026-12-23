---
status: accepted
---

# Cascade runtime/compiler seam: `pg-cascade` vs `pg-foma` and `screen-runtime`

Owner decision, 2026-12-19. Refs #1485 (Slice 4), #965, #966, #955, #917, #138; PRs #1501 and #1502.
PanGloss separates the `wasm32`-clean cascade execution runtime (`pg-cascade`) from the `foma`-backed
cascade compiler and confirmation host (`pg-foma`), retires `pg-foma-runtime`, and splits `pg-service`
into `screen-runtime` (precompiled layers only) and `screen` (adds `pg-foma` compilation).

[ADR 0028](0028-build-and-test-cost-is-bounded.md): #1619 will replace the feature switches below with one
native feature set; the crate boundary stays.

## Implemented on `main` vs planned downstream consumers

Verified directly against `origin/main` at `0c6b9533b6`:

- **Implemented on `main`:**
  - `pg-cascade` (`#![forbid(unsafe_code)]`, `wasm32`-clean) owns `CascadeLayers`, the versioned `PGCL`
    binary codec (`CASCADE_CODEC_VERSION = 1`), `Screen`, `ball_build`, `PinScreen`, `PinReadout`,
    `Product`, `Readout`, `BuildMeter`, `Interrupt`, and `QueryEngine` (`query_engine.rs`:
    `QueryPass`, `QueryTask`, `FullPassJob`, `QueryState`, `QueryOutcome`, `QueryEngineConfig`,
    `SET_TABLE_BYTES`, `MAGG_MIN_QUERIES`, `WORDS_PER_POLL`, Phase 1 `M_agg` pre-filtering, and
    `clear_unfinished_states`).
  - `pg-foma` (`#![forbid(unsafe_code)]`) is the compiler and confirmation host:
    `cascade_intersect` (`build_cascade*`, `template_stage_need_metered`, query resolution,
    `head_class::HeadClasses`, `query::env_gate::EnvGate`), `env_witness::WitnessIndex`, fallible
    `pg-foma::meter::Meter`, `cascade_analyzer`, and `pin_confirm`.
  - `pg-foma-runtime` is **retired** (PR #1502, `0c6b9533b6`); its two live modules
    (`cascade_analyzer` and `pin_confirm`) moved into `pg-foma`, and its obsolete runtime helpers
    (`compose_budget`, `construction`, `emit_report`) were deleted.
  - `pg-service` splits `screen-runtime = ["dep:pg-cascade"]` (`wasm32`-safe, setting
    `"screenPrefilter": cfg!(feature = "screen-runtime")`) from
    `screen = ["screen-runtime", "dep:pg-foma"]` (adding compilation, query resolution/running, and
    native opt-in `.pgcl` disk caching). Note the feature names in `rust/crates/pg-service/Cargo.toml`
    are `screen-runtime` and `screen` (not `screen-build`).
  - `ScreenSession::from_layers`, `ScreenSession::from_layers_within`, `ScreenBuilds::from_layers`,
    `Session::with_screen_layers`, and `Session::with_slot_screen_layers` load precompiled
    `CascadeLayers` without `pg-foma` or `foma`.
- **Planned / downstream consumers (not yet wired):**
  - **WASM cascade screening (#917):** enabling `screen-runtime` in `pg-wasm` and loading precompiled
    `PGCL` layers in browsers without linking `foma`.
  - **`.pgpack` `SCRN` section (#138):** embedding precompiled `PGCL` bytes inside `.pgpack` archives,
    gated at load time by the pack manifest's `RequiredRuntimeFeatures` (`pg-pack::compat`,
    [ADR 0004](0004-runtime-feature-compatibility.md)).
  - **Prefix-DFA word prediction:** future browser word prediction built on top of precompiled
    cascade layers without native compilation dependencies.

## Context

After the old compiled foma proposer (propose-then-confirm, `batch --engine fst`, the admission
prefilter, pack building) was dropped (owner decision 2026-12-04; removed in #1270), three structural mismatches remained around the live cascade (ADR 0017):

1. **Query orchestration lived inside `pg-service`.** `pg-service/src/screen/query_run.rs` owned
   `QueryBase` reuse, Phase 1 `M_agg` pre-filtering, and `SET_TABLE_BYTES` batching, coupling runtime
   execution to the `screen` (`pg-foma`) feature.
2. **`pg-service` had a single all-or-nothing `screen` feature.** Hosts that only need to execute
   precompiled `CascadeLayers` could not compile without pulling in `pg-foma` and `foma`.
3. **A leftover `pg-foma-runtime` crate straddled both halves**, and `pg-foma::meter::Meter` returned
   empty `Fsm` nets after budget refusal instead of failing immediately with `Result<_, AdmissionRefusal>`.

Separating runtime execution from compilation creates one narrow, serializable seam (`CascadeLayers`
and its `PGCL` v1 wire format) that keeps `foma` out of `wasm32` runtime graphs while preserving
ADR 0017's one-sided soundness contract.

## Decision

### 1. Crate boundary: `pg-cascade` (runtime) vs `pg-foma` (compiler & confirm)

| Concern | Home | Key items verified at `0c6b9533b6` |
| --- | --- | --- |
| Serializable layer stack | `pg-cascade::stack` | `CascadeLayers` (`layers`, `names`, `phonology`, `char_ids`, `supplied_roots`), `PhonologyLayer` |
| Versioned binary codec | `pg-cascade::{codec, stack}` | Magic `b"PGCL"`, `CASCADE_CODEC_VERSION = 1`, `DecodeLimits`, `CodecError`; `CascadeLayers::{encode_bytes, encode_into, decode_bytes}` |
| Runtime screen & product | `pg-cascade::{screen, product, readout}` | `Screen`, `ScreenCaps`, `ScreenReason`, `ball_build`, `PinScreen`, `PinReadout`, `Product`, `Readout` |
| Scheduled query execution | `pg-cascade::query_engine` | `QueryEngine`, `QueryEngineConfig`, `QueryPass`, `QueryTask`, `FullPassJob`, `QueryState`, `QueryOutcome`, `SET_TABLE_BYTES` (`1 << 30`), `MAGG_MIN_QUERIES` (`4`), `WORDS_PER_POLL` (`256`) |
| Runtime metering & stop | `pg-cascade::budget` | `BuildMeter`, `WordBudget`, `WordMeter`, `PrepassBudget`, `Interrupt`, `InterruptReason` |
| Cascade compilation | `pg-foma::cascade_intersect` | `build_cascade*`, `template_stage_need_metered`, `OpCaps`, `TemplateStage`, `FOMA_BUILD_UNITS` |
| Query resolution & gates | `pg-foma` | `cascade_intersect::query`, `head_class::HeadClasses`, `query::env_gate::EnvGate`, `env_witness::WitnessIndex` |
| Fallible foma net metering | `pg-foma::meter` (crate-internal) | `Meter` (`charge_before`, `charge_made`, `made`, `unary`, `binary`, `regex`, `symbol`, `union`, `intersect`, `compose`, `reverse`, `ignore`, `minimize`) returning `Result<_, AdmissionRefusal>` |
| Propose-confirm helpers | `pg-foma` | `cascade_analyzer`, `pin_confirm` (moved from retired `pg-foma-runtime`) |

Both `pg-cascade` and `pg-foma` enforce `#![forbid(unsafe_code)]`.
`rust/crates/pg-cascade/tests/dependency_graph.rs` enforces that `pg-cascade` reaches none of
`pg-foma`, `pg-cascade-gates`, `pg-parse`, `pg-rules`, `pg-cli`, `foma`, or `rayon` on any platform
or on `wasm32-unknown-unknown`.

`PGCL` version 1 encodes `supplied_roots`, `char_ids`, `names`, `layers`, and `phonology` in
canonical little-endian order and validates every length prefix against remaining bytes and
`DecodeLimits` before allocating. Per [ADR 0004](0004-runtime-feature-compatibility.md), load-time
`RequiredRuntimeFeatures` containment lives on `.pgpack` manifests (`pg-pack::compat`), not inside
`PGCL` itself; `.pgpack` `SCRN` (#138) will pair the two.

### 2. `pg-service` feature split: `screen-runtime` vs `screen`

`rust/crates/pg-service/Cargo.toml` defines two nested features:

- **`screen-runtime = ["dep:pg-cascade"]`** (`wasm32`-safe): compiles the pure-Rust screening
  runtime, reports `"screenPrefilter": true` in `suggest_types.rs`, and exposes
  `ScreenSession::from_layers`, `ScreenSession::from_layers_within`,
  `Session::with_screen_layers`, `Session::with_slot_screen_layers`, and
  `Session::screen_build_bytes` (with crate-internal `ScreenBuilds::from_layers`).
- **`screen = ["screen-runtime", "dep:pg-foma"]`** (compiler-enabled): adds `pg-foma` compilation,
  query file parsing/execution/summary (`query_file`, `query_run`, `query_summary`), and (on non-`wasm32`
  targets) the opt-in `.pgcl` disk cache (`cache.rs`, `pangloss screen --cache-dir`).

`rust/crates/pg-service/tests/dependency_graph.rs` asserts that `pg-service --features screen-runtime`
on `wasm32-unknown-unknown` includes `pg-cascade` and never reaches `pg-foma`, `pg-foma-runtime`, or
`foma`.

### 3. Retirement of `pg-foma-runtime`

With the runtime/compiler seam enforced directly between `pg-cascade` and `pg-foma`,
`pg-foma-runtime` served no independent layer. PR #1502 (`0c6b9533b6`) retired the crate, moved
`cascade_analyzer` and `pin_confirm` into `pg-foma`, and removed it from the workspace, and CI workflows.

### 4. Soundness invariants ([ADR 0017](0017-screen-never-loses-an-hc-reading.md))

The split must preserve ADR 0017's one-sidedness guarantee (never answer `no` for a word HermitCrab
parses, never leak partial answers on early stop):

- **`clear_unfinished_states` (`pg-cascade::query_engine`):** On early stop or interrupt in
  `QueryEngine::run`, `run_pass_on_stack`, or `run_full_passes`, every unfinished `QueryState` clears
  `answers`, `pass_counts`, `pass_refusals`, and resets `finished_passes` to `0`, preventing partial
  Phase 1 `M_agg` `No` verdicts from surviving a stopped run.
- **`supplied_roots` refusal (`pg-service::screen`):** `ScreenSession::from_layers_inner` refuses
  precompiled `CascadeLayers` with `supplied_roots == true` using `construct.supplied-roots`, so
  layers built against a reference morpher's supplied roots are never screened as a closed-lexicon
  cascade.
- **Serial `interrupt` polling (`pg-service::screen::run`):** `Answers::Serial::next` (for
  `run_plain_until`) and `run_until` poll `interrupt.why()` before each wordform, giving
  single-threaded and `wasm32` hosts deterministic cancellation and deadline handling (`None` stops
  the loop and marks the run incomplete, never `no`).
- **Fallible `Meter` dropping partial `Fsm`s (`pg-foma::meter`):** Metered `foma` operations check
  `charge_before` (interrupt + input caps) and/or `made` / `charge_made` (adding output `states +
  arcs` against the unit budget) and return `Err(AdmissionRefusal)` immediately when a per-op cap,
  arc cap, interrupt, or total unit budget is exceeded. Partial `Fsm`s are dropped instead of being
  replaced with empty nets (`fsm_empty_set` refusal paths were removed from `meter.rs`), so budget
  exhaustion can never propagate silently as an empty language.

## Consequences

- **WASM and `.pgpack` readiness:** Browser and embedded hosts can link `pg-service` with
  `screen-runtime` and consume precompiled `PGCL` payloads without shipping `foma`, keeping bundle
  size and `unsafe` surface unaffected (`#917`, `#138`).
- **Clear ownership of query scheduling:** `QueryEngine` owns `QueryBase` reuse, `M_agg` pre-filtering,
  `SET_TABLE_BYTES` batching, and parallel/serial execution inside `pg-cascade`; `pg-service` handles
  query parsing, `WitnessIndex` / `HeadClasses` / `EnvGate` coordination (under `screen`), and
  reporting.
- **One fewer crate in the workspace and CI:** Removing `pg-foma-runtime` simplifies dependency
  audits and aligns the FST gate crates to `pg-foma`, `pg-cascade-gates`, and `pg-cli` (`foma-tools`).
- **Compile-time vs runtime feature checks remain distinct:** `PGCL` carries the serialized layer
  graph and codec version; `.pgpack` `SCRN` (#138) will additionally stamp manifest
  `RequiredRuntimeFeatures` so old packs and new engines compose under ADR 0004.

Related: [honest capability boundary](0001-honest-capability-boundary.md),
[runtime feature compatibility](0004-runtime-feature-compatibility.md),
[`pangloss screen` soundness contract](0017-screen-never-loses-an-hc-reading.md),
[`docs/formats/screen.md`](../formats/screen.md), and
[`docs/design/screen-template-stage.md`](../design/screen-template-stage.md).

## Decisions carried from the removed ADR 0019

The old proposer ADR was deleted once its code was gone (#1270); git history keeps it. Still live:

- The shipping cascade (layers, product, screen, query screen) lives in `pg-cascade`, which depends
  on neither `pg-foma` nor `foma`; a graph test (`pg-cascade/tests/dependency_graph.rs`) keeps it so
  on every platform and on wasm32. The live gate tests sit in `pg-cascade-gates`.
- A layer-stack artifact is not a pack: packs hold grammars for loading, a layer stack holds what the
  screen runs, and neither format reads the other.
- Removed flags and commands leave no stubs, aliases or tombstones.
- Pack loading stays; it does not need the old compiler.
- CI runs `ci-fst` only for the cascade and screen tests; the nightly cascade fuzz stays.
