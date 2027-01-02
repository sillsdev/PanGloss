//! Numerical gradient checks, ADR 0003 freeze/anchor invariants, and end-to-end `pg-train collapse`/`finetune` CLI tests.

use std::process::Command;

use pg_health::health::HealthReport;
use pg_morphlm::{Archive, Backend, MorphLm, Precision, ReadingInput, Workspace};
use pg_pack::{
    fingerprint_v2_hex, read_pack_with_limits, sign, signature, write_pack_v2, PackLimits,
    PackManifest, PackV2Sections, RequiredRuntimeFeatures, SignatureState, CONTAINER_VERSION,
    MANIFEST_SCHEMA_VERSION,
};
use pg_train::finetune::{
    build_morph_anchor_weights, build_root_anchor_weights, calibrate_unseen_root_bias, eval_loss,
    train_finetune, train_finetune_with_dev, validate_sequences, FinetuneConfig, FinetuneReport,
    LrSchedule, TargetSequence, TargetToken, TrainableTargetModel,
};
use pg_train::pgbase1::{
    collapse_pgbase1_to_target, export_pgmlm1_bytes, validate_pgbase1, CollapseConfig,
    CollapsedTargetModel, PgMlm1Dtype, PgMlm1ExportOptions, TargetInventory, TargetMorph,
    TargetPos, TargetSlot,
};
use pg_train::pgpack_embed::{read_pack_grammar_hash, Mlv1Vocab, PgPackEmbedError};
use serde_json::json;

const TINY_PGBASE1: &[u8] = include_bytes!("fixtures/tiny_base.pgbase1");

fn tiny_inventory() -> TargetInventory {
    TargetInventory {
        pos: vec![
            TargetPos::new("<PAD>"),
            TargetPos::new("<UNK>"),
            TargetPos::new("n"),
            TargetPos::new("v"),
        ],
        roots: vec![
            "<PAD>".to_owned(),
            "<UNK>".to_owned(),
            "seen_a".to_owned(),
            "seen_b".to_owned(),
            "unseen_c".to_owned(),
        ],
        morphs: vec![
            TargetMorph::with_feat_ids("<PAD>", vec![]),
            TargetMorph::with_feat_ids("<UNK>", vec![]),
            TargetMorph::with_feat_ids("m_pl", vec![2]),
            TargetMorph::with_feat_ids("m_pst", vec![3, 4]),
            TargetMorph::with_feat_ids("m_unseen", vec![2]),
        ],
        slots: vec![
            TargetSlot::new("<PAD>"),
            TargetSlot::with_uslot_id("S-SM|pre", 1),
            TargetSlot::with_uslot_id("S-NUM|suf", 5),
        ],
        excl_slices: vec![(0, 3)],
        excl_slot_morphs: vec![vec![2, 4]],
        rep_morphs: vec![3],
        ord_map: None,
    }
}

fn tiny_sem_vecs(sem_dim: usize) -> Vec<Option<Vec<f32>>> {
    let mut out = Vec::with_capacity(5);
    out.push(None);
    for r in 1..5 {
        let v: Vec<f32> = (0..sem_dim)
            .map(|k| (((r * 37 + k * 13) % 29) as f32 - 14.0) * 0.02)
            .collect();
        out.push(Some(v));
    }
    out
}

fn build_tiny_collapsed(qk_norm: bool) -> (CollapsedTargetModel, TargetInventory) {
    build_tiny_collapsed_layers(qk_norm, 1)
}

fn build_tiny_collapsed_layers(
    qk_norm: bool,
    n_layers: usize,
) -> (CollapsedTargetModel, TargetInventory) {
    let mut arch = validate_pgbase1(TINY_PGBASE1).expect("fixture validates");
    // Shrink dims so central finite-difference checks run in milliseconds.
    let d = 8usize;
    let d_ff = 12usize;
    let nh = 2usize;
    let hd = d / nh;
    let sd = arch.config.sem_dim;
    arch.config.d_model = d;
    arch.config.d_ff = d_ff;
    arch.config.n_heads = nh;
    arch.config.n_layers = n_layers;
    arch.config.qk_norm = qk_norm;
    if qk_norm {
        arch.flags |= pg_train::pgbase1::FLAG_QK_NORM;
    } else {
        arch.flags &= !pg_train::pgbase1::FLAG_QK_NORM;
    }

    let state = std::cell::Cell::new(0x1234_5678_9abc_def0u64);
    let rvec_base = |n: usize, base: f32, scale: f32| -> Vec<f32> {
        (0..n)
            .map(|_| {
                let s = state
                    .get()
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                state.set(s);
                let u = ((s >> 40) as f32) / ((1u32 << 24) as f32);
                base + (u * 2.0 - 1.0) * scale
            })
            .collect()
    };
    let rvec = |n: usize, scale: f32| -> Vec<f32> { rvec_base(n, 0.0, scale) };

    let set2 = |arch: &mut pg_train::pgbase1::PgBaseArchive,
                name: &str,
                rows: usize,
                cols: usize,
                data: Vec<f32>| {
        let t = arch.tensors.get_mut(name).unwrap();
        t.rows = rows;
        t.cols = cols;
        t.data = data;
    };
    let set1 = |arch: &mut pg_train::pgbase1::PgBaseArchive, name: &str, data: Vec<f32>| {
        let t = arch.tensors.get_mut(name).unwrap();
        t.rows = data.len();
        t.cols = 1;
        t.data = data;
    };

    let n_upos = arch.config.n_upos;
    let n_ufeat = arch.config.n_ufeat;
    let n_uslot = arch.config.n_uslot;
    let n_uord = arch.config.n_uord;
    set2(&mut arch, "emb.w_sem_out", d, sd, rvec(d * sd, 0.2));
    set2(&mut arch, "emb.upos", n_upos, d, rvec(n_upos * d, 0.25));
    set2(
        &mut arch,
        "emb.root_upos",
        n_upos,
        d,
        rvec(n_upos * d, 0.25),
    );
    set2(&mut arch, "emb.ufeat", n_ufeat, d, rvec(n_ufeat * d, 0.25));
    set2(&mut arch, "emb.uslot", n_uslot, d, rvec(n_uslot * d, 0.25));
    set2(&mut arch, "emb.uord", n_uord, d, rvec(n_uord * d, 0.25));
    set1(&mut arch, "emb.mask", rvec(d, 0.25));
    set1(&mut arch, "emb.norm", rvec_base(d, 0.9, 0.15));
    if !qk_norm {
        arch.tensors.remove("layer.0.q_norm");
        arch.tensors.remove("layer.0.k_norm");
    }
    for li in 0..n_layers {
        let p = format!("layer.{li}");
        if li > 0 {
            let mut ins = |name: String, ndim: u8, rows: usize, cols: usize| {
                arch.tensors.insert(
                    name.clone(),
                    pg_train::pgbase1::PgBaseTensor {
                        name,
                        dtype: pg_train::pgbase1::PgBaseDtype::F32,
                        ndim,
                        rows,
                        cols,
                        data: vec![0.0; rows * cols],
                    },
                );
            };
            ins(format!("{p}.norm1"), 1, d, 1);
            ins(format!("{p}.qkv"), 2, 3 * d, d);
            if qk_norm {
                ins(format!("{p}.q_norm"), 1, hd, 1);
                ins(format!("{p}.k_norm"), 1, hd, 1);
            }
            ins(format!("{p}.o_proj"), 2, d, d);
            ins(format!("{p}.norm2"), 1, d, 1);
            ins(format!("{p}.w_gate_up"), 2, 2 * d_ff, d);
            ins(format!("{p}.w_down"), 2, d, d_ff);
        }
        set1(&mut arch, &format!("{p}.norm1"), rvec_base(d, 0.9, 0.15));
        set2(
            &mut arch,
            &format!("{p}.qkv"),
            3 * d,
            d,
            rvec(3 * d * d, 0.25),
        );
        if qk_norm {
            set1(&mut arch, &format!("{p}.q_norm"), rvec_base(hd, 0.9, 0.15));
            set1(&mut arch, &format!("{p}.k_norm"), rvec_base(hd, 0.9, 0.15));
        }
        set2(&mut arch, &format!("{p}.o_proj"), d, d, rvec(d * d, 0.25));
        set1(&mut arch, &format!("{p}.norm2"), rvec_base(d, 0.9, 0.15));
        set2(
            &mut arch,
            &format!("{p}.w_gate_up"),
            2 * d_ff,
            d,
            rvec(2 * d_ff * d, 0.25),
        );
        set2(
            &mut arch,
            &format!("{p}.w_down"),
            d,
            d_ff,
            rvec(d * d_ff, 0.25),
        );
    }
    set1(&mut arch, "final_norm", rvec_base(d, 0.9, 0.15));
    set2(&mut arch, "head.root_proj_w", d, d, rvec(d * d, 0.25));
    set2(&mut arch, "head.upos_w", n_upos, d, rvec(n_upos * d, 0.25));
    set1(&mut arch, "head.upos_b", rvec(n_upos, 0.1));
    set2(
        &mut arch,
        "head.ufeat_w",
        n_ufeat,
        d,
        rvec(n_ufeat * d, 0.25),
    );
    set1(&mut arch, "head.ufeat_b", rvec(n_ufeat, 0.1));

    let inv = tiny_inventory();
    let sem_vecs = tiny_sem_vecs(sd);
    let cfg = CollapseConfig {
        max_seq_len: 8,
        seed: 7,
        min_ufeat_count: 100,
        leipzig_seed: true,
        use_ufeat_counts: false,
        ..CollapseConfig::default()
    };
    let collapsed = collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg).expect("collapse ok");
    (collapsed, inv)
}

