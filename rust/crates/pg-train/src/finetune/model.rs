//! `TargetC43` exact forward/backward pass and ADR 0003 anchored AdamW optimizer.

use pg_morphlm::ModelConfig;

use crate::pgbase1::{CollapseError, CollapsedTargetModel, CollapsedTensor};

use super::ops::{
    apply_rope_backward_inplace, apply_rope_inplace, bce_with_logits_backward,
    cross_entropy_backward, dot, matvec, matvec_backward, matvec_bias, rms_norm_backward,
    rms_norm_forward, silu, silu_deriv, softmax, softmax_backward_add,
};
use super::params::TargetParams;
use super::{FinetuneConfig, FinetuneError, TargetSequence};

/// Cached activations for one Transformer layer during backward pass.
struct LayerCache {
    x_in: Vec<f32>,
    inv1: Vec<f32>,
    h1: Vec<f32>,
    qkv_raw: Vec<f32>,
    q_inv: Vec<f32>,
    k_inv: Vec<f32>,
    q_rot: Vec<f32>,
    k_rot: Vec<f32>,
    attn_probs: Vec<f32>,
    attn_out: Vec<f32>,
    x_mid: Vec<f32>,
    inv2: Vec<f32>,
    h2: Vec<f32>,
    ffn_gu: Vec<f32>,
    ffn_act: Vec<f32>,
}

/// Cached sequence activations needed for exact backprop.
struct SeqCache {
    emb_raw: Vec<f32>,
    emb_inv: Vec<f32>,
    layer_caches: Vec<LayerCache>,
    x_pre_final: Vec<f32>,
    final_inv: Vec<f32>,
    h_final: Vec<f32>,
    rope_cos: Vec<f32>,
    rope_sin: Vec<f32>,
}

/// Trainable `TargetC43` model with frozen collapsed anchor `theta_0` and AdamW state.
pub struct TrainableTargetModel {
    pub config: ModelConfig,
    pub excl_slices: Vec<(usize, usize)>,
    pub params: TargetParams,
    pub grads: TargetParams,
    init_root: Vec<f32>,
    init_morph: Vec<f32>,
    m1: TargetParams,
    m2: TargetParams,
    adam_step: u64,
    stats_template: crate::pgbase1::CollapseStats,
}

impl TrainableTargetModel {
    /// Construct from a `CollapsedTargetModel` and its exclusive slot slices.
    pub fn from_collapsed(
        model: &CollapsedTargetModel,
        excl_slices: Vec<(usize, usize)>,
    ) -> Result<Self, FinetuneError> {
        if model.config.attn_gate || model.config.diff_attn || !model.config.tie_root_out {
            return Err(FinetuneError::InvalidConfig(
                "ADR 0003 fine-tuning requires tie_root_out=true, attn_gate=false, diff_attn=false"
                    .to_owned(),
            ));
        }
        model.config.validate()?;
        validate_excl_slices(&excl_slices, model.config.n_excl_logits)?;
        let params = TargetParams::from_collapsed(model)?;
        let grads = params.zeros_like();
        let m1 = params.zeros_like();
        let m2 = params.zeros_like();
        let init_root = params.emb_root.clone();
        let init_morph = params.emb_morph.clone();
        Ok(Self {
            config: model.config.clone(),
            excl_slices,
            params,
            grads,
            init_root,
            init_morph,
            m1,
            m2,
            adam_step: 0,
            stats_template: model.stats,
        })
    }

    /// Export current parameters back to a `CollapsedTargetModel` ready for `PGMLM1` v1 export.
    pub fn to_collapsed_model(&self) -> Result<CollapsedTargetModel, CollapseError> {
        let c = &self.config;
        let d = c.d_model;
        let mut tensors = std::collections::BTreeMap::new();
        let mut ins = |ndim: u8, name: &str, rows: usize, cols: usize, data: &[f32]| {
            tensors.insert(
                name.to_owned(),
                CollapsedTensor {
                    ndim,
                    rows,
                    cols,
                    data: data.to_vec(),
                },
            );
        };
        ins(2, "emb.root", c.n_roots, d, &self.params.emb_root);
        ins(2, "emb.pos", c.n_pos, d, &self.params.emb_pos);
        ins(
            2,
            "emb.root_pos",
            c.n_root_pos,
            d,
            &self.params.emb_root_pos,
        );
        if c.n_morph > 0 {
            ins(2, "emb.morph", c.n_morph, d, &self.params.emb_morph);
            ins(2, "emb.slot", c.n_slot, d, &self.params.emb_slot);
            ins(2, "emb.ord", c.n_ord, d, &self.params.emb_ord);
        }
        ins(1, "emb.mask", d, 1, &self.params.emb_mask);
        ins(1, "emb.norm", d, 1, &self.params.emb_norm);
        for (i, l) in self.params.layers.iter().enumerate() {
            let p = format!("layer.{i}");
            ins(1, &format!("{p}.norm1"), l.norm1.len(), 1, &l.norm1);
            ins(2, &format!("{p}.qkv"), 3 * d, d, &l.qkv);
            if let Some(qn) = &l.q_norm {
                ins(1, &format!("{p}.q_norm"), qn.len(), 1, qn);
            }
            if let Some(kn) = &l.k_norm {
                ins(1, &format!("{p}.k_norm"), kn.len(), 1, kn);
            }
            ins(2, &format!("{p}.o_proj"), d, d, &l.o_proj);
            ins(1, &format!("{p}.norm2"), l.norm2.len(), 1, &l.norm2);
            ins(2, &format!("{p}.w_gate_up"), 2 * c.d_ff, d, &l.w_gate_up);
            ins(2, &format!("{p}.w_down"), d, c.d_ff, &l.w_down);
        }
        ins(1, "final_norm", d, 1, &self.params.final_norm);
        ins(2, "head.pos_w", c.n_pos, d, &self.params.head_pos_w);
        ins(1, "head.pos_b", c.n_pos, 1, &self.params.head_pos_b);
        ins(2, "cond_pos.0.weight", d, d, &self.params.cond_pos_w1);
        ins(2, "cond_pos.2.weight", d, d, &self.params.cond_pos_w2);
        ins(2, "head.root_proj_w", d, d, &self.params.head_root_proj_w);
        ins(1, "head.root_b", c.n_roots, 1, &self.params.head_root_b);
        ins(
            2,
            "head.cond_aff_w1",
            d,
            2 * d,
            &self.params.head_cond_aff_w1,
        );
        ins(2, "head.cond_aff_w2", d, d, &self.params.head_cond_aff_w2);
        ins(
            2,
            "head.excl_w",
            c.n_excl_logits,
            d,
            &self.params.head_excl_w,
        );
        ins(
            1,
            "head.excl_b",
            c.n_excl_logits,
            1,
            &self.params.head_excl_b,
        );
        ins(2, "head.rep_w", c.n_rep, d, &self.params.head_rep_w);
        ins(1, "head.rep_b", c.n_rep, 1, &self.params.head_rep_b);
        Ok(CollapsedTargetModel {
            config: c.clone(),
            tensors,
            stats: self.stats_template,
        })
    }

