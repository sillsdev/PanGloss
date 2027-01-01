//! `PGBASE1` v1 binary wire format parser, strict validator, and IEEE-754 `f16` decoder (92-byte header, JSON metadata, tensor table, trailing SHA-256).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Exact 8-byte magic header (`b"PGBASE1\x00"`).
pub const MAGIC: &[u8; 8] = b"PGBASE1\x00";
/// Supported `PGBASE1` format version.
pub const VERSION: u32 = 1;
/// Exact fixed header byte length.
pub const HEADER_SIZE: usize = 92;
/// Trailing SHA-256 integrity digest length in bytes.
pub const TRAILER_SHA256_LEN: usize = 32;

/// Bit 0: layer attention applies RMSNorm to Q and K before RoPE (matches `PGMLM1` v1).
pub const FLAG_QK_NORM: u32 = 1 << 0;
/// Bitmask of all recognized `PGBASE1` v1 flag bits.
pub const KNOWN_FLAGS: u32 = FLAG_QK_NORM;

/// Wire dtype code for IEEE-754 binary32 (`f32`).
pub const DTYPE_F32: u32 = 0;
/// Wire dtype code for IEEE-754 binary16 (`f16`, 2D matrices only).
pub const DTYPE_F16: u32 = 1;

/// Canonical `PanGloss-U v2` schema version string.
pub const SCHEMA_VERSION: &str = "pangloss-u-v2.0";
/// Canonical `PanGloss-U v2` schema digest hex (`sha256:` payload).
pub const SCHEMA_DIGEST_HEX: &str =
    "5be58a54167b7eb2b770b316405471f0e4a9c9002e174c00917f102b44056ad2";
/// Canonical `PanGloss-U v2` schema digest prefixed with `"sha256:"`.
pub const SCHEMA_DIGEST: &str =
    "sha256:5be58a54167b7eb2b770b316405471f0e4a9c9002e174c00917f102b44056ad2";
/// Raw 32-byte SHA-256 digest corresponding to [`SCHEMA_DIGEST`].
pub const SCHEMA_DIGEST_BYTES: [u8; 32] = [
    0x5b, 0xe5, 0x8a, 0x54, 0x16, 0x7b, 0x7e, 0xb2, 0xb7, 0x70, 0xb3, 0x16, 0x40, 0x54, 0x71, 0xf0,
    0xe4, 0xa9, 0xc9, 0x00, 0x2e, 0x17, 0x4c, 0x00, 0x91, 0x7f, 0x10, 0x2b, 0x44, 0x05, 0x6a, 0xd2,
];
/// Canonical Leipzig-to-UV2 bridge table version.
pub const LEIPZIG_BRIDGE_VERSION: &str = "leipzig-uv2-v1";

/// Canonical `UPOS_21` vocabulary size.
pub const CANONICAL_N_UPOS: usize = 21;
/// Canonical `UFEAT_V2` vocabulary size.
pub const CANONICAL_N_UFEAT: usize = 83;
/// Canonical `USLOT_12` (+ `PAD`) vocabulary size.
pub const CANONICAL_N_USLOT: usize = 13;
/// Canonical `UORD_11` vocabulary size.
pub const CANONICAL_N_UORD: usize = 11;

pub const MAX_MODEL_DIM: usize = 8192;
pub const MAX_LAYERS: usize = 64;
pub const MAX_FF_DIM: usize = 32768;
pub const MAX_UPOS: usize = 4096;
pub const MAX_UFEAT: usize = 4096;
pub const MAX_USLOT: usize = 4096;
pub const MAX_UORD: usize = 256;
pub const MAX_SEM_DIM: usize = 4096;
pub const MAX_TENSORS: usize = 4096;
/// Upper bound on the metadata JSON chunk (`16 MiB`).
pub const MAX_META_BYTES: usize = 16 * 1024 * 1024;
/// Upper bound on total stored tensor payload bytes (`128 MiB`).
pub const MAX_WEIGHT_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on total `PGBASE1` file size read from disk (header + metadata + weights + per-tensor framing + trailer).
pub const MAX_FILE_BYTES: u64 = (HEADER_SIZE as u64)
    + 4
    + (MAX_META_BYTES as u64)
    + (MAX_WEIGHT_BYTES as u64)
    + (MAX_TENSORS as u64) * 1024
    + (TRAILER_SHA256_LEN as u64);

