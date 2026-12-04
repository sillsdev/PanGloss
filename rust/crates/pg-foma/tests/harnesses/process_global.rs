// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../all_fixtures_foma_analyzer_new_no_panic.rs"]
mod all_fixtures_foma_analyzer_new_no_panic;
#[path = "../candidate_filter_passes.rs"]
mod candidate_filter_passes;
