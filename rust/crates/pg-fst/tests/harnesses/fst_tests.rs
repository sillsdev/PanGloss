// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../canonical_tilings.rs"]
mod canonical_tilings;
#[path = "../capture_state_bound.rs"]
mod capture_state_bound;
#[path = "../feasibility_prune.rs"]
mod feasibility_prune;
#[path = "../fst.rs"]
mod fst;
#[path = "../group_end_mask.rs"]
mod group_end_mask;
#[path = "../may_accept.rs"]
mod may_accept;
#[path = "../tail_cutoff.rs"]
mod tail_cutoff;
