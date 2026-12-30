//! Zero-dependency INT8 GEMM / GEMV micro-kernels with:
//! - Offline symmetric per-channel (per-row) `i8` weight packing (`[-127, 127]`).
//! - Dynamic per-token symmetric absmax `f32 -> i8` activation quantization (`[-127, 127]`).
//! - Portable scalar `4x16` register-blocked kernel.
//! - `wasm32 +simd128` `4x16` kernel (`i16x8_extend_low/high_i8x16` + `i32x4_dot_i16x8`).
//! - `x86_64` AVX2 `4x32` kernel (`_mm256_sign_epi8` + `_mm256_maddubs_epi16` + `_mm256_madd_epi16`).
//!
//! Because every quantized `i8` is strictly in `[-127, 127]` (never `-128`):
//! - Every pairwise product fits in `[-16129, 16129]`.
//! - Every sum of two products fits in `[-32258, 32258]`, strictly inside signed `i16`.
//! - All three backends (scalar, wasm32 simd128, x86_64 AVX2) produce bit-identical `i32` sums.

/// Execution kernel selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Auto,
    Scalar,
}

impl Backend {
    #[inline]
    pub fn name(self) -> &'static str {
        match self {
            Backend::Scalar => "scalar-4x16",
            Backend::Auto => {
                #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
                {
                    "wasm32-simd128-4x16"
                }
                #[cfg(not(all(target_arch = "wasm32", target_feature = "simd128")))]
                {
                    #[cfg(target_arch = "x86_64")]
                    {
                        if is_x86_feature_detected!("avx2") {
                            return "x86_64-avx2-4x32";
                        }
                    }
                    "scalar-4x16"
                }
            }
        }
    }
}

/// Round row stride up to a multiple of 32 bytes so 16-byte (`v128`) and 32-byte (`__m256i`)
/// loads never read out of bounds or need scalar tail loops.
#[inline]
pub const fn pad_stride_32(cols: usize) -> usize {
    (cols + 31) & !31
}

/// Offline packed `[N, K]` INT8 weight matrix with per-row `f32` dequantization scales.
///
/// Fields are private to preserve SIMD soundness invariants:
/// - `row_stride >= cols` and `row_stride % 32 == 0`
/// - `data.len() == rows * row_stride`
/// - `scales.len() == rows`
/// - Every element in `data` lies in `[-127, 127]`, with zero-padded trailing columns.
#[derive(Clone, Debug)]
pub struct PackedI8Matrix {
    rows: usize,
    cols: usize,
    row_stride: usize,
    data: Vec<i8>,
    scales: Vec<f32>,
}

impl PackedI8Matrix {
    #[inline]
    pub fn rows(&self) -> usize {
        self.rows
    }

    #[inline]
    pub fn cols(&self) -> usize {
        self.cols
    }

    #[inline]
    pub fn row_stride(&self) -> usize {
        self.row_stride
    }

    #[inline]
    pub fn data(&self) -> &[i8] {
        &self.data
    }

    #[inline]
    pub fn scales(&self) -> &[f32] {
        &self.scales
    }

    #[inline]
    fn assert_invariants(&self) {
        assert!(self.row_stride >= self.cols, "row_stride < cols");
        assert_eq!(
            self.row_stride % 32,
            0,
            "row_stride must be a multiple of 32"
        );
        let expected = self
            .rows
            .checked_mul(self.row_stride)
            .expect("PackedI8Matrix size overflow");
        assert_eq!(self.data.len(), expected, "data length mismatch");
        assert_eq!(self.scales.len(), self.rows, "scales length mismatch");
    }

