//! `aarch64` NEON (`+dotprod` and baseline) INT8 GEMM/GEMV micro-kernels; `[-127, 127]` inputs guarantee bit-exact `i32` sums.

use core::arch::aarch64::{
    int32x4_t, int8x16_t, vaddvq_s32, vcombine_s16, vcvtq_s32_f32, vdotq_s32, vdupq_n_f32,
    vdupq_n_s32, vget_high_s8, vget_lane_s32, vget_low_s8, vld1q_f32, vld1q_s8, vmaxq_f32,
    vminq_f32, vmlal_s8, vmovn_s16, vmovn_s32, vmull_s8, vmulq_f32, vpadalq_s16,
    vreinterpret_s32_s8, vrndnq_f32,
};

use super::PackedI8Matrix;

#[inline]
unsafe fn dot16_i8_neon_acc(acc: int32x4_t, a: int8x16_t, b: int8x16_t) -> int32x4_t {
    let lo = vmull_s8(vget_low_s8(a), vget_low_s8(b));
    let sum = vmlal_s8(lo, vget_high_s8(a), vget_high_s8(b));
    vpadalq_s16(acc, sum)
}

/// Exact baseline NEON dot product for `i8` slices (`len % 16 == 0`).
/// # Safety
/// SAFETY: Caller ensures `a` and `b` are in `[-127, 127]` (or at most one side has `-128`, keeping 2-product `i16` sums `<= 127 * 128 * 2 = 32,512 <= i16::MAX`) and `K` does not overflow `i32`.
pub unsafe fn dot_i8_neon(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len(), "dot_i8_neon length mismatch");
    assert_eq!(a.len() % 16, 0, "dot_i8_neon length must be multiple of 16");
    let mut acc = vdupq_n_s32(0);
    let mut k = 0;
    let len = a.len();
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    while k < len {
        let va = vld1q_s8(ap.add(k));
        let vb = vld1q_s8(bp.add(k));
        acc = dot16_i8_neon_acc(acc, va, vb);
        k += 16;
    }
    vaddvq_s32(acc)
}

/// Baseline NEON `4x16` matrix-vector product.
/// # Safety
/// SAFETY: Caller ensures `x_q` is in `[-127, 127]` (or `[-128, 127]` against `w` clamped to `[-127, 127]`).
pub unsafe fn matvec_i8_neon_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scale: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    w.assert_invariants();
    let stride = w.row_stride;
    let rows = w.rows;
    assert_eq!(stride % 16, 0, "row_stride must be multiple of 16");
    assert!(x_q.len() >= stride, "x_q shorter than row_stride");
    assert!(out.len() >= rows, "out shorter than rows");
    if let Some(b) = bias {
        assert!(b.len() >= rows, "bias shorter than rows");
    }
    let blocks4 = rows / 4;
    let wp = w.data.as_ptr();
    let xp = x_q.as_ptr();

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let p0 = wp.add(r0 * stride);
        let p1 = wp.add((r0 + 1) * stride);
        let p2 = wp.add((r0 + 2) * stride);
        let p3 = wp.add((r0 + 3) * stride);

        let mut acc0 = vdupq_n_s32(0);
        let mut acc1 = vdupq_n_s32(0);
        let mut acc2 = vdupq_n_s32(0);
        let mut acc3 = vdupq_n_s32(0);

        let mut k = 0;
        while k < stride {
            let va = vld1q_s8(xp.add(k));
            acc0 = dot16_i8_neon_acc(acc0, va, vld1q_s8(p0.add(k)));
            acc1 = dot16_i8_neon_acc(acc1, va, vld1q_s8(p1.add(k)));
            acc2 = dot16_i8_neon_acc(acc2, va, vld1q_s8(p2.add(k)));
            acc3 = dot16_i8_neon_acc(acc3, va, vld1q_s8(p3.add(k)));
            k += 16;
        }

        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);
        out[r0] = (vaddvq_s32(acc0) as f32) * (w.scales[r0] * x_scale) + b0;
        out[r0 + 1] = (vaddvq_s32(acc1) as f32) * (w.scales[r0 + 1] * x_scale) + b1;
        out[r0 + 2] = (vaddvq_s32(acc2) as f32) * (w.scales[r0 + 2] * x_scale) + b2;
        out[r0 + 3] = (vaddvq_s32(acc3) as f32) * (w.scales[r0 + 3] * x_scale) + b3;
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let acc = dot_i8_neon(&x_q[..stride], row);
        let br = bias.map_or(0.0, |b| b[r]);
        out[r] = (acc as f32) * (w.scales[r] * x_scale) + br;
    }
}

