// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../alpha_gate.rs"]
mod alpha_gate;
#[path = "../analysis_syn_fs_gate.rs"]
mod analysis_syn_fs_gate;
#[path = "../compound_recorder_gate.rs"]
mod compound_recorder_gate;
#[path = "../fst_probe.rs"]
mod fst_probe;
#[path = "../guessed_root_validity_gate.rs"]
mod guessed_root_validity_gate;
#[path = "../max_apps_gate.rs"]
mod max_apps_gate;
#[path = "../metathesis_gate.rs"]
mod metathesis_gate;
#[path = "../morph_gate.rs"]
mod morph_gate;
#[path = "../non_head_root_filter_gate.rs"]
mod non_head_root_filter_gate;
#[path = "../nonhead_resolution_gate.rs"]
mod nonhead_resolution_gate;
#[path = "../p7_segments_union_census.rs"]
mod p7_segments_union_census;
#[path = "../part1_checkpoint.rs"]
mod part1_checkpoint;
#[path = "../phonetic_candidates.rs"]
mod phonetic_candidates;
#[path = "../phonetic_pairs.rs"]
mod phonetic_pairs;
#[path = "../redup_and_free_fluctuation_gate.rs"]
mod redup_and_free_fluctuation_gate;
#[path = "../rewrite_gate.rs"]
mod rewrite_gate;
#[path = "../rule_text_gate.rs"]
mod rule_text_gate;
#[path = "../stats_gate.rs"]
mod stats_gate;
#[path = "../synth_gate_order_gate.rs"]
mod synth_gate_order_gate;
#[path = "../template_partial_gate.rs"]
mod template_partial_gate;
#[path = "../type_lane_gate.rs"]
mod type_lane_gate;
#[path = "../unapplied_rule_counts_reader_gate.rs"]
mod unapplied_rule_counts_reader_gate;
#[path = "../validity_gate.rs"]
mod validity_gate;