fn sample_sequences() -> Vec<TargetSequence> {
    vec![
        TargetSequence {
            tokens: vec![
                TargetToken {
                    root_id: 2,
                    pos_id: 2,
                    root_pos_id: 2,
                    affixes: vec![(2, 2, 9), (3, 1, 1)],
                    excl_targets: vec![1],
                    rep_targets: vec![0],
                    masked: false,
                },
                TargetToken {
                    root_id: 3,
                    pos_id: 3,
                    root_pos_id: 3,
                    affixes: vec![(3, 1, 1)],
                    excl_targets: vec![0],
                    rep_targets: vec![0],
                    masked: true,
                },
                TargetToken {
                    root_id: 2,
                    pos_id: 2,
                    root_pos_id: 2,
                    affixes: vec![(2, 2, 9)],
                    excl_targets: vec![1],
                    rep_targets: vec![],
                    masked: true,
                },
            ],
        },
        TargetSequence {
            tokens: vec![
                TargetToken {
                    root_id: 3,
                    pos_id: 3,
                    root_pos_id: 3,
                    affixes: vec![(3, 1, 1)],
                    excl_targets: vec![0],
                    rep_targets: vec![0],
                    masked: false,
                },
                TargetToken {
                    root_id: 2,
                    pos_id: 2,
                    root_pos_id: 2,
                    affixes: vec![(2, 2, 9)],
                    excl_targets: vec![1],
                    rep_targets: vec![],
                    masked: true,
                },
            ],
        },
    ]
}

type ParamGetter = fn(&mut TrainableTargetModel) -> (&mut [f32], &[f32]);

#[allow(clippy::too_many_arguments)]
fn check_param_slice_fd(
    model: &mut TrainableTargetModel,
    batch: &[&TargetSequence],
    cfg: &FinetuneConfig,
    root_w: &[f32],
    morph_w: &[f32],
    name: &str,
    indices: &[usize],
    get_mut: ParamGetter,
) {
    let eps = 2e-3f32;
    let max_abs_grad = {
        let (_, g) = get_mut(model);
        g.iter().map(|v| v.abs()).fold(0.0f32, f32::max)
    };
    assert!(
        max_abs_grad > 1e-6,
        "block {name} had zero/near-zero analytic gradient (max_abs={max_abs_grad})"
    );
    let mut max_err = 0.0f32;
    let mut max_rel = 0.0f32;
    for &idx in indices {
        let orig = {
            let (p, _) = get_mut(model);
            p[idx]
        };
        let analytic = {
            let (_, g) = get_mut(model);
            g[idx]
        };
        {
            let (p, _) = get_mut(model);
            p[idx] = orig + eps;
        }
        let lp = model.eval_loss(batch, cfg, root_w, morph_w).unwrap();
        {
            let (p, _) = get_mut(model);
            p[idx] = orig - eps;
        }
        let lm = model.eval_loss(batch, cfg, root_w, morph_w).unwrap();
        {
            let (p, _) = get_mut(model);
            p[idx] = orig;
        }
        let fd = (lp - lm) / (2.0 * eps);
        let err = (analytic - fd).abs();
        let denom = analytic.abs().max(fd.abs()).max(1e-3);
        let rel = err / denom;
        max_err = max_err.max(err);
        if err > 5e-4 {
            max_rel = max_rel.max(rel);
        }
        assert!(
            err < 1e-3 || rel < 2e-2,
            "grad mismatch in {name}[{idx}]: analytic={analytic:.6} fd={fd:.6} abs={err:.6} rel={rel:.6}"
        );
    }
    let _ = (max_err, max_rel);
}

#[test]
fn finite_difference_gradient_check_covers_every_parameter_block() {
    for (qk_norm, n_layers) in [(true, 2), (false, 1)] {
        let (collapsed, inv) = build_tiny_collapsed_layers(qk_norm, n_layers);
        let mut model = TrainableTargetModel::from_collapsed(&collapsed, inv.excl_slices).unwrap();
        // Make cond_pos_w2, cond_aff_w2, and emb_root/morph drift non-zero so every block receives live gradients!
        for (i, v) in model.params.cond_pos_w2.iter_mut().enumerate() {
            *v = (((i * 7 + 3) % 11) as f32 - 5.0) * 0.04;
        }
        for (i, v) in model.params.head_cond_aff_w2.iter_mut().enumerate() {
            *v = (((i * 5 + 1) % 13) as f32 - 6.0) * 0.04;
        }
        for (i, v) in model.params.emb_root.iter_mut().enumerate() {
            *v += (((i * 3) % 7) as f32 - 3.0) * 0.03;
        }
        for (i, v) in model.params.emb_morph.iter_mut().enumerate() {
            *v += (((i * 11) % 9) as f32 - 4.0) * 0.03;
        }

        let seqs = sample_sequences();
        let batch: Vec<&TargetSequence> = seqs.iter().collect();
        let cfg = FinetuneConfig {
            root_anchor_lambda: 0.4,
            morph_anchor_weight: 0.3,
            ..FinetuneConfig::default()
        };
        let root_w = build_root_anchor_weights(&[0, 0, 2, 1, 0], 0.4, 5.0, 2).unwrap();
        let morph_w = build_morph_anchor_weights(&[0, 0, 2, 1, 0], 0.3, None, 2).unwrap();

        model
            .forward_backward_batch(&batch, &cfg, &root_w, &morph_w, true)
            .unwrap();

        let pick = |len: usize| -> Vec<usize> {
            let mut out = vec![0usize];
            if len > 2 {
                out.push(len / 3);
                out.push((2 * len) / 3);
                out.push(len - 1);
            }
            if len > 19 {
                out.push(17);
            }
            out.sort_unstable();
            out.dedup();
            out
        };

        let checks: Vec<(&str, Vec<usize>, ParamGetter)> = vec![
            ("emb_root", vec![16, 17, 24, 29, 32], |m| {
                (&mut m.params.emb_root, &m.grads.emb_root)
            }),
            ("emb_pos", vec![16, 19, 24, 30], |m| {
                (&mut m.params.emb_pos, &m.grads.emb_pos)
            }),
            ("emb_root_pos", vec![16, 20, 25, 31], |m| {
                (&mut m.params.emb_root_pos, &m.grads.emb_root_pos)
            }),
            ("emb_morph", vec![16, 21, 24, 27], |m| {
                (&mut m.params.emb_morph, &m.grads.emb_morph)
            }),
            ("emb_slot", vec![8, 12, 16, 22], |m| {
                (&mut m.params.emb_slot, &m.grads.emb_slot)
            }),
            ("emb_ord", vec![8, 15, 72, 79], |m| {
                (&mut m.params.emb_ord, &m.grads.emb_ord)
            }),
            ("emb_mask", pick(model.params.emb_mask.len()), |m| {
                (&mut m.params.emb_mask, &m.grads.emb_mask)
            }),
            ("emb_norm", pick(model.params.emb_norm.len()), |m| {
                (&mut m.params.emb_norm, &m.grads.emb_norm)
            }),
            (
                "layer0.norm1",
                pick(model.params.layers[0].norm1.len()),
                |m| (&mut m.params.layers[0].norm1, &m.grads.layers[0].norm1),
            ),
            ("layer0.qkv", pick(model.params.layers[0].qkv.len()), |m| {
                (&mut m.params.layers[0].qkv, &m.grads.layers[0].qkv)
            }),
            (
                "layer0.o_proj",
                pick(model.params.layers[0].o_proj.len()),
                |m| (&mut m.params.layers[0].o_proj, &m.grads.layers[0].o_proj),
            ),
            (
                "layer0.norm2",
                pick(model.params.layers[0].norm2.len()),
                |m| (&mut m.params.layers[0].norm2, &m.grads.layers[0].norm2),
            ),
            (
                "layer0.w_gate_up",
                pick(model.params.layers[0].w_gate_up.len()),
                |m| {
                    (
                        &mut m.params.layers[0].w_gate_up,
                        &m.grads.layers[0].w_gate_up,
                    )
                },
            ),
            (
                "layer0.w_down",
                pick(model.params.layers[0].w_down.len()),
                |m| (&mut m.params.layers[0].w_down, &m.grads.layers[0].w_down),
            ),
            ("final_norm", pick(model.params.final_norm.len()), |m| {
                (&mut m.params.final_norm, &m.grads.final_norm)
            }),
            ("head_pos_w", pick(model.params.head_pos_w.len()), |m| {
                (&mut m.params.head_pos_w, &m.grads.head_pos_w)
            }),
            ("head_pos_b", pick(model.params.head_pos_b.len()), |m| {
                (&mut m.params.head_pos_b, &m.grads.head_pos_b)
            }),
            ("cond_pos_w1", pick(model.params.cond_pos_w1.len()), |m| {
                (&mut m.params.cond_pos_w1, &m.grads.cond_pos_w1)
            }),
            ("cond_pos_w2", pick(model.params.cond_pos_w2.len()), |m| {
                (&mut m.params.cond_pos_w2, &m.grads.cond_pos_w2)
            }),
            (
                "head_root_proj_w",
                pick(model.params.head_root_proj_w.len()),
                |m| (&mut m.params.head_root_proj_w, &m.grads.head_root_proj_w),
            ),
            ("head_root_b", pick(model.params.head_root_b.len()), |m| {
                (&mut m.params.head_root_b, &m.grads.head_root_b)
            }),
            (
                "head_cond_aff_w1",
                pick(model.params.head_cond_aff_w1.len()),
                |m| (&mut m.params.head_cond_aff_w1, &m.grads.head_cond_aff_w1),
            ),
            (
                "head_cond_aff_w2",
                pick(model.params.head_cond_aff_w2.len()),
                |m| (&mut m.params.head_cond_aff_w2, &m.grads.head_cond_aff_w2),
            ),
            ("head_excl_w", pick(model.params.head_excl_w.len()), |m| {
                (&mut m.params.head_excl_w, &m.grads.head_excl_w)
            }),
            ("head_excl_b", pick(model.params.head_excl_b.len()), |m| {
                (&mut m.params.head_excl_b, &m.grads.head_excl_b)
            }),
            ("head_rep_w", pick(model.params.head_rep_w.len()), |m| {
                (&mut m.params.head_rep_w, &m.grads.head_rep_w)
            }),
            ("head_rep_b", pick(model.params.head_rep_b.len()), |m| {
                (&mut m.params.head_rep_b, &m.grads.head_rep_b)
            }),
        ];
        for (name, idxs, getter) in checks {
            check_param_slice_fd(
                &mut model, &batch, &cfg, &root_w, &morph_w, name, &idxs, getter,
            );
        }
        if qk_norm {
            let qlen = model.params.layers[0].q_norm.as_ref().unwrap().len();
            check_param_slice_fd(
                &mut model,
                &batch,
                &cfg,
                &root_w,
                &morph_w,
                "layer0.q_norm",
                &pick(qlen),
                |m| {
                    (
                        m.params.layers[0].q_norm.as_mut().unwrap(),
                        m.grads.layers[0].q_norm.as_ref().unwrap(),
                    )
                },
            );
            check_param_slice_fd(
                &mut model,
                &batch,
                &cfg,
                &root_w,
                &morph_w,
                "layer0.k_norm",
                &pick(qlen),
                |m| {
                    (
                        m.params.layers[0].k_norm.as_mut().unwrap(),
                        m.grads.layers[0].k_norm.as_ref().unwrap(),
                    )
                },
            );
        }
        if n_layers == 2 {
            let l1_qkv = pick(model.params.layers[1].qkv.len());
            let l1_wd = pick(model.params.layers[1].w_down.len());
            let l1_qn = pick(model.params.layers[1].q_norm.as_ref().unwrap().len());
            check_param_slice_fd(
                &mut model,
                &batch,
                &cfg,
                &root_w,
                &morph_w,
                "layer1.qkv",
                &l1_qkv,
                |m| (&mut m.params.layers[1].qkv, &m.grads.layers[1].qkv),
            );
            check_param_slice_fd(
                &mut model,
                &batch,
                &cfg,
                &root_w,
                &morph_w,
                "layer1.w_down",
                &l1_wd,
                |m| (&mut m.params.layers[1].w_down, &m.grads.layers[1].w_down),
            );
            check_param_slice_fd(
                &mut model,
                &batch,
                &cfg,
                &root_w,
                &morph_w,
                "layer1.q_norm",
                &l1_qn,
                |m| {
                    (
                        m.params.layers[1].q_norm.as_mut().unwrap(),
                        m.grads.layers[1].q_norm.as_ref().unwrap(),
                    )
                },
            );
        }
    }
}

