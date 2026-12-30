//! Architecture-specific SIMD INT8 GEMM / GEMV micro-kernels for `super`.

#[cfg(any(
    all(target_arch = "wasm32", target_feature = "simd128"),
    target_arch = "x86_64"
))]
use super::PackedI8Matrix;

// wasm32 +simd128 micro-kernel (`i16x8_extend_low/high_i8x16` + `i32x4_dot_i16x8`).

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
fn dot16_accumulate_simd128(
    acc: core::arch::wasm32::v128,
    a: core::arch::wasm32::v128,
    b: core::arch::wasm32::v128,
) -> core::arch::wasm32::v128 {
    use core::arch::wasm32::{
        i16x8_extend_high_i8x16, i16x8_extend_low_i8x16, i32x4_add, i32x4_dot_i16x8,
    };
    let a_lo = i16x8_extend_low_i8x16(a);
    let b_lo = i16x8_extend_low_i8x16(b);
    let a_hi = i16x8_extend_high_i8x16(a);
    let b_hi = i16x8_extend_high_i8x16(b);
    let p_lo = i32x4_dot_i16x8(a_lo, b_lo);
    let p_hi = i32x4_dot_i16x8(a_hi, b_hi);
    i32x4_add(acc, i32x4_add(p_lo, p_hi))
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
#[inline]
fn hsum_i32_simd128(v: core::arch::wasm32::v128) -> i32 {
    use core::arch::wasm32::i32x4_extract_lane;
    i32x4_extract_lane::<0>(v)
        + i32x4_extract_lane::<1>(v)
        + i32x4_extract_lane::<2>(v)
        + i32x4_extract_lane::<3>(v)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub fn dot_i8_simd128(a: &[i8], b: &[i8]) -> i32 {
    use core::arch::wasm32::{i32x4_splat, v128, v128_load};
    assert_eq!(a.len(), b.len(), "dot_i8_simd128 length mismatch");
    assert_eq!(
        a.len() % 16,
        0,
        "dot_i8_simd128 length must be multiple of 16"
    );
    let mut acc = i32x4_splat(0);
    let mut k = 0;
    let len = a.len();
    // Safety: a.len() == b.len() and len % 16 == 0 were asserted above, so every 16-byte load is in bounds.
    unsafe {
        let ap = a.as_ptr();
        let bp = b.as_ptr();
        while k < len {
            let va = v128_load(ap.add(k) as *const v128);
            let vb = v128_load(bp.add(k) as *const v128);
            acc = dot16_accumulate_simd128(acc, va, vb);
            k += 16;
        }
    }
    hsum_i32_simd128(acc)
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub fn matvec_i8_simd128_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scale: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    use core::arch::wasm32::{
        i16x8_extend_high_i8x16, i16x8_extend_low_i8x16, i32x4_add, i32x4_dot_i16x8, i32x4_splat,
        v128, v128_load,
    };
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
        let mut acc0 = i32x4_splat(0);
        let mut acc1 = i32x4_splat(0);
        let mut acc2 = i32x4_splat(0);
        let mut acc3 = i32x4_splat(0);
        // Safety: w.assert_invariants(), stride % 16 == 0, and x_q.len() >= stride guarantee all loads stay in bounds.
        unsafe {
            let p0 = wp.add(r0 * stride);
            let p1 = wp.add((r0 + 1) * stride);
            let p2 = wp.add((r0 + 2) * stride);
            let p3 = wp.add((r0 + 3) * stride);
            let mut k = 0;
            while k < stride {
                let va = v128_load(xp.add(k) as *const v128);
                let a_lo = i16x8_extend_low_i8x16(va);
                let a_hi = i16x8_extend_high_i8x16(va);

                let vb0 = v128_load(p0.add(k) as *const v128);
                acc0 = i32x4_add(
                    acc0,
                    i32x4_add(
                        i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb0)),
                        i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb0)),
                    ),
                );
                let vb1 = v128_load(p1.add(k) as *const v128);
                acc1 = i32x4_add(
                    acc1,
                    i32x4_add(
                        i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb1)),
                        i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb1)),
                    ),
                );
                let vb2 = v128_load(p2.add(k) as *const v128);
                acc2 = i32x4_add(
                    acc2,
                    i32x4_add(
                        i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb2)),
                        i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb2)),
                    ),
                );
                let vb3 = v128_load(p3.add(k) as *const v128);
                acc3 = i32x4_add(
                    acc3,
                    i32x4_add(
                        i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb3)),
                        i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb3)),
                    ),
                );
                k += 16;
            }
        }
        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);
        out[r0] = (hsum_i32_simd128(acc0) as f32) * (w.scales[r0] * x_scale) + b0;
        out[r0 + 1] = (hsum_i32_simd128(acc1) as f32) * (w.scales[r0 + 1] * x_scale) + b1;
        out[r0 + 2] = (hsum_i32_simd128(acc2) as f32) * (w.scales[r0 + 2] * x_scale) + b2;
        out[r0 + 3] = (hsum_i32_simd128(acc3) as f32) * (w.scales[r0 + 3] * x_scale) + b3;
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let acc = dot_i8_simd128(&x_q[..stride], row);
        let br = bias.map_or(0.0, |b| b[r]);
        out[r] = (acc as f32) * (w.scales[r] * x_scale) + br;
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub fn matmul_i8_simd128_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scales: &[f32],
    x_stride: usize,
    m: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    use core::arch::wasm32::{
        i16x8_extend_high_i8x16, i16x8_extend_low_i8x16, i32x4_add, i32x4_dot_i16x8, i32x4_splat,
        v128, v128_load,
    };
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
        let s0 = w.scales[r0];
        let s1 = w.scales[r0 + 1];
        let s2 = w.scales[r0 + 2];
        let s3 = w.scales[r0 + 3];
        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);

        // Safety: w.assert_invariants(), stride % 16 == 0, x_stride >= stride, and need_x/need_out
        // bounds assertions above guarantee every 16-byte load stays in bounds.
        unsafe {
            let p0 = wp.add(r0 * stride);
            let p1 = wp.add((r0 + 1) * stride);
            let p2 = wp.add((r0 + 2) * stride);
            let p3 = wp.add((r0 + 3) * stride);

            for t in 0..m {
                let xp = x_q.as_ptr().add(t * x_stride);
                let xs = x_scales[t];
                let mut acc0 = i32x4_splat(0);
                let mut acc1 = i32x4_splat(0);
                let mut acc2 = i32x4_splat(0);
                let mut acc3 = i32x4_splat(0);
                let mut k = 0;
                while k < stride {
                    let va = v128_load(xp.add(k) as *const v128);
                    let a_lo = i16x8_extend_low_i8x16(va);
                    let a_hi = i16x8_extend_high_i8x16(va);

                    let vb0 = v128_load(p0.add(k) as *const v128);
                    acc0 = i32x4_add(
                        acc0,
                        i32x4_add(
                            i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb0)),
                            i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb0)),
                        ),
                    );
                    let vb1 = v128_load(p1.add(k) as *const v128);
                    acc1 = i32x4_add(
                        acc1,
                        i32x4_add(
                            i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb1)),
                            i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb1)),
                        ),
                    );
                    let vb2 = v128_load(p2.add(k) as *const v128);
                    acc2 = i32x4_add(
                        acc2,
                        i32x4_add(
                            i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb2)),
                            i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb2)),
                        ),
                    );
                    let vb3 = v128_load(p3.add(k) as *const v128);
                    acc3 = i32x4_add(
                        acc3,
                        i32x4_add(
                            i32x4_dot_i16x8(a_lo, i16x8_extend_low_i8x16(vb3)),
                            i32x4_dot_i16x8(a_hi, i16x8_extend_high_i8x16(vb3)),
                        ),
                    );
                    k += 16;
                }
                let base = t * rows + r0;
                out[base] = (hsum_i32_simd128(acc0) as f32) * (s0 * xs) + b0;
                out[base + 1] = (hsum_i32_simd128(acc1) as f32) * (s1 * xs) + b1;
                out[base + 2] = (hsum_i32_simd128(acc2) as f32) * (s2 * xs) + b2;
                out[base + 3] = (hsum_i32_simd128(acc3) as f32) * (s3 * xs) + b3;
            }
        }
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let sr = w.scales[r];
        let br = bias.map_or(0.0, |b| b[r]);
        for t in 0..m {
            let xt = &x_q[t * x_stride..t * x_stride + stride];
            let acc = dot_i8_simd128(xt, row);
            out[t * rows + r] = (acc as f32) * (sr * x_scales[t]) + br;
        }
    }
}

