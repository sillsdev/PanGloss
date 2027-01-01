//! Pure-Rust `PGBASE1` v1 binary loader, validator, universal forward pass, `leipzig-uv2-v1` bridge, algebraic `TargetC43` collapse, and `PGMLM1` v1 exporter.

mod collapse;
mod export_pgmlm1;
mod format;
mod forward;
mod leipzig;

pub use collapse::{
    collapse_pgbase1_file_to_target, collapse_pgbase1_to_target, feature_seeded_morphs,
    AffixComposeMode, CollapseConfig, CollapseError, CollapseStats, CollapsedTargetModel,
    CollapsedTensor, TargetInventory, TargetMorph, TargetPos, TargetSlot,
};
pub use export_pgmlm1::{
    build_pgmlm1_archive, export_pgmlm1_bytes, export_pgmlm1_file, PgMlm1Dtype, PgMlm1ExportOptions,
};
pub use format::{
    f16_to_f32, parse_pgbase1, validate_pgbase1, validate_pgbase1_file,
    validate_pgbase1_with_digest, LeipzigUv2Table, PgBaseArchive, PgBaseConfig, PgBaseDtype,
    PgBaseError, PgBaseMetadata, PgBaseTensor, CANONICAL_N_UFEAT, CANONICAL_N_UORD,
    CANONICAL_N_UPOS, CANONICAL_N_USLOT, DTYPE_F16, DTYPE_F32, FLAG_QK_NORM, HEADER_SIZE,
    KNOWN_FLAGS, LEIPZIG_BRIDGE_VERSION, MAGIC, MAX_FF_DIM, MAX_FILE_BYTES, MAX_LAYERS,
    MAX_META_BYTES, MAX_MODEL_DIM, MAX_SEM_DIM, MAX_TENSORS, MAX_UFEAT, MAX_UORD, MAX_UPOS,
    MAX_USLOT, MAX_WEIGHT_BYTES, SCHEMA_DIGEST, SCHEMA_DIGEST_BYTES, SCHEMA_DIGEST_HEX,
    SCHEMA_VERSION, TRAILER_SHA256_LEN, VERSION,
};
pub use forward::{PgBaseAffixInput, PgBaseModel, PgBaseSequenceOutput, PgBaseTokenInput};
pub use leipzig::{has_guid, LeipzigBridge, LeipzigParseResult};
