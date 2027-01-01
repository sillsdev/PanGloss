//! Zero-dependency pure-Rust INT8 Enhancer Transformer inference engine (`pg-morphlm`).
//!
//! Covers the `C43` bidirectional Transformer family (`d=192` compact or `d=256` Stage-3 default):
//! `RMSNorm`, interleaved `RoPE`, optional per-head `QK-Norm`, optional Qwen3 headwise gate and
//! Diff-Attn V2, `SwiGLU`, expected-reading input pooling (`E_root`, `E_pos`, `E_root_pos`,
//! `E_morph`, `E_slot`, `E_ord`, `E_mask`), and a Factored Conditional Head (`pos -> tied root ->
//! excl / rep`) with either a 1-layer linear `cond_pos` projection or a 2-layer SiLU MLP
//! (`cond_pos.0/2`). `PGMLM1 v1` does not implement `hc2`, `resformer`, or `meta_tokens`.
//!
//! Weights travel in the little-endian `PGMLM1` binary format (`format`), with per-row `i8`
//! quantization strictly clamped to `[-127, 127]` so scalar, `wasm32 +simd128`, `x86_64` AVX2,
//! and `aarch64` NEON/`+dotprod` kernels produce bit-identical `i32` accumulations (`gemm`).

pub mod format;
mod forward;
pub mod gemm;
pub mod model;
mod ops_simd;

