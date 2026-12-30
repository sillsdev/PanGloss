//! Bidirectional Transformer matching `C43` (`d=192` compact or `d=256` Stage-3 default):
//! - `RMSNorm`, interleaved `RoPE`, optional per-head `QK-Norm`
//! - Optional `E_root_pos`, `E_morph`, `E_slot`, `E_ord` affix embeddings and `E_mask` token override
//! - Bidirectional Multi-Head Attention with optional Qwen3 headwise gate & Diff-Attn V2
//! - `SwiGLU` MLP + pre-LN residuals
//! - Factored Conditional Head (`pos -> root (weight-tied) -> excl / rep`) with either
//!   a 1-layer linear `cond_pos` projection or a 2-layer SiLU MLP (`cond_pos.0/2`).
//!
//! Zero heap allocations occur inside `MorphLm::forward_backbone`, `MorphLm::forward_readings`,
//! or `MorphLm::forward_full` once `Workspace` is created.

use std::collections::BTreeMap;

use crate::format::{Archive, FormatError, ModelConfig, MorphLmError, TensorData, TensorRecord};
use crate::gemm::{matmul_f32, pad_stride_32, Backend, PackedI8Matrix};

#[path = "model_load.rs"]
mod load;
use load::{
    check_runtime_weight_bytes, take_1d_src, take_cond_pos_src, take_linear_src, vec_record,
    ArchSource,
};
#[cfg(test)]
pub(crate) use load::{take_1d, take_linear};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Precision {
    I8,
    F32,
}

#[derive(Clone, Debug)]
pub enum Linear {
    I8(PackedI8Matrix),
    F32 {
        rows: usize,
        cols: usize,
        weight: Vec<f32>,
    },
}

impl Linear {
    #[inline]
    pub fn is_i8(&self) -> bool {
        matches!(self, Linear::I8(_))
    }

    #[inline]
    pub fn rows(&self) -> usize {
        match self {
            Linear::I8(m) => m.rows(),
            Linear::F32 { rows, .. } => *rows,
        }
    }

    #[inline]
    pub fn cols(&self) -> usize {
        match self {
            Linear::I8(m) => m.cols(),
            Linear::F32 { cols, .. } => *cols,
        }
    }

    #[inline]
    pub fn stride(&self) -> usize {
        match self {
            Linear::I8(m) => m.row_stride(),
            Linear::F32 { cols, .. } => pad_stride_32(*cols),
        }
    }

    #[inline]
    pub fn param_count(&self) -> usize {
        self.rows() * self.cols()
    }

    #[inline]
    pub fn dequant_row_into(&self, row: usize, dst: &mut [f32]) {
        match self {
            Linear::I8(m) => m.dequant_row_into(row, dst),
            Linear::F32 { cols, weight, .. } => {
                let s = row * *cols;
                dst[..*cols].copy_from_slice(&weight[s..s + *cols]);
            }
        }
    }

    #[inline]
    pub fn add_dequant_row_into(&self, row: usize, dst: &mut [f32]) {
        match self {
            Linear::I8(m) => m.add_dequant_row_into(row, dst),
            Linear::F32 { cols, weight, .. } => {
                let s = row * *cols;
                for (d, &v) in dst[..*cols].iter_mut().zip(&weight[s..s + *cols]) {
                    *d += v;
                }
            }
        }
    }

    /// Multiply `W[rows, cols]` against pre-quantized `x_q[m, x_stride]` (I8) or `x_f32[m, cols]` (F32).
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn forward_batch(
        &self,
        x_f32: &[f32],
        x_q: &[i8],
        x_scales: &[f32],
        x_stride: usize,
        m: usize,
        bias: Option<&[f32]>,
        out: &mut [f32],
        backend: Backend,
    ) {
        match self {
            Linear::I8(mat) => mat.matmul_i8(x_q, x_scales, x_stride, m, bias, out, backend),
            Linear::F32 { rows, cols, weight } => {
                matmul_f32(*rows, *cols, weight, x_f32, m, bias, out);
            }
        }
    }

