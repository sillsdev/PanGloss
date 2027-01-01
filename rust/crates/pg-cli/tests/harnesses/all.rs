// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../analysis_facts.rs"]
mod analysis_facts;
#[path = "../analyze_text_cli.rs"]
mod analyze_text_cli;
#[path = "../authored_generate_request.rs"]
mod authored_generate_request;
#[path = "../batch_engine.rs"]
mod batch_engine;
#[path = "../batch_lexicon.rs"]
mod batch_lexicon;
#[path = "../batch_screen_first.rs"]
mod batch_screen_first;
#[cfg(unix)]
#[path = "../broken_pipe.rs"]
mod broken_pipe;
#[path = "../build_context_provenance.rs"]
mod build_context_provenance;
#[path = "../compile_errors_contract.rs"]
mod compile_errors_contract;
#[path = "../compound_split_mark.rs"]
mod compound_split_mark;
#[path = "../cost_cli.rs"]
mod cost_cli;
#[path = "../cost_measurement.rs"]
mod cost_measurement;
#[path = "../deletion_pruning_cli.rs"]
mod deletion_pruning_cli;
#[path = "../describe_inventory_gate.rs"]
mod describe_inventory_gate;
#[cfg(any(unix, windows))]
#[path = "../frozen_batch_hard_links.rs"]
mod frozen_batch_hard_links;
#[path = "../fwdata_conformance_gate.rs"]
mod fwdata_conformance_gate;
#[path = "../fwdata_grammar_equivalence_gate.rs"]
mod fwdata_grammar_equivalence_gate;
#[path = "../generate_batch_target.rs"]
mod generate_batch_target;
#[path = "../generate_underspecified_member.rs"]
mod generate_underspecified_member;
#[path = "../grammar_health_artifacts.rs"]
mod grammar_health_artifacts;
#[path = "../grammar_health_shadowed.rs"]
mod grammar_health_shadowed;
#[path = "../guesser_conformance_gate.rs"]
mod guesser_conformance_gate;
#[path = "../import_digest_cli.rs"]
mod import_digest_cli;
#[path = "../import_fieldworks_words_cli.rs"]
mod import_fieldworks_words_cli;
#[path = "../inferred_segment_engine_parity_gate.rs"]
mod inferred_segment_engine_parity_gate;
#[path = "../keyboard_cost_table_cli.rs"]
mod keyboard_cost_table_cli;
#[path = "../morpheme_stats_cli.rs"]
mod morpheme_stats_cli;
#[path = "../motif_contract.rs"]
mod motif_contract;
#[path = "../pack_roundtrip.rs"]
mod pack_roundtrip;
#[path = "../rank_readings_cli.rs"]
mod rank_readings_cli;
#[cfg(any(unix, windows))]
#[path = "../result_cache_cli.rs"]
mod result_cache_cli;
#[path = "../rule_costs_cli.rs"]
mod rule_costs_cli;
#[path = "../scratch_support.rs"]
mod scratch_support;
#[path = "../screen_affected_mutation.rs"]
mod screen_affected_mutation;
#[path = "../screen_cli.rs"]
mod screen_cli;
#[path = "../screen_queries_schema.rs"]
mod screen_queries_schema;
#[path = "../screen_query_cli.rs"]
mod screen_query_cli;
#[path = "../serve_dictionary_refusal.rs"]
mod serve_dictionary_refusal;
#[path = "../serve_document_stats.rs"]
mod serve_document_stats;
#[path = "../serve_effects.rs"]
mod serve_effects;
#[path = "../serve_generate.rs"]
mod serve_generate;
#[path = "../serve_grammar_id.rs"]
mod serve_grammar_id;
#[path = "../serve_inventory.rs"]
mod serve_inventory;
#[path = "../serve_match.rs"]
mod serve_match;
#[path = "../serve_protocol.rs"]
mod serve_protocol;
#[path = "../serve_ready_diagnostics.rs"]
mod serve_ready_diagnostics;
#[path = "../serve_transcripts.rs"]
mod serve_transcripts;
#[path = "../speller_bench_cli.rs"]
mod speller_bench_cli;
#[path = "../speller_measure.rs"]
mod speller_measure;
#[path = "../spelling_marks_cli.rs"]
mod spelling_marks_cli;
#[path = "../stats_manifest_roundtrip.rs"]
mod stats_manifest_roundtrip;
#[cfg(target_os = "linux")]
#[path = "../stats_memory.rs"]
mod stats_memory;
#[path = "../stderr_lines_have_codes.rs"]
mod stderr_lines_have_codes;

#[path = "../translate_cli.rs"]
mod translate_cli;
#[path = "../translate_diff_cli.rs"]
mod translate_diff_cli;
#[path = "../underdefined_measurement_integrity_gate.rs"]
mod underdefined_measurement_integrity_gate;

#[path = "../underdefined_stored_keys_gate.rs"]
mod underdefined_stored_keys_gate;

#[path = "../export_fwmd_cli.rs"]
mod export_fwmd_cli;
#[path = "../export_hc_xml.rs"]
mod export_hc_xml;
#[path = "../facts_command.rs"]
mod facts_command;
#[path = "../find_cli.rs"]
mod find_cli;

#[path = "../reserved_word_boundary.rs"]
mod reserved_word_boundary;

#[path = "../slotted_suffix_left_environment.rs"]
mod slotted_suffix_left_environment;

#[path = "../without_rules.rs"]
mod without_rules;

#[path = "../wide_table_segment_identity.rs"]
mod wide_table_segment_identity;

#[path = "../engine_inputs_gate.rs"]
mod engine_inputs_gate;
#[path = "../error_documents_cli.rs"]
mod error_documents_cli;
#[path = "../usage_errors_cli.rs"]
mod usage_errors_cli;
#[path = "../why_not_cli.rs"]
mod why_not_cli;

#[path = "../diagnostic_trace.rs"]
mod diagnostic_trace;
#[path = "../refuse_listed_stem_guesses_cli.rs"]
mod refuse_listed_stem_guesses_cli;
#[path = "../unsupported_rule_cli.rs"]
mod unsupported_rule_cli;
