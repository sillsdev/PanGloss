//! Pure-Rust universal transformer forward pass for `PGBASE1` v1 archives (optional QK-norm, interleaved RoPE, masked bidirectional attention, SwiGLU FFN, output heads).

use std::path::Path;

use super::format::{
    validate_pgbase1, validate_pgbase1_file, validate_tensors, PgBaseArchive, PgBaseConfig,
    PgBaseError,
};

/// One affix bundle attached to a token reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgBaseAffixInput {
    /// Universal feature indices into `emb.ufeat` (negative entries ignored, matching PyTorch).
    pub feat_ids: Vec<i64>,
    /// Universal slot class index into `emb.uslot`.
    pub slot_id: usize,
    /// Universal order bucket index into `emb.uord`.
    pub ord_id: usize,
    /// Whether this affix slot is active (`false` entries are skipped and excluded from `aff_cnt`).
    pub active: bool,
}

/// One token position input for [`PgBaseModel::forward`].
#[derive(Debug, Clone, PartialEq)]
pub struct PgBaseTokenInput {
    /// Semantic projection input vector of length `config.sem_dim`.
    pub sem_vec: Vec<f32>,
    /// Universal word POS index into `emb.upos`.
    pub upos_id: usize,
    /// Universal root POS index into `emb.root_upos`.
    pub root_upos_id: usize,
    /// Affix slots attached to this token.
    pub affixes: Vec<PgBaseAffixInput>,
    /// Whether this token participates as an attention key (`false` for padding).
    pub valid: bool,
    /// When `true`, replaces the token embedding with `emb.mask` (bypassing `emb.norm`).
    pub masked: bool,
}

/// Output tensors from [`PgBaseModel::forward`] for one sequence (row-major flattened `(seq_len, width)`).
#[derive(Debug, Clone, PartialEq)]
pub struct PgBaseSequenceOutput {
    pub seq_len: usize,
    /// Final normalized hidden states `(seq_len, d_model)`.
    pub hidden: Vec<f32>,
    /// Universal POS logits `(seq_len, n_upos)`.
    pub upos_logits: Vec<f32>,
    /// Universal feature logits `(seq_len, n_ufeat)`.
    pub ufeat_logits: Vec<f32>,
    /// Projected root query vectors `(seq_len, d_model)`.
    pub root_h: Vec<f32>,
}

struct PgBaseLayer {
    norm1: Vec<f32>,
    qkv: Vec<f32>,
    q_norm: Option<Vec<f32>>,
    k_norm: Option<Vec<f32>>,
    o_proj: Vec<f32>,
    norm2: Vec<f32>,
    w_gate_up: Vec<f32>,
    w_down: Vec<f32>,
}

/// Loaded `PGBASE1` v1 universal masked-morpheme transformer ready for pure-Rust inference.
pub struct PgBaseModel {
    config: PgBaseConfig,
    pub schema_digest: [u8; 32],
    w_sem_out: Vec<f32>,
    emb_upos: Vec<f32>,
    emb_root_upos: Vec<f32>,
    emb_ufeat: Vec<f32>,
    emb_uslot: Vec<f32>,
    emb_uord: Vec<f32>,
    emb_mask: Vec<f32>,
    emb_norm: Vec<f32>,
    layers: Vec<PgBaseLayer>,
    final_norm: Vec<f32>,
    head_root_proj_w: Vec<f32>,
    head_upos_w: Vec<f32>,
    head_upos_b: Vec<f32>,
    head_ufeat_w: Vec<f32>,
    head_ufeat_b: Vec<f32>,
}

impl PgBaseModel {
    /// Immutable view of the validated model configuration.
    #[inline]
    pub fn config(&self) -> &PgBaseConfig {
        &self.config
    }