    fn to_record(&self, quantize: bool) -> TensorRecord {
        match (self, quantize) {
            (Linear::I8(m), true) => TensorRecord {
                ndim: 2,
                rows: m.rows(),
                cols: m.cols(),
                data: TensorData::I8PerRow {
                    scales: m.scales().to_vec(),
                    data: m.to_raw_i8(),
                },
            },
            (Linear::I8(m), false) => TensorRecord {
                ndim: 2,
                rows: m.rows(),
                cols: m.cols(),
                data: TensorData::F32(m.to_f32()),
            },
            (Linear::F32 { rows, cols, weight }, true) => {
                let q = PackedI8Matrix::from_f32(*rows, *cols, weight);
                let data = q.to_raw_i8();
                TensorRecord {
                    ndim: 2,
                    rows: *rows,
                    cols: *cols,
                    data: TensorData::I8PerRow {
                        scales: q.scales().to_vec(),
                        data,
                    },
                }
            }
            (Linear::F32 { rows, cols, weight }, false) => TensorRecord {
                ndim: 2,
                rows: *rows,
                cols: *cols,
                data: TensorData::F32(weight.clone()),
            },
        }
    }
}

/// Conditioning block applied to `E_pos[pred_pos]` inside `FactoredHead`.
#[derive(Clone, Debug)]
pub enum CondPos {
    /// 1-layer linear projection (`head.cond_pos_w`, or `cond_pos.weight` + optional `cond_pos.bias`).
    Linear {
        weight: Linear,
        bias: Option<Vec<f32>>,
    },
    /// 2-layer SiLU MLP (`cond_pos.0.weight[/bias]`, `cond_pos.2.weight[/bias]`).
    Mlp2 {
        w1: Linear,
        b1: Option<Vec<f32>>,
        w2: Linear,
        b2: Option<Vec<f32>>,
    },
}

