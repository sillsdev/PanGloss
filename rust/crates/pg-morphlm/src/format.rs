//! Versioned binary wire format `PGMLM1` for `pg-morphlm` weights (little-endian, zero deps).
//!
//! Layout:
//! - Magic: `b"PGMLM1"` (6 bytes)
//! - Version: `u16` (`1`)
//! - `grammar_hash`: `[u8; 32]` (SHA-256 PanGloss `inputsStamp` / grammar hash)
//! - `vocab_hash`: `[u8; 32]` (SHA-256 morpheme-ID vocabulary table hash)
//! - Header: `d_model, n_layers, n_heads, d_ff, max_seq_len, n_roots, n_pos, n_root_pos, n_morph,
//!   n_slot, n_ord, n_excl_logits, n_rep, flags` (`14 x u32`), `rope_base` (`f32`),
//!   `norm_eps` (`f32`), `n_tensors` (`u32`).
//! - Repeated `n_tensors` times:
//!   - `name_len: u16`, `name: [u8; name_len]` (UTF-8)
//!   - `dtype: u8` (`0 = F32`, `1 = I8PerRow`)
//!   - `ndim: u8` (`1` or `2`)
//!   - `rows: u32`, `cols: u32` (for 1D, `cols == 1`)
//!   - `F32`: `rows * cols` little-endian `f32` values
//!   - `I8PerRow`: `rows` little-endian `f32` scales, then `rows * cols` signed `i8` bytes (unpadded)

use std::collections::BTreeMap;
use std::fmt;

pub const MAGIC: &[u8; 6] = b"PGMLM1";
pub const VERSION: u16 = 1;

pub const FLAG_QK_NORM: u32 = 1 << 0;
pub const FLAG_ATTN_GATE: u32 = 1 << 1;
pub const FLAG_DIFF_ATTN: u32 = 1 << 2;
pub const FLAG_TIE_ROOT_OUT: u32 = 1 << 3;
/// Bitmask of all recognized `ModelConfig` flag bits; any other bit is rejected.
pub const KNOWN_FLAGS: u32 = FLAG_QK_NORM | FLAG_ATTN_GATE | FLAG_DIFF_ATTN | FLAG_TIE_ROOT_OUT;

pub const MAX_SEQ_LEN: usize = 8192;
pub const MAX_LAYERS: usize = 64;
pub const MAX_MODEL_DIM: usize = 8192;
pub const MAX_FF_DIM: usize = 32768;
pub const MAX_ROOTS: usize = 500_000;
pub const MAX_POS: usize = 4096;
pub const MAX_MORPH: usize = 65_536;
pub const MAX_SLOT: usize = 16_384;
pub const MAX_ORD: usize = 256;
pub const MAX_AFFIX_DIM: usize = 65_536;
pub const MAX_TENSORS: usize = 4096;
/// Upper bound on total decoded model weight bytes (128 MiB).
pub const MAX_WEIGHT_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on total pre-allocated `Workspace` buffer bytes (128 MiB).
pub const MAX_WORKSPACE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct ModelConfig {
    pub d_model: usize,
    pub n_layers: usize,
    pub n_heads: usize,
    pub d_ff: usize,
    pub max_seq_len: usize,
    pub n_roots: usize,
    pub n_pos: usize,
    pub n_root_pos: usize,
    pub n_morph: usize,
    pub n_slot: usize,
    pub n_ord: usize,
    pub n_excl_logits: usize,
    pub n_rep: usize,
    pub qk_norm: bool,
    pub attn_gate: bool,
    pub diff_attn: bool,
    pub tie_root_out: bool,
    pub rope_base: f32,
    pub norm_eps: f32,
}

impl ModelConfig {
    /// Compact `C43` shape (`d=192, 4L, h=6, d_ff=512, QK-Norm, SwiGLU, FactoredHead`).
    ///
    /// Note: `PGMLM1 v1` does not implement `hc2`, `resformer`, or `meta_tokens`.
    pub fn c43_compact() -> Self {
        Self {
            d_model: 192,
            n_layers: 4,
            n_heads: 6,
            d_ff: 512,
            max_seq_len: 128,
            n_roots: 3500,
            n_pos: 21,
            n_root_pos: 21,
            n_morph: 227,
            n_slot: 53,
            n_ord: 17,
            n_excl_logits: 299,
            n_rep: 34,
            qk_norm: true,
            attn_gate: false,
            diff_attn: false,
            tie_root_out: true,
            rope_base: 10000.0,
            norm_eps: 1e-6,
        }
    }

