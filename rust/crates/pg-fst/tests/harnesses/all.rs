// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../canonical_tilings.rs"]
mod canonical_tilings;
#[path = "../capture_state_bound.rs"]
mod capture_state_bound;
#[path = "../cost_order_independent.rs"]
mod cost_order_independent;
#[path = "../feasibility_prune.rs"]
mod feasibility_prune;
#[path = "../fst.rs"]
mod fst;
#[path = "../group_end_mask.rs"]
mod group_end_mask;
#[path = "../may_accept.rs"]
mod may_accept;
#[path = "../register_cost.rs"]
mod register_cost;
#[path = "../tail_cutoff.rs"]
mod tail_cutoff;

// One allocator for the program: `pg_cost` counts through it.
#[global_allocator]
static ALLOCATOR: pg_cost::CountingAllocator = pg_cost::CountingAllocator::SYSTEM;

/// `pg_cost` is switched on for the whole process, so its tests need the one process per test that nextest gives.
pub(crate) fn require_one_process_per_test() {
    assert!(
        std::env::var_os("NEXTEST").is_some(),
        "this test reads process-wide cost counters: run it with nextest (`rust/tools/pg.ps1 -Mode test`), which gives each test its own process"
    );
}