/// Floating-point storage dtype for `PGBASE1` archives and tensor records.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PgBaseDtype {
    F32,
    F16,
}

impl PgBaseDtype {
    /// Decode a wire dtype code (`0 = F32`, `1 = F16`).
    pub fn from_code(code: u32) -> Result<Self, PgBaseError> {
        match code {
            DTYPE_F32 => Ok(Self::F32),
            DTYPE_F16 => Ok(Self::F16),
            other => Err(PgBaseError::UnknownDtype(other)),
        }
    }

    /// Encode this dtype to its wire code.
    pub fn code(self) -> u32 {
        match self {
            Self::F32 => DTYPE_F32,
            Self::F16 => DTYPE_F16,
        }
    }

    /// Byte width of one stored scalar element.
    pub fn elem_bytes(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::F16 => 2,
        }
    }
}

/// Errors returned while reading or validating a `PGBASE1` v1 bundle.
#[derive(Debug, Error)]
pub enum PgBaseError {
    #[error("failed to read PGBASE1 file {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("truncated PGBASE1 input while reading {0}")]
    Truncated(&'static str),
    #[error("PGBASE1 SHA-256 integrity digest mismatch")]
    DigestMismatch,
    #[error("invalid PGBASE1 magic header")]
    BadMagic,
    #[error("unsupported PGBASE1 version: {0}")]
    UnsupportedVersion(u32),
    #[error("unknown PGBASE1 flag bits: {0:#x}")]
    UnknownFlags(u32),
    #[error("unsupported PGBASE1 dtype code: {0}")]
    UnknownDtype(u32),
    #[error("invalid PGBASE1 config: {0}")]
    InvalidConfig(String),
    #[error("PGBASE1 metadata length {len} exceeds maximum {max}")]
    MetadataTooLarge { len: usize, max: usize },
    #[error("invalid PGBASE1 metadata JSON: {0}")]
    InvalidMetadata(String),
    #[error("PGBASE1 schema_digest mismatch: expected {expected}, got {got}")]
    SchemaDigestMismatch { expected: String, got: String },
    #[error("invalid UTF-8 in PGBASE1 tensor name")]
    InvalidUtf8,
    #[error("duplicate PGBASE1 tensor name: {0}")]
    DuplicateTensor(String),
    #[error("PGBASE1 must not contain delta_root tensor: {0}")]
    ForbiddenTensor(String),
    #[error("unexpected QK-norm tensor {0} without FLAG_QK_NORM")]
    UnexpectedQkNorm(String),
    #[error("missing required PGBASE1 tensor: {0}")]
    MissingTensor(String),
    #[error("invalid ndim {ndim} for PGBASE1 tensor {name}")]
    InvalidNdim { name: String, ndim: u8 },
    #[error("1D PGBASE1 tensor {name} must be stored as F32")]
    OneDimNotF32 { name: String },
    #[error("invalid shape for PGBASE1 tensor {name}: {reason}")]
    InvalidShape { name: String, reason: String },
    #[error("PGBASE1 tensor {name}: expected shape {expected:?}, got {got:?}")]
    ShapeMismatch {
        name: String,
        expected: (usize, usize),
        got: (usize, usize),
    },
    #[error("PGBASE1 weight payload {bytes} bytes exceeds maximum {max}")]
    WeightBytesTooLarge { bytes: usize, max: usize },
    #[error("PGBASE1 file exceeds maximum size {max} bytes")]
    FileTooLarge { max: u64 },
    #[error("non-finite float in PGBASE1 tensor {name} at index {index}")]
    NonFiniteFloat { name: String, index: usize },
    #[error("{0} unexpected trailing bytes before PGBASE1 SHA-256 trailer")]
    TrailingBytes(usize),
}

/// Validated `PGBASE1` v1 model configuration decoded from the header and metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct PgBaseConfig {
    pub d_model: usize,
    pub n_layers: usize,
    pub n_heads: usize,
    pub d_ff: usize,
    pub n_upos: usize,
    pub n_ufeat: usize,
    pub n_uslot: usize,
    pub n_uord: usize,
    pub sem_dim: usize,
    pub dtype: PgBaseDtype,
    pub qk_norm: bool,
    pub rope_base: f32,
    pub norm_eps: f32,
}