    /// Stage-3 `C43` default shape matching `arch_tournament.py` (`d=256, 4L, h=8, d_ff=640`,
    /// `qk_norm: false, attn_gate: false, diff_attn: false, tie_root_out: true`).
    ///
    /// Vocab counts match the Stage-3 `swh` `C43_s13.pt` checkpoint; `PGMLM1 v1` does not
    /// implement `hc2`, `resformer`, or `meta_tokens`.
    pub fn c43_default() -> Self {
        Self {
            d_model: 256,
            n_layers: 4,
            n_heads: 8,
            d_ff: 640,
            max_seq_len: 128,
            n_roots: 2259,
            n_pos: 28,
            n_root_pos: 28,
            n_morph: 227,
            n_slot: 53,
            n_ord: 17,
            n_excl_logits: 290,
            n_rep: 33,
            qk_norm: false,
            attn_gate: false,
            diff_attn: false,
            tie_root_out: true,
            rope_base: 10000.0,
            norm_eps: 1e-6,
        }
    }

    /// Gated differential-attention variant of `C43` (`attn_gate: true, diff_attn: true`).
    ///
    /// Note: `PGMLM1 v1` does not implement `hc2`, `resformer`, or `meta_tokens`.
    pub fn c43_gated_diff() -> Self {
        Self {
            attn_gate: true,
            diff_attn: true,
            ..Self::c43_default()
        }
    }

    #[inline]
    pub fn head_dim(&self) -> usize {
        self.d_model.checked_div(self.n_heads).unwrap_or(0)
    }

    #[inline]
    pub fn q_heads(&self) -> usize {
        if self.diff_attn {
            2 * self.n_heads
        } else {
            self.n_heads
        }
    }

    /// Checked total `QKV` projection width `(q_heads + 2 * n_heads) * head_dim`.
    pub fn try_qkv_dim(&self) -> Result<usize, FormatError> {
        let qh = if self.diff_attn {
            self.n_heads
                .checked_mul(2)
                .ok_or_else(|| FormatError::InvalidConfig("q_heads overflow".to_owned()))?
        } else {
            self.n_heads
        };
        let two_kv = self
            .n_heads
            .checked_mul(2)
            .ok_or_else(|| FormatError::InvalidConfig("kv_heads overflow".to_owned()))?;
        let total_heads = qh
            .checked_add(two_kv)
            .ok_or_else(|| FormatError::InvalidConfig("total_heads overflow".to_owned()))?;
        total_heads
            .checked_mul(self.head_dim())
            .ok_or_else(|| FormatError::InvalidConfig("qkv_dim overflow".to_owned()))
    }

