//! Phonological and morphological rules, affix templates, strata, and cascades.
//!
//! Rules are enum dispatch (not trait objects) on the hot path; rule *data* lives in flat
//! per-grammar tables indexed by `RuleId(u32)`.
// The test build holds `tests/shape_graph_heap.rs`, whose allocator needs `unsafe`, so only the shipped build can forbid it.
#![cfg_attr(not(test), forbid(unsafe_code))]
#![cfg_attr(test, deny(unsafe_code))]

// The tests under tests/ compile into this library's own test program, so testing the crate links one program.
#[cfg(test)]
extern crate self as pg_rules;
#[cfg(test)]
#[path = "../tests/harnesses/all.rs"]
mod integration;

pub mod alternative;
pub mod analysis_state_key;
mod battery;
pub mod branch_census;
pub mod bridge;
pub mod cache;
pub mod canonical;
pub mod cascade;
pub mod dead;
pub mod extras;
mod gates;
pub mod grammar_facts;
pub mod immutable_syn;
pub mod metathesis;
pub mod morph;
pub mod observations;
pub mod pair_gate;
pub mod partials;
pub mod pattern_match;
pub mod pattern_text;
pub mod phonetic_candidates;
pub mod phonetic_pairs;
pub mod required_slots;
pub mod rewrite;
pub mod rule_text;
pub mod shadow;
pub mod shape_feat;
pub mod shape_graph;
pub mod shared_values;
pub mod stats;
pub mod stratum;
pub mod surface_probe;
pub mod trace;
pub mod trail;
pub mod validity;
pub mod word;
mod word_budget_cancel;
pub mod word_set;
pub mod word_stats;

pub use word::key::WordKey;
pub use word::{
    FinalTemplateState, MorphRecord, SegmentOwner, SpanAttribution, SpanRecord, Word, WordFlags,
};

/// Flat index of a rule in the grammar's rule tables.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct RuleId(pub u32);
