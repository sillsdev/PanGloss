# Optimization Audit: PanGloss vs. `sillsdev/machine` (John Maxwell & HermitCrab Branches)

**Date:** 2026-12-29
**Status:** RESEARCH / AUDIT (no engine code changed here; follow-ups filed as PanGloss `#1951`, `#1952`, `#1953`)

**Audited baselines:**
- **PanGloss `main`:** `30e886d03` (prior to same-day merges `#1725` `5bb3d1b0f`, `#1889` `851fa28dd`, `#1907` `97f741768`, `#1913` `dca1156b6`, which are noted below)
- **`sillsdev/machine` `origin/master`:** `6c86f7a3` (`Add IsAnalysisWordValid (#648)`, merged 2026-12-23)
- **`sillsdev/machine` unmerged branches inspected:** `origin/mergeEquivalentAllomorphs` (`35cffd4a`, 2026-12-29), `origin/add-allMatches-to-Traverse` (`d5942b3e`, PR `#511`), `origin/extend-MergeEquivalentAnalyses` (`ecb4600f`), `origin/useKleeneStar` (`e87e9d23`), `origin/investigate_linear_traverse` (`998bb8af`), `origin/LT-21988` (`c4346993`), plus non-Maxwell HermitCrab performance branches (`origin/perf/hc-supply-set-lookahead` `1afd0155`, `origin/partials-prune` `767c9d70`, `perf/hc-template-replay` `86c666e8`, `origin/alloc-medium` `ddc7f3d8`)

Synthetic examples only; no private project names, unpublished words, or local filesystem paths.

## 1. Summary

Inspecting every merged and unmerged HermitCrab optimization by John Maxwell in `sillsdev/machine` (plus other HermitCrab performance branches) against PanGloss shows that **PanGloss already covers or exceeds almost all 2024–Nov 2026 upstream optimizations** (`#248`, `#282`, `#452`, `#491`, `#493`, `#494`, `#529`, `#539`, `#548`, `#627`, `#655`, `useKleeneStar`). Since the audit baseline `30e886d03`, four additional tracked items landed on `2026-12-29`: `deletion-tail-filter` (`#1725`), `required-slot-lookahead-costs` (`#1934`), `split-class-one-constraint` (`#1889`), and `required-root-gate` (`#1907`, `#1913`).

Two December 2026 upstream optimizations are missing, one upstream change creates a measurable architectural difference, and three smaller items (two non-Maxwell look-ahead branches plus one load-time hoist) are worth tracking:

| Rank | Source (`sillsdev/machine`) | PanGloss Status | Tracking | Mechanism |
|---|---|---|---|---|
| 1 | `origin/mergeEquivalentAllomorphs` (`35cffd4a`, 23 commits) | MISSING | `#1951` | Load-time functional-equivalence merging of homophonous roots across distinct `LexEntry`s (Phase 1) and standalone non-template affix rules (Phase 2), expanding only surviving final parses (`ExpandEquivalentAllomorphs`). |
| 2 | `#648` `IsAnalysisWordValid` (`6c86f7a3`, on `origin/master`) | MISSING | `#1952` | Early analysis-time and lookup-time pruning of `Exclude + Anywhere` co-occurrence rules before FST matching and synthesis. |
| 3 | `#678` `SearchRootAllomorphs` replacing `MergeEquivalentAnalyses` (`25582ca3`, on `origin/master`) | PARTIAL | `#1953` | PanGloss already has a bounded `RootSearchCache`, yet keeps `merge_equivalent_analyses` + `Word::alternatives` + `expand_alternatives` on for the final stratum (`s == 0`). |
| 4 | `origin/perf/hc-supply-set-lookahead` (`1afd0155`) | MISSING | `#1953` | Tracks a `Suppliers` bitmask of walked impure slots so required-slot look-ahead continues past impure slots that cannot synthesize the required material. |
| 5 | `origin/partials-prune` (`767c9d70`) | PARTIAL | `#1953` | `OwesImpossiblePartial` (`PartialRuleLookAhead`) prunes states that already owe a partial rule when no remaining stratum/shape can supply one (`#1155` already covers final-template refusal). |
| 6 | Bonus codebase finding | MISSING | `#1953` | `StratumAnalyzer::slot_trie` (`pg-rules/src/stratum/analyzer.rs:112`, `templates.rs:169`) rebuilds `SlotTrie` via a per-analyzer `OnceCell` on each call instead of once in `RuleCache::build`. |