    /// Checked total byte size of a `crate::Workspace` allocated for this configuration.
    pub fn try_workspace_bytes(&self) -> Result<usize, FormatError> {
        let t = self.max_seq_len;
        let d = self.d_model;
        let d_ff = self.d_ff;
        let qkv_dim = self.try_qkv_dim()?;
        let two_d = d
            .checked_mul(2)
            .ok_or_else(|| FormatError::InvalidConfig("2 * d_model overflow".to_owned()))?;
        let two_ff = d_ff
            .checked_mul(2)
            .ok_or_else(|| FormatError::InvalidConfig("2 * d_ff overflow".to_owned()))?;
        let pad32 = |n: usize| -> Result<usize, FormatError> {
            n.checked_add(31)
                .map(|v| v & !31)
                .ok_or_else(|| FormatError::InvalidConfig("stride padding overflow".to_owned()))
        };
        let max_stride = pad32(two_d)?.max(pad32(d_ff)?);
        let f32_sz = size_of::<f32>();
        let usize_sz = size_of::<usize>();
        let mut total = 0usize;
        let mut add =
            |rows: usize, cols: usize, elem: usize, what: &str| -> Result<(), FormatError> {
                let bytes = rows
                    .checked_mul(cols)
                    .and_then(|n| n.checked_mul(elem))
                    .ok_or_else(|| FormatError::InvalidConfig(format!("{what} overflow")))?;
                total = total
                    .checked_add(bytes)
                    .ok_or_else(|| FormatError::InvalidConfig(format!("{what} total overflow")))?;
                Ok(())
            };
        add(t, d, f32_sz, "x")?;
        add(t, d, f32_sz, "norm_buf")?;
        add(t, max_stride, size_of::<i8>(), "x_q")?;
        add(t, 1, f32_sz, "x_scales")?;
        add(t, qkv_dim, f32_sz, "qkv")?;
        add(t, d, f32_sz, "attn_out")?;
        add(t, d, f32_sz, "proj_out")?;
        add(t, self.n_heads, f32_sz, "gate_buf")?;
        add(t, self.n_heads, f32_sz, "lambda_buf")?;
        add(t, 1, f32_sz, "scores1")?;
        add(t, 1, f32_sz, "scores2")?;
        add(t, two_ff, f32_sz, "ffn_gu")?;
        add(t, d_ff, f32_sz, "ffn_act")?;
        add(t, self.n_pos, f32_sz, "pos_logits")?;
        add(t, 1, usize_sz, "pred_pos")?;
        add(t, self.n_roots, f32_sz, "root_logits")?;
        add(t, 1, usize_sz, "pred_root")?;
        add(t, self.n_excl_logits, f32_sz, "excl_logits")?;
        add(t, self.n_rep, f32_sz, "rep_logits")?;
        add(t, d, f32_sz, "head_e_pos")?;
        add(t, d, f32_sz, "head_buf1")?;
        add(t, d, f32_sz, "head_buf2")?;
        add(t, two_d, f32_sz, "head_aff_in")?;
        add(1, d, f32_sz, "emb_tmp")?;
        add(1, d, f32_sz, "aff_tmp")?;
        Ok(total)
    }

    /// Validate architecture bounds and numerical parameters to reject malformed or OOM archives.
    pub fn validate(&self) -> Result<(), FormatError> {
        if self.d_model == 0 || self.d_model > MAX_MODEL_DIM {
            return Err(FormatError::InvalidConfig(format!(
                "d_model={} out of range 1..={MAX_MODEL_DIM}",
                self.d_model
            )));
        }
        if self.n_heads == 0 || !self.d_model.is_multiple_of(self.n_heads) {
            return Err(FormatError::InvalidConfig(format!(
                "d_model={} not divisible by n_heads={}",
                self.d_model, self.n_heads
            )));
        }
        if !(self.d_model / self.n_heads).is_multiple_of(2) {
            return Err(FormatError::InvalidConfig(format!(
                "head_dim={} must be even for RoPE",
                self.d_model / self.n_heads
            )));
        }
        if self.n_layers == 0 || self.n_layers > MAX_LAYERS {
            return Err(FormatError::InvalidConfig(format!(
                "n_layers={} out of range 1..={MAX_LAYERS}",
                self.n_layers
            )));
        }
        if self.d_ff == 0 || self.d_ff > MAX_FF_DIM {
            return Err(FormatError::InvalidConfig(format!(
                "d_ff={} out of range 1..={MAX_FF_DIM}",
                self.d_ff
            )));
        }
        if self.max_seq_len == 0 || self.max_seq_len > MAX_SEQ_LEN {
            return Err(FormatError::InvalidConfig(format!(
                "max_seq_len={} out of range 1..={MAX_SEQ_LEN}",
                self.max_seq_len
            )));
        }
        if self.n_roots == 0 || self.n_roots > MAX_ROOTS {
            return Err(FormatError::InvalidConfig(format!(
                "n_roots={} out of range 1..={MAX_ROOTS}",
                self.n_roots
            )));
        }
        if self.n_pos == 0 || self.n_pos > MAX_POS {
            return Err(FormatError::InvalidConfig(format!(
                "n_pos={} out of range 1..={MAX_POS}",
                self.n_pos
            )));
        }
        if self.n_root_pos > MAX_POS {
            return Err(FormatError::InvalidConfig(format!(
                "n_root_pos={} exceeds {MAX_POS}",
                self.n_root_pos
            )));
        }
        if self.n_morph > MAX_MORPH {
            return Err(FormatError::InvalidConfig(format!(
                "n_morph={} exceeds {MAX_MORPH}",
                self.n_morph
            )));
        }
        if self.n_slot > MAX_SLOT {
            return Err(FormatError::InvalidConfig(format!(
                "n_slot={} exceeds {MAX_SLOT}",
                self.n_slot
            )));
        }
        if self.n_ord > MAX_ORD {
            return Err(FormatError::InvalidConfig(format!(
                "n_ord={} exceeds {MAX_ORD}",
                self.n_ord
            )));
        }
        let has_aff = self.n_morph > 0;
        if has_aff != (self.n_slot > 0) || has_aff != (self.n_ord > 0) {
            return Err(FormatError::InvalidConfig(format!(
                "affix embedding dims (n_morph={}, n_slot={}, n_ord={}) must be all zero or all non-zero",
                self.n_morph, self.n_slot, self.n_ord
            )));
        }
        if self.n_excl_logits > MAX_AFFIX_DIM || self.n_rep > MAX_AFFIX_DIM {
            return Err(FormatError::InvalidConfig(format!(
                "affix head dims ({}, {}) exceed {MAX_AFFIX_DIM}",
                self.n_excl_logits, self.n_rep
            )));
        }
        if !self.rope_base.is_finite() || self.rope_base < 1.0 {
            return Err(FormatError::InvalidConfig(format!(
                "rope_base={} must be finite and >= 1.0",
                self.rope_base
            )));
        }
        if !self.norm_eps.is_finite() || self.norm_eps <= 0.0 {
            return Err(FormatError::InvalidConfig(format!(
                "norm_eps={} must be finite and > 0",
                self.norm_eps
            )));
        }
        let ws_bytes = self.try_workspace_bytes()?;
        if ws_bytes > MAX_WORKSPACE_BYTES {
            return Err(FormatError::InvalidConfig(format!(
                "workspace size {ws_bytes} bytes exceeds {MAX_WORKSPACE_BYTES}"
            )));
        }
        let _ = self
            .max_seq_len
            .checked_mul(self.head_dim() / 2)
            .ok_or_else(|| FormatError::InvalidConfig("rope cache overflow".to_owned()))?;
        Ok(())
    }

