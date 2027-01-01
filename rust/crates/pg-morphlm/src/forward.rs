//! Forward pass kernels (`RMSNorm`, `RoPE`, attention, `SwiGLU`, and factored head).

use crate::gemm::{pad_stride_32, quantize_matrix_i8, Backend};
use crate::model::{CondPos, FactoredHead, Linear, MorphLm, ReadingInput, Workspace};
use crate::ops_simd::{
    add_inplace_f32, axpy_f32, dot_f32, rms_norm_inplace, rms_norm_row, sigmoid_inplace,
    silu_inplace, softmax_inplace, swiglu_row,
};

/// Cached backbone output and POS logits at one masked target position for repeated cloze scoring.
#[derive(Clone, Debug, PartialEq)]
pub struct MaskedTargetState {
    pub hidden: Vec<f32>,
    pub pos_logits: Vec<f32>,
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

impl MorphLm {
    /// Run the backbone on `(root_id, pos_id)` pairs into `ws.x[..seq_len * d_model]`.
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

        let d = self.config.d_model;
        let eps = self.config.norm_eps;

        // Token embedding lookup and RMSNorm.
        for t in 0..seq_len {
            let dst = &mut ws.x[t * d..(t + 1) * d];
            self.emb_root.dequant_row_into(root_ids[t], dst);
            self.emb_pos.add_dequant_row_into(pos_ids[t], dst);
            rms_norm_inplace(dst, &self.emb_norm, eps, backend);
        }

        self.run_transformer_layers(seq_len, ws, backend);
    }