impl CondPos {
    pub fn param_count(&self) -> usize {
        match self {
            CondPos::Linear { weight, bias } => {
                weight.param_count() + bias.as_ref().map_or(0, Vec::len)
            }
            CondPos::Mlp2 { w1, b1, w2, b2 } => {
                w1.param_count()
                    + b1.as_ref().map_or(0, Vec::len)
                    + w2.param_count()
                    + b2.as_ref().map_or(0, Vec::len)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub norm1: Vec<f32>,
    pub qkv: Linear,
    pub q_norm: Option<Vec<f32>>,
    pub k_norm: Option<Vec<f32>>,
    pub w_gate: Option<Linear>,
    pub b_gate: Option<Vec<f32>>,
    pub w_lambda: Option<Linear>,
    pub b_lambda: Option<Vec<f32>>,
    pub o_proj: Linear,
    pub norm2: Vec<f32>,
    pub w_gate_up: Linear,
    pub w_down: Linear,
}

#[derive(Clone, Debug)]
pub struct FactoredHead {
    pub pos_w: Linear,
    pub pos_b: Vec<f32>,
    pub cond_pos: CondPos,
    pub root_proj_w: Linear,
    pub root_b: Vec<f32>,
    pub root_out_w: Option<Linear>,
    pub cond_aff_w1: Linear,
    pub cond_aff_w2: Linear,
    pub excl_w: Linear,
    pub excl_b: Vec<f32>,
    pub rep_w: Linear,
    pub rep_b: Vec<f32>,
}

/// Single morphological reading input matching `arch_tournament.py::embed_readings`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadingInput<'a> {
    pub root_id: usize,
    pub pos_id: usize,
    pub root_pos_id: usize,
    /// `(morph_id, slot_id, ord_id)` affix tuples; entries with `morph_id == 0` are ignored.
    pub affixes: &'a [(usize, usize, usize)],
    /// Mixture weight `q(r)` for expected-reading input pooling.
    pub weight: f32,
}

#[derive(Clone, Debug)]
pub struct MorphLm {
    pub config: ModelConfig,
    pub grammar_hash: [u8; 32],
    pub vocab_hash: [u8; 32],
    pub emb_root: Linear,
    pub emb_pos: Linear,
    pub emb_root_pos: Option<Linear>,
    pub emb_morph: Option<Linear>,
    pub emb_slot: Option<Linear>,
    pub emb_ord: Option<Linear>,
    pub emb_mask: Vec<f32>,
    pub emb_norm: Vec<f32>,
    pub layers: Vec<Layer>,
    pub final_norm: Vec<f32>,
    pub head: FactoredHead,
    pub(crate) rope_cos: Vec<f32>, // [max_seq_len * (head_dim / 2)]
    pub(crate) rope_sin: Vec<f32>,
}

/// Pre-allocated scratch buffers for zero-allocation inference.
pub struct Workspace {
    pub max_len: usize,
    pub x: Vec<f32>,
    pub norm_buf: Vec<f32>,
    pub x_q: Vec<i8>,
    pub x_scales: Vec<f32>,
    pub qkv: Vec<f32>,
    pub attn_out: Vec<f32>,
    pub proj_out: Vec<f32>,
    pub gate_buf: Vec<f32>,
    pub lambda_buf: Vec<f32>,
    pub scores1: Vec<f32>,
    pub scores2: Vec<f32>,
    pub ffn_gu: Vec<f32>,
    pub ffn_act: Vec<f32>,
    // Factored head outputs
    pub pos_logits: Vec<f32>,
    pub pred_pos: Vec<usize>,
    pub root_logits: Vec<f32>,
    pub pred_root: Vec<usize>,
    pub excl_logits: Vec<f32>,
    pub rep_logits: Vec<f32>,
    // Batched factored head temps
    pub(crate) head_e_pos: Vec<f32>,
    pub(crate) head_buf1: Vec<f32>,
    pub(crate) head_buf2: Vec<f32>,
    pub(crate) head_aff_in: Vec<f32>,
    // Per-reading embedding pooling temps
    pub(crate) emb_tmp: Vec<f32>,
    pub(crate) aff_tmp: Vec<f32>,
}

impl Workspace {
    pub fn try_new(cfg: &ModelConfig) -> Result<Self, FormatError> {
        cfg.validate()?;
        let t = cfg.max_seq_len;
        let d = cfg.d_model;
        let d_ff = cfg.d_ff;
        let qkv_dim = cfg.try_qkv_dim()?;
        let two_d = d
            .checked_mul(2)
            .ok_or_else(|| FormatError::InvalidConfig("2 * d_model overflow".to_owned()))?;
        let two_ff = d_ff
            .checked_mul(2)
            .ok_or_else(|| FormatError::InvalidConfig("2 * d_ff overflow".to_owned()))?;
        let max_stride = pad_stride_32(two_d).max(pad_stride_32(d_ff));
        let mul = |a: usize, b: usize, what: &str| -> Result<usize, FormatError> {
            a.checked_mul(b)
                .ok_or_else(|| FormatError::InvalidConfig(format!("{what} overflow")))
        };
        Ok(Self {
            max_len: t,
            x: vec![0.0; mul(t, d, "x")?],
            norm_buf: vec![0.0; mul(t, d, "norm_buf")?],
            x_q: vec![0; mul(t, max_stride, "x_q")?],
            x_scales: vec![0.0; t],
            qkv: vec![0.0; mul(t, qkv_dim, "qkv")?],
            attn_out: vec![0.0; mul(t, d, "attn_out")?],
            proj_out: vec![0.0; mul(t, d, "proj_out")?],
            gate_buf: vec![0.0; mul(t, cfg.n_heads, "gate_buf")?],
            lambda_buf: vec![0.0; mul(t, cfg.n_heads, "lambda_buf")?],
            scores1: vec![0.0; t],
            scores2: vec![0.0; t],
            ffn_gu: vec![0.0; mul(t, two_ff, "ffn_gu")?],
            ffn_act: vec![0.0; mul(t, d_ff, "ffn_act")?],
            pos_logits: vec![0.0; mul(t, cfg.n_pos, "pos_logits")?],
            pred_pos: vec![0; t],
            root_logits: vec![0.0; mul(t, cfg.n_roots, "root_logits")?],
            pred_root: vec![0; t],
            excl_logits: vec![0.0; mul(t, cfg.n_excl_logits, "excl_logits")?],
            rep_logits: vec![0.0; mul(t, cfg.n_rep, "rep_logits")?],
            head_e_pos: vec![0.0; mul(t, d, "head_e_pos")?],
            head_buf1: vec![0.0; mul(t, d, "head_buf1")?],
            head_buf2: vec![0.0; mul(t, d, "head_buf2")?],
            head_aff_in: vec![0.0; mul(t, two_d, "head_aff_in")?],
            emb_tmp: vec![0.0; d],
            aff_tmp: vec![0.0; d],
        })
    }

    pub fn new(cfg: &ModelConfig) -> Self {
        Self::try_new(cfg).expect("invalid ModelConfig for Workspace")
    }
}

fn build_rope_cache(max_seq_len: usize, head_dim: usize, base: f32) -> (Vec<f32>, Vec<f32>) {
    let half = head_dim / 2;
    let total = max_seq_len
        .checked_mul(half)
        .expect("rope cache size overflow");
    let mut cos = vec![0.0f32; total];
    let mut sin = vec![0.0f32; total];
    for pos in 0..max_seq_len {
        for j in 0..half {
            let inv_freq = 1.0f32 / base.powf((2 * j) as f32 / (head_dim as f32));
            let angle = (pos as f32) * inv_freq;
            cos[pos * half + j] = angle.cos();
            sin[pos * half + j] = angle.sin();
        }
    }
    (cos, sin)
}

/// Deterministic SplitMix64 PRNG for zero-dep reproducible synthetic weight generation.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Approximate normal(0, std) using sum of 6 uniforms (zero transcendentals).
    fn normal(&mut self, std: f32) -> f32 {
        let mut sum = 0.0f32;
        for _ in 0..6 {
            let u = ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32);
            sum += u - 0.5;
        }
        // Var(sum of 6 U(-0.5, 0.5)) = 6 * (1/12) = 0.5 => std = sqrt(0.5)
        sum * std * std::f32::consts::SQRT_2
    }

