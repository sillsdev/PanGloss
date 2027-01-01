//! Unit tests for SIMD non-GEMM ops, `quantize_row_i8`, edge-shape GEMM, and batched root logits.

use crate::format::ModelConfig;
use crate::gemm::{pad_stride_32, quantize_matrix_i8, quantize_row_i8, Backend, PackedI8Matrix};
use crate::model::{CondPos, Linear, MorphLm, Precision, Workspace};
use crate::ops_simd::{
    add_inplace_f32, axpy_f32, dot_f32, rms_norm_inplace, rms_norm_row, sigmoid_inplace,
    silu_inplace, softmax_inplace, sum_sq_f32, swiglu_row,
};

fn next_f32(seed: &mut u64) -> f32 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let u = ((*seed >> 40) as f32) / ((1u32 << 24) as f32);
    u * 2.0 - 1.0
}

fn quantize_row_i8_ref(src: &[f32], dst: &mut [i8]) -> f32 {
    let mut max_abs = 0.0f32;
    for &v in src {
        if !v.is_finite() {
            dst.fill(0);
            return 0.0;
        }
        let a = v.abs();
        if a > max_abs {
            max_abs = a;
        }
    }
    if !max_abs.is_finite() || max_abs < 1e-30 {
        dst.fill(0);
        return 0.0;
    }
    let scale = max_abs / 127.0;
    let inv = 127.0 / max_abs;
    for (d, &v) in dst[..src.len()].iter_mut().zip(src.iter()) {
        *d = (v * inv).round_ties_even().clamp(-127.0, 127.0) as i8;
    }
    if dst.len() > src.len() {
        dst[src.len()..].fill(0);
    }
    scale
}

const EDGE_LENS: &[usize] = &[
    0, 1, 2, 3, 4, 5, 7, 8, 9, 13, 15, 16, 17, 31, 32, 33, 63, 64, 65,
];

