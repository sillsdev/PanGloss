// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[cfg(feature = "old-fst")]
#[path = "../admission_single_owner_gate.rs"]
mod admission_single_owner_gate;
#[cfg(feature = "old-fst")]
#[path = "../advice_catalog_contract.rs"]
mod advice_catalog_contract;
#[cfg(feature = "old-fst")]
#[path = "../apply_path_refusal_gate.rs"]
mod apply_path_refusal_gate;
#[cfg(feature = "old-fst")]
#[path = "../backend_accuracy_gate.rs"]
mod backend_accuracy_gate;
#[cfg(feature = "old-fst")]
#[path = "../backend_capability_cards_contract.rs"]
mod backend_capability_cards_contract;
#[cfg(feature = "old-fst")]
#[path = "../backend_mechanism_graph.rs"]
mod backend_mechanism_graph;
#[cfg(feature = "old-fst")]
#[path = "../backend_optimizer_calibration.rs"]
mod backend_optimizer_calibration;
#[path = "../backend_promoted_fixtures.rs"]
mod backend_promoted_fixtures;
#[cfg(feature = "old-fst")]
#[path = "../backend_runtime_cache_gate.rs"]
mod backend_runtime_cache_gate;
#[cfg(feature = "old-fst")]
#[path = "../backend_runtime_oracle_bound_gate.rs"]
mod backend_runtime_oracle_bound_gate;
#[cfg(feature = "old-fst")]
#[path = "../backend_scoreboard_gate.rs"]
mod backend_scoreboard_gate;
#[cfg(feature = "old-fst")]
#[path = "../backend_seam_gate.rs"]
mod backend_seam_gate;
#[cfg(feature = "old-fst")]
#[path = "../backend_selection_contract.rs"]
mod backend_selection_contract;
#[cfg(feature = "old-fst")]
#[path = "../bare_root_compile_time_discharge.rs"]
mod bare_root_compile_time_discharge;
#[path = "../before_compounding_refusal.rs"]
mod before_compounding_refusal;
#[cfg(feature = "old-fst")]
#[path = "../bistratal_overlapping_segment_representation_foma_analyzer_compiles.rs"]
mod bistratal_overlapping_segment_representation_foma_analyzer_compiles;
#[cfg(feature = "old-fst")]
#[path = "../candidate_filter_contract.rs"]
mod candidate_filter_contract;
#[cfg(feature = "old-fst")]
#[path = "../candidate_filter_fixture_weight.rs"]
mod candidate_filter_fixture_weight;
#[cfg(feature = "old-fst")]
#[path = "../candidate_filter_model_check.rs"]
mod candidate_filter_model_check;
#[cfg(feature = "old-fst")]
#[path = "../candidate_filter_shadow_gate.rs"]
mod candidate_filter_shadow_gate;
#[path = "../cascade_admission_census.rs"]
mod cascade_admission_census;
#[path = "../cascade_env_witness_gate.rs"]
mod cascade_env_witness_gate;
#[path = "../cascade_fuzz_gate.rs"]
mod cascade_fuzz_gate;
#[path = "../cascade_phon_edit_differential.rs"]
mod cascade_phon_edit_differential;
#[path = "../cascade_query_gate.rs"]
mod cascade_query_gate;
#[path = "../cascade_query_head_conformance_sweep.rs"]
mod cascade_query_head_conformance_sweep;
#[path = "../cascade_screen_agreement.rs"]
mod cascade_screen_agreement;
#[path = "../cascade_screen_conformance_gate.rs"]
mod cascade_screen_conformance_gate;
#[path = "../cascade_sena_recall.rs"]
mod cascade_sena_recall;
#[path = "../cascade_w11_templates.rs"]
mod cascade_w11_templates;
#[path = "../cascade_w5_fuzz.rs"]
mod cascade_w5_fuzz;
#[path = "../cascade_w6_fuzz.rs"]
mod cascade_w6_fuzz;
#[path = "../cascade_w9_fuzz.rs"]
mod cascade_w9_fuzz;
#[cfg(feature = "old-fst")]
#[path = "../circumfix_candidate_selection.rs"]
mod circumfix_candidate_selection;
#[cfg(feature = "old-fst")]
#[path = "../circumfix_cross_product_and_infix_drop_candidate_selection.rs"]
mod circumfix_cross_product_and_infix_drop_candidate_selection;
#[cfg(feature = "old-fst")]
#[path = "../closure_unbounded_realizational.rs"]
mod closure_unbounded_realizational;
#[cfg(feature = "old-fst")]
#[path = "../compound_identity_recovery.rs"]
mod compound_identity_recovery;
#[cfg(feature = "old-fst")]
#[path = "../conformance_coverage_gate.rs"]
mod conformance_coverage_gate;
#[cfg(feature = "old-fst")]
#[path = "../cover_bistratal_overlapping_segment_representation.rs"]
mod cover_bistratal_overlapping_segment_representation;
#[cfg(feature = "old-fst")]
#[path = "../cover_compounding.rs"]
mod cover_compounding;
#[cfg(feature = "old-fst")]
#[path = "../cover_compounding_recursive_depth_bound.rs"]
mod cover_compounding_recursive_depth_bound;
#[cfg(feature = "old-fst")]
#[path = "../cover_mpr_groups.rs"]
mod cover_mpr_groups;
#[cfg(feature = "old-fst")]
#[path = "../cover_multiple_application_chain.rs"]
mod cover_multiple_application_chain;
#[cfg(feature = "old-fst")]
#[path = "../cover_realizational_morphology_constraints.rs"]
mod cover_realizational_morphology_constraints;
#[cfg(feature = "old-fst")]
#[path = "../cover_recursive_endocentric_compounding.rs"]
mod cover_recursive_endocentric_compounding;
#[cfg(feature = "old-fst")]
#[path = "../cover_right_to_left_bounded_quantifier_rewrite.rs"]
mod cover_right_to_left_bounded_quantifier_rewrite;
#[cfg(feature = "old-fst")]
#[path = "../cover_subrule_morphosyntactic_gating.rs"]
mod cover_subrule_morphosyntactic_gating;
#[cfg(feature = "old-fst")]
#[path = "../cover_unordered_morph_rules.rs"]
mod cover_unordered_morph_rules;
#[cfg(feature = "old-fst")]
#[path = "../coverage_citation_liveness.rs"]
mod coverage_citation_liveness;
#[cfg(feature = "old-fst")]
#[path = "../cross_table_root_respelling_gate.rs"]
mod cross_table_root_respelling_gate;
#[path = "../deletion_reduplication_exception_fixture.rs"]
mod deletion_reduplication_exception_fixture;
#[cfg(feature = "old-fst")]
#[path = "../deterministic_eligibility_gate.rs"]
mod deterministic_eligibility_gate;
#[cfg(feature = "old-fst")]
#[path = "../envelope_agrees_with_compiler_gate.rs"]
mod envelope_agrees_with_compiler_gate;
#[cfg(feature = "old-fst")]
#[path = "../epenthesis_structural_route_containment.rs"]
mod epenthesis_structural_route_containment;
#[cfg(feature = "old-fst")]
#[path = "../exercises_tag_liveness.rs"]
mod exercises_tag_liveness;
#[cfg(feature = "old-fst")]
#[path = "../f3_parity.rs"]
mod f3_parity;
#[cfg(feature = "old-fst")]
#[path = "../f5_diacritics_gate.rs"]
mod f5_diacritics_gate;
#[cfg(feature = "old-fst")]
#[path = "../f6_reduplication_peel_chain_depth.rs"]
mod f6_reduplication_peel_chain_depth;
#[cfg(feature = "old-fst")]
#[path = "../faithfulness_coverage_gate.rs"]
mod faithfulness_coverage_gate;
#[cfg(feature = "old-fst")]
#[path = "../five_language_backend_reports_gate.rs"]
mod five_language_backend_reports_gate;
#[path = "../flag_replace_scope.rs"]
mod flag_replace_scope;
#[cfg(feature = "old-fst")]
#[path = "../free_fluctuation_containment.rs"]
mod free_fluctuation_containment;
#[cfg(feature = "old-fst")]
#[path = "../grammar_health_publication_gate.rs"]
mod grammar_health_publication_gate;
#[cfg(feature = "old-fst")]
#[path = "../grammar_semantics_owner_gate.rs"]
mod grammar_semantics_owner_gate;
#[path = "../health_finding_seam.rs"]
mod health_finding_seam;
#[cfg(feature = "old-fst")]
#[path = "../late_structural_anchor_recall.rs"]
mod late_structural_anchor_recall;
#[cfg(feature = "old-fst")]
#[path = "../mechanism_provider_gate.rs"]
mod mechanism_provider_gate;
#[cfg(feature = "old-fst")]
#[path = "../mentanukam_multiplicity_recovered_by_confirm.rs"]
mod mentanukam_multiplicity_recovered_by_confirm;
#[cfg(feature = "old-fst")]
#[path = "../metathesis_across_morphs_gate.rs"]
mod metathesis_across_morphs_gate;
#[cfg(feature = "old-fst")]
#[path = "../morphotactics_boundary_cleanup_slice.rs"]
mod morphotactics_boundary_cleanup_slice;
#[cfg(feature = "old-fst")]
#[path = "../oracle_work_determinism_gate.rs"]
mod oracle_work_determinism_gate;
#[cfg(feature = "old-fst")]
#[path = "../orthogonal_basis_group_a.rs"]
mod orthogonal_basis_group_a;
#[cfg(feature = "old-fst")]
#[path = "../orthogonal_basis_group_b.rs"]
mod orthogonal_basis_group_b;
#[cfg(feature = "old-fst")]
#[path = "../parity_divergence_census.rs"]
mod parity_divergence_census;
#[cfg(feature = "old-fst")]
#[path = "../pattern_root_regex_route_gate.rs"]
mod pattern_root_regex_route_gate;
#[path = "../permanent_variant_refusals.rs"]
mod permanent_variant_refusals;
#[cfg(feature = "old-fst")]
#[path = "../phase_c_chain_scale.rs"]
mod phase_c_chain_scale;
#[path = "../pk2_eliminate_flag_oracle.rs"]
mod pk2_eliminate_flag_oracle;
#[cfg(feature = "old-fst")]
#[path = "../plan_interaction_coverage_gate.rs"]
mod plan_interaction_coverage_gate;
#[cfg(feature = "old-fst")]
#[path = "../predicate_negative_witness_gate.rs"]
mod predicate_negative_witness_gate;
#[cfg(feature = "old-fst")]
#[path = "../process_morphology_route_gate.rs"]
mod process_morphology_route_gate;
#[cfg(feature = "old-fst")]
#[path = "../proposal_recall_gate.rs"]
mod proposal_recall_gate;
#[cfg(feature = "old-fst")]
#[path = "../recursive_compound_spelling_gate.rs"]
mod recursive_compound_spelling_gate;
#[path = "../segment_natural_class_table_binding_discriminates.rs"]
mod segment_natural_class_table_binding_discriminates;
#[cfg(feature = "old-fst")]
#[path = "../spelling_coverage_gate.rs"]
mod spelling_coverage_gate;
#[cfg(feature = "old-fst")]
#[path = "../strategy_aware_capability_gate.rs"]
mod strategy_aware_capability_gate;
#[cfg(feature = "old-fst")]
#[path = "../strategy_coverage_join_gate.rs"]
mod strategy_coverage_join_gate;
#[cfg(feature = "old-fst")]
#[path = "../structural_witness_gate.rs"]
mod structural_witness_gate;
#[path = "../subrecipe_dossier_contract.rs"]
mod subrecipe_dossier_contract;
#[cfg(feature = "old-fst")]
#[path = "../trusted_selected_build_gate.rs"]
mod trusted_selected_build_gate;
#[cfg(feature = "old-fst")]
#[path = "../witnessed_strategy_coverage_gate.rs"]
mod witnessed_strategy_coverage_gate;
#[cfg(feature = "old-fst")]
#[path = "../worker_execution_limits_contract.rs"]
mod worker_execution_limits_contract;