// x86_64 AVX2 micro-kernel (4x32, exact for inputs in [-127, 127]).

/// Horizontal sum of 8 `i32` lanes; caller ensures AVX2 support.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn hsum_i32_avx2(v: core::arch::x86_64::__m256i) -> i32 {
    use core::arch::x86_64::{
        _mm256_castsi256_si128, _mm256_extracti128_si256, _mm_add_epi32, _mm_cvtsi128_si32,
        _mm_shuffle_epi32,
    };
    let hi = _mm256_extracti128_si256::<1>(v);
    let lo = _mm256_castsi256_si128(v);
    let s = _mm_add_epi32(lo, hi);
    let s = _mm_add_epi32(s, _mm_shuffle_epi32::<0b01_00_11_10>(s));
    let s = _mm_add_epi32(s, _mm_shuffle_epi32::<0b00_00_00_01>(s));
    _mm_cvtsi128_si32(s)
}

/// Accumulate 32 `i8` products; caller ensures AVX2, `abs_a = |a|`, and `[-127, 127]` lanes.
#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn dot32_i8_avx2_acc(
    acc: core::arch::x86_64::__m256i,
    a: core::arch::x86_64::__m256i,
    abs_a: core::arch::x86_64::__m256i,
    b: core::arch::x86_64::__m256i,
    ones: core::arch::x86_64::__m256i,
) -> core::arch::x86_64::__m256i {
    use core::arch::x86_64::{
        _mm256_add_epi32, _mm256_madd_epi16, _mm256_maddubs_epi16, _mm256_sign_epi8,
    };
    // Inputs in [-127, 127] keep pair-sums in [-32258, 32258], avoiding signed i16 saturation.
    let sb = _mm256_sign_epi8(b, a);
    let prod16 = _mm256_maddubs_epi16(abs_a, sb);
    let prod32 = _mm256_madd_epi16(prod16, ones);
    _mm256_add_epi32(acc, prod32)
}