#[test]
fn adr0003_anchor_weights_zero_count_freeze_and_loss_drop() {
    // Exact formula verification.
    let rw = build_root_anchor_weights(&[5, 5, 0, 5, 10], 0.5, 5.0, 2).unwrap();
    assert_eq!(rw[0], 0.0);
    assert_eq!(rw[1], 0.0);
    assert_eq!(rw[2], 0.0);
    assert!((rw[3] - 0.25).abs() < 1e-6);
    assert!((rw[4] - (0.5 / 3.0)).abs() < 1e-6);

    let mw = build_morph_anchor_weights(
        &[3, 3, 0, 3, 3],
        0.4,
        Some(&[true, true, true, true, false]),
        2,
    )
    .unwrap();
    assert_eq!(mw[0], 0.0);
    assert_eq!(mw[1], 0.0);
    assert_eq!(mw[2], 0.0);
    assert!((mw[3] - 0.1).abs() < 1e-6);
    assert_eq!(mw[4], 0.0); // unmapped morph left unanchored per ADR 0003

    let (collapsed, inv) = build_tiny_collapsed(true);
    let seqs = sample_sequences();
    let cfg = FinetuneConfig {
        epochs: 20,
        batch_size: 2,
        lr: 0.02,
        schedule: LrSchedule::Constant,
        seed: 11,
        freeze_unseen: true,
        calibrate_unseen_bias: true,
        root_anchor_lambda: 0.05,
        root_anchor_tau: 5.0,
        morph_anchor_weight: 0.05,
        n_special_roots: 2,
        n_special_morphs: 2,
        ..FinetuneConfig::default()
    };
    let (adapted, res) =
        train_finetune(&collapsed, inv.excl_slices.clone(), &seqs, None, &cfg).unwrap();
    let (adapted_dup, res_dup) =
        train_finetune(&collapsed, inv.excl_slices, &seqs, None, &cfg).unwrap();

    // Determinism.
    assert_eq!(res.final_loss.to_bits(), res_dup.final_loss.to_bits());
    assert_eq!(
        adapted.tensors["emb.root"].data,
        adapted_dup.tensors["emb.root"].data
    );

    // Loss decreases substantially on synthetic corpus.
    assert!(
        res.final_loss < res.initial_loss * 0.5,
        "expected strong loss drop: initial={} final={}",
        res.initial_loss,
        res.final_loss
    );

    // Zero-count roots (0, 1, 4) and zero-count morphs (0, 1, 4) stay bit-exact!
    let d = collapsed.config.d_model;
    for r in [0usize, 1, 4] {
        let before = &collapsed.tensors["emb.root"].data[r * d..(r + 1) * d];
        let after = &adapted.tensors["emb.root"].data[r * d..(r + 1) * d];
        assert!(
            before
                .iter()
                .zip(after.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "frozen root {r} drifted"
        );
    }
    for m in [0usize, 1, 4] {
        let before = &collapsed.tensors["emb.morph"].data[m * d..(m + 1) * d];
        let after = &adapted.tensors["emb.morph"].data[m * d..(m + 1) * d];
        assert!(
            before
                .iter()
                .zip(after.iter())
                .all(|(a, b)| a.to_bits() == b.to_bits()),
            "frozen morph {m} drifted"
        );
    }

    // Seen root (2) updated and unseen root_bias[4] calibrated to median(seen=[2,3]).
    assert_ne!(
        &collapsed.tensors["emb.root"].data[2 * d..3 * d],
        &adapted.tensors["emb.root"].data[2 * d..3 * d]
    );
    let rb = &adapted.tensors["head.root_b"].data;
    let expected_med = 0.5 * (rb[2] + rb[3]);
    assert!((rb[4] - expected_med).abs() < 1e-6);
    assert!((res.unseen_root_bias - expected_med).abs() < 1e-6);
    assert_eq!(res.frozen_roots, 3);
    assert_eq!(res.frozen_morphs, 3);
}

fn log_softmax_at(logits: &[f32], target: usize) -> f32 {
    let max_v = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum: f32 = logits.iter().map(|&v| (v - max_v).exp()).sum();
    (logits[target] - max_v) - sum.ln()
}

#[test]
fn end_to_end_collapse_finetune_export_improves_pg_morphlm_target_logprob() {
    let (collapsed, inv) = build_tiny_collapsed(true);
    let seqs = sample_sequences();
    let cfg = FinetuneConfig {
        epochs: 25,
        batch_size: 2,
        lr: 0.02,
        seed: 3,
        freeze_unseen: true,
        calibrate_unseen_bias: true,
        root_anchor_lambda: 0.01,
        morph_anchor_weight: 0.01,
        n_special_roots: 2,
        n_special_morphs: 2,
        ..FinetuneConfig::default()
    };
    let (adapted, res) = train_finetune(&collapsed, inv.excl_slices, &seqs, None, &cfg).unwrap();
    assert!(res.final_loss < res.initial_loss);

    let g = [0x33u8; 32];
    let v = [0x44u8; 32];
    let pre_bytes = export_pgmlm1_bytes(
        &collapsed,
        &PgMlm1ExportOptions::new(PgMlm1Dtype::F32, g, v),
    )
    .unwrap();
    let post_bytes =
        export_pgmlm1_bytes(&adapted, &PgMlm1ExportOptions::new(PgMlm1Dtype::F32, g, v)).unwrap();
    let post_i8 = export_pgmlm1_bytes(
        &adapted,
        &PgMlm1ExportOptions::new(PgMlm1Dtype::I8PerRow, g, v),
    )
    .unwrap();

    let score = |bytes: &[u8], prec: Precision| -> f32 {
        let model = MorphLm::from_bytes_with_precision(bytes, prec).unwrap();
        let mut ws = Workspace::new(&model.config);
        let r0 = [ReadingInput {
            root_id: 2,
            pos_id: 2,
            root_pos_id: 2,
            affixes: &[(2, 2, 9), (3, 1, 1)],
            weight: 1.0,
        }];
        let r1 = [ReadingInput {
            root_id: 3,
            pos_id: 3,
            root_pos_id: 3,
            affixes: &[(3, 1, 1)],
            weight: 1.0,
        }];
        let seq: [&[ReadingInput<'_>]; 2] = [&r0, &r1];
        let masked = [false, true];
        model.forward_readings_full(
            &seq,
            &masked,
            Some(&[2, 3]),
            Some(&[2, 3]),
            &mut ws,
            Backend::Scalar,
        );
        let n_pos = model.config.n_pos;
        let n_roots = model.config.n_roots;
        log_softmax_at(&ws.pos_logits[n_pos..2 * n_pos], 3)
            + log_softmax_at(&ws.root_logits[n_roots..2 * n_roots], 3)
    };

    let lp_pre = score(&pre_bytes, Precision::F32);
    let lp_post = score(&post_bytes, Precision::F32);
    let lp_post_i8 = score(&post_i8, Precision::I8);
    assert!(
        lp_post > lp_pre + 0.5,
        "expected adapted PGMLM1 higher target logprob: pre={lp_pre} post={lp_post}"
    );
    assert!(
        lp_post_i8 > lp_pre + 0.4,
        "expected adapted INT8 PGMLM1 higher target logprob: pre={lp_pre} post_i8={lp_post_i8}"
    );
}

#[test]
fn cli_collapse_and_finetune_end_to_end_and_usage_errors() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("tiny.pgbase1");
    std::fs::write(&base_path, TINY_PGBASE1).unwrap();

    let inv_path = dir.path().join("inv.json");
    let inv_json = json!({
        "pos": [
            {"key": "<PAD>"},
            {"key": "<UNK>"},
            {"key": "n"},
            {"key": "v"}
        ],
        "roots": ["<PAD>", "<UNK>", "dog", "run", "unseen"],
        "morphs": [
            {"key": "<PAD>", "feat_ids_override": []},
            {"key": "<UNK>", "feat_ids_override": []},
            {"key": "m_pl", "gloss": "PL"},
            {"key": "m_pst", "gloss": "PST"},
            {"key": "m_rare", "feat_ids_override": [82]}
        ],
        "slots": [
            {"key": "<PAD>"},
            {"key": "S-SM|pre", "uslot_id_override": 1},
            {"key": "S-NUM|suf", "uslot_id_override": 5}
        ],
        "excl_slices": [[0, 3]],
        "excl_slot_morphs": [[2, 4]],
        "rep_morphs": [3],
        "sem_vecs": [
            null,
            vec![0.05f32; 64],
            vec![0.1f32; 64],
            vec![-0.1f32; 64],
            null
        ]
    });
    std::fs::write(&inv_path, serde_json::to_string(&inv_json).unwrap()).unwrap();

    let g_hex = "aa".repeat(32);
    let v_hex = format!("sha256:{}", "bb".repeat(32));
    let out_f32 = dir.path().join("out.f32.pgmlm1");
    let out_i8 = dir.path().join("out.i8.pgmlm1");
    let bin = env!("CARGO_BIN_EXE_pg-train");

    // Collapse F32 + --verify.
    let res_f32 = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--out",
            out_f32.to_str().unwrap(),
            "--quant",
            "f32",
            "--grammar-hash",
            &g_hex,
            "--vocab-hash",
            &v_hex,
            "--verify",
        ])
        .output()
        .unwrap();
    assert!(
        res_f32.status.success(),
        "stdout={}",
        String::from_utf8_lossy(&res_f32.stdout)
    );
    let j_f32: serde_json::Value = serde_json::from_slice(&res_f32.stdout).unwrap();
    assert_eq!(j_f32["status"], "collapsed");
    assert_eq!(j_f32["verify"]["verified"], true);
    assert_eq!(j_f32["quant"], "f32");

    // Collapse I8 + --verify.
    let res_i8 = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--out",
            out_i8.to_str().unwrap(),
            "--quant",
            "i8",
            "--grammar-hash",
            &g_hex,
            "--vocab-hash",
            &v_hex,
            "--verify",
        ])
        .output()
        .unwrap();
    assert!(
        res_i8.status.success(),
        "stdout={}",
        String::from_utf8_lossy(&res_i8.stdout)
    );
    let j_i8: serde_json::Value = serde_json::from_slice(&res_i8.stdout).unwrap();
    assert_eq!(j_i8["verify"]["verified"], true);
    assert!(j_i8["bytes"].as_u64().unwrap() < j_f32["bytes"].as_u64().unwrap());

    // Finetune I8 + --verify.
    let corpus_path = dir.path().join("train.jsonl");
    let seqs = sample_sequences();
    let jsonl: String = seqs
        .iter()
        .map(|s| format!("{}\n", serde_json::to_string(s).unwrap()))
        .collect();
    std::fs::write(&corpus_path, jsonl).unwrap();

    let ft_cfg_path = dir.path().join("ft.json");
    std::fs::write(
        &ft_cfg_path,
        serde_json::to_string(&json!({
            "epochs": 4,
            "batch_size": 2,
            "lr": 0.01,
            "seed": 5,
            "n_special_roots": 2
        }))
        .unwrap(),
    )
    .unwrap();
    let ft_out = dir.path().join("ft.i8.pgmlm1");
    let res_ft = Command::new(bin)
        .args([
            "finetune",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--corpus",
            corpus_path.to_str().unwrap(),
            "--out",
            ft_out.to_str().unwrap(),
            "--quant",
            "i8",
            "--config",
            ft_cfg_path.to_str().unwrap(),
            "--grammar-hash",
            &g_hex,
            "--vocab-hash",
            &v_hex,
            "--verify",
        ])
        .output()
        .unwrap();
    assert!(
        res_ft.status.success(),
        "stdout={}",
        String::from_utf8_lossy(&res_ft.stdout)
    );
    let j_ft: serde_json::Value = serde_json::from_slice(&res_ft.stdout).unwrap();
    assert_eq!(j_ft["status"], "finetuned");
    assert_eq!(j_ft["verify"]["verified"], true);
    assert_eq!(j_ft["steps"], 4);
    assert!(
        j_ft["final_loss"].as_f64().unwrap() < j_ft["initial_loss"].as_f64().unwrap(),
        "expected finetune CLI loss drop: {j_ft}"
    );
    let ft_bytes = std::fs::read(&ft_out).unwrap();
    assert!(MorphLm::from_bytes_verified(&ft_bytes, &[0xaa; 32], &[0xbb; 32]).is_ok());

    // Usage errors exit 2.
    let bad = Command::new(bin)
        .args([
            "collapse",
            "--base",
            "a",
            "--inventory",
            "b",
            "--out",
            "c",
            "--quant",
            "bf16",
        ])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
    let bad_hash = Command::new(bin)
        .args([
            "collapse",
            "--base",
            "a",
            "--inventory",
            "b",
            "--out",
            "c",
            "--grammar-hash",
            "deadbeef",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_hash.status.code(), Some(2));

    // Unknown field in finetune.json fails closed.
    let bad_ft_cfg = dir.path().join("bad_ft.json");
    std::fs::write(&bad_ft_cfg, r#"{"epochs": 2, "lr_typo": 0.01}"#).unwrap();
    let bad_ft = Command::new(bin)
        .args([
            "finetune",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--corpus",
            corpus_path.to_str().unwrap(),
            "--out",
            ft_out.to_str().unwrap(),
            "--config",
            bad_ft_cfg.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad_ft.status.success());
}

#[test]
fn finetune_hardening_rejects_bad_slices_shapes_weights_and_zero_masked() {
    let (mut collapsed, inv) = build_tiny_collapsed(true);

    // Invalid / overlapping excl_slices rejected.
    assert!(TrainableTargetModel::from_collapsed(&collapsed, vec![(2, 2)]).is_err());
    assert!(TrainableTargetModel::from_collapsed(&collapsed, vec![(0, 9)]).is_err());
    assert!(TrainableTargetModel::from_collapsed(&collapsed, vec![(0, 2), (1, 3)]).is_err());

    // Mismatched root_counts rejected by calibrate_unseen_root_bias.
    let mut model = TrainableTargetModel::from_collapsed(&collapsed, inv.excl_slices).unwrap();
    assert!(calibrate_unseen_root_bias(&mut model, &[0, 1], 2).is_err());

    // Zero-masked corpus rejected.
    let mut unmasked = sample_sequences();
    for s in &mut unmasked {
        for t in &mut s.tokens {
            t.masked = false;
        }
    }
    assert!(validate_sequences(&model, &unmasked).is_err());

    // Loss weight validation.
    assert!(FinetuneConfig {
        pos_loss_weight: -0.1,
        ..FinetuneConfig::default()
    }
    .validate()
    .is_err());
    assert!(FinetuneConfig {
        rep_loss_weight: f32::NAN,
        ..FinetuneConfig::default()
    }
    .validate()
    .is_err());
    assert!(FinetuneConfig {
        pos_loss_weight: 0.0,
        root_loss_weight: 0.0,
        excl_loss_weight: 0.0,
        rep_loss_weight: 0.0,
        ..FinetuneConfig::default()
    }
    .validate()
    .is_err());

    // Default n_special_roots matches SPECIAL_TOKS (6).
    assert_eq!(FinetuneConfig::default().n_special_roots, 6);

    // Corrupted tensor shape rejected in from_collapsed.
    collapsed.tensors.get_mut("head.pos_b").unwrap().rows = 99;
    assert!(TrainableTargetModel::from_collapsed(&collapsed, vec![(0, 3)]).is_err());
}

fn s4_inventory() -> TargetInventory {
    TargetInventory {
        pos: vec![
            TargetPos::new("<PAD>"),
            TargetPos::new("<UNK>"),
            TargetPos::new("n"),
            TargetPos::new("v"),
        ],
        roots: vec![
            "<PAD>".to_owned(),
            "<UNK>".to_owned(),
            "seen_a".to_owned(),
            "seen_b".to_owned(),
            "unseen_c".to_owned(),
        ],
        morphs: vec![
            TargetMorph::with_feat_ids("<PAD>", vec![]),
            TargetMorph::with_feat_ids("<UNK>", vec![]),
            TargetMorph::with_feat_ids("m_pl", vec![2]),
            TargetMorph::with_feat_ids("m_pst", vec![3, 4]),
        ],
        slots: vec![
            TargetSlot::new("<PAD>"),
            TargetSlot::with_uslot_id("S-SM|pre", 1),
            TargetSlot::with_uslot_id("S-NUM|suf", 5),
        ],
        excl_slices: vec![(0, 2)],
        excl_slot_morphs: vec![vec![2]],
        rep_morphs: vec![3],
        ord_map: None,
    }
}

fn s4_collapsed() -> (CollapsedTargetModel, TargetInventory) {
    let mut arch = validate_pgbase1(TINY_PGBASE1).expect("fixture validates");
    let d = 8usize;
    let d_ff = 12usize;
    let nh = 2usize;
    let hd = d / nh;
    let sd = arch.config.sem_dim;
    arch.config.d_model = d;
    arch.config.d_ff = d_ff;
    arch.config.n_heads = nh;

    let state = std::cell::Cell::new(0xdead_beef_cafe_babeu64);
    let rvec = |n: usize, base: f32, scale: f32| -> Vec<f32> {
        (0..n)
            .map(|_| {
                let s = state
                    .get()
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                state.set(s);
                let u = ((s >> 40) as f32) / ((1u32 << 24) as f32);
                base + (u * 2.0 - 1.0) * scale
            })
            .collect()
    };
    let set2 = |arch: &mut pg_train::pgbase1::PgBaseArchive,
                name: &str,
                rows: usize,
                cols: usize,
                data: Vec<f32>| {
        let t = arch.tensors.get_mut(name).unwrap();
        t.rows = rows;
        t.cols = cols;
        t.data = data;
    };
    let set1 = |arch: &mut pg_train::pgbase1::PgBaseArchive, name: &str, data: Vec<f32>| {
        let t = arch.tensors.get_mut(name).unwrap();
        t.rows = data.len();
        t.cols = 1;
        t.data = data;
    };

    let (nu, nf, ns, no) = (
        arch.config.n_upos,
        arch.config.n_ufeat,
        arch.config.n_uslot,
        arch.config.n_uord,
    );
    set2(&mut arch, "emb.w_sem_out", d, sd, rvec(d * sd, 0.0, 0.2));
    set2(&mut arch, "emb.upos", nu, d, rvec(nu * d, 0.0, 0.25));
    set2(&mut arch, "emb.root_upos", nu, d, rvec(nu * d, 0.0, 0.25));
    set2(&mut arch, "emb.ufeat", nf, d, rvec(nf * d, 0.0, 0.25));
    set2(&mut arch, "emb.uslot", ns, d, rvec(ns * d, 0.0, 0.25));
    set2(&mut arch, "emb.uord", no, d, rvec(no * d, 0.0, 0.25));
    set1(&mut arch, "emb.mask", rvec(d, 0.0, 0.25));
    set1(&mut arch, "emb.norm", rvec(d, 0.9, 0.15));
    set1(&mut arch, "layer.0.norm1", rvec(d, 0.9, 0.15));
    set2(
        &mut arch,
        "layer.0.qkv",
        3 * d,
        d,
        rvec(3 * d * d, 0.0, 0.25),
    );
    set1(&mut arch, "layer.0.q_norm", rvec(hd, 0.9, 0.15));
    set1(&mut arch, "layer.0.k_norm", rvec(hd, 0.9, 0.15));
    set2(&mut arch, "layer.0.o_proj", d, d, rvec(d * d, 0.0, 0.25));
    set1(&mut arch, "layer.0.norm2", rvec(d, 0.9, 0.15));
    set2(
        &mut arch,
        "layer.0.w_gate_up",
        2 * d_ff,
        d,
        rvec(2 * d_ff * d, 0.0, 0.25),
    );
    set2(
        &mut arch,
        "layer.0.w_down",
        d,
        d_ff,
        rvec(d * d_ff, 0.0, 0.25),
    );
    set1(&mut arch, "final_norm", rvec(d, 0.9, 0.15));
    set2(&mut arch, "head.root_proj_w", d, d, rvec(d * d, 0.0, 0.25));
    set2(&mut arch, "head.upos_w", nu, d, rvec(nu * d, 0.0, 0.25));
    set1(&mut arch, "head.upos_b", rvec(nu, 0.0, 0.1));
    set2(&mut arch, "head.ufeat_w", nf, d, rvec(nf * d, 0.0, 0.25));
    set1(&mut arch, "head.ufeat_b", rvec(nf, 0.0, 0.1));

    let inv = s4_inventory();
    let sem_vecs: Vec<Option<Vec<f32>>> = (0..5)
        .map(|r| {
            if r == 0 {
                None
            } else {
                Some(rvec(sd, 0.0, 0.2))
            }
        })
        .collect();
    let cfg = CollapseConfig {
        max_seq_len: 8,
        seed: 7,
        use_ufeat_counts: false,
        ..CollapseConfig::default()
    };
    let collapsed = collapse_pgbase1_to_target(&arch, &inv, &sem_vecs, &cfg).unwrap();
    (collapsed, inv)
}

fn seq_pair(root_tgt: usize, pos_tgt: usize, excl_tgt: usize, rep: Vec<usize>) -> TargetSequence {
    TargetSequence {
        tokens: vec![
            TargetToken {
                root_id: 2,
                pos_id: 2,
                root_pos_id: 2,
                affixes: vec![(2, 2, 9)],
                excl_targets: vec![1],
                rep_targets: vec![],
                masked: false,
            },
            TargetToken {
                root_id: root_tgt,
                pos_id: pos_tgt,
                root_pos_id: pos_tgt,
                affixes: vec![(3, 1, 1)],
                excl_targets: vec![excl_tgt],
                rep_targets: rep,
                masked: true,
            },
        ],
    }
}

fn signed_v2_pack_with_meta_and_trng(semantic_hash: &str) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let runtime = b"rt-v2-fixture";
    let foma = b"foma-bytes-fixture";
    let meta = serde_json::to_vec(&json!({
        "semanticHash": semantic_hash,
        "name": "test-pack"
    }))
    .unwrap();
    let trng = br#"{"corpus":"training-fixture-bytes"}"#.to_vec();

    let mut manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:slice4-test:0.67.0".to_string(),
        package_fingerprint: fingerprint_v2_hex(runtime, foma, Some(&meta), None, None),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: CONTAINER_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 67, 0),
            extensions: vec![],
        },
        fst_health: HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "pg-train-embed-test".to_string(),
        created_at: "2027-01-01T00:00:00Z".to_string(),
        text_policy: None,
        signature: None,
    };
    let unsigned = manifest.to_canonical_json();
    let message = signature::domain_separated_signed_bytes_v2(
        CONTAINER_VERSION,
        unsigned.as_bytes(),
        runtime,
        0,
        foma,
        Some(&meta),
        0,
        None,
        0,
        None,
    );
    manifest.signature = Some(sign(&[9u8; 32], &message, Some("embed-key".to_string())));

    let mut sections = PackV2Sections::minimal(runtime, foma);
    sections.meta_payload = Some(&meta);
    sections.training_payload = Some(&trng);
    let pack = write_pack_v2(&manifest, &sections).unwrap();
    (pack, foma.to_vec(), meta, trng)
}