    fn linear(&mut self, rows: usize, cols: usize, std: f32, precision: Precision) -> Linear {
        let mut w = Vec::with_capacity(rows * cols);
        for _ in 0..(rows * cols) {
            w.push(self.normal(std));
        }
        match precision {
            Precision::I8 => Linear::I8(PackedI8Matrix::from_f32(rows, cols, &w)),
            Precision::F32 => Linear::F32 {
                rows,
                cols,
                weight: w,
            },
        }
    }
}

impl MorphLm {
    fn from_source(
        config: ModelConfig,
        grammar_hash: [u8; 32],
        vocab_hash: [u8; 32],
        src: &mut ArchSource<'_>,
        precision: Precision,
    ) -> Result<Self, MorphLmError> {
        let d = config.d_model;
        let hd = config.head_dim();
        let qkv_dim = config.try_qkv_dim()?;

        let emb_root = take_linear_src(src, "emb.root", config.n_roots, d, precision)?;
        let emb_pos = take_linear_src(src, "emb.pos", config.n_pos, d, precision)?;
        let emb_root_pos = if config.n_root_pos > 0 {
            Some(take_linear_src(
                src,
                "emb.root_pos",
                config.n_root_pos,
                d,
                precision,
            )?)
        } else {
            None
        };
        let emb_morph = if config.n_morph > 0 {
            Some(take_linear_src(
                src,
                "emb.morph",
                config.n_morph,
                d,
                precision,
            )?)
        } else {
            None
        };
        let emb_slot = if config.n_slot > 0 {
            Some(take_linear_src(
                src,
                "emb.slot",
                config.n_slot,
                d,
                precision,
            )?)
        } else {
            None
        };
        let emb_ord = if config.n_ord > 0 {
            Some(take_linear_src(src, "emb.ord", config.n_ord, d, precision)?)
        } else {
            None
        };
        let emb_mask = take_1d_src(src, "emb.mask", d)?;
        let emb_norm = take_1d_src(src, "emb.norm", d)?;

        let mut layers = Vec::with_capacity(config.n_layers);
        for l in 0..config.n_layers {
            let p = format!("layer.{l}");
            let norm1 = take_1d_src(src, &format!("{p}.norm1"), d)?;
            let qkv = take_linear_src(src, &format!("{p}.qkv"), qkv_dim, d, precision)?;
            let q_norm = if config.qk_norm {
                Some(take_1d_src(src, &format!("{p}.q_norm"), hd)?)
            } else {
                None
            };
            let k_norm = if config.qk_norm {
                Some(take_1d_src(src, &format!("{p}.k_norm"), hd)?)
            } else {
                None
            };
            let w_gate = if config.attn_gate {
                Some(take_linear_src(
                    src,
                    &format!("{p}.w_gate"),
                    config.n_heads,
                    d,
                    precision,
                )?)
            } else {
                None
            };
            let b_gate = if config.attn_gate {
                Some(take_1d_src(src, &format!("{p}.b_gate"), config.n_heads)?)
            } else {
                None
            };
            let w_lambda = if config.diff_attn {
                Some(take_linear_src(
                    src,
                    &format!("{p}.w_lambda"),
                    config.n_heads,
                    d,
                    precision,
                )?)
            } else {
                None
            };
            let b_lambda = if config.diff_attn {
                Some(take_1d_src(src, &format!("{p}.b_lambda"), config.n_heads)?)
            } else {
                None
            };
            let o_proj = take_linear_src(src, &format!("{p}.o_proj"), d, d, precision)?;
            let norm2 = take_1d_src(src, &format!("{p}.norm2"), d)?;
            let w_gate_up = take_linear_src(
                src,
                &format!("{p}.w_gate_up"),
                2 * config.d_ff,
                d,
                precision,
            )?;
            let w_down = take_linear_src(src, &format!("{p}.w_down"), d, config.d_ff, precision)?;
            layers.push(Layer {
                norm1,
                qkv,
                q_norm,
                k_norm,
                w_gate,
                b_gate,
                w_lambda,
                b_lambda,
                o_proj,
                norm2,
                w_gate_up,
                w_down,
            });
        }

        let final_norm = take_1d_src(src, "final_norm", d)?;

        let head = FactoredHead {
            pos_w: take_linear_src(src, "head.pos_w", config.n_pos, d, precision)?,
            pos_b: take_1d_src(src, "head.pos_b", config.n_pos)?,
            cond_pos: take_cond_pos_src(src, d, precision)?,
            root_proj_w: take_linear_src(src, "head.root_proj_w", d, d, precision)?,
            root_b: take_1d_src(src, "head.root_b", config.n_roots)?,
            root_out_w: if config.tie_root_out {
                None
            } else {
                Some(take_linear_src(
                    src,
                    "head.root_out_w",
                    config.n_roots,
                    d,
                    precision,
                )?)
            },
            cond_aff_w1: take_linear_src(src, "head.cond_aff_w1", d, 2 * d, precision)?,
            cond_aff_w2: take_linear_src(src, "head.cond_aff_w2", d, d, precision)?,
            excl_w: take_linear_src(src, "head.excl_w", config.n_excl_logits, d, precision)?,
            excl_b: take_1d_src(src, "head.excl_b", config.n_excl_logits)?,
            rep_w: take_linear_src(src, "head.rep_w", config.n_rep, d, precision)?,
            rep_b: take_1d_src(src, "head.rep_b", config.n_rep)?,
        };

        let (rope_cos, rope_sin) = build_rope_cache(config.max_seq_len, hd, config.rope_base);
        Ok(Self {
            config,
            grammar_hash,
            vocab_hash,
            emb_root,
            emb_pos,
            emb_root_pos,
            emb_morph,
            emb_slot,
            emb_ord,
            emb_mask,
            emb_norm,
            layers,
            final_norm,
            head,
            rope_cos,
            rope_sin,
        })
    }

