//! Non-mutating validation-split evaluation returning total and per-head masked losses.

use super::model::TrainableTargetModel;
use super::ops::{apply_rope_inplace, dot, matvec, matvec_bias, rms_norm_forward, silu, softmax};
use super::{EvalMetrics, FinetuneConfig, FinetuneError, TargetSequence};

/// Evaluate masked task loss (total and per-head) on `sequences` with zero mutation and zero anchor penalty.
pub fn eval_loss(
    model: &TrainableTargetModel,
    sequences: &[TargetSequence],
    cfg: &FinetuneConfig,
) -> Result<EvalMetrics, FinetuneError> {
    cfg.validate()?;
    super::validate_sequences(model, sequences)?;

    let total_masked: usize = sequences
        .iter()
        .map(|s| s.tokens.iter().filter(|t| t.masked).count())
        .sum();
    let inv_masked = (total_masked as f32).recip();

    let mut pos_loss = 0.0f32;
    let mut root_loss = 0.0f32;
    let mut excl_loss = 0.0f32;
    let mut rep_loss = 0.0f32;

    for seq in sequences {
        let (p, r, e, rp) = eval_sequence(model, seq, cfg, inv_masked)?;
        pos_loss += p;
        root_loss += r;
        excl_loss += e;
        rep_loss += rp;
    }

    let task_loss = pos_loss + root_loss + excl_loss + rep_loss;
    Ok(EvalMetrics {
        total_loss: task_loss,
        task_loss,
        anchor_loss: 0.0,
        pos_loss,
        root_loss,
        excl_loss,
        rep_loss,
        n_masked_tokens: total_masked,
    })
}