    /// Evaluate forward loss and accumulate exact gradients over `batch`, plus ADR 0003 L2 anchor penalty.
    pub fn forward_backward_batch(
        &mut self,
        batch: &[&TargetSequence],
        cfg: &FinetuneConfig,
        root_anchor_w: &[f32],
        morph_anchor_w: &[f32],
        zero_grads: bool,
    ) -> Result<(f32, f32, f32), FinetuneError> {
        if zero_grads {
            self.grads.zero_all();
        }
        let total_masked: usize = batch
            .iter()
            .map(|s| s.tokens.iter().filter(|t| t.masked).count())
            .sum();
        let inv_masked = if total_masked > 0 {
            (total_masked as f32).recip()
        } else {
            0.0
        };

        let mut ce_loss = 0.0f32;
        if total_masked > 0 {
            for seq in batch {
                ce_loss += self.forward_backward_sequence(seq, cfg, inv_masked)?;
            }
        }

        let anchor_loss = self.add_anchor_penalty_and_grad(root_anchor_w, morph_anchor_w);
        Ok((ce_loss + anchor_loss, ce_loss, anchor_loss))
    }

    /// Compute forward-only loss (task + anchor) without mutating gradients (used by grad checks and eval).
    pub fn eval_loss(
        &mut self,
        batch: &[&TargetSequence],
        cfg: &FinetuneConfig,
        root_anchor_w: &[f32],
        morph_anchor_w: &[f32],
    ) -> Result<f32, FinetuneError> {
        let saved = self.grads.clone();
        let (total, _, _) =
            self.forward_backward_batch(batch, cfg, root_anchor_w, morph_anchor_w, true)?;
        self.grads = saved;
        Ok(total)
    }

    fn add_anchor_penalty_and_grad(&mut self, root_w: &[f32], morph_w: &[f32]) -> f32 {
        let d = self.config.d_model;
        let mut loss = 0.0f32;
        for (r, &w) in root_w.iter().enumerate() {
            if w == 0.0 {
                continue;
            }
            let two_w = 2.0 * w;
            let off = r * d;
            for j in 0..d {
                let diff = self.params.emb_root[off + j] - self.init_root[off + j];
                loss += w * diff * diff;
                self.grads.emb_root[off + j] += two_w * diff;
            }
        }
        if self.config.n_morph > 0 {
            for (m, &w) in morph_w.iter().enumerate() {
                if w == 0.0 {
                    continue;
                }
                let two_w = 2.0 * w;
                let off = m * d;
                for j in 0..d {
                    let diff = self.params.emb_morph[off + j] - self.init_morph[off + j];
                    loss += w * diff * diff;
                    self.grads.emb_morph[off + j] += two_w * diff;
                }
            }
        }
        loss
    }

