#![forbid(unsafe_code)]

pub mod catalog;
pub mod chardef;
pub mod featsys;
pub mod membership;
pub mod model;
pub mod nfd;
pub mod segment;
pub mod self_opaquing;
pub mod sem_op;
pub mod stats_identity;

#[doc(hidden)]
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("unsupported grammar construct: {0}")]
    Unsupported(String),
    #[error("grammar semantic error: {0}")]
    Semantic(String),
}

mod mpr;
mod syn_pos;