fn eval_sequence(
    model: &TrainableTargetModel,
    seq: &TargetSequence,
    cfg: &FinetuneConfig,
    token_scale: f32,
) -> Result<(f32, f32, f32, f32), FinetuneError> {
    let c = &model.config;
    let seq_len = seq.tokens.len();
    if seq_len == 0 {
        return Ok((0.0, 0.0, 0.0, 0.0));
    }
    let d = c.d_model;
    let nh = c.n_heads;
    let hd = c.head_dim();
    let half_hd = hd / 2;
    let eps = c.norm_eps;
    let attn_scale = (hd as f32).sqrt().recip();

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

    let mut x = vec![0.0f32; seq_len * d];
    let mut raw = vec![0.0f32; d];
    for (t, tok) in seq.tokens.iter().enumerate() {
        let dst = &mut x[t * d..(t + 1) * d];
        if tok.masked {
            dst.copy_from_slice(&model.params.emb_mask);
            continue;
        }
        for (j, slot) in raw.iter_mut().enumerate() {
            *slot = model.params.emb_root[tok.root_id * d + j]
                + model.params.emb_pos[tok.pos_id * d + j]
                + model.params.emb_root_pos[tok.root_pos_id * d + j];
        }
        let mut aff_cnt = 0usize;
        let mut aff_sum = vec![0.0f32; d];
        for &(m, s, o) in &tok.affixes {
            if m == 0 {
                continue;
            }
            for (j, slot) in aff_sum.iter_mut().enumerate() {
                *slot += model.params.emb_morph[m * d + j]
                    + model.params.emb_slot[s * d + j]
                    + model.params.emb_ord[o * d + j];
            }
            aff_cnt += 1;
        }
        if aff_cnt > 0 {
            let inv_sqrt = (aff_cnt as f32).sqrt().recip();
            for (r, &a) in raw.iter_mut().zip(aff_sum.iter()) {
                *r += a * inv_sqrt;
            }
        }
        rms_norm_forward(&raw, &model.params.emb_norm, eps, dst);
    }

    let mut h1 = vec![0.0f32; seq_len * d];
    let mut qkv = vec![0.0f32; seq_len * 3 * d];
    let mut attn_out = vec![0.0f32; seq_len * d];
    let mut scores = vec![0.0f32; seq_len];
    let mut probs = vec![0.0f32; seq_len];
    let mut proj = vec![0.0f32; d];
    let mut gu = vec![0.0f32; 2 * c.d_ff];
    let mut act = vec![0.0f32; c.d_ff];

    for layer in &model.params.layers {
        for t in 0..seq_len {
            rms_norm_forward(
                &x[t * d..(t + 1) * d],
                &layer.norm1,
                eps,
                &mut h1[t * d..(t + 1) * d],
            );
            matvec(
                &layer.qkv,
                3 * d,
                d,
                &h1[t * d..(t + 1) * d],
                &mut qkv[t * 3 * d..(t + 1) * 3 * d],
            );
            let cos = &rope_cos[t * half_hd..(t + 1) * half_hd];
            let sin = &rope_sin[t * half_hd..(t + 1) * half_hd];
            for h in 0..nh {
                let qh = &mut qkv[t * 3 * d + h * hd..t * 3 * d + (h + 1) * hd];
                if let Some(qn) = &layer.q_norm {
                    let q_copy = qh.to_vec();
                    rms_norm_forward(&q_copy, qn, eps, qh);
                }
                apply_rope_inplace(qh, cos, sin);

                let k_off = t * 3 * d + d + h * hd;
                let kh = &mut qkv[k_off..k_off + hd];
                if let Some(kn) = &layer.k_norm {
                    let k_copy = kh.to_vec();
                    rms_norm_forward(&k_copy, kn, eps, kh);
                }
                apply_rope_inplace(kh, cos, sin);
            }
        }
        for h in 0..nh {
            for t in 0..seq_len {
                let q = &qkv[t * 3 * d + h * hd..t * 3 * d + (h + 1) * hd];
                for (s, sc) in scores.iter_mut().enumerate() {
                    let k = &qkv[s * 3 * d + d + h * hd..s * 3 * d + d + (h + 1) * hd];
                    *sc = dot(q, k) * attn_scale;
                }
                softmax(&scores, &mut probs);
                let out_h = &mut attn_out[t * d + h * hd..t * d + (h + 1) * hd];
                out_h.fill(0.0);
                for (s, &w) in probs.iter().enumerate() {
                    let v = &qkv[s * 3 * d + 2 * d + h * hd..s * 3 * d + 2 * d + (h + 1) * hd];
                    for j in 0..hd {
                        out_h[j] += w * v[j];
                    }
                }
            }
        }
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
            rms_norm_forward(
                &x[t * d..(t + 1) * d],
                &layer.norm2,
                eps,
                &mut h1[t * d..(t + 1) * d],
            );
            matvec(
                &layer.w_gate_up,
                2 * c.d_ff,
                d,
                &h1[t * d..(t + 1) * d],
                &mut gu,
            );
            for j in 0..c.d_ff {
                act[j] = silu(gu[j]) * gu[c.d_ff + j];
            }
            matvec(&layer.w_down, d, c.d_ff, &act, &mut proj);
            for j in 0..d {
                x[t * d + j] += proj[j];
            }
        }
    }

    let mut h_final = vec![0.0f32; seq_len * d];
    for t in 0..seq_len {
        rms_norm_forward(
            &x[t * d..(t + 1) * d],
            &model.params.final_norm,
            eps,
            &mut h_final[t * d..(t + 1) * d],
        );
    }

    let mut pos_loss = 0.0f32;
    let mut root_loss = 0.0f32;
    let mut excl_loss = 0.0f32;
    let mut rep_loss = 0.0f32;
    let mut pos_logits = vec![0.0f32; c.n_pos];
    let mut root_logits = vec![0.0f32; c.n_roots];
    let mut excl_logits = vec![0.0f32; c.n_excl_logits];
    let mut rep_logits = vec![0.0f32; c.n_rep];

    for (t, tok) in seq.tokens.iter().enumerate() {
        if !tok.masked {
            continue;
        }
        let h_t = &h_final[t * d..(t + 1) * d];
        matvec_bias(
            &model.params.head_pos_w,
            &model.params.head_pos_b,
            c.n_pos,
            d,
            h_t,
            &mut pos_logits,
        );
        pos_loss += cross_entropy_loss(&pos_logits, tok.pos_id) * token_scale * cfg.pos_loss_weight;

        let e_pos = &model.params.emb_pos[tok.pos_id * d..(tok.pos_id + 1) * d];
        let mut cp_pre = vec![0.0f32; d];
        matvec(&model.params.cond_pos_w1, d, d, e_pos, &mut cp_pre);
        let cp_act: Vec<f32> = cp_pre.iter().map(|&v| silu(v)).collect();
        let mut cp_out = vec![0.0f32; d];
        matvec(&model.params.cond_pos_w2, d, d, &cp_act, &mut cp_out);
        let h_root: Vec<f32> = (0..d).map(|j| h_t[j] + cp_out[j]).collect();
        let mut root_h = vec![0.0f32; d];
        matvec(&model.params.head_root_proj_w, d, d, &h_root, &mut root_h);
        matvec_bias(
            &model.params.emb_root,
            &model.params.head_root_b,
            c.n_roots,
            d,
            &root_h,
            &mut root_logits,
        );
        root_loss +=
            cross_entropy_loss(&root_logits, tok.root_id) * token_scale * cfg.root_loss_weight;

        if !model.excl_slices.is_empty() || c.n_rep > 0 {
            let mut aff_in = vec![0.0f32; 2 * d];
            aff_in[..d].copy_from_slice(e_pos);
            aff_in[d..2 * d]
                .copy_from_slice(&model.params.emb_root[tok.root_id * d..(tok.root_id + 1) * d]);
            let mut ca_pre = vec![0.0f32; d];
            matvec(
                &model.params.head_cond_aff_w1,
                d,
                2 * d,
                &aff_in,
                &mut ca_pre,
            );
            let ca_act: Vec<f32> = ca_pre.iter().map(|&v| silu(v)).collect();
            let mut ca_out = vec![0.0f32; d];
            matvec(&model.params.head_cond_aff_w2, d, d, &ca_act, &mut ca_out);
            let h_aff: Vec<f32> = (0..d).map(|j| h_t[j] + ca_out[j]).collect();

            if !model.excl_slices.is_empty() {
                matvec_bias(
                    &model.params.head_excl_w,
                    &model.params.head_excl_b,
                    c.n_excl_logits,
                    d,
                    &h_aff,
                    &mut excl_logits,
                );
                let slot_scale =
                    token_scale * cfg.excl_loss_weight / (model.excl_slices.len() as f32);
                for (s_idx, &(start, end)) in model.excl_slices.iter().enumerate() {
                    excl_loss +=
                        cross_entropy_loss(&excl_logits[start..end], tok.excl_targets[s_idx])
                            * slot_scale;
                }
            }
            if c.n_rep > 0 {
                matvec_bias(
                    &model.params.head_rep_w,
                    &model.params.head_rep_b,
                    c.n_rep,
                    d,
                    &h_aff,
                    &mut rep_logits,
                );
                let rep_scale = token_scale * cfg.rep_loss_weight / (c.n_rep as f32);
                for (j, &logit) in rep_logits.iter().enumerate() {
                    let tgt = if tok.rep_targets.contains(&j) {
                        1.0
                    } else {
                        0.0
                    };
                    let bce = logit.max(0.0) - logit * tgt + (1.0 + (-logit.abs()).exp()).ln();
                    rep_loss += bce * rep_scale;
                }
            }
        }
    }

    Ok((pos_loss, root_loss, excl_loss, rep_loss))
}

#[inline]
fn cross_entropy_loss(logits: &[f32], target: usize) -> f32 {
    let mut max_v = f32::NEG_INFINITY;
    for &v in logits {
        if v > max_v {
            max_v = v;
        }
    }
    let sum: f32 = logits.iter().map(|&v| (v - max_v).exp()).sum();
    -((logits[target] - max_v) - sum.ln())
}