/// Exact AVX2 dot product for `i8` slices (`len % 32 == 0`).
/// # Safety
/// SAFETY: Caller ensures AVX2, `a` in `[-128, 127]`, `b` in `[-127, 127]`, and `K <= 132,104` (`133,144` if `a >= -127`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn dot_i8_avx2(a: &[i8], b: &[i8]) -> i32 {
    use core::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_set1_epi16, _mm256_setzero_si256, _mm256_sign_epi8,
    };
    assert_eq!(a.len(), b.len(), "dot_i8_avx2 length mismatch");
    assert_eq!(a.len() % 32, 0, "dot_i8_avx2 length must be multiple of 32");
    let ones = _mm256_set1_epi16(1);
    let mut acc = _mm256_setzero_si256();
    let mut k = 0;
    let len = a.len();
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    while k < len {
        let va = _mm256_loadu_si256(ap.add(k) as *const __m256i);
        let abs_a = _mm256_sign_epi8(va, va);
        let vb = _mm256_loadu_si256(bp.add(k) as *const __m256i);
        acc = dot32_i8_avx2_acc(acc, va, abs_a, vb, ones);
        k += 32;
    }
    hsum_i32_avx2(acc)
}

/// AVX2 `4x32` register-blocked matrix-vector product.
/// # Safety
/// SAFETY: Caller ensures AVX2, `x_q` in `[-128, 127]`, `K <= 132,104` (`133,144` if `x_q >= -127`); `w` is clamped to `[-127, 127]`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn matvec_i8_avx2_4x32(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scale: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    use core::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_set1_epi16, _mm256_setzero_si256, _mm256_sign_epi8,
    };
    w.assert_invariants();
    let stride = w.row_stride;
    let rows = w.rows;
    assert!(x_q.len() >= stride, "x_q shorter than row_stride");
    assert!(out.len() >= rows, "out shorter than rows");
    if let Some(b) = bias {
        assert!(b.len() >= rows, "bias shorter than rows");
    }
    let blocks4 = rows / 4;
    let ones = _mm256_set1_epi16(1);
    let wp = w.data.as_ptr();
    let xp = x_q.as_ptr();

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let p0 = wp.add(r0 * stride);
        let p1 = wp.add((r0 + 1) * stride);
        let p2 = wp.add((r0 + 2) * stride);
        let p3 = wp.add((r0 + 3) * stride);

        let mut acc0 = _mm256_setzero_si256();
        let mut acc1 = _mm256_setzero_si256();
        let mut acc2 = _mm256_setzero_si256();
        let mut acc3 = _mm256_setzero_si256();

        let mut k = 0;
        while k < stride {
            let va = _mm256_loadu_si256(xp.add(k) as *const __m256i);
            let abs_a = _mm256_sign_epi8(va, va);
            acc0 = dot32_i8_avx2_acc(
                acc0,
                va,
                abs_a,
                _mm256_loadu_si256(p0.add(k) as *const __m256i),
                ones,
            );
            acc1 = dot32_i8_avx2_acc(
                acc1,
                va,
                abs_a,
                _mm256_loadu_si256(p1.add(k) as *const __m256i),
                ones,
            );
            acc2 = dot32_i8_avx2_acc(
                acc2,
                va,
                abs_a,
                _mm256_loadu_si256(p2.add(k) as *const __m256i),
                ones,
            );
            acc3 = dot32_i8_avx2_acc(
                acc3,
                va,
                abs_a,
                _mm256_loadu_si256(p3.add(k) as *const __m256i),
                ones,
            );
            k += 32;
        }

        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);

        out[r0] = (hsum_i32_avx2(acc0) as f32) * (w.scales[r0] * x_scale) + b0;
        out[r0 + 1] = (hsum_i32_avx2(acc1) as f32) * (w.scales[r0 + 1] * x_scale) + b1;
        out[r0 + 2] = (hsum_i32_avx2(acc2) as f32) * (w.scales[r0 + 2] * x_scale) + b2;
        out[r0 + 3] = (hsum_i32_avx2(acc3) as f32) * (w.scales[r0 + 3] * x_scale) + b3;
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let acc = dot_i8_avx2(&x_q[..stride], row);
        let br = bias.map_or(0.0, |b| b[r]);
        out[r] = (acc as f32) * (w.scales[r] * x_scale) + br;
    }
}