    /// Quantize an unpadded row-major `f32` weight matrix `[rows, cols]` into [`PackedI8Matrix`].
    pub fn from_f32(rows: usize, cols: usize, weights: &[f32]) -> Self {
        let expected_w = rows.checked_mul(cols).expect("weight dims overflow");
        assert_eq!(weights.len(), expected_w, "weight buffer length mismatch");
        let row_stride = pad_stride_32(cols);
        let data_len = rows
            .checked_mul(row_stride)
            .expect("padded weight size overflow");
        let mut data = vec![0i8; data_len];
        let mut scales = Vec::with_capacity(rows);
        for r in 0..rows {
            let src = &weights[r * cols..(r + 1) * cols];
            let dst = &mut data[r * row_stride..(r + 1) * row_stride];
            let s = quantize_row_i8(src, dst);
            scales.push(s);
        }
        let m = Self {
            rows,
            cols,
            row_stride,
            data,
            scales,
        };
        m.assert_invariants();
        m
    }

    /// Construct from unpadded wire-format `i8` bytes `[rows * cols]` and per-row scales `[rows]`.
    pub fn from_raw_i8(rows: usize, cols: usize, raw: &[i8], scales: Vec<f32>) -> Self {
        let expected_raw = rows.checked_mul(cols).expect("raw i8 dims overflow");
        assert_eq!(raw.len(), expected_raw, "raw i8 buffer length mismatch");
        assert_eq!(scales.len(), rows, "scales length mismatch");
        let row_stride = pad_stride_32(cols);
        let data_len = rows
            .checked_mul(row_stride)
            .expect("padded weight size overflow");
        let mut data = vec![0i8; data_len];
        for r in 0..rows {
            let src = &raw[r * cols..(r + 1) * cols];
            let dst = &mut data[r * row_stride..r * row_stride + cols];
            for (d, &v) in dst.iter_mut().zip(src.iter()) {
                // Clamp -128 -> -127 to maintain the overflow-free SIMD invariant.
                *d = v.max(-127);
            }
        }
        let m = Self {
            rows,
            cols,
            row_stride,
            data,
            scales,
        };
        m.assert_invariants();
        m
    }

    /// Export unpadded raw `i8` weights `[rows * cols]`.
    pub fn to_raw_i8(&self) -> Vec<i8> {
        let mut out = Vec::with_capacity(self.rows * self.cols);
        for r in 0..self.rows {
            let start = r * self.row_stride;
            out.extend_from_slice(&self.data[start..start + self.cols]);
        }
        out
    }

