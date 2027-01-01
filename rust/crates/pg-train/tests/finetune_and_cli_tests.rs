//! Numerical gradient checks, ADR 0003 freeze/anchor invariants, and end-to-end `pg-train collapse`/`finetune` CLI tests.

use std::process::Command;

use pg_morphlm::{Backend, MorphLm, Precision, ReadingInput, Workspace};
use pg_train::finetune::{
    build_morph_anchor_weights, build_root_anchor_weights, calibrate_unseen_root_bias,
    train_finetune, validate_sequences, FinetuneConfig, LrSchedule, TargetSequence, TargetToken,
    TrainableTargetModel,
};
use pg_train::pgbase1::{
    collapse_pgbase1_to_target, export_pgmlm1_bytes, validate_pgbase1, CollapseConfig,
    CollapsedTargetModel, PgMlm1Dtype, PgMlm1ExportOptions, TargetInventory, TargetMorph,
    TargetPos, TargetSlot,
};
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
