// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../adhoc_affix_copies.rs"]
mod adhoc_affix_copies;
#[path = "../adhoc_allomorph_copies.rs"]
mod adhoc_allomorph_copies;
#[path = "../adhoc_cooccurrence_occurrences.rs"]
mod adhoc_cooccurrence_occurrences;
#[path = "../adhoc_fieldworks_witnesses.rs"]
mod adhoc_fieldworks_witnesses;
#[path = "../adhoc_morpheme_variant_copies.rs"]
mod adhoc_morpheme_variant_copies;
#[path = "../adjacent_copy_captures.rs"]
mod adjacent_copy_captures;
#[path = "../affixed_nonhead_filter_gate.rs"]
mod affixed_nonhead_filter_gate;
#[path = "../allo_req_syn_fs_prune_gate.rs"]
mod allo_req_syn_fs_prune_gate;
#[path = "../analysis_order_gate.rs"]
mod analysis_order_gate;
#[path = "../batch_determinism.rs"]
mod batch_determinism;
#[path = "../batch_morph_spans.rs"]
mod batch_morph_spans;
#[path = "../bracket_pattern_affix_form.rs"]
mod bracket_pattern_affix_form;
#[path = "../cascade_hc_characterisation.rs"]
mod cascade_hc_characterisation;
#[path = "../cd_set_gate.rs"]
mod cd_set_gate;
#[path = "../clitic_template_state_gate.rs"]
mod clitic_template_state_gate;
#[path = "../compile_load_differential.rs"]
mod compile_load_differential;
#[path = "../compound_affixed_nonhead_gate.rs"]
mod compound_affixed_nonhead_gate;
#[path = "../compound_head_gate.rs"]
pub(crate) mod compound_head_gate;
#[path = "../compound_member_features.rs"]
mod compound_member_features;
#[path = "../compound_nonhead_prod_restriction_gate.rs"]
mod compound_nonhead_prod_restriction_gate;
#[path = "../compound_nonhead_stem_name.rs"]
mod compound_nonhead_stem_name;
#[path = "../compound_rows_gate.rs"]
mod compound_rows_gate;
#[path = "../compound_split_skip_gate.rs"]
mod compound_split_skip_gate;
#[path = "../compound_stratum.rs"]
mod compound_stratum;
#[path = "../copy_agreement_featureless.rs"]
mod copy_agreement_featureless;
#[path = "../copy_alignment_optional.rs"]
mod copy_alignment_optional;
#[path = "../cross_table_metathesis_surface_match_gate.rs"]
mod cross_table_metathesis_surface_match_gate;
#[path = "../csharp_port_affix_process.rs"]
mod csharp_port_affix_process;
#[path = "../csharp_port_affix_template.rs"]
mod csharp_port_affix_template;
#[path = "../csharp_port_compounding.rs"]
mod csharp_port_compounding;
#[path = "../csharp_port_generation.rs"]
mod csharp_port_generation;
#[path = "../csharp_port_lex_entry.rs"]
mod csharp_port_lex_entry;
#[path = "../csharp_port_metathesis.rs"]
mod csharp_port_metathesis;
#[path = "../csharp_port_morpher.rs"]
mod csharp_port_morpher;
#[path = "../csharp_port_rewrite.rs"]
mod csharp_port_rewrite;
#[path = "../deletion_filter_generated.rs"]
pub(crate) mod deletion_filter_generated;
#[path = "../deletion_review_cases.rs"]
mod deletion_review_cases;
#[path = "../deletion_star_only_stem.rs"]
mod deletion_star_only_stem;
#[path = "../deletion_star_reread.rs"]
mod deletion_star_reread;
#[path = "../deletion_star_sets.rs"]
mod deletion_star_sets;
#[path = "../deletion_tails.rs"]
mod deletion_tails;
#[path = "../deletion_unapplication_pruning.rs"]
mod deletion_unapplication_pruning;
#[path = "../disjunctive_recheck_gate.rs"]
mod disjunctive_recheck_gate;
#[path = "../do_not_parse.rs"]
mod do_not_parse;
#[path = "../duplicate_candidates.rs"]
mod duplicate_candidates;
#[path = "../early_root_lookup_gate.rs"]
mod early_root_lookup_gate;
#[path = "../edge_prefilter_gate.rs"]
mod edge_prefilter_gate;
#[path = "../environment_empty_match.rs"]
mod environment_empty_match;
#[path = "../environment_rebinding.rs"]
mod environment_rebinding;
#[path = "../environment_widened_segment.rs"]
mod environment_widened_segment;
#[path = "../exact_analysis_fs_recall.rs"]
mod exact_analysis_fs_recall;
#[path = "../far_side_env_merge.rs"]
mod far_side_env_merge;
#[path = "../featureless_modify_from_input.rs"]
mod featureless_modify_from_input;
#[path = "../featureless_wide_class_rewrite.rs"]
mod featureless_wide_class_rewrite;
#[path = "../final_template_partial_root_gate.rs"]
mod final_template_partial_root_gate;
#[path = "../final_template_pruning_gate.rs"]
mod final_template_pruning_gate;
#[path = "../free_fluctuation_gate.rs"]
mod free_fluctuation_gate;
#[path = "../fw_metathesis.rs"]
mod fw_metathesis;
#[path = "../generate_morph_spans.rs"]
mod generate_morph_spans;
#[path = "../guess_only_orchestration_gate.rs"]
mod guess_only_orchestration_gate;
#[path = "../guesser_gate.rs"]
mod guesser_gate;
#[path = "../guesser_harmony_rendering.rs"]
mod guesser_harmony_rendering;
#[path = "../identity_projection.rs"]
mod identity_projection;
#[path = "../infix_split_application_gate.rs"]
mod infix_split_application_gate;
#[path = "../lexical_lookup_matched_allomorph.rs"]
mod lexical_lookup_matched_allomorph;
#[path = "../lexical_pattern_trie_exclusion_gate.rs"]
mod lexical_pattern_trie_exclusion_gate;
#[path = "../listed_class_features.rs"]
mod listed_class_features;
#[path = "../loader_n3_pattern_shapes_gate.rs"]
mod loader_n3_pattern_shapes_gate;
#[path = "../lookup_replay_gate.rs"]
mod lookup_replay_gate;
#[path = "../merge_msas_conformance.rs"]
mod merge_msas_conformance;
#[path = "../merged_analyses_fs_generalization.rs"]
mod merged_analyses_fs_generalization;
#[path = "../metathesis_after_deletion.rs"]
mod metathesis_after_deletion;
#[path = "../metathesis_allomorph_env_extent.rs"]
mod metathesis_allomorph_env_extent;
#[path = "../metathesis_every_place.rs"]
mod metathesis_every_place;
#[path = "../metathesis_match_order.rs"]
mod metathesis_match_order;
#[path = "../metathesis_prefix_right_env.rs"]
mod metathesis_prefix_right_env;
#[path = "../modify_open_feature.rs"]
mod modify_open_feature;
#[path = "../mpr_pair_gate.rs"]
mod mpr_pair_gate;
#[path = "../optional_run_tilings.rs"]
mod optional_run_tilings;
#[path = "../partials_preservation.rs"]
mod partials_preservation;
#[path = "../perf_cold_warm_probe.rs"]
mod perf_cold_warm_probe;
#[path = "../phonology_gate.rs"]
mod phonology_gate;
#[path = "../provisional_letters.rs"]
mod provisional_letters;
#[path = "../reduplication_gate.rs"]
mod reduplication_gate;
#[path = "../refuse_listed_stem_guesses.rs"]
mod refuse_listed_stem_guesses;
#[path = "../required_root_gate.rs"]
pub(crate) mod required_root_gate;
#[path = "../restricted_parse_gate.rs"]
mod restricted_parse_gate;
#[path = "../root_trie_gate.rs"]
mod root_trie_gate;
#[path = "../rule_reachability_gate.rs"]
mod rule_reachability_gate;
#[path = "../rules_fired.rs"]
mod rules_fired;
#[path = "../self_copy_rules.rs"]
mod self_copy_rules;
#[path = "../shadowed_allomorphs_gate.rs"]
mod shadowed_allomorphs_gate;
#[path = "../site_filter_gate.rs"]
mod site_filter_gate;
#[path = "../slot_clitic_multiple_application.rs"]
mod slot_clitic_multiple_application;
#[path = "../stats_collector_gate.rs"]
mod stats_collector_gate;
#[path = "../subrule_rounds.rs"]
mod subrule_rounds;
#[path = "../supplied_overlay.rs"]
mod supplied_overlay;
#[path = "../trace_gate.rs"]
mod trace_gate;
#[path = "../trace_phon_gate.rs"]
mod trace_phon_gate;
#[path = "../trace_rule_sequence_gate.rs"]
mod trace_rule_sequence_gate;
#[path = "../trace_stop_reasons.rs"]
mod trace_stop_reasons;
#[path = "../trace_template_outcomes.rs"]
mod trace_template_outcomes;
#[path = "../truncate_morphotactic_identity.rs"]
mod truncate_morphotactic_identity;
#[path = "../unbound_alpha_synthesis.rs"]
mod unbound_alpha_synthesis;
#[path = "../why_not_fieldworks_guids.rs"]
mod why_not_fieldworks_guids;
#[path = "../word_timeout_gate.rs"]
mod word_timeout_gate;
#[path = "../word_timeout_pathological_gate.rs"]
mod word_timeout_pathological_gate;
#[path = "../work_cap_gate.rs"]
mod work_cap_gate;
#[path = "../work_cap_getter.rs"]
mod work_cap_getter;
#[path = "../zero_width_morph_identity.rs"]
mod zero_width_morph_identity;
#[path = "../zero_width_root_morph.rs"]
mod zero_width_root_morph;