    #[inline]
    pub fn flags(&self) -> u32 {
        let mut f = 0u32;
        if self.qk_norm {
            f |= FLAG_QK_NORM;
        }
        if self.attn_gate {
            f |= FLAG_ATTN_GATE;
        }
        if self.diff_attn {
            f |= FLAG_DIFF_ATTN;
        }
        if self.tie_root_out {
            f |= FLAG_TIE_ROOT_OUT;
        }
        f
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_flags(
        d_model: usize,
        n_layers: usize,
        n_heads: usize,
        d_ff: usize,
        max_seq_len: usize,
        n_roots: usize,
        n_pos: usize,
        n_root_pos: usize,
        n_morph: usize,
        n_slot: usize,
        n_ord: usize,
        n_excl_logits: usize,
        n_rep: usize,
        flags: u32,
        rope_base: f32,
        norm_eps: f32,
    ) -> Self {
        Self {
            d_model,
            n_layers,
            n_heads,
            d_ff,
            max_seq_len,
            n_roots,
            n_pos,
            n_root_pos,
            n_morph,
            n_slot,
            n_ord,
            n_excl_logits,
            n_rep,
            qk_norm: (flags & FLAG_QK_NORM) != 0,
            attn_gate: (flags & FLAG_ATTN_GATE) != 0,
            diff_attn: (flags & FLAG_DIFF_ATTN) != 0,
            tie_root_out: (flags & FLAG_TIE_ROOT_OUT) != 0,
            rope_base,
            norm_eps,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TensorData {
    F32(Vec<f32>),
    I8PerRow { scales: Vec<f32>, data: Vec<i8> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TensorRecord {
    pub ndim: u8,
    pub rows: usize,
    pub cols: usize,
    pub data: TensorData,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Archive {
    pub config: ModelConfig,
    pub grammar_hash: [u8; 32],
    pub vocab_hash: [u8; 32],
    pub tensors: BTreeMap<String, TensorRecord>,
}

/// Error returned while parsing or validating a `PGMLM1` archive or model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    BadMagic,
    UnsupportedVersion(u16),
    Truncated(&'static str),
    InvalidUtf8,
    UnknownDtype(u8),
    InvalidNdim(u8),
    InvalidShape(String),
    DuplicateTensor(String),
    MissingTensor(String),
    ShapeMismatch {
        name: String,
        expected: (usize, usize),
        got: (usize, usize),
    },
    NonFiniteFloat(String),
    StampMismatch {
        field: &'static str,
        expected: [u8; 32],
        got: [u8; 32],
    },
    TrailingBytes(usize),
    InvalidConfig(String),
}

/// Crate-level alias for `FormatError`.
pub type MorphLmError = FormatError;

fn fmt_hex(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(64);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::BadMagic => write!(f, "invalid PGMLM1 magic header"),
            FormatError::UnsupportedVersion(v) => write!(f, "unsupported PGMLM1 version: {v}"),
            FormatError::Truncated(field) => write!(f, "truncated input reading {field}"),
            FormatError::InvalidUtf8 => write!(f, "invalid UTF-8 tensor name"),
            FormatError::UnknownDtype(d) => write!(f, "unknown tensor dtype: {d}"),
            FormatError::InvalidNdim(n) => write!(f, "invalid tensor ndim: {n}"),
            FormatError::InvalidShape(s) => write!(f, "invalid tensor shape: {s}"),
            FormatError::DuplicateTensor(n) => write!(f, "duplicate tensor name: {n}"),
            FormatError::MissingTensor(n) => write!(f, "missing required tensor: {n}"),
            FormatError::ShapeMismatch {
                name,
                expected,
                got,
            } => {
                write!(f, "tensor {name}: expected shape {expected:?}, got {got:?}")
            }
            FormatError::NonFiniteFloat(s) => write!(f, "non-finite float in {s}"),
            FormatError::StampMismatch {
                field,
                expected,
                got,
            } => write!(
                f,
                "{field} mismatch: expected {}, got {}",
                fmt_hex(expected),
                fmt_hex(got)
            ),
            FormatError::TrailingBytes(n) => write!(f, "{n} unexpected trailing bytes"),
            FormatError::InvalidConfig(s) => write!(f, "invalid config: {s}"),
        }
    }
}

impl std::error::Error for FormatError {}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize, field: &'static str) -> Result<&'a [u8], FormatError> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(FormatError::Truncated(field))?;
        if end > self.buf.len() {
            return Err(FormatError::Truncated(field));
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_u8(&mut self, field: &'static str) -> Result<u8, FormatError> {
        Ok(self.take(1, field)?[0])
    }

    fn read_u16(&mut self, field: &'static str) -> Result<u16, FormatError> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self, field: &'static str) -> Result<u32, FormatError> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_hash32(&mut self, field: &'static str) -> Result<[u8; 32], FormatError> {
        let b = self.take(32, field)?;
        let mut out = [0u8; 32];
        out.copy_from_slice(b);
        Ok(out)
    }

    fn read_f32(&mut self, field: &'static str) -> Result<f32, FormatError> {
        Ok(f32::from_bits(self.read_u32(field)?))
    }

    fn read_f32_vec(
        &mut self,
        count: usize,
        field: &'static str,
        tensor_name: &str,
    ) -> Result<Vec<f32>, FormatError> {
        let bytes = count.checked_mul(4).ok_or(FormatError::Truncated(field))?;
        let raw = self.take(bytes, field)?;
        let mut out = Vec::with_capacity(count);
        for (idx, &chunk) in raw.as_chunks::<4>().0.iter().enumerate() {
            let v = f32::from_le_bytes(chunk);
            if !v.is_finite() {
                return Err(FormatError::NonFiniteFloat(format!(
                    "{tensor_name} ({field}[{idx}])"
                )));
            }
            out.push(v);
        }
        Ok(out)
    }

    fn read_i8_vec(&mut self, count: usize, field: &'static str) -> Result<Vec<i8>, FormatError> {
        let raw = self.take(count, field)?;
        Ok(raw.iter().map(|&b| b as i8).collect())
    }
}

impl Archive {
    /// SHA-256 grammar hash (`inputsStamp`) recorded in the `PGMLM1` header.
    #[inline]
    pub fn grammar_hash(&self) -> &[u8; 32] {
        &self.grammar_hash
    }

    /// SHA-256 morpheme vocabulary table hash recorded in the `PGMLM1` header.
    #[inline]
    pub fn vocab_hash(&self) -> &[u8; 32] {
        &self.vocab_hash
    }

    /// Serialize this archive into the little-endian `PGMLM1` binary format.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FormatError> {
        let n_tensors = u32::try_from(self.tensors.len()).map_err(|_| {
            FormatError::InvalidConfig(format!(
                "tensor count {} exceeds u32::MAX",
                self.tensors.len()
            ))
        })?;
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.grammar_hash);
        out.extend_from_slice(&self.vocab_hash);

        let c = &self.config;
        for v in [
            c.d_model as u32,
            c.n_layers as u32,
            c.n_heads as u32,
            c.d_ff as u32,
            c.max_seq_len as u32,
            c.n_roots as u32,
            c.n_pos as u32,
            c.n_root_pos as u32,
            c.n_morph as u32,
            c.n_slot as u32,
            c.n_ord as u32,
            c.n_excl_logits as u32,
            c.n_rep as u32,
            c.flags(),
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&c.rope_base.to_le_bytes());
        out.extend_from_slice(&c.norm_eps.to_le_bytes());
        out.extend_from_slice(&n_tensors.to_le_bytes());

        for (name, rec) in &self.tensors {
            let nb = name.as_bytes();
            let name_len = u16::try_from(nb.len()).map_err(|_| {
                FormatError::InvalidShape(format!(
                    "{name}: name length {} exceeds u16::MAX",
                    nb.len()
                ))
            })?;
            let rows_u32 = u32::try_from(rec.rows)
                .map_err(|_| FormatError::InvalidShape(format!("{name}: rows exceeds u32::MAX")))?;
            let cols_u32 = u32::try_from(rec.cols)
                .map_err(|_| FormatError::InvalidShape(format!("{name}: cols exceeds u32::MAX")))?;
            let total = rec
                .rows
                .checked_mul(rec.cols)
                .ok_or_else(|| FormatError::InvalidShape(name.clone()))?;
            if rec.ndim != 1 && rec.ndim != 2 {
                return Err(FormatError::InvalidNdim(rec.ndim));
            }
            if rec.ndim == 1 && rec.cols != 1 {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: 1D tensor has cols={}",
                    rec.cols
                )));
            }
            out.extend_from_slice(&name_len.to_le_bytes());
            out.extend_from_slice(nb);
            let dtype = match rec.data {
                TensorData::F32(_) => 0u8,
                TensorData::I8PerRow { .. } => 1u8,
            };
            out.push(dtype);
            out.push(rec.ndim);
            out.extend_from_slice(&rows_u32.to_le_bytes());
            out.extend_from_slice(&cols_u32.to_le_bytes());
            match &rec.data {
                TensorData::F32(vals) => {
                    if vals.len() != total {
                        return Err(FormatError::InvalidShape(format!(
                            "{name}: f32 len {} != {}",
                            vals.len(),
                            total
                        )));
                    }
                    for (idx, &v) in vals.iter().enumerate() {
                        if !v.is_finite() {
                            return Err(FormatError::NonFiniteFloat(format!(
                                "{name} (f32_data[{idx}])"
                            )));
                        }
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                TensorData::I8PerRow { scales, data } => {
                    if scales.len() != rec.rows || data.len() != total {
                        return Err(FormatError::InvalidShape(format!(
                            "{name}: i8 payload mismatch"
                        )));
                    }
                    for (idx, &s) in scales.iter().enumerate() {
                        if !s.is_finite() {
                            return Err(FormatError::NonFiniteFloat(format!(
                                "{name} (i8_scales[{idx}])"
                            )));
                        }
                        out.extend_from_slice(&s.to_le_bytes());
                    }
                    for &q in data {
                        out.push(q as u8);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Parse and validate a `PGMLM1` binary archive from raw bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, FormatError> {
        let mut r = Reader { buf: bytes, pos: 0 };
        let magic = r.take(6, "magic")?;
        if magic != MAGIC {
            return Err(FormatError::BadMagic);
        }
        let version = r.read_u16("version")?;
        if version != VERSION {
            return Err(FormatError::UnsupportedVersion(version));
        }
        let grammar_hash = r.read_hash32("grammar_hash")?;
        let vocab_hash = r.read_hash32("vocab_hash")?;

        let d_model = r.read_u32("d_model")? as usize;
        let n_layers = r.read_u32("n_layers")? as usize;
        let n_heads = r.read_u32("n_heads")? as usize;
        let d_ff = r.read_u32("d_ff")? as usize;
        let max_seq_len = r.read_u32("max_seq_len")? as usize;
        let n_roots = r.read_u32("n_roots")? as usize;
        let n_pos = r.read_u32("n_pos")? as usize;
        let n_root_pos = r.read_u32("n_root_pos")? as usize;
        let n_morph = r.read_u32("n_morph")? as usize;
        let n_slot = r.read_u32("n_slot")? as usize;
        let n_ord = r.read_u32("n_ord")? as usize;
        let n_excl_logits = r.read_u32("n_excl_logits")? as usize;
        let n_rep = r.read_u32("n_rep")? as usize;
        let flags = r.read_u32("flags")?;
        if flags & !KNOWN_FLAGS != 0 {
            return Err(FormatError::InvalidConfig(format!(
                "unknown flag bits: {:#x}",
                flags & !KNOWN_FLAGS
            )));
        }
        let rope_base = r.read_f32("rope_base")?;
        let norm_eps = r.read_f32("norm_eps")?;
        let n_tensors = r.read_u32("n_tensors")? as usize;

        if n_tensors > MAX_TENSORS {
            return Err(FormatError::InvalidConfig(format!(
                "n_tensors={n_tensors} exceeds {MAX_TENSORS}"
            )));
        }

        let config = ModelConfig::from_flags(
            d_model,
            n_layers,
            n_heads,
            d_ff,
            max_seq_len,
            n_roots,
            n_pos,
            n_root_pos,
            n_morph,
            n_slot,
            n_ord,
            n_excl_logits,
            n_rep,
            flags,
            rope_base,
            norm_eps,
        );
        config.validate()?;

        let mut tensors = BTreeMap::new();
        let mut total_weight_bytes = 0usize;
        for _ in 0..n_tensors {
            let name_len = r.read_u16("name_len")? as usize;
            let name_bytes = r.take(name_len, "name")?;
            let name = std::str::from_utf8(name_bytes)
                .map_err(|_| FormatError::InvalidUtf8)?
                .to_owned();
            if tensors.contains_key(&name) {
                return Err(FormatError::DuplicateTensor(name));
            }
            let dtype = r.read_u8("dtype")?;
            let ndim = r.read_u8("ndim")?;
            if ndim != 1 && ndim != 2 {
                return Err(FormatError::InvalidNdim(ndim));
            }
            let rows = r.read_u32("rows")? as usize;
            let cols = r.read_u32("cols")? as usize;
            if ndim == 1 && cols != 1 {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: 1D tensor has cols={cols}"
                )));
            }
            let total = rows
                .checked_mul(cols)
                .ok_or_else(|| FormatError::InvalidShape(name.clone()))?;
            let payload_bytes = match dtype {
                0 => total
                    .checked_mul(4)
                    .ok_or_else(|| FormatError::InvalidShape(name.clone()))?,
                1 => rows
                    .checked_mul(4)
                    .and_then(|s| s.checked_add(total))
                    .ok_or_else(|| FormatError::InvalidShape(name.clone()))?,
                other => return Err(FormatError::UnknownDtype(other)),
            };
            total_weight_bytes =
                total_weight_bytes
                    .checked_add(payload_bytes)
                    .ok_or_else(|| {
                        FormatError::InvalidConfig(format!("weight bytes overflow at {name}"))
                    })?;
            if total_weight_bytes > MAX_WEIGHT_BYTES {
                return Err(FormatError::InvalidConfig(format!(
                    "weight payload size {total_weight_bytes} bytes exceeds {MAX_WEIGHT_BYTES}"
                )));
            }
            let data = match dtype {
                0 => TensorData::F32(r.read_f32_vec(total, "f32_data", &name)?),
                1 => {
                    let scales = r.read_f32_vec(rows, "i8_scales", &name)?;
                    let data = r.read_i8_vec(total, "i8_data")?;
                    TensorData::I8PerRow { scales, data }
                }
                other => return Err(FormatError::UnknownDtype(other)),
            };
            tensors.insert(
                name,
                TensorRecord {
                    ndim,
                    rows,
                    cols,
                    data,
                },
            );
        }

        if r.pos != bytes.len() {
            return Err(FormatError::TrailingBytes(bytes.len() - r.pos));
        }

        Ok(Self {
            config,
            grammar_hash,
            vocab_hash,
            tensors,
        })
    }
}