/// AVX2 `4x32` matrix-matrix product (2 tokens x 4 weight rows).
/// # Safety
/// SAFETY: Caller ensures AVX2, `x_q` in `[-128, 127]`, `K <= 132,104` (`133,144` if `x_q >= -127`); `w` is clamped to `[-127, 127]`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn matmul_i8_avx2_4x32(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scales: &[f32],
    x_stride: usize,
    m: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    use core::arch::x86_64::{
        __m256i, _mm256_loadu_si256, _mm256_set1_epi16, _mm256_setzero_si256, _mm256_sign_epi8,
    };
    w.assert_invariants();
    let stride = w.row_stride;
    let rows = w.rows;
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
    let ones = _mm256_set1_epi16(1);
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

            let mut a00 = _mm256_setzero_si256();
            let mut a10 = _mm256_setzero_si256();
            let mut a20 = _mm256_setzero_si256();
            let mut a30 = _mm256_setzero_si256();
            let mut a01 = _mm256_setzero_si256();
            let mut a11 = _mm256_setzero_si256();
            let mut a21 = _mm256_setzero_si256();
            let mut a31 = _mm256_setzero_si256();

            let mut k = 0;
            while k < stride {
                let vx0 = _mm256_loadu_si256(xp0.add(k) as *const __m256i);
                let ax0 = _mm256_sign_epi8(vx0, vx0);
                let vx1 = _mm256_loadu_si256(xp1.add(k) as *const __m256i);
                let ax1 = _mm256_sign_epi8(vx1, vx1);

                let vw0 = _mm256_loadu_si256(p0.add(k) as *const __m256i);
                a00 = dot32_i8_avx2_acc(a00, vx0, ax0, vw0, ones);
                a01 = dot32_i8_avx2_acc(a01, vx1, ax1, vw0, ones);

                let vw1 = _mm256_loadu_si256(p1.add(k) as *const __m256i);
                a10 = dot32_i8_avx2_acc(a10, vx0, ax0, vw1, ones);
                a11 = dot32_i8_avx2_acc(a11, vx1, ax1, vw1, ones);

                let vw2 = _mm256_loadu_si256(p2.add(k) as *const __m256i);
                a20 = dot32_i8_avx2_acc(a20, vx0, ax0, vw2, ones);
                a21 = dot32_i8_avx2_acc(a21, vx1, ax1, vw2, ones);

                let vw3 = _mm256_loadu_si256(p3.add(k) as *const __m256i);
                a30 = dot32_i8_avx2_acc(a30, vx0, ax0, vw3, ones);
                a31 = dot32_i8_avx2_acc(a31, vx1, ax1, vw3, ones);

                k += 32;
            }

            let base0 = t * rows + r0;
            out[base0] = (hsum_i32_avx2(a00) as f32) * (s0 * xs0) + b0;
            out[base0 + 1] = (hsum_i32_avx2(a10) as f32) * (s1 * xs0) + b1;
            out[base0 + 2] = (hsum_i32_avx2(a20) as f32) * (s2 * xs0) + b2;
            out[base0 + 3] = (hsum_i32_avx2(a30) as f32) * (s3 * xs0) + b3;

            let base1 = (t + 1) * rows + r0;
            out[base1] = (hsum_i32_avx2(a01) as f32) * (s0 * xs1) + b0;
            out[base1 + 1] = (hsum_i32_avx2(a11) as f32) * (s1 * xs1) + b1;
            out[base1 + 2] = (hsum_i32_avx2(a21) as f32) * (s2 * xs1) + b2;
            out[base1 + 3] = (hsum_i32_avx2(a31) as f32) * (s3 * xs1) + b3;

            t += 2;
        }
        if t < m {
            let xp = x_q.as_ptr().add(t * x_stride);
            let xs = x_scales[t];
            let mut a0 = _mm256_setzero_si256();
            let mut a1 = _mm256_setzero_si256();
            let mut a2 = _mm256_setzero_si256();
            let mut a3 = _mm256_setzero_si256();
            let mut k = 0;
            while k < stride {
                let vx = _mm256_loadu_si256(xp.add(k) as *const __m256i);
                let ax = _mm256_sign_epi8(vx, vx);
                a0 = dot32_i8_avx2_acc(
                    a0,
                    vx,
                    ax,
                    _mm256_loadu_si256(p0.add(k) as *const __m256i),
                    ones,
                );
                a1 = dot32_i8_avx2_acc(
                    a1,
                    vx,
                    ax,
                    _mm256_loadu_si256(p1.add(k) as *const __m256i),
                    ones,
                );
                a2 = dot32_i8_avx2_acc(
                    a2,
                    vx,
                    ax,
                    _mm256_loadu_si256(p2.add(k) as *const __m256i),
                    ones,
                );
                a3 = dot32_i8_avx2_acc(
                    a3,
                    vx,
                    ax,
                    _mm256_loadu_si256(p3.add(k) as *const __m256i),
                    ones,
                );
                k += 32;
            }
            let base = t * rows + r0;
            out[base] = (hsum_i32_avx2(a0) as f32) * (s0 * xs) + b0;
            out[base + 1] = (hsum_i32_avx2(a1) as f32) * (s1 * xs) + b1;
            out[base + 2] = (hsum_i32_avx2(a2) as f32) * (s2 * xs) + b2;
            out[base + 3] = (hsum_i32_avx2(a3) as f32) * (s3 * xs) + b3;
        }
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let sr = w.scales[r];
        let br = bias.map_or(0.0, |b| b[r]);
        for t in 0..m {
            let xt = &x_q[t * x_stride..t * x_stride + stride];
            let acc = dot_i8_avx2(xt, row);
            out[t * rows + r] = (acc as f32) * (sr * x_scales[t]) + br;
        }
    }
}
