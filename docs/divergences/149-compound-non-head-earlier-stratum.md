# 149: A compounding rule searches its own and earlier strata for non-head roots; hc.dll searches only its own stratum

Kind: behavioural (finds readings hc.dll misses).
Status: temporary: remove when the Machine change for sillsdev/machine#738 lands and the oracle pin moves past it. Upstream: sillsdev/machine#738; PanGloss #1701.
Reference-defect rows: `edge-cases/fieldworks-compound-rules`, `edge-cases/null-prefix-root-initial-deletion-later-suffix`, `edge-cases/prefix-required-environment-after-epenthesis-later-compound`, `edge-cases/spelling-coverage-compound-singleton-boundary` (sillsdev/machine#738; PanGloss#1701). Each row is a temporary divergence from hc.dll; delete a case from this line when its row closes.

All four cases (including the 98 `S0` non-head compound readings under `S1` compounding rules added in fpc#339: 2 in `null-prefix-root-initial-deletion-later-suffix`, 12 in `prefix-required-environment-after-epenthesis-later-compound`, and 84 in `spelling-coverage-compound-singleton-boundary`) are now marked as `reference-defect` rows in the suite's `status.yaml`; those 98 entries moved out of `rust/tools/oracle-conformance-known-divergences.json`, and the four IDs stay in `rust/tools/known-conformance-divergences.txt`.

## Decision

When a compounding rule in stratum `k` analyses a split, synthesis never runs earlier strata's phonological rules, morphological rules, or templates on `CurrentNonHead`; a non-head root enters stratum `k`'s compounding rule with its raw lexical shape. Analysis therefore searches active root strata in `0..=k` in deterministic order (`k` alone when `k == 0` or no earlier stratum holds grammar entries or supplied roots), deduplicating `(AllomorphId, LexEntryId)` across strata and resolving each root with its own stratum `s`. Earlier strata's rules are not run in reverse on the non-head.

The prefix walk (`eligible_prefix_ends`, `prefix_roots`), affixed non-head lookup and filter (`readings_of`, `affixed_non_head_kinds`, `Filter::root_ends`), supplied-root overlay detection (`SuppliedRootOverlay::has_roots_in`), and FST screen candidate set (`non_head_admits` widened from `==` to `<=`) follow the same `0..=k` rule. Fast paths bail to `None` when an earlier active stratum uses a different `TableId` than stratum `k`.

Head lookup stays restricted to the compounding rule's own stratum (`root_stratum == aw.stratum`), and non-heads from later strata (`j > k`) stay excluded.

## C# site

`AnalysisCompoundingRule.Apply` (`AnalysisCompoundingRule.cs`): searches only `word.Stratum`'s root trie.

## Rust site

- `pg-rules/src/stratum.rs` (`NonHeadLookup::has_extra_roots_in`, `SelectedLookup`)
- `pg-rules/src/morph/analysis_non_head.rs` (`active_non_head_strata`, `non_head_prefix_walk`, `FirstMembers`)
- `pg-rules/src/morph/analysis_compound.rs` (`ana_compound_subrule_pass`)
- `pg-rules/src/morph/affixed_non_head.rs` (`Filter::root_ends`, `readings_of`)
- `pg-parse/src/overlay.rs` (`SuppliedRootOverlay::has_roots_in`)
- `pg-parse/src/morpher/non_head_lookup.rs` (`build_non_head_eligible`, `build_affixed_non_head_kinds`, `MorpherLookup::has_extra_roots_in`)
- `pg-foma/src/cascade_intersect/lex.rs` (`non_head_admits`)
- Tests: `pg-parse/tests/compound_stratum.rs`, `pg-foma/src/cascade_intersect/query/tests.rs` (`non_head_sets`)
