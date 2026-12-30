//! Full `d=192`, 4-layer bidirectional Transformer matching `S01` / `C43`:
//! - `RMSNorm`, interleaved `RoPE`, optional per-head `QK-Norm`
//! - Bidirectional Multi-Head Attention with optional Qwen3 headwise gate & Diff-Attn V2
//! - `SwiGLU` MLP + pre-LN residuals
//! - Factored Conditional Head (`pos -> root (weight-tied) -> excl / rep`) with either
//!   a 1-layer linear `cond_pos` projection or a 2-layer SiLU MLP (`cond_pos.0/2`).
//!
//! Zero heap allocations occur inside [`MorphLm::forward_backbone`] or
//! [`MorphLm::forward_full`] once [`Workspace`] is created.

use std::collections::BTreeMap;

use crate::format::{Archive, FormatError, ModelConfig, MorphLmError, TensorData, TensorRecord};
use crate::gemm::{matmul_f32, pad_stride_32, quantize_matrix_i8, Backend, PackedI8Matrix};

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
    fn forward_batch(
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

/// Conditioning block applied to `E_pos[pred_pos]` inside [`FactoredHead`].
#[derive(Clone, Debug)]
pub enum CondPos {
    /// 1-layer linear projection (`head.cond_pos_w`, or `cond_pos.weight` + optional `cond_pos.bias`).
    Linear {
        weight: Linear,
        bias: Option<Vec<f32>>,
    },
    /// 2-layer SiLU MLP matching `arch_tournament.py` (`cond_pos.0.weight[/bias]`, `cond_pos.2.weight[/bias]`).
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

#[derive(Clone, Debug)]
pub struct MorphLm {
    pub config: ModelConfig,
    pub inputs_stamp: u64,
    pub emb_root: Linear,
    pub emb_pos: Linear,
    pub emb_norm: Vec<f32>,
    pub layers: Vec<Layer>,
    pub final_norm: Vec<f32>,
    pub head: FactoredHead,
    rope_cos: Vec<f32>, // [max_seq_len * (head_dim / 2)]
    rope_sin: Vec<f32>,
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
    head_e_pos: Vec<f32>,
    head_buf1: Vec<f32>,
    head_buf2: Vec<f32>,
    head_aff_in: Vec<f32>,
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
        })
    }

    pub fn new(cfg: &ModelConfig) -> Self {
        Self::try_new(cfg).expect("invalid ModelConfig for Workspace")
    }
}

#[inline]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[inline]
fn silu(x: f32) -> f32 {
    x * sigmoid(x)
}

#[inline]
fn rms_norm_row(src: &[f32], weight: &[f32], eps: f32, dst: &mut [f32]) {
    let n = src.len();
    let mut sum_sq = 0.0f32;
    for &v in src {
        sum_sq += v * v;
    }
    let inv = (sum_sq / (n as f32) + eps).sqrt().recip();
    for i in 0..n {
        dst[i] = src[i] * inv * weight[i];
    }
}

#[inline]
fn rms_norm_inplace(x: &mut [f32], weight: &[f32], eps: f32) {
    let n = x.len();
    let mut sum_sq = 0.0f32;
    for &v in x.iter() {
        sum_sq += v * v;
    }
    let inv = (sum_sq / (n as f32) + eps).sqrt().recip();
    for i in 0..n {
        x[i] = x[i] * inv * weight[i];
    }
}

#[inline]
fn apply_rope_inplace(vec: &mut [f32], cos: &[f32], sin: &[f32]) {
    let pairs = cos.len();
    for j in 0..pairs {
        let c = cos[j];
        let s = sin[j];
        let x0 = vec[2 * j];
        let x1 = vec[2 * j + 1];
        vec[2 * j] = x0 * c - x1 * s;
        vec[2 * j + 1] = x0 * s + x1 * c;
    }
}

#[inline]
fn softmax_inplace(scores: &mut [f32]) {
    let mut max_v = f32::NEG_INFINITY;
    for &v in scores.iter() {
        if v > max_v {
            max_v = v;
        }
    }
    let mut sum = 0.0f32;
    for v in scores.iter_mut() {
        let e = (*v - max_v).exp();
        *v = e;
        sum += e;
    }
    let inv = sum.recip();
    for v in scores.iter_mut() {
        *v *= inv;
    }
}

