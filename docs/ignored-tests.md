# Ignored tests and their runners (#717)

Every `#[ignore]` must say `runner: <command>` or cite a broken-test issue `sillsdev/PanGloss#N`. The source guard `rust/crates/pg-cli/tests/ignored_tests_name_a_runner.rs` (part of `source_guards`, run by CI and preland) fails otherwise. A test with no runner is deleted, not ignored.

No scheduled CI job runs the corpus group: the corpora (`samples/data/*-hc.xml`, `*-words.txt`, `*.fwdata`) are private and gitignored, so no runner has them (`rust/tools/corpus-manifest.json` declares them). They run locally with `rust/tools/pg.ps1 -Mode corpus-test -Package <crate>`, which refuses to start when a corpus is missing and runs `--run-ignored all`. No other CI job or script passes `--ignored`, except `rust/tools/typology-speedup.sh` / `.ps1` for `full_corpus_report`. There is no nextest default-filter exclusion in `rust/.config/nextest.toml`.

Counts at the time of the change: 140 `#[ignore]` attributes before (the 162 in the issue counted doc-comment mentions), 4 deleted as dead diagnostics (`grammar_dump_diag.rs` 2, `full_corpus_segmentation_survey`, `count_flags_on_a_project`), 136 kept with a named runner or tracker.

## Private corpus (local runner) (117)