## 2. Key Findings & Subtleties

### 2.1 `mergeEquivalentAllomorphs` (`#1951`, ledger: `merge-equivalent-allomorphs`)

- Upstream hashes and compares every parser-observable field of an allomorph and its owning morpheme (ignoring ID, name, and gloss), skips non-canonical equivalents during analysis/lookup/synthesis, and expands only surviving parses via `ExpandEquivalentAllomorphs` (enforcing unmerged per-rule `MaxApplicationCount`).
- **Why prior ledger items do not cover this:**
  - `env-split-allomorph-fanout` (rejected at 0.6%–2.2% collapse ceiling plus duplicate-analysis count risk) only measured within-rule environment splits, not homophonous roots across distinct `LexEntry`s or identical standalone affixes across rules.
  - `state-tabled-continuations` explains why conditioned twins with distinct synthesis behavior cannot be merged in the grammar; `twins.rs` only replays within one battery/step and still performs separate lookup, `expand_alternatives`, synthesis, and phonology for each homophonous root.
- **Recommended split:**
  - **Phase 1 (Homophonous roots for head lookup):** self-contained in `RuleCache` / `GrammarFacts`, `pg-parse/src/morpher/lookup.rs`, and final-match expansion in `pg-parse/src/morpher/parse.rs`. Avoids `Linear`-stratum rule ordering, `MergedMaxApplicationCount`, and non-head compounding complexity (note upstream `AnalysisCompoundingRule` itself does not skip non-canonical roots in non-head lookup).
  - **Phase 2 (Standalone non-template affix rules):** gated behind a census. **Soundness constraint:** merging distinct rules at different positions in a `Linear` stratum could permit orders linear ordering forbids, so Phase 2 must restrict to `Unordered` strata or adjacent `Linear` rules.
- **Safety exclusions:** entries with `family.is_some()`, co-occurrence `Others` references, non-free-fluctuating disjunctive siblings, overlay-touched canonical groups, and traced/filtered/stats/partial runs.

### 2.2 `#648` `IsAnalysisWordValid` (`#1952`, ledger: `analysis-exclude-anywhere-cooccurrence`)

- Currently, PanGloss evaluates co-occurrence rules only at the end of synthesis (`pg-rules/src/validity.rs:684,1039,1141,1285`).
- **Two subtleties found in upstream `#648`:**
  1. At lookup time (`Morpher.cs:611`), C#'s `CheckAnalysisCoOccurrenceRules` passes `newAllomorph = null`, omitting `word.RootAllomorph` from `morphList` — so it catches root-owned prohibitions against affixes but misses affix-owned prohibitions naming the root. PanGloss can check both directions.
  2. Upstream `#648` does not check `Blockable`/`Family`, where synthesis blocking can replace a prohibited derivation with an irregular entry. (Check against `fpc`/`hc.dll` when the pin moves.)
- **Two-tier design for PanGloss** (gated behind a `GrammarFacts` `has_exclude_anywhere: bool` fast path and precomputed index to avoid per-check allocations):
  - **Tier A (`LookupReplay::is_feasible`):** runs after `expand_alternatives` on `(alt.root_allomorph, alt.trail)` — catches both directions with zero interaction with `ShapeGraph`, `Twins`, or `AnalysisStateKey`.
  - **Tier B (`analysis_affix.rs`):** runs before FST pattern matching for `hc-whynot`/trace parity, guarded so `ShapeGraph` does not drop shared shape rows and co-occurrence-participating allomorphs do not compromise `AnalysisStateKey`/`Twins` completeness.
