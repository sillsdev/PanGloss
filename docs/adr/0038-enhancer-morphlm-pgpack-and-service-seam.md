---
status: accepted
---

# Enhancer Morph-LM packaging (`MLM1`), `pg-morphlm`, and service seam

Owner and PanGloss lead decision, 2026-12-30. Builds on
[ADR 0025](0025-modular-warm-runtime-and-pluggable-ranking.md),
[ADR 0027](0027-deployable-tech-lives-in-pangloss.md), and
[ADR 0032](0032-grammar-prediction-constraint-and-layer2-seam.md).
Refs `#1853`, `#1926`, `#1985`, `#1988`, `#1989`, `#1990`, and `linguistic-assistant#48`, `#54`.

> **Erratum (2026-12-30):** Corrected a 4× size-math error from the initial draft, which divided
> `weight_only_int8_bytes()` by 4 even though it already counts weight-only INT8 bytes
> (`1 byte/param + 4 bytes/row`).

## Context

[ADR 0032](0032-grammar-prediction-constraint-and-layer2-seam.md) deferred Layer-2 packaging and
inference until Morph-LM settled on a deployable architecture. That architecture is now ready to
specify: a compact, zero-hand-annotation **Enhancer Transformer** paired with an optional
precompiled `constrain-gct` CSR table (`0.5–1.2 MB`). True weight-only INT8 sizes are:

- Compact `C43` (`d=192`, ~2.7M params): `~2.65 MB` wo-INT8 (`~3.1–3.9 MB` total with GCT).
- Full `C43`/`S01` (`d=256`, 5.4–6.3M params): `~5.5–6.4 MB` wo-INT8 (`~6.0–7.6 MB` total with GCT).
- Looped `S03` (`d=256`): `~3.7 MB` wo-INT8 (`~4.2–4.9 MB` total with GCT).

The exact default shipping shape (`d=192` vs `d=256` vs looped) is gated on the
`linguistic-assistant#48` Pareto sweep.

Four product workflows consume this scorer inside one engine: monolingual sense disambiguation,
spelling reranking and real-word agreement checking, constrained autocomplete, and missing-root
gloss / proper-noun guessing. Seven boundaries must be fixed before implementation starts so
grammar-only WASM/Motif hosts stay compact, signed `.pgpack` files remain stable, and work avoids
the `#1985` hot crates.

## Decision

### 1. Scope: Enhancer inside `.pgpack`; full MT excluded

This ADR covers only the zero-hand-annotation Enhancer Transformer (`~2.65 MB` wo-INT8 for compact
`C43` `d=192`, `~3.7 MB` for looped `S03` `d=256`, or `~5.5–6.4 MB` for full `C43`/`S01` `d=256`;
default shipping shape gated on `linguistic-assistant#48` Pareto sweep) plus optional precompiled
`constrain-gct` CSR (`0.5–1.2 MB`, total `~3.1–3.9 MB` compact or `~6.0–7.6 MB` full) travelling
inside `.pgpack` for four tasks:

1. Monolingual sense disambiguation (`parse` / `translate`, `#1853`).
2. Spelling reranking and real-word agreement checking (`suggest`).
3. `0.0%`-illegal constrained autocomplete (`predict`).
4. Missing-root gloss and proper-noun guessing (`stems`, feeding Vern `roots/accept.ts`).

Full neural machine translation (`X->en` / `en->X`) remains out of scope for `.pgpack` and for
this ADR.

### 2. Unsigned `.pgpack` v2 section (`MLM1`)

Store Enhancer weights (a compact `pg-morphlm` binary format containing `[N, K]` packed `i8`
weights with per-channel `f32` scales) and the optional `constrain-gct` CSR in a new optional,
unsigned container v2 section mirroring `TAG_TRNG`:

- Add `pub const TAG_MLM1: [u8; 4] = *b"MLM1"` and `TagSlot::MorphLm` in
  `rust/crates/pg-pack/src/format/v2.rs` (mirroring `TAG_TRNG` at line 40, `TagSlot::Trng` at
  line 79, `tag_slot` at line 91, and `replace_training_section_v2` at line 285).
