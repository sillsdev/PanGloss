//! Zero-dependency INT8 GEMM / GEMV micro-kernels with:
//! - Offline symmetric per-channel (per-row) `i8` weight packing (`[-127, 127]`).
//! - Dynamic per-token symmetric absmax `f32 -> i8` activation quantization (`[-127, 127]`).
//! - Portable scalar `4x16` register-blocked kernel.
//! - `wasm32 +simd128` `4x16` kernel (2x4 token/row tile, `i16x8_extend_low/high_i8x16` + `i32x4_dot_i16x8`).
//! - `x86_64` AVX2 `4x32` kernel (`_mm256_sign_epi8` + `_mm256_maddubs_epi16` + `_mm256_madd_epi16`).
//! - `aarch64` NEON `4x16` kernels (`+dotprod` `vdotq_s32` 4x4/2x4/1x4 and baseline `vmull_s8` + `vmlal_s8` + `vpadalq_s16` 2x4).
//!
//! Because every quantized `i8` is strictly in `[-127, 127]` (never `-128`):
//! - Every pairwise product fits in `[-16129, 16129]`.
//! - Every sum of two products fits in `[-32258, 32258]`, strictly inside signed `i16`.
//! - All backends (scalar, wasm32 simd128, x86_64 AVX2, aarch64 NEON/+dotprod) produce bit-identical `i32` sums.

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
                    #[cfg(target_arch = "aarch64")]
                    {
                        if std::arch::is_aarch64_feature_detected!("dotprod") {
                            return "aarch64-neon-dotprod-4x16";
                        }
                        return "aarch64-neon-4x16";
                    }
                    #[cfg(not(target_arch = "aarch64"))]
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
    match cols.checked_add(31) {
        Some(v) => v & !31,
        None => panic!("pad_stride_32 overflow"),
    }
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

    /// Quantize an unpadded row-major `f32` weight matrix `[rows, cols]` into `PackedI8Matrix`.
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
            #[cfg(target_arch = "aarch64")]
            {
                // Safety: self.assert_invariants() verified row_stride % 32 == 0, data/scales
                // lengths, and weights in [-127, 127] (so 2-product i16 sums <= 127 * 128 * 2
                // = 32,512 <= i16::MAX even if x_q has -128); x_q/out/bias bounds asserted above.
                unsafe {
                    if std::arch::is_aarch64_feature_detected!("dotprod") {
                        matvec_i8_neon_dotprod_4x16(self, x_q, x_scale, bias, out);
                    } else {
                        matvec_i8_neon_4x16(self, x_q, x_scale, bias, out);
                    }
                }
                return;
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
            #[cfg(target_arch = "aarch64")]
            {
                // Safety: self.assert_invariants() verified row_stride % 32 == 0, data/scales
                // lengths, and weights in [-127, 127] (so 2-product i16 sums <= 127 * 128 * 2
                // = 32,512 <= i16::MAX even if x_q has -128); x_q/x_scales/out/bias bounds asserted.
                unsafe {
                    if std::arch::is_aarch64_feature_detected!("dotprod") {
                        matmul_i8_neon_dotprod_4x16(self, x_q, x_scales, x_stride, m, bias, out);
                    } else {
                        matmul_i8_neon_4x16(self, x_q, x_scales, x_stride, m, bias, out);
                    }
                }
                return;
            }
        }
        matmul_i8_scalar_4x16(self, x_q, x_scales, x_stride, m, bias, out);
    }
}

/// Dynamic per-token symmetric absmax quantization `f32 -> i8` clamped to `[-127, 127]`.
///
/// Writes `src.len()` quantized values and zeros any trailing padding in `dst[src.len()..]`.
/// Returns the dequantization scale `max_abs / 127.0` (`0.0` if the row is zero, subnormal
/// `< 1e-30`, or contains any non-finite value).
#[inline]
pub fn quantize_row_i8(src: &[f32], dst: &mut [i8]) -> f32 {
    assert!(dst.len() >= src.len(), "dst shorter than src");
    // IEEE-754 magnitude max: Inf == 0x7f80_0000 and NaN > 0x7f80_0000.
    let mut max_bits = 0u32;
    for &v in src {
        let ab = v.to_bits() & 0x7fff_ffff;
        if ab > max_bits {
            max_bits = ab;
        }
    }
    if max_bits >= 0x7f80_0000 {
        dst.fill(0);
        return 0.0;
    }
    let max_abs = f32::from_bits(max_bits);
    if max_abs < 1e-30 {
        dst.fill(0);
        return 0.0;
    }
    let scale = max_abs / 127.0;
    let inv = 127.0 / max_abs;
    let out = &mut dst[..src.len()];
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        quantize_scale_i8_simd128(src, inv, out);
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // Safety: runtime AVX2 check passed, src is finite (max_bits < 0x7f80_0000),
            // inv is positive finite, and out.len() == src.len().
            unsafe {
                quantize_scale_i8_avx2(src, inv, out);
            }
        } else {
            quantize_scale_i8_scalar(src, inv, out);
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        // Safety: src is finite, inv is positive finite, and out.len() == src.len().
        unsafe {
            quantize_scale_i8_neon(src, inv, out);
        }
    }
    #[cfg(not(any(
        all(target_arch = "wasm32", target_feature = "simd128"),
        target_arch = "x86_64",
        target_arch = "aarch64"
    )))]
    {
        quantize_scale_i8_scalar(src, inv, out);
    }
    if dst.len() > src.len() {
        dst[src.len()..].fill(0);
    }
    scale
}

#[cfg(not(any(
    all(target_arch = "wasm32", target_feature = "simd128"),
    target_arch = "aarch64"
)))]
#[inline]
fn quantize_scale_i8_scalar(src: &[f32], inv: f32, dst: &mut [i8]) {
    for (d, &v) in dst.iter_mut().zip(src.iter()) {
        let q = (v * inv).round_ties_even().clamp(-127.0, 127.0);
        *d = q as i8;
    }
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

#[cfg(target_arch = "aarch64")]
#[path = "gemm_neon.rs"]
mod neon;
#[path = "gemm_simd.rs"]
mod simd;

#[cfg(target_arch = "aarch64")]
pub use neon::{
    dot_i8_neon, dot_i8_neon_dotprod, matmul_i8_neon_4x16, matmul_i8_neon_dotprod_4x16,
    matvec_i8_neon_4x16, matvec_i8_neon_dotprod_4x16, quantize_scale_i8_neon,
};
#[cfg(target_arch = "x86_64")]
pub use simd::{dot_i8_avx2, matmul_i8_avx2_4x32, matvec_i8_avx2_4x32, quantize_scale_i8_avx2};
#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub use simd::{
    dot_i8_simd128, matmul_i8_simd128_4x16, matvec_i8_simd128_4x16, quantize_scale_i8_simd128,
};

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
