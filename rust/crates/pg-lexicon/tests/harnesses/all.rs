// Included test files share support modules (`mod common;`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../class_catalog.rs"]
mod class_catalog;
#[path = "../classification.rs"]
mod classification;
#[path = "../entry_values.rs"]
mod entry_values;
#[path = "../generation_orchestration.rs"]
mod generation_orchestration;
#[path = "../persistence_runtime.rs"]
mod persistence_runtime;