- Exclude `MLM1` from `domain_separated_signed_bytes_v2`
  (`rust/crates/pg-pack/src/signature.rs:144`), matching `TRNG`, so packs can attach, replace, or
  strip `MLM1` post-sign without mutating `MNFT` or invalidating Ed25519 signatures.
- Bind the weights to the grammar by recording `inputsStamp` / `grammar_hash` inside the `MLM1`
  header so stale sections are detected and ignored rather than silently mis-scored.
- Preserve full backward compatibility and zero runtime overhead when `MLM1` is absent.
- Enforce strict size and gzip decompression guardrails before computing SHA-256 or allocating
  weight buffers.

### 3. Zero-ML-dep, `wasm32`-clean `pg-morphlm` crate and feature isolation

Add a standalone workspace crate `rust/crates/pg-morphlm/`:

- **Zero external ML dependencies** (`std`/`core` only; no PyTorch/Candle/ORT/BLAS).
- Pure-Rust `i8` matrix multiplication with:
  - `wasm32 +simd128` widening dot products (`i16x8_extend_low_i8x16` / `i16x8_extend_high_i8x16`
    + `i32x4_dot_i16x8`).
  - Dynamic per-token `i8` activation quantization.
  - Native AVX2 and NEON fast paths behind target-feature guards.
- Gate integration behind an opt-in Cargo feature (`morphlm`) in host crates and advertise live
  availability via per-op `interfaces.serveOps.<op>` capability fields so grammar-only WASM and
  Motif builds omit the code and stay compact
  ([ADR 0032 §2](0032-grammar-prediction-constraint-and-layer2-seam.md)).
- Account explicitly for the product-feature budget in
  `rust/crates/pg-repo-guards/tests/cost_bounds.rs` (`TABLE` at line 12, `NOT_THE_PRODUCT` at
  line 31). Because `cost_bounds.rs` counts every feature name absent from `NOT_THE_PRODUCT` as a
  product feature with default bound `0`, either claim the slot freed by `#1926` removing the
  `translate` feature (`rust/crates/pg-service/Cargo.toml:21`) or update `NOT_THE_PRODUCT` /
  `TABLE` deliberately in the PR that introduces `morphlm`.

### 4. Single `CandidateScorer` seam and preserved contracts

- Plug `MorphLmScorer` behind the existing `CandidateScorer` trait
  (`rust/crates/pg-service/src/ranking/scorer.rs`,
  [ADR 0025](0025-modular-warm-runtime-and-pluggable-ranking.md)), combining `costTable`, `TRNG`,
  and LM context log-probability inside one scoring stack. Do not introduce a parallel scorer
  pipeline.
- Preserve `constrain`'s strictly morphosyntactic contract (`phonologyChecked: false`,
  [ADR 0032 §3](0032-grammar-prediction-constraint-and-layer2-seam.md)).
- Preserve `predict`'s latency target (`<= 15 ms` native, `<= 30 ms` WASM p95) and its `complete`
  contract (`complete: false` reserved for `work_limit`, `deadline`, or `cancelled` aborts;
  [ADR 0032 §4](0032-grammar-prediction-constraint-and-layer2-seam.md)).
- No new `suggestPrefix` or `parseBatch` RPC is required; existing `serve` ops carry the scorer
  output.

### 5. Additive `stems` fields and `#1853` / `#1985` hooks

Extend `stems` strictly additively:

- Accept an optional `context` field on the `stems` request.
- Add optional fields on `StemChoice` (`rust/crates/pg-service/src/ops/stems.rs:294`):
  - `suggestedGlosses?: [{ gloss, confidence, semanticDomain? }]`
  - `likelyProperNoun?: { entityType, confidence }`
- These fields feed Vern's `roots/accept.ts` (`{ stem, gloss, class }`) directly. Day-1 output
  requires zero retraining by reading the frozen `MorphISA` (`#1853`) gloss, `stemClass`, and
  `SemanticDomain` ABI.
