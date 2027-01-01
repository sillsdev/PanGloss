//! Vectorized non-GEMM kernels (`Backend::Auto` uses AVX2, `wasm32 +simd128`, or NEON; `Backend::Scalar` is reference).

use crate::gemm::Backend;

#[cfg(any(
    target_arch = "x86_64",
    all(target_arch = "wasm32", target_feature = "simd128"),
    target_arch = "aarch64"
))]
mod exp_consts {
    pub(super) const EXP_LOG2E: f32 = std::f32::consts::LOG2_E;
    pub(super) const EXP_LN2_HI: f32 = 0.693_145_75;
    pub(super) const EXP_LN2_LO: f32 = 1.428_606_8e-6;
    pub(super) const EXP_LO: f32 = -103.0;
    pub(super) const EXP_ZERO_THRESH: f32 = -103.972_08;
    pub(super) const EXP_HI: f32 = 88.376_26;
    pub(super) const EXP_C2: f32 = 0.5;
    pub(super) const EXP_C3: f32 = 1.0 / 6.0;
    pub(super) const EXP_C4: f32 = 1.0 / 24.0;
    pub(super) const EXP_C5: f32 = 1.0 / 120.0;
    pub(super) const EXP_C6: f32 = 1.0 / 720.0;
}

#[inline]
pub(crate) fn sigmoid_scalar(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

#[inline]
pub(crate) fn silu_scalar(x: f32) -> f32 {
    x * sigmoid_scalar(x)
}

#[inline]
pub(crate) fn dot_f32(a: &[f32], b: &[f32], backend: Backend) -> f32 {
    assert_eq!(a.len(), b.len(), "dot_f32 length mismatch");
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            return wasm_ops::dot_f32(a, b);
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded and slice lengths match.
                return unsafe { avx2_ops::dot_f32(a, b) };
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64 and slice lengths match.
            return unsafe { neon_ops::dot_f32(a, b) };
        }
    }
    let mut sum = 0.0f32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        sum += x * y;
    }
    sum
}

#[inline]
pub(crate) fn sum_sq_f32(a: &[f32], backend: Backend) -> f32 {
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            return wasm_ops::sum_sq_f32(a);
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded.
                return unsafe { avx2_ops::sum_sq_f32(a) };
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64.
            return unsafe { neon_ops::sum_sq_f32(a) };
        }
    }
    let mut sum_sq = 0.0f32;
    for &v in a {
        sum_sq += v * v;
    }
    sum_sq
}

/// Bit-exact `dst[j] += w * src[j]` (non-FMA, same per-lane order as scalar).
#[inline]
pub(crate) fn axpy_f32(dst: &mut [f32], w: f32, src: &[f32], backend: Backend) {
    assert_eq!(dst.len(), src.len(), "axpy_f32 length mismatch");
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::axpy_f32(dst, w, src);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded and slice lengths match.
                unsafe {
                    avx2_ops::axpy_f32(dst, w, src);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64 and slice lengths match.
            unsafe {
                neon_ops::axpy_f32(dst, w, src);
            }
            return;
        }
    }
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += w * s;
    }
}

/// Bit-exact `dst[i] += src[i]`.
#[inline]
pub(crate) fn add_inplace_f32(dst: &mut [f32], src: &[f32], backend: Backend) {
    assert_eq!(dst.len(), src.len(), "add_inplace_f32 length mismatch");
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::add_inplace_f32(dst, src);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded and slice lengths match.
                unsafe {
                    avx2_ops::add_inplace_f32(dst, src);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64 and slice lengths match.
            unsafe {
                neon_ops::add_inplace_f32(dst, src);
            }
            return;
        }
    }
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += s;
    }
}

#[inline]
pub(crate) fn rms_norm_row(
    src: &[f32],
    weight: &[f32],
    eps: f32,
    dst: &mut [f32],
    backend: Backend,
) {
    let n = src.len();
    assert_eq!(weight.len(), n, "rms_norm_row weight length mismatch");
    assert_eq!(dst.len(), n, "rms_norm_row dst length mismatch");
    let inv = (sum_sq_f32(src, backend) / (n as f32) + eps).sqrt().recip();
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::scale_mul_into(src, weight, inv, dst);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded and slice lengths match.
                unsafe {
                    avx2_ops::scale_mul_into(src, weight, inv, dst);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64 and slice lengths match.
            unsafe {
                neon_ops::scale_mul_into(src, weight, inv, dst);
            }
            return;
        }
    }
    for i in 0..n {
        dst[i] = src[i] * inv * weight[i];
    }
}

#[inline]
pub(crate) fn rms_norm_inplace(x: &mut [f32], weight: &[f32], eps: f32, backend: Backend) {
    let n = x.len();
    assert_eq!(weight.len(), n, "rms_norm_inplace weight length mismatch");
    let inv = (sum_sq_f32(x, backend) / (n as f32) + eps).sqrt().recip();
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::scale_mul_inplace(x, weight, inv);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded and slice lengths match.
                unsafe {
                    avx2_ops::scale_mul_inplace(x, weight, inv);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64 and slice lengths match.
            unsafe {
                neon_ops::scale_mul_inplace(x, weight, inv);
            }
            return;
        }
    }
    for i in 0..n {
        x[i] = x[i] * inv * weight[i];
    }
}

