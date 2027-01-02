//! Cold training and `.pgpack` `MLM1` packaging helpers (`ADR 0038` §6).
#![forbid(unsafe_code)]

pub mod calibrate;
pub mod finetune;
pub mod gate;
pub mod pack_mlm;
pub mod pgbase1;
pub mod pgpack_embed;
pub mod split;

pub use gate::{
    evaluate_deploy_gate, DeployGateConfig, DeployGateVerdict, HeldOutMetrics,
    DEFAULT_MAX_DELTA_NLL, DEFAULT_MAX_FAR, DEFAULT_MIN_RECOVERY_LIFT_PP, DEFAULT_MIN_VERSES,
};
pub use pack_mlm::{
    attach_mlm_gated, inspect_pack_mlm, strip_mlm, AttachMlmOutcome, MlmInspection,
};
pub use split::{
    split_corpus_lines, CorpusSplit, SplitError, DEFAULT_HELD_OUT_RATIO, DEFAULT_SPLIT_SEED,
};