#[test]
fn eval_loss_matches_forward_backward_and_does_not_mutate_model() {
    let (collapsed, inv) = s4_collapsed();
    let mut model = TrainableTargetModel::from_collapsed(&collapsed, inv.excl_slices).unwrap();
    let seqs = vec![seq_pair(3, 3, 0, vec![0]), seq_pair(2, 2, 1, vec![])];
    let cfg = FinetuneConfig {
        n_special_roots: 2,
        ..FinetuneConfig::default()
    };

    let params_before = model.params.emb_root.clone();
    let eval = eval_loss(&model, &seqs, &cfg).unwrap();
    let refs: Vec<&TargetSequence> = seqs.iter().collect();
    let (fb_total, fb_task, fb_anchor) = model
        .forward_backward_batch(&refs, &cfg, &[], &[], true)
        .unwrap();

    assert_eq!(eval.n_masked_tokens, 2);
    assert!((eval.total_loss - fb_total).abs() < 1e-6);
    assert!((eval.task_loss - fb_task).abs() < 1e-6);
    assert!((eval.anchor_loss - fb_anchor).abs() < 1e-6);
    let head_sum = eval.pos_loss + eval.root_loss + eval.excl_loss + eval.rep_loss;
    assert!((head_sum - eval.task_loss).abs() < 1e-6);
    assert_eq!(model.params.emb_root, params_before);
}

