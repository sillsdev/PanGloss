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

pub mod cascade_intersect;
pub mod cascade_parts;
pub(crate) mod simultaneous_admission;
#[cfg(feature = "test-support")]
pub use pg_foma_runtime::compose_budget;
pub use pg_foma_runtime::construction;
pub mod differential;
pub mod env_witness;
pub mod meter;
pub use pg_health::health;
workbench_module! {
    pub mod lower;
}
pub mod replace;

pub use foma as foma_runtime;
