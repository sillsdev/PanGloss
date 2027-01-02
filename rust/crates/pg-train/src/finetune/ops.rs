//! Pure-Rust scalar forward and backward primitives for `TargetC43` ADR 0003 fine-tuning.

/// Dot product of two equal-length slices.
#[inline]
pub(super) fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        sum += x * y;
    }
    sum
}

/// `out[r] = dot(W[r], x)` for `W` shape `(rows, cols)`.
pub(super) fn matvec(w: &[f32], rows: usize, cols: usize, x: &[f32], out: &mut [f32]) {
    for r in 0..rows {
        out[r] = dot(&w[r * cols..(r + 1) * cols], x);
    }
}

/// `out[r] = dot(W[r], x) + b[r]` for `W` shape `(rows, cols)`.
pub(super) fn matvec_bias(
    w: &[f32],
    b: &[f32],
    rows: usize,
    cols: usize,
    x: &[f32],
    out: &mut [f32],
) {
    for r in 0..rows {
        out[r] = dot(&w[r * cols..(r + 1) * cols], x) + b[r];
    }
}

/// Accumulate backward gradients for `out = W @ x (+ b)`: `d_w += d_out @ x^T`, `d_x += W^T @ d_out`, optional `d_b += d_out`.
#[allow(clippy::too_many_arguments)]
pub(super) fn matvec_backward(
    w: &[f32],
    rows: usize,
    cols: usize,
    x: &[f32],
    d_out: &[f32],
    d_w: &mut [f32],
    d_b: Option<&mut [f32]>,
    d_x: &mut [f32],
) {
    if let Some(db) = d_b {
        for r in 0..rows {
            db[r] += d_out[r];
        }
    }
    for r in 0..rows {
        let g = d_out[r];
        if g == 0.0 {
            continue;
        }
        let w_row = &w[r * cols..(r + 1) * cols];
        let dw_row = &mut d_w[r * cols..(r + 1) * cols];
        for c in 0..cols {
            dw_row[c] += g * x[c];
            d_x[c] += g * w_row[c];
        }
    }
}

/// RMSNorm forward: returns `inv_rms = (mean(x^2) + eps)^(-1/2)` for backward reuse.
#[inline]
pub(super) fn rms_norm_forward(x: &[f32], weight: &[f32], eps: f32, out: &mut [f32]) -> f32 {
    let n = x.len() as f32;
    let mut ss = 0.0f32;
    for &v in x {
        ss += v * v;
    }
    let inv = (ss / n + eps).sqrt().recip();
    for j in 0..x.len() {
        out[j] = x[j] * inv * weight[j];
    }
    inv
}

/// RMSNorm backward accumulating into `d_x` and `d_weight`.
#[inline]
pub(super) fn rms_norm_backward(
    x: &[f32],
    weight: &[f32],
    inv: f32,
    d_out: &[f32],
    d_x: &mut [f32],
    d_weight: &mut [f32],
) {
    let n = x.len() as f32;
    let mut dot_sum = 0.0f32;
    for j in 0..x.len() {
        let x_hat = x[j] * inv;
        d_weight[j] += d_out[j] * x_hat;
        dot_sum += d_out[j] * weight[j] * x_hat;
    }
    let mean_term = dot_sum / n;
    for j in 0..x.len() {
        let x_hat = x[j] * inv;
        d_x[j] += inv * (d_out[j] * weight[j] - x_hat * mean_term);
    }
}

/// Interleaved RoPE forward in-place.
#[inline]
pub(super) fn apply_rope_inplace(vec: &mut [f32], cos: &[f32], sin: &[f32]) {
    for j in 0..cos.len() {
        let c = cos[j];
        let s = sin[j];
        let x0 = vec[2 * j];
        let x1 = vec[2 * j + 1];
        vec[2 * j] = x0 * c - x1 * s;
        vec[2 * j + 1] = x0 * s + x1 * c;
    }
}