    /// Run the backbone on expected-reading mixtures with `E_mask` override into `ws.x` (zero-alloc).
    pub fn forward_readings(
        &self,
        token_readings: &[&[ReadingInput<'_>]],
        masked_pos: &[bool],
        ws: &mut Workspace,
        backend: Backend,
    ) {
        let seq_len = token_readings.len();
        assert_eq!(seq_len, masked_pos.len());
        assert!(seq_len <= ws.max_len && seq_len <= self.config.max_seq_len);

        let d = self.config.d_model;
        let eps = self.config.norm_eps;

        for t in 0..seq_len {
            let dst = &mut ws.x[t * d..(t + 1) * d];
            if masked_pos[t] {
                dst.copy_from_slice(&self.emb_mask);
                continue;
            }
            dst.fill(0.0);
            for rd in token_readings[t] {
                let e = &mut ws.emb_tmp[..d];
                self.emb_root.dequant_row_into(rd.root_id, e);
                self.emb_pos.add_dequant_row_into(rd.pos_id, e);
                if let Some(erp) = &self.emb_root_pos {
                    erp.add_dequant_row_into(rd.root_pos_id, e);
                }
                let mut aff_cnt = 0usize;
                for &(m, s, o) in rd.affixes {
                    if m == 0 {
                        continue;
                    }
                    let em = self
                        .emb_morph
                        .as_ref()
                        .expect("emb_morph required when affix morph_id != 0");
                    let es = self
                        .emb_slot
                        .as_ref()
                        .expect("emb_slot required when affix morph_id != 0");
                    let eo = self
                        .emb_ord
                        .as_ref()
                        .expect("emb_ord required when affix morph_id != 0");
                    let aff = &mut ws.aff_tmp[..d];
                    if aff_cnt == 0 {
                        em.dequant_row_into(m, aff);
                    } else {
                        em.add_dequant_row_into(m, aff);
                    }
                    es.add_dequant_row_into(s, aff);
                    eo.add_dequant_row_into(o, aff);
                    aff_cnt += 1;
                }
                if aff_cnt > 0 {
                    let inv_sqrt = (aff_cnt as f32).sqrt().recip();
                    let aff = &ws.aff_tmp[..d];
                    for j in 0..d {
                        e[j] += aff[j] * inv_sqrt;
                    }
                }
                rms_norm_inplace(e, &self.emb_norm, eps, backend);
                let w = rd.weight;
                for j in 0..d {
                    dst[j] += e[j] * w;
                }
            }
        }

        self.run_transformer_layers(seq_len, ws, backend);
    }

    fn run_transformer_layers(&self, seq_len: usize, ws: &mut Workspace, backend: Backend) {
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

        // Transformer blocks.
        for layer in &self.layers {
            // Pre-attention RMSNorm
            for t in 0..seq_len {
                rms_norm_row(
                    &ws.x[t * d..(t + 1) * d],
                    &layer.norm1,
                    eps,
                    &mut ws.norm_buf[t * d..(t + 1) * d],
                    backend,
                );
            }

            // Dynamic per-token quantization (shared by qkv, w_gate, w_lambda!)
            if layer.qkv.is_i8()
                || layer.w_gate.as_ref().is_some_and(Linear::is_i8)
                || layer.w_lambda.as_ref().is_some_and(Linear::is_i8)
            {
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
                sigmoid_inplace(&mut ws.gate_buf[..seq_len * nh], backend);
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
                sigmoid_inplace(&mut ws.lambda_buf[..seq_len * nh], backend);
            }

            // QK-Norm + interleaved RoPE
            for t in 0..seq_len {
                let cos = &self.rope_cos[t * half_hd..(t + 1) * half_hd];
                let sin = &self.rope_sin[t * half_hd..(t + 1) * half_hd];
                let row = &mut ws.qkv[t * qkv_dim..(t + 1) * qkv_dim];
                for h in 0..qh {
                    let qh_slice = &mut row[h * hd..(h + 1) * hd];
                    if let Some(qn) = &layer.q_norm {
                        rms_norm_inplace(qh_slice, qn, eps, backend);
                    }
                    apply_rope_inplace(qh_slice, cos, sin);
                }
                for h in 0..nh {
                    let off = q_dim + h * hd;
                    let kh_slice = &mut row[off..off + hd];
                    if let Some(kn) = &layer.k_norm {
                        rms_norm_inplace(kh_slice, kn, eps, backend);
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
                            ws.scores1[s] = dot_f32(q1, ks, backend) * scale;
                            ws.scores2[s] = dot_f32(q2, ks, backend) * scale;
                        }
                        softmax_inplace(&mut ws.scores1[..seq_len], backend);
                        softmax_inplace(&mut ws.scores2[..seq_len], backend);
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
                            axpy_f32(out_h, w, vs, backend);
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
                            ws.scores1[s] = dot_f32(q, ks, backend) * scale;
                        }
                        softmax_inplace(&mut ws.scores1[..seq_len], backend);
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
                            axpy_f32(out_h, w, vs, backend);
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
            add_inplace_f32(
                &mut ws.x[..seq_len * d],
                &ws.proj_out[..seq_len * d],
                backend,
            );

            // Pre-FFN RMSNorm
            for t in 0..seq_len {
                rms_norm_row(
                    &ws.x[t * d..(t + 1) * d],
                    &layer.norm2,
                    eps,
                    &mut ws.norm_buf[t * d..(t + 1) * d],
                    backend,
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
                swiglu_row(&gu[..c.d_ff], &gu[c.d_ff..], act, backend);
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
            add_inplace_f32(
                &mut ws.x[..seq_len * d],
                &ws.proj_out[..seq_len * d],
                backend,
            );
        }

        // Final RMSNorm.
        for t in 0..seq_len {
            rms_norm_inplace(
                &mut ws.x[t * d..(t + 1) * d],
                &self.final_norm,
                eps,
                backend,
            );
        }
    }

    /// Run backbone and factored head (`force_pos`/`force_root` enable teacher-forced parity checks).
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

    /// Run full `C43` expected-reading backbone and factored head.
    pub fn forward_readings_full(
        &self,
        token_readings: &[&[ReadingInput<'_>]],
        masked_pos: &[bool],
        force_pos: Option<&[usize]>,
        force_root: Option<&[usize]>,
        ws: &mut Workspace,
        backend: Backend,
    ) {
        self.forward_readings(token_readings, masked_pos, ws, backend);
        self.forward_head(token_readings.len(), force_pos, force_root, ws, backend);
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
        self.forward_head_rows(0, seq_len, force_pos, force_root, ws, backend);
    }

    /// Runs the head on the hidden vector of token `target_idx`, leaving `ws.x` intact and writing the outputs at row 0.
    pub fn forward_head_at(
        &self,
        target_idx: usize,
        force_pos: Option<usize>,
        force_root: Option<usize>,
        ws: &mut Workspace,
        backend: Backend,
    ) {
        assert!(target_idx < ws.max_len);
        let pos = force_pos.map(|p| [p]);
        let root = force_root.map(|r| [r]);
        self.forward_head_rows(
            target_idx,
            1,
            pos.as_ref().map(<[usize; 1]>::as_slice),
            root.as_ref().map(<[usize; 1]>::as_slice),
            ws,
            backend,
        );
    }

    /// Runs the backbone once for a masked sequence and returns the target hidden vector and POS logits.
    pub fn forward_masked_target(
        &self,
        token_readings: &[&[ReadingInput<'_>]],
        masked_pos: &[bool],
        target_idx: usize,
        ws: &mut Workspace,
        backend: Backend,
    ) -> MaskedTargetState {
        assert!(target_idx < token_readings.len());
        self.forward_readings(token_readings, masked_pos, ws, backend);
        let d = self.config.d_model;
        let hidden = ws.x[target_idx * d..(target_idx + 1) * d].to_vec();
        self.forward_pos_logits_hidden(&hidden, ws, backend);
        MaskedTargetState {
            hidden,
            pos_logits: ws.pos_logits[..self.config.n_pos].to_vec(),
        }
    }

    /// Computes only `ws.pos_logits[..n_pos]` from a single target `hidden` vector (`len == d_model`).
    pub fn forward_pos_logits_hidden(&self, hidden: &[f32], ws: &mut Workspace, backend: Backend) {
        let d = self.config.d_model;
        assert_eq!(hidden.len(), d);
        let d_stride = pad_stride_32(d);
        compute_pos_logits(
            &self.head,
            hidden,
            1,
            d,
            d_stride,
            self.config.n_pos,
            &mut ws.x_q,
            &mut ws.x_scales,
            &mut ws.pos_logits,
            backend,
        );
    }

    /// Computes only `ws.root_logits[..n_roots]` for `pos_id` from a single target `hidden` vector, skipping affix heads.
    pub fn forward_root_logits_from_hidden(
        &self,
        hidden: &[f32],
        pos_id: usize,
        ws: &mut Workspace,
        backend: Backend,
    ) {
        let c = &self.config;
        let d = c.d_model;
        assert_eq!(hidden.len(), d);
        let d_stride = pad_stride_32(d);
        let pos = [pos_id];
        compute_root_logits(
            &self.head,
            &self.emb_pos,
            &self.emb_root,
            hidden,
            1,
            d,
            d_stride,
            c.n_pos,
            c.n_roots,
            Some(&pos),
            &ws.pos_logits,
            &mut ws.pred_pos,
            &mut ws.head_e_pos,
            &mut ws.x_q,
            &mut ws.x_scales,
            &mut ws.head_buf1,
            &mut ws.head_buf2,
            &mut ws.root_logits,
            backend,
        );
    }

    /// Computes `ws.root_logits[..pos_ids.len() * n_roots]` in one batched `matmul_i8` pass (`pos_ids.len() <= ws.max_len`).
    pub fn forward_root_logits_batch_from_hidden(
        &self,
        hidden: &[f32],
        pos_ids: &[usize],
        ws: &mut Workspace,
        backend: Backend,
    ) {
        let c = &self.config;
        let d = c.d_model;
        let m = pos_ids.len();
        assert_eq!(hidden.len(), d);
        assert!(m <= ws.max_len, "pos_ids.len() exceeds ws.max_len");
        if m == 0 {
            return;
        }
        let d_stride = pad_stride_32(d);
        // `ws.head_aff_in` has capacity `max_len * 2 * d` and is unused by `compute_root_logits`.
        for t in 0..m {
            ws.head_aff_in[t * d..(t + 1) * d].copy_from_slice(hidden);
        }
        compute_root_logits(
            &self.head,
            &self.emb_pos,
            &self.emb_root,
            &ws.head_aff_in[..m * d],
            m,
            d,
            d_stride,
            c.n_pos,
            c.n_roots,
            Some(pos_ids),
            &ws.pos_logits,
            &mut ws.pred_pos,
            &mut ws.head_e_pos,
            &mut ws.x_q,
            &mut ws.x_scales,
            &mut ws.head_buf1,
            &mut ws.head_buf2,
            &mut ws.root_logits,
            backend,
        );
    }

    /// Batched root logits for arbitrarily many `pos_ids`, chunked into `ws.max_len` slices and written to `out[..pos_ids.len() * n_roots]`.
    pub fn forward_root_logits_batch_from_hidden_into(
        &self,
        hidden: &[f32],
        pos_ids: &[usize],
        ws: &mut Workspace,
        out: &mut [f32],
        backend: Backend,
    ) {
        let n_roots = self.config.n_roots;
        let need = pos_ids
            .len()
            .checked_mul(n_roots)
            .expect("root logits batch output overflow");
        assert!(
            out.len() >= need,
            "out shorter than pos_ids.len() * n_roots"
        );
        if pos_ids.is_empty() {
            return;
        }
        let chunk_max = ws.max_len.max(1);
        for (ci, chunk) in pos_ids.chunks(chunk_max).enumerate() {
            self.forward_root_logits_batch_from_hidden(hidden, chunk, ws, backend);
            let start = ci * chunk_max * n_roots;
            let len = chunk.len() * n_roots;
            out[start..start + len].copy_from_slice(&ws.root_logits[..len]);
        }
    }

    /// Computes `ws.pos_logits[..n_pos]` and `ws.root_logits[..n_roots]` for `pos_id` from `hidden`, skipping affix heads.
    pub fn forward_head_pos_root_at(
        &self,
        hidden: &[f32],
        pos_id: usize,
        ws: &mut Workspace,
        backend: Backend,
    ) {
        self.forward_pos_logits_hidden(hidden, ws, backend);
        self.forward_root_logits_from_hidden(hidden, pos_id, ws, backend);
    }

    // Reads hidden rows `start..start + seq_len`; every output starts at row 0.
    fn forward_head_rows(
        &self,
        start: usize,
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
        let hidden = &ws.x[start * d..(start + seq_len) * d];

        // POS logits batched over all tokens.
        compute_pos_logits(
            h,
            hidden,
            seq_len,
            d,
            d_stride,
            c.n_pos,
            &mut ws.x_q,
            &mut ws.x_scales,
            &mut ws.pos_logits,
            backend,
        );

        let d2_stride = pad_stride_32(2 * d);

        // Root logits conditioned on predicted POS.
        compute_root_logits(
            h,
            &self.emb_pos,
            &self.emb_root,
            hidden,
            seq_len,
            d,
            d_stride,
            c.n_pos,
            c.n_roots,
            force_pos,
            &ws.pos_logits,
            &mut ws.pred_pos,
            &mut ws.head_e_pos,
            &mut ws.x_q,
            &mut ws.x_scales,
            &mut ws.head_buf1,
            &mut ws.head_buf2,
            &mut ws.root_logits,
            backend,
        );

        // Affix logits conditioned on predicted POS and root.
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
        silu_inplace(&mut ws.head_buf1[..seq_len * d], backend);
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
        add_inplace_f32(
            &mut ws.head_buf2[..seq_len * d],
            &ws.x[start * d..(start + seq_len) * d],
            backend,
        );
        if h.excl_w.is_i8() || h.rep_w.is_i8() {
            quantize_matrix_i8(
                &ws.head_buf2[..seq_len * d],
                seq_len,
                d,
                d_stride,
                &mut ws.x_q[..seq_len * d_stride],
                &mut ws.x_scales[..seq_len],
            );
        }
        if c.n_excl_logits > 0 {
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
        }
        if c.n_rep > 0 {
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
}

#[allow(clippy::too_many_arguments)]
fn compute_pos_logits(
    head: &FactoredHead,
    hidden: &[f32],
    seq_len: usize,
    d: usize,
    d_stride: usize,
    n_pos: usize,
    x_q: &mut [i8],
    x_scales: &mut [f32],
    pos_logits: &mut [f32],
    backend: Backend,
) {
    if matches!(head.pos_w, Linear::I8(_)) {
        quantize_matrix_i8(
            hidden,
            seq_len,
            d,
            d_stride,
            &mut x_q[..seq_len * d_stride],
            &mut x_scales[..seq_len],
        );
    }
    head.pos_w.forward_batch(
        hidden,
        &x_q[..seq_len * d_stride],
        &x_scales[..seq_len],
        d_stride,
        seq_len,
        Some(&head.pos_b),
        &mut pos_logits[..seq_len * n_pos],
        backend,
    );
}

#[allow(clippy::too_many_arguments)]
fn compute_root_logits(
    head: &FactoredHead,
    emb_pos: &Linear,
    emb_root: &Linear,
    hidden: &[f32],
    seq_len: usize,
    d: usize,
    d_stride: usize,
    n_pos: usize,
    n_roots: usize,
    force_pos: Option<&[usize]>,
    pos_logits: &[f32],
    pred_pos: &mut [usize],
    head_e_pos: &mut [f32],
    x_q: &mut [i8],
    x_scales: &mut [f32],
    head_buf1: &mut [f32],
    head_buf2: &mut [f32],
    root_logits: &mut [f32],
    backend: Backend,
) {
    let root_out = head.root_out_w.as_ref().unwrap_or(emb_root);
    for t in 0..seq_len {
        let p_logits = &pos_logits[t * n_pos..(t + 1) * n_pos];
        let p = force_pos.map_or_else(|| argmax(p_logits), |fp| fp[t]);
        pred_pos[t] = p;
        emb_pos.dequant_row_into(p, &mut head_e_pos[t * d..(t + 1) * d]);
    }
    match &head.cond_pos {
        CondPos::Linear { weight, bias } => {
            if matches!(weight, Linear::I8(_)) {
                quantize_matrix_i8(
                    &head_e_pos[..seq_len * d],
                    seq_len,
                    d,
                    d_stride,
                    &mut x_q[..seq_len * d_stride],
                    &mut x_scales[..seq_len],
                );
            }
            weight.forward_batch(
                &head_e_pos[..seq_len * d],
                &x_q[..seq_len * d_stride],
                &x_scales[..seq_len],
                d_stride,
                seq_len,
                bias.as_deref(),
                &mut head_buf1[..seq_len * d],
                backend,
            );
        }
        CondPos::Mlp2 { w1, b1, w2, b2 } => {
            if matches!(w1, Linear::I8(_)) {
                quantize_matrix_i8(
                    &head_e_pos[..seq_len * d],
                    seq_len,
                    d,
                    d_stride,
                    &mut x_q[..seq_len * d_stride],
                    &mut x_scales[..seq_len],
                );
            }
            w1.forward_batch(
                &head_e_pos[..seq_len * d],
                &x_q[..seq_len * d_stride],
                &x_scales[..seq_len],
                d_stride,
                seq_len,
                b1.as_deref(),
                &mut head_buf2[..seq_len * d],
                backend,
            );
            silu_inplace(&mut head_buf2[..seq_len * d], backend);
            if matches!(w2, Linear::I8(_)) {
                quantize_matrix_i8(
                    &head_buf2[..seq_len * d],
                    seq_len,
                    d,
                    d_stride,
                    &mut x_q[..seq_len * d_stride],
                    &mut x_scales[..seq_len],
                );
            }
            w2.forward_batch(
                &head_buf2[..seq_len * d],
                &x_q[..seq_len * d_stride],
                &x_scales[..seq_len],
                d_stride,
                seq_len,
                b2.as_deref(),
                &mut head_buf1[..seq_len * d],
                backend,
            );
        }
    }
    add_inplace_f32(
        &mut head_buf1[..seq_len * d],
        &hidden[..seq_len * d],
        backend,
    );
    if matches!(head.root_proj_w, Linear::I8(_)) {
        quantize_matrix_i8(
            &head_buf1[..seq_len * d],
            seq_len,
            d,
            d_stride,
            &mut x_q[..seq_len * d_stride],
            &mut x_scales[..seq_len],
        );
    }
    head.root_proj_w.forward_batch(
        &head_buf1[..seq_len * d],
        &x_q[..seq_len * d_stride],
        &x_scales[..seq_len],
        d_stride,
        seq_len,
        None,
        &mut head_buf2[..seq_len * d],
        backend,
    );
    if matches!(root_out, Linear::I8(_)) {
        quantize_matrix_i8(
            &head_buf2[..seq_len * d],
            seq_len,
            d,
            d_stride,
            &mut x_q[..seq_len * d_stride],
            &mut x_scales[..seq_len],
        );
    }
    root_out.forward_batch(
        &head_buf2[..seq_len * d],
        &x_q[..seq_len * d_stride],
        &x_scales[..seq_len],
        d_stride,
        seq_len,
        Some(&head.root_b),
        &mut root_logits[..seq_len * n_roots],
        backend,
    );
}