#[inline]
fn argmax(xs: &[f32]) -> usize {
    let mut best_i = 0usize;
    let mut best_v = f32::NEG_INFINITY;
    for (i, &v) in xs.iter().enumerate() {
        if v > best_v {
            best_v = v;
            best_i = i;
        }
    }
    best_i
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

pub(crate) fn take_1d(
    arch: &Archive,
    name: &str,
    expected: usize,
) -> Result<Vec<f32>, FormatError> {
    let rec = arch
        .tensors
        .get(name)
        .ok_or_else(|| FormatError::MissingTensor(name.to_owned()))?;
    if rec.rows != expected || rec.cols != 1 {
        return Err(FormatError::ShapeMismatch {
            name: name.to_owned(),
            expected: (expected, 1),
            got: (rec.rows, rec.cols),
        });
    }
    match &rec.data {
        TensorData::F32(v) => {
            if v.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: f32 payload mismatch"
                )));
            }
            Ok(v.clone())
        }
        TensorData::I8PerRow { scales, data } => {
            if scales.len() != expected || data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: i8 payload mismatch"
                )));
            }
            Ok(data
                .iter()
                .zip(scales.iter())
                // Clamp -128 -> -127 to match PackedI8Matrix::from_raw_i8.
                .map(|(&q, &s)| (q.max(-127) as f32) * s)
                .collect())
        }
    }
}

fn take_opt_1d(
    arch: &Archive,
    name: &str,
    expected: usize,
) -> Result<Option<Vec<f32>>, FormatError> {
    if arch.tensors.contains_key(name) {
        Ok(Some(take_1d(arch, name, expected)?))
    } else {
        Ok(None)
    }
}

pub(crate) fn take_linear(
    arch: &Archive,
    name: &str,
    rows: usize,
    cols: usize,
    precision: Precision,
) -> Result<Linear, FormatError> {
    let rec = arch
        .tensors
        .get(name)
        .ok_or_else(|| FormatError::MissingTensor(name.to_owned()))?;
    if rec.rows != rows || rec.cols != cols {
        return Err(FormatError::ShapeMismatch {
            name: name.to_owned(),
            expected: (rows, cols),
            got: (rec.rows, rec.cols),
        });
    }
    match (&rec.data, precision) {
        (TensorData::I8PerRow { scales, data }, Precision::I8) => {
            let expected = rows
                .checked_mul(cols)
                .ok_or_else(|| FormatError::InvalidShape(name.to_owned()))?;
            if scales.len() != rows || data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: i8 payload mismatch"
                )));
            }
            Ok(Linear::I8(PackedI8Matrix::from_raw_i8(
                rows,
                cols,
                data,
                scales.clone(),
            )))
        }
        (TensorData::I8PerRow { scales, data }, Precision::F32) => {
            let expected = rows
                .checked_mul(cols)
                .ok_or_else(|| FormatError::InvalidShape(name.to_owned()))?;
            if scales.len() != rows || data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: i8 payload mismatch"
                )));
            }
            let mut w = Vec::with_capacity(expected);
            for r in 0..rows {
                let s = scales[r];
                for &q in &data[r * cols..(r + 1) * cols] {
                    // Clamp -128 -> -127 to match PackedI8Matrix::from_raw_i8.
                    w.push((q.max(-127) as f32) * s);
                }
            }
            Ok(Linear::F32 {
                rows,
                cols,
                weight: w,
            })
        }
        (TensorData::F32(w), Precision::I8) => {
            let expected = rows
                .checked_mul(cols)
                .ok_or_else(|| FormatError::InvalidShape(name.to_owned()))?;
            if w.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: f32 payload mismatch"
                )));
            }
            Ok(Linear::I8(PackedI8Matrix::from_f32(rows, cols, w)))
        }
        (TensorData::F32(w), Precision::F32) => {
            let expected = rows
                .checked_mul(cols)
                .ok_or_else(|| FormatError::InvalidShape(name.to_owned()))?;
            if w.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "{name}: f32 payload mismatch"
                )));
            }
            Ok(Linear::F32 {
                rows,
                cols,
                weight: w.clone(),
            })
        }
    }
}

