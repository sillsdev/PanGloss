#![forbid(unsafe_code)]

#[cfg(feature = "old-fst")]
pub mod analyzer;
#[cfg(feature = "old-fst")]
pub mod candidate_filter;
pub mod cascade_analyzer;
pub mod compose_budget;
#[cfg(feature = "old-fst")]
pub mod composite;
#[cfg(feature = "old-fst")]
pub mod confirm;
pub mod construction;
#[cfg(feature = "old-fst")]
pub mod emission_support;
pub mod emit_report;
#[cfg(feature = "old-fst")]
pub mod morphotactics;
#[cfg(feature = "old-fst")]
pub mod peel;
pub mod pin_confirm;
#[cfg(feature = "old-fst")]
pub mod tags;
#[cfg(feature = "old-fst")]
pub mod word_timer;