pub use format::{Archive, FormatError, ModelConfig, MorphLmError};
pub use forward::MaskedTargetState;
pub use gemm::{Backend, PackedI8Matrix};
pub use model::{
    CondPos, FactoredHead, Layer, Linear, MorphLm, Precision, ReadingInput, Workspace,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{TensorData, TensorRecord};
    use crate::gemm::{
        dot_i8_scalar, matmul_f32, matvec_f32, pad_stride_32, quantize_matrix_i8, quantize_row_i8,
    };
    use crate::model::{take_1d, take_linear};

    fn cosine_sim(a: &[f32], b: &[f32]) -> f32 {
        assert_eq!(a.len(), b.len());
        let (mut dot, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
        for (&x, &y) in a.iter().zip(b.iter()) {
            dot += (x as f64) * (y as f64);
            na += (x as f64) * (x as f64);
            nb += (y as f64) * (y as f64);
        }
        (dot / (na.sqrt() * nb.sqrt() + 1e-12)) as f32
    }

    fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
        a.iter()
            .zip(b.iter())
            .map(|(&x, &y)| (x - y).abs())
            .fold(0.0f32, f32::max)
    }

    fn pseudo_rand(seed: &mut u64) -> f32 {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let u = ((*seed >> 40) as f32) / ((1u32 << 24) as f32);
        u * 2.0 - 1.0
    }

    #[test]
    fn gemm_i8_matches_f32_reference_and_backends_agree() {
        let mut seed = 42u64;
        for &(m, n, k) in &[
            (1usize, 21usize, 192usize),
            (7, 299, 192),
            (16, 512, 192),
            (5, 34, 73),
        ] {
            let mut w_f32 = vec![0.0f32; n * k];
            for v in &mut w_f32 {
                *v = pseudo_rand(&mut seed) * 0.5;
            }
            let mut x_f32 = vec![0.0f32; m * k];
            for v in &mut x_f32 {
                *v = pseudo_rand(&mut seed) * 1.5;
            }
            let mut bias = vec![0.0f32; n];
            for v in &mut bias {
                *v = pseudo_rand(&mut seed) * 0.1;
            }

            let w_q = PackedI8Matrix::from_f32(n, k, &w_f32);
            let stride = pad_stride_32(k);
            let mut x_q = vec![0i8; m * stride];
            let mut x_scales = vec![0.0f32; m];
            quantize_matrix_i8(&x_f32, m, k, stride, &mut x_q, &mut x_scales);

            let mut out_ref = vec![0.0f32; m * n];
            matmul_f32(n, k, &w_f32, &x_f32, m, Some(&bias), &mut out_ref);

            let mut out_scalar = vec![0.0f32; m * n];
            w_q.matmul_i8(
                &x_q,
                &x_scales,
                stride,
                m,
                Some(&bias),
                &mut out_scalar,
                Backend::Scalar,
            );

            let mut out_auto = vec![0.0f32; m * n];
            w_q.matmul_i8(
                &x_q,
                &x_scales,
                stride,
                m,
                Some(&bias),
                &mut out_auto,
                Backend::Auto,
            );

            // Backends must be bit-identical (same integer accumulations & float scales).
            assert_eq!(
                out_scalar, out_auto,
                "matmul backend mismatch for ({m},{n},{k})"
            );

            let cos = cosine_sim(&out_ref, &out_auto);
            assert!(cos > 0.9995, "cosine too low for ({m},{n},{k}): {cos}");

            // Verify matvec path for token 0 matches matmul row 0 identically.
            let mut mv_scalar = vec![0.0f32; n];
            let mut mv_auto = vec![0.0f32; n];
            w_q.matvec_i8(
                &x_q[..stride],
                x_scales[0],
                Some(&bias),
                &mut mv_scalar,
                Backend::Scalar,
            );
            w_q.matvec_i8(
                &x_q[..stride],
                x_scales[0],
                Some(&bias),
                &mut mv_auto,
                Backend::Auto,
            );
            assert_eq!(mv_scalar, mv_auto, "matvec backend mismatch");
            assert_eq!(mv_scalar, out_scalar[..n], "matvec vs matmul row0 mismatch");

            let mut mv_ref = vec![0.0f32; n];
            matvec_f32(n, k, &w_f32, &x_f32[..k], Some(&bias), &mut mv_ref);
            assert!(cosine_sim(&mv_ref, &mv_auto) > 0.9995);
        }
    }

    #[test]
    fn dot_i8_extremes_no_overflow() {
        let a = vec![127i8; 512];
        let b_pos = vec![127i8; 512];
        let b_neg = vec![-127i8; 512];
        let expected_pos = 512i32 * 127 * 127;
        assert_eq!(dot_i8_scalar(&a, &b_pos), expected_pos);
        assert_eq!(dot_i8_scalar(&a, &b_neg), -expected_pos);
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            unsafe {
                assert_eq!(gemm::dot_i8_avx2(&a, &b_pos), expected_pos);
                assert_eq!(gemm::dot_i8_avx2(&a, &b_neg), -expected_pos);
            }
        }
        #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
        {
            assert_eq!(gemm::dot_i8_simd128(&a, &b_pos), expected_pos);
            assert_eq!(gemm::dot_i8_simd128(&a, &b_neg), -expected_pos);
        }
        #[cfg(target_arch = "aarch64")]
        // Safety: inputs are strictly in [-127, 127] and K = 512 cannot overflow i32.
        unsafe {
            assert_eq!(gemm::dot_i8_neon(&a, &b_pos), expected_pos);
            assert_eq!(gemm::dot_i8_neon(&a, &b_neg), -expected_pos);
            if std::arch::is_aarch64_feature_detected!("dotprod") {
                assert_eq!(gemm::dot_i8_neon_dotprod(&a, &b_pos), expected_pos);
                assert_eq!(gemm::dot_i8_neon_dotprod(&a, &b_neg), -expected_pos);
            }
        }
    }

    #[test]
    fn quantize_row_handles_zero_and_padding() {
        let zeros = [0.0f32; 10];
        let mut dst = [7i8; 32];
        let s = quantize_row_i8(&zeros, &mut dst);
        assert_eq!(s, 0.0);
        assert!(dst.iter().all(|&v| v == 0));

        let vals = [0.0, 2.0, -4.0, 1.0];
        let mut dst2 = [99i8; 32];
        let s2 = quantize_row_i8(&vals, &mut dst2);
        assert!((s2 - 4.0 / 127.0).abs() < 1e-7);
        assert_eq!(dst2[2], -127);
        assert!(dst2[4..].iter().all(|&v| v == 0));
    }

    #[test]
    fn neg_128_clamped_consistently_across_loaders() {
        let cfg = ModelConfig {
            d_model: 32,
            n_layers: 1,
            n_heads: 2,
            d_ff: 64,
            max_seq_len: 16,
            n_roots: 4,
            n_pos: 2,
            n_root_pos: 2,
            n_morph: 0,
            n_slot: 0,
            n_ord: 0,
            n_excl_logits: 2,
            n_rep: 2,
            ..ModelConfig::c43_compact()
        };
        let mut arch = Archive {
            config: cfg.clone(),
            grammar_hash: [0x11u8; 32],
            vocab_hash: [0x22u8; 32],
            tensors: std::collections::BTreeMap::new(),
        };
        arch.tensors.insert(
            "v".to_owned(),
            TensorRecord {
                ndim: 1,
                rows: 3,
                cols: 1,
                data: TensorData::I8PerRow {
                    scales: vec![0.5, 0.5, 0.5],
                    data: vec![-128, -127, 127],
                },
            },
        );
        arch.tensors.insert(
            "w".to_owned(),
            TensorRecord {
                ndim: 2,
                rows: 1,
                cols: 3,
                data: TensorData::I8PerRow {
                    scales: vec![0.5],
                    data: vec![-128, -127, 127],
                },
            },
        );
        let v = take_1d(&arch, "v", 3).expect("take_1d");
        assert_eq!(v, vec![-63.5, -63.5, 63.5]);

        let w_f32 = take_linear(&arch, "w", 1, 3, Precision::F32).expect("take_linear f32");
        let w_i8 = take_linear(&arch, "w", 1, 3, Precision::I8).expect("take_linear i8");
        let mut row_f32 = [0.0f32; 3];
        let mut row_i8 = [0.0f32; 3];
        w_f32.dequant_row_into(0, &mut row_f32);
        w_i8.dequant_row_into(0, &mut row_i8);
        assert_eq!(row_f32, [-63.5, -63.5, 63.5]);
        assert_eq!(row_i8, [-63.5, -63.5, 63.5]);
    }

    #[test]
    fn pgmlm1_format_roundtrip_and_error_checks() {
        let cfg = ModelConfig {
            d_model: 64,
            n_layers: 2,
            n_heads: 4,
            d_ff: 128,
            n_roots: 120,
            n_pos: 9,
            n_excl_logits: 33,
            n_rep: 11,
            ..ModelConfig::c43_default()
        };

        let mut model = MorphLm::synthetic(cfg.clone(), 1234, Precision::F32);
        model.grammar_hash = [0xabu8; 32];
        model.vocab_hash = [0xcdu8; 32];
        let bytes_i8 = model.to_bytes(true).expect("serialize i8");
        let bytes_f32 = model.to_bytes(false).expect("serialize f32");
        assert!(
            bytes_i8.len() < bytes_f32.len() / 3,
            "expected >3x compression"
        );

        let arch = Archive::from_bytes(&bytes_i8).expect("valid i8 archive");
        assert_eq!(arch.config, cfg);
        assert_eq!(arch.grammar_hash(), &[0xabu8; 32]);
        assert_eq!(arch.vocab_hash(), &[0xcdu8; 32]);
        let re = arch.to_bytes().expect("re-serialize");
        assert_eq!(re, bytes_i8);

        let loaded = MorphLm::from_bytes(&bytes_i8).expect("load i8 model");
        assert_eq!(loaded.param_count(), model.param_count());
        assert_eq!(loaded.grammar_hash(), &[0xabu8; 32]);
        assert_eq!(loaded.vocab_hash(), &[0xcdu8; 32]);

        // Error checks
        let mut bad_magic = bytes_i8.clone();
        bad_magic[0] = b'X';
        assert_eq!(Archive::from_bytes(&bad_magic), Err(FormatError::BadMagic));

        let mut bad_ver = bytes_i8.clone();
        bad_ver[6] = 99;
        assert!(matches!(
            Archive::from_bytes(&bad_ver),
            Err(FormatError::UnsupportedVersion(_))
        ));

        let trunc = &bytes_i8[..bytes_i8.len() - 5];
        assert!(matches!(
            Archive::from_bytes(trunc),
            Err(FormatError::Truncated(_))
        ));

        let mut trail = bytes_i8.clone();
        trail.push(0);
        assert_eq!(
            Archive::from_bytes(&trail),
            Err(FormatError::TrailingBytes(1))
        );
    }

    fn build_header(cfg: &ModelConfig, n_tensors: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(format::MAGIC);
        out.extend_from_slice(&format::VERSION.to_le_bytes());
        out.extend_from_slice(&[0u8; 32]); // grammar_hash
        out.extend_from_slice(&[0u8; 32]); // vocab_hash
        for v in [
            cfg.d_model as u32,
            cfg.n_layers as u32,
            cfg.n_heads as u32,
            cfg.d_ff as u32,
            cfg.max_seq_len as u32,
            cfg.n_roots as u32,
            cfg.n_pos as u32,
            cfg.n_root_pos as u32,
            cfg.n_morph as u32,
            cfg.n_slot as u32,
            cfg.n_ord as u32,
            cfg.n_excl_logits as u32,
            cfg.n_rep as u32,
            cfg.flags(),
        ] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&cfg.rope_base.to_le_bytes());
        out.extend_from_slice(&cfg.norm_eps.to_le_bytes());
        out.extend_from_slice(&n_tensors.to_le_bytes());
        out
    }

    #[test]
    fn pgmlm1_rejects_crafted_oom_and_malformed_archives() {
        let base = ModelConfig {
            d_model: 32,
            n_layers: 1,
            n_heads: 2,
            d_ff: 64,
            max_seq_len: 32,
            n_roots: 16,
            n_pos: 4,
            n_root_pos: 4,
            n_morph: 8,
            n_slot: 4,
            n_ord: 17,
            n_excl_logits: 8,
            n_rep: 4,
            ..ModelConfig::c43_compact()
        };

        // Crafted OOM max_seq_len = 0x1000_0000
        let oom = ModelConfig {
            max_seq_len: 0x1000_0000,
            ..base.clone()
        };
        let bytes = build_header(&oom, 0);
        assert!(matches!(
            Archive::from_bytes(&bytes),
            Err(FormatError::InvalidConfig(_))
        ));
        assert!(matches!(
            MorphLm::from_bytes(&bytes),
            Err(FormatError::InvalidConfig(_))
        ));

        // Crafted OOM via product max_seq_len * n_roots inside individual field caps (16 GiB).
        let prod_oom = ModelConfig {
            max_seq_len: format::MAX_SEQ_LEN,
            n_roots: format::MAX_ROOTS,
            ..base.clone()
        };
        let prod_bytes = build_header(&prod_oom, 0);
        assert!(matches!(
            Archive::from_bytes(&prod_bytes),
            Err(FormatError::InvalidConfig(_))
        ));
        assert!(matches!(
            Workspace::try_new(&prod_oom),
            Err(FormatError::InvalidConfig(_))
        ));
        assert!(matches!(
            MorphLm::from_bytes(&prod_bytes),
            Err(FormatError::InvalidConfig(_))
        ));

        // InvalidConfig variants
        for mut bad in [
            ModelConfig {
                n_pos: 0,
                ..base.clone()
            },
            ModelConfig {
                rope_base: f32::NAN,
                ..base.clone()
            },
            ModelConfig {
                norm_eps: 0.0,
                ..base.clone()
            },
            ModelConfig {
                n_layers: 65,
                ..base.clone()
            },
            ModelConfig {
                d_model: 0,
                ..base.clone()
            },
            ModelConfig {
                d_model: 30,
                n_heads: 2, // head_dim = 15 (odd)
                ..base.clone()
            },
        ] {
            if bad.d_model == 0 {
                bad.n_heads = 2;
            }
            let b = build_header(&bad, 0);
            assert!(
                matches!(Archive::from_bytes(&b), Err(FormatError::InvalidConfig(_))),
                "expected InvalidConfig for {bad:?}"
            );
        }

        // DuplicateTensor
        let mut dup = build_header(&base, 2);
        for _ in 0..2 {
            dup.extend_from_slice(&1u16.to_le_bytes());
            dup.push(b'a');
            dup.push(0); // F32
            dup.push(1); // 1D
            dup.extend_from_slice(&1u32.to_le_bytes());
            dup.extend_from_slice(&1u32.to_le_bytes());
            dup.extend_from_slice(&1.0f32.to_le_bytes());
        }
        assert_eq!(
            Archive::from_bytes(&dup),
            Err(FormatError::DuplicateTensor("a".to_owned()))
        );

        // UnknownDtype
        let mut unk = build_header(&base, 1);
        unk.extend_from_slice(&1u16.to_le_bytes());
        unk.push(b'x');
        unk.push(99); // unknown dtype
        unk.push(1);
        unk.extend_from_slice(&1u32.to_le_bytes());
        unk.extend_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            Archive::from_bytes(&unk),
            Err(FormatError::UnknownDtype(99))
        );

        // InvalidShape (1D tensor with cols != 1)
        let mut bad_shape = build_header(&base, 1);
        bad_shape.extend_from_slice(&1u16.to_le_bytes());
        bad_shape.push(b's');
        bad_shape.push(0);
        bad_shape.push(1);
        bad_shape.extend_from_slice(&4u32.to_le_bytes());
        bad_shape.extend_from_slice(&2u32.to_le_bytes());
        assert!(matches!(
            Archive::from_bytes(&bad_shape),
            Err(FormatError::InvalidShape(_))
        ));

        // InvalidShape (overflowing rows * cols on 32-bit or huge claim)
        let mut ovf_shape = build_header(&base, 1);
        ovf_shape.extend_from_slice(&1u16.to_le_bytes());
        ovf_shape.push(b'o');
        ovf_shape.push(0);
        ovf_shape.push(2);
        ovf_shape.extend_from_slice(&u32::MAX.to_le_bytes());
        ovf_shape.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            Archive::from_bytes(&ovf_shape),
            Err(FormatError::InvalidShape(_) | FormatError::Truncated(_))
        ));

        // InvalidUtf8
        let mut bad_utf8 = build_header(&base, 1);
        bad_utf8.extend_from_slice(&2u16.to_le_bytes());
        bad_utf8.extend_from_slice(&[0xff, 0xfe]);
        bad_utf8.push(0);
        bad_utf8.push(1);
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        assert_eq!(
            Archive::from_bytes(&bad_utf8),
            Err(FormatError::InvalidUtf8)
        );
    }

    #[test]
    fn cond_pos_variants_load_roundtrip_and_match_reference() {
        let cfg = ModelConfig {
            d_model: 32,
            n_layers: 1,
            n_heads: 2,
            d_ff: 64,
            max_seq_len: 16,
            n_roots: 20,
            n_pos: 5,
            n_excl_logits: 7,
            n_rep: 4,
            ..ModelConfig::c43_default()
        };
        let d = cfg.d_model;
        let mut seed = 0xabcd_1234u64;
        let mut rand_vec =
            |n: usize| -> Vec<f32> { (0..n).map(|_| pseudo_rand(&mut seed) * 0.2).collect() };

        let roots: Vec<usize> = (0..6).map(|i| (i * 7 + 1) % cfg.n_roots).collect();
        let pos: Vec<usize> = (0..6).map(|i| (i * 3 + 2) % cfg.n_pos).collect();

        // 1) 1-layer linear with bias (`cond_pos.weight`, `cond_pos.bias`)
        let w_lin = rand_vec(d * d);
        let b_lin = rand_vec(d);
        let mut m_lin = MorphLm::synthetic(cfg.clone(), 0x77, Precision::F32);
        m_lin.head.cond_pos = CondPos::Linear {
            weight: Linear::F32 {
                rows: d,
                cols: d,
                weight: w_lin.clone(),
            },
            bias: Some(b_lin.clone()),
        };
        let bytes_lin_i8 = m_lin.to_bytes(true).expect("serialize linear i8");
        let arch_lin = Archive::from_bytes(&bytes_lin_i8).expect("parse linear archive");
        assert!(arch_lin.tensors.contains_key("cond_pos.weight"));
        assert!(arch_lin.tensors.contains_key("cond_pos.bias"));
        let m_lin_i8 = MorphLm::from_bytes(&bytes_lin_i8).expect("load linear i8");
        assert!(matches!(
            m_lin_i8.head.cond_pos,
            CondPos::Linear { bias: Some(_), .. }
        ));

        let mut ws_lin_f32 = Workspace::new(&cfg);
        let mut ws_lin_i8 = Workspace::new(&cfg);
        let mut ws_lin_sc = Workspace::new(&cfg);
        m_lin.forward_full(&roots, &pos, None, None, &mut ws_lin_f32, Backend::Scalar);
        let fp = ws_lin_f32.pred_pos[..6].to_vec();
        let fr = ws_lin_f32.pred_root[..6].to_vec();
        m_lin_i8.forward_full(
            &roots,
            &pos,
            Some(&fp),
            Some(&fr),
            &mut ws_lin_i8,
            Backend::Auto,
        );
        m_lin_i8.forward_full(
            &roots,
            &pos,
            Some(&fp),
            Some(&fr),
            &mut ws_lin_sc,
            Backend::Scalar,
        );
        assert!(
            cosine_sim(&ws_lin_i8.root_logits, &ws_lin_sc.root_logits) > 0.999999
                && max_abs_diff(&ws_lin_i8.root_logits, &ws_lin_sc.root_logits) < 1e-3,
            "linear cond_pos scalar vs auto max_diff={}",
            max_abs_diff(&ws_lin_i8.root_logits, &ws_lin_sc.root_logits)
        );
        assert!(cosine_sim(&ws_lin_f32.root_logits, &ws_lin_i8.root_logits) > 0.999);

        // 2) 2-layer SiLU MLP (`cond_pos.0.weight[/bias]`, `cond_pos.2.weight[/bias]`)
        let w1 = rand_vec(d * d);
        let b1 = rand_vec(d);
        let w2 = rand_vec(d * d);
        let b2 = rand_vec(d);
        for with_bias in [false, true] {
            let mut m_mlp = MorphLm::synthetic(cfg.clone(), 0x88, Precision::F32);
            m_mlp.head.cond_pos = CondPos::Mlp2 {
                w1: Linear::F32 {
                    rows: d,
                    cols: d,
                    weight: w1.clone(),
                },
                b1: with_bias.then(|| b1.clone()),
                w2: Linear::F32 {
                    rows: d,
                    cols: d,
                    weight: w2.clone(),
                },
                b2: with_bias.then(|| b2.clone()),
            };
            let bytes_mlp_i8 = m_mlp.to_bytes(true).expect("serialize mlp i8");
            let arch_mlp = Archive::from_bytes(&bytes_mlp_i8).expect("parse mlp archive");
            assert!(arch_mlp.tensors.contains_key("cond_pos.0.weight"));
            assert!(arch_mlp.tensors.contains_key("cond_pos.2.weight"));
            assert_eq!(arch_mlp.tensors.contains_key("cond_pos.0.bias"), with_bias);
            assert_eq!(arch_mlp.tensors.contains_key("cond_pos.2.bias"), with_bias);
            assert_eq!(arch_mlp.to_bytes().expect("re-serialize mlp"), bytes_mlp_i8);

            let m_mlp_i8 = MorphLm::from_bytes(&bytes_mlp_i8).expect("load mlp i8");
            assert!(matches!(m_mlp_i8.head.cond_pos, CondPos::Mlp2 { .. }));

            let mut ws_f32 = Workspace::new(&cfg);
            let mut ws_i8 = Workspace::new(&cfg);
            let mut ws_sc = Workspace::new(&cfg);
            m_mlp.forward_full(&roots, &pos, None, None, &mut ws_f32, Backend::Scalar);
            let fp = ws_f32.pred_pos[..6].to_vec();
            let fr = ws_f32.pred_root[..6].to_vec();
            m_mlp_i8.forward_full(
                &roots,
                &pos,
                Some(&fp),
                Some(&fr),
                &mut ws_i8,
                Backend::Auto,
            );
            m_mlp_i8.forward_full(
                &roots,
                &pos,
                Some(&fp),
                Some(&fr),
                &mut ws_sc,
                Backend::Scalar,
            );
            assert!(
                cosine_sim(&ws_i8.root_logits, &ws_sc.root_logits) > 0.999999
                    && max_abs_diff(&ws_i8.root_logits, &ws_sc.root_logits) < 1e-3,
                "mlp cond_pos scalar vs auto max_diff={}",
                max_abs_diff(&ws_i8.root_logits, &ws_sc.root_logits)
            );
            assert!(cosine_sim(&ws_f32.root_logits, &ws_i8.root_logits) > 0.999);

            // Confirm `head.cond_pos.0.weight` prefix auto-detection works too.
            let mut prefixed = arch_mlp.clone();
            for suffix in ["0.weight", "0.bias", "2.weight", "2.bias"] {
                let old = format!("cond_pos.{suffix}");
                if let Some(rec) = prefixed.tensors.remove(&old) {
                    prefixed.tensors.insert(format!("head.{old}"), rec);
                }
            }
            let loaded_prefixed =
                MorphLm::from_archive(&prefixed, Precision::I8).expect("load prefixed mlp");
            let mut ws_pref = Workspace::new(&cfg);
            loaded_prefixed.forward_full(
                &roots,
                &pos,
                Some(&fp),
                Some(&fr),
                &mut ws_pref,
                Backend::Auto,
            );
            assert_eq!(ws_pref.root_logits, ws_i8.root_logits);
        }
    }

    #[test]
    fn full_4l_c43_presets_i8_vs_f32_parity() {
        for (name, cfg) in [
            ("c43_compact", ModelConfig::c43_compact()),
            ("c43_default", ModelConfig::c43_default()),
            ("c43_gated_diff", ModelConfig::c43_gated_diff()),
        ] {
            let m_f32 = MorphLm::synthetic(cfg.clone(), 0x1234_5678, Precision::F32);
            let bytes_i8 = m_f32.to_bytes(true).expect("serialize i8");
            let m_i8 = MorphLm::from_bytes(&bytes_i8).expect("load i8");

            let roots: Vec<usize> = (0..16).map(|i| (i * 193 + 5) % cfg.n_roots).collect();
            let pos: Vec<usize> = (0..16).map(|i| (i * 5 + 1) % cfg.n_pos).collect();

            let mut ws_f32 = Workspace::new(&cfg);
            let mut ws_i8_scalar = Workspace::new(&cfg);
            let mut ws_i8_auto = Workspace::new(&cfg);

            m_f32.forward_full(&roots, &pos, None, None, &mut ws_f32, Backend::Scalar);
            let fp = ws_f32.pred_pos[..16].to_vec();
            let fr = ws_f32.pred_root[..16].to_vec();

            m_i8.forward_full(
                &roots,
                &pos,
                Some(&fp),
                Some(&fr),
                &mut ws_i8_scalar,
                Backend::Scalar,
            );
            m_i8.forward_full(
                &roots,
                &pos,
                Some(&fp),
                Some(&fr),
                &mut ws_i8_auto,
                Backend::Auto,
            );

            let n_h = 16 * cfg.d_model;
            let cos_h = cosine_sim(&ws_f32.x[..n_h], &ws_i8_auto.x[..n_h]);
            let diff_h = max_abs_diff(&ws_f32.x[..n_h], &ws_i8_auto.x[..n_h]);
            assert!(
                cos_h >= 0.999,
                "{name}: h_final cosine {cos_h} < 0.999 (max_diff={diff_h})"
            );
            let cos_sa = cosine_sim(&ws_i8_scalar.x[..n_h], &ws_i8_auto.x[..n_h]);
            let diff_sa = max_abs_diff(&ws_i8_scalar.x[..n_h], &ws_i8_auto.x[..n_h]);
            assert!(
                cos_sa >= 0.999999 && diff_sa < 1e-2,
                "{name}: scalar vs auto h_final mismatch (cos={cos_sa}, max_diff={diff_sa})"
            );

            let n_pos = 16 * cfg.n_pos;
            let cos_p = cosine_sim(&ws_f32.pos_logits[..n_pos], &ws_i8_auto.pos_logits[..n_pos]);
            assert!(cos_p >= 0.999, "{name}: pos_logits cosine {cos_p} < 0.999");

            let n_root = 16 * cfg.n_roots;
            let cos_r = cosine_sim(
                &ws_f32.root_logits[..n_root],
                &ws_i8_auto.root_logits[..n_root],
            );
            assert!(cos_r >= 0.999, "{name}: root_logits cosine {cos_r} < 0.999");

            let n_ex = 16 * cfg.n_excl_logits;
            let cos_e = cosine_sim(&ws_f32.excl_logits[..n_ex], &ws_i8_auto.excl_logits[..n_ex]);
            assert!(cos_e >= 0.999, "{name}: excl_logits cosine {cos_e} < 0.999");

            let n_rep = 16 * cfg.n_rep;
            let cos_rep = cosine_sim(&ws_f32.rep_logits[..n_rep], &ws_i8_auto.rep_logits[..n_rep]);
            assert!(
                cos_rep >= 0.999,
                "{name}: rep_logits cosine {cos_rep} < 0.999"
            );
        }
    }

    #[test]
    fn forward_readings_mixture_affixes_and_mask_override() {
        let cfg = ModelConfig {
            d_model: 64,
            n_layers: 2,
            n_heads: 4,
            d_ff: 128,
            max_seq_len: 16,
            n_roots: 32,
            n_pos: 8,
            n_root_pos: 8,
            n_morph: 16,
            n_slot: 8,
            n_ord: 17,
            n_excl_logits: 12,
            n_rep: 6,
            ..ModelConfig::c43_default()
        };
        let m_f32 = MorphLm::synthetic(cfg.clone(), 0x55aa_1234, Precision::F32);
        let bytes_i8 = m_f32.to_bytes(true).expect("serialize i8");
        let m_i8 = MorphLm::from_bytes(&bytes_i8).expect("load i8");

        let aff_a = [(3, 2, 1), (0, 0, 0), (7, 4, 9)]; // padding entry m==0 ignored
        let aff_b = [(5, 1, 10)];
        let tok0 = [
            ReadingInput {
                root_id: 6,
                pos_id: 2,
                root_pos_id: 3,
                affixes: &aff_a,
                weight: 0.7,
            },
            ReadingInput {
                root_id: 9,
                pos_id: 4,
                root_pos_id: 4,
                affixes: &aff_b,
                weight: 0.3,
            },
        ];
        let tok1: [ReadingInput<'_>; 0] = [];
        let tok2 = [ReadingInput {
            root_id: 12,
            pos_id: 5,
            root_pos_id: 5,
            affixes: &[],
            weight: 1.0,
        }];
        let tok3 = [ReadingInput {
            root_id: 20,
            pos_id: 1,
            root_pos_id: 2,
            affixes: &aff_b,
            weight: 1.0,
        }];
        let seq: [&[ReadingInput<'_>]; 4] = [&tok0, &tok1, &tok2, &tok3];
        let masked = [false, true, false, false];

        let mut ws_f32 = Workspace::new(&cfg);
        let mut ws_i8_s = Workspace::new(&cfg);
        let mut ws_i8_a = Workspace::new(&cfg);
        m_f32.forward_readings_full(&seq, &masked, None, None, &mut ws_f32, Backend::Scalar);
        let fp = ws_f32.pred_pos[..4].to_vec();
        let fr = ws_f32.pred_root[..4].to_vec();
        m_i8.forward_readings_full(
            &seq,
            &masked,
            Some(&fp),
            Some(&fr),
            &mut ws_i8_s,
            Backend::Scalar,
        );
        m_i8.forward_readings_full(
            &seq,
            &masked,
            Some(&fp),
            Some(&fr),
            &mut ws_i8_a,
            Backend::Auto,
        );

        let n_h = 4 * cfg.d_model;
        let cos_sa = cosine_sim(&ws_i8_s.x[..n_h], &ws_i8_a.x[..n_h]);
        let diff_sa = max_abs_diff(&ws_i8_s.x[..n_h], &ws_i8_a.x[..n_h]);
        assert!(
            cos_sa >= 0.999999 && diff_sa < 1e-3,
            "forward_readings scalar vs auto mismatch (cos={cos_sa}, max_diff={diff_sa})"
        );
        assert!(cosine_sim(&ws_f32.x[..n_h], &ws_i8_a.x[..n_h]) >= 0.999);
        assert!(
            cosine_sim(
                &ws_f32.root_logits[..4 * cfg.n_roots],
                &ws_i8_a.root_logits[..4 * cfg.n_roots]
            ) >= 0.999
        );

        // Verify masked position ignores readings completely (replacing tok1 with garbage yields identical h).
        let tok1_alt = [ReadingInput {
            root_id: 31,
            pos_id: 7,
            root_pos_id: 7,
            affixes: &aff_a,
            weight: 1.0,
        }];
        let seq_alt: [&[ReadingInput<'_>]; 4] = [&tok0, &tok1_alt, &tok2, &tok3];
        let mut ws_alt = Workspace::new(&cfg);
        m_f32.forward_readings_full(&seq_alt, &masked, None, None, &mut ws_alt, Backend::Scalar);
        assert_eq!(&ws_f32.x[..n_h], &ws_alt.x[..n_h]);
    }

    #[test]
    fn masked_target_and_pos_root_head_match_full_head_bit_for_bit() {
        for precision in [Precision::F32, Precision::I8] {
            let mut cfg = ModelConfig::c43_compact();
            cfg.n_roots = 32;
            cfg.n_pos = 8;
            cfg.n_root_pos = 8;
            cfg.n_layers = 2;
            cfg.d_model = 64;
            cfg.n_heads = 2;
            cfg.d_ff = 128;
            cfg.n_morph = 16;
            cfg.n_slot = 6;
            cfg.n_ord = 6;
            cfg.max_seq_len = 8;
            let model = MorphLm::synthetic(cfg.clone(), 123, precision);
            let tok0 = [ReadingInput {
                root_id: 3,
                pos_id: 1,
                root_pos_id: 1,
                affixes: &[(4, 2, 1)],
                weight: 1.0,
            }];
            let tok1: [ReadingInput<'_>; 0] = [];
            let tok2 = [ReadingInput {
                root_id: 7,
                pos_id: 4,
                root_pos_id: 4,
                affixes: &[],
                weight: 1.0,
            }];
            let seq: [&[ReadingInput<'_>]; 3] = [&tok0, &tok1, &tok2];
            let masked = [false, true, false];
            let target = 1usize;

            let mut ws_ref = Workspace::new(&cfg);
            let mut ws_cached = Workspace::new(&cfg);
            let mut ws_pos_root = Workspace::new(&cfg);

            model.forward_readings(&seq, &masked, &mut ws_ref, Backend::Auto);
            let state =
                model.forward_masked_target(&seq, &masked, target, &mut ws_cached, Backend::Auto);
            let d = cfg.d_model;
            assert_eq!(state.hidden, ws_ref.x[target * d..(target + 1) * d]);

            for pos_id in [0, 2, 5, cfg.n_pos - 1] {
                model.forward_head_at(target, Some(pos_id), None, &mut ws_ref, Backend::Auto);
                assert_eq!(state.pos_logits, ws_ref.pos_logits[..cfg.n_pos]);

                model.forward_root_logits_from_hidden(
                    &state.hidden,
                    pos_id,
                    &mut ws_cached,
                    Backend::Auto,
                );
                assert_eq!(
                    &ws_cached.root_logits[..cfg.n_roots],
                    &ws_ref.root_logits[..cfg.n_roots]
                );

                model.forward_head_pos_root_at(
                    &state.hidden,
                    pos_id,
                    &mut ws_pos_root,
                    Backend::Auto,
                );
                assert_eq!(
                    &ws_pos_root.pos_logits[..cfg.n_pos],
                    &ws_ref.pos_logits[..cfg.n_pos]
                );
                assert_eq!(
                    &ws_pos_root.root_logits[..cfg.n_roots],
                    &ws_ref.root_logits[..cfg.n_roots]
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "tests_edge.rs"]
mod tests_edge;
#[cfg(test)]
#[path = "tests_simd.rs"]
mod tests_simd;