- **Why no `docs/divergences/` entry:** Per `docs/divergences/README.md`, divergences record only permanent, intentional differences planned to stay different, while upcoming fixes and speedups belong in GitHub issues. Because `#648` affects `hc-whynot`/trace/work-cap timing rather than final readings (modulo the blocking nuance above) and is already tracked for implementation in PanGloss `#1952`, it is noted here and in the ledger rather than added to `docs/divergences/`.

### 2.3 `#678` Final-Stratum Merging vs. `RootSearchCache` (`#1953`, ledger: `final-stratum-unmerged-ab`)

- Upstream `#678` deleted `MergeEquivalentAnalyses` / `ExpandAlternatives` in favor of a bounded `SearchRootAllomorphs` cache.
- PanGloss already has a stronger `RootSearchCache` (`pg-parse/src/root_search_cache.rs`, 1 MiB cap, 128 slots, work-charged), *and* keeps `merge_equivalent_analyses` on (`pg-parse/src/morpher/parse.rs:165,386,713`).
- On `s > 0` (multi-stratum grammars), merging still avoids re-running deeper strata. On the final stratum `s == 0` (the entire search on single-stratum grammars), outputs feed no deeper stratum, yet merging still computes `AnalysisStateKey`, retains `Word::alternatives` (81–94% of live-frontier memory in `docs/research/alt-yield.md`), runs `AltKey` dedup, clones `source`, and expands alternatives. An A/B experiment toggling `merge_equivalent = false` on `s == 0` only (monitoring `RootSearchCache` slot thrashing) will measure whether dropping it saves instructions and peak RSS.

### 2.4 Non-Maxwell Branches & Load-Time Hoist (`#1953`)

- **`required-slots-past-impure` (`origin/perf/hc-supply-set-lookahead`, `1afd0155`):** `pg-rules/src/stratum/analyzer/required_slots.rs:72` breaks unconditionally at the first impure slot (`if !tables.is_pure(slot_id) { break; }`). Tracking a `Suppliers` bitmask lets the walk continue past impure slots that cannot supply the required slot's material.
- **`owes-impossible-partial` (`origin/partials-prune`, `767c9d70`):** `partial_pos_reach` (`#1155`) covers final-template refusal, not pruning an already-owing state when no remaining stratum/shape can supply a partial rule.
- **`slot-trie-in-rule-cache`:** hoisting `SlotTrie` out of `StratumAnalyzer::slot_trie` (`pg-rules/src/stratum/analyzer.rs:112`, `templates.rs:169`) into `RuleCache::build` removes repeated per-call rebuilds with zero behavioral change.
- **Already covered / skipped non-Maxwell branches:** `perf/hc-template-replay` (`86c666e8`) is skipped because `synthesis-trail-replay-of-syntactic-state` measured 0 of 17,489 variants dying on syntactic/template-order checks. `origin/alloc-medium` (`ddc7f3d8`) is C#-specific. Edge-index, lookup-replay, shape-table, lookahead-on-546, and deletion-star branches are already ported.

### 2.5 Intentionally Skipped Maxwell Branches

- **`origin/add-allMatches-to-Traverse` (`d5942b3e`, PR `#511`) & `origin/investigate_linear_traverse` (`998bb8af`):** PanGloss's ledger records `fst-dedupe-instances` (`machine#594`: 112 of 20,000 fuzz cases differ) and `fst-two-pass-traversal` (`machine#596`: 2.3x instances for 1.6% fewer arc checks). `may_accept` (`#585`), `interchangeable_runs` (`#237`), and `tail_cutoff` (`#808`) handle the hot empty-traversal pathologies without lattice overhead.
- **`origin/extend-MergeEquivalentAnalyses` (`ecb4600f`, PR `#569`/`#583`):** superseded upstream by `#678`; PanGloss rejected full-state memoization (`analysis-memo-net-cost`) and `expand-alternatives-memo` (`machine#584`).
- **`origin/LT-21988` (`c4346993`):** exploratory predecessor to `#282` that dropped duplicate shapes.

## 3. Already-Covered Maxwell Optimizations