    /// Strictly validate raw `PGBASE1` v1 bytes and build a runnable model.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, PgBaseError> {
        let archive = validate_pgbase1(bytes)?;
        Self::from_archive(&archive)
    }

    /// Read and strictly validate a `PGBASE1` v1 file from disk.
    pub fn from_file(path: impl AsRef<Path>) -> Result<Self, PgBaseError> {
        let archive = validate_pgbase1_file(path)?;
        Self::from_archive(&archive)
    }

    /// Construct a runnable model from a parsed archive (re-validates required tensor shapes).
    pub fn from_archive(archive: &PgBaseArchive) -> Result<Self, PgBaseError> {
        archive.config.validate()?;
        validate_tensors(&archive.config, &archive.tensors)?;

        let take = |name: &str| -> Result<Vec<f32>, PgBaseError> {
            archive
                .tensors
                .get(name)
                .map(|t| t.data.clone())
                .ok_or_else(|| PgBaseError::MissingTensor(name.to_owned()))
        };

        let mut layers = Vec::with_capacity(archive.config.n_layers);
        for i in 0..archive.config.n_layers {
            let p = format!("layer.{i}");
            let q_norm = if archive.config.qk_norm {
                Some(take(&format!("{p}.q_norm"))?)
            } else {
                None
            };
            let k_norm = if archive.config.qk_norm {
                Some(take(&format!("{p}.k_norm"))?)
            } else {
                None
            };
            layers.push(PgBaseLayer {
                norm1: take(&format!("{p}.norm1"))?,
                qkv: take(&format!("{p}.qkv"))?,
                q_norm,
                k_norm,
                o_proj: take(&format!("{p}.o_proj"))?,
                norm2: take(&format!("{p}.norm2"))?,
                w_gate_up: take(&format!("{p}.w_gate_up"))?,
                w_down: take(&format!("{p}.w_down"))?,
            });
        }

        Ok(Self {
            config: archive.config.clone(),
            schema_digest: archive.schema_digest,
            w_sem_out: take("emb.w_sem_out")?,
            emb_upos: take("emb.upos")?,
            emb_root_upos: take("emb.root_upos")?,
            emb_ufeat: take("emb.ufeat")?,
            emb_uslot: take("emb.uslot")?,
            emb_uord: take("emb.uord")?,
            emb_mask: take("emb.mask")?,
            emb_norm: take("emb.norm")?,
            layers,
            final_norm: take("final_norm")?,
            head_root_proj_w: take("head.root_proj_w")?,
            head_upos_w: take("head.upos_w")?,
            head_upos_b: take("head.upos_b")?,
            head_ufeat_w: take("head.ufeat_w")?,
            head_ufeat_b: take("head.ufeat_b")?,
        })
    }

    /// Run the universal transformer forward pass over a single sequence of tokens.
    pub fn forward(
        &self,
        tokens: &[PgBaseTokenInput],
    ) -> Result<PgBaseSequenceOutput, PgBaseError> {
        let c = &self.config;
        let seq_len = tokens.len();
        let d = c.d_model;
        let nh = c.n_heads;
        let hd = c.head_dim();
        let half_hd = hd / 2;
        let eps = c.norm_eps;
        let attn_scale = (hd as f32).sqrt().recip();

        if seq_len == 0 {
            return Ok(PgBaseSequenceOutput {
                seq_len: 0,
                hidden: Vec::new(),
                upos_logits: Vec::new(),
                ufeat_logits: Vec::new(),
                root_h: Vec::new(),
            });
        }
        if !tokens.iter().any(|t| t.valid) {
            return Err(PgBaseError::InvalidConfig(
                "sequence has no valid tokens (all valid_mask entries are false)".to_owned(),
            ));
        }

        // Validate indices and build initial embeddings.
        let mut x = vec![0.0f32; seq_len * d];
        let mut valid_mask = Vec::with_capacity(seq_len);
        for (t, tok) in tokens.iter().enumerate() {
            if tok.sem_vec.len() != c.sem_dim {
                return Err(PgBaseError::InvalidConfig(format!(
                    "token {t}: sem_vec length {} != sem_dim {}",
                    tok.sem_vec.len(),
                    c.sem_dim
                )));
            }
            if tok.upos_id >= c.n_upos {
                return Err(PgBaseError::InvalidConfig(format!(
                    "token {t}: upos_id {} >= n_upos {}",
                    tok.upos_id, c.n_upos
                )));
            }
            if tok.root_upos_id >= c.n_upos {
                return Err(PgBaseError::InvalidConfig(format!(
                    "token {t}: root_upos_id {} >= n_upos {}",
                    tok.root_upos_id, c.n_upos
                )));
            }
            valid_mask.push(tok.valid);

            let dst = &mut x[t * d..(t + 1) * d];
            if tok.masked {
                dst.copy_from_slice(&self.emb_mask);
                continue;
            }

            // e_root = W_sem_out @ sem_vec
            matvec_add(&self.w_sem_out, d, c.sem_dim, &tok.sem_vec, dst);
            add_row(dst, &self.emb_upos, tok.upos_id, d);
            add_row(dst, &self.emb_root_upos, tok.root_upos_id, d);

            let mut aff_sum = vec![0.0f32; d];
            let mut aff_cnt = 0usize;
            for (k, aff) in tok.affixes.iter().enumerate() {
                if !aff.active {
                    continue;
                }
                if aff.slot_id >= c.n_uslot {
                    return Err(PgBaseError::InvalidConfig(format!(
                        "token {t} affix {k}: slot_id {} >= n_uslot {}",
                        aff.slot_id, c.n_uslot
                    )));
                }
                if aff.ord_id >= c.n_uord {
                    return Err(PgBaseError::InvalidConfig(format!(
                        "token {t} affix {k}: ord_id {} >= n_uord {}",
                        aff.ord_id, c.n_uord
                    )));
                }
                for &fid in &aff.feat_ids {
                    if fid < 0 {
                        continue;
                    }
                    let fid_u = usize::try_from(fid).map_err(|_| {
                        PgBaseError::InvalidConfig(format!(
                            "token {t} affix {k}: feat_id {fid} does not fit in usize"
                        ))
                    })?;
                    if fid_u >= c.n_ufeat {
                        return Err(PgBaseError::InvalidConfig(format!(
                            "token {t} affix {k}: feat_id {fid} >= n_ufeat {}",
                            c.n_ufeat
                        )));
                    }
                    add_row(&mut aff_sum, &self.emb_ufeat, fid_u, d);
                }
                add_row(&mut aff_sum, &self.emb_uslot, aff.slot_id, d);
                add_row(&mut aff_sum, &self.emb_uord, aff.ord_id, d);
                aff_cnt += 1;
            }

            let inv_sqrt = (aff_cnt.max(1) as f32).sqrt().recip();
            for j in 0..d {
                dst[j] += aff_sum[j] * inv_sqrt;
            }
            rms_norm_inplace(dst, &self.emb_norm, eps);
        }

        // Precompute RoPE cos/sin table for 0..seq_len.
        let mut rope_cos = vec![0.0f32; seq_len * half_hd];
        let mut rope_sin = vec![0.0f32; seq_len * half_hd];
        for j in 0..half_hd {
            let exp = (2 * j) as f32 / (hd as f32);
            let inv_freq = c.rope_base.powf(-exp);
            for t in 0..seq_len {
                let angle = (t as f32) * inv_freq;
                rope_cos[t * half_hd + j] = angle.cos();
                rope_sin[t * half_hd + j] = angle.sin();
            }
        }

        // Scratch buffers reused across layers.
        let mut norm_buf = vec![0.0f32; seq_len * d];
        let mut qkv = vec![0.0f32; seq_len * 3 * d];
        let mut attn_out = vec![0.0f32; seq_len * d];
        let mut scores = vec![0.0f32; seq_len];
        let mut proj_out = vec![0.0f32; seq_len * d];
        let mut ffn_gu = vec![0.0f32; seq_len * 2 * c.d_ff];
        let mut ffn_act = vec![0.0f32; seq_len * c.d_ff];

        for layer in &self.layers {
            // Pre-attention RMSNorm.
            for t in 0..seq_len {
                rms_norm_row(
                    &x[t * d..(t + 1) * d],
                    &layer.norm1,
                    eps,
                    &mut norm_buf[t * d..(t + 1) * d],
                );
            }

            // Fused QKV projection.
            for t in 0..seq_len {
                matvec(
                    &layer.qkv,
                    3 * d,
                    d,
                    &norm_buf[t * d..(t + 1) * d],
                    &mut qkv[t * 3 * d..(t + 1) * 3 * d],
                );
            }

            // Optional QK-norm + interleaved RoPE.
            for t in 0..seq_len {
                let cos = &rope_cos[t * half_hd..(t + 1) * half_hd];
                let sin = &rope_sin[t * half_hd..(t + 1) * half_hd];
                let row = &mut qkv[t * 3 * d..(t + 1) * 3 * d];
                for h in 0..nh {
                    let qh = &mut row[h * hd..(h + 1) * hd];
                    if let Some(qn) = &layer.q_norm {
                        rms_norm_inplace(qh, qn, eps);
                    }
                    apply_rope_inplace(qh, cos, sin);

                    let k_off = d + h * hd;
                    let kh = &mut row[k_off..k_off + hd];
                    if let Some(kn) = &layer.k_norm {
                        rms_norm_inplace(kh, kn, eps);
                    }
                    apply_rope_inplace(kh, cos, sin);
                }
            }

            // Masked bidirectional self-attention.
            for t in 0..seq_len {
                let qt_base = t * 3 * d;
                for h in 0..nh {
                    let q = &qkv[qt_base + h * hd..qt_base + (h + 1) * hd];
                    for (s, &is_valid) in valid_mask.iter().enumerate() {
                        if is_valid {
                            let k_off = s * 3 * d + d + h * hd;
                            scores[s] = dot(q, &qkv[k_off..k_off + hd]) * attn_scale;
                        } else {
                            scores[s] = f32::NEG_INFINITY;
                        }
                    }
                    softmax_inplace(&mut scores);
                    let out_h = &mut attn_out[t * d + h * hd..t * d + (h + 1) * hd];
                    out_h.fill(0.0);
                    for (s, &w) in scores.iter().enumerate() {
                        if w == 0.0 {
                            continue;
                        }
                        let v_off = s * 3 * d + 2 * d + h * hd;
                        let vs = &qkv[v_off..v_off + hd];
                        for j in 0..hd {
                            out_h[j] += w * vs[j];
                        }
                    }
                }
            }

            // Output projection + residual.
            for t in 0..seq_len {
                matvec(
                    &layer.o_proj,
                    d,
                    d,
                    &attn_out[t * d..(t + 1) * d],
                    &mut proj_out[t * d..(t + 1) * d],
                );
            }
            for (dst, &src) in x.iter_mut().zip(proj_out.iter()) {
                *dst += src;
            }

            // Pre-FFN RMSNorm.
            for t in 0..seq_len {
                rms_norm_row(
                    &x[t * d..(t + 1) * d],
                    &layer.norm2,
                    eps,
                    &mut norm_buf[t * d..(t + 1) * d],
                );
            }

            // SwiGLU FFN: w_gate_up = [w1; w3], act = silu(w1 @ h2) * (w3 @ h2), out = w_down @ act.
            for t in 0..seq_len {
                let gu = &mut ffn_gu[t * 2 * c.d_ff..(t + 1) * 2 * c.d_ff];
                matvec(
                    &layer.w_gate_up,
                    2 * c.d_ff,
                    d,
                    &norm_buf[t * d..(t + 1) * d],
                    gu,
                );
                let act = &mut ffn_act[t * c.d_ff..(t + 1) * c.d_ff];
                let (w1, w3) = gu.split_at(c.d_ff);
                for j in 0..c.d_ff {
                    let g = w1[j];
                    let silu = g / (1.0 + (-g).exp());
                    act[j] = silu * w3[j];
                }
                matvec(
                    &layer.w_down,
                    d,
                    c.d_ff,
                    act,
                    &mut proj_out[t * d..(t + 1) * d],
                );
            }
            for (dst, &src) in x.iter_mut().zip(proj_out.iter()) {
                *dst += src;
            }
        }

        // Final RMSNorm.
        for t in 0..seq_len {
            rms_norm_inplace(&mut x[t * d..(t + 1) * d], &self.final_norm, eps);
        }

        // Output heads.
        let mut upos_logits = vec![0.0f32; seq_len * c.n_upos];
        let mut ufeat_logits = vec![0.0f32; seq_len * c.n_ufeat];
        let mut root_h = vec![0.0f32; seq_len * d];
        for t in 0..seq_len {
            let h_t = &x[t * d..(t + 1) * d];
            matvec_bias(
                &self.head_upos_w,
                &self.head_upos_b,
                c.n_upos,
                d,
                h_t,
                &mut upos_logits[t * c.n_upos..(t + 1) * c.n_upos],
            );
            matvec_bias(
                &self.head_ufeat_w,
                &self.head_ufeat_b,
                c.n_ufeat,
                d,
                h_t,
                &mut ufeat_logits[t * c.n_ufeat..(t + 1) * c.n_ufeat],
            );
            matvec(
                &self.head_root_proj_w,
                d,
                d,
                h_t,
                &mut root_h[t * d..(t + 1) * d],
            );
        }

        Ok(PgBaseSequenceOutput {
            seq_len,
            hidden: x,
            upos_logits,
            ufeat_logits,
            root_h,
        })
    }

    /// Run [`Self::forward`] independently on each sequence in a batch.
    pub fn forward_batch(
        &self,
        batch: &[Vec<PgBaseTokenInput>],
    ) -> Result<Vec<PgBaseSequenceOutput>, PgBaseError> {
        batch.iter().map(|seq| self.forward(seq)).collect()
    }
}