/// Baseline NEON `4x16` matrix-matrix product (2 tokens x 4 weight rows).
/// # Safety
/// SAFETY: Caller ensures `x_q` is in `[-127, 127]` (or `[-128, 127]` against `w` clamped to `[-127, 127]`).
pub unsafe fn matmul_i8_neon_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scales: &[f32],
    x_stride: usize,
    m: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    w.assert_invariants();
    let stride = w.row_stride;
    let rows = w.rows;
    assert_eq!(stride % 16, 0, "row_stride must be multiple of 16");
    assert!(x_stride >= stride, "x_stride < row_stride");
    assert!(x_scales.len() >= m, "x_scales shorter than m");
    let need_x = m.checked_mul(x_stride).expect("x_q size overflow");
    let need_out = m.checked_mul(rows).expect("out size overflow");
    assert!(x_q.len() >= need_x, "x_q shorter than m * x_stride");
    assert!(out.len() >= need_out, "out shorter than m * rows");
    if let Some(b) = bias {
        assert!(b.len() >= rows, "bias shorter than rows");
    }
    let blocks4 = rows / 4;
    let wp = w.data.as_ptr();

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let p0 = wp.add(r0 * stride);
        let p1 = wp.add((r0 + 1) * stride);
        let p2 = wp.add((r0 + 2) * stride);
        let p3 = wp.add((r0 + 3) * stride);
        let s0 = w.scales[r0];
        let s1 = w.scales[r0 + 1];
        let s2 = w.scales[r0 + 2];
        let s3 = w.scales[r0 + 3];
        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);

        let mut t = 0;
        while t + 1 < m {
            let xp0 = x_q.as_ptr().add(t * x_stride);
            let xp1 = x_q.as_ptr().add((t + 1) * x_stride);
            let xs0 = x_scales[t];
            let xs1 = x_scales[t + 1];

            let mut a00 = vdupq_n_s32(0);
            let mut a10 = vdupq_n_s32(0);
            let mut a20 = vdupq_n_s32(0);
            let mut a30 = vdupq_n_s32(0);
            let mut a01 = vdupq_n_s32(0);
            let mut a11 = vdupq_n_s32(0);
            let mut a21 = vdupq_n_s32(0);
            let mut a31 = vdupq_n_s32(0);

            let mut k = 0;
            while k < stride {
                let vx0 = vld1q_s8(xp0.add(k));
                let vx1 = vld1q_s8(xp1.add(k));

                let vw0 = vld1q_s8(p0.add(k));
                a00 = dot16_i8_neon_acc(a00, vx0, vw0);
                a01 = dot16_i8_neon_acc(a01, vx1, vw0);

                let vw1 = vld1q_s8(p1.add(k));
                a10 = dot16_i8_neon_acc(a10, vx0, vw1);
                a11 = dot16_i8_neon_acc(a11, vx1, vw1);

                let vw2 = vld1q_s8(p2.add(k));
                a20 = dot16_i8_neon_acc(a20, vx0, vw2);
                a21 = dot16_i8_neon_acc(a21, vx1, vw2);

                let vw3 = vld1q_s8(p3.add(k));
                a30 = dot16_i8_neon_acc(a30, vx0, vw3);
                a31 = dot16_i8_neon_acc(a31, vx1, vw3);
                k += 16;
            }

            let base0 = t * rows + r0;
            out[base0] = (vaddvq_s32(a00) as f32) * (s0 * xs0) + b0;
            out[base0 + 1] = (vaddvq_s32(a10) as f32) * (s1 * xs0) + b1;
            out[base0 + 2] = (vaddvq_s32(a20) as f32) * (s2 * xs0) + b2;
            out[base0 + 3] = (vaddvq_s32(a30) as f32) * (s3 * xs0) + b3;

            let base1 = (t + 1) * rows + r0;
            out[base1] = (vaddvq_s32(a01) as f32) * (s0 * xs1) + b0;
            out[base1 + 1] = (vaddvq_s32(a11) as f32) * (s1 * xs1) + b1;
            out[base1 + 2] = (vaddvq_s32(a21) as f32) * (s2 * xs1) + b2;
            out[base1 + 3] = (vaddvq_s32(a31) as f32) * (s3 * xs1) + b3;
            t += 2;
        }
        if t < m {
            let xp = x_q.as_ptr().add(t * x_stride);
            let xs = x_scales[t];
            let mut a0 = vdupq_n_s32(0);
            let mut a1 = vdupq_n_s32(0);
            let mut a2 = vdupq_n_s32(0);
            let mut a3 = vdupq_n_s32(0);
            let mut k = 0;
            while k < stride {
                let vx = vld1q_s8(xp.add(k));
                a0 = dot16_i8_neon_acc(a0, vx, vld1q_s8(p0.add(k)));
                a1 = dot16_i8_neon_acc(a1, vx, vld1q_s8(p1.add(k)));
                a2 = dot16_i8_neon_acc(a2, vx, vld1q_s8(p2.add(k)));
                a3 = dot16_i8_neon_acc(a3, vx, vld1q_s8(p3.add(k)));
                k += 16;
            }
            let base = t * rows + r0;
            out[base] = (vaddvq_s32(a0) as f32) * (s0 * xs) + b0;
            out[base + 1] = (vaddvq_s32(a1) as f32) * (s1 * xs) + b1;
            out[base + 2] = (vaddvq_s32(a2) as f32) * (s2 * xs) + b2;
            out[base + 3] = (vaddvq_s32(a3) as f32) * (s3 * xs) + b3;
        }
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let sr = w.scales[r];
        let br = bias.map_or(0.0, |b| b[r]);
        for t in 0..m {
            let xt = &x_q[t * x_stride..t * x_stride + stride];
            let acc = dot_i8_neon(xt, row);
            out[t * rows + r] = (acc as f32) * (sr * x_scales[t]) + br;
        }
    }
}

