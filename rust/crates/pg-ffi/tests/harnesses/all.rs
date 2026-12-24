// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../header_abi.rs"]
mod header_abi;
#[path = "../json_api.rs"]
mod json_api;
#[path = "../service_transcripts.rs"]
mod service_transcripts;

#[path = "../classification_ops_identity.rs"]
mod classification_ops_identity;
#[path = "../grammar_load_panic_boundary.rs"]
mod grammar_load_panic_boundary;