#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        sum += x * y;
    }
    sum
}

#[inline]
fn add_row(dst: &mut [f32], table: &[f32], row: usize, width: usize) {
    let src = &table[row * width..(row + 1) * width];
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s;
    }
}

fn matvec(w: &[f32], rows: usize, cols: usize, x: &[f32], out: &mut [f32]) {
    for r in 0..rows {
        out[r] = dot(&w[r * cols..(r + 1) * cols], x);
    }
}

fn matvec_add(w: &[f32], rows: usize, cols: usize, x: &[f32], out: &mut [f32]) {
    for r in 0..rows {
        out[r] += dot(&w[r * cols..(r + 1) * cols], x);
    }
}

fn matvec_bias(w: &[f32], b: &[f32], rows: usize, cols: usize, x: &[f32], out: &mut [f32]) {
    for r in 0..rows {
        out[r] = dot(&w[r * cols..(r + 1) * cols], x) + b[r];
    }
}

fn rms_norm_row(x: &[f32], weight: &[f32], eps: f32, out: &mut [f32]) {
    let n = x.len() as f32;
    let mut ss = 0.0f32;
    for &v in x {
        ss += v * v;
    }
    let inv = (ss / n + eps).sqrt().recip();
    for j in 0..x.len() {
        out[j] = x[j] * inv * weight[j];
    }
}

