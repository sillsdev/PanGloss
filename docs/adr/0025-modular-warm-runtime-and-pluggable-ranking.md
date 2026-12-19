---
status: accepted
---

# Modular warm runtime, shared `RuleCache`, bounded caches, and pluggable ranking

Owner decision, 2026-12-19. Refs #1484 (Slices 2, 3, and 6b), #962, #1339, #1383, #1384; PRs #1500
(`1482b9d86`) and #1507 (`e47997ffe`). PanGloss splits immutable compiled grammar artifacts
(`GrammarRuntime`) from mutable workspace state (`WorkspaceOverlay`), shares one read-only
`Arc<RuleCache>` across base/overlay/preview/wildcard `Morpher`s, unifies bounded session caches on
`SecondChanceCache<K, V>` governed by `ResourceProfile`, and isolates candidate scoring behind the
`CandidateScorer` / `SignalStore` seam.

## Implemented on `main` vs planned consumers

Verified directly against `origin/main` at `e56a5c3e15`:

- **Implemented on `main`:**
  - **Immutable/mutable session split (PR #1507):** `GrammarRuntime` (`pg-service/src/grammar_runtime.rs`)
    and `WorkspaceOverlay` / `SlotOverlay` (`pg-service/src/workspace_overlay.rs`) replace the flat
    mutable bags on `Session` (`pg-service/src/session.rs`), with per-slot identity/language/segmentation
    helpers factored into `pg-service/src/session_slot.rs`.
  - **Exact `Arc<RuleCache>` sharing (PR #1507):** `RuleCache` (`pg-rules/src/cache.rs`) exposes its
    three cache-level switch accessors; `Morpher::matches_rule_cache_switches` /
    `Morpher::shares_rule_cache_with` (`pg-parse/src/morpher.rs`),
    `EngineConfig::build_with_overlay_sharing` (`pg-parse/src/engine_config.rs`), and
    `SuppliedLexiconRuntime::sharing_rule_cache_with` (`pg-lexicon/src/runtime.rs`) reuse one
    compiled `Arc<RuleCache>` across the grammar morpher, lexicon overlay morpher, preview morpher,
    and wildcard morpher, falling back to a fresh build on mismatch.
  - **Unified bounded caching (PR #1507):** `SecondChanceCache<K, V>`
    (`pg-service/src/second_chance_cache.rs`) backs both `VerdictCache`
    (`pg-service/src/verdict_cache.rs`) and `SuggestCache` (`pg-service/src/suggest_cache.rs`),
    governed by `ResourceProfile` (`pg-service/src/resource_profile.rs`). `pg-cli/src/serve.rs` wires
    `Session::with_cache_profile` alongside `with_document_stats_limits` and (under `foma-tools`)
    `with_build_limits`.
  - **Pluggable ranking seam (PR #1500):** `pg-service/src/ranking/` (`pub mod ranking`) defines
    `CandidateScorer`, `StemScorer`, `SignalStore`, `ContextSignals`, `ContextSignalSource`, and
    `WeightedLinearScorer`, backed by `pangloss-suggest-weights/v1`
    (`rust/crates/pg-service/weights/default.toml`) for `suggest`/`predict` and `StemWeights::FIXED`
    for `stems`. `ops/suggest.rs`, `ops/stems.rs`, and `ops/classify/similarity.rs` score through
    this seam.
- **Planned / future consumers (not yet wired):**
  - **Document/training blending experiments (`#1339`):** tuning `frequency.document_weight` and
    evaluating alternative `CandidateScorer` implementations without modifying candidate generation or
    `Session` state.
  - **Morphological word prediction (`predict`):** future prefix-DFA / trie word prediction reusing
    `GrammarRuntime`, `SecondChanceCache<K, V>`, `ContextSignals` / `ContextSignalSource`,
    `CandidateOrigin::Predicted`, `PredictFeatures`, and `CandidateScorer::score_predict` (today
    `WeightedLinearScorer::score_predict` is implemented and a custom test double exercises
    `score_predict` in `ranking/tests.rs`, with no `predict` op wired yet).
  - **Per-language tuned weights (`#1384`):** shipping tuned `pangloss-suggest-weights/v1` TOML
    files (`SHIPPED` in `pg-service/src/suggest_weights.rs` is empty today; only `default.toml`
    ships).
  - **Non-CLI `ResourceProfile` wiring:** `pg-wasm` and `pg-ffi` do not yet call
    `Session::with_cache_profile` or expose `ResourceProfile` directly (`serve.rs` is the only host
    adapter wired today).

## Context

As PanGloss expanded from batch parsing to a resident multi-grammar service serving `check`,
`classify`, `suggest`, `stems`, `documentStats`, `wordLists`, `textPolicy`, and `lexicon`, four
structural couplings accumulated inside `pg-service`:

1. **Compiled grammar artifacts and mutable workspace state lived together on `Session`.** It was
   hard to reason about which fields change during a session, which invalidate caches or
   `inputsStamp`, and which stay immutable across requests.
2. **Overlay, preview, and wildcard `Morpher`s rebuilt `RuleCache`.** Even though `RuleCache`
   depends only on the immutable `Grammar` and three speed-only switches, building an overlay
   parser repeated the full rule-matcher compilation pass.
3. **`VerdictCache` and `SuggestCache` duplicated clock-eviction code with hard-coded caps.** Adding
   `ResourceProfile` tuning or a future `predict` cache would have duplicated eviction, byte
   accounting, and stats logic again.
4. **Statistical scoring formulas lived inline inside `ops/suggest.rs` and `ops/stems.rs`.**
   Swapping, blending, or experimenting with ranking models required editing candidate generators and
   reaching directly into `Session`.

## Decision

### 1. Immutable `GrammarRuntime` vs mutable `WorkspaceOverlay`

`Session` (`pub struct Session` in `pg-service/src/session.rs`) holds two distinct layers:
`pub(crate) grammars: Vec<GrammarRuntime>` (index `0` is the primary grammar) and
`pub(crate) overlay: WorkspaceOverlay`.

| Layer | Type / module | Held state | Mutability |
| --- | --- | --- | --- |
| Compiled runtime (per slot) | `pub(crate) struct GrammarRuntime` (`pg-service/src/grammar_runtime.rs`) | `grammar: Arc<Grammar>`, `morpher: OnceLock<Arc<Morpher>>`, private `cost_tables: Mutex<CostTables>` (warm compiled `CostTable` cache via `cost_table`), `lexicon_source`, `config: EngineConfig`, `opts: ParseOptions`, `report: LoadReport`, `script_inventory: OnceLock<script::Inventory>`, `static_ngrams: OnceLock<pg_analyzer::NgramProfile>`, `alphabet: OnceLock<candidates::Alphabet>` (`#[cfg(not(test))]`), `identities: OnceLock<StatsIdentityCatalog>`, `feature_abbreviations: FeatureAbbreviations`, `lexicon_search_rows: OnceLock<Vec<IndexedRow>>`, `grammar_id_parts`, `grammar_id`, `config_hash`, `static_inputs_hash`, `segmentation: Segmentation`, `bound_languages: Vec<String>`, and `screens: Arc<ScreenBuilds>` (`#[cfg(feature = "screen-runtime")]`) | Immutable after load (plus lazy `OnceLock` / warm `CostTables` initialization) |
| Slot overlay (per slot) | `pub(crate) struct SlotOverlay` (`pg-service/src/workspace_overlay.rs`) | `lexicon: OnceLock<Result<SuppliedLexiconRuntime, StructuredError>>`, `training: RwLock<Option<Arc<Training>>>` | Mutable via lexicon APIs and `replace_training_of` |
| Workspace overlay (session-wide) | `pub(crate) struct WorkspaceOverlay` (`pg-service/src/workspace_overlay.rs`) | `slots: Vec<SlotOverlay>`, `pub(crate) verdicts: Mutex<VerdictCache>`, `pub(crate) suggestions: Mutex<SuggestCache>`, `word_lists: RwLock<HeldWordLists>`, `text_policy: RwLock<TextPolicyState>`, `documents: Mutex<Documents>`, `revision: AtomicU64` | Mutable across workspace ops |

Per-grammar identity hashing, language binding, ADR 0020 uniqueness validation, and `ready.grammars`
entries live in `pg-service/src/session_slot.rs` (`pub struct GrammarInput`,
`pub struct GrammarEntry`, re-exported from `session.rs` and `lib.rs`; crate-internal
`Segmentation`, `ConfigIdentity`, `compute_bound_languages`, `validate_grammar_bindings`,
`hash_session_config`, `compute_session_static_inputs_hash`, and `compute_*_inputs_stamp`).

`WorkspaceOverlay::revision(&self) -> u64` (`pub(crate)`, currently `#[cfg_attr(not(test), allow(dead_code))]`)
combines the workspace `AtomicU64` counter with the sum of every slot's `lexicon_revision().number()`
using `saturating_add`. All five mutators advance the revision only on an effective state change
and skip no-ops (verified by `overlay_revision_tracks_all_mutators_and_skips_noops` for word lists,
text policy, training, and live documents, plus real supplied-lexicon adds/removes):

1. **Word lists (`replace_word_lists`):** bumps `revision` only when `before != after` SHA-256 for
   the updated language.
2. **Text policy (`set_pgpack_text_policy`, `set_workspace_text_policy`,
   `clear_workspace_text_policy`):** bumps `revision` only when `before.effective != after.effective`.
3. **Training (`replace_training_of`):** bumps `revision` only when `Option` presence changes or
   `**a != **b`.
4. **Supplied lexicon (`SuppliedLexiconRuntime`):** real additions/removals advance the slot's
   monotonic `Revision`, which `WorkspaceOverlay::revision()` sums automatically; no-op changes
   leave it unchanged.
5. **Live documents (`ops/document_stats.rs` via `session.documents()`):** calls
   `session.overlay.bump_revision()` only when `docs.close` removes an existing document or when a
   replace/edit/step changes openness, totals, or `checked_types`.

### 2. Exact `Arc<RuleCache>` sharing across overlay parsers

`RuleCache` (`pub struct RuleCache` in `pg-rules/src/cache.rs`) is built once from a `Grammar` and
is thereafter read-only. It exposes `pub fn` accessors for its three cache-level switches:

- `edge_prefilter_enabled(&self) -> bool`
- `edge_index_enabled(&self) -> bool`
- `mpr_pair_gate_enabled(&self) -> bool`

`Morpher` (`pub struct Morpher` in `pg-parse/src/morpher.rs`) stores `cache: Arc<RuleCache>` and
exposes:

- `pub fn matches_rule_cache_switches(&self, switches: &EngineSwitches) -> bool` — checks all three
  cache-level switches above.
- `pub fn shares_rule_cache_with(&self, other: &Morpher) -> bool` — returns
  `Arc::ptr_eq(&self.cache, &other.cache)`.
- Crate-internal `new_with_overlay_sharing` and `configure_sharing_cache`
  (`pg-parse/src/morpher/config.rs`).

Two constructors enforce the sharing boundary:

- **`EngineConfig::build_with_overlay_sharing(&self, base: &Morpher, overlay: Arc<SuppliedRootOverlay>) -> Morpher`**
  (`pub fn` in `pg-parse/src/engine_config.rs`): assumes `base` wraps the target `Grammar` and
  checks `base.matches_rule_cache_switches(&self.switches)`. On match, it shares `base`'s
  `Arc<RuleCache>` and runs `configure_sharing_cache(self)`; on mismatch, it rebuilds cleanly via
  `build_with_overlay(base.grammar_arc_clone(), overlay)`.
- **`SuppliedLexiconRuntime::sharing_rule_cache_with(mut self, base: Arc<Morpher>) -> Self`**
  (`pub fn` in `pg-lexicon/src/runtime.rs`): verifies **both**
  `std::ptr::eq(base.grammar(), self.grammar.as_ref())` **and**
  `base.matches_rule_cache_switches(&self.engine_config.switches)`. If either check fails,
  `shared_base` stays `None` and the runtime compiles its own `RuleCache`. When accepted,
  `morpher`, `preview_morpher`, and `wildcard_morpher` all reuse `shared_base`'s `Arc<RuleCache>`
  through `build_with_overlay_sharing` (and when `shared_base` is `None`, `preview_morpher` and
  `wildcard_morpher` still share the current revision parser's cache).

`SlotOverlay::lexicon` passes `Arc::clone(runtime.grammar_morpher())` into
`SuppliedLexiconRuntime::sharing_rule_cache_with`, so adding supplied roots, previewing stems, or
running wildcard stem search never recompiles `RuleCache` under matching switches.

Because `RuleCache` is a pure read-only function of the immutable `Grammar` and those three
speed-only switches, sharing produces zero HermitCrab parity drift (verified by
`pg-parse/tests/supplied_overlay.rs`, `pg-lexicon/tests/persistence_runtime.rs`, and
`pg-service/src/workspace_overlay.rs`).

### 3. Unified `ResourceProfile`-governed `SecondChanceCache<K, V>`

`pg-service/src/second_chance_cache.rs` (`pub mod second_chance_cache`) provides:

- `pub struct CacheLimits { pub max_entries: usize, pub max_bytes: usize }` (also re-exported at
  `pg_service::CacheLimits`).
- `pub struct CacheStats { pub hits: u64, pub misses: u64, pub insertions: u64, pub evictions: u64, pub invalidations: u64 }`
  (also re-exported at `pg_service::CacheStats`).
- `pub(crate) struct SecondChanceCache<K, V>`: entry- and byte-bounded clock eviction supporting
  `get`, `insert`, `insert_if_absent`, `clear`, `retain`, `set_limits`, `record_miss`, `oldest_key`,
  and `contains_key`. Entries are refused without evicting live entries when `max_entries == 0` or
  `bytes > max_bytes`.

Both session caches wrap `SecondChanceCache` inside private modules (`mod verdict_cache;` and
`mod suggest_cache;` in `pg-service/src/lib.rs`, with `pub struct VerdictCache` publicly re-exported
at `pg_service::verdict::VerdictCache` and `SuggestCache` kept crate-internal):

- **`VerdictCache` (`pg-service/src/verdict_cache.rs`):** keyed by `(grammar_slot, nfd_word)`
  (`VerdictKey(usize, Arc<str>)`), tracking `revisions: HashMap<usize, Revision>`. A revision change
  drops only that slot via `retain(|key, _| key.0 != grammar_slot)`. Plain unstopped `Misspelled`
  verdicts store compact `Slot::NotWord` (zero payload bytes beyond `ENTRY_OVERHEAD + word.len()`).
- **`SuggestCache` (`pg-service/src/suggest_cache.rs`):** keyed by `SuggestKey` (`grammar_id`,
  `config_hash`, `revision`, `slot_revisions`, `word`, `languages`, `max_suggestions`, `max_edits`,
  `cost_table`, `max_cost_bits`, `max_candidates`, `training`, `weights`, `marks`). Multi-grammar
  inserts invalidate only entries matching a changed slot revision via `retain`; single-grammar
  inserts clear when `oldest_key().revision != key.revision`.

`ResourceProfile` (`pub enum` in `pg-service/src/resource_profile.rs`, re-exported as
`pg_service::ResourceProfile` alongside `EngineTarget`) governs memory caps monotonically without
changing `configHash` or `inputsStamp`:

| Profile | `word_mem_cap` | `capture_cap` | Cascade `BuildLimits::bytes` | `DocumentStatsLimits` (native / `wasm32`, `max_docs`) | Verdict cache (entries / bytes) | Suggest cache (entries / bytes) |
| --- | --- | --- | --- | --- | --- | --- |
| `low-memory` | 32 MiB | 64 MiB | 512 MiB | 2 MiB / 1 MiB, 4 | 32,768 / 8 MiB | 4,096 / 4 MiB |
| `balanced` (default) | 100 MiB | 256 MiB | 4096 MiB (4 GiB) | 8 MiB / 4 MiB, 8 | 131,072 / 32 MiB | 16,384 / 16 MiB |
| `throughput` | 256 MiB | 512 MiB | 8192 MiB (8 GiB) | 32 MiB / 8 MiB, 16 | 262,144 / 64 MiB | 65,536 / 64 MiB |

`ResourceProfile::untrusted_pack_limits` also maps `low-memory` to `PackLimits::untrusted_wasm()`
and `balanced`/`throughput` to `PackLimits::untrusted_native()`.
`Session::with_cache_profile(self, profile: ResourceProfile) -> Self` (`pub fn`) forwards to
`WorkspaceOverlay::set_cache_profile`. Today `rust/crates/pg-cli/src/serve.rs` calls
`with_cache_profile`, `with_document_stats_limits`, and (under `#[cfg(feature = "foma-tools")]`)
`with_build_limits` from `--resource-profile`. Future `predict` caches can reuse
`SecondChanceCache<K, V>` directly under the same profile contract.

### 4. Pluggable `CandidateScorer` and `SignalStore` ranking seam

`pg-service/src/ranking/` (`pub mod ranking`) decouples candidate generators (`ops/suggest.rs`,
`ops/stems.rs`, `ops/classify/similarity.rs`, and future `predict`) and `Session` from statistical
scoring formulas:

- **Public exports (`pg_service::ranking`):**
  - `CandidateScorer: Send + Sync` (`scorer.rs`) — defines `weights_used`, `uses_document`,
    `uses_word_shape_signals`, `wants_document_class_probabilities`, `flat_edit_costs`,
    `cheapest_flat_edit`, `suggest_policy`, `score_suggest`, `rescore_suggest_with_penalty`,
    `rerank_cached_suggest`, `sort_suggest`, `sort_costed_edit1`, `prepare_stems`, and
    `score_predict` (default returns `features.model_cost_units`).
  - `StemScorer: Sync` (`scorer.rs`) — per-request stem scoring (`score_row`, `order_row`,
    `order_bound`, `lower_bound`, `cmp_rows`).
  - Typed feature/result structs (`scorer.rs`): `CandidateOrigin` (`Grammar`, `Vouched(Source)`,
    `Dictionary`, `Predicted`), `SuggestFeatures`, `CachedSuggestFeatures`, `SuggestScore`,
    `SuggestSearchPolicy`, `StemFeatures`, and `PredictFeatures`.
  - `SignalStore<'a>` (`signals.rs`) — read-only signal bundle decoupled from `Session`, carrying
    `training: Option<&'a Training>`, `live_document: Option<&'a LiveShape>`,
    `added_roots: Vec<u32>`, crate-internal `cost_table: Option<&'a CostTable>`,
    `max_cost_units: Option<u64>`, `min_edit_units: u64`, `word_lists: Option<&'a HeldWordLists>`,
    `spelling_marks: Option<&'a SpellingMarks>`, `stem_shape: Option<Arc<StemShape>>`,
    `class_signatures: &'a [ClassSignature]`,
    `doc_class_probs: Option<Cow<'a, HashMap<String, f64>>>`, and `context: ContextSignals<'a>`
    (`left_context`, `prefix`, `priors`, `extra: Option<&'a dyn ContextSignalSource>`).
    `SignalStore::word_probabilities` computes `(p_train, p_doc)` across non-guessed readings.
  - `ContextSignalSource: Send + Sync` and `ContextSignals<'a>` (`signals.rs`) — extensibility hook
    for future prefix-DFA, n-gram, or contextual prediction priors.
  - `WeightedLinearScorer` (`weighted_linear.rs`) — default scorer backed by `Arc<SuggestWeights>`
    (`pangloss-suggest-weights/v1`, compiled-in `rust/crates/pg-service/weights/default.toml`) for
    `suggest`/`predict` and `StemWeights::FIXED` for `stems`, with optional
    `stem_doc_weight_override` defaulting to `weights.frequency.document_weight`.
- **Crate-internal adapters (`pub(crate)`):** `SettleAdapter` (bridges `StemScorer` to
  `pg_parse::SettleRank`), `suggest_signals`, `stems_signals`, `rerank_suggest_group`,
  `StemWeights`, `LinearStemScorer`, `SignalStore::{with_cost_table, cost_table}`, and
  `WeightedLinearScorer::with_stem_document_weight`.

`ops/suggest.rs` constructs `WeightedLinearScorer` and calls `ranking::suggest_signals` /
`ranking::rerank_suggest_group`. `ops/stems.rs` routes through `run_slot_with_scorer`,
`ranking::stems_signals`, `scorer.prepare_stems`, and `SettleAdapter`.
`ops/classify/similarity.rs` constructs `WeightedLinearScorer` with default weights. New
statistical formulas or rankers can implement `CandidateScorer` without rewriting candidate
generation, `VerdictCache`, `SuggestCache`, or `Session`.

## Hard invariants

- **Exact cache-sharing preconditions:** `SuppliedLexiconRuntime::sharing_rule_cache_with` only
  reuses `Arc<RuleCache>` when **both** `Grammar` `ptr_eq` and all three `RuleCache` switches
  (`edge_prefilter`, `edge_index`, `mpr_pair_gate`) match; mismatches rebuild cleanly with zero
  HermitCrab parity drift.
- **No-op mutation stability:** `WorkspaceOverlay::revision()` advances only on effective changes
  across lexicon, word lists, text policy, training, and live documents; repeated identical writes
  leave the revision unchanged.
- **Bounded memory without identity drift:** `ResourceProfile` tunes parser caps, cascade build
  bytes, `DocumentStatsLimits`, and `SecondChanceCache` bounds without altering `configHash` or
  `inputsStamp`. Oversized cache entries are refused rather than clearing live entries.
- **Ranking decoupled from generation and session state:** `CandidateScorer` reads only typed
  feature inputs and `SignalStore`, never `Session` locks or wire envelopes; equal scores preserve
  deterministic tie-break ordering.

## Consequences

- Multi-step interactive workflows (adding stems, previewing candidates, running wildcard `stems`,
  and keeping keyboard `CostTable`s warm) avoid recompiling `RuleCache` and `CostTable`s on every
  overlay revision.
- `VerdictCache` and `SuggestCache` share one tested eviction/accounting implementation governed by
  `ResourceProfile`, ready for future `predict` caches and non-CLI host wiring (`pg-wasm`, `pg-ffi`).
- Ranking experiments (`#1339`, `#1384`, and future contextual/neural rankers) sit cleanly behind
  `CandidateScorer` and `SignalStore` with versioned `pangloss-suggest-weights/v1` TOML remaining
  the default.

Related: [widened purpose](0010-multi-language-spelling-prediction-and-analysis.md),
[FieldWorks-compatible segmentation](0011-fieldworks-compatible-segmentation.md),
[look-alike letters are flagged, not folded](0021-lookalike-letters-are-flagged-not-folded.md),
[text intake, normalization, and prefiltering](0024-text-intake-normalization-and-prefiltering.md),
[cascade runtime/compiler seam](0026-cascade-runtime-compiler-seam.md),
[`docs/formats/suggest-weights.md`](../formats/suggest-weights.md), and
[`docs/design/speller-1.0.md`](../design/speller-1.0.md).