/// Exact `+dotprod` (`vdotq_s32`) dot product for `i8` slices (`len % 16 == 0`).
/// # Safety
/// SAFETY: Caller ensures ARMv8.2 `+dotprod` support and `K` does not overflow `i32`.
#[target_feature(enable = "dotprod")]
pub unsafe fn dot_i8_neon_dotprod(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len(), "dot_i8_neon_dotprod length mismatch");
    assert_eq!(
        a.len() % 16,
        0,
        "dot_i8_neon_dotprod length must be multiple of 16"
    );
    let mut acc = vdupq_n_s32(0);
    let mut k = 0;
    let len = a.len();
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    while k < len {
        acc = vdotq_s32(acc, vld1q_s8(ap.add(k)), vld1q_s8(bp.add(k)));
        k += 16;
    }
    vaddvq_s32(acc)
}

/// `+dotprod` (`vdotq_s32`) `4x16` matrix-vector product.
/// # Safety
/// SAFETY: Caller ensures ARMv8.2 `+dotprod` support and `K` does not overflow `i32`.
#[target_feature(enable = "dotprod")]
pub unsafe fn matvec_i8_neon_dotprod_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scale: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    w.assert_invariants();
    let stride = w.row_stride;
    let rows = w.rows;
    assert_eq!(stride % 16, 0, "row_stride must be multiple of 16");
    assert!(x_q.len() >= stride, "x_q shorter than row_stride");
    assert!(out.len() >= rows, "out shorter than rows");
    if let Some(b) = bias {
        assert!(b.len() >= rows, "bias shorter than rows");
    }
    let blocks4 = rows / 4;
    let wp = w.data.as_ptr();
    let xp = x_q.as_ptr();

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let p0 = wp.add(r0 * stride);
        let p1 = wp.add((r0 + 1) * stride);
        let p2 = wp.add((r0 + 2) * stride);
        let p3 = wp.add((r0 + 3) * stride);

        let mut acc0 = vdupq_n_s32(0);
        let mut acc1 = vdupq_n_s32(0);
        let mut acc2 = vdupq_n_s32(0);
        let mut acc3 = vdupq_n_s32(0);

        let mut k = 0;
        while k < stride {
            let va = vld1q_s8(xp.add(k));
            acc0 = vdotq_s32(acc0, va, vld1q_s8(p0.add(k)));
            acc1 = vdotq_s32(acc1, va, vld1q_s8(p1.add(k)));
            acc2 = vdotq_s32(acc2, va, vld1q_s8(p2.add(k)));
            acc3 = vdotq_s32(acc3, va, vld1q_s8(p3.add(k)));
            k += 16;
        }

        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);
        out[r0] = (vaddvq_s32(acc0) as f32) * (w.scales[r0] * x_scale) + b0;
        out[r0 + 1] = (vaddvq_s32(acc1) as f32) * (w.scales[r0 + 1] * x_scale) + b1;
        out[r0 + 2] = (vaddvq_s32(acc2) as f32) * (w.scales[r0 + 2] * x_scale) + b2;
        out[r0 + 3] = (vaddvq_s32(acc3) as f32) * (w.scales[r0 + 3] * x_scale) + b3;
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let acc = dot_i8_neon_dotprod(&x_q[..stride], row);
        let br = bias.map_or(0.0, |b| b[r]);
        out[r] = (acc as f32) * (w.scales[r] * x_scale) + br;
    }
}