fn take_cond_pos(arch: &Archive, d: usize, precision: Precision) -> Result<CondPos, FormatError> {
    if arch.tensors.contains_key("cond_pos.0.weight") {
        let w1 = take_linear(arch, "cond_pos.0.weight", d, d, precision)?;
        let b1 = take_opt_1d(arch, "cond_pos.0.bias", d)?;
        let w2 = take_linear(arch, "cond_pos.2.weight", d, d, precision)?;
        let b2 = take_opt_1d(arch, "cond_pos.2.bias", d)?;
        return Ok(CondPos::Mlp2 { w1, b1, w2, b2 });
    }
    if arch.tensors.contains_key("head.cond_pos.0.weight") {
        let w1 = take_linear(arch, "head.cond_pos.0.weight", d, d, precision)?;
        let b1 = take_opt_1d(arch, "head.cond_pos.0.bias", d)?;
        let w2 = take_linear(arch, "head.cond_pos.2.weight", d, d, precision)?;
        let b2 = take_opt_1d(arch, "head.cond_pos.2.bias", d)?;
        return Ok(CondPos::Mlp2 { w1, b1, w2, b2 });
    }
    if arch.tensors.contains_key("cond_pos.weight") {
        let weight = take_linear(arch, "cond_pos.weight", d, d, precision)?;
        let bias = take_opt_1d(arch, "cond_pos.bias", d)?;
        return Ok(CondPos::Linear { weight, bias });
    }
    if arch.tensors.contains_key("head.cond_pos.weight") {
        let weight = take_linear(arch, "head.cond_pos.weight", d, d, precision)?;
        let bias = take_opt_1d(arch, "head.cond_pos.bias", d)?;
        return Ok(CondPos::Linear { weight, bias });
    }
    let weight = take_linear(arch, "head.cond_pos_w", d, d, precision)?;
    Ok(CondPos::Linear { weight, bias: None })
}