impl PgBaseConfig {
    /// Dimension of each attention head (`d_model / n_heads`).
    #[inline]
    pub fn head_dim(&self) -> usize {
        self.d_model / self.n_heads
    }

    /// Header flag bitmask derived from this configuration.
    #[inline]
    pub fn flags(&self) -> u32 {
        if self.qk_norm {
            FLAG_QK_NORM
        } else {
            0
        }
    }

    /// Validate all dimension bounds and numerical parameters.
    pub fn validate(&self) -> Result<(), PgBaseError> {
        check_range("d_model", self.d_model, 1, MAX_MODEL_DIM)?;
        if self.n_heads == 0 || !self.d_model.is_multiple_of(self.n_heads) {
            return Err(PgBaseError::InvalidConfig(format!(
                "d_model={} not divisible by n_heads={}",
                self.d_model, self.n_heads
            )));
        }
        if !(self.d_model / self.n_heads).is_multiple_of(2) {
            return Err(PgBaseError::InvalidConfig(format!(
                "head_dim={} must be even for RoPE",
                self.d_model / self.n_heads
            )));
        }
        check_range("n_layers", self.n_layers, 1, MAX_LAYERS)?;
        check_range("d_ff", self.d_ff, 1, MAX_FF_DIM)?;
        check_range("n_upos", self.n_upos, 1, MAX_UPOS)?;
        check_range("n_ufeat", self.n_ufeat, 1, MAX_UFEAT)?;
        check_range("n_uslot", self.n_uslot, 1, MAX_USLOT)?;
        check_range("n_uord", self.n_uord, 1, MAX_UORD)?;
        check_range("sem_dim", self.sem_dim, 1, MAX_SEM_DIM)?;
        if !self.rope_base.is_finite() || self.rope_base < 1.0 {
            return Err(PgBaseError::InvalidConfig(format!(
                "rope_base={} must be finite and >= 1.0",
                self.rope_base
            )));
        }
        if !self.norm_eps.is_finite() || self.norm_eps <= 0.0 {
            return Err(PgBaseError::InvalidConfig(format!(
                "norm_eps={} must be finite and > 0.0",
                self.norm_eps
            )));
        }
        Ok(())
    }
}

fn check_range(name: &str, val: usize, min: usize, max: usize) -> Result<(), PgBaseError> {
    if val < min || val > max {
        return Err(PgBaseError::InvalidConfig(format!(
            "{name}={val} out of range {min}..={max}"
        )));
    }
    Ok(())
}

/// Deterministic, GUID-free `leipzig-uv2-v1` affix mapping table stored in metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeipzigUv2Table {
    pub version: String,
    pub upos_vocab: Vec<String>,
    pub ufeat_vocab: Vec<String>,
    pub uslot_vocab: Vec<String>,
    pub uord_vocab: Vec<String>,
    pub atoms: BTreeMap<String, Vec<String>>,
    pub mutex_axes: Vec<Vec<String>>,
    pub role_subj_tags: Vec<String>,
    pub role_obj_tags: Vec<String>,
    pub role_nc_prefixes: Vec<String>,
    pub role_clitic_tags: Vec<String>,
    pub fusion_token_map: BTreeMap<String, Vec<String>>,
}

/// Parsed and validated `PGBASE1` v1 JSON metadata chunk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PgBaseMetadata {
    pub schema_version: String,
    pub schema_digest: String,
    pub rope_base: f64,
    pub norm_eps: f64,
    #[serde(default)]
    pub ufeat_counts: Option<Vec<u64>>,
    #[serde(default)]
    pub uslot_counts: Option<Vec<u64>>,
    #[serde(default)]
    pub uord_counts: Option<Vec<u64>>,
    pub leipzig_uv2: LeipzigUv2Table,
}