/// `+dotprod` (`vdotq_s32`) `4x16` matrix-matrix product (4x4 main tile, 2x4 and 1x4 tails).
/// # Safety
/// SAFETY: Caller ensures ARMv8.2 `+dotprod` support and `K` does not overflow `i32`.
#[target_feature(enable = "dotprod")]
pub unsafe fn matmul_i8_neon_dotprod_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scales: &[f32],
    x_stride: usize,
    m: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    w.assert_invariants();
    let stride = w.row_stride;
    let rows = w.rows;
    assert_eq!(stride % 16, 0, "row_stride must be multiple of 16");
    assert!(x_stride >= stride, "x_stride < row_stride");
    assert!(x_scales.len() >= m, "x_scales shorter than m");
    let need_x = m.checked_mul(x_stride).expect("x_q size overflow");
    let need_out = m.checked_mul(rows).expect("out size overflow");
    assert!(x_q.len() >= need_x, "x_q shorter than m * x_stride");
    assert!(out.len() >= need_out, "out shorter than m * rows");
    if let Some(b) = bias {
        assert!(b.len() >= rows, "bias shorter than rows");
    }
    let blocks4 = rows / 4;
    let wp = w.data.as_ptr();

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let p0 = wp.add(r0 * stride);
        let p1 = wp.add((r0 + 1) * stride);
        let p2 = wp.add((r0 + 2) * stride);
        let p3 = wp.add((r0 + 3) * stride);
        let s0 = w.scales[r0];
        let s1 = w.scales[r0 + 1];
        let s2 = w.scales[r0 + 2];
        let s3 = w.scales[r0 + 3];
        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);

        let mut t = 0;
        while t + 3 < m {
            let xp0 = x_q.as_ptr().add(t * x_stride);
            let xp1 = x_q.as_ptr().add((t + 1) * x_stride);
            let xp2 = x_q.as_ptr().add((t + 2) * x_stride);
            let xp3 = x_q.as_ptr().add((t + 3) * x_stride);

            let mut a00 = vdupq_n_s32(0);
            let mut a10 = vdupq_n_s32(0);
            let mut a20 = vdupq_n_s32(0);
            let mut a30 = vdupq_n_s32(0);
            let mut a01 = vdupq_n_s32(0);
            let mut a11 = vdupq_n_s32(0);
            let mut a21 = vdupq_n_s32(0);
            let mut a31 = vdupq_n_s32(0);
            let mut a02 = vdupq_n_s32(0);
            let mut a12 = vdupq_n_s32(0);
            let mut a22 = vdupq_n_s32(0);
            let mut a32 = vdupq_n_s32(0);
            let mut a03 = vdupq_n_s32(0);
            let mut a13 = vdupq_n_s32(0);
            let mut a23 = vdupq_n_s32(0);
            let mut a33 = vdupq_n_s32(0);

            let mut k = 0;
            while k < stride {
                let vx0 = vld1q_s8(xp0.add(k));
                let vx1 = vld1q_s8(xp1.add(k));
                let vx2 = vld1q_s8(xp2.add(k));
                let vx3 = vld1q_s8(xp3.add(k));

                let vw0 = vld1q_s8(p0.add(k));
                a00 = vdotq_s32(a00, vx0, vw0);
                a01 = vdotq_s32(a01, vx1, vw0);
                a02 = vdotq_s32(a02, vx2, vw0);
                a03 = vdotq_s32(a03, vx3, vw0);

                let vw1 = vld1q_s8(p1.add(k));
                a10 = vdotq_s32(a10, vx0, vw1);
                a11 = vdotq_s32(a11, vx1, vw1);
                a12 = vdotq_s32(a12, vx2, vw1);
                a13 = vdotq_s32(a13, vx3, vw1);

                let vw2 = vld1q_s8(p2.add(k));
                a20 = vdotq_s32(a20, vx0, vw2);
                a21 = vdotq_s32(a21, vx1, vw2);
                a22 = vdotq_s32(a22, vx2, vw2);
                a23 = vdotq_s32(a23, vx3, vw2);

                let vw3 = vld1q_s8(p3.add(k));
                a30 = vdotq_s32(a30, vx0, vw3);
                a31 = vdotq_s32(a31, vx1, vw3);
                a32 = vdotq_s32(a32, vx2, vw3);
                a33 = vdotq_s32(a33, vx3, vw3);
                k += 16;
            }

            let xs0 = x_scales[t];
            let base0 = t * rows + r0;
            out[base0] = (vaddvq_s32(a00) as f32) * (s0 * xs0) + b0;
            out[base0 + 1] = (vaddvq_s32(a10) as f32) * (s1 * xs0) + b1;
            out[base0 + 2] = (vaddvq_s32(a20) as f32) * (s2 * xs0) + b2;
            out[base0 + 3] = (vaddvq_s32(a30) as f32) * (s3 * xs0) + b3;

            let xs1 = x_scales[t + 1];
            let base1 = (t + 1) * rows + r0;
            out[base1] = (vaddvq_s32(a01) as f32) * (s0 * xs1) + b0;
            out[base1 + 1] = (vaddvq_s32(a11) as f32) * (s1 * xs1) + b1;
            out[base1 + 2] = (vaddvq_s32(a21) as f32) * (s2 * xs1) + b2;
            out[base1 + 3] = (vaddvq_s32(a31) as f32) * (s3 * xs1) + b3;

            let xs2 = x_scales[t + 2];
            let base2 = (t + 2) * rows + r0;
            out[base2] = (vaddvq_s32(a02) as f32) * (s0 * xs2) + b0;
            out[base2 + 1] = (vaddvq_s32(a12) as f32) * (s1 * xs2) + b1;
            out[base2 + 2] = (vaddvq_s32(a22) as f32) * (s2 * xs2) + b2;
            out[base2 + 3] = (vaddvq_s32(a32) as f32) * (s3 * xs2) + b3;

            let xs3 = x_scales[t + 3];
            let base3 = (t + 3) * rows + r0;
            out[base3] = (vaddvq_s32(a03) as f32) * (s0 * xs3) + b0;
            out[base3 + 1] = (vaddvq_s32(a13) as f32) * (s1 * xs3) + b1;
            out[base3 + 2] = (vaddvq_s32(a23) as f32) * (s2 * xs3) + b2;
            out[base3 + 3] = (vaddvq_s32(a33) as f32) * (s3 * xs3) + b3;
            t += 4;
        }
        while t + 1 < m {
            let xp0 = x_q.as_ptr().add(t * x_stride);
            let xp1 = x_q.as_ptr().add((t + 1) * x_stride);
            let xs0 = x_scales[t];
            let xs1 = x_scales[t + 1];

            let mut a00 = vdupq_n_s32(0);
            let mut a10 = vdupq_n_s32(0);
            let mut a20 = vdupq_n_s32(0);
            let mut a30 = vdupq_n_s32(0);
            let mut a01 = vdupq_n_s32(0);
            let mut a11 = vdupq_n_s32(0);
            let mut a21 = vdupq_n_s32(0);
            let mut a31 = vdupq_n_s32(0);

            let mut k = 0;
            while k < stride {
                let vx0 = vld1q_s8(xp0.add(k));
                let vx1 = vld1q_s8(xp1.add(k));

                let vw0 = vld1q_s8(p0.add(k));
                a00 = vdotq_s32(a00, vx0, vw0);
                a01 = vdotq_s32(a01, vx1, vw0);

                let vw1 = vld1q_s8(p1.add(k));
                a10 = vdotq_s32(a10, vx0, vw1);
                a11 = vdotq_s32(a11, vx1, vw1);

                let vw2 = vld1q_s8(p2.add(k));
                a20 = vdotq_s32(a20, vx0, vw2);
                a21 = vdotq_s32(a21, vx1, vw2);

                let vw3 = vld1q_s8(p3.add(k));
                a30 = vdotq_s32(a30, vx0, vw3);
                a31 = vdotq_s32(a31, vx1, vw3);
                k += 16;
            }

            let base0 = t * rows + r0;
            out[base0] = (vaddvq_s32(a00) as f32) * (s0 * xs0) + b0;
            out[base0 + 1] = (vaddvq_s32(a10) as f32) * (s1 * xs0) + b1;
            out[base0 + 2] = (vaddvq_s32(a20) as f32) * (s2 * xs0) + b2;
            out[base0 + 3] = (vaddvq_s32(a30) as f32) * (s3 * xs0) + b3;

            let base1 = (t + 1) * rows + r0;
            out[base1] = (vaddvq_s32(a01) as f32) * (s0 * xs1) + b0;
            out[base1 + 1] = (vaddvq_s32(a11) as f32) * (s1 * xs1) + b1;
            out[base1 + 2] = (vaddvq_s32(a21) as f32) * (s2 * xs1) + b2;
            out[base1 + 3] = (vaddvq_s32(a31) as f32) * (s3 * xs1) + b3;
            t += 2;
        }
        if t < m {
            let xp = x_q.as_ptr().add(t * x_stride);
            let xs = x_scales[t];
            let mut a0 = vdupq_n_s32(0);
            let mut a1 = vdupq_n_s32(0);
            let mut a2 = vdupq_n_s32(0);
            let mut a3 = vdupq_n_s32(0);
            let mut k = 0;
            while k < stride {
                let vx = vld1q_s8(xp.add(k));
                a0 = vdotq_s32(a0, vx, vld1q_s8(p0.add(k)));
                a1 = vdotq_s32(a1, vx, vld1q_s8(p1.add(k)));
                a2 = vdotq_s32(a2, vx, vld1q_s8(p2.add(k)));
                a3 = vdotq_s32(a3, vx, vld1q_s8(p3.add(k)));
                k += 16;
            }
            let base = t * rows + r0;
            out[base] = (vaddvq_s32(a0) as f32) * (s0 * xs) + b0;
            out[base + 1] = (vaddvq_s32(a1) as f32) * (s1 * xs) + b1;
            out[base + 2] = (vaddvq_s32(a2) as f32) * (s2 * xs) + b2;
            out[base + 3] = (vaddvq_s32(a3) as f32) * (s3 * xs) + b3;
        }
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let sr = w.scales[r];
        let br = bias.map_or(0.0, |b| b[r]);
        for t in 0..m {
            let xt = &x_q[t * x_stride..t * x_stride + stride];
            let acc = dot_i8_neon_dotprod(xt, row);
            out[t * rows + r] = (acc as f32) * (sr * x_scales[t]) + br;
        }
    }
}