    /// Load from a `PGMLM1` binary archive by borrowing (clones tensors one at a time).
    pub fn from_archive(arch: &Archive, precision: Precision) -> Result<Self, MorphLmError> {
        arch.config.validate()?;
        check_runtime_weight_bytes(arch, precision)?;
        let config = arch.config.clone();
        let grammar_hash = arch.grammar_hash;
        let vocab_hash = arch.vocab_hash;
        let mut src = ArchSource::Borrowed(arch);
        Self::from_source(config, grammar_hash, vocab_hash, &mut src, precision)
    }

    /// Consume a `PGMLM1` binary archive, moving tensors directly to avoid 2x peak RAM.
    pub fn from_archive_owned(
        mut arch: Archive,
        precision: Precision,
    ) -> Result<Self, MorphLmError> {
        arch.config.validate()?;
        check_runtime_weight_bytes(&arch, precision)?;
        let config = arch.config.clone();
        let grammar_hash = arch.grammar_hash;
        let vocab_hash = arch.vocab_hash;
        let mut src = ArchSource::Owned(&mut arch);
        Self::from_source(config, grammar_hash, vocab_hash, &mut src, precision)
    }

    /// Load a `PGMLM1` binary archive with default `I8` runtime precision.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MorphLmError> {
        Self::from_bytes_with_precision(bytes, Precision::I8)
    }

    /// Load a `PGMLM1` binary archive with an explicit runtime `Precision`.
    pub fn from_bytes_with_precision(
        bytes: &[u8],
        precision: Precision,
    ) -> Result<Self, MorphLmError> {
        let arch = Archive::from_bytes(bytes)?;
        Self::from_archive_owned(arch, precision)
    }

    /// Load a `PGMLM1` archive and reject mismatched `grammar_hash` or `vocab_hash`.
    pub fn from_bytes_verified(
        bytes: &[u8],
        expected_grammar_hash: &[u8; 32],
        expected_vocab_hash: &[u8; 32],
    ) -> Result<Self, MorphLmError> {
        let arch = Archive::from_bytes(bytes)?;
        if arch.grammar_hash != *expected_grammar_hash {
            return Err(FormatError::StampMismatch {
                field: "grammar_hash",
                expected: *expected_grammar_hash,
                got: arch.grammar_hash,
            });
        }
        if arch.vocab_hash != *expected_vocab_hash {
            return Err(FormatError::StampMismatch {
                field: "vocab_hash",
                expected: *expected_vocab_hash,
                got: arch.vocab_hash,
            });
        }
        Self::from_archive_owned(arch, Precision::I8)
    }

    /// SHA-256 grammar hash (`inputsStamp`) recorded in the loaded model header.
    #[inline]
    pub fn grammar_hash(&self) -> &[u8; 32] {
        &self.grammar_hash
    }

    /// SHA-256 morpheme vocabulary table hash recorded in the loaded model header.
    #[inline]
    pub fn vocab_hash(&self) -> &[u8; 32] {
        &self.vocab_hash
    }

    pub fn to_archive(&self, quantize: bool) -> Archive {
        let mut tensors = BTreeMap::new();
        tensors.insert("emb.root".to_owned(), self.emb_root.to_record(quantize));
        tensors.insert("emb.pos".to_owned(), self.emb_pos.to_record(quantize));
        if let Some(t) = &self.emb_root_pos {
            tensors.insert("emb.root_pos".to_owned(), t.to_record(quantize));
        }
        if let Some(t) = &self.emb_morph {
            tensors.insert("emb.morph".to_owned(), t.to_record(quantize));
        }
        if let Some(t) = &self.emb_slot {
            tensors.insert("emb.slot".to_owned(), t.to_record(quantize));
        }
        if let Some(t) = &self.emb_ord {
            tensors.insert("emb.ord".to_owned(), t.to_record(quantize));
        }
        tensors.insert("emb.mask".to_owned(), vec_record(&self.emb_mask));
        tensors.insert("emb.norm".to_owned(), vec_record(&self.emb_norm));

        for (l, layer) in self.layers.iter().enumerate() {
            let p = format!("layer.{l}");
            tensors.insert(format!("{p}.norm1"), vec_record(&layer.norm1));
            tensors.insert(format!("{p}.qkv"), layer.qkv.to_record(quantize));
            if let Some(qn) = &layer.q_norm {
                tensors.insert(format!("{p}.q_norm"), vec_record(qn));
            }
            if let Some(kn) = &layer.k_norm {
                tensors.insert(format!("{p}.k_norm"), vec_record(kn));
            }
            if let Some(wg) = &layer.w_gate {
                tensors.insert(format!("{p}.w_gate"), wg.to_record(quantize));
            }
            if let Some(bg) = &layer.b_gate {
                tensors.insert(format!("{p}.b_gate"), vec_record(bg));
            }
            if let Some(wl) = &layer.w_lambda {
                tensors.insert(format!("{p}.w_lambda"), wl.to_record(quantize));
            }
            if let Some(bl) = &layer.b_lambda {
                tensors.insert(format!("{p}.b_lambda"), vec_record(bl));
            }
            tensors.insert(format!("{p}.o_proj"), layer.o_proj.to_record(quantize));
            tensors.insert(format!("{p}.norm2"), vec_record(&layer.norm2));
            tensors.insert(
                format!("{p}.w_gate_up"),
                layer.w_gate_up.to_record(quantize),
            );
            tensors.insert(format!("{p}.w_down"), layer.w_down.to_record(quantize));
        }

        tensors.insert("final_norm".to_owned(), vec_record(&self.final_norm));
        tensors.insert("head.pos_w".to_owned(), self.head.pos_w.to_record(quantize));
        tensors.insert("head.pos_b".to_owned(), vec_record(&self.head.pos_b));
        match &self.head.cond_pos {
            CondPos::Linear { weight, bias: None } => {
                tensors.insert("head.cond_pos_w".to_owned(), weight.to_record(quantize));
            }
            CondPos::Linear {
                weight,
                bias: Some(b),
            } => {
                tensors.insert("cond_pos.weight".to_owned(), weight.to_record(quantize));
                tensors.insert("cond_pos.bias".to_owned(), vec_record(b));
            }
            CondPos::Mlp2 { w1, b1, w2, b2 } => {
                tensors.insert("cond_pos.0.weight".to_owned(), w1.to_record(quantize));
                if let Some(b) = b1 {
                    tensors.insert("cond_pos.0.bias".to_owned(), vec_record(b));
                }
                tensors.insert("cond_pos.2.weight".to_owned(), w2.to_record(quantize));
                if let Some(b) = b2 {
                    tensors.insert("cond_pos.2.bias".to_owned(), vec_record(b));
                }
            }
        }
        tensors.insert(
            "head.root_proj_w".to_owned(),
            self.head.root_proj_w.to_record(quantize),
        );
        tensors.insert("head.root_b".to_owned(), vec_record(&self.head.root_b));
        if let Some(ro) = &self.head.root_out_w {
            tensors.insert("head.root_out_w".to_owned(), ro.to_record(quantize));
        }
        tensors.insert(
            "head.cond_aff_w1".to_owned(),
            self.head.cond_aff_w1.to_record(quantize),
        );
        tensors.insert(
            "head.cond_aff_w2".to_owned(),
            self.head.cond_aff_w2.to_record(quantize),
        );
        tensors.insert(
            "head.excl_w".to_owned(),
            self.head.excl_w.to_record(quantize),
        );
        tensors.insert("head.excl_b".to_owned(), vec_record(&self.head.excl_b));
        tensors.insert("head.rep_w".to_owned(), self.head.rep_w.to_record(quantize));
        tensors.insert("head.rep_b".to_owned(), vec_record(&self.head.rep_b));

        Archive {
            config: self.config.clone(),
            grammar_hash: self.grammar_hash,
            vocab_hash: self.vocab_hash,
            tensors,
        }
    }

    pub fn to_bytes(&self, quantize: bool) -> Result<Vec<u8>, FormatError> {
        self.to_archive(quantize).to_bytes()
    }

    /// Build a deterministic synthetic model for benchmarking and unit tests.
    pub fn synthetic(config: ModelConfig, seed: u64, precision: Precision) -> Self {
        let mut rng = Rng(seed);
        let d = config.d_model;
        let hd = config.head_dim();
        let qkv_dim = (config.q_heads() + 2 * config.n_heads) * hd;
        let std = 0.02f32;

        let emb_root = rng.linear(config.n_roots, d, std, precision);
        let emb_pos = rng.linear(config.n_pos, d, std, precision);
        let emb_root_pos =
            (config.n_root_pos > 0).then(|| rng.linear(config.n_root_pos, d, std, precision));
        let emb_morph = (config.n_morph > 0).then(|| rng.linear(config.n_morph, d, std, precision));
        let emb_slot = (config.n_slot > 0).then(|| rng.linear(config.n_slot, d, std, precision));
        let emb_ord = (config.n_ord > 0).then(|| rng.linear(config.n_ord, d, std, precision));
        let emb_mask: Vec<f32> = (0..d).map(|_| rng.normal(std)).collect();
        let emb_norm = vec![1.0f32; d];

        let mut layers = Vec::with_capacity(config.n_layers);
        for l in 0..config.n_layers {
            let lambda_init = 0.8f32 - 0.6f32 * (-0.3f32 * (l as f32)).exp();
            let b_lam = (lambda_init / (1.0 - lambda_init)).ln();
            layers.push(Layer {
                norm1: vec![1.0; d],
                qkv: rng.linear(qkv_dim, d, std, precision),
                q_norm: config.qk_norm.then(|| vec![1.0; hd]),
                k_norm: config.qk_norm.then(|| vec![1.0; hd]),
                w_gate: config
                    .attn_gate
                    .then(|| rng.linear(config.n_heads, d, std, precision)),
                b_gate: config.attn_gate.then(|| vec![0.0; config.n_heads]),
                w_lambda: config
                    .diff_attn
                    .then(|| rng.linear(config.n_heads, d, std, precision)),
                b_lambda: config.diff_attn.then(|| vec![b_lam; config.n_heads]),
                o_proj: rng.linear(d, d, std, precision),
                norm2: vec![1.0; d],
                w_gate_up: rng.linear(2 * config.d_ff, d, std, precision),
                w_down: rng.linear(d, config.d_ff, std, precision),
            });
        }

        let head = FactoredHead {
            pos_w: rng.linear(config.n_pos, d, std, precision),
            pos_b: vec![0.0; config.n_pos],
            cond_pos: CondPos::Linear {
                weight: rng.linear(d, d, std, precision),
                bias: None,
            },
            root_proj_w: rng.linear(d, d, std, precision),
            root_b: vec![0.0; config.n_roots],
            root_out_w: (!config.tie_root_out)
                .then(|| rng.linear(config.n_roots, d, std, precision)),
            cond_aff_w1: rng.linear(d, 2 * d, std, precision),
            cond_aff_w2: rng.linear(d, d, std, precision),
            excl_w: rng.linear(config.n_excl_logits, d, std, precision),
            excl_b: vec![0.0; config.n_excl_logits],
            rep_w: rng.linear(config.n_rep, d, std, precision),
            rep_b: vec![0.0; config.n_rep],
        };

        let (rope_cos, rope_sin) = build_rope_cache(config.max_seq_len, hd, config.rope_base);
        Self {
            config,
            grammar_hash: [0u8; 32],
            vocab_hash: [0u8; 32],
            emb_root,
            emb_pos,
            emb_root_pos,
            emb_morph,
            emb_slot,
            emb_ord,
            emb_mask,
            emb_norm,
            layers,
            final_norm: vec![1.0; d],
            head,
            rope_cos,
            rope_sin,
        }
    }

    pub fn param_count(&self) -> usize {
        let mut n = self.emb_root.param_count()
            + self.emb_pos.param_count()
            + self.emb_root_pos.as_ref().map_or(0, Linear::param_count)
            + self.emb_morph.as_ref().map_or(0, Linear::param_count)
            + self.emb_slot.as_ref().map_or(0, Linear::param_count)
            + self.emb_ord.as_ref().map_or(0, Linear::param_count)
            + self.emb_mask.len()
            + self.emb_norm.len();
        for l in &self.layers {
            n += l.norm1.len() + l.qkv.param_count() + l.o_proj.param_count() + l.norm2.len();
            n += l.q_norm.as_ref().map_or(0, Vec::len);
            n += l.k_norm.as_ref().map_or(0, Vec::len);
            n += l.w_gate.as_ref().map_or(0, Linear::param_count);
            n += l.b_gate.as_ref().map_or(0, Vec::len);
            n += l.w_lambda.as_ref().map_or(0, Linear::param_count);
            n += l.b_lambda.as_ref().map_or(0, Vec::len);
            n += l.w_gate_up.param_count() + l.w_down.param_count();
        }
        n += self.final_norm.len();
        let h = &self.head;
        n += h.pos_w.param_count() + h.pos_b.len();
        n += h.cond_pos.param_count() + h.root_proj_w.param_count() + h.root_b.len();
        n += h.root_out_w.as_ref().map_or(0, Linear::param_count);
        n += h.cond_aff_w1.param_count() + h.cond_aff_w2.param_count();
        n += h.excl_w.param_count() + h.excl_b.len();
        n += h.rep_w.param_count() + h.rep_b.len();
        n
    }
}
