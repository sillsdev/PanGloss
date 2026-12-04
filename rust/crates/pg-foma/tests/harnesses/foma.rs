// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../f0_viability.rs"]
mod f0_viability;
#[path = "../f1_large_lexicon_gate.rs"]
mod f1_large_lexicon_gate;
#[path = "../f2_junction_gate.rs"]
mod f2_junction_gate;
#[path = "../f3_interdigitation_gate.rs"]
mod f3_interdigitation_gate;
#[path = "../f4_composite_gate.rs"]
mod f4_composite_gate;
#[path = "../mbugwe_corpus_smoke_gate.rs"]
mod mbugwe_corpus_smoke_gate;
#[path = "../phase_c_compounding.rs"]
mod phase_c_compounding;
#[path = "../phase_c_strata_depth.rs"]
mod phase_c_strata_depth;
#[path = "../pk1_precision_recall_invariance.rs"]
mod pk1_precision_recall_invariance;