/// Bit-exact NEON quantization pass `(v * inv).round_ties_even().clamp(-127.0, 127.0) as i8`.
/// # Safety
/// SAFETY: Caller ensures `dst.len() >= src.len()` and `inv` is finite and positive.
pub unsafe fn quantize_scale_i8_neon(src: &[f32], inv: f32, dst: &mut [i8]) {
    let n = src.len();
    assert!(
        dst.len() >= n,
        "quantize_scale_i8_neon dst shorter than src"
    );
    let vinv = vdupq_n_f32(inv);
    let vmin = vdupq_n_f32(-127.0);
    let vmax = vdupq_n_f32(127.0);
    let sp = src.as_ptr();
    let dp = dst.as_mut_ptr();
    let mut i = 0;
    while i + 4 <= n {
        let v = vld1q_f32(sp.add(i));
        let r = vrndnq_f32(vmulq_f32(v, vinv));
        let c = vmaxq_f32(vminq_f32(r, vmax), vmin);
        let q32 = vcvtq_s32_f32(c);
        let q16 = vmovn_s32(q32);
        let q8 = vmovn_s16(vcombine_s16(q16, q16));
        let word = vget_lane_s32::<0>(vreinterpret_s32_s8(q8));
        dp.add(i).cast::<i32>().write_unaligned(word);
        i += 4;
    }
    while i < n {
        let q = (src[i] * inv).round_ties_even().clamp(-127.0, 127.0);
        dst[i] = q as i8;
        i += 1;
    }
}