fn rms_norm_inplace(x: &mut [f32], weight: &[f32], eps: f32) {
    let n = x.len() as f32;
    let mut ss = 0.0f32;
    for &v in x.iter() {
        ss += v * v;
    }
    let inv = (ss / n + eps).sqrt().recip();
    for j in 0..x.len() {
        x[j] = x[j] * inv * weight[j];
    }
}

#[inline]
fn apply_rope_inplace(vec: &mut [f32], cos: &[f32], sin: &[f32]) {
    for j in 0..cos.len() {
        let c = cos[j];
        let s = sin[j];
        let x0 = vec[2 * j];
        let x1 = vec[2 * j + 1];
        vec[2 * j] = x0 * c - x1 * s;
        vec[2 * j + 1] = x0 * s + x1 * c;
    }
}

fn softmax_inplace(scores: &mut [f32]) {
    let mut max_v = f32::NEG_INFINITY;
    for &s in scores.iter() {
        if s > max_v {
            max_v = s;
        }
    }
    let mut sum = 0.0f32;
    for s in scores.iter_mut() {
        if *s == f32::NEG_INFINITY {
            *s = 0.0;
        } else {
            let e = (*s - max_v).exp();
            *s = e;
            sum += e;
        }
    }
    if sum > 0.0 {
        let inv = sum.recip();
        for s in scores.iter_mut() {
            *s *= inv;
        }
    }
}