#[test]
fn dev_early_stopping_restores_best_checkpoint_and_validates_config() {
    let (collapsed, inv) = s4_collapsed();
    // Contradictory labels force rapid dev-loss degradation while train loss falls.
    let train = vec![seq_pair(2, 2, 1, vec![0]), seq_pair(2, 2, 1, vec![0])];
    let dev = vec![seq_pair(3, 3, 0, vec![]), seq_pair(3, 3, 0, vec![])];

    // Keep default non-zero anchor weights so early-stop task-loss parity is verified.
    let cfg = FinetuneConfig {
        epochs: 20,
        batch_size: 1,
        lr: 0.08,
        schedule: LrSchedule::Constant,
        seed: 5,
        n_special_roots: 2,
        n_special_morphs: 2,
        eval_every_steps: Some(1),
        early_stop_patience: Some(3),
        min_delta: 0.0,
        calibrate_unseen_bias: false,
        ..FinetuneConfig::default()
    };
    assert!(cfg.root_anchor_lambda > 0.0 && cfg.morph_anchor_weight > 0.0);

    let (best_model, report) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices.clone(),
        &train,
        Some(&dev),
        None,
        &cfg,
    )
    .unwrap();
    assert!(report.stopped_early, "expected early stop: {report:?}");
    assert!(report.steps.len() < 40, "expected fewer than full 40 steps");
    assert_eq!(report.best_step, Some(0));
    assert!(!report.dev_history.is_empty());

    // Restored checkpoint must match pure task eval_loss (zero anchor penalty).
    let restored_trainable =
        TrainableTargetModel::from_collapsed(&best_model, inv.excl_slices.clone()).unwrap();
    let restored_eval = eval_loss(&restored_trainable, &dev, &cfg).unwrap();
    assert_eq!(restored_eval.anchor_loss, 0.0);
    assert!((restored_eval.total_loss - report.best_dev_loss.unwrap()).abs() < 1e-5);
    let last_dev = report.dev_history.last().unwrap().metrics.total_loss;
    assert!(last_dev > restored_eval.total_loss);

    assert!(FinetuneConfig {
        eval_every_steps: Some(0),
        ..cfg.clone()
    }
    .validate()
    .is_err());
    assert!(FinetuneConfig {
        early_stop_patience: Some(0),
        ..cfg.clone()
    }
    .validate()
    .is_err());
    assert!(FinetuneConfig {
        min_delta: -0.01,
        ..cfg
    }
    .validate()
    .is_err());
}

