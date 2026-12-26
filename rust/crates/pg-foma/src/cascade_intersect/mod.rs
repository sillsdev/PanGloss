//! Compiles a grammar to the cascade backend's layers (fst-2 lane, plan sections 2 and 3, W5).
//!
//! W5's feature set: no phonology, affix allomorphs that only add material at the edges
//! (prefixes, suffixes, circumfix halves, null allomorphs, boundaries), templates of such rules,
//! realizational rules, block compounding ([`compound`]), one character table. Every other construct is refused by name, never
//! guessed (see [`refusal`]). The layers are `Lex | zone per stratum | Repr`; nothing here calls
//! foma, and every table is built under a [`BuildMeter`](pg_cascade::BuildMeter).

pub mod build;
pub mod compound;
pub mod head_class;
pub mod lex;
pub mod pass_model;
pub mod phon;
pub mod query;
pub mod recipe;
pub mod refusal;
pub mod repr;
pub mod schedule;
pub mod spell;
pub mod zone;

pub use build::{
    build_cascade, build_cascade_capped, build_cascade_pair, build_cascade_staged,
    build_cascade_with_nets, build_cascade_within, compile_phon_nets, template_stage_applies,
    template_stage_need, template_stage_need_metered, Accounting, BuiltCascade, StageNeed,
    TemplateStage, FOMA_BUILD_UNITS, MIN_STAGE_SLOTS,
};
pub use phon::OpCaps;
pub use refusal::{check_all, BuildError, Refusal};

#[cfg(test)]
mod affixed_nh_tests;
#[cfg(test)]
mod pass_tests;
#[cfg(test)]
mod zone_redup_tests;