- Related PanGloss tracking issues:
  - `#1988`: `constrain` `order: "surface"`.
  - `#1989`: `SemanticDomain` export.
  - `#1990`: `pg-translate` `senseGuid` override.

### 6. Training in PanGloss CLI and automatic deploy gate

Per [ADR 0027](0027-deployable-tech-lives-in-pangloss.md), PanGloss CLI is the single source of
truth for training both `TRNG` counts and Enhancer weights:

- Training lives in a separate `pg-train` binary (or strictly opt-in feature) with zero compile-time
  or binary-size impact on default `pg-cli`, `pg-service`, and `pg-wasm` builds.
- Motif holds only corpus selection and invokes the PanGloss CLI; it never re-implements training
  or model export.
- An automatic 10% held-out deploy gate decides whether `MLM1` is written:
  - `Δ NLL <= -0.30 nats`
  - `>= +2.0 pp` recovery over symbolic + `OpenDocCache`
  - `FAR` within budget
  - Minimum corpus floor from `linguistic-assistant#48`
- When data is too thin or the gate fails, training skips writing `MLM1` rather than shipping a
  degraded model.

### 7. Four-PR staged rollout (avoiding `#1985` hot crates)

1. **PR 1 (`pg-morphlm`, cold):** New zero-dep, `wasm32`-clean inference crate (`i8` matmul,
   `simd128`/AVX2/NEON paths, dynamic per-token activation quantization, binary format codec and
   tests).
2. **PR 2 (`pg-pack` `MLM1` + `CandidateScorer` wiring, cold):** `TAG_MLM1` / `TagSlot::MorphLm`
   with unsigned `replace_*` helper and size/gzip guardrails, `morphlm` feature gate,
   `cost_bounds.rs` accounting, `MorphLmScorer` behind `CandidateScorer`, and
   `interfaces.serveOps.<op>` capability fields.
3. **PR 3 (additive `stems` + `#1989`/`#1990` hooks, after `#1985` settles):** Optional `context`
   and `StemChoice` fields (`suggestedGlosses`, `likelyProperNoun`) plus `SemanticDomain` export
   and `pg-translate` `senseGuid` override wiring.
4. **PR 4 (`pg-train` CLI + auto-deploy gate):** Training entry point, held-out evaluation gate,
   and `MLM1` emission on pass.

## Considered options

- **Bundling full neural MT (`X->en`/`en->X`) in `.pgpack`:** rejected; pack size, dependency
  footprint, and quality/maintenance bar are qualitatively different from the compact Enhancer
  (`~3.1–3.9 MB` at `d=192`, `~6.0–7.6 MB` at `d=256` with GCT).
- **Signing `MLM1` inside `domain_separated_signed_bytes_v2`:** rejected; retraining on new
  corpus text would invalidate publisher Ed25519 signatures, mirroring why `TRNG` is unsigned.
- **External ML runtime (ORT/Candle/PyTorch):** rejected; breaks compact `wasm32` builds and
  violates the zero-ML baseline established in ADR 0032.
- **Parallel scorer stack or `suggestPrefix`/`parseBatch` RPCs:** rejected; `CandidateScorer`
  already unifies `suggest`, `stems`, and `predict` without duplicating candidate generation or
  caches.
- **Training logic inside Motif:** rejected under ADR 0027; deployable artifacts and their build
  pipeline live in PanGloss CLI.

## Consequences

- Signed `.pgpack` files remain intact when `MLM1` is attached, refreshed, or stripped, and packs
  without `MLM1` run identically with zero overhead.
- Grammar-only WASM and Motif builds stay compact by leaving the `morphlm` feature off and checking
  `interfaces.serveOps.<op>` capabilities at runtime.
- `cost_bounds.rs` product-feature accounting stays explicit once `#1926` removes `translate`.
- Apps consume one engine with no parallel scorer stack and no breaking wire changes to `constrain`,
  `predict`, or `stems`.
- Thin-corpus languages never silently regress because the held-out deploy gate omits `MLM1` until
  the corpus floor and quality deltas are met.
- PRs 1 and 2 can proceed immediately without contending on `#1985`'s hot crates.
