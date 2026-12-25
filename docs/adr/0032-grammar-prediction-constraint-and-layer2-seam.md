---
status: accepted
---

# Grammar prediction, constraint seam, and optional Layer-2 boundary

Owner decision, 2026-12-25. Refs #1545, #1757, #1726, #1785. Builds on
[ADR 0010](0010-multi-language-spelling-prediction-and-analysis.md),
[ADR 0025](0025-modular-warm-runtime-and-pluggable-ranking.md), and
[ADR 0027](0027-deployable-tech-lives-in-pangloss.md).

## Context

As `predict` and `constrain` landed for live word completion and constrained decoding (#1545),
five architectural questions needed a settled boundary before Morph-LM explores unified context
models or apps integrate the APIs:

1. Where a future learned (Layer-2) scorer lives and whether `predict`/`constrain` take ML
   dependencies now.
2. How optional Layer-2 weights and inference code are packaged so grammar-only WASM and Motif
   builds stay compact.
3. Whether `constrain` performs phonological verification or stays strictly morphosyntactic.
4. How `predict` reports completeness under caller-supplied top-K caps and whether it ships a
   cache up front.
5. How `weights/default.toml` handles packs with and without corpus word-count statistics.

## Decision

1. **Two-stage Layer-2 seam.** `constrain` and `predict` stay 100% grammar plus Layer-1 counts
   (zero ML) while Morph-LM researches a unified context architecture. Once a deployable Layer-2
   scorer wins, its inference runtime lives behind PanGloss's `CandidateScorer` seam
   ([ADR 0025](0025-modular-warm-runtime-and-pluggable-ranking.md),
   [ADR 0027](0027-deployable-tech-lives-in-pangloss.md)) so apps (Vern, Paratext, web) never
   orchestrate two engines.
2. **Optional Layer-2 packaging and capability boundary.** Layer-2 weights belong in an optional
   unsigned `.pgpack` section (like `TRNG`) or a companion model file. Layer-2 inference code is
   gated behind an opt-in Cargo feature and exposed through the **Capability profile** so
   grammar-only WASM and Motif hosts stay compact.
3. **Strictly morphosyntactic `constrain` (`phonologyChecked: false`).** `constrain` remains a
   fast morphosyntactic and template filter. `predict` and `generate` own phonological realization;
   no `verifyWithSynthesis` mode blurs that contract.
4. **Bounded top-K `predict` and conditional caching.** `predict` intentionally stops at
   caller-bounded caps (`maxStems`, `maxSynthesized`, `maxCandidates`) and reports
   `complete: true` for normal caps, reserving `complete: false` strictly for `work_limit`,
   `deadline`, or `cancelled` aborts. Target p95 latency is `<= 15 ms` native (`<= 30 ms` WASM).
   A `PredictCache` is added only if real-pack profiling requires it.
5. **Single-vector `weights/default.toml`.** Once verified end-to-end in Rust on real packs,
   `weights/default.toml` uses one transparent weight vector with no hidden conditional fallback
   for legacy packs.

## Considered options

- **Coupling ML inference into `predict` now:** rejected because the context architecture is still
  being researched in Morph-LM, and keeping `predict` grammar + Layer-1 only avoids churn and keeps
  WASM small.
- **Adding `verifyWithSynthesis` to `constrain`:** rejected because synthesis is already owned by
  `predict` and `generate`; blurring `constrain` would hide its speed and semantics contract.
- **Shipping `PredictCache` speculatively:** rejected until real-pack profiling shows the 15 ms
  native / 30 ms WASM target cannot be met without one.
- **Dual weight vectors or hidden legacy-pack fallbacks:** rejected in favor of one inspectable
  weight vector in `weights/default.toml`.

## Consequences

- `constrain` and `predict` remain pure-Rust, `wasm32`-clean, and zero-ML behind stable wire
  contracts (with `preferredFrames` matching the **Affix frame** term in `CONTEXT.md`).
- Apps consume one engine via `serve`, WASM, or the C ABI; when Layer-2 arrives, it plugs in behind
  `CandidateScorer` without forcing callers to coordinate two runtimes.
- Hosts that omit Layer-2 keep compact builds and advertise exact capabilities via the
  **Capability profile**.
- Callers distinguish normal bounded top-K results (`complete: true`) from resource/cancellation
  aborts (`complete: false` with `stopReason`).