| `sillsdev/machine` PR / Branch | Optimization | PanGloss Equivalent | Strength |
|---|---|---|---|
| `#655` (`40b18a60`) + `useKleeneStar` (`e87e9d23`) | Redundant deletion-match pruning + Kleene-star `Iterative` | `analysis_narrowing.rs`, `deletion_star.rs` (`#882`, `#1036`/`#1108`), `StarMask` (`#1302`), `deletion-tail-filter` (`#1725`) | Stronger |
| `#627` (`1eae2268`) | Direct matched-allomorph lookup + syn-FS pre-check | `pg-parse/src/morpher/lookup.rs` (`lexical_lookup_filtered`, `root_applies`) | Equivalent |
| `#548` (`c2454760`) | Filter synthesis by analysis-recorded affix allomorph | `pg-rules/src/morph/synthesis_kernel.rs` (`Recorded::of`, `walk`, `#1286`/`#1293`) | Stronger |
| `#539` (`8983141f`) | Zipper narrowing LHS into matched RHS nodes | `pg-rules/src/rewrite/analysis_narrowing.rs` (`ana_narrow_general`, `union_narrowing_node`) | Equivalent |
| `#529` (`a2f80e28`) | `IsCliticRule` + `IsBlockingStratum` | `pg-rules/src/stratum/analyzer.rs`, `synthesis_affix.rs`, `stratum.rs` | Equivalent |
| `#494` (`7109531e`) | `PriorityUnion(Required, Out)` + `Restrict` | `pg-rules/src/morph/analysis_syntactic.rs`, `immutable_syn.rs` | Stronger |
| `#493` (`52d069f8`) | Check-only template syn-FS + complete `AnalysisStateKey` | `final_template_policy.rs`, `analysis_state_key.rs` | Equivalent |
| `#491` (`b240b7b5`) | `FinalTemplateState` pruning | `final_template_policy.rs`, `templates.rs` (`#1155` `partial_pos_reach`) | Stronger |
| `#452` (`bf3ecdb6`) | `MaxAlternatives` parse limit | `WordBudget` (`work_cap`, `word_timeout`, `capture_cap`, `word_mem_cap`, `#1938`) | Stronger |
| `#282` (`94336406`) | `MergeEquivalentAnalyses` + `ExpandAlternatives` | `stratum/analyzer.rs`, `word.rs:expand_alternatives`, `alt_index.rs` | Stronger (see `#1953`) |
| `#678` (`25582ca3`, cache half) | Per-word `SearchRootAllomorphs` cache | `pg-parse/src/root_search_cache.rs` (`RootSearchCache`, 1 MiB, 128 slots) | Stronger |
| `#248` (`8c973e0a`) | Per-pattern `shapeSet` dedup in `LexicalGuess` | `pg-parse/src/guess.rs` (`shape_set`) | Equivalent |
| `#541` (`511feccf`) | `ResultCompare` lazy ordering fix | `pg-fst/src/traverse.rs` (`is_lazy` inert) | N/A |

## 4. Next Experiments (Measure Before Building)

1. **`#1951` census:** count root equivalence collapse rate (and fraction of `lexical_lookup_filtered` hits on non-canonical roots) plus cross-rule standalone affix collapse rate in `Unordered` strata across live grammars. Build Phase 1 only if homophonous roots account for >=5% of synthesis invocations.
2. **`#1952` census & port:** count `Exclude + Anywhere` co-occurrence rules and hit rates; plan Tier A (`LookupReplay`) and Tier B (`analysis_affix.rs` with `ShapeGraph`/`Twins`/`AnalysisStateKey` guards) for upstream parity.
3. **`#1953` A/B (`final-stratum-unmerged-ab`):** compare callgrind instructions, peak RSS, and `RootSearchCache` hit rate with `merge_equivalent = false` on `s == 0` only.
4. **`#1953` hoist (`slot-trie-in-rule-cache`):** move `SlotTrie` construction into `RuleCache::build`.
5. **`#1953` census (`required-slots-past-impure`):** count how often `required_slots.rs:72` aborts before an unfillable required slot on live grammars.
