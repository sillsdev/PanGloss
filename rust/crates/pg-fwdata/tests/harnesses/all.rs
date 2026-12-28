// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../catalog_links.rs"]
mod catalog_links;
#[path = "../compile_real_projects_gate.rs"]
mod compile_real_projects_gate;
#[path = "../fixture_tests.rs"]
mod fixture_tests;
#[path = "../fwbackup_tests.rs"]
mod fwbackup_tests;
#[path = "../lean_import_parity.rs"]
mod lean_import_parity;
#[path = "../measured_import_parity.rs"]
mod measured_import_parity;
#[path = "../metathesis_import.rs"]
mod metathesis_import;
#[path = "../real_projects.rs"]
mod real_projects;
#[path = "../ws_snapshot_digest.rs"]
mod ws_snapshot_digest;