| Crate | File | Test | Reason and runner |
|---|---|---|---|
| pg-cli | `src/readiness_verdict/tests.rs` | `amharic_reference_grammar_is_not_supported_citing_overwrite_output` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli |
| pg-cli | `src/readiness_verdict/tests.rs` | `indonesian_reference_grammar_is_not_supported_citing_overwrite_output` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli |
| pg-cli | `src/readiness_verdict/tests.rs` | `sena_reference_grammar_is_not_supported_citing_overwrite_output` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli |
| pg-cli | `tests/fwdata_conformance_gate.rs` | `amharic_new_pipeline_matches_legacy_oracle` | expensive: full 673-word Amharic corpus through two uncapped Grammars; also needs a real FieldWorks project checkout + local gitignored corpus data (samples/data/amharic-hc.xml, amharic-words.txt); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli -Filter amharic_new_pipeline_matches_legacy_oracle |
| pg-cli | `tests/fwdata_conformance_gate.rs` | `conformance_smoke_first_50_words_each_language` | needs a real FieldWorks project checkout + local gitignored corpus data (samples/data/{sena,amharic}-{hc.xml,words.txt}); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli |
| pg-cli | `tests/fwdata_conformance_gate.rs` | `sena3_new_pipeline_matches_legacy_oracle` | expensive: full 7,121-word Sena corpus through two uncapped Grammars; also needs a real FieldWorks project checkout + local gitignored corpus data (samples/data/sena-hc.xml, sena-words.txt); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli -Filter sena3_new_pipeline_matches_legacy_oracle |
| pg-cli | `tests/fwdata_grammar_equivalence_gate.rs` | `amharic_new_pipeline_grammar_matches_legacy_oracle` | needs a real FieldWorks project checkout + local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli |
| pg-cli | `tests/fwdata_grammar_equivalence_gate.rs` | `sena3_new_pipeline_grammar_matches_legacy_oracle` | needs a real FieldWorks project checkout + local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-cli |
| pg-ffi | `tests/abort_safety.rs` | `batch_panic_is_caught_and_handle_stays_usable` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-ffi |
| pg-ffi | `tests/ffi_transport_parity.rs` | `ffi_batch_matches_in_process_for_full_corpus` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-ffi |
| pg-ffi | `tests/ffi_transport_parity.rs` | `ffi_single_word_matches_in_process_for_full_corpus` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-ffi |
| pg-ffi | `tests/generate_round_trip.rs` | `regenerating_a_parsed_words_own_analysis_reproduces_it` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-ffi |
| pg-foma | `src/composite_compile_tests.rs` | `analyze_words_matches_analyze_word_per_word` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/composite_compile_tests.rs` | `mbali_confirms_within_candidate_bound` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/composite_compile_tests.rs` | `sena_diagnostics_preserve_results_and_report_real_confirmation_topology` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/composite_compile_tests.rs` | `unknown_word_returns_empty_outcome` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/emit/aweti_enum_census.rs` | `aweti_enum_census_uncapped_structural` | measurement-only: needs private corpus data (PANGLOSS_CORPUS_ROOT); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma -Filter aweti_enum_census_uncapped_structural |
| pg-foma | `src/emit/aweti_enum_census.rs` | `aweti_enum_census_uncapped_totals` | measurement-only: needs private corpus data (PANGLOSS_CORPUS_ROOT); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma -Filter aweti_enum_census_uncapped_totals |
| pg-foma | `src/emit/structural_and_pattern_tests.rs` | `sena_musandilesera_full_parity` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/precision/tests.rs` | `indonesian_catalog_is_empty` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/precision/tests.rs` | `prule_tail_rewrite_risk_is_false_with_no_phonological_rules` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/precision/tests.rs` | `sena_catalog_finds_the_expected_left_literal_instances` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `src/preexpand/pruning_tests.rs` | `amharic_pruned_composites_are_a_subset_of_flat` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f1_large_lexicon_gate.rs` | `a_emits_and_compiles` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f1_large_lexicon_gate.rs` | `b_recall_first_120_words` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f1_large_lexicon_gate.rs` | `c_mbali_covers_both_engine_sequences` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f1_large_lexicon_gate.rs` | `d_nonsense_word_proposes_nothing` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f2_junction_gate.rs` | `a_emits_and_compiles` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f2_junction_gate.rs` | `b_recall_full_corpus_minus_redup` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f2_junction_gate.rs` | `c_junction_spot_checks` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f2_junction_gate.rs` | `d_nonsense_word_proposes_nothing` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f3_interdigitation_gate.rs` | `a_emits_and_compiles` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f3_interdigitation_gate.rs` | `b_recall_first_100_words_is_100_percent` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f3_interdigitation_gate.rs` | `c_end_to_end_multiset_parity` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f3_interdigitation_gate.rs` | `d_nonsense_word_proposes_boundedly_and_never_panics` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f4_composite_gate.rs` | `a_overgeneration_pruned_mbali` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f4_composite_gate.rs` | `b_mbali_multiplicity_matches_full_engine` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f4_composite_gate.rs` | `c_indonesian_redup_words_round_trip` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f4_composite_gate.rs` | `d_no_analysis_word_returns_empty_consistent_with_engine` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/f4_composite_gate.rs` | `e_mini_parity_sena_40_and_indonesian_non_redup` | needs local gitignored corpus data (samples/data/{sena,indonesian}-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/mbugwe_corpus_smoke_gate.rs` | `mbugwe_grammar_compiles_and_oracle_parses_a_sample` | needs local gitignored corpus data (samples/data/mbugwe.fwdata); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/pk1_precision_recall_invariance.rs` | `emit_and_emit_with_precision_strip_are_the_same_call` | needs local gitignored corpus data (samples/data/{sena,indonesian}-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/pk1_precision_recall_invariance.rs` | `indonesian_precision_recall_invariance` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/pk1_precision_recall_invariance.rs` | `sena_miseru_focused_recall_invariance` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma | `tests/pk1_precision_recall_invariance.rs` | `sena_precision_recall_invariance` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma |
| pg-foma-backend | `tests/f3_parity.rs` | `amharic_corpus_words_multiset_parity` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/f3_parity.rs` | `indonesian_121_corpus_words_multiset_parity` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/f3_parity.rs` | `sena_sample_300_multiset_parity` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `amharic_backend_reports_are_complete` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `amharic_production_status_follows_its_partial_inventory` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `aweti_backend_reports_are_complete` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `aweti_production_status_follows_its_partial_inventory` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `every_reference_grammar_has_an_accepted_backend` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `indonesian_backend_reports_are_complete` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `indonesian_production_status_follows_its_partial_inventory` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `mbugwe_backend_reports_are_complete` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `mbugwe_production_status_follows_its_partial_inventory` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `sena_backend_reports_are_complete` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-backend | `tests/five_language_backend_reports_gate.rs` | `sena_production_status_follows_its_partial_inventory` | needs local gitignored corpus data; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend |
| pg-foma-runtime | `src/confirm/tests.rs` | `confirm_bare_root_word_verifies` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-runtime |
| pg-foma-runtime | `src/confirm/tests.rs` | `confirm_rejects_out_of_range_root_index` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-runtime |
| pg-foma-runtime | `src/confirm/tests.rs` | `confirm_rejects_unowned_non_root_morpheme` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-runtime |
| pg-foma-runtime | `src/peel/tests.rs` | `reduplication_recovers_known_corpus_word` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-runtime |
| pg-foma-runtime | `src/peel/tests.rs` | `sena_has_no_redup_rules` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-runtime |
| pg-grammar | `src/load/tests.rs` | `dump_grammar_is_deterministic` | needs local gitignored corpus data (samples/data/{indonesian,amharic,sena}-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/load/tests.rs` | `dump_grammar_reports_headline_counts` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/load/tests.rs` | `loads_amharic` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/load/tests.rs` | `loads_indonesian` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/load/tests.rs` | `loads_sena` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/tests.rs` | `loads_and_segments_amharic` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/tests.rs` | `loads_and_segments_indonesian` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `src/tests.rs` | `loads_and_segments_sena` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-grammar | `tests/compile_refusal_gate.rs` | `real_corpus_refusal_baseline_gate` | needs a real corpus; runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar -Filter real_corpus_refusal_baseline_gate |
| pg-grammar | `tests/p5_closure_property.rs` | `amharic_closure_matches_gate_free_lane_scan` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-grammar |
| pg-parse | `tests/batch_determinism.rs` | `indonesian_batch_is_thread_count_invariant` | needs local gitignored corpus data (samples/data/indonesian-hc.xml, indonesian-words.txt); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/batch_determinism.rs` | `indonesian_batch_output_order_matches_input_order` | needs local gitignored corpus data (samples/data/indonesian-hc.xml, indonesian-words.txt); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/edge_prefilter_gate.rs` | `the_lookup_replay_keeps_reference_corpus_analyses_and_reports_work_steps` | needs the private reference corpora (PANGLOSS_CORPUS_ROOT); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse -Filter the_lookup_replay_keeps_reference_corpus_analyses_and_reports_work_steps |
| pg-parse | `tests/edge_prefilter_gate.rs` | `the_prefilter_keeps_reference_corpus_analyses_and_reports_work_steps` | needs the private reference corpora (PANGLOSS_CORPUS_ROOT); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse -Filter the_prefilter_keeps_reference_corpus_analyses_and_reports_work_steps |
| pg-parse | `tests/free_fluctuation_gate.rs` | `ana_recovers_free_fluctuating_analyses` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/perf_cold_warm_probe.rs` | `sena_cold_vs_warm` | diagnostic instrumentation, not a correctness gate; also needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/reduplication_gate.rs` | `reduplicated_words_keep_their_gold_signature` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/root_trie_gate.rs` | `indonesian_root_trie_indexes_and_looks_up` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/root_trie_gate.rs` | `sena_negative_lookup_is_end_anchored` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/root_trie_gate.rs` | `sena_root_trie_indexes_and_looks_up` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/trace_gate.rs` | `real_indonesian_word_exercises_surface_form_mismatch` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-parse | `tests/trace_rule_sequence_gate.rs` | `real_indonesian_word_renders_a_followable_multi_rule_sequence` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse |
| pg-realize | `tests/n0_gloss_gate.rs` | `amharic_pinned_leipzig_strings` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n0_gloss_gate.rs` | `gloss_path_never_perturbs_parity_signature` | needs local gitignored corpus data (samples/data/{indonesian,amharic,sena}-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n0_gloss_gate.rs` | `indonesian_pinned_leipzig_strings` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n0_gloss_gate.rs` | `sena_multi_analysis_gloss_lines_match_analyses_count_and_order` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n0_gloss_gate.rs` | `sena_pinned_leipzig_strings` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `amharic_bare_root_has_no_features_and_no_extras` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `amharic_plural_only_noun_maps_num` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `amharic_pluralized_possessed_noun_maps_both_num_and_poss` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `amharic_possessed_noun_maps_poss_via_sidecar` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `amharic_sidecar_case_entries_map_as_intended` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `amharic_unmapped_verb_agreement_glosses_land_in_extras` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `both_real_sidecar_files_parse_without_error` | needs local gitignored corpus data (samples/data/{amharic,indonesian}-realize.toml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `indonesian_root_only_word_has_no_extras_through_minimal_sidecar` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `indonesian_voice_prefix_stays_in_extras_via_minimal_sidecar` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `sena_root_only_word_through_empty_map` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `sena_two_morpheme_word_everything_unmapped_goes_to_extras` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n1_ir_gate.rs` | `to_ir_never_panics_on_a_bounded_corpus_sample` | needs local gitignored corpus data (samples/data/*-hc.xml, *-words.txt); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n2_realize_gate.rs` | `amharic_ambiguous_pluralized_possessed_noun_one_complete_one_partial` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n2_realize_gate.rs` | `amharic_plural_only_noun_renders_children` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n2_realize_gate.rs` | `amharic_possessed_noun_renders_your_house` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n2_realize_gate.rs` | `amharic_unmapped_verb_word_falls_back_to_partial_citation_form` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n2_realize_gate.rs` | `amharic_unpossessed_bare_root_renders_with_indefinite_article` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-realize | `tests/n2_realize_gate.rs` | `realize_never_panics_on_a_subsampled_full_corpus_sweep` | needs local gitignored corpus data (samples/data/*-hc.xml, *-words.txt); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-realize |
| pg-rules | `tests/morph_gate.rs` | `sena_affix_and_compounding_rules_compile_and_run_without_panic` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/nonhead_resolution_gate.rs` | `nonhead_resolution_replaces_shape_and_syntactic_fs` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/nonhead_resolution_gate.rs` | `synthesis_non_head_syntactic_fs_gate_rejects_a_mismatched_root` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/nonhead_resolution_gate.rs` | `synthesis_records_non_head_root_morph_in_the_final_signature` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/p7_segments_union_census.rs` | `p7_segments_union_census` | needs local gitignored corpus data (samples/data/{indonesian,amharic}-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/part1_checkpoint.rs` | `compiles_all_amharic_prule_patterns` | needs local gitignored corpus data (samples/data/amharic-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/part1_checkpoint.rs` | `compiles_all_indonesian_prule_patterns` | needs local gitignored corpus data (samples/data/indonesian-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |
| pg-rules | `tests/stratum_gate.rs` | `sena_analysis_stratum_terminates_on_short_words` | needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules |

## Other local runner (7)

| Crate | File | Test | Reason and runner |
|---|---|---|---|
| pg-cli | `tests/diagnostic_trace/trace_off.rs` | `evaluator_instruction_count_matches_the_trace_off_baseline` | needs a pre-change optimized CLI and Valgrind Callgrind; runner: PANGLOSS_TRACE_OFF_BASELINE=<pre-change pangloss> cargo nextest run -p pg-cli --run-ignored ignored-only -E 'test(evaluator_instruction_count_matches_the_trace_off_baseline)' |
| pg-foma | `src/preexpand/pruning_tests.rs` | `configured_environment_child` | child process spawned by configured_environment_overrides_reach_the_emitter; runner: that parent test |
| pg-foma | `tests/f0_viability.rs` | `print_rule_lexc_for_oracle` | dumps lexc for the foma oracle (docs/research/pg-foma-f0-viability-oracle.md); runner: cargo test -p pg-foma --test f0_viability -- --ignored --nocapture print_rule_lexc_for_oracle |
| pg-foma | `tests/f0_viability.rs` | `print_toy_lexc_for_oracle` | dumps lexc for the foma oracle (docs/research/pg-foma-f0-viability-oracle.md); runner: cargo test -p pg-foma --test f0_viability -- --ignored --nocapture print_toy_lexc_for_oracle |
| pg-foma-backend | `tests/typology_speedup.rs` | `full_corpus_report` | runs the full conformance corpus through both engines; runner: rust/tools/typology-speedup.sh |
| pg-parse | `tests/word_timeout_pathological_gate.rs` | `the_unbounded_work_constant_is_what_an_unbounded_run_takes` | slow: runs the pathological word to completion; runner: cargo nextest run -p pg-parse --run-ignored ignored-only -E 'test(the_unbounded_work_constant_is_what_an_unbounded_run_takes)' |
| pg-parse | `tests/xample_migration_differential_gate.rs` | `xample_migration_differential_gate` | needs the FieldWorks/XAMPLE witness (a Windows host with FieldWorks and HC_CONFORMANCE_SUITE at a suite checkout that has it); runner: rust/tools/pg.ps1 -Mode test -Package pg-parse -Filter xample_migration_differential_gate -- --ignored |

## Regeneration helper (4)

| Crate | File | Test | Reason and runner |
|---|---|---|---|
| pg-cli | `src/make_report/tests.rs` | `regenerate_make_report_golden_md` | regeneration helper, not a gate: rewrites the golden after a reviewed change; runner: cargo test -p pg-cli --lib -- --ignored regenerate_make_report_golden_md |
| pg-cli | `src/readiness_verdict/tests.rs` | `regenerate_readiness_verdict_golden_json` | regeneration helper, not a gate: rewrites the golden after a reviewed change; runner: cargo test -p pg-cli --lib -- --ignored regenerate_readiness_verdict_golden_json |
| pg-foma-backend | `src/coverage_ledger/tests.rs` | `regenerate_coverage_ledger_golden_json` | regeneration helper, not a gate: rewrites the golden after a reviewed change; runner: cargo test -p pg-foma-backend --lib -- --ignored regenerate_coverage_ledger_golden_json |
| pg-foma-backend | `src/plan_diagram/tests.rs` | `regenerate_plan_diagram_golden_mermaid` | regeneration helper, not a gate: rewrites the golden after a reviewed change; runner: cargo test -p pg-foma-backend --lib -- --ignored regenerate_plan_diagram_golden_mermaid |

## Broken (issue filed) (4)

| Crate | File | Test | Reason and runner |
|---|---|---|---|
| pg-foma-backend | `tests/circumfix_candidate_selection.rs` | `circumfix_reduplication_recall_parity` | sillsdev/PanGloss#608: the proposer misses this cell's non-ASCII spelling; broken until that issue is fixed |
| pg-parse | `tests/adhoc_fieldworks_witnesses.rs` | `fieldworks_witness_of_affix_environment_copies_matches_the_oracle` | the suite lists this witness stale in fieldworks-stale-witnesses.tsv until it is regenerated (fpc issue #2); broken, tracked by sillsdev/PanGloss#720 |
| pg-parse | `tests/adhoc_fieldworks_witnesses.rs` | `fieldworks_witness_of_variant_enclitic_first_matches_the_oracle` | the suite lists this witness stale in fieldworks-stale-witnesses.tsv until it is regenerated (fpc issue #2); broken, tracked by sillsdev/PanGloss#720 |
| pg-parse | `tests/adhoc_fieldworks_witnesses.rs` | `fieldworks_witness_of_variant_msa_copies_matches_the_oracle` | the suite lists this witness stale in fieldworks-stale-witnesses.tsv until it is regenerated (fpc issue #2); broken, tracked by sillsdev/PanGloss#720 |

## fst-2 (cascade, owned by the fst-2 lead) (4)

| Crate | File | Test | Reason and runner |
|---|---|---|---|
| pg-foma-backend | `tests/cascade_fuzz_gate.rs` | `t2_restricted_parse_through_the_cascade_confirm` | waits for confirm_pin_groups (not yet in pg-foma-runtime); runner: cargo test -p pg-foma-backend --test cascade_fuzz_gate -- --ignored t2_restricted_parse_through_the_cascade_confirm once it lands (fst-2 lead) |
| pg-foma-backend | `tests/cascade_sena_recall.rs` | `sena_recall_against_hc` | reads a local grammar and word list (samples/data); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-foma-backend -Filter sena_recall_against_hc |
| pg-foma-backend | `tests/cascade_w5_fuzz.rs` | `a_local_grammar_is_admitted_or_refused_by_name` | reads a local grammar named by PG_CASCADE_XML; runner: PG_CASCADE_XML=<grammar.xml> cargo test -p pg-foma-backend --test cascade_w5_fuzz -- --ignored a_local_grammar_is_admitted_or_refused_by_name |
| pg-foma-backend | `tests/cascade_w5_fuzz.rs` | `admission_census_of_named_grammars` | reads grammar files named by CASCADE_ADMIT; runner: CASCADE_ADMIT=<files> cargo test -p pg-foma-backend --test cascade_w5_fuzz -- --ignored admission_census_of_named_grammars |