#[test]
fn epoch_end_dev_eval_runs_when_last_chunk_is_unmasked() {
    let (collapsed, inv) = s4_collapsed();
    let mut unmasked = seq_pair(2, 2, 1, vec![0]);
    for tok in &mut unmasked.tokens {
        tok.masked = false;
    }
    let train = vec![seq_pair(2, 2, 1, vec![0]), unmasked];
    let dev = vec![seq_pair(3, 3, 0, vec![])];
    let cfg = FinetuneConfig {
        epochs: 3,
        batch_size: 1,
        lr: 0.01,
        shuffle_epochs: false,
        n_special_roots: 2,
        n_special_morphs: 2,
        eval_every_steps: None,
        early_stop_patience: None,
        ..FinetuneConfig::default()
    };
    let (_, report) =
        train_finetune_with_dev(&collapsed, inv.excl_slices, &train, Some(&dev), None, &cfg)
            .unwrap();
    // Expect step 0 baseline plus 3 epoch-end evaluations.
    assert_eq!(report.dev_history.len(), 4);
}

#[test]
fn epoch_shuffling_is_deterministic_and_respects_shuffle_epochs_flag() {
    let (collapsed, inv) = s4_collapsed();
    let train = vec![
        seq_pair(2, 2, 1, vec![0]),
        seq_pair(3, 3, 0, vec![]),
        seq_pair(2, 3, 0, vec![0]),
    ];
    let base_cfg = FinetuneConfig {
        epochs: 2,
        batch_size: 1,
        lr: 0.01,
        n_special_roots: 2,
        n_special_morphs: 2,
        ..FinetuneConfig::default()
    };

    let (_, r1) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices.clone(),
        &train,
        None,
        None,
        &FinetuneConfig {
            seed: 10,
            shuffle_epochs: true,
            ..base_cfg.clone()
        },
    )
    .unwrap();
    let (_, r1_dup) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices.clone(),
        &train,
        None,
        None,
        &FinetuneConfig {
            seed: 10,
            shuffle_epochs: true,
            ..base_cfg.clone()
        },
    )
    .unwrap();
    let (_, r2) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices.clone(),
        &train,
        None,
        None,
        &FinetuneConfig {
            seed: 42,
            shuffle_epochs: true,
            ..base_cfg.clone()
        },
    )
    .unwrap();
    assert_eq!(r1.steps, r1_dup.steps);
    assert_ne!(r1.steps, r2.steps);

    let (_, seq_a) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices.clone(),
        &train,
        None,
        None,
        &FinetuneConfig {
            seed: 10,
            shuffle_epochs: false,
            ..base_cfg.clone()
        },
    )
    .unwrap();
    let (_, seq_b) = train_finetune_with_dev(
        &collapsed,
        inv.excl_slices,
        &train,
        None,
        None,
        &FinetuneConfig {
            seed: 99,
            shuffle_epochs: false,
            ..base_cfg
        },
    )
    .unwrap();
    assert_eq!(seq_a.steps, seq_b.steps);
}

#[test]
fn mlv1_vocab_rejects_duplicate_keys() {
    let mut dup_root = s4_inventory();
    dup_root.roots.push("seen_a".to_owned());
    assert!(matches!(
        Mlv1Vocab::from_inventory(&dup_root),
        Err(PgPackEmbedError::DuplicateKey { table: "roots", .. })
    ));

    let mut dup_pos = s4_inventory();
    dup_pos.pos.push(TargetPos::new("n"));
    assert!(matches!(
        Mlv1Vocab::from_inventory(&dup_pos),
        Err(PgPackEmbedError::DuplicateKey { table: "pos", .. })
    ));

    let mut dup_morph = s4_inventory();
    dup_morph
        .morphs
        .push(TargetMorph::with_feat_ids("m_pl", vec![2]));
    assert!(matches!(
        Mlv1Vocab::from_inventory(&dup_morph),
        Err(PgPackEmbedError::DuplicateKey {
            table: "morphs",
            ..
        })
    ));

    let mut dup_slot = s4_inventory();
    dup_slot.slots.push(TargetSlot::new("S-SM|pre"));
    assert!(matches!(
        Mlv1Vocab::from_inventory(&dup_slot),
        Err(PgPackEmbedError::DuplicateKey { table: "slots", .. })
    ));
}

#[test]
fn read_pack_grammar_hash_supports_pggr_pggt_interned_meta() {
    let semantic_hex = "ab".repeat(32);
    let guid_bytes: [u8; 16] = [
        0x12, 0x34, 0x56, 0x78, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x12, 0x34, 0x56,
        0x78,
    ];
    let mut runt = Vec::new();
    runt.extend_from_slice(b"PGGT");
    runt.extend_from_slice(&2u32.to_le_bytes());
    runt.extend_from_slice(&1u32.to_le_bytes());
    runt.extend_from_slice(&guid_bytes);
    runt.extend_from_slice(b"{}");

    let mut meta = Vec::new();
    meta.extend_from_slice(b"PGGR");
    meta.extend_from_slice(&2u32.to_le_bytes());
    meta.extend_from_slice(format!(r#"{{"semanticHash":"{semantic_hex}","id":""#).as_bytes());
    meta.extend_from_slice(&[0x01, 0, 0, 0]);
    meta.extend_from_slice(b"\"}");

    let foma = b"";
    let manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:pggr-test:0.67.0".to_string(),
        package_fingerprint: fingerprint_v2_hex(&runt, foma, Some(&meta), None, None),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: CONTAINER_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 67, 0),
            extensions: vec![],
        },
        fst_health: HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: "2027-01-01T00:00:00Z".to_string(),
        text_policy: None,
        signature: None,
    };
    let mut sections = PackV2Sections::minimal(&runt, foma);
    sections.meta_payload = Some(&meta);
    let pack = write_pack_v2(&manifest, &sections).unwrap();
    assert_eq!(read_pack_grammar_hash(&pack).unwrap(), [0xabu8; 32]);
}