#[test]
fn quantize_row_i8_matches_naive_scalar_bit_exact() {
    let mut seed = 0xfeed_face_cafe_babe;
    for &n in EDGE_LENS {
        let src: Vec<f32> = (0..n).map(|_| next_f32(&mut seed) * 5.0).collect();
        let pad = n + 11;
        let mut got = vec![77i8; pad];
        let mut want = vec![77i8; pad];
        let s_got = quantize_row_i8(&src, &mut got);
        let s_want = quantize_row_i8_ref(&src, &mut want);
        assert_eq!(
            s_got.to_bits(),
            s_want.to_bits(),
            "scale mismatch for n={n}"
        );
        assert_eq!(got, want, "quantized mismatch for n={n}");
    }

    // Half-way ties-to-even with inv == 1.0 (max_abs == 127.0).
    let ties = [
        -127.0f32, -3.5, -2.5, -1.5, -0.5, -0.0, 0.0, 0.5, 1.5, 2.5, 3.5, 126.5, 127.0,
    ];
    let mut got = vec![5i8; ties.len() + 7];
    let mut want = vec![5i8; ties.len() + 7];
    assert_eq!(
        quantize_row_i8(&ties, &mut got).to_bits(),
        quantize_row_i8_ref(&ties, &mut want).to_bits()
    );
    assert_eq!(got, want);

    // Non-finite and subnormal cases flush to zero.
    for row in [
        vec![1.0, f32::NAN, -1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        vec![1.0, f32::INFINITY, -1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        vec![1.0, f32::NEG_INFINITY, -1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
        vec![1e-35, -5e-36, 0.0, -0.0, 1e-40, 0.0, 0.0, 0.0, 0.0],
    ] {
        let mut dst = vec![9i8; row.len() + 4];
        assert_eq!(quantize_row_i8(&row, &mut dst), 0.0);
        assert!(dst.iter().all(|&v| v == 0));
    }
}

#[test]
fn ops_simd_matches_scalar_across_edge_lengths() {
    let mut seed = 0x1357_9bdf_2468_ace0;
    for &n in EDGE_LENS {
        let a: Vec<f32> = (0..n).map(|_| next_f32(&mut seed) * 3.0).collect();
        let b: Vec<f32> = (0..n).map(|_| next_f32(&mut seed) * 3.0).collect();
        let w: Vec<f32> = (0..n).map(|_| next_f32(&mut seed) * 1.5 + 0.5).collect();

        // dot_f32 and sum_sq_f32
        let d_sc = dot_f32(&a, &b, Backend::Scalar);
        let d_au = dot_f32(&a, &b, Backend::Auto);
        let d_tol = 1e-5 * (d_sc.abs() + 1.0);
        assert!(
            (d_sc - d_au).abs() <= d_tol,
            "dot n={n}: scalar={d_sc} auto={d_au}"
        );

        let sq_sc = sum_sq_f32(&a, Backend::Scalar);
        let sq_au = sum_sq_f32(&a, Backend::Auto);
        let sq_tol = 1e-5 * (sq_sc.abs() + 1.0);
        assert!(
            (sq_sc - sq_au).abs() <= sq_tol,
            "sum_sq n={n}: scalar={sq_sc} auto={sq_au}"
        );

        // axpy_f32 and add_inplace_f32 are bit-exact (non-FMA, same per-lane order).
        let mut ax_sc = a.clone();
        let mut ax_au = a.clone();
        axpy_f32(&mut ax_sc, 0.37, &b, Backend::Scalar);
        axpy_f32(&mut ax_au, 0.37, &b, Backend::Auto);
        assert_eq!(ax_sc, ax_au, "axpy mismatch n={n}");

        let mut ad_sc = a.clone();
        let mut ad_au = a.clone();
        add_inplace_f32(&mut ad_sc, &b, Backend::Scalar);
        add_inplace_f32(&mut ad_au, &b, Backend::Auto);
        assert_eq!(ad_sc, ad_au, "add_inplace mismatch n={n}");

        if n > 0 {
            // rms_norm_row & rms_norm_inplace
            let mut rn_sc = vec![0.0f32; n];
            let mut rn_au = vec![0.0f32; n];
            rms_norm_row(&a, &w, 1e-5, &mut rn_sc, Backend::Scalar);
            rms_norm_row(&a, &w, 1e-5, &mut rn_au, Backend::Auto);
            for i in 0..n {
                assert!(
                    (rn_sc[i] - rn_au[i]).abs() <= 1e-5,
                    "rms_norm_row n={n} i={i}: {} vs {}",
                    rn_sc[i],
                    rn_au[i]
                );
            }
            let mut ri_sc = a.clone();
            let mut ri_au = a.clone();
            rms_norm_inplace(&mut ri_sc, &w, 1e-5, Backend::Scalar);
            rms_norm_inplace(&mut ri_au, &w, 1e-5, Backend::Auto);
            assert_eq!(ri_sc, rn_sc);
            for i in 0..n {
                assert!((ri_sc[i] - ri_au[i]).abs() <= 1e-5);
            }

            // softmax_inplace
            let mut sm_sc = a.clone();
            let mut sm_au = a.clone();
            softmax_inplace(&mut sm_sc, Backend::Scalar);
            softmax_inplace(&mut sm_au, Backend::Auto);
            let sum_au: f32 = sm_au.iter().sum();
            assert!((sum_au - 1.0).abs() <= 1e-5, "softmax sum n={n}: {sum_au}");
            for i in 0..n {
                assert!(
                    (sm_sc[i] - sm_au[i]).abs() <= 1e-6,
                    "softmax n={n} i={i}: {} vs {}",
                    sm_sc[i],
                    sm_au[i]
                );
            }
        }

        // sigmoid, silu, swiglu
        let mut sg_sc = a.clone();
        let mut sg_au = a.clone();
        sigmoid_inplace(&mut sg_sc, Backend::Scalar);
        sigmoid_inplace(&mut sg_au, Backend::Auto);
        for i in 0..n {
            assert!(
                (sg_sc[i] - sg_au[i]).abs() <= 1e-6,
                "sigmoid n={n} i={i}: {} vs {}",
                sg_sc[i],
                sg_au[i]
            );
        }

        let mut sl_sc = a.clone();
        let mut sl_au = a.clone();
        silu_inplace(&mut sl_sc, Backend::Scalar);
        silu_inplace(&mut sl_au, Backend::Auto);
        for i in 0..n {
            assert!(
                (sl_sc[i] - sl_au[i]).abs() <= 2e-6,
                "silu n={n} i={i}: {} vs {}",
                sl_sc[i],
                sl_au[i]
            );
        }

        let mut sw_sc = vec![0.0f32; n];
        let mut sw_au = vec![0.0f32; n];
        swiglu_row(&a, &b, &mut sw_sc, Backend::Scalar);
        swiglu_row(&a, &b, &mut sw_au, Backend::Auto);
        for i in 0..n {
            assert!(
                (sw_sc[i] - sw_au[i]).abs() <= 5e-6,
                "swiglu n={n} i={i}: {} vs {}",
                sw_sc[i],
                sw_au[i]
            );
        }
    }

    // Extremes + NaN propagation for exp-based activations.
    let extremes = vec![
        -120.0f32,
        -103.98,
        -103.0,
        -88.38,
        -88.0,
        -20.0,
        -0.0,
        0.0,
        20.0,
        88.0,
        88.376,
        89.0,
        120.0,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NAN,
    ];
    let mut sg_sc = extremes.clone();
    let mut sg_au = extremes.clone();
    sigmoid_inplace(&mut sg_sc, Backend::Scalar);
    sigmoid_inplace(&mut sg_au, Backend::Auto);
    for (i, (&s, &a)) in sg_sc.iter().zip(sg_au.iter()).enumerate() {
        if s.is_nan() {
            assert!(a.is_nan(), "sigmoid extreme[{i}] expected NaN, got {a}");
        } else {
            assert!((s - a).abs() <= 1e-6, "sigmoid extreme[{i}]: {s} vs {a}");
        }
    }

    // silu extremes (-inf, -1e30, 0.0, +88.0, +inf, NaN)
    let silu_ext = vec![
        f32::NEG_INFINITY,
        -1e30f32,
        -103.0,
        -88.0,
        -20.0,
        -0.0,
        0.0,
        20.0,
        88.0,
        89.0,
        f32::INFINITY,
        f32::NAN,
    ];
    let mut sl_ext_sc = silu_ext.clone();
    let mut sl_ext_au = silu_ext.clone();
    silu_inplace(&mut sl_ext_sc, Backend::Scalar);
    silu_inplace(&mut sl_ext_au, Backend::Auto);
    for (i, (&s, &a)) in sl_ext_sc.iter().zip(sl_ext_au.iter()).enumerate() {
        if s.is_nan() {
            assert!(a.is_nan(), "silu extreme[{i}] expected NaN, got {a}");
        } else if s.is_infinite() {
            assert_eq!(s, a, "silu extreme[{i}]: {s} vs {a}");
        } else {
            assert!(
                (s - a).abs() <= 2e-6 * (s.abs() + 1.0),
                "silu extreme[{i}]: {s} vs {a}"
            );
        }
    }

    // Softmax extremes (-inf, -1e30, 0.0, +88.0) and wide dynamic range (+/-500).
    let mut sm_ext_sc = vec![
        f32::NEG_INFINITY,
        -1e30f32,
        0.0,
        88.0,
        -50.0,
        87.5,
        88.0,
        0.0,
        -100.0,
    ];
    let mut sm_ext_au = sm_ext_sc.clone();
    softmax_inplace(&mut sm_ext_sc, Backend::Scalar);
    softmax_inplace(&mut sm_ext_au, Backend::Auto);
    for (i, (&s, &a)) in sm_ext_sc.iter().zip(sm_ext_au.iter()).enumerate() {
        assert!((s - a).abs() <= 1e-6, "softmax extreme[{i}]: {s} vs {a}");
    }

    // Softmax with wide dynamic range (scores shifted by +/-500).
    let mut sm_wide_sc = vec![
        -500.0f32, 495.0, 500.0, 499.0, 498.0, -200.0, 500.0, 497.0, 496.0,
    ];
    let mut sm_wide_au = sm_wide_sc.clone();
    softmax_inplace(&mut sm_wide_sc, Backend::Scalar);
    softmax_inplace(&mut sm_wide_au, Backend::Auto);
    for i in 0..sm_wide_sc.len() {
        assert!((sm_wide_sc[i] - sm_wide_au[i]).abs() <= 1e-6);
    }
}

#[test]
fn gemm_edge_shapes_match_scalar_bit_exact() {
    let mut seed = 0xdead_beef_1234_5678;
    for &(m, n, k) in &[
        (0usize, 5usize, 17usize),
        (1, 1, 1),
        (2, 3, 5),
        (3, 5, 13),
        (4, 7, 17),
        (5, 9, 31),
        (7, 11, 33),
        (9, 13, 65),
    ] {
        let w_f32: Vec<f32> = (0..n * k).map(|_| next_f32(&mut seed) * 0.5).collect();
        let x_f32: Vec<f32> = (0..m * k).map(|_| next_f32(&mut seed) * 1.5).collect();
        let bias: Vec<f32> = (0..n).map(|_| next_f32(&mut seed) * 0.1).collect();

        let w_q = PackedI8Matrix::from_f32(n, k, &w_f32);
        let stride = pad_stride_32(k);
        let mut x_q = vec![0i8; m * stride];
        let mut x_scales = vec![0.0f32; m];
        quantize_matrix_i8(&x_f32, m, k, stride, &mut x_q, &mut x_scales);

        for b in [None, Some(bias.as_slice())] {
            let mut out_sc = vec![0.0f32; m * n];
            let mut out_au = vec![0.0f32; m * n];
            w_q.matmul_i8(&x_q, &x_scales, stride, m, b, &mut out_sc, Backend::Scalar);
            w_q.matmul_i8(&x_q, &x_scales, stride, m, b, &mut out_au, Backend::Auto);
            assert_eq!(out_sc, out_au, "matmul mismatch ({m},{n},{k})");

            if m > 0 {
                let mut mv_sc = vec![0.0f32; n];
                let mut mv_au = vec![0.0f32; n];
                w_q.matvec_i8(&x_q[..stride], x_scales[0], b, &mut mv_sc, Backend::Scalar);
                w_q.matvec_i8(&x_q[..stride], x_scales[0], b, &mut mv_au, Backend::Auto);
                assert_eq!(mv_sc, mv_au, "matvec mismatch ({m},{n},{k})");
                assert_eq!(mv_sc, out_sc[..n]);
            }
        }
    }
}

#[test]
fn forward_root_logits_batch_matches_single_bit_exact() {
    let cfg = ModelConfig {
        d_model: 32,
        n_layers: 1,
        n_heads: 2,
        d_ff: 64,
        max_seq_len: 4,
        n_roots: 19,
        n_pos: 7,
        n_root_pos: 7,
        n_morph: 0,
        n_slot: 0,
        n_ord: 0,
        n_excl_logits: 5,
        n_rep: 3,
        ..ModelConfig::c43_compact()
    };
    let d = cfg.d_model;
    let nr = cfg.n_roots;

    for precision in [Precision::I8, Precision::F32] {
        for use_mlp in [false, true] {
            let mut model = MorphLm::synthetic(cfg.clone(), 0x9999, precision);
            if use_mlp {
                let mut seed = 0x4242u64;
                let mut make_lin = || {
                    let w: Vec<f32> = (0..d * d).map(|_| next_f32(&mut seed) * 0.2).collect();
                    match precision {
                        Precision::I8 => Linear::I8(PackedI8Matrix::from_f32(d, d, &w)),
                        Precision::F32 => Linear::F32 {
                            rows: d,
                            cols: d,
                            weight: w,
                        },
                    }
                };
                let w1 = make_lin();
                let w2 = make_lin();
                let b1 = (0..d).map(|_| next_f32(&mut seed) * 0.05).collect();
                model.head.cond_pos = CondPos::Mlp2 {
                    w1,
                    b1: Some(b1),
                    w2,
                    b2: None,
                };
            }

            let mut ws = Workspace::new(&cfg);
            model.forward_backbone(&[1, 3, 5], &[0, 2, 4], &mut ws, Backend::Scalar);
            let hidden = ws.x[d..2 * d].to_vec();
            let ws_x_before = ws.x.clone();
            ws.pos_logits.fill(0.1234);
            let pos_before = ws.pos_logits.clone();

            for backend in [Backend::Scalar, Backend::Auto] {
                for pos_ids in [
                    vec![],
                    vec![3],
                    vec![0, 5],
                    vec![6, 2, 1],
                    vec![0, 1, 2, 6],
                    vec![0, 1, 2, 3, 4, 5, 6, 2, 0], // > max_seq_len (4)
                ] {
                    let mut ref_out = vec![0.0f32; pos_ids.len() * nr];
                    for (t, &pid) in pos_ids.iter().enumerate() {
                        model.forward_root_logits_from_hidden(&hidden, pid, &mut ws, backend);
                        ref_out[t * nr..(t + 1) * nr].copy_from_slice(&ws.root_logits[..nr]);
                    }

                    if pos_ids.len() <= ws.max_len {
                        model.forward_root_logits_batch_from_hidden(
                            &hidden, &pos_ids, &mut ws, backend,
                        );
                        if !pos_ids.is_empty() {
                            assert_eq!(
                                &ws.root_logits[..pos_ids.len() * nr],
                                &ref_out[..],
                                "batch mismatch prec={precision:?} mlp={use_mlp} len={}",
                                pos_ids.len()
                            );
                        }
                    }

                    let mut into_out = vec![0.0f32; pos_ids.len() * nr];
                    model.forward_root_logits_batch_from_hidden_into(
                        &hidden,
                        &pos_ids,
                        &mut ws,
                        &mut into_out,
                        backend,
                    );
                    assert_eq!(
                        into_out,
                        ref_out,
                        "batch_into mismatch prec={precision:?} mlp={use_mlp} len={}",
                        pos_ids.len()
                    );
                    assert_eq!(ws.x, ws_x_before, "ws.x must stay intact");
                    assert_eq!(ws.pos_logits, pos_before, "ws.pos_logits must stay intact");
                }
            }
        }
    }
}