    fn forward_backward_sequence(
        &mut self,
        seq: &TargetSequence,
        cfg: &FinetuneConfig,
        token_scale: f32,
    ) -> Result<f32, FinetuneError> {
        let c = &self.config;
        let seq_len = seq.tokens.len();
        if seq_len == 0 {
            return Ok(0.0);
        }
        if seq_len > c.max_seq_len {
            return Err(FinetuneError::InvalidSequence(format!(
                "seq_len {seq_len} exceeds max_seq_len {}",
                c.max_seq_len
            )));
        }
        let d = c.d_model;
        let nh = c.n_heads;
        let hd = c.head_dim();
        let half_hd = hd / 2;
        let eps = c.norm_eps;
        let attn_scale = (hd as f32).sqrt().recip();

        // Precompute RoPE table.
        let mut rope_cos = vec![0.0f32; seq_len * half_hd];
        let mut rope_sin = vec![0.0f32; seq_len * half_hd];
        for j in 0..half_hd {
            let inv_freq = c.rope_base.powf(-((2 * j) as f32) / (hd as f32));
            for t in 0..seq_len {
                let angle = (t as f32) * inv_freq;
                rope_cos[t * half_hd + j] = angle.cos();
                rope_sin[t * half_hd + j] = angle.sin();
            }
        }

        // Input embeddings.
        let mut x = vec![0.0f32; seq_len * d];
        let mut emb_raw = vec![0.0f32; seq_len * d];
        let mut emb_inv = vec![0.0f32; seq_len];
        for (t, tok) in seq.tokens.iter().enumerate() {
            let dst = &mut x[t * d..(t + 1) * d];
            if tok.masked {
                dst.copy_from_slice(&self.params.emb_mask);
                continue;
            }
            let raw = &mut emb_raw[t * d..(t + 1) * d];
            for (j, slot) in raw.iter_mut().enumerate().take(d) {
                *slot = self.params.emb_root[tok.root_id * d + j]
                    + self.params.emb_pos[tok.pos_id * d + j]
                    + self.params.emb_root_pos[tok.root_pos_id * d + j];
            }
            let mut aff_cnt = 0usize;
            let mut aff_sum = vec![0.0f32; d];
            for &(m, s, o) in &tok.affixes {
                if m == 0 {
                    continue;
                }
                for (j, slot) in aff_sum.iter_mut().enumerate().take(d) {
                    *slot += self.params.emb_morph[m * d + j]
                        + self.params.emb_slot[s * d + j]
                        + self.params.emb_ord[o * d + j];
                }
                aff_cnt += 1;
            }
            if aff_cnt > 0 {
                let inv_sqrt = (aff_cnt as f32).sqrt().recip();
                for (r, &a) in raw.iter_mut().zip(aff_sum.iter()) {
                    *r += a * inv_sqrt;
                }
            }
            emb_inv[t] = rms_norm_forward(raw, &self.params.emb_norm, eps, dst);
        }

        // Transformer forward layers with activation cache.
        let mut layer_caches = Vec::with_capacity(c.n_layers);
        for layer in &self.params.layers {
            let x_in = x.clone();
            let mut inv1 = vec![0.0f32; seq_len];
            let mut h1 = vec![0.0f32; seq_len * d];
            let mut qkv_raw = vec![0.0f32; seq_len * 3 * d];
            for t in 0..seq_len {
                inv1[t] = rms_norm_forward(
                    &x_in[t * d..(t + 1) * d],
                    &layer.norm1,
                    eps,
                    &mut h1[t * d..(t + 1) * d],
                );
                matvec(
                    &layer.qkv,
                    3 * d,
                    d,
                    &h1[t * d..(t + 1) * d],
                    &mut qkv_raw[t * 3 * d..(t + 1) * 3 * d],
                );
            }

            let mut q_inv = vec![0.0f32; seq_len * nh];
            let mut k_inv = vec![0.0f32; seq_len * nh];
            let mut q_rot = vec![0.0f32; seq_len * d];
            let mut k_rot = vec![0.0f32; seq_len * d];

            for t in 0..seq_len {
                let cos = &rope_cos[t * half_hd..(t + 1) * half_hd];
                let sin = &rope_sin[t * half_hd..(t + 1) * half_hd];
                for h in 0..nh {
                    let q_src = &qkv_raw[t * 3 * d + h * hd..t * 3 * d + (h + 1) * hd];
                    let qr = &mut q_rot[t * d + h * hd..t * d + (h + 1) * hd];
                    if let Some(qn) = &layer.q_norm {
                        q_inv[t * nh + h] = rms_norm_forward(q_src, qn, eps, qr);
                    } else {
                        qr.copy_from_slice(q_src);
                    }
                    apply_rope_inplace(qr, cos, sin);

                    let k_off = t * 3 * d + d + h * hd;
                    let k_src = &qkv_raw[k_off..k_off + hd];
                    let kr = &mut k_rot[t * d + h * hd..t * d + (h + 1) * hd];
                    if let Some(kn) = &layer.k_norm {
                        k_inv[t * nh + h] = rms_norm_forward(k_src, kn, eps, kr);
                    } else {
                        kr.copy_from_slice(k_src);
                    }
                    apply_rope_inplace(kr, cos, sin);
                }
            }

            let mut attn_probs = vec![0.0f32; nh * seq_len * seq_len];
            let mut attn_out = vec![0.0f32; seq_len * d];
            let mut scores = vec![0.0f32; seq_len];
            for h in 0..nh {
                for t in 0..seq_len {
                    let q = &q_rot[t * d + h * hd..t * d + (h + 1) * hd];
                    for (s, sc) in scores.iter_mut().enumerate() {
                        let k = &k_rot[s * d + h * hd..s * d + (h + 1) * hd];
                        *sc = dot(q, k) * attn_scale;
                    }
                    let p_dst = &mut attn_probs
                        [(h * seq_len + t) * seq_len..(h * seq_len + t + 1) * seq_len];
                    softmax(&scores, p_dst);
                    let out_h = &mut attn_out[t * d + h * hd..t * d + (h + 1) * hd];
                    out_h.fill(0.0);
                    for (s, &w) in p_dst.iter().enumerate() {
                        let v =
                            &qkv_raw[s * 3 * d + 2 * d + h * hd..s * 3 * d + 2 * d + (h + 1) * hd];
                        for j in 0..hd {
                            out_h[j] += w * v[j];
                        }
                    }
                }
            }

            let mut proj = vec![0.0f32; d];
            for t in 0..seq_len {
                matvec(
                    &layer.o_proj,
                    d,
                    d,
                    &attn_out[t * d..(t + 1) * d],
                    &mut proj,
                );
                for j in 0..d {
                    x[t * d + j] += proj[j];
                }
            }
            let x_mid = x.clone();

            let mut inv2 = vec![0.0f32; seq_len];
            let mut h2 = vec![0.0f32; seq_len * d];
            let mut ffn_gu = vec![0.0f32; seq_len * 2 * c.d_ff];
            let mut ffn_act = vec![0.0f32; seq_len * c.d_ff];
            for t in 0..seq_len {
                inv2[t] = rms_norm_forward(
                    &x_mid[t * d..(t + 1) * d],
                    &layer.norm2,
                    eps,
                    &mut h2[t * d..(t + 1) * d],
                );
                let gu = &mut ffn_gu[t * 2 * c.d_ff..(t + 1) * 2 * c.d_ff];
                matvec(&layer.w_gate_up, 2 * c.d_ff, d, &h2[t * d..(t + 1) * d], gu);
                let act = &mut ffn_act[t * c.d_ff..(t + 1) * c.d_ff];
                for j in 0..c.d_ff {
                    act[j] = silu(gu[j]) * gu[c.d_ff + j];
                }
                matvec(&layer.w_down, d, c.d_ff, act, &mut proj);
                for j in 0..d {
                    x[t * d + j] += proj[j];
                }
            }

            layer_caches.push(LayerCache {
                x_in,
                inv1,
                h1,
                qkv_raw,
                q_inv,
                k_inv,
                q_rot,
                k_rot,
                attn_probs,
                attn_out,
                x_mid,
                inv2,
                h2,
                ffn_gu,
                ffn_act,
            });
        }

        // Final RMSNorm.
        let x_pre_final = x;
        let mut final_inv = vec![0.0f32; seq_len];
        let mut h_final = vec![0.0f32; seq_len * d];
        for t in 0..seq_len {
            final_inv[t] = rms_norm_forward(
                &x_pre_final[t * d..(t + 1) * d],
                &self.params.final_norm,
                eps,
                &mut h_final[t * d..(t + 1) * d],
            );
        }

        let cache = SeqCache {
            emb_raw,
            emb_inv,
            layer_caches,
            x_pre_final,
            final_inv,
            h_final,
            rope_cos,
            rope_sin,
        };

        // Factored head forward + backward on masked tokens.
        let mut d_h_final = vec![0.0f32; seq_len * d];
        let mut seq_loss = 0.0f32;
        let mut pos_logits = vec![0.0f32; c.n_pos];
        let mut d_pos_logits = vec![0.0f32; c.n_pos];
        let mut pos_probs = vec![0.0f32; c.n_pos];
        let mut root_logits = vec![0.0f32; c.n_roots];
        let mut d_root_logits = vec![0.0f32; c.n_roots];
        let mut root_probs = vec![0.0f32; c.n_roots];
        let mut excl_logits = vec![0.0f32; c.n_excl_logits];
        let mut d_excl_logits = vec![0.0f32; c.n_excl_logits];
        let mut rep_logits = vec![0.0f32; c.n_rep];
        let mut d_rep_logits = vec![0.0f32; c.n_rep];

        for (t, tok) in seq.tokens.iter().enumerate() {
            if !tok.masked {
                continue;
            }
            let h_t = &cache.h_final[t * d..(t + 1) * d];
            let dh_t = &mut d_h_final[t * d..(t + 1) * d];

            // 1. POS head.
            matvec_bias(
                &self.params.head_pos_w,
                &self.params.head_pos_b,
                c.n_pos,
                d,
                h_t,
                &mut pos_logits,
            );
            d_pos_logits.fill(0.0);
            seq_loss += cross_entropy_backward(
                &pos_logits,
                tok.pos_id,
                token_scale * cfg.pos_loss_weight,
                &mut d_pos_logits,
                &mut pos_probs,
            );
            matvec_backward(
                &self.params.head_pos_w,
                c.n_pos,
                d,
                h_t,
                &d_pos_logits,
                &mut self.grads.head_pos_w,
                Some(&mut self.grads.head_pos_b),
                dh_t,
            );

            // 2. Teacher-forced cond_pos + root_proj + tied root head.
            let e_pos = self.params.emb_pos[tok.pos_id * d..(tok.pos_id + 1) * d].to_vec();
            let mut cp_pre = vec![0.0f32; d];
            matvec(&self.params.cond_pos_w1, d, d, &e_pos, &mut cp_pre);
            let cp_act: Vec<f32> = cp_pre.iter().map(|&v| silu(v)).collect();
            let mut cp_out = vec![0.0f32; d];
            matvec(&self.params.cond_pos_w2, d, d, &cp_act, &mut cp_out);
            let h_root: Vec<f32> = (0..d).map(|j| h_t[j] + cp_out[j]).collect();
            let mut root_h = vec![0.0f32; d];
            matvec(&self.params.head_root_proj_w, d, d, &h_root, &mut root_h);

            matvec_bias(
                &self.params.emb_root,
                &self.params.head_root_b,
                c.n_roots,
                d,
                &root_h,
                &mut root_logits,
            );
            d_root_logits.fill(0.0);
            seq_loss += cross_entropy_backward(
                &root_logits,
                tok.root_id,
                token_scale * cfg.root_loss_weight,
                &mut d_root_logits,
                &mut root_probs,
            );

            let mut d_root_h = vec![0.0f32; d];
            matvec_backward(
                &self.params.emb_root,
                c.n_roots,
                d,
                &root_h,
                &d_root_logits,
                &mut self.grads.emb_root,
                Some(&mut self.grads.head_root_b),
                &mut d_root_h,
            );
            let mut d_h_root = vec![0.0f32; d];
            matvec_backward(
                &self.params.head_root_proj_w,
                d,
                d,
                &h_root,
                &d_root_h,
                &mut self.grads.head_root_proj_w,
                None,
                &mut d_h_root,
            );
            for j in 0..d {
                dh_t[j] += d_h_root[j];
            }
            let mut d_cp_act = vec![0.0f32; d];
            matvec_backward(
                &self.params.cond_pos_w2,
                d,
                d,
                &cp_act,
                &d_h_root,
                &mut self.grads.cond_pos_w2,
                None,
                &mut d_cp_act,
            );
            let d_cp_pre: Vec<f32> = (0..d)
                .map(|j| d_cp_act[j] * silu_deriv(cp_pre[j]))
                .collect();
            let mut d_e_pos = vec![0.0f32; d];
            matvec_backward(
                &self.params.cond_pos_w1,
                d,
                d,
                &e_pos,
                &d_cp_pre,
                &mut self.grads.cond_pos_w1,
                None,
                &mut d_e_pos,
            );

            // 3. Teacher-forced cond_aff + excl/rep heads.
            let mut d_e_root_tf = vec![0.0f32; d];
            if !self.excl_slices.is_empty() || c.n_rep > 0 {
                let mut aff_in = vec![0.0f32; 2 * d];
                aff_in[..d].copy_from_slice(&e_pos);
                aff_in[d..2 * d]
                    .copy_from_slice(&self.params.emb_root[tok.root_id * d..(tok.root_id + 1) * d]);
                let mut ca_pre = vec![0.0f32; d];
                matvec(
                    &self.params.head_cond_aff_w1,
                    d,
                    2 * d,
                    &aff_in,
                    &mut ca_pre,
                );
                let ca_act: Vec<f32> = ca_pre.iter().map(|&v| silu(v)).collect();
                let mut ca_out = vec![0.0f32; d];
                matvec(&self.params.head_cond_aff_w2, d, d, &ca_act, &mut ca_out);
                let h_aff: Vec<f32> = (0..d).map(|j| h_t[j] + ca_out[j]).collect();
                let mut d_h_aff = vec![0.0f32; d];

                if !self.excl_slices.is_empty() {
                    matvec_bias(
                        &self.params.head_excl_w,
                        &self.params.head_excl_b,
                        c.n_excl_logits,
                        d,
                        &h_aff,
                        &mut excl_logits,
                    );
                    d_excl_logits.fill(0.0);
                    let slot_scale =
                        token_scale * cfg.excl_loss_weight / (self.excl_slices.len() as f32);
                    for (s_idx, &(start, end)) in self.excl_slices.iter().enumerate() {
                        let rel = tok.excl_targets[s_idx];
                        let len = end - start;
                        let mut slot_probs = vec![0.0f32; len];
                        seq_loss += cross_entropy_backward(
                            &excl_logits[start..end],
                            rel,
                            slot_scale,
                            &mut d_excl_logits[start..end],
                            &mut slot_probs,
                        );
                    }
                    matvec_backward(
                        &self.params.head_excl_w,
                        c.n_excl_logits,
                        d,
                        &h_aff,
                        &d_excl_logits,
                        &mut self.grads.head_excl_w,
                        Some(&mut self.grads.head_excl_b),
                        &mut d_h_aff,
                    );
                }

                if c.n_rep > 0 {
                    matvec_bias(
                        &self.params.head_rep_w,
                        &self.params.head_rep_b,
                        c.n_rep,
                        d,
                        &h_aff,
                        &mut rep_logits,
                    );
                    d_rep_logits.fill(0.0);
                    let rep_scale = token_scale * cfg.rep_loss_weight / (c.n_rep as f32);
                    for j in 0..c.n_rep {
                        let tgt = if tok.rep_targets.contains(&j) {
                            1.0
                        } else {
                            0.0
                        };
                        seq_loss += bce_with_logits_backward(
                            rep_logits[j],
                            tgt,
                            rep_scale,
                            &mut d_rep_logits[j],
                        );
                    }
                    matvec_backward(
                        &self.params.head_rep_w,
                        c.n_rep,
                        d,
                        &h_aff,
                        &d_rep_logits,
                        &mut self.grads.head_rep_w,
                        Some(&mut self.grads.head_rep_b),
                        &mut d_h_aff,
                    );
                }

                for j in 0..d {
                    dh_t[j] += d_h_aff[j];
                }
                let mut d_ca_act = vec![0.0f32; d];
                matvec_backward(
                    &self.params.head_cond_aff_w2,
                    d,
                    d,
                    &ca_act,
                    &d_h_aff,
                    &mut self.grads.head_cond_aff_w2,
                    None,
                    &mut d_ca_act,
                );
                let d_ca_pre: Vec<f32> = (0..d)
                    .map(|j| d_ca_act[j] * silu_deriv(ca_pre[j]))
                    .collect();
                let mut d_aff_in = vec![0.0f32; 2 * d];
                matvec_backward(
                    &self.params.head_cond_aff_w1,
                    d,
                    2 * d,
                    &aff_in,
                    &d_ca_pre,
                    &mut self.grads.head_cond_aff_w1,
                    None,
                    &mut d_aff_in,
                );
                for j in 0..d {
                    d_e_pos[j] += d_aff_in[j];
                    d_e_root_tf[j] += d_aff_in[d + j];
                }
            }

            for j in 0..d {
                self.grads.emb_pos[tok.pos_id * d + j] += d_e_pos[j];
                self.grads.emb_root[tok.root_id * d + j] += d_e_root_tf[j];
            }
        }

        // Backward through final RMSNorm.
        let mut d_x = vec![0.0f32; seq_len * d];
        for t in 0..seq_len {
            rms_norm_backward(
                &cache.x_pre_final[t * d..(t + 1) * d],
                &self.params.final_norm,
                cache.final_inv[t],
                &d_h_final[t * d..(t + 1) * d],
                &mut d_x[t * d..(t + 1) * d],
                &mut self.grads.final_norm,
            );
        }

        // Backward through Transformer layers in reverse order.
        for li in (0..c.n_layers).rev() {
            let layer = &self.params.layers[li];
            let g_layer = &mut self.grads.layers[li];
            let lc = &cache.layer_caches[li];

            let mut d_h2 = vec![0.0f32; seq_len * d];
            for t in 0..seq_len {
                let d_proj = &d_x[t * d..(t + 1) * d];
                let act = &lc.ffn_act[t * c.d_ff..(t + 1) * c.d_ff];
                let mut d_act = vec![0.0f32; c.d_ff];
                matvec_backward(
                    &layer.w_down,
                    d,
                    c.d_ff,
                    act,
                    d_proj,
                    &mut g_layer.w_down,
                    None,
                    &mut d_act,
                );
                let gu = &lc.ffn_gu[t * 2 * c.d_ff..(t + 1) * 2 * c.d_ff];
                let mut d_gu = vec![0.0f32; 2 * c.d_ff];
                for j in 0..c.d_ff {
                    let g_val = gu[j];
                    let u_val = gu[c.d_ff + j];
                    d_gu[j] = d_act[j] * u_val * silu_deriv(g_val);
                    d_gu[c.d_ff + j] = d_act[j] * silu(g_val);
                }
                matvec_backward(
                    &layer.w_gate_up,
                    2 * c.d_ff,
                    d,
                    &lc.h2[t * d..(t + 1) * d],
                    &d_gu,
                    &mut g_layer.w_gate_up,
                    None,
                    &mut d_h2[t * d..(t + 1) * d],
                );
            }
            for t in 0..seq_len {
                rms_norm_backward(
                    &lc.x_mid[t * d..(t + 1) * d],
                    &layer.norm2,
                    lc.inv2[t],
                    &d_h2[t * d..(t + 1) * d],
                    &mut d_x[t * d..(t + 1) * d],
                    &mut g_layer.norm2,
                );
            }

            // Attention output projection backward.
            let mut d_attn_out = vec![0.0f32; seq_len * d];
            for t in 0..seq_len {
                matvec_backward(
                    &layer.o_proj,
                    d,
                    d,
                    &lc.attn_out[t * d..(t + 1) * d],
                    &d_x[t * d..(t + 1) * d],
                    &mut g_layer.o_proj,
                    None,
                    &mut d_attn_out[t * d..(t + 1) * d],
                );
            }

            // Attention backward.
            let mut d_q_rot = vec![0.0f32; seq_len * d];
            let mut d_k_rot = vec![0.0f32; seq_len * d];
            let mut d_qkv = vec![0.0f32; seq_len * 3 * d];
            let mut d_probs = vec![0.0f32; seq_len];
            let mut d_scores = vec![0.0f32; seq_len];
            for h in 0..nh {
                for t in 0..seq_len {
                    let p_row = &lc.attn_probs
                        [(h * seq_len + t) * seq_len..(h * seq_len + t + 1) * seq_len];
                    let d_out_h = &d_attn_out[t * d + h * hd..t * d + (h + 1) * hd];
                    for s in 0..seq_len {
                        let v_off = s * 3 * d + 2 * d + h * hd;
                        let v_s = &lc.qkv_raw[v_off..v_off + hd];
                        d_probs[s] = dot(d_out_h, v_s);
                        let w = p_row[s];
                        for j in 0..hd {
                            d_qkv[v_off + j] += w * d_out_h[j];
                        }
                    }
                    d_scores.fill(0.0);
                    softmax_backward_add(p_row, &d_probs, &mut d_scores);
                    let q_t = &lc.q_rot[t * d + h * hd..t * d + (h + 1) * hd];
                    for (s, &ds) in d_scores.iter().enumerate() {
                        let scaled = ds * attn_scale;
                        let k_s = &lc.k_rot[s * d + h * hd..s * d + (h + 1) * hd];
                        for j in 0..hd {
                            d_q_rot[t * d + h * hd + j] += scaled * k_s[j];
                            d_k_rot[s * d + h * hd + j] += scaled * q_t[j];
                        }
                    }
                }
            }

            // RoPE + optional QK-norm backward.
            for t in 0..seq_len {
                let cos = &cache.rope_cos[t * half_hd..(t + 1) * half_hd];
                let sin = &cache.rope_sin[t * half_hd..(t + 1) * half_hd];
                for h in 0..nh {
                    let dq = &mut d_q_rot[t * d + h * hd..t * d + (h + 1) * hd];
                    apply_rope_backward_inplace(dq, cos, sin);
                    let q_dst = &mut d_qkv[t * 3 * d + h * hd..t * 3 * d + (h + 1) * hd];
                    if let (Some(qn), Some(g_qn)) = (&layer.q_norm, &mut g_layer.q_norm) {
                        let q_src = &lc.qkv_raw[t * 3 * d + h * hd..t * 3 * d + (h + 1) * hd];
                        rms_norm_backward(q_src, qn, lc.q_inv[t * nh + h], dq, q_dst, g_qn);
                    } else {
                        for j in 0..hd {
                            q_dst[j] += dq[j];
                        }
                    }

                    let dk = &mut d_k_rot[t * d + h * hd..t * d + (h + 1) * hd];
                    apply_rope_backward_inplace(dk, cos, sin);
                    let k_off = t * 3 * d + d + h * hd;
                    let k_dst = &mut d_qkv[k_off..k_off + hd];
                    if let (Some(kn), Some(g_kn)) = (&layer.k_norm, &mut g_layer.k_norm) {
                        let k_src = &lc.qkv_raw[k_off..k_off + hd];
                        rms_norm_backward(k_src, kn, lc.k_inv[t * nh + h], dk, k_dst, g_kn);
                    } else {
                        for j in 0..hd {
                            k_dst[j] += dk[j];
                        }
                    }
                }
            }

            // QKV linear + norm1 backward.
            let mut d_h1 = vec![0.0f32; seq_len * d];
            for t in 0..seq_len {
                matvec_backward(
                    &layer.qkv,
                    3 * d,
                    d,
                    &lc.h1[t * d..(t + 1) * d],
                    &d_qkv[t * 3 * d..(t + 1) * 3 * d],
                    &mut g_layer.qkv,
                    None,
                    &mut d_h1[t * d..(t + 1) * d],
                );
                rms_norm_backward(
                    &lc.x_in[t * d..(t + 1) * d],
                    &layer.norm1,
                    lc.inv1[t],
                    &d_h1[t * d..(t + 1) * d],
                    &mut d_x[t * d..(t + 1) * d],
                    &mut g_layer.norm1,
                );
            }
        }

        // Backward into input embeddings.
        for (t, tok) in seq.tokens.iter().enumerate() {
            let dx_t = &d_x[t * d..(t + 1) * d];
            if tok.masked {
                for (m, &g) in self.grads.emb_mask.iter_mut().zip(dx_t.iter()) {
                    *m += g;
                }
                continue;
            }
            let mut d_raw = vec![0.0f32; d];
            rms_norm_backward(
                &cache.emb_raw[t * d..(t + 1) * d],
                &self.params.emb_norm,
                cache.emb_inv[t],
                dx_t,
                &mut d_raw,
                &mut self.grads.emb_norm,
            );
            for (j, &g) in d_raw.iter().enumerate() {
                self.grads.emb_root[tok.root_id * d + j] += g;
                self.grads.emb_pos[tok.pos_id * d + j] += g;
                self.grads.emb_root_pos[tok.root_pos_id * d + j] += g;
            }
            let aff_cnt = tok.affixes.iter().filter(|&&(m, _, _)| m != 0).count();
            if aff_cnt > 0 {
                let inv_sqrt = (aff_cnt as f32).sqrt().recip();
                for &(m, s, o) in &tok.affixes {
                    if m == 0 {
                        continue;
                    }
                    for (j, &gr) in d_raw.iter().enumerate() {
                        let g = gr * inv_sqrt;
                        self.grads.emb_morph[m * d + j] += g;
                        self.grads.emb_slot[s * d + j] += g;
                        self.grads.emb_ord[o * d + j] += g;
                    }
                }
            }
        }

        Ok(seq_loss)
    }