    /// Dequantize back to unpadded row-major `f32` `[rows * cols]`.
    pub fn to_f32(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.rows * self.cols);
        for r in 0..self.rows {
            let s = self.scales[r];
            let start = r * self.row_stride;
            for &v in &self.data[start..start + self.cols] {
                out.push(v as f32 * s);
            }
        }
        out
    }

    /// Dequantize a single row `row` into `dst[..self.cols]`.
    #[inline]
    pub fn dequant_row_into(&self, row: usize, dst: &mut [f32]) {
        let s = self.scales[row];
        let start = row * self.row_stride;
        let src = &self.data[start..start + self.cols];
        for (d, &v) in dst[..self.cols].iter_mut().zip(src.iter()) {
            *d = v as f32 * s;
        }
    }

    /// Add dequantized row `row` into `dst[..self.cols]`.
    #[inline]
    pub fn add_dequant_row_into(&self, row: usize, dst: &mut [f32]) {
        let s = self.scales[row];
        let start = row * self.row_stride;
        let src = &self.data[start..start + self.cols];
        for (d, &v) in dst[..self.cols].iter_mut().zip(src.iter()) {
            *d += v as f32 * s;
        }
    }

    /// Serialized payload size in bytes (`data` unpadded + `scales`).
    #[inline]
    pub fn payload_bytes(&self) -> usize {
        self.rows * self.cols + self.rows * 4
    }

    /// Compute `out[r] = sum_k w[r, k] * x_q[k] * w_scale[r] * x_scale + bias[r]`.
    #[inline]
    pub fn matvec_i8(
        &self,
        x_q: &[i8],
        x_scale: f32,
        bias: Option<&[f32]>,
        out: &mut [f32],
        backend: Backend,
    ) {
        self.assert_invariants();
        assert!(x_q.len() >= self.row_stride, "x_q shorter than row_stride");
        assert!(out.len() >= self.rows, "out shorter than rows");
        if let Some(b) = bias {
            assert!(b.len() >= self.rows, "bias shorter than rows");
        }
        if let Backend::Auto = backend {
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            {
                matvec_i8_simd128_4x16(self, x_q, x_scale, bias, out);
                return;
            }
            #[cfg(target_arch = "x86_64")]
            {
                if is_x86_feature_detected!("avx2") {
                    // Safety: runtime AVX2 check succeeded, self.assert_invariants() verified
                    // row_stride % 32 == 0 and data/scales lengths, and x_q/out/bias bounds
                    // were asserted above.
                    unsafe {
                        matvec_i8_avx2_4x32(self, x_q, x_scale, bias, out);
                    }
                    return;
                }
            }
        }
        matvec_i8_scalar_4x16(self, x_q, x_scale, bias, out);
    }

    /// Compute `out[t * rows + r] = sum_k w[r, k] * x_q[t * x_stride + k] * w_scale[r] * x_scales[t] + bias[r]`
    /// for `t in 0..m`, `r in 0..self.rows`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn matmul_i8(
        &self,
        x_q: &[i8],
        x_scales: &[f32],
        x_stride: usize,
        m: usize,
        bias: Option<&[f32]>,
        out: &mut [f32],
        backend: Backend,
    ) {
        self.assert_invariants();
        assert!(x_stride >= self.row_stride, "x_stride < row_stride");
        assert!(x_scales.len() >= m, "x_scales shorter than m");
        let need_x = m.checked_mul(x_stride).expect("x_q size overflow");
        let need_out = m.checked_mul(self.rows).expect("out size overflow");
        assert!(x_q.len() >= need_x, "x_q shorter than m * x_stride");
        assert!(out.len() >= need_out, "out shorter than m * rows");
        if let Some(b) = bias {
            assert!(b.len() >= self.rows, "bias shorter than rows");
        }
        if let Backend::Auto = backend {
            #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
            {
                matmul_i8_simd128_4x16(self, x_q, x_scales, x_stride, m, bias, out);
                return;
            }
            #[cfg(target_arch = "x86_64")]
            {
                if is_x86_feature_detected!("avx2") {
                    // Safety: runtime AVX2 check succeeded, self.assert_invariants() verified
                    // row_stride % 32 == 0 and data/scales lengths, and x_q/x_scales/out/bias
                    // bounds were asserted above.
                    unsafe {
                        matmul_i8_avx2_4x32(self, x_q, x_scales, x_stride, m, bias, out);
                    }
                    return;
                }
            }
        }
        matmul_i8_scalar_4x16(self, x_q, x_scales, x_stride, m, bias, out);
    }
}

/// Dynamic per-token symmetric absmax quantization `f32 -> i8` clamped to `[-127, 127]`.
///
/// Writes `src.len()` quantized values and zeros any trailing padding in `dst[src.len()..]`.
/// Returns the dequantization scale `max_abs / 127.0` (`0.0` if the row is identically zero).
#[inline]
pub fn quantize_row_i8(src: &[f32], dst: &mut [i8]) -> f32 {
    debug_assert!(dst.len() >= src.len());
    let mut max_abs = 0.0f32;
    for &v in src {
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
        }
    }
    if max_abs == 0.0 {
        dst.fill(0);
        return 0.0;
    }
    let scale = max_abs / 127.0;
    let inv = 127.0 / max_abs;
    for (d, &v) in dst[..src.len()].iter_mut().zip(src.iter()) {
        let q = (v * inv).round_ties_even().clamp(-127.0, 127.0);
        *d = q as i8;
    }
    if dst.len() > src.len() {
        dst[src.len()..].fill(0);
    }
    scale
}

