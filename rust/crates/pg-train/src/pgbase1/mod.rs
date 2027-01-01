//! Pure-Rust `PGBASE1` v1 binary loader, validator, and universal forward pass.

mod format;
mod forward;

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
