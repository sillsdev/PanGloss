---
status: accepted
---

# Modular warm runtime, shared `RuleCache`, bounded caches, and pluggable ranking

Owner decision, 2026-12-19. Refs #1484 (Slices 2, 3, and 6b), #962, #1339, #1383, #1384; PRs #1500
and #1507. PanGloss splits immutable compiled grammar artifacts (`GrammarRuntime`) from mutable
workspace state (`WorkspaceOverlay`), shares one read-only `Arc<RuleCache>` across base, overlay,
preview and wildcard `Morpher`s, unifies bounded session caches on `SecondChanceCache<K, V>`
governed by `ResourceProfile`, and isolates candidate scoring behind the `CandidateScorer` /
`SignalStore` seam. Per the [boundary rule](0027-deployable-tech-lives-in-pangloss.md), these
caches and the warm runtime belong here, not in apps.

## Context

As PanGloss grew from batch parsing to a resident multi-grammar service (`check`, `classify`,
`suggest`, `stems`, `documentStats`, `wordLists`, `textPolicy`, `lexicon`), four couplings
accumulated in `pg-service`:

1. Compiled grammar artifacts and mutable workspace state lived together on `Session`, so it was
   unclear which fields change in a session and which invalidate caches or `inputsStamp`.
2. Overlay, preview and wildcard `Morpher`s each rebuilt `RuleCache`, although it depends only on
   the immutable `Grammar` and three speed-only switches.
3. `VerdictCache` and `SuggestCache` duplicated clock-eviction code with hard-coded caps.
4. Scoring formulas lived inline in `ops/suggest.rs` and `ops/stems.rs`, so ranking experiments
   meant editing candidate generators and reaching into `Session`.

## Decision

1. **Immutable `GrammarRuntime` vs mutable `WorkspaceOverlay`.** `Session` holds a vector of
   per-slot `GrammarRuntime`s (immutable after load apart from lazy `OnceLock` and warm cost-table
   initialization) and one `WorkspaceOverlay` (per-slot lexicon and training, plus session-wide
   verdict and suggest caches, word lists, text policy, documents and a revision counter).
   `WorkspaceOverlay::revision()` advances only on an effective change to the lexicon, word lists,
   text policy, training or live documents; a repeated identical write leaves it unchanged.
2. **Exact `Arc<RuleCache>` sharing.** Overlay, preview and wildcard parsers reuse the base
   `Morpher`'s `RuleCache` only when the `Grammar` is the same object and all three cache-level
   switches (`edge_prefilter`, `edge_index`, `mpr_pair_gate`) match; otherwise they rebuild
   cleanly. Because `RuleCache` is a pure function of the grammar and those switches, sharing
   causes no HermitCrab parity drift.
3. **One `SecondChanceCache<K, V>`** (entry- and byte-bounded clock eviction) backs both
   `VerdictCache` (keyed by grammar slot and NFD word; a revision change drops only that slot) and
   `SuggestCache` (keyed by every input that affects the answer). Oversized entries are refused
   rather than evicting live ones. `ResourceProfile` (`low-memory`, `balanced` default,
   `throughput`) sets parser caps, cascade build bytes, document-stats limits and both cache
   bounds without changing `configHash` or `inputsStamp`; the table of values is in the code
   (`pg-service/src/resource_profile.rs`).
4. **Pluggable ranking.** `pg_service::ranking` defines `CandidateScorer` (suggest, predict,
   rerank and stem preparation), `StemScorer`, typed feature structs, and a read-only
   `SignalStore` decoupled from `Session` (training, live document, word lists, spelling marks,
   cost table, context signals). `WeightedLinearScorer` is the default, backed by
   `pangloss-suggest-weights/v1` (`docs/formats/suggest-weights.md`). Suggest, stems and classify
   similarity score through this seam; a new ranker implements `CandidateScorer` without touching
   candidate generation or caches. Equal scores keep a deterministic tie-break.

Implemented on `main` by #1500 and #1507. Not yet wired: document and training blending
experiments (#1339), a `predict` operation (the scorer hook exists), shipped per-language tuned
weights (#1384; only `default.toml` ships) and `ResourceProfile` wiring in `pg-wasm` and `pg-ffi`
(only `pg-cli` `serve` wires it).

## Consequences

- Interactive workflows (adding stems, previewing, wildcard `stems`, warm keyboard cost tables)
  avoid recompiling `RuleCache` and cost tables on each overlay revision.
- Both caches share one tested eviction and accounting implementation, ready for `predict` and for
  non-CLI hosts.
- Ranking experiments sit behind `CandidateScorer` and `SignalStore`, with versioned TOML weights
  remaining the default.

Related: [widened purpose](0010-multi-language-spelling-prediction-and-analysis.md),
[FieldWorks-compatible segmentation](0011-fieldworks-compatible-segmentation.md),
[look-alike letters are flagged, not folded](0021-lookalike-letters-are-flagged-not-folded.md),
[text intake, normalization, and prefiltering](0024-text-intake-normalization-and-prefiltering.md),
[cascade runtime/compiler seam](0026-cascade-runtime-compiler-seam.md),
[`docs/formats/suggest-weights.md`](../formats/suggest-weights.md), and
[`docs/design/speller-1.0.md`](../design/speller-1.0.md).