/// Quantize a batch of `m` rows `[m, cols]` into padded `i8` buffer `[m, stride]`.
#[inline]
pub fn quantize_matrix_i8(
    src: &[f32],
    m: usize,
    cols: usize,
    stride: usize,
    dst_q: &mut [i8],
    dst_scales: &mut [f32],
) {
    debug_assert!(stride >= cols);
    for t in 0..m {
        let s = &src[t * cols..(t + 1) * cols];
        let d = &mut dst_q[t * stride..(t + 1) * stride];
        dst_scales[t] = quantize_row_i8(s, d);
    }
}

/// Pure scalar `i8` dot product with exact `i32` accumulation.
#[inline]
pub fn dot_i8_scalar(a: &[i8], b: &[i8]) -> i32 {
    debug_assert_eq!(a.len(), b.len());
    let mut acc = 0i32;
    for (&x, &y) in a.iter().zip(b.iter()) {
        acc += (x as i32) * (y as i32);
    }
    acc
}

/// Portable scalar `4x16` register-blocked INT8 matrix-vector product.
pub fn matvec_i8_scalar_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scale: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    let stride = w.row_stride;
    let rows = w.rows;
    let blocks4 = rows / 4;

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let row0 = &w.data[r0 * stride..(r0 + 1) * stride];
        let row1 = &w.data[(r0 + 1) * stride..(r0 + 2) * stride];
        let row2 = &w.data[(r0 + 2) * stride..(r0 + 3) * stride];
        let row3 = &w.data[(r0 + 3) * stride..(r0 + 4) * stride];

        let mut acc0 = 0i32;
        let mut acc1 = 0i32;
        let mut acc2 = 0i32;
        let mut acc3 = 0i32;

        let mut k = 0;
        while k + 16 <= stride {
            for j in 0..16 {
                let x = x_q[k + j] as i32;
                acc0 += x * (row0[k + j] as i32);
                acc1 += x * (row1[k + j] as i32);
                acc2 += x * (row2[k + j] as i32);
                acc3 += x * (row3[k + j] as i32);
            }
            k += 16;
        }
        while k < stride {
            let x = x_q[k] as i32;
            acc0 += x * (row0[k] as i32);
            acc1 += x * (row1[k] as i32);
            acc2 += x * (row2[k] as i32);
            acc3 += x * (row3[k] as i32);
            k += 1;
        }

        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);

        out[r0] = (acc0 as f32) * (w.scales[r0] * x_scale) + b0;
        out[r0 + 1] = (acc1 as f32) * (w.scales[r0 + 1] * x_scale) + b1;
        out[r0 + 2] = (acc2 as f32) * (w.scales[r0 + 2] * x_scale) + b2;
        out[r0 + 3] = (acc3 as f32) * (w.scales[r0 + 3] * x_scale) + b3;
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let acc = dot_i8_scalar(&x_q[..stride], row);
        let br = bias.map_or(0.0, |b| b[r]);
        out[r] = (acc as f32) * (w.scales[r] * x_scale) + br;
    }
}