/// Decoded `PGBASE1` tensor record holding validated finite `f32` values.
#[derive(Debug, Clone, PartialEq)]
pub struct PgBaseTensor {
    pub name: String,
    pub dtype: PgBaseDtype,
    pub ndim: u8,
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f32>,
}

/// Parsed and validated `PGBASE1` v1 archive.
#[derive(Debug, Clone, PartialEq)]
pub struct PgBaseArchive {
    pub version: u32,
    pub flags: u32,
    pub schema_digest: [u8; 32],
    pub config: PgBaseConfig,
    pub metadata: PgBaseMetadata,
    pub tensors: BTreeMap<String, PgBaseTensor>,
}

impl PgBaseArchive {
    /// Total serialized payload size in bytes across all tensor records (saturating to `usize::MAX` on overflow).
    pub fn total_weight_bytes(&self) -> usize {
        self.tensors
            .values()
            .try_fold(0usize, |acc, t| {
                let elems = t.rows.checked_mul(t.cols)?;
                let bytes = elems.checked_mul(t.dtype.elem_bytes())?;
                acc.checked_add(bytes)
            })
            .unwrap_or(usize::MAX)
    }
}

/// Decode an IEEE-754 binary16 (`f16`) bit pattern into `f32` (`±0`, subnormals, normals, up to `±65504.0`), rejecting Inf and NaN.
pub fn f16_to_f32(bits: u16) -> Option<f32> {
    let sign = u32::from((bits >> 15) & 1);
    let exp = (bits >> 10) & 0x1f;
    let frac = u32::from(bits & 0x03ff);

    if exp == 0x1f {
        // Reject Inf (frac == 0) and NaN (frac != 0).
        return None;
    }
    if exp == 0 {
        if frac == 0 {
            return Some(f32::from_bits(sign << 31));
        }
        // Normalize subnormal: value = (-1)^sign * frac * 2^-24.
        let mut f = frac;
        let mut e: i32 = 127 - 14;
        while (f & 0x0400) == 0 {
            f <<= 1;
            e -= 1;
        }
        f &= 0x03ff;
        return Some(f32::from_bits(
            (sign << 31) | ((e as u32) << 23) | (f << 13),
        ));
    }
    let e = u32::from(exp) + (127 - 15);
    Some(f32::from_bits((sign << 31) | (e << 23) | (frac << 13)))
}

