// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../build_command_contract.rs"]
mod build_command_contract;
#[path = "../case_set_schema.rs"]
mod case_set_schema;
#[path = "../conformance_fixtures_gate.rs"]
mod conformance_fixtures_gate;
#[path = "../effective_analysis_target.rs"]
mod effective_analysis_target;
#[path = "../required_slot_shadow_gate.rs"]
mod required_slot_shadow_gate;
#[path = "../template_analysis_conformance.rs"]
mod template_analysis_conformance;
#[path = "../three_language_case_set_lock.rs"]
mod three_language_case_set_lock;
#[path = "../xample_migration_differential_gate.rs"]
mod xample_migration_differential_gate;