/// Portable scalar `4x16` register-blocked INT8 matrix-matrix product.
pub fn matmul_i8_scalar_4x16(
    w: &PackedI8Matrix,
    x_q: &[i8],
    x_scales: &[f32],
    x_stride: usize,
    m: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    let rows = w.rows;
    let stride = w.row_stride;
    let blocks4 = rows / 4;

    for b4 in 0..blocks4 {
        let r0 = b4 * 4;
        let row0 = &w.data[r0 * stride..(r0 + 1) * stride];
        let row1 = &w.data[(r0 + 1) * stride..(r0 + 2) * stride];
        let row2 = &w.data[(r0 + 2) * stride..(r0 + 3) * stride];
        let row3 = &w.data[(r0 + 3) * stride..(r0 + 4) * stride];
        let s0 = w.scales[r0];
        let s1 = w.scales[r0 + 1];
        let s2 = w.scales[r0 + 2];
        let s3 = w.scales[r0 + 3];
        let b0 = bias.map_or(0.0, |b| b[r0]);
        let b1 = bias.map_or(0.0, |b| b[r0 + 1]);
        let b2 = bias.map_or(0.0, |b| b[r0 + 2]);
        let b3 = bias.map_or(0.0, |b| b[r0 + 3]);

        for t in 0..m {
            let xt = &x_q[t * x_stride..t * x_stride + stride];
            let xs = x_scales[t];
            let mut acc0 = 0i32;
            let mut acc1 = 0i32;
            let mut acc2 = 0i32;
            let mut acc3 = 0i32;
            let mut k = 0;
            while k + 16 <= stride {
                for j in 0..16 {
                    let x = xt[k + j] as i32;
                    acc0 += x * (row0[k + j] as i32);
                    acc1 += x * (row1[k + j] as i32);
                    acc2 += x * (row2[k + j] as i32);
                    acc3 += x * (row3[k + j] as i32);
                }
                k += 16;
            }
            while k < stride {
                let x = xt[k] as i32;
                acc0 += x * (row0[k] as i32);
                acc1 += x * (row1[k] as i32);
                acc2 += x * (row2[k] as i32);
                acc3 += x * (row3[k] as i32);
                k += 1;
            }
            let base = t * rows + r0;
            out[base] = (acc0 as f32) * (s0 * xs) + b0;
            out[base + 1] = (acc1 as f32) * (s1 * xs) + b1;
            out[base + 2] = (acc2 as f32) * (s2 * xs) + b2;
            out[base + 3] = (acc3 as f32) * (s3 * xs) + b3;
        }
    }

    for r in (blocks4 * 4)..rows {
        let row = &w.data[r * stride..(r + 1) * stride];
        let sr = w.scales[r];
        let br = bias.map_or(0.0, |b| b[r]);
        for t in 0..m {
            let xt = &x_q[t * x_stride..t * x_stride + stride];
            let acc = dot_i8_scalar(xt, row);
            out[t * rows + r] = (acc as f32) * (sr * x_scales[t]) + br;
        }
    }
}

/// Reference FP32 matrix-matrix product `out[t, r] = sum_k w[r, k] * x[t, k] + bias[r]`.
#[inline]
pub fn matmul_f32(
    rows: usize,
    cols: usize,
    w: &[f32],
    x: &[f32],
    m: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    for t in 0..m {
        let xt = &x[t * cols..(t + 1) * cols];
        let ot = &mut out[t * rows..(t + 1) * rows];
        for r in 0..rows {
            let wr = &w[r * cols..(r + 1) * cols];
            let mut acc = 0.0f32;
            for (&a, &b) in wr.iter().zip(xt.iter()) {
                acc += a * b;
            }
            if let Some(bv) = bias {
                acc += bv[r];
            }
            ot[r] = acc;
        }
    }
}

/// Reference FP32 matrix-vector product `out[r] = sum_k w[r, k] * x[k] + bias[r]`.
#[inline]
pub fn matvec_f32(
    rows: usize,
    cols: usize,
    w: &[f32],
    x: &[f32],
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    for r in 0..rows {
        let wr = &w[r * cols..(r + 1) * cols];
        let mut acc = 0.0f32;
        for (&a, &b) in wr.iter().zip(x.iter()) {
            acc += a * b;
        }
        if let Some(bv) = bias {
            acc += bv[r];
        }
        out[r] = acc;
    }
}

// ---------------------------------------------------------------------------
// wasm32 +simd128 micro-kernel (`i16x8_extend_low/high_i8x16` + `i32x4_dot_i16x8`)
// ---------------------------------------------------------------------------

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

// ---------------------------------------------------------------------------
// x86_64 AVX2 micro-kernel (4x32, exact for all inputs in [-127, 127])
// ---------------------------------------------------------------------------

