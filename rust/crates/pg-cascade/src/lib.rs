//! The live cascade runtime: layers, the lazy product, the screen and the query screen (ADR 0017).
//!
//! This crate is the half of the cascade that runs. It must not depend on the build half
//! (`pg-foma`) or on the quarantined proposer; `tests/dependency_graph.rs`
//! enforces that, and that the crate builds for wasm32. The read-out ([`readout`]) consumes the
//! product's [`TrimmedGraph`] directly.

#![forbid(unsafe_code)]

pub mod budget;
pub mod codec;
pub mod layer;
pub mod product;
pub mod query;
pub mod query_engine;
pub mod readout;
pub mod screen;
pub mod stack;
pub mod trim;

pub use budget::{
    BuildMeter, BuildRefused, BuildStop, CascadeStop, Interrupt, InterruptReason, PrepassBudget,
    WordBudget,
};
pub use codec::{CodecError, DecodeLimits, CASCADE_CODEC_VERSION};
pub use layer::{
    identity_layer, prepare_layer, Arc, BadTag, Input, Layer, LayerScratch, NfaBuilder, NfaLayer,
    Output, QuotientLayer, ReduceCaps, ReducedLayer, Reduction, ScreenLayers, StateId, TableLayer,
    Tag, TagKind, Token, TokenSet,
};
pub use product::{
    Outcome, PrepassNote, PrepassPlan, PrepassUsed, Product, ProductError, ProductScratch, Report,
    Request,
};
pub use query::{
    build_marked_query, with_query_screen, with_query_screen_until, MarkSpec, MarkedQuery,
    QueryAnswer, QueryBase, QueryCaps, QueryReason, QueryScreen, QuerySet,
};
pub use query_engine::{
    BitSet, FullPassJob, QueryEngine, QueryEngineConfig, QueryOutcome, QueryPass, QueryState,
    QueryTask,
};
pub use readout::{PinGroup, Readout, ReadoutBudget, ReadoutMode, ReadoutStop, ReadoutUsed};
pub use screen::SCREEN_CODEC_VERSION;
pub use screen::{
    pin_readout, ExtraSurface, ExtraTop, PinReadout, PinScreen, SUPPLIED_TOP_MAX_BYTES,
};
pub use stack::{CascadeLayers, PhonologyLayer};
pub use trim::{GraphArc, TrimmedGraph};

#[cfg(test)]
mod tests;