fn vec_record(v: &[f32]) -> TensorRecord {
    TensorRecord {
        ndim: 1,
        rows: v.len(),
        cols: 1,
        data: TensorData::F32(v.to_vec()),
    }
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
    /// Load from a `PGMLM1` binary archive with the requested runtime precision.
    pub fn from_archive(arch: &Archive, precision: Precision) -> Result<Self, MorphLmError> {
        let c = &arch.config;
        c.validate()?;
        let d = c.d_model;
        let hd = c.head_dim();
        let qkv_dim = c.try_qkv_dim()?;

        let emb_root = take_linear(arch, "emb.root", c.n_roots, d, precision)?;
        let emb_pos = take_linear(arch, "emb.pos", c.n_pos, d, precision)?;
        let emb_norm = take_1d(arch, "emb.norm", d)?;

        let mut layers = Vec::with_capacity(c.n_layers);
        for l in 0..c.n_layers {
            let p = format!("layer.{l}");
            let norm1 = take_1d(arch, &format!("{p}.norm1"), d)?;
            let qkv = take_linear(arch, &format!("{p}.qkv"), qkv_dim, d, precision)?;
            let q_norm = if c.qk_norm {
                Some(take_1d(arch, &format!("{p}.q_norm"), hd)?)
            } else {
                None
            };
            let k_norm = if c.qk_norm {
                Some(take_1d(arch, &format!("{p}.k_norm"), hd)?)
            } else {
                None
            };
            let w_gate = if c.attn_gate {
                Some(take_linear(
                    arch,
                    &format!("{p}.w_gate"),
                    c.n_heads,
                    d,
                    precision,
                )?)
            } else {
                None
            };
            let b_gate = if c.attn_gate {
                Some(take_1d(arch, &format!("{p}.b_gate"), c.n_heads)?)
            } else {
                None
            };
            let w_lambda = if c.diff_attn {
                Some(take_linear(
                    arch,
                    &format!("{p}.w_lambda"),
                    c.n_heads,
                    d,
                    precision,
                )?)
            } else {
                None
            };
            let b_lambda = if c.diff_attn {
                Some(take_1d(arch, &format!("{p}.b_lambda"), c.n_heads)?)
            } else {
                None
            };
            let o_proj = take_linear(arch, &format!("{p}.o_proj"), d, d, precision)?;
            let norm2 = take_1d(arch, &format!("{p}.norm2"), d)?;
            let w_gate_up = take_linear(arch, &format!("{p}.w_gate_up"), 2 * c.d_ff, d, precision)?;
            let w_down = take_linear(arch, &format!("{p}.w_down"), d, c.d_ff, precision)?;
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

        let final_norm = take_1d(arch, "final_norm", d)?;

        let head = FactoredHead {
            pos_w: take_linear(arch, "head.pos_w", c.n_pos, d, precision)?,
            pos_b: take_1d(arch, "head.pos_b", c.n_pos)?,
            cond_pos: take_cond_pos(arch, d, precision)?,
            root_proj_w: take_linear(arch, "head.root_proj_w", d, d, precision)?,
            root_b: take_1d(arch, "head.root_b", c.n_roots)?,
            root_out_w: if c.tie_root_out {
                None
            } else {
                Some(take_linear(
                    arch,
                    "head.root_out_w",
                    c.n_roots,
                    d,
                    precision,
                )?)
            },
            cond_aff_w1: take_linear(arch, "head.cond_aff_w1", d, 2 * d, precision)?,
            cond_aff_w2: take_linear(arch, "head.cond_aff_w2", d, d, precision)?,
            excl_w: take_linear(arch, "head.excl_w", c.n_excl_logits, d, precision)?,
            excl_b: take_1d(arch, "head.excl_b", c.n_excl_logits)?,
            rep_w: take_linear(arch, "head.rep_w", c.n_rep, d, precision)?,
            rep_b: take_1d(arch, "head.rep_b", c.n_rep)?,
        };

        let (rope_cos, rope_sin) = build_rope_cache(c.max_seq_len, hd, c.rope_base);
        Ok(Self {
            config: c.clone(),
            inputs_stamp: arch.inputs_stamp,
            emb_root,
            emb_pos,
            emb_norm,
            layers,
            final_norm,
            head,
            rope_cos,
            rope_sin,
        })
    }

    /// Load a `PGMLM1` binary archive with default `I8` runtime precision.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MorphLmError> {
        Self::from_bytes_with_precision(bytes, Precision::I8)
    }

    /// Load a `PGMLM1` binary archive with an explicit runtime [`Precision`].
    pub fn from_bytes_with_precision(
        bytes: &[u8],
        precision: Precision,
    ) -> Result<Self, MorphLmError> {
        let arch = Archive::from_bytes(bytes)?;
        Self::from_archive(&arch, precision)
    }

    /// Grammar/schema stamp recorded in the loaded model header.
    #[inline]
    pub fn inputs_stamp(&self) -> u64 {
        self.inputs_stamp
    }

    pub fn to_archive(&self, quantize: bool) -> Archive {
        let mut tensors = BTreeMap::new();
        tensors.insert("emb.root".to_owned(), self.emb_root.to_record(quantize));
        tensors.insert("emb.pos".to_owned(), self.emb_pos.to_record(quantize));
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
            inputs_stamp: self.inputs_stamp,
            tensors,
        }
    }

    pub fn to_bytes(&self, quantize: bool) -> Vec<u8> {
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
        let stamp = config.compute_stamp();
        Self {
            config,
            inputs_stamp: stamp,
            emb_root,
            emb_pos,
            emb_norm,
            layers,
            final_norm: vec![1.0; d],
            head,
            rope_cos,
            rope_sin,
        }
    }

    pub fn param_count(&self) -> usize {
        let mut n = self.emb_root.param_count() + self.emb_pos.param_count() + self.emb_norm.len();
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

    /// Run the bidirectional Transformer backbone (`[seq_len, d_model]`), writing the final
    /// normalized hidden states to `ws.x[..seq_len * d_model]`.
    pub fn forward_backbone(
        &self,
        root_ids: &[usize],
        pos_ids: &[usize],
        ws: &mut Workspace,
        backend: Backend,
    ) {
        let seq_len = root_ids.len();
        assert_eq!(seq_len, pos_ids.len());
        assert!(seq_len <= ws.max_len && seq_len <= self.config.max_seq_len);

        let c = &self.config;
        let d = c.d_model;
        let nh = c.n_heads;
        let qh = c.q_heads();
        let hd = c.head_dim();
        let half_hd = hd / 2;
        let q_dim = qh * hd;
        let kv_dim = nh * hd;
        let qkv_dim = q_dim + 2 * kv_dim;
        let scale = (hd as f32).sqrt().recip();
        let eps = c.norm_eps;
        let d_stride = pad_stride_32(d);
        let ffn_stride = pad_stride_32(c.d_ff);

        // 1. Token embedding lookup + RMSNorm
        for t in 0..seq_len {
            let dst = &mut ws.x[t * d..(t + 1) * d];
            self.emb_root.dequant_row_into(root_ids[t], dst);
            self.emb_pos.add_dequant_row_into(pos_ids[t], dst);
            rms_norm_inplace(dst, &self.emb_norm, eps);
        }

        // 2. Transformer blocks
        for layer in &self.layers {
            // Pre-attention RMSNorm
            for t in 0..seq_len {
                rms_norm_row(
                    &ws.x[t * d..(t + 1) * d],
                    &layer.norm1,
                    eps,
                    &mut ws.norm_buf[t * d..(t + 1) * d],
                );
            }

            // Dynamic per-token quantization (shared by qkv, w_gate, w_lambda!)
            if matches!(layer.qkv, Linear::I8(_)) {
                quantize_matrix_i8(
                    &ws.norm_buf[..seq_len * d],
                    seq_len,
                    d,
                    d_stride,
                    &mut ws.x_q[..seq_len * d_stride],
                    &mut ws.x_scales[..seq_len],
                );
            }

            // Fused QKV projection
            layer.qkv.forward_batch(
                &ws.norm_buf[..seq_len * d],
                &ws.x_q[..seq_len * d_stride],
                &ws.x_scales[..seq_len],
                d_stride,
                seq_len,
                None,
                &mut ws.qkv[..seq_len * qkv_dim],
                backend,
            );

            // Optional Qwen3 headwise gate & Diff-Attn V2 lambda
            if let Some(wg) = &layer.w_gate {
                wg.forward_batch(
                    &ws.norm_buf[..seq_len * d],
                    &ws.x_q[..seq_len * d_stride],
                    &ws.x_scales[..seq_len],
                    d_stride,
                    seq_len,
                    layer.b_gate.as_deref(),
                    &mut ws.gate_buf[..seq_len * nh],
                    backend,
                );
                for g in &mut ws.gate_buf[..seq_len * nh] {
                    *g = sigmoid(*g);
                }
            }
            if let Some(wl) = &layer.w_lambda {
                wl.forward_batch(
                    &ws.norm_buf[..seq_len * d],
                    &ws.x_q[..seq_len * d_stride],
                    &ws.x_scales[..seq_len],
                    d_stride,
                    seq_len,
                    layer.b_lambda.as_deref(),
                    &mut ws.lambda_buf[..seq_len * nh],
                    backend,
                );
                for lam in &mut ws.lambda_buf[..seq_len * nh] {
                    *lam = sigmoid(*lam);
                }
            }

            // QK-Norm + interleaved RoPE
            for t in 0..seq_len {
                let cos = &self.rope_cos[t * half_hd..(t + 1) * half_hd];
                let sin = &self.rope_sin[t * half_hd..(t + 1) * half_hd];
                let row = &mut ws.qkv[t * qkv_dim..(t + 1) * qkv_dim];
                for h in 0..qh {
                    let qh_slice = &mut row[h * hd..(h + 1) * hd];
                    if let Some(qn) = &layer.q_norm {
                        rms_norm_inplace(qh_slice, qn, eps);
                    }
                    apply_rope_inplace(qh_slice, cos, sin);
                }
                for h in 0..nh {
                    let off = q_dim + h * hd;
                    let kh_slice = &mut row[off..off + hd];
                    if let Some(kn) = &layer.k_norm {
                        rms_norm_inplace(kh_slice, kn, eps);
                    }
                    apply_rope_inplace(kh_slice, cos, sin);
                }
            }

            // Bidirectional attention
            if c.diff_attn {
                for t in 0..seq_len {
                    let qt_base = t * qkv_dim;
                    for h in 0..nh {
                        let q1 = &ws.qkv[qt_base + (2 * h) * hd..qt_base + (2 * h + 1) * hd];
                        let q2 = &ws.qkv[qt_base + (2 * h + 1) * hd..qt_base + (2 * h + 2) * hd];
                        for s in 0..seq_len {
                            let k_off = s * qkv_dim + q_dim + h * hd;
                            let ks = &ws.qkv[k_off..k_off + hd];
                            let mut dot1 = 0.0f32;
                            let mut dot2 = 0.0f32;
                            for j in 0..hd {
                                dot1 += q1[j] * ks[j];
                                dot2 += q2[j] * ks[j];
                            }
                            ws.scores1[s] = dot1 * scale;
                            ws.scores2[s] = dot2 * scale;
                        }
                        softmax_inplace(&mut ws.scores1[..seq_len]);
                        softmax_inplace(&mut ws.scores2[..seq_len]);
                        let lam = ws.lambda_buf[t * nh + h];
                        let gate = if c.attn_gate {
                            ws.gate_buf[t * nh + h]
                        } else {
                            1.0
                        };
                        let out_h = &mut ws.attn_out[t * d + h * hd..t * d + (h + 1) * hd];
                        out_h.fill(0.0);
                        for s in 0..seq_len {
                            let w = (ws.scores1[s] - lam * ws.scores2[s]) * gate;
                            let v_off = s * qkv_dim + q_dim + kv_dim + h * hd;
                            let vs = &ws.qkv[v_off..v_off + hd];
                            for j in 0..hd {
                                out_h[j] += w * vs[j];
                            }
                        }
                    }
                }
            } else {
                for t in 0..seq_len {
                    let qt_base = t * qkv_dim;
                    for h in 0..nh {
                        let q = &ws.qkv[qt_base + h * hd..qt_base + (h + 1) * hd];
                        for s in 0..seq_len {
                            let k_off = s * qkv_dim + q_dim + h * hd;
                            let ks = &ws.qkv[k_off..k_off + hd];
                            let mut dot = 0.0f32;
                            for j in 0..hd {
                                dot += q[j] * ks[j];
                            }
                            ws.scores1[s] = dot * scale;
                        }
                        softmax_inplace(&mut ws.scores1[..seq_len]);
                        let gate = if c.attn_gate {
                            ws.gate_buf[t * nh + h]
                        } else {
                            1.0
                        };
                        let out_h = &mut ws.attn_out[t * d + h * hd..t * d + (h + 1) * hd];
                        out_h.fill(0.0);
                        for s in 0..seq_len {
                            let w = ws.scores1[s] * gate;
                            let v_off = s * qkv_dim + q_dim + kv_dim + h * hd;
                            let vs = &ws.qkv[v_off..v_off + hd];
                            for j in 0..hd {
                                out_h[j] += w * vs[j];
                            }
                        }
                    }
                }
            }

            // O projection + residual
            if matches!(layer.o_proj, Linear::I8(_)) {
                quantize_matrix_i8(
                    &ws.attn_out[..seq_len * d],
                    seq_len,
                    d,
                    d_stride,
                    &mut ws.x_q[..seq_len * d_stride],
                    &mut ws.x_scales[..seq_len],
                );
            }
            layer.o_proj.forward_batch(
                &ws.attn_out[..seq_len * d],
                &ws.x_q[..seq_len * d_stride],
                &ws.x_scales[..seq_len],
                d_stride,
                seq_len,
                None,
                &mut ws.proj_out[..seq_len * d],
                backend,
            );
            for i in 0..(seq_len * d) {
                ws.x[i] += ws.proj_out[i];
            }

            // Pre-FFN RMSNorm
            for t in 0..seq_len {
                rms_norm_row(
                    &ws.x[t * d..(t + 1) * d],
                    &layer.norm2,
                    eps,
                    &mut ws.norm_buf[t * d..(t + 1) * d],
                );
            }

            // SwiGLU FFN: fused w_gate_up -> silu(g) * u -> w_down
            if matches!(layer.w_gate_up, Linear::I8(_)) {
                quantize_matrix_i8(
                    &ws.norm_buf[..seq_len * d],
                    seq_len,
                    d,
                    d_stride,
                    &mut ws.x_q[..seq_len * d_stride],
                    &mut ws.x_scales[..seq_len],
                );
            }
            let gu_dim = 2 * c.d_ff;
            layer.w_gate_up.forward_batch(
                &ws.norm_buf[..seq_len * d],
                &ws.x_q[..seq_len * d_stride],
                &ws.x_scales[..seq_len],
                d_stride,
                seq_len,
                None,
                &mut ws.ffn_gu[..seq_len * gu_dim],
                backend,
            );
            for t in 0..seq_len {
                let gu = &ws.ffn_gu[t * gu_dim..(t + 1) * gu_dim];
                let act = &mut ws.ffn_act[t * c.d_ff..(t + 1) * c.d_ff];
                for j in 0..c.d_ff {
                    act[j] = silu(gu[j]) * gu[c.d_ff + j];
                }
            }
            if matches!(layer.w_down, Linear::I8(_)) {
                quantize_matrix_i8(
                    &ws.ffn_act[..seq_len * c.d_ff],
                    seq_len,
                    c.d_ff,
                    ffn_stride,
                    &mut ws.x_q[..seq_len * ffn_stride],
                    &mut ws.x_scales[..seq_len],
                );
            }
            layer.w_down.forward_batch(
                &ws.ffn_act[..seq_len * c.d_ff],
                &ws.x_q[..seq_len * ffn_stride],
                &ws.x_scales[..seq_len],
                ffn_stride,
                seq_len,
                None,
                &mut ws.proj_out[..seq_len * d],
                backend,
            );
            for i in 0..(seq_len * d) {
                ws.x[i] += ws.proj_out[i];
            }
        }

        // 3. Final RMSNorm
        for t in 0..seq_len {
            rms_norm_inplace(&mut ws.x[t * d..(t + 1) * d], &self.final_norm, eps);
        }
    }

    /// Run backbone + Factored Conditional Head (`pos -> root -> excl / rep`).
    ///
    /// Optional `force_pos` and `force_root` slices allow teacher-forced parity comparison
    /// against PyTorch regardless of borderline argmax flips.
    pub fn forward_full(
        &self,
        root_ids: &[usize],
        pos_ids: &[usize],
        force_pos: Option<&[usize]>,
        force_root: Option<&[usize]>,
        ws: &mut Workspace,
        backend: Backend,
    ) {
        self.forward_backbone(root_ids, pos_ids, ws, backend);
        self.forward_head(root_ids.len(), force_pos, force_root, ws, backend);
    }

    /// Run only the Factored Conditional Head assuming `ws.x[..seq_len * d_model]` holds `h_final`.
    pub fn forward_head(
        &self,
        seq_len: usize,
        force_pos: Option<&[usize]>,
        force_root: Option<&[usize]>,
        ws: &mut Workspace,
        backend: Backend,
    ) {
        let c = &self.config;
        let d = c.d_model;
        let d_stride = pad_stride_32(d);
        let h = &self.head;
        let root_out = h.root_out_w.as_ref().unwrap_or(&self.emb_root);

        // Step 1: POS logits batched over all tokens
        if matches!(h.pos_w, Linear::I8(_)) {
            quantize_matrix_i8(
                &ws.x[..seq_len * d],
                seq_len,
                d,
                d_stride,
                &mut ws.x_q[..seq_len * d_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        h.pos_w.forward_batch(
            &ws.x[..seq_len * d],
            &ws.x_q[..seq_len * d_stride],
            &ws.x_scales[..seq_len],
            d_stride,
            seq_len,
            Some(&h.pos_b),
            &mut ws.pos_logits[..seq_len * c.n_pos],
            backend,
        );

        let d2_stride = pad_stride_32(2 * d);

        // Step 2 (batched): h_root = h_final + cond_pos(E_pos[pred_pos]) -> root_proj -> tied E_root^T
        for t in 0..seq_len {
            let p_logits = &ws.pos_logits[t * c.n_pos..(t + 1) * c.n_pos];
            let p = force_pos.map_or_else(|| argmax(p_logits), |fp| fp[t]);
            ws.pred_pos[t] = p;
            self.emb_pos
                .dequant_row_into(p, &mut ws.head_e_pos[t * d..(t + 1) * d]);
        }
        match &h.cond_pos {
            CondPos::Linear { weight, bias } => {
                if matches!(weight, Linear::I8(_)) {
                    quantize_matrix_i8(
                        &ws.head_e_pos[..seq_len * d],
                        seq_len,
                        d,
                        d_stride,
                        &mut ws.x_q[..seq_len * d_stride],
                        &mut ws.x_scales[..seq_len],
                    );
                }
                weight.forward_batch(
                    &ws.head_e_pos[..seq_len * d],
                    &ws.x_q[..seq_len * d_stride],
                    &ws.x_scales[..seq_len],
                    d_stride,
                    seq_len,
                    bias.as_deref(),
                    &mut ws.head_buf1[..seq_len * d],
                    backend,
                );
            }
            CondPos::Mlp2 { w1, b1, w2, b2 } => {
                if matches!(w1, Linear::I8(_)) {
                    quantize_matrix_i8(
                        &ws.head_e_pos[..seq_len * d],
                        seq_len,
                        d,
                        d_stride,
                        &mut ws.x_q[..seq_len * d_stride],
                        &mut ws.x_scales[..seq_len],
                    );
                }
                w1.forward_batch(
                    &ws.head_e_pos[..seq_len * d],
                    &ws.x_q[..seq_len * d_stride],
                    &ws.x_scales[..seq_len],
                    d_stride,
                    seq_len,
                    b1.as_deref(),
                    &mut ws.head_buf2[..seq_len * d],
                    backend,
                );
                for v in &mut ws.head_buf2[..seq_len * d] {
                    *v = silu(*v);
                }
                if matches!(w2, Linear::I8(_)) {
                    quantize_matrix_i8(
                        &ws.head_buf2[..seq_len * d],
                        seq_len,
                        d,
                        d_stride,
                        &mut ws.x_q[..seq_len * d_stride],
                        &mut ws.x_scales[..seq_len],
                    );
                }
                w2.forward_batch(
                    &ws.head_buf2[..seq_len * d],
                    &ws.x_q[..seq_len * d_stride],
                    &ws.x_scales[..seq_len],
                    d_stride,
                    seq_len,
                    b2.as_deref(),
                    &mut ws.head_buf1[..seq_len * d],
                    backend,
                );
            }
        }
        for i in 0..(seq_len * d) {
            ws.head_buf1[i] += ws.x[i];
        }
        if matches!(h.root_proj_w, Linear::I8(_)) {
            quantize_matrix_i8(
                &ws.head_buf1[..seq_len * d],
                seq_len,
                d,
                d_stride,
                &mut ws.x_q[..seq_len * d_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        h.root_proj_w.forward_batch(
            &ws.head_buf1[..seq_len * d],
            &ws.x_q[..seq_len * d_stride],
            &ws.x_scales[..seq_len],
            d_stride,
            seq_len,
            None,
            &mut ws.head_buf2[..seq_len * d],
            backend,
        );
        if matches!(root_out, Linear::I8(_)) {
            quantize_matrix_i8(
                &ws.head_buf2[..seq_len * d],
                seq_len,
                d,
                d_stride,
                &mut ws.x_q[..seq_len * d_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        root_out.forward_batch(
            &ws.head_buf2[..seq_len * d],
            &ws.x_q[..seq_len * d_stride],
            &ws.x_scales[..seq_len],
            d_stride,
            seq_len,
            Some(&h.root_b),
            &mut ws.root_logits[..seq_len * c.n_roots],
            backend,
        );

        // Step 3 (batched): h_aff = h_final + W2(SiLU(W1([E_pos[p], E_root[r]]))) -> excl, rep
        for t in 0..seq_len {
            let r_logits = &ws.root_logits[t * c.n_roots..(t + 1) * c.n_roots];
            let r = force_root.map_or_else(|| argmax(r_logits), |fr| fr[t]);
            ws.pred_root[t] = r;
            let dst = &mut ws.head_aff_in[t * 2 * d..(t + 1) * 2 * d];
            dst[..d].copy_from_slice(&ws.head_e_pos[t * d..(t + 1) * d]);
            self.emb_root.dequant_row_into(r, &mut dst[d..2 * d]);
        }
        if matches!(h.cond_aff_w1, Linear::I8(_)) {
            quantize_matrix_i8(
                &ws.head_aff_in[..seq_len * 2 * d],
                seq_len,
                2 * d,
                d2_stride,
                &mut ws.x_q[..seq_len * d2_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        h.cond_aff_w1.forward_batch(
            &ws.head_aff_in[..seq_len * 2 * d],
            &ws.x_q[..seq_len * d2_stride],
            &ws.x_scales[..seq_len],
            d2_stride,
            seq_len,
            None,
            &mut ws.head_buf1[..seq_len * d],
            backend,
        );
        for v in &mut ws.head_buf1[..seq_len * d] {
            *v = silu(*v);
        }
        if matches!(h.cond_aff_w2, Linear::I8(_)) {
            quantize_matrix_i8(
                &ws.head_buf1[..seq_len * d],
                seq_len,
                d,
                d_stride,
                &mut ws.x_q[..seq_len * d_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        h.cond_aff_w2.forward_batch(
            &ws.head_buf1[..seq_len * d],
            &ws.x_q[..seq_len * d_stride],
            &ws.x_scales[..seq_len],
            d_stride,
            seq_len,
            None,
            &mut ws.head_buf2[..seq_len * d],
            backend,
        );
        for i in 0..(seq_len * d) {
            ws.head_buf2[i] += ws.x[i];
        }
        if matches!(h.excl_w, Linear::I8(_)) || matches!(h.rep_w, Linear::I8(_)) {
            quantize_matrix_i8(
                &ws.head_buf2[..seq_len * d],
                seq_len,
                d,
                d_stride,
                &mut ws.x_q[..seq_len * d_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        h.excl_w.forward_batch(
            &ws.head_buf2[..seq_len * d],
            &ws.x_q[..seq_len * d_stride],
            &ws.x_scales[..seq_len],
            d_stride,
            seq_len,
            Some(&h.excl_b),
            &mut ws.excl_logits[..seq_len * c.n_excl_logits],
            backend,
        );
        h.rep_w.forward_batch(
            &ws.head_buf2[..seq_len * d],
            &ws.x_q[..seq_len * d_stride],
            &ws.x_scales[..seq_len],
            d_stride,
            seq_len,
            Some(&h.rep_b),
            &mut ws.rep_logits[..seq_len * c.n_rep],
            backend,
        );
    }
}