/// Horizontal sum of the 8 `i32` lanes in an AVX2 register.
///
/// # Safety
/// Caller must ensure AVX2 is supported on the current CPU.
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

/// Accumulate one 32-lane `i8` dot product into `acc` using AVX2.
///
/// # Safety
/// Caller must ensure AVX2 is supported on the current CPU, `abs_a == _mm256_sign_epi8(a, a)`,
/// and all lanes of `a` and `b` lie in `[-127, 127]` to avoid signed `i16` saturation.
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
    // Because a, b are in [-127, 127]: abs_a in [0, 127], sb in [-127, 127],
    // sum of two products in [-32258, 32258] which never saturates signed i16.
    let sb = _mm256_sign_epi8(b, a);
    let prod16 = _mm256_maddubs_epi16(abs_a, sb);
    let prod32 = _mm256_madd_epi16(prod16, ones);
    _mm256_add_epi32(acc, prod32)
}

/// Exact AVX2 dot product for `[-127, 127]` slices whose length is a multiple of 32.
///
/// # Safety
/// Caller must ensure AVX2 is supported on the current CPU and all elements of `a` and `b`
/// lie in `[-127, 127]`.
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
///
/// # Safety
/// Caller must ensure AVX2 is supported on the current CPU and all elements of `x_q` lie in
/// `[-127, 127]`. Slice lengths and `row_stride % 32 == 0` are asserted below.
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

/// AVX2 `4x32` register-blocked matrix-matrix product (2 tokens per inner loop, 4 weight rows).
///
/// # Safety
/// Caller must ensure AVX2 is supported on the current CPU and all elements of `x_q` lie in
/// `[-127, 127]`. Slice lengths and `row_stride % 32 == 0` are asserted below.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matmul_scalar_4x16_handles_non_mult_16_tail() {
        let rows = 6;
        let stride = 19; // not a multiple of 16
        let m = 3;
        let data: Vec<i8> = (0..(rows * stride))
            .map(|i| (((i * 17 + 3) % 21) as i8) - 10)
            .collect();
        let scales = vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6];
        let bias = vec![0.01, -0.02, 0.03, -0.04, 0.05, -0.06];
        let w = PackedI8Matrix {
            rows,
            cols: stride,
            row_stride: stride,
            data,
            scales,
        };
        let x_q: Vec<i8> = (0..(m * stride))
            .map(|i| (((i * 11 + 5) % 19) as i8) - 9)
            .collect();
        let x_scales = vec![0.25, 0.5, 0.75];
        let mut out_mm = vec![0.0f32; m * rows];
        matmul_i8_scalar_4x16(&w, &x_q, &x_scales, stride, m, Some(&bias), &mut out_mm);

        for t in 0..m {
            let mut out_mv = vec![0.0f32; rows];
            matvec_i8_scalar_4x16(
                &w,
                &x_q[t * stride..(t + 1) * stride],
                x_scales[t],
                Some(&bias),
                &mut out_mv,
            );
            assert_eq!(&out_mm[t * rows..(t + 1) * rows], &out_mv[..]);
            for r in 0..rows {
                let acc = dot_i8_scalar(
                    &w.data[r * stride..(r + 1) * stride],
                    &x_q[t * stride..(t + 1) * stride],
                );
                let expected = (acc as f32) * (w.scales[r] * x_scales[t]) + bias[r];
                assert_eq!(out_mm[t * rows + r], expected);
            }
        }
    }

    #[test]
    fn from_raw_i8_clamps_neg_128_to_neg_127() {
        let m = PackedI8Matrix::from_raw_i8(1, 3, &[-128, -127, 127], vec![0.5]);
        assert_eq!(m.to_raw_i8(), vec![-127, -127, 127]);
        assert_eq!(m.to_f32(), vec![-63.5, -63.5, 63.5]);
    }
}