fn fmt_hex(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn decode_schema_digest_str(s: &str) -> Result<[u8; 32], PgBaseError> {
    let hex = s.strip_prefix("sha256:").ok_or_else(|| {
        PgBaseError::InvalidMetadata(format!(
            "schema_digest must start with \"sha256:\", got {s:?}"
        ))
    })?;
    if hex.len() != 64 {
        return Err(PgBaseError::InvalidMetadata(format!(
            "schema_digest hex length must be 64, got {}",
            hex.len()
        )));
    }
    let hb = hex.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = decode_lower_hex(hb[2 * i])?;
        let lo = decode_lower_hex(hb[2 * i + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn decode_lower_hex(b: u8) -> Result<u8, PgBaseError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(PgBaseError::InvalidMetadata(format!(
            "schema_digest contains non-lowercase-hex byte {b:#x}"
        ))),
    }
}

fn is_delta_root_key(key: &str) -> bool {
    key == "delta_root"
        || key.starts_with("delta_root.")
        || key.ends_with(".delta_root")
        || key.contains(".delta_root.")
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize, field: &'static str) -> Result<&'a [u8], PgBaseError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(PgBaseError::Truncated(field))?;
        if end > self.buf.len() {
            return Err(PgBaseError::Truncated(field));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_u8(&mut self, field: &'static str) -> Result<u8, PgBaseError> {
        Ok(self.take(1, field)?[0])
    }

    fn read_u16(&mut self, field: &'static str) -> Result<u16, PgBaseError> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self, field: &'static str) -> Result<u32, PgBaseError> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_bytes32(&mut self, field: &'static str) -> Result<[u8; 32], PgBaseError> {
        let b = self.take(32, field)?;
        let mut out = [0u8; 32];
        out.copy_from_slice(b);
        Ok(out)
    }
}

/// Parse a `PGBASE1` v1 byte buffer, verifying integrity, metadata structure, tensor framing, finiteness, and exact EOF (see [`validate_pgbase1`] for canonical schema checks).
pub fn parse_pgbase1(bytes: &[u8]) -> Result<PgBaseArchive, PgBaseError> {
    if bytes.len() < HEADER_SIZE + 4 + TRAILER_SHA256_LEN {
        return Err(PgBaseError::Truncated("archive"));
    }
    let payload_end = bytes.len() - TRAILER_SHA256_LEN;
    let payload = &bytes[..payload_end];
    let expected_sha = &bytes[payload_end..];
    let computed_sha = Sha256::digest(payload);
    if computed_sha.as_slice() != expected_sha {
        return Err(PgBaseError::DigestMismatch);
    }

    let mut r = Reader {
        buf: payload,
        pos: 0,
    };
    let magic = r.take(8, "magic")?;
    if magic != MAGIC {
        return Err(PgBaseError::BadMagic);
    }
    let version = r.read_u32("version")?;
    if version != VERSION {
        return Err(PgBaseError::UnsupportedVersion(version));
    }
    let flags = r.read_u32("flags")?;
    let unknown_flags = flags & !KNOWN_FLAGS;
    if unknown_flags != 0 {
        return Err(PgBaseError::UnknownFlags(unknown_flags));
    }
    let schema_digest = r.read_bytes32("schema_digest")?;
    let d_model = r.read_u32("d_model")? as usize;
    let n_layers = r.read_u32("n_layers")? as usize;
    let n_heads = r.read_u32("n_heads")? as usize;
    let d_ff = r.read_u32("d_ff")? as usize;
    let n_upos = r.read_u32("n_upos")? as usize;
    let n_ufeat = r.read_u32("n_ufeat")? as usize;
    let n_uslot = r.read_u32("n_uslot")? as usize;
    let n_uord = r.read_u32("n_uord")? as usize;
    let sem_dim = r.read_u32("sem_dim")? as usize;
    let dtype = PgBaseDtype::from_code(r.read_u32("dtype")?)?;
    let n_tensors = r.read_u32("n_tensors")? as usize;
    if n_tensors > MAX_TENSORS {
        return Err(PgBaseError::InvalidConfig(format!(
            "n_tensors={n_tensors} exceeds {MAX_TENSORS}"
        )));
    }
    debug_assert_eq!(r.pos, HEADER_SIZE);

    let meta_len = r.read_u32("meta_len")? as usize;
    if meta_len > MAX_META_BYTES {
        return Err(PgBaseError::MetadataTooLarge {
            len: meta_len,
            max: MAX_META_BYTES,
        });
    }
    let meta_bytes = r.take(meta_len, "metadata_json")?;
    let meta_str = std::str::from_utf8(meta_bytes)
        .map_err(|e| PgBaseError::InvalidMetadata(format!("invalid UTF-8: {e}")))?;
    let metadata: PgBaseMetadata = serde_json::from_str(meta_str)
        .map_err(|e| PgBaseError::InvalidMetadata(format!("malformed metadata object: {e}")))?;

    if !metadata.rope_base.is_finite() || metadata.rope_base < 1.0 {
        return Err(PgBaseError::InvalidMetadata(format!(
            "rope_base={} must be finite and >= 1.0",
            metadata.rope_base
        )));
    }
    if !metadata.norm_eps.is_finite() || metadata.norm_eps <= 0.0 {
        return Err(PgBaseError::InvalidMetadata(format!(
            "norm_eps={} must be finite and > 0.0",
            metadata.norm_eps
        )));
    }

    let config = PgBaseConfig {
        d_model,
        n_layers,
        n_heads,
        d_ff,
        n_upos,
        n_ufeat,
        n_uslot,
        n_uord,
        sem_dim,
        dtype,
        qk_norm: (flags & FLAG_QK_NORM) != 0,
        rope_base: metadata.rope_base as f32,
        norm_eps: metadata.norm_eps as f32,
    };
    config.validate()?;

    let mut tensors = BTreeMap::new();
    let mut total_weight_bytes = 0usize;
    for _ in 0..n_tensors {
        let name_len = r.read_u16("name_len")? as usize;
        let name_bytes = r.take(name_len, "tensor_name")?;
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| PgBaseError::InvalidUtf8)?
            .to_owned();
        if tensors.contains_key(&name) {
            return Err(PgBaseError::DuplicateTensor(name));
        }
        let t_dtype = PgBaseDtype::from_code(u32::from(r.read_u8("tensor_dtype")?))?;
        let ndim = r.read_u8("tensor_ndim")?;
        if ndim != 1 && ndim != 2 {
            return Err(PgBaseError::InvalidNdim { name, ndim });
        }
        let rows = r.read_u32("tensor_rows")? as usize;
        let cols = r.read_u32("tensor_cols")? as usize;
        if ndim == 1 && cols != 1 {
            return Err(PgBaseError::InvalidShape {
                name,
                reason: format!("1D tensor has cols={cols}"),
            });
        }
        if t_dtype == PgBaseDtype::F16 && ndim != 2 {
            return Err(PgBaseError::OneDimNotF32 { name });
        }
        let total = rows
            .checked_mul(cols)
            .ok_or_else(|| PgBaseError::InvalidShape {
                name: name.clone(),
                reason: "element count overflow".to_owned(),
            })?;
        let payload_bytes =
            total
                .checked_mul(t_dtype.elem_bytes())
                .ok_or_else(|| PgBaseError::InvalidShape {
                    name: name.clone(),
                    reason: "byte size overflow".to_owned(),
                })?;
        total_weight_bytes = total_weight_bytes.checked_add(payload_bytes).ok_or(
            PgBaseError::WeightBytesTooLarge {
                bytes: usize::MAX,
                max: MAX_WEIGHT_BYTES,
            },
        )?;
        if total_weight_bytes > MAX_WEIGHT_BYTES {
            return Err(PgBaseError::WeightBytesTooLarge {
                bytes: total_weight_bytes,
                max: MAX_WEIGHT_BYTES,
            });
        }

        let raw = r.take(payload_bytes, "tensor_data")?;
        let data = decode_tensor_data(raw, total, t_dtype, &name)?;
        tensors.insert(
            name.clone(),
            PgBaseTensor {
                name,
                dtype: t_dtype,
                ndim,
                rows,
                cols,
                data,
            },
        );
    }

    if r.pos != r.buf.len() {
        return Err(PgBaseError::TrailingBytes(r.buf.len() - r.pos));
    }

    Ok(PgBaseArchive {
        version,
        flags,
        schema_digest,
        config,
        metadata,
        tensors,
    })
}

fn decode_tensor_data(
    raw: &[u8],
    count: usize,
    dtype: PgBaseDtype,
    name: &str,
) -> Result<Vec<f32>, PgBaseError> {
    let mut out = Vec::with_capacity(count);
    match dtype {
        PgBaseDtype::F32 => {
            for (index, &chunk) in raw.as_chunks::<4>().0.iter().enumerate() {
                let v = f32::from_le_bytes(chunk);
                if !v.is_finite() {
                    return Err(PgBaseError::NonFiniteFloat {
                        name: name.to_owned(),
                        index,
                    });
                }
                out.push(v);
            }
        }
        PgBaseDtype::F16 => {
            for (index, &chunk) in raw.as_chunks::<2>().0.iter().enumerate() {
                let bits = u16::from_le_bytes(chunk);
                let v = f16_to_f32(bits).ok_or_else(|| PgBaseError::NonFiniteFloat {
                    name: name.to_owned(),
                    index,
                })?;
                out.push(v);
            }
        }
    }
    Ok(out)
}

/// Strictly parse and validate a `PGBASE1` v1 byte buffer against the canonical `PanGloss-U v2` schema digest and vocabulary dimensions.
pub fn validate_pgbase1(bytes: &[u8]) -> Result<PgBaseArchive, PgBaseError> {
    validate_pgbase1_with_digest(bytes, Some(&SCHEMA_DIGEST_BYTES))
}

/// Strictly parse and validate a `PGBASE1` v1 byte buffer, optionally matching a caller-supplied 32-byte `schema_digest`.
pub fn validate_pgbase1_with_digest(
    bytes: &[u8],
    expected_schema_digest: Option<&[u8; 32]>,
) -> Result<PgBaseArchive, PgBaseError> {
    let archive = parse_pgbase1(bytes)?;
    if let Some(expected) = expected_schema_digest {
        if &archive.schema_digest != expected {
            return Err(PgBaseError::SchemaDigestMismatch {
                expected: fmt_hex(expected),
                got: fmt_hex(&archive.schema_digest),
            });
        }
    }
    for (field, got, expected) in [
        ("n_upos", archive.config.n_upos, CANONICAL_N_UPOS),
        ("n_ufeat", archive.config.n_ufeat, CANONICAL_N_UFEAT),
        ("n_uslot", archive.config.n_uslot, CANONICAL_N_USLOT),
        ("n_uord", archive.config.n_uord, CANONICAL_N_UORD),
    ] {
        if got != expected {
            return Err(PgBaseError::InvalidConfig(format!(
                "{field}={got} disagrees with canonical schema size {expected}"
            )));
        }
    }
    validate_metadata(&archive.metadata, &archive.schema_digest, &archive.config)?;
    validate_tensors(&archive.config, &archive.tensors)?;
    Ok(archive)
}

/// Read and strictly validate a `PGBASE1` v1 file from disk, capping read bytes at [`MAX_FILE_BYTES`].
pub fn validate_pgbase1_file(path: impl AsRef<Path>) -> Result<PgBaseArchive, PgBaseError> {
    let bytes = read_file_bounded(path.as_ref(), MAX_FILE_BYTES)?;
    validate_pgbase1(&bytes)
}

fn read_file_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>, PgBaseError> {
    let io_err = |source| PgBaseError::Io {
        path: path.display().to_string(),
        source,
    };
    let file = std::fs::File::open(path).map_err(io_err)?;
    if let Ok(meta) = file.metadata() {
        if meta.len() > max_bytes {
            return Err(PgBaseError::FileTooLarge { max: max_bytes });
        }
    }
    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit).read_to_end(&mut bytes).map_err(io_err)?;
    if (bytes.len() as u64) > max_bytes {
        return Err(PgBaseError::FileTooLarge { max: max_bytes });
    }
    Ok(bytes)
}

pub(crate) fn validate_metadata(
    meta: &PgBaseMetadata,
    header_digest: &[u8; 32],
    config: &PgBaseConfig,
) -> Result<(), PgBaseError> {
    if meta.schema_version != SCHEMA_VERSION {
        return Err(PgBaseError::InvalidMetadata(format!(
            "schema_version={:?}, expected {:?}",
            meta.schema_version, SCHEMA_VERSION
        )));
    }
    let meta_digest = decode_schema_digest_str(&meta.schema_digest)?;
    if &meta_digest != header_digest {
        return Err(PgBaseError::SchemaDigestMismatch {
            expected: fmt_hex(header_digest),
            got: fmt_hex(&meta_digest),
        });
    }
    check_counts("ufeat_counts", meta.ufeat_counts.as_deref(), config.n_ufeat)?;
    check_counts("uslot_counts", meta.uslot_counts.as_deref(), config.n_uslot)?;
    check_counts("uord_counts", meta.uord_counts.as_deref(), config.n_uord)?;

    let leipzig = &meta.leipzig_uv2;
    if leipzig.version != LEIPZIG_BRIDGE_VERSION {
        return Err(PgBaseError::InvalidMetadata(format!(
            "leipzig_uv2.version={:?}, expected {:?}",
            leipzig.version, LEIPZIG_BRIDGE_VERSION
        )));
    }
    if leipzig.atoms.is_empty() {
        return Err(PgBaseError::InvalidMetadata(
            "leipzig_uv2.atoms must be non-empty".to_owned(),
        ));
    }
    for (field, got, expected) in [
        ("upos_vocab", leipzig.upos_vocab.len(), config.n_upos),
        ("ufeat_vocab", leipzig.ufeat_vocab.len(), config.n_ufeat),
        ("uslot_vocab", leipzig.uslot_vocab.len(), config.n_uslot),
        ("uord_vocab", leipzig.uord_vocab.len(), config.n_uord),
    ] {
        if got != expected {
            return Err(PgBaseError::InvalidMetadata(format!(
                "leipzig_uv2.{field} length {got} != header {expected}"
            )));
        }
    }
    Ok(())
}

fn check_counts(
    field: &str,
    counts: Option<&[u64]>,
    expected_len: usize,
) -> Result<(), PgBaseError> {
    if let Some(c) = counts {
        if c.len() != expected_len {
            return Err(PgBaseError::InvalidMetadata(format!(
                "{field} length {} != expected {expected_len}",
                c.len()
            )));
        }
    }
    Ok(())
}

fn check_shape(
    tensors: &BTreeMap<String, PgBaseTensor>,
    name: &str,
    rows: usize,
    cols: usize,
) -> Result<(), PgBaseError> {
    let rec = tensors
        .get(name)
        .ok_or_else(|| PgBaseError::MissingTensor(name.to_owned()))?;
    if rec.rows != rows || rec.cols != cols {
        return Err(PgBaseError::ShapeMismatch {
            name: name.to_owned(),
            expected: (rows, cols),
            got: (rec.rows, rec.cols),
        });
    }
    Ok(())
}

pub(crate) fn validate_tensors(
    config: &PgBaseConfig,
    tensors: &BTreeMap<String, PgBaseTensor>,
) -> Result<(), PgBaseError> {
    for name in tensors.keys() {
        if is_delta_root_key(name) {
            return Err(PgBaseError::ForbiddenTensor(name.clone()));
        }
    }

    let d = config.d_model;
    let hd = config.head_dim();

    check_shape(tensors, "emb.w_sem_out", d, config.sem_dim)?;
    check_shape(tensors, "emb.upos", config.n_upos, d)?;
    check_shape(tensors, "emb.root_upos", config.n_upos, d)?;
    check_shape(tensors, "emb.ufeat", config.n_ufeat, d)?;
    check_shape(tensors, "emb.uslot", config.n_uslot, d)?;
    check_shape(tensors, "emb.uord", config.n_uord, d)?;
    check_shape(tensors, "emb.mask", d, 1)?;
    check_shape(tensors, "emb.norm", d, 1)?;

    for i in 0..config.n_layers {
        let p = format!("layer.{i}");
        check_shape(tensors, &format!("{p}.norm1"), d, 1)?;
        check_shape(tensors, &format!("{p}.qkv"), 3 * d, d)?;
        let qn = format!("{p}.q_norm");
        let kn = format!("{p}.k_norm");
        if config.qk_norm {
            check_shape(tensors, &qn, hd, 1)?;
            check_shape(tensors, &kn, hd, 1)?;
        } else {
            if tensors.contains_key(&qn) {
                return Err(PgBaseError::UnexpectedQkNorm(qn));
            }
            if tensors.contains_key(&kn) {
                return Err(PgBaseError::UnexpectedQkNorm(kn));
            }
        }
        check_shape(tensors, &format!("{p}.o_proj"), d, d)?;
        check_shape(tensors, &format!("{p}.norm2"), d, 1)?;
        check_shape(tensors, &format!("{p}.w_gate_up"), 2 * config.d_ff, d)?;
        check_shape(tensors, &format!("{p}.w_down"), d, config.d_ff)?;
    }

    check_shape(tensors, "final_norm", d, 1)?;
    check_shape(tensors, "head.root_proj_w", d, d)?;
    check_shape(tensors, "head.upos_w", config.n_upos, d)?;
    check_shape(tensors, "head.upos_b", config.n_upos, 1)?;
    check_shape(tensors, "head.ufeat_w", config.n_ufeat, d)?;
    check_shape(tensors, "head.ufeat_b", config.n_ufeat, 1)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_file_bounded_rejects_oversized_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.bin");
        std::fs::write(&path, vec![0u8; 1024]).unwrap();
        assert!(matches!(
            read_file_bounded(&path, 512),
            Err(PgBaseError::FileTooLarge { max: 512 })
        ));
        assert_eq!(read_file_bounded(&path, 1024).unwrap().len(), 1024);
    }
}