    /// Apply one anchored AdamW step with optional gradient clipping and ADR 0003 zero-count row freezing.
    pub(crate) fn adamw_step(
        &mut self,
        cfg: &FinetuneConfig,
        lr: f32,
        backbone_lr: f32,
        frozen_roots: &[bool],
        frozen_morphs: &[bool],
    ) -> f32 {
        let d = self.config.d_model;
        // Zero frozen row gradients BEFORE computing global norm so clipping matches trainable params only.
        if cfg.freeze_unseen {
            for (r, &is_frozen) in frozen_roots.iter().enumerate() {
                if is_frozen {
                    self.grads.emb_root[r * d..(r + 1) * d].fill(0.0);
                    self.grads.head_root_b[r] = 0.0;
                }
            }
            if self.config.n_morph > 0 {
                for (m, &is_frozen) in frozen_morphs.iter().enumerate() {
                    if is_frozen {
                        self.grads.emb_morph[m * d..(m + 1) * d].fill(0.0);
                    }
                }
            }
        }

        let grad_norm = self.grads.global_grad_norm();
        if cfg.grad_clip > 0.0 && grad_norm > cfg.grad_clip {
            self.grads.scale_all(cfg.grad_clip / (grad_norm + 1e-12));
        }

        self.adam_step += 1;
        let b1 = cfg.beta1;
        let b2 = cfg.beta2;
        let eps = cfg.adam_eps;
        let bc1 = 1.0 - b1.powi(self.adam_step as i32);
        let bc2 = 1.0 - b2.powi(self.adam_step as i32);
        let wd = cfg.weight_decay;

        let step_slice =
            |p: &mut [f32], g: &[f32], m1: &mut [f32], m2: &mut [f32], slr: f32, decay: bool| {
                for i in 0..p.len() {
                    let gi = g[i];
                    m1[i] = b1 * m1[i] + (1.0 - b1) * gi;
                    m2[i] = b2 * m2[i] + (1.0 - b2) * gi * gi;
                    let mh = m1[i] / bc1;
                    let vh = m2[i] / bc2;
                    if decay && wd > 0.0 {
                        p[i] *= 1.0 - slr * wd;
                    }
                    p[i] -= slr * mh / (vh.sqrt() + eps);
                }
            };

        // Row-selective AdamW for freezeable matrices (frozen rows stay bit-exact).
        let step_rows = |p: &mut [f32],
                         g: &[f32],
                         m1: &mut [f32],
                         m2: &mut [f32],
                         frozen: &[bool],
                         cols: usize,
                         slr: f32,
                         decay: bool| {
            for (r, &is_frozen) in frozen.iter().enumerate() {
                if cfg.freeze_unseen && is_frozen {
                    continue;
                }
                let off = r * cols;
                step_slice(
                    &mut p[off..off + cols],
                    &g[off..off + cols],
                    &mut m1[off..off + cols],
                    &mut m2[off..off + cols],
                    slr,
                    decay,
                );
            }
        };

        step_rows(
            &mut self.params.emb_root,
            &self.grads.emb_root,
            &mut self.m1.emb_root,
            &mut self.m2.emb_root,
            frozen_roots,
            d,
            lr,
            true,
        );
        step_rows(
            &mut self.params.head_root_b,
            &self.grads.head_root_b,
            &mut self.m1.head_root_b,
            &mut self.m2.head_root_b,
            frozen_roots,
            1,
            lr,
            false,
        );
        if self.config.n_morph > 0 {
            step_rows(
                &mut self.params.emb_morph,
                &self.grads.emb_morph,
                &mut self.m1.emb_morph,
                &mut self.m2.emb_morph,
                frozen_morphs,
                d,
                lr,
                true,
            );
        }

        for (p, g, m1, m2, slr, decay) in [
            (
                &mut self.params.emb_pos,
                &self.grads.emb_pos,
                &mut self.m1.emb_pos,
                &mut self.m2.emb_pos,
                lr,
                true,
            ),
            (
                &mut self.params.emb_root_pos,
                &self.grads.emb_root_pos,
                &mut self.m1.emb_root_pos,
                &mut self.m2.emb_root_pos,
                lr,
                true,
            ),
            (
                &mut self.params.emb_mask,
                &self.grads.emb_mask,
                &mut self.m1.emb_mask,
                &mut self.m2.emb_mask,
                lr,
                false,
            ),
            (
                &mut self.params.emb_norm,
                &self.grads.emb_norm,
                &mut self.m1.emb_norm,
                &mut self.m2.emb_norm,
                backbone_lr,
                false,
            ),
            (
                &mut self.params.final_norm,
                &self.grads.final_norm,
                &mut self.m1.final_norm,
                &mut self.m2.final_norm,
                backbone_lr,
                false,
            ),
            (
                &mut self.params.head_pos_w,
                &self.grads.head_pos_w,
                &mut self.m1.head_pos_w,
                &mut self.m2.head_pos_w,
                lr,
                true,
            ),
            (
                &mut self.params.head_pos_b,
                &self.grads.head_pos_b,
                &mut self.m1.head_pos_b,
                &mut self.m2.head_pos_b,
                lr,
                false,
            ),
            (
                &mut self.params.cond_pos_w1,
                &self.grads.cond_pos_w1,
                &mut self.m1.cond_pos_w1,
                &mut self.m2.cond_pos_w1,
                lr,
                true,
            ),
            (
                &mut self.params.cond_pos_w2,
                &self.grads.cond_pos_w2,
                &mut self.m1.cond_pos_w2,
                &mut self.m2.cond_pos_w2,
                lr,
                true,
            ),
            (
                &mut self.params.head_root_proj_w,
                &self.grads.head_root_proj_w,
                &mut self.m1.head_root_proj_w,
                &mut self.m2.head_root_proj_w,
                lr,
                true,
            ),
            (
                &mut self.params.head_cond_aff_w1,
                &self.grads.head_cond_aff_w1,
                &mut self.m1.head_cond_aff_w1,
                &mut self.m2.head_cond_aff_w1,
                lr,
                true,
            ),
            (
                &mut self.params.head_cond_aff_w2,
                &self.grads.head_cond_aff_w2,
                &mut self.m1.head_cond_aff_w2,
                &mut self.m2.head_cond_aff_w2,
                lr,
                true,
            ),
            (
                &mut self.params.head_excl_w,
                &self.grads.head_excl_w,
                &mut self.m1.head_excl_w,
                &mut self.m2.head_excl_w,
                lr,
                true,
            ),
            (
                &mut self.params.head_excl_b,
                &self.grads.head_excl_b,
                &mut self.m1.head_excl_b,
                &mut self.m2.head_excl_b,
                lr,
                false,
            ),
            (
                &mut self.params.head_rep_w,
                &self.grads.head_rep_w,
                &mut self.m1.head_rep_w,
                &mut self.m2.head_rep_w,
                lr,
                true,
            ),
            (
                &mut self.params.head_rep_b,
                &self.grads.head_rep_b,
                &mut self.m1.head_rep_b,
                &mut self.m2.head_rep_b,
                lr,
                false,
            ),
        ] {
            step_slice(p, g, m1, m2, slr, decay);
        }
        if self.config.n_morph > 0 {
            step_slice(
                &mut self.params.emb_slot,
                &self.grads.emb_slot,
                &mut self.m1.emb_slot,
                &mut self.m2.emb_slot,
                lr,
                true,
            );
            step_slice(
                &mut self.params.emb_ord,
                &self.grads.emb_ord,
                &mut self.m1.emb_ord,
                &mut self.m2.emb_ord,
                lr,
                true,
            );
        }
        for i in 0..self.params.layers.len() {
            let p = &mut self.params.layers[i];
            let g = &self.grads.layers[i];
            let m1 = &mut self.m1.layers[i];
            let m2 = &mut self.m2.layers[i];
            for (pv, gv, m1v, m2v, decay) in [
                (&mut p.norm1, &g.norm1, &mut m1.norm1, &mut m2.norm1, false),
                (&mut p.qkv, &g.qkv, &mut m1.qkv, &mut m2.qkv, true),
                (
                    &mut p.o_proj,
                    &g.o_proj,
                    &mut m1.o_proj,
                    &mut m2.o_proj,
                    true,
                ),
                (&mut p.norm2, &g.norm2, &mut m1.norm2, &mut m2.norm2, false),
                (
                    &mut p.w_gate_up,
                    &g.w_gate_up,
                    &mut m1.w_gate_up,
                    &mut m2.w_gate_up,
                    true,
                ),
                (
                    &mut p.w_down,
                    &g.w_down,
                    &mut m1.w_down,
                    &mut m2.w_down,
                    true,
                ),
            ] {
                step_slice(pv, gv, m1v, m2v, backbone_lr, decay);
            }
            if let (Some(pv), Some(gv), Some(m1v), Some(m2v)) =
                (&mut p.q_norm, &g.q_norm, &mut m1.q_norm, &mut m2.q_norm)
            {
                step_slice(pv, gv, m1v, m2v, backbone_lr, false);
            }
            if let (Some(pv), Some(gv), Some(m1v), Some(m2v)) =
                (&mut p.k_norm, &g.k_norm, &mut m1.k_norm, &mut m2.k_norm)
            {
                step_slice(pv, gv, m1v, m2v, backbone_lr, false);
            }
        }

        grad_norm
    }
}

fn validate_excl_slices(
    excl_slices: &[(usize, usize)],
    n_excl_logits: usize,
) -> Result<(), FinetuneError> {
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(excl_slices.len());
    for (i, &(start, end)) in excl_slices.iter().enumerate() {
        if start >= end {
            return Err(FinetuneError::InvalidConfig(format!(
                "excl_slices[{i}] = ({start}, {end}) must have start < end"
            )));
        }
        if end > n_excl_logits {
            return Err(FinetuneError::InvalidConfig(format!(
                "excl_slices[{i}] end {end} exceeds n_excl_logits {n_excl_logits}"
            )));
        }
        ranges.push((start, end));
    }
    ranges.sort_unstable();
    for pair in ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err(FinetuneError::InvalidConfig(format!(
                "overlapping excl_slices {:?} and {:?}",
                pair[0], pair[1]
            )));
        }
    }
    Ok(())
}
