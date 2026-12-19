// Included test files share support modules (`support/direct.rs`), so each is loaded once per includer.
#![allow(clippy::duplicate_mod)]

#[path = "../analyze_text.rs"]
mod analyze_text;
#[path = "../dictionary_packs.rs"]
mod dictionary_packs;
#[path = "../language_detection.rs"]
mod language_detection;
#[path = "../wordmaker_parity.rs"]
mod wordmaker_parity;