/// Transpose of interleaved RoPE rotation (inverse angle) in-place.
#[inline]
pub(super) fn apply_rope_backward_inplace(d_vec: &mut [f32], cos: &[f32], sin: &[f32]) {
    for j in 0..cos.len() {
        let c = cos[j];
        let s = sin[j];
        let g0 = d_vec[2 * j];
        let g1 = d_vec[2 * j + 1];
        d_vec[2 * j] = g0 * c + g1 * s;
        d_vec[2 * j + 1] = -g0 * s + g1 * c;
    }
}

#[inline]
pub(super) fn sigmoid(x: f32) -> f32 {
    if x >= 0.0 {
        let e = (-x).exp();
        1.0 / (1.0 + e)
    } else {
        let e = x.exp();
        e / (1.0 + e)
    }
}

#[inline]
pub(super) fn silu(x: f32) -> f32 {
    x * sigmoid(x)
}

#[inline]
pub(super) fn silu_deriv(x: f32) -> f32 {
    let s = sigmoid(x);
    s * (1.0 + x * (1.0 - s))
}

/// Numerically stable softmax into `out`.
pub(super) fn softmax(logits: &[f32], out: &mut [f32]) {
    let mut max_v = f32::NEG_INFINITY;
    for &v in logits {
        if v > max_v {
            max_v = v;
        }
    }
    let mut sum = 0.0f32;
    for (o, &v) in out.iter_mut().zip(logits.iter()) {
        let e = (v - max_v).exp();
        *o = e;
        sum += e;
    }
    let inv = sum.recip();
    for o in out.iter_mut() {
        *o *= inv;
    }
}

/// Softmax backward: given `p = softmax(logits)` and `d_p`, accumulates `d_logits += p * (d_p - dot(p, d_p))`.
pub(super) fn softmax_backward_add(p: &[f32], d_p: &[f32], d_logits: &mut [f32]) {
    let dp_dot = dot(p, d_p);
    for i in 0..p.len() {
        d_logits[i] += p[i] * (d_p[i] - dp_dot);
    }
}

/// Cross-entropy loss with logits scaled by `scale`, accumulating `d_logits += scale * (softmax - one_hot)`.
pub(super) fn cross_entropy_backward(
    logits: &[f32],
    target: usize,
    scale: f32,
    d_logits: &mut [f32],
    probs_buf: &mut [f32],
) -> f32 {
    let n = logits.len();
    let mut max_v = f32::NEG_INFINITY;
    for &v in logits {
        if v > max_v {
            max_v = v;
        }
    }
    let mut sum = 0.0f32;
    for i in 0..n {
        let e = (logits[i] - max_v).exp();
        probs_buf[i] = e;
        sum += e;
    }
    let inv = sum.recip();
    let loss = -((logits[target] - max_v) - sum.ln());
    for i in 0..n {
        let one_hot = if i == target { 1.0 } else { 0.0 };
        d_logits[i] += scale * (probs_buf[i] * inv - one_hot);
    }
    loss * scale
}

/// Numerically stable binary cross-entropy with logits, accumulating `d_logits += scale * (sigmoid(z) - y)`.
#[inline]
pub(super) fn bce_with_logits_backward(
    logit: f32,
    target: f32,
    scale: f32,
    d_logit: &mut f32,
) -> f32 {
    let loss = logit.max(0.0) - logit * target + (1.0 + (-logit.abs()).exp()).ln();
    let p = sigmoid(logit);
    *d_logit += scale * (p - target);
    loss * scale
}

/// Deterministic zero-dependency SplitMix64 PRNG for shuffling batches.
pub(super) struct ShuffleRng {
    state: u64,
}

impl ShuffleRng {
    pub(super) fn new(seed: u64) -> Self {
        Self {
            state: seed ^ 0x9e37_79b9_7f4a_7c15,
        }
    }

    pub(super) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(super) fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = (self.next_u64() % (i as u64 + 1)) as usize;
            items.swap(i, j);
        }
    }
}