#[inline]
pub(crate) fn softmax_inplace(scores: &mut [f32], backend: Backend) {
    if scores.is_empty() {
        return;
    }
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::softmax_inplace(scores);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded.
                unsafe {
                    avx2_ops::softmax_inplace(scores);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64.
            unsafe {
                neon_ops::softmax_inplace(scores);
            }
            return;
        }
    }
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
pub(crate) fn sigmoid_inplace(x: &mut [f32], backend: Backend) {
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::sigmoid_inplace(x);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded.
                unsafe {
                    avx2_ops::sigmoid_inplace(x);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64.
            unsafe {
                neon_ops::sigmoid_inplace(x);
            }
            return;
        }
    }
    for v in x.iter_mut() {
        *v = sigmoid_scalar(*v);
    }
}

#[inline]
pub(crate) fn silu_inplace(x: &mut [f32], backend: Backend) {
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::silu_inplace(x);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded.
                unsafe {
                    avx2_ops::silu_inplace(x);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64.
            unsafe {
                neon_ops::silu_inplace(x);
            }
            return;
        }
    }
    for v in x.iter_mut() {
        *v = silu_scalar(*v);
    }
}

#[inline]
pub(crate) fn swiglu_row(gate: &[f32], up: &[f32], dst: &mut [f32], backend: Backend) {
    assert_eq!(gate.len(), up.len(), "swiglu_row up length mismatch");
    assert_eq!(gate.len(), dst.len(), "swiglu_row dst length mismatch");
    if matches!(backend, Backend::Auto) {
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            wasm_ops::swiglu_row(gate, up, dst);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        {
            if is_x86_feature_detected!("avx2") {
                // Safety: runtime AVX2 check succeeded and slice lengths match.
                unsafe {
                    avx2_ops::swiglu_row(gate, up, dst);
                }
                return;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            // Safety: NEON is baseline on aarch64 and slice lengths match.
            unsafe {
                neon_ops::swiglu_row(gate, up, dst);
            }
            return;
        }
    }
    for j in 0..dst.len() {
        dst[j] = silu_scalar(gate[j]) * up[j];
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2_ops {
    use super::exp_consts::{
        EXP_C2, EXP_C3, EXP_C4, EXP_C5, EXP_C6, EXP_HI, EXP_LN2_HI, EXP_LN2_LO, EXP_LO, EXP_LOG2E,
        EXP_ZERO_THRESH,
    };
    use super::{sigmoid_scalar, silu_scalar};
    use core::arch::x86_64::{
        __m256, _mm256_add_epi32, _mm256_add_ps, _mm256_blendv_ps, _mm256_castsi256_ps,
        _mm256_cmp_ps, _mm256_cvtps_epi32, _mm256_div_ps, _mm256_extractf128_ps, _mm256_loadu_ps,
        _mm256_max_ps, _mm256_min_ps, _mm256_mul_ps, _mm256_round_ps, _mm256_set1_epi32,
        _mm256_set1_ps, _mm256_setzero_ps, _mm256_slli_epi32, _mm256_srai_epi32, _mm256_storeu_ps,
        _mm256_sub_epi32, _mm256_sub_ps, _mm_add_ps, _mm_cvtss_f32, _mm_max_ps, _mm_movehl_ps,
        _mm_shuffle_ps, _CMP_GT_OQ, _CMP_LT_OQ, _MM_FROUND_NO_EXC, _MM_FROUND_TO_NEAREST_INT,
    };

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn hsum_ps(v: __m256) -> f32 {
        let hi = _mm256_extractf128_ps::<1>(v);
        let lo = core::arch::x86_64::_mm256_castps256_ps128(v);
        let s = _mm_add_ps(lo, hi);
        let shuf = _mm_movehl_ps(s, s);
        let s = _mm_add_ps(s, shuf);
        let shuf = _mm_shuffle_ps::<0x55>(s, s);
        _mm_cvtss_f32(_mm_add_ps(s, shuf))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn hmax_ps(v: __m256) -> f32 {
        let hi = _mm256_extractf128_ps::<1>(v);
        let lo = core::arch::x86_64::_mm256_castps256_ps128(v);
        let s = _mm_max_ps(lo, hi);
        let shuf = _mm_movehl_ps(s, s);
        let s = _mm_max_ps(s, shuf);
        let shuf = _mm_shuffle_ps::<0x55>(s, s);
        _mm_cvtss_f32(_mm_max_ps(s, shuf))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn exp_ps(x: __m256) -> __m256 {
        let lo = _mm256_set1_ps(EXP_LO);
        let hi = _mm256_set1_ps(EXP_HI);
        let zero_thresh = _mm256_set1_ps(EXP_ZERO_THRESH);
        let xc = _mm256_max_ps(lo, _mm256_min_ps(hi, x));
        let t = _mm256_round_ps::<{ _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC }>(
            _mm256_mul_ps(xc, _mm256_set1_ps(EXP_LOG2E)),
        );
        let r = _mm256_sub_ps(
            _mm256_sub_ps(xc, _mm256_mul_ps(t, _mm256_set1_ps(EXP_LN2_HI))),
            _mm256_mul_ps(t, _mm256_set1_ps(EXP_LN2_LO)),
        );
        let one = _mm256_set1_ps(1.0);
        let mut p = _mm256_add_ps(
            _mm256_mul_ps(_mm256_set1_ps(EXP_C6), r),
            _mm256_set1_ps(EXP_C5),
        );
        p = _mm256_add_ps(_mm256_mul_ps(p, r), _mm256_set1_ps(EXP_C4));
        p = _mm256_add_ps(_mm256_mul_ps(p, r), _mm256_set1_ps(EXP_C3));
        p = _mm256_add_ps(_mm256_mul_ps(p, r), _mm256_set1_ps(EXP_C2));
        p = _mm256_add_ps(_mm256_mul_ps(p, r), one);
        p = _mm256_add_ps(_mm256_mul_ps(p, r), one);

        let n = _mm256_cvtps_epi32(t);
        let n1 = _mm256_srai_epi32::<1>(n);
        let n2 = _mm256_sub_epi32(n, n1);
        let bias = _mm256_set1_epi32(127);
        let pow1 = _mm256_castsi256_ps(_mm256_slli_epi32::<23>(_mm256_add_epi32(n1, bias)));
        let pow2 = _mm256_castsi256_ps(_mm256_slli_epi32::<23>(_mm256_add_epi32(n2, bias)));
        let mut res = _mm256_mul_ps(_mm256_mul_ps(p, pow1), pow2);

        let lt_mask = _mm256_cmp_ps::<_CMP_LT_OQ>(x, zero_thresh);
        res = _mm256_blendv_ps(res, _mm256_setzero_ps(), lt_mask);
        let gt_mask = _mm256_cmp_ps::<_CMP_GT_OQ>(x, hi);
        res = _mm256_blendv_ps(res, _mm256_set1_ps(f32::INFINITY), gt_mask);
        res
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len();
        let ap = a.as_ptr();
        let bp = b.as_ptr();
        let mut acc = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            acc = _mm256_add_ps(
                acc,
                _mm256_mul_ps(_mm256_loadu_ps(ap.add(i)), _mm256_loadu_ps(bp.add(i))),
            );
            i += 8;
        }
        let mut sum = hsum_ps(acc);
        while i < n {
            sum += a[i] * b[i];
            i += 1;
        }
        sum
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn sum_sq_f32(a: &[f32]) -> f32 {
        let n = a.len();
        let ap = a.as_ptr();
        let mut acc = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            let v = _mm256_loadu_ps(ap.add(i));
            acc = _mm256_add_ps(acc, _mm256_mul_ps(v, v));
            i += 8;
        }
        let mut sum = hsum_ps(acc);
        while i < n {
            let v = a[i];
            sum += v * v;
            i += 1;
        }
        sum
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn axpy_f32(dst: &mut [f32], w: f32, src: &[f32]) {
        let n = dst.len();
        let dp = dst.as_mut_ptr();
        let sp = src.as_ptr();
        let vw = _mm256_set1_ps(w);
        let mut i = 0;
        while i + 8 <= n {
            let d = _mm256_loadu_ps(dp.add(i));
            let s = _mm256_loadu_ps(sp.add(i));
            _mm256_storeu_ps(dp.add(i), _mm256_add_ps(d, _mm256_mul_ps(vw, s)));
            i += 8;
        }
        while i < n {
            dst[i] += w * src[i];
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn add_inplace_f32(dst: &mut [f32], src: &[f32]) {
        let n = dst.len();
        let dp = dst.as_mut_ptr();
        let sp = src.as_ptr();
        let mut i = 0;
        while i + 8 <= n {
            _mm256_storeu_ps(
                dp.add(i),
                _mm256_add_ps(_mm256_loadu_ps(dp.add(i)), _mm256_loadu_ps(sp.add(i))),
            );
            i += 8;
        }
        while i < n {
            dst[i] += src[i];
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn scale_mul_into(src: &[f32], weight: &[f32], inv: f32, dst: &mut [f32]) {
        let n = src.len();
        let sp = src.as_ptr();
        let wp = weight.as_ptr();
        let dp = dst.as_mut_ptr();
        let vinv = _mm256_set1_ps(inv);
        let mut i = 0;
        while i + 8 <= n {
            let s = _mm256_mul_ps(_mm256_loadu_ps(sp.add(i)), vinv);
            _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(s, _mm256_loadu_ps(wp.add(i))));
            i += 8;
        }
        while i < n {
            dst[i] = src[i] * inv * weight[i];
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn scale_mul_inplace(x: &mut [f32], weight: &[f32], inv: f32) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let wp = weight.as_ptr();
        let vinv = _mm256_set1_ps(inv);
        let mut i = 0;
        while i + 8 <= n {
            let s = _mm256_mul_ps(_mm256_loadu_ps(xp.add(i)), vinv);
            _mm256_storeu_ps(xp.add(i), _mm256_mul_ps(s, _mm256_loadu_ps(wp.add(i))));
            i += 8;
        }
        while i < n {
            x[i] = x[i] * inv * weight[i];
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn softmax_inplace(scores: &mut [f32]) {
        let n = scores.len();
        let sp = scores.as_mut_ptr();
        let mut vmax = _mm256_set1_ps(f32::NEG_INFINITY);
        let mut i = 0;
        while i + 8 <= n {
            vmax = _mm256_max_ps(vmax, _mm256_loadu_ps(sp.add(i)));
            i += 8;
        }
        let mut max_v = hmax_ps(vmax);
        while i < n {
            if scores[i] > max_v {
                max_v = scores[i];
            }
            i += 1;
        }

        let vmax = _mm256_set1_ps(max_v);
        let mut vsum = _mm256_setzero_ps();
        i = 0;
        while i + 8 <= n {
            let e = exp_ps(_mm256_sub_ps(_mm256_loadu_ps(sp.add(i)), vmax));
            _mm256_storeu_ps(sp.add(i), e);
            vsum = _mm256_add_ps(vsum, e);
            i += 8;
        }
        let mut sum = hsum_ps(vsum);
        while i < n {
            let e = (scores[i] - max_v).exp();
            scores[i] = e;
            sum += e;
            i += 1;
        }

        let inv = sum.recip();
        let vinv = _mm256_set1_ps(inv);
        i = 0;
        while i + 8 <= n {
            _mm256_storeu_ps(sp.add(i), _mm256_mul_ps(_mm256_loadu_ps(sp.add(i)), vinv));
            i += 8;
        }
        while i < n {
            scores[i] *= inv;
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn sigmoid_inplace(x: &mut [f32]) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let one = _mm256_set1_ps(1.0);
        let zero = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            let v = _mm256_loadu_ps(xp.add(i));
            let s = _mm256_div_ps(one, _mm256_add_ps(one, exp_ps(_mm256_sub_ps(zero, v))));
            _mm256_storeu_ps(xp.add(i), s);
            i += 8;
        }
        while i < n {
            x[i] = sigmoid_scalar(x[i]);
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn silu_inplace(x: &mut [f32]) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let one = _mm256_set1_ps(1.0);
        let zero = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            let v = _mm256_loadu_ps(xp.add(i));
            let s = _mm256_div_ps(v, _mm256_add_ps(one, exp_ps(_mm256_sub_ps(zero, v))));
            _mm256_storeu_ps(xp.add(i), s);
            i += 8;
        }
        while i < n {
            x[i] = silu_scalar(x[i]);
            i += 1;
        }
    }

    #[target_feature(enable = "avx2")]
    pub unsafe fn swiglu_row(gate: &[f32], up: &[f32], dst: &mut [f32]) {
        let n = dst.len();
        let gp = gate.as_ptr();
        let up_p = up.as_ptr();
        let dp = dst.as_mut_ptr();
        let one = _mm256_set1_ps(1.0);
        let zero = _mm256_setzero_ps();
        let mut i = 0;
        while i + 8 <= n {
            let g = _mm256_loadu_ps(gp.add(i));
            let u = _mm256_loadu_ps(up_p.add(i));
            let sig = _mm256_div_ps(g, _mm256_add_ps(one, exp_ps(_mm256_sub_ps(zero, g))));
            _mm256_storeu_ps(dp.add(i), _mm256_mul_ps(sig, u));
            i += 8;
        }
        while i < n {
            dst[i] = silu_scalar(gate[i]) * up[i];
            i += 1;
        }
    }
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm_ops {
    use super::exp_consts::{
        EXP_C2, EXP_C3, EXP_C4, EXP_C5, EXP_C6, EXP_HI, EXP_LN2_HI, EXP_LN2_LO, EXP_LO, EXP_LOG2E,
        EXP_ZERO_THRESH,
    };
    use super::{sigmoid_scalar, silu_scalar};
    use core::arch::wasm32::{
        f32x4_add, f32x4_div, f32x4_extract_lane, f32x4_gt, f32x4_lt, f32x4_max, f32x4_min,
        f32x4_mul, f32x4_nearest, f32x4_neg, f32x4_splat, f32x4_sub, i32x4_add, i32x4_shl,
        i32x4_shr, i32x4_splat, i32x4_sub, i32x4_trunc_sat_f32x4, v128, v128_bitselect, v128_load,
        v128_store,
    };

    #[inline]
    fn hsum_f32(v: v128) -> f32 {
        f32x4_extract_lane::<0>(v)
            + f32x4_extract_lane::<1>(v)
            + f32x4_extract_lane::<2>(v)
            + f32x4_extract_lane::<3>(v)
    }

    #[inline]
    fn hmax_f32(v: v128) -> f32 {
        f32x4_extract_lane::<0>(v)
            .max(f32x4_extract_lane::<1>(v))
            .max(f32x4_extract_lane::<2>(v))
            .max(f32x4_extract_lane::<3>(v))
    }

    #[inline]
    fn exp_f32(x: v128) -> v128 {
        let lo = f32x4_splat(EXP_LO);
        let hi = f32x4_splat(EXP_HI);
        let zero_thresh = f32x4_splat(EXP_ZERO_THRESH);
        let xc = f32x4_max(lo, f32x4_min(hi, x));
        let t = f32x4_nearest(f32x4_mul(xc, f32x4_splat(EXP_LOG2E)));
        let r = f32x4_sub(
            f32x4_sub(xc, f32x4_mul(t, f32x4_splat(EXP_LN2_HI))),
            f32x4_mul(t, f32x4_splat(EXP_LN2_LO)),
        );
        let one = f32x4_splat(1.0);
        let mut p = f32x4_add(f32x4_mul(f32x4_splat(EXP_C6), r), f32x4_splat(EXP_C5));
        p = f32x4_add(f32x4_mul(p, r), f32x4_splat(EXP_C4));
        p = f32x4_add(f32x4_mul(p, r), f32x4_splat(EXP_C3));
        p = f32x4_add(f32x4_mul(p, r), f32x4_splat(EXP_C2));
        p = f32x4_add(f32x4_mul(p, r), one);
        p = f32x4_add(f32x4_mul(p, r), one);

        let n = i32x4_trunc_sat_f32x4(t);
        let n1 = i32x4_shr(n, 1);
        let n2 = i32x4_sub(n, n1);
        let bias = i32x4_splat(127);
        let pow1 = i32x4_shl(i32x4_add(n1, bias), 23);
        let pow2 = i32x4_shl(i32x4_add(n2, bias), 23);
        let mut res = f32x4_mul(f32x4_mul(p, pow1), pow2);

        res = v128_bitselect(f32x4_splat(0.0), res, f32x4_lt(x, zero_thresh));
        res = v128_bitselect(f32x4_splat(f32::INFINITY), res, f32x4_gt(x, hi));
        res
    }

    pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len(), "wasm dot_f32 length mismatch");
        let n = a.len();
        let ap = a.as_ptr();
        let bp = b.as_ptr();
        let mut acc = f32x4_splat(0.0);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n` and caller asserts `a.len() == b.len()`.
        unsafe {
            while i + 4 <= n {
                acc = f32x4_add(
                    acc,
                    f32x4_mul(
                        v128_load(ap.add(i) as *const v128),
                        v128_load(bp.add(i) as *const v128),
                    ),
                );
                i += 4;
            }
        }
        let mut sum = hsum_f32(acc);
        while i < n {
            sum += a[i] * b[i];
            i += 1;
        }
        sum
    }

    pub fn sum_sq_f32(a: &[f32]) -> f32 {
        let n = a.len();
        let ap = a.as_ptr();
        let mut acc = f32x4_splat(0.0);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n`.
        unsafe {
            while i + 4 <= n {
                let v = v128_load(ap.add(i) as *const v128);
                acc = f32x4_add(acc, f32x4_mul(v, v));
                i += 4;
            }
        }
        let mut sum = hsum_f32(acc);
        while i < n {
            let v = a[i];
            sum += v * v;
            i += 1;
        }
        sum
    }

    pub fn axpy_f32(dst: &mut [f32], w: f32, src: &[f32]) {
        assert_eq!(dst.len(), src.len(), "wasm axpy_f32 length mismatch");
        let n = dst.len();
        let dp = dst.as_mut_ptr();
        let sp = src.as_ptr();
        let vw = f32x4_splat(w);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n` and caller asserts `dst.len() == src.len()`.
        unsafe {
            while i + 4 <= n {
                let d = v128_load(dp.add(i) as *const v128);
                let s = v128_load(sp.add(i) as *const v128);
                v128_store(dp.add(i) as *mut v128, f32x4_add(d, f32x4_mul(vw, s)));
                i += 4;
            }
        }
        while i < n {
            dst[i] += w * src[i];
            i += 1;
        }
    }

    pub fn add_inplace_f32(dst: &mut [f32], src: &[f32]) {
        assert_eq!(dst.len(), src.len(), "wasm add_inplace_f32 length mismatch");
        let n = dst.len();
        let dp = dst.as_mut_ptr();
        let sp = src.as_ptr();
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n` and caller asserts `dst.len() == src.len()`.
        unsafe {
            while i + 4 <= n {
                v128_store(
                    dp.add(i) as *mut v128,
                    f32x4_add(
                        v128_load(dp.add(i) as *const v128),
                        v128_load(sp.add(i) as *const v128),
                    ),
                );
                i += 4;
            }
        }
        while i < n {
            dst[i] += src[i];
            i += 1;
        }
    }

    pub fn scale_mul_into(src: &[f32], weight: &[f32], inv: f32, dst: &mut [f32]) {
        let n = src.len();
        assert_eq!(weight.len(), n, "wasm scale_mul_into weight mismatch");
        assert_eq!(dst.len(), n, "wasm scale_mul_into dst mismatch");
        let sp = src.as_ptr();
        let wp = weight.as_ptr();
        let dp = dst.as_mut_ptr();
        let vinv = f32x4_splat(inv);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n` and caller asserts matching lengths.
        unsafe {
            while i + 4 <= n {
                let s = f32x4_mul(v128_load(sp.add(i) as *const v128), vinv);
                v128_store(
                    dp.add(i) as *mut v128,
                    f32x4_mul(s, v128_load(wp.add(i) as *const v128)),
                );
                i += 4;
            }
        }
        while i < n {
            dst[i] = src[i] * inv * weight[i];
            i += 1;
        }
    }

    pub fn scale_mul_inplace(x: &mut [f32], weight: &[f32], inv: f32) {
        let n = x.len();
        assert_eq!(weight.len(), n, "wasm scale_mul_inplace weight mismatch");
        let xp = x.as_mut_ptr();
        let wp = weight.as_ptr();
        let vinv = f32x4_splat(inv);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n` and caller asserts matching lengths.
        unsafe {
            while i + 4 <= n {
                let s = f32x4_mul(v128_load(xp.add(i) as *const v128), vinv);
                v128_store(
                    xp.add(i) as *mut v128,
                    f32x4_mul(s, v128_load(wp.add(i) as *const v128)),
                );
                i += 4;
            }
        }
        while i < n {
            x[i] = x[i] * inv * weight[i];
            i += 1;
        }
    }

    pub fn softmax_inplace(scores: &mut [f32]) {
        let n = scores.len();
        let sp = scores.as_mut_ptr();
        let mut vmax = f32x4_splat(f32::NEG_INFINITY);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n`.
        unsafe {
            while i + 4 <= n {
                vmax = f32x4_max(vmax, v128_load(sp.add(i) as *const v128));
                i += 4;
            }
        }
        let mut max_v = hmax_f32(vmax);
        while i < n {
            if scores[i] > max_v {
                max_v = scores[i];
            }
            i += 1;
        }

        let vmax = f32x4_splat(max_v);
        let mut vsum = f32x4_splat(0.0);
        i = 0;
        // Safety: loop checks `i + 4 <= n`.
        unsafe {
            while i + 4 <= n {
                let e = exp_f32(f32x4_sub(v128_load(sp.add(i) as *const v128), vmax));
                v128_store(sp.add(i) as *mut v128, e);
                vsum = f32x4_add(vsum, e);
                i += 4;
            }
        }
        let mut sum = hsum_f32(vsum);
        while i < n {
            let e = (scores[i] - max_v).exp();
            scores[i] = e;
            sum += e;
            i += 1;
        }

        let inv = sum.recip();
        let vinv = f32x4_splat(inv);
        i = 0;
        // Safety: loop checks `i + 4 <= n`.
        unsafe {
            while i + 4 <= n {
                v128_store(
                    sp.add(i) as *mut v128,
                    f32x4_mul(v128_load(sp.add(i) as *const v128), vinv),
                );
                i += 4;
            }
        }
        while i < n {
            scores[i] *= inv;
            i += 1;
        }
    }

    pub fn sigmoid_inplace(x: &mut [f32]) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let one = f32x4_splat(1.0);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n`.
        unsafe {
            while i + 4 <= n {
                let v = v128_load(xp.add(i) as *const v128);
                let s = f32x4_div(one, f32x4_add(one, exp_f32(f32x4_neg(v))));
                v128_store(xp.add(i) as *mut v128, s);
                i += 4;
            }
        }
        while i < n {
            x[i] = sigmoid_scalar(x[i]);
            i += 1;
        }
    }

    pub fn silu_inplace(x: &mut [f32]) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let one = f32x4_splat(1.0);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n`.
        unsafe {
            while i + 4 <= n {
                let v = v128_load(xp.add(i) as *const v128);
                let s = f32x4_div(v, f32x4_add(one, exp_f32(f32x4_neg(v))));
                v128_store(xp.add(i) as *mut v128, s);
                i += 4;
            }
        }
        while i < n {
            x[i] = silu_scalar(x[i]);
            i += 1;
        }
    }

    pub fn swiglu_row(gate: &[f32], up: &[f32], dst: &mut [f32]) {
        let n = dst.len();
        assert_eq!(gate.len(), n, "wasm swiglu_row gate mismatch");
        assert_eq!(up.len(), n, "wasm swiglu_row up mismatch");
        let gp = gate.as_ptr();
        let up_p = up.as_ptr();
        let dp = dst.as_mut_ptr();
        let one = f32x4_splat(1.0);
        let mut i = 0;
        // Safety: loop checks `i + 4 <= n` and caller asserts matching lengths.
        unsafe {
            while i + 4 <= n {
                let g = v128_load(gp.add(i) as *const v128);
                let u = v128_load(up_p.add(i) as *const v128);
                let s = f32x4_div(g, f32x4_add(one, exp_f32(f32x4_neg(g))));
                v128_store(dp.add(i) as *mut v128, f32x4_mul(s, u));
                i += 4;
            }
        }
        while i < n {
            dst[i] = silu_scalar(gate[i]) * up[i];
            i += 1;
        }
    }
}

#[cfg(target_arch = "aarch64")]
mod neon_ops {
    use super::exp_consts::{
        EXP_C2, EXP_C3, EXP_C4, EXP_C5, EXP_C6, EXP_HI, EXP_LN2_HI, EXP_LN2_LO, EXP_LO, EXP_LOG2E,
        EXP_ZERO_THRESH,
    };
    use super::{sigmoid_scalar, silu_scalar};
    use core::arch::aarch64::{
        float32x4_t, vaddq_f32, vaddq_s32, vaddvq_f32, vbslq_f32, vcgtq_f32, vcltq_f32,
        vcvtq_s32_f32, vdivq_f32, vdupq_n_f32, vdupq_n_s32, vld1q_f32, vmaxq_f32, vmaxvq_f32,
        vminq_f32, vmulq_f32, vnegq_f32, vreinterpretq_f32_s32, vrndnq_f32, vshlq_n_s32,
        vshrq_n_s32, vst1q_f32, vsubq_f32, vsubq_s32,
    };

    #[inline]
    unsafe fn exp_f32(x: float32x4_t) -> float32x4_t {
        let lo = vdupq_n_f32(EXP_LO);
        let hi = vdupq_n_f32(EXP_HI);
        let zero_thresh = vdupq_n_f32(EXP_ZERO_THRESH);
        let xc = vmaxq_f32(lo, vminq_f32(hi, x));
        let t = vrndnq_f32(vmulq_f32(xc, vdupq_n_f32(EXP_LOG2E)));
        let r = vsubq_f32(
            vsubq_f32(xc, vmulq_f32(t, vdupq_n_f32(EXP_LN2_HI))),
            vmulq_f32(t, vdupq_n_f32(EXP_LN2_LO)),
        );
        let one = vdupq_n_f32(1.0);
        let mut p = vaddq_f32(vmulq_f32(vdupq_n_f32(EXP_C6), r), vdupq_n_f32(EXP_C5));
        p = vaddq_f32(vmulq_f32(p, r), vdupq_n_f32(EXP_C4));
        p = vaddq_f32(vmulq_f32(p, r), vdupq_n_f32(EXP_C3));
        p = vaddq_f32(vmulq_f32(p, r), vdupq_n_f32(EXP_C2));
        p = vaddq_f32(vmulq_f32(p, r), one);
        p = vaddq_f32(vmulq_f32(p, r), one);

        let n = vcvtq_s32_f32(t);
        let n1 = vshrq_n_s32::<1>(n);
        let n2 = vsubq_s32(n, n1);
        let bias = vdupq_n_s32(127);
        let pow1 = vreinterpretq_f32_s32(vshlq_n_s32::<23>(vaddq_s32(n1, bias)));
        let pow2 = vreinterpretq_f32_s32(vshlq_n_s32::<23>(vaddq_s32(n2, bias)));
        let mut res = vmulq_f32(vmulq_f32(p, pow1), pow2);

        res = vbslq_f32(vcltq_f32(x, zero_thresh), vdupq_n_f32(0.0), res);
        res = vbslq_f32(vcgtq_f32(x, hi), vdupq_n_f32(f32::INFINITY), res);
        res
    }

    pub unsafe fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
        let n = a.len();
        let ap = a.as_ptr();
        let bp = b.as_ptr();
        let mut acc = vdupq_n_f32(0.0);
        let mut i = 0;
        while i + 4 <= n {
            acc = vaddq_f32(acc, vmulq_f32(vld1q_f32(ap.add(i)), vld1q_f32(bp.add(i))));
            i += 4;
        }
        let mut sum = vaddvq_f32(acc);
        while i < n {
            sum += a[i] * b[i];
            i += 1;
        }
        sum
    }

    pub unsafe fn sum_sq_f32(a: &[f32]) -> f32 {
        let n = a.len();
        let ap = a.as_ptr();
        let mut acc = vdupq_n_f32(0.0);
        let mut i = 0;
        while i + 4 <= n {
            let v = vld1q_f32(ap.add(i));
            acc = vaddq_f32(acc, vmulq_f32(v, v));
            i += 4;
        }
        let mut sum = vaddvq_f32(acc);
        while i < n {
            let v = a[i];
            sum += v * v;
            i += 1;
        }
        sum
    }

    pub unsafe fn axpy_f32(dst: &mut [f32], w: f32, src: &[f32]) {
        let n = dst.len();
        let dp = dst.as_mut_ptr();
        let sp = src.as_ptr();
        let vw = vdupq_n_f32(w);
        let mut i = 0;
        while i + 4 <= n {
            let d = vld1q_f32(dp.add(i));
            let s = vld1q_f32(sp.add(i));
            vst1q_f32(dp.add(i), vaddq_f32(d, vmulq_f32(vw, s)));
            i += 4;
        }
        while i < n {
            dst[i] += w * src[i];
            i += 1;
        }
    }

    pub unsafe fn add_inplace_f32(dst: &mut [f32], src: &[f32]) {
        let n = dst.len();
        let dp = dst.as_mut_ptr();
        let sp = src.as_ptr();
        let mut i = 0;
        while i + 4 <= n {
            vst1q_f32(
                dp.add(i),
                vaddq_f32(vld1q_f32(dp.add(i)), vld1q_f32(sp.add(i))),
            );
            i += 4;
        }
        while i < n {
            dst[i] += src[i];
            i += 1;
        }
    }

    pub unsafe fn scale_mul_into(src: &[f32], weight: &[f32], inv: f32, dst: &mut [f32]) {
        let n = src.len();
        let sp = src.as_ptr();
        let wp = weight.as_ptr();
        let dp = dst.as_mut_ptr();
        let vinv = vdupq_n_f32(inv);
        let mut i = 0;
        while i + 4 <= n {
            let s = vmulq_f32(vld1q_f32(sp.add(i)), vinv);
            vst1q_f32(dp.add(i), vmulq_f32(s, vld1q_f32(wp.add(i))));
            i += 4;
        }
        while i < n {
            dst[i] = src[i] * inv * weight[i];
            i += 1;
        }
    }

    pub unsafe fn scale_mul_inplace(x: &mut [f32], weight: &[f32], inv: f32) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let wp = weight.as_ptr();
        let vinv = vdupq_n_f32(inv);
        let mut i = 0;
        while i + 4 <= n {
            let s = vmulq_f32(vld1q_f32(xp.add(i)), vinv);
            vst1q_f32(xp.add(i), vmulq_f32(s, vld1q_f32(wp.add(i))));
            i += 4;
        }
        while i < n {
            x[i] = x[i] * inv * weight[i];
            i += 1;
        }
    }

    pub unsafe fn softmax_inplace(scores: &mut [f32]) {
        let n = scores.len();
        let sp = scores.as_mut_ptr();
        let mut vmax = vdupq_n_f32(f32::NEG_INFINITY);
        let mut i = 0;
        while i + 4 <= n {
            vmax = vmaxq_f32(vmax, vld1q_f32(sp.add(i)));
            i += 4;
        }
        let mut max_v = vmaxvq_f32(vmax);
        while i < n {
            if scores[i] > max_v {
                max_v = scores[i];
            }
            i += 1;
        }

        let vmax = vdupq_n_f32(max_v);
        let mut vsum = vdupq_n_f32(0.0);
        i = 0;
        while i + 4 <= n {
            let e = exp_f32(vsubq_f32(vld1q_f32(sp.add(i)), vmax));
            vst1q_f32(sp.add(i), e);
            vsum = vaddq_f32(vsum, e);
            i += 4;
        }
        let mut sum = vaddvq_f32(vsum);
        while i < n {
            let e = (scores[i] - max_v).exp();
            scores[i] = e;
            sum += e;
            i += 1;
        }

        let inv = sum.recip();
        let vinv = vdupq_n_f32(inv);
        i = 0;
        while i + 4 <= n {
            vst1q_f32(sp.add(i), vmulq_f32(vld1q_f32(sp.add(i)), vinv));
            i += 4;
        }
        while i < n {
            scores[i] *= inv;
            i += 1;
        }
    }

    pub unsafe fn sigmoid_inplace(x: &mut [f32]) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let one = vdupq_n_f32(1.0);
        let mut i = 0;
        while i + 4 <= n {
            let v = vld1q_f32(xp.add(i));
            let s = vdivq_f32(one, vaddq_f32(one, exp_f32(vnegq_f32(v))));
            vst1q_f32(xp.add(i), s);
            i += 4;
        }
        while i < n {
            x[i] = sigmoid_scalar(x[i]);
            i += 1;
        }
    }

    pub unsafe fn silu_inplace(x: &mut [f32]) {
        let n = x.len();
        let xp = x.as_mut_ptr();
        let one = vdupq_n_f32(1.0);
        let mut i = 0;
        while i + 4 <= n {
            let v = vld1q_f32(xp.add(i));
            let s = vdivq_f32(v, vaddq_f32(one, exp_f32(vnegq_f32(v))));
            vst1q_f32(xp.add(i), s);
            i += 4;
        }
        while i < n {
            x[i] = silu_scalar(x[i]);
            i += 1;
        }
    }

    pub unsafe fn swiglu_row(gate: &[f32], up: &[f32], dst: &mut [f32]) {
        let n = dst.len();
        let gp = gate.as_ptr();
        let up_p = up.as_ptr();
        let dp = dst.as_mut_ptr();
        let one = vdupq_n_f32(1.0);
        let mut i = 0;
        while i + 4 <= n {
            let g = vld1q_f32(gp.add(i));
            let u = vld1q_f32(up_p.add(i));
            let s = vdivq_f32(g, vaddq_f32(one, exp_f32(vnegq_f32(g))));
            vst1q_f32(dp.add(i), vmulq_f32(s, u));
            i += 4;
        }
        while i < n {
            dst[i] = silu_scalar(gate[i]) * up[i];
            i += 1;
        }
    }
}