#[test]
fn cli_collapse_and_finetune_embed_mlm1_and_mlv1_into_pgpack_preserving_sections() {
    let dir = tempfile::tempdir().unwrap();
    let semantic_hex = "cd".repeat(32);
    let vocab_hex = "ef".repeat(32);
    let (pack_bytes, orig_foma, orig_meta, orig_trng) =
        signed_v2_pack_with_meta_and_trng(&semantic_hex);

    let base_path = dir.path().join("tiny.pgbase1");
    let pack_path = dir.path().join("base.pgpack");
    let inv_path = dir.path().join("inv.json");
    let emit_mlv1_path = dir.path().join("vocab.mlv1.json");
    let collapsed_pack_path = dir.path().join("collapsed.pgpack");
    let ft_pack_path = dir.path().join("finetuned.pgpack");
    let report_path = dir.path().join("report.json");
    let train_path = dir.path().join("train.jsonl");
    let dev_path = dir.path().join("dev.jsonl");
    let ft_cfg_path = dir.path().join("ft.json");

    std::fs::write(&base_path, TINY_PGBASE1).unwrap();
    std::fs::write(&pack_path, &pack_bytes).unwrap();

    let inv_json = json!({
        "pos": [{"key": "<PAD>"}, {"key": "<UNK>"}, {"key": "n"}, {"key": "v"}],
        "roots": ["<PAD>", "<UNK>", "dog", "run", "unseen"],
        "morphs": [
            {"key": "<PAD>", "feat_ids_override": []},
            {"key": "<UNK>", "feat_ids_override": []},
            {"key": "m_pl", "gloss": "PL"},
            {"key": "m_pst", "gloss": "PST"}
        ],
        "slots": [
            {"key": "<PAD>"},
            {"key": "S-SM|pre", "uslot_id_override": 1},
            {"key": "S-NUM|suf", "uslot_id_override": 5}
        ],
        "excl_slices": [[0, 2]],
        "excl_slot_morphs": [[2]],
        "rep_morphs": [3],
        "sem_vecs": [null, vec![0.05f32; 64], vec![0.1f32; 64], vec![-0.1f32; 64], null]
    });
    std::fs::write(&inv_path, serde_json::to_string(&inv_json).unwrap()).unwrap();

    let bin = env!("CARGO_BIN_EXE_pg-train");
    let col = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--pack",
            pack_path.to_str().unwrap(),
            "--out-pack",
            collapsed_pack_path.to_str().unwrap(),
            "--emit-mlv1",
            emit_mlv1_path.to_str().unwrap(),
            "--vocab-hash",
            &vocab_hex,
            "--quant",
            "i8",
            "--verify",
        ])
        .output()
        .unwrap();
    assert!(
        col.status.success(),
        "collapse failed: {}",
        String::from_utf8_lossy(&col.stdout)
    );
    let col_json: serde_json::Value = serde_json::from_slice(&col.stdout).unwrap();
    assert_eq!(col_json["verify"]["verified"], true);
    assert_eq!(col_json["vocab_hash_source"], "flag");

    let read_col = read_pack_with_limits(
        &std::fs::read(&collapsed_pack_path).unwrap(),
        PackLimits::untrusted_native(),
    )
    .unwrap();
    assert_eq!(read_col.signature_state, SignatureState::Valid);
    assert_eq!(read_col.foma_payload, orig_foma);
    assert_eq!(read_col.meta_payload.as_deref(), Some(orig_meta.as_slice()));
    assert_eq!(
        read_col.training_payload.as_deref(),
        Some(orig_trng.as_slice())
    );
    let mlm_bytes = read_col.morphlm_payload.as_deref().unwrap();
    let mlv_bytes = read_col.morphlm_vocab_payload.as_deref().unwrap();
    assert_eq!(mlv_bytes, std::fs::read(&emit_mlv1_path).unwrap());
    let arch = Archive::from_bytes(mlm_bytes).unwrap();
    assert_eq!(arch.grammar_hash, [0xcdu8; 32]);
    assert_eq!(arch.vocab_hash, [0xefu8; 32]);
    assert!(MorphLm::from_bytes_verified(mlm_bytes, &[0xcdu8; 32], &[0xefu8; 32]).is_ok());
    let mlv: Mlv1Vocab = serde_json::from_slice(mlv_bytes).unwrap();
    assert_eq!(mlv.version, 1);
    assert_eq!(mlv.root_to_id.get("dog"), Some(&2));
    assert_eq!(mlv.morph_to_id.get("m_pst"), Some(&3));

    // In-place --pack == --out-pack works atomically without corrupting the source pack.
    let inplace = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--pack",
            collapsed_pack_path.to_str().unwrap(),
            "--out-pack",
            collapsed_pack_path.to_str().unwrap(),
            "--vocab-hash",
            &vocab_hex,
            "--quant",
            "i8",
            "--verify",
        ])
        .output()
        .unwrap();
    assert!(
        inplace.status.success(),
        "in-place collapse failed: {}",
        String::from_utf8_lossy(&inplace.stdout)
    );
    let read_inplace = read_pack_with_limits(
        &std::fs::read(&collapsed_pack_path).unwrap(),
        PackLimits::untrusted_native(),
    )
    .unwrap();
    assert_eq!(read_inplace.signature_state, SignatureState::Valid);

    // Finetune with --dev, --report, --pack, --out-pack, --vocab-hash.
    let train_jsonl = format!(
        "{}\n{}\n",
        serde_json::to_string(&seq_pair(2, 2, 1, vec![0])).unwrap(),
        serde_json::to_string(&seq_pair(3, 3, 0, vec![])).unwrap()
    );
    let dev_jsonl = format!(
        "{}\n",
        serde_json::to_string(&seq_pair(2, 2, 1, vec![0])).unwrap()
    );
    std::fs::write(&train_path, train_jsonl).unwrap();
    std::fs::write(&dev_path, dev_jsonl).unwrap();
    std::fs::write(
        &ft_cfg_path,
        serde_json::to_string(&json!({
            "epochs": 3,
            "batch_size": 1,
            "lr": 0.01,
            "seed": 7,
            "n_special_roots": 2,
            "eval_every_steps": 2,
            "early_stop_patience": 3
        }))
        .unwrap(),
    )
    .unwrap();

    let ft = Command::new(bin)
        .args([
            "finetune",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--corpus",
            train_path.to_str().unwrap(),
            "--dev",
            dev_path.to_str().unwrap(),
            "--report",
            report_path.to_str().unwrap(),
            "--pack",
            pack_path.to_str().unwrap(),
            "--out-pack",
            ft_pack_path.to_str().unwrap(),
            "--vocab-hash",
            &vocab_hex,
            "--quant",
            "i8",
            "--config",
            ft_cfg_path.to_str().unwrap(),
            "--verify",
        ])
        .output()
        .unwrap();
    assert!(
        ft.status.success(),
        "finetune failed: {}",
        String::from_utf8_lossy(&ft.stdout)
    );
    let ft_json: serde_json::Value = serde_json::from_slice(&ft.stdout).unwrap();
    assert_eq!(ft_json["verify"]["verified"], true);
    assert!(ft_json["best_dev_loss"].is_number());

    let report: FinetuneReport =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert!(!report.dev_history.is_empty());
    assert!(report.best_step.is_some());

    let read_ft = read_pack_with_limits(
        &std::fs::read(&ft_pack_path).unwrap(),
        PackLimits::untrusted_native(),
    )
    .unwrap();
    assert_eq!(read_ft.signature_state, SignatureState::Valid);
    assert_eq!(
        read_ft.training_payload.as_deref(),
        Some(orig_trng.as_slice())
    );
    assert_eq!(read_ft.meta_payload.as_deref(), Some(orig_meta.as_slice()));
    assert_eq!(read_ft.foma_payload, orig_foma);
    assert!(read_ft.morphlm_payload.is_some());
    assert!(read_ft.morphlm_vocab_payload.is_some());

    // --out-pack without --pack exits 2.
    let no_pack = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--out-pack",
            ft_pack_path.to_str().unwrap(),
            "--vocab-hash",
            &vocab_hex,
        ])
        .output()
        .unwrap();
    assert_eq!(no_pack.status.code(), Some(2));

    // --out-pack without --vocab-hash exits 2 (must match inventory_digest_of(grammar)).
    let no_vhash = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--pack",
            pack_path.to_str().unwrap(),
            "--out-pack",
            ft_pack_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(no_vhash.status.code(), Some(2));

    // Colliding output paths exit 2.
    let same_out = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--out",
            emit_mlv1_path.to_str().unwrap(),
            "--emit-mlv1",
            emit_mlv1_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(same_out.status.code(), Some(2));

    // --out colliding with --pack exits 2 (only --out-pack may equal --pack).
    let pack_collide = Command::new(bin)
        .args([
            "collapse",
            "--base",
            base_path.to_str().unwrap(),
            "--inventory",
            inv_path.to_str().unwrap(),
            "--pack",
            pack_path.to_str().unwrap(),
            "--out",
            pack_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(pack_collide.status.code(), Some(2));
}

#[test]
fn cli_calibrate_weights_emits_toml_and_report_and_guards_usage() {
    let dir = tempfile::tempdir().unwrap();
    let feat_path = dir.path().join("features.jsonl");
    let toml_path = dir.path().join("weights.toml");
    let report_path = dir.path().join("report.json");

    let mut lines = String::new();
    for i in 0..60 {
        let lang = if i % 2 == 0 { "swh" } else { "tur" };
        let cat = if i % 6 == 0 {
            "rare_inflected_d1"
        } else {
            "ctx_200"
        };
        let row = json!({
            "lang": lang,
            "category": cat,
            "candidates": [
                {
                    "is_gold": true,
                    "edit_cost": 1.0,
                    "trng_shape_nll": 10.0,
                    "trng_attested_bonus": 1.8,
                    "lm_nll": 1.0,
                    "lm_entropy": 0.4,
                    "doc_word_bonus": 0.5,
                    "doc_recency": 0.2,
                    "is_vouched": false
                },
                {
                    "is_gold": false,
                    "edit_cost": 0.8,
                    "trng_shape_nll": 18.0,
                    "trng_attested_bonus": 0.2,
                    "lm_nll": 5.5,
                    "lm_entropy": 0.4,
                    "doc_word_bonus": 0.0,
                    "doc_recency": 0.0,
                    "is_vouched": false
                }
            ]
        });
        lines.push_str(&serde_json::to_string(&row).unwrap());
        lines.push('\n');
    }
    std::fs::write(&feat_path, lines).unwrap();

    let bin = env!("CARGO_BIN_EXE_pg-train");
    let out = Command::new(bin)
        .args([
            "calibrate-weights",
            "--features",
            feat_path.to_str().unwrap(),
            "--out-toml",
            toml_path.to_str().unwrap(),
            "--report",
            report_path.to_str().unwrap(),
            "--language",
            "swh",
            "--shrinkage",
            "0.2",
            "--min-dev",
            "25",
            "--lolo",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "calibrate-weights failed: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let summary: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(summary["status"], "calibrated");
    assert_eq!(summary["gates_passed"], true);
    assert_eq!(summary["v1_toml_partial"], false);
    assert_eq!(summary["v1_toml_omitted_fields"], json!([]));
    assert!(summary["lolo_delta_top1_pp"].is_number());

    let toml_text = std::fs::read_to_string(&toml_path).unwrap();
    assert!(toml_text.contains("format = \"pangloss-suggest-weights/v1\""));
    assert!(toml_text.contains("language = \"swh\""));
    assert!(toml_text.contains("[frequency]"));
    assert!(toml_text.contains("doc_recency_weight ="));
    assert!(toml_text.contains("[morphlm]"));

    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&report_path).unwrap()).unwrap();
    assert_eq!(report["n_dev"], 60);
    let folds = report["lolo"]["folds"].as_array().unwrap();
    assert_eq!(folds.len(), 2);
    for fold in folds {
        assert_eq!(fold["n_train"], 30);
        assert!(fold["fallback_reason"].is_null());
    }

    // --v1-only fits only SuggestWeights v1 fields and marks v1_toml_partial=false.
    let v1_toml = dir.path().join("v1.toml");
    let v1_out = Command::new(bin)
        .args([
            "calibrate-weights",
            "--features",
            feat_path.to_str().unwrap(),
            "--out-toml",
            v1_toml.to_str().unwrap(),
            "--min-dev",
            "25",
            "--v1-only",
            "--no-lolo",
        ])
        .output()
        .unwrap();
    assert!(v1_out.status.success());
    let v1_summary: serde_json::Value = serde_json::from_slice(&v1_out.stdout).unwrap();
    assert_eq!(v1_summary["v1_only"], true);
    assert_eq!(v1_summary["v1_toml_partial"], true);
    assert_eq!(
        v1_summary["v1_toml_omitted_fields"],
        json!(["lm_units_per_nat", "entropy_gate_strength"])
    );
    assert_eq!(v1_summary["calibrated_weights"]["lm_units_per_nat"], 0.0);
    let v1_toml_text = std::fs::read_to_string(&v1_toml).unwrap();
    assert!(!v1_toml_text.contains("[morphlm]"));

    // Gate failure writes --report, omits --out-toml, prints status=failed_gates, and exits 1.
    let fail_feat = dir.path().join("fail_hijack.jsonl");
    let fail_toml = dir.path().join("should_not_exist.toml");
    let fail_report = dir.path().join("fail_report.json");
    let fail_row = json!({
        "lang": "swh",
        "category": "vouched_hijack",
        "candidates": [
            {"is_gold": true, "edit_cost": 2.0, "is_vouched": false},
            {"is_gold": false, "edit_cost": 0.5, "is_vouched": true}
        ]
    });
    std::fs::write(
        &fail_feat,
        format!("{}\n", serde_json::to_string(&fail_row).unwrap()),
    )
    .unwrap();
    let fail_out = Command::new(bin)
        .args([
            "calibrate-weights",
            "--features",
            fail_feat.to_str().unwrap(),
            "--out-toml",
            fail_toml.to_str().unwrap(),
            "--report",
            fail_report.to_str().unwrap(),
            "--min-dev",
            "1",
            "--no-lolo",
        ])
        .output()
        .unwrap();
    assert_eq!(fail_out.status.code(), Some(1));
    let fail_json: serde_json::Value = serde_json::from_slice(&fail_out.stdout).unwrap();
    assert_eq!(fail_json["status"], "failed_gates");
    assert_eq!(fail_json["gates_passed"], false);
    assert!(fail_json["out_toml"].is_null());
    assert!(!fail_toml.exists());
    assert!(fail_report.exists());

    // Duplicate --features path, missing outputs, and colliding paths exit 2.
    let dup_feat = Command::new(bin)
        .args([
            "calibrate-weights",
            "--features",
            feat_path.to_str().unwrap(),
            "--features",
            feat_path.to_str().unwrap(),
            "--report",
            report_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(dup_feat.status.code(), Some(2));
    let no_out = Command::new(bin)
        .args([
            "calibrate-weights",
            "--features",
            feat_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(no_out.status.code(), Some(2));
    let collide = Command::new(bin)
        .args([
            "calibrate-weights",
            "--features",
            feat_path.to_str().unwrap(),
            "--out-toml",
            toml_path.to_str().unwrap(),
            "--report",
            toml_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert_eq!(collide.status.code(), Some(2));
}

fn signed_v2_pack_for_swgt() -> Vec<u8> {
    let rt = b"rt";
    let foma = b"";
    let meta =
        br#"{"semanticHash":"abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"}"#;
    let screen = b"scrn";
    let tier0 = b"t0ac";
    let mut manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id: "pg1:subproc-swgt:0.67.0".to_owned(),
        package_fingerprint: fingerprint_v2_hex(rt, foma, Some(meta), Some(screen), Some(tier0)),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: CONTAINER_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 67, 0),
            extensions: vec![],
        },
        fst_health: HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "pg-train-it".to_owned(),
        created_at: "2027-01-01T00:00:00Z".to_owned(),
        text_policy: None,
        signature: None,
    };
    let seed = [0x33u8; 32];
    let msg = signature::domain_separated_signed_bytes_v2(
        CONTAINER_VERSION,
        manifest.to_canonical_json().as_bytes(),
        rt,
        0,
        foma,
        Some(meta),
        0,
        Some(screen),
        0,
        Some(tier0),
    );
    manifest.signature = Some(sign(&seed, &msg, Some("k1".to_owned())));
    write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: rt,
            runtime_flags: 0,
            foma_payload: foma,
            meta_payload: Some(meta),
            meta_flags: 0,
            screen_payload: Some(screen),
            screen_flags: 0,
            tier0_payload: Some(tier0),
            training_payload: Some(b"trng"),
            morphlm_payload: Some(b"mlm1"),
            morphlm_vocab_payload: Some(b"mlv1"),
            speller_weights_payload: None,
        },
    )
    .unwrap()
}

#[test]
fn calibrate_weights_embed_swgt_subprocess_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let pack_in = dir.path().join("in.pgpack");
    let pack_out = dir.path().join("out.pgpack");
    let feat = dir.path().join("feat.jsonl");
    let report = dir.path().join("report.json");
    std::fs::write(&pack_in, signed_v2_pack_for_swgt()).unwrap();
    let line = r#"{"schema":"pangloss.speller_bench.features/v1","group":"swh","category":"ctx_200","candidates":[{"is_gold":true,"edits":1,"lm_nll":0.2},{"is_gold":false,"edits":1,"lm_nll":2.5}]}"#;
    std::fs::write(&feat, format!("{line}\n").repeat(25)).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_pg-train"))
        .args([
            "calibrate-weights",
            "--features",
            feat.to_str().unwrap(),
            "--min-dev",
            "10",
            "--embed-swgt",
            pack_in.to_str().unwrap(),
            "--embed-out",
            pack_out.to_str().unwrap(),
            "--report",
            report.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["embedded_swgt"], true);

    let read = read_pack_with_limits(
        &std::fs::read(&pack_out).unwrap(),
        PackLimits::untrusted_native(),
    )
    .unwrap();
    assert_eq!(read.signature_state, SignatureState::Valid);
    assert!(read.meta_payload.is_some());
    assert_eq!(read.screen_payload.as_deref(), Some(&b"scrn"[..]));
    assert_eq!(read.tier0_payload.as_deref(), Some(&b"t0ac"[..]));
    assert_eq!(read.training_payload.as_deref(), Some(&b"trng"[..]));
    assert_eq!(read.morphlm_payload.as_deref(), Some(&b"mlm1"[..]));
    assert_eq!(read.morphlm_vocab_payload.as_deref(), Some(&b"mlv1"[..]));
    let swgt = std::str::from_utf8(read.speller_weights_payload.as_deref().unwrap()).unwrap();
    assert!(swgt.contains("format = \"pangloss-suggest-weights/v1\""));
}

#[test]
fn select_morphlm_subprocess_selects_winner_and_emits_toml() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base.json");
    let c1 = dir.path().join("c1.json");
    let c2 = dir.path().join("c2.json");
    let out_json = dir.path().join("decision.json");
    let out_toml = dir.path().join("morphlm.toml");
    std::fs::write(
        &base,
        r#"{"lang":"tur","lmUnitsPerNat":0.0,"contextual":{"contextual":{"count":200,"top1Pct":88.0,"top5Pct":98.5,"latencyP50Ms":50.0}}}"#,
    )
    .unwrap();
    std::fs::write(
        &c1,
        r#"{"lang":"tur","lmUnitsPerNat":0.5,"lmAffixWeight":0.2,"contextual":{"contextual":{"count":200,"top1Pct":91.0,"top5Pct":99.0,"latencyP50Ms":51.0}}}"#,
    )
    .unwrap();
    std::fs::write(
        &c2,
        r#"{"lang":"tur","lmUnitsPerNat":2.0,"contextual":{"contextual":{"count":200,"top1Pct":95.0,"top5Pct":99.5,"latencyP50Ms":52.0}},"addedWordStress":{"vouchedHijack":{"cases":10,"hijackTop1":1}}}"#,
    )
    .unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_pg-train"))
        .args([
            "select-morphlm",
            "--baseline",
            base.to_str().unwrap(),
            "--candidate",
            c1.to_str().unwrap(),
            "--candidate",
            c2.to_str().unwrap(),
            "--out-json",
            out_json.to_str().unwrap(),
            "--out-toml",
            out_toml.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let decision: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(decision["selected_baseline"], false);
    assert_eq!(decision["selected_params"]["lm_units_per_nat"], 0.5);
    assert!(out_json.exists());
    let toml = std::fs::read_to_string(&out_toml).unwrap();
    assert!(toml.contains("# Valid pangloss-suggest-weights/v1 [morphlm] section"));
    assert!(toml.contains("[morphlm]"));
    assert!(toml.contains("lm_units_per_nat = 0.5"));
    assert!(toml.contains("affix_weight = 0.2"));

    // Merging select-morphlm output into calibrate-weights populates [morphlm] extras.
    let feat = dir.path().join("merge_feat.jsonl");
    let merged_toml = dir.path().join("merged.toml");
    let line = r#"{"schema":"pangloss.speller_bench.features/v1","group":"tur","category":"ctx_200","candidates":[{"is_gold":true,"edits":1,"lm_nll":0.2},{"is_gold":false,"edits":1,"lm_nll":2.5}]}"#;
    std::fs::write(&feat, format!("{line}\n").repeat(25)).unwrap();
    let merge_out = Command::new(env!("CARGO_BIN_EXE_pg-train"))
        .args([
            "calibrate-weights",
            "--features",
            feat.to_str().unwrap(),
            "--min-dev",
            "10",
            "--morphlm-report",
            out_json.to_str().unwrap(),
            "--out-toml",
            merged_toml.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        merge_out.status.success(),
        "stderr={} stdout={}",
        String::from_utf8_lossy(&merge_out.stderr),
        String::from_utf8_lossy(&merge_out.stdout)
    );
    let merged_text = std::fs::read_to_string(&merged_toml).unwrap();
    assert!(merged_text.contains("[morphlm]"));
    assert!(merged_text.contains("affix_weight = 0.200000"));
    assert!(merged_text.contains("temperature = 1.000000"));

    // --morphlm-report with all_candidates_failed_gates fails cleanly.
    let bad_sel = dir.path().join("bad_sel.json");
    std::fs::write(
        &bad_sel,
        r#"{"selected_baseline":true,"decision_reason":"all_candidates_failed_gates","selected_label":"base","selected_params":{"lm_units_per_nat":0.0},"selected_deltas":{"top1_pp":0.0,"top5_pp":0.0,"p50_ms":0.0,"deadlines":0},"config":{"max_rare_drop_pp":0.5,"max_hijack":0,"max_deadline_increase":2},"baseline":{"label":"base","primary_tier":"ctx_200","primary_count":10,"primary_top1_pct":80.0,"primary_top5_pct":90.0,"primary_p50_ms":10.0,"deadlines":0,"params":{"lm_units_per_nat":0.0}},"candidates":[]}"#,
    )
    .unwrap();
    let bad_merge = Command::new(env!("CARGO_BIN_EXE_pg-train"))
        .args([
            "calibrate-weights",
            "--features",
            feat.to_str().unwrap(),
            "--min-dev",
            "10",
            "--morphlm-report",
            bad_sel.to_str().unwrap(),
            "--out-toml",
            dir.path().join("must_not_write.toml").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!bad_merge.status.success());
    assert!(!dir.path().join("must_not_write.toml").exists());
}
