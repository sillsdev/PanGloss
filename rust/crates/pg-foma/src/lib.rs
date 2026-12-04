#![forbid(unsafe_code)]

macro_rules! workbench_module {
    ($(#[$meta:meta])* pub mod $name:ident $($body:tt)*) => {
        $(#[$meta])*
        #[cfg(feature = "test-support")]
        pub mod $name $($body)*
        #[cfg(not(feature = "test-support"))]
        #[allow(dead_code)]
        pub(crate) mod $name $($body)*
    };
}

#[cfg(test)]
#[cfg(feature = "old-fst")]
mod peel_compile_tests;
#[cfg(feature = "test-support")]
#[cfg(feature = "old-fst")]
pub mod test_support;

#[cfg(feature = "old-fst")]
pub mod admission;
#[cfg(feature = "old-fst")]
pub mod advice_catalog;
#[cfg(feature = "old-fst")]
pub mod analyzer;
#[cfg(feature = "old-fst")]
pub mod backend_selection;
/// Shared compiler classification predicates.
#[cfg(feature = "old-fst")]
pub mod capability;
#[cfg(feature = "old-fst")]
pub mod capability_gate;
pub mod cascade_intersect;
pub mod cascade_parts;
#[cfg(feature = "old-fst")]
pub mod characterization;
pub(crate) mod simultaneous_admission;
#[cfg(feature = "old-fst")]
pub use pg_foma_runtime::candidate_filter;
#[cfg(feature = "test-support")]
pub use pg_foma_runtime::compose_budget;
#[cfg(all(not(feature = "test-support"), feature = "old-fst"))]
pub(crate) use pg_foma_runtime::compose_budget;
#[cfg(feature = "old-fst")]
pub mod composite;
pub use pg_foma_runtime::construction;
pub mod differential;
// The cascade uses part of the meter; the rest serves the quarantined admission prefilter (ADR 0019).
#[cfg_attr(not(feature = "old-fst"), allow(dead_code))]
pub mod meter;
#[cfg(feature = "old-fst")]
pub mod proposer_differential;
#[cfg(feature = "old-fst")]
pub use pg_foma_runtime::confirm;
#[cfg(feature = "old-fst")]
pub mod emit;
#[cfg(feature = "old-fst")]
pub mod enumerate;
pub mod env_witness;
#[cfg(feature = "old-fst")]
pub mod gate;
#[cfg(feature = "old-fst")]
pub mod grammar_health;
#[cfg(test)]
#[cfg(feature = "old-fst")]
mod grammar_health_tests;
#[cfg(feature = "old-fst")]
pub mod grammar_semantics;
#[cfg(feature = "old-fst")]
pub mod junctions;
pub use pg_health::health;
workbench_module! {
    pub mod lower;
}
#[cfg(feature = "old-fst")]
pub use pg_foma_runtime::peel;
#[cfg(feature = "old-fst")]
pub mod plan;
#[cfg(feature = "old-fst")]
workbench_module! {
    pub mod precision;
}
#[cfg(feature = "old-fst")]
mod emptied_morph;
#[cfg(feature = "old-fst")]
mod metathesis_span;
#[cfg(feature = "old-fst")]
pub(crate) mod preexpand;
#[cfg(feature = "old-fst")]
pub mod profile;
#[cfg(feature = "old-fst")]
mod proposal_recall;
pub mod replace;
#[cfg(feature = "old-fst")]
mod spelling_route;
#[cfg(feature = "old-fst")]
pub mod strategy_coverage;
#[cfg(feature = "old-fst")]
pub mod structural_allomorph;
#[cfg(feature = "test-support")]
#[cfg(feature = "old-fst")]
pub use pg_foma_runtime::tags;
#[cfg(not(feature = "test-support"))]
#[cfg(feature = "old-fst")]
pub(crate) use pg_foma_runtime::tags;
#[cfg(feature = "old-fst")]
pub(crate) mod unordered;
#[cfg(feature = "old-fst")]
pub(crate) use pg_foma_runtime::morphotactics;

pub use foma as foma_runtime;
