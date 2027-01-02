//! Unit tests for listwise softmax calibration, finite-difference gradients, LOLO CV, and gates.

use super::*;

struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn unit(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
}

fn synthetic_queries(
    true_w: &WeightVector,
    groups: &[&str],
    per_group: usize,
    seed: u64,
    noise_scale: f64,
) -> Vec<CalibrationQuery> {
    let mut rng = Lcg(seed);
    let mut out = Vec::new();
    for &g in groups {
        for i in 0..per_group {
            let mut cands = Vec::with_capacity(4);
            for _ in 0..4 {
                cands.push(CalibrationCandidate {
                    is_gold: false,
                    tier_offset: 0.0,
                    edit_cost: rng.range(0.5, 2.0),
                    trng_shape_nll: rng.range(8.0, 22.0),
                    trng_attested_bonus: rng.range(0.0, 3.0),
                    lm_nll: rng.range(0.5, 8.0),
                    lm_entropy: rng.range(0.0, 4.0),
                    doc_word_bonus: rng.range(0.0, 2.0),
                    doc_recency: rng.range(0.0, 1.5),
                    is_vouched: rng.unit() < 0.25,
                });
            }
            // Pick gold by lowest planted cost plus small Gumbel/uniform noise.
            let mut best_idx = 0usize;
            let mut best_cost = f64::INFINITY;
            for (ci, c) in cands.iter().enumerate() {
                let noisy = candidate_cost(c, true_w) + rng.range(-noise_scale, noise_scale);
                if noisy < best_cost {
                    best_cost = noisy;
                    best_idx = ci;
                }
            }
            cands[best_idx].is_gold = true;
            let category = if i % 5 == 0 {
                "rare_inflected_d1"
            } else {
                "ctx_200"
            };
            out.push(CalibrationQuery {
                group: g.to_owned(),
                category: category.to_owned(),
                candidates: cands,
            });
        }
    }
    out
}

#[test]
fn finite_difference_gradient_matches_analytic_across_all_weights() {
    let w = WeightVector {
        trng_units_per_nat: 0.42,
        attested_word_weight: 1.35,
        doc_word_weight: 0.78,
        doc_recency_weight: 0.55,
        lm_units_per_nat: 2.15,
        entropy_gate_strength: 0.45,
        vouched_cost_scale: 1.15,
    };
    let queries = synthetic_queries(&w, &["swh", "tur"], 12, 0x1234_5678, 0.25);
    let cfg = CalibrationConfig {
        tau_loss: 1.3,
        shrinkage_lambda: 2.5,
        min_dev_queries: 1,
        ..CalibrationConfig::default()
    };

    let (_, grad) = loss_and_grad(&queries, &w, &cfg);
    let wa = w.as_array();
    let eps = 1e-6f64;
    let mut max_err = 0.0f64;
    for i in 0..N_WEIGHTS {
        let mut plus = wa;
        let mut minus = wa;
        plus[i] += eps;
        minus[i] -= eps;
        let (lp, _) = loss_and_grad(&queries, &WeightVector::from_array_clamped(plus), &cfg);
        let (lm, _) = loss_and_grad(&queries, &WeightVector::from_array_clamped(minus), &cfg);
        let fd = (lp - lm) / (2.0 * eps);
        let err = (grad[i] - fd).abs();
        if err > max_err {
            max_err = err;
        }
        assert!(
            err < 1e-5,
            "coord {i}: analytic={} fd={fd} err={err}",
            grad[i]
        );
    }
    assert!(max_err < 1e-5);
    assert!(queries
        .iter()
        .any(|q| q.candidates.iter().any(|c| c.is_vouched)));
    assert!(queries
        .iter()
        .any(|q| q.candidates.iter().any(|c| !c.is_vouched)));
}

#[test]
fn vouched_candidate_matches_pg_service_clamped_doc_unscaled_offset_and_lm_imputation() {
    let w = WeightVector {
        trng_units_per_nat: 0.7,
        attested_word_weight: 1.5,
        doc_word_weight: 0.4,
        doc_recency_weight: 0.3,
        lm_units_per_nat: 3.0,
        entropy_gate_strength: 0.5,
        vouched_cost_scale: 1.5,
    };

    // Unclamped doc bonus + unscaled edit-2 tier_offset + LM cohort-median imputation.
    let unclamped = CalibrationCandidate {
        is_gold: true,
        tier_offset: 101.0,
        edit_cost: 2.0,
        trng_shape_nll: 15.0,
        trng_attested_bonus: 4.0,
        lm_nll: 1.5,
        lm_entropy: 0.6,
        doc_word_bonus: 1.0,
        doc_recency: 0.5,
        is_vouched: true,
    };
    let (cost, grad) = candidate_cost_and_grad(&unclamped, &w);
    let lm_gate = 1.0 - 0.5 * 0.6;
    let expected = 101.0 + (1.5 * 2.0 - (0.4 * 1.0 + 0.3 * 0.5)) + 3.0 * lm_gate * 1.5;
    assert!((cost - expected).abs() < 1e-12);
    assert_eq!(grad[0], 0.0);
    assert_eq!(grad[1], 0.0);
    assert!((grad[2] + 1.0).abs() < 1e-12);
    assert!((grad[3] + 0.5).abs() < 1e-12);
    assert!((grad[4] - lm_gate * 1.5).abs() < 1e-12);
    assert!((grad[5] + 3.0 * 0.6 * 1.5).abs() < 1e-12);
    assert!((grad[6] - 2.0).abs() < 1e-12);

    // Unscaled edit-2 tier_offset check with zero doc bonus and zero LM.
    let edit2_vouched = CalibrationCandidate {
        is_gold: true,
        tier_offset: 101.0,
        edit_cost: 2.0,
        is_vouched: true,
        ..CalibrationCandidate::default()
    };
    assert!((candidate_cost(&edit2_vouched, &w) - 104.0).abs() < 1e-12);

    // Negative tier_offset rejected by validate_queries.
    let bad_tier = vec![CalibrationQuery {
        group: "swh".to_owned(),
        category: "ctx_200".to_owned(),
        candidates: vec![CalibrationCandidate {
            is_gold: true,
            tier_offset: -1.0,
            ..CalibrationCandidate::default()
        }],
    }];
    assert!(matches!(
        validate_queries(&bad_tier),
        Err(CalibrationError::InvalidQuery(_))
    ));

    // Clamped doc bonus (raw_doc_bonus > scaled_edit): doc & vouched_scale grads become 0, LM grads remain active.
    let clamped = CalibrationCandidate {
        is_gold: true,
        tier_offset: 0.0,
        edit_cost: 1.0,
        doc_word_bonus: 10.0,
        doc_recency: 2.0,
        lm_nll: 2.0,
        lm_entropy: 0.4,
        is_vouched: true,
        ..CalibrationCandidate::default()
    };
    let (clamped_cost, clamped_grad) = candidate_cost_and_grad(&clamped, &w);
    let clamped_lm_gate = 1.0 - 0.5 * 0.4;
    assert!((clamped_cost - 3.0 * clamped_lm_gate * 2.0).abs() < 1e-12);
    assert_eq!(clamped_grad[2], 0.0);
    assert_eq!(clamped_grad[3], 0.0);
    assert_eq!(clamped_grad[6], 0.0);
    assert!((clamped_grad[4] - clamped_lm_gate * 2.0).abs() < 1e-12);
    assert!((clamped_grad[5] + 3.0 * 0.4 * 2.0).abs() < 1e-12);

    // Finite-difference check on both unclamped and clamped vouched candidates across all 7 weights.
    let eps = 1e-6;
    for (tag, cand) in [("unclamped", &unclamped), ("clamped", &clamped)] {
        let (_, analytic) = candidate_cost_and_grad(cand, &w);
        let base = w.as_array();
        for k in 0..N_WEIGHTS {
            let mut wp = base;
            let mut wm = base;
            wp[k] += eps;
            wm[k] -= eps;
            let fd = (candidate_cost(cand, &WeightVector::from_array_clamped(wp))
                - candidate_cost(cand, &WeightVector::from_array_clamped(wm)))
                / (2.0 * eps);
            assert!(
                (analytic[k] - fd).abs() < 1e-6,
                "{tag} weight {k}: analytic {} vs fd {fd}",
                analytic[k]
            );
        }
    }

    // At raw_gate == 0.0 (entropy_gate_strength=1.0, clamped H_norm=1.0), left subgradient stays non-zero.
    let w_full_gate = WeightVector {
        entropy_gate_strength: 1.0,
        ..w
    };
    let g_cand = CalibrationCandidate {
        is_vouched: false,
        lm_entropy: 50.0,
        lm_nll: 2.0,
        ..unclamped
    };
    let (_, g_grad) = candidate_cost_and_grad(&g_cand, &w_full_gate);
    assert!(
        g_grad[5] < 0.0,
        "expected left subgradient < 0, got {}",
        g_grad[5]
    );
}

#[test]
fn vouched_hijack_gate_counts_only_vouched_non_gold_winners_and_marks_skipped() {
    let w = WeightVector::default();
    let queries = vec![
        // Non-vouched distractor wins -> NOT a vouched hijack.
        CalibrationQuery {
            group: "g1".to_owned(),
            category: "vouched_hijack".to_owned(),
            candidates: vec![
                CalibrationCandidate {
                    is_gold: true,
                    edit_cost: 2.0,
                    ..CalibrationCandidate::default()
                },
                CalibrationCandidate {
                    is_gold: false,
                    edit_cost: 1.0,
                    is_vouched: false,
                    ..CalibrationCandidate::default()
                },
            ],
        },
        // Vouched distractor wins -> vouched hijack.
        CalibrationQuery {
            group: "g1".to_owned(),
            category: "vouched_hijack".to_owned(),
            candidates: vec![
                CalibrationCandidate {
                    is_gold: true,
                    edit_cost: 2.0,
                    ..CalibrationCandidate::default()
                },
                CalibrationCandidate {
                    is_gold: false,
                    edit_cost: 1.0,
                    is_vouched: true,
                    ..CalibrationCandidate::default()
                },
            ],
        },
    ];
    let m = evaluate_queries(&queries, &w, 1.0);
    let bucket = m.by_category.get("vouched_hijack").unwrap();
    assert!((bucket.vouched_hijack_rate - 0.5).abs() < 1e-12);
    assert!((bucket.top1_rate - 0.0).abs() < 1e-12);

    let verdicts = eval::check_gates(&m, &m, &CalibrationConfig::default());
    assert!(verdicts[0].skipped && verdicts[0].passed);
    assert!(!verdicts[1].skipped && !verdicts[1].passed);
}

#[test]
fn v1_only_metadata_query_and_toml_sanitization() {
    let parsed: CalibrationQuery = serde_json::from_str(
        r#"{"schema":"pangloss.speller_bench.features/v1","query_id":"q1","word":"tok","lang":"swh","candidates":[{"is_gold":true,"edit_cost":1.0},{"is_gold":false,"edit_cost":2.0}]}"#,
    )
    .unwrap();
    assert_eq!(parsed.group, "swh");

    let planted = WeightVector::default();
    let queries = synthetic_queries(&planted, &["swh", "tur"], 30, 99, 0.2);
    let cfg = CalibrationConfig {
        min_dev_queries: 20,
        v1_only: true,
        language: "   ".to_owned(),
        ..CalibrationConfig::default()
    };
    let report = calibrate_weights(&queries, &cfg).unwrap();
    assert_eq!(report.language, "default");
    assert_eq!(report.calibrated_weights.lm_units_per_nat, 0.0);
    assert_eq!(report.calibrated_weights.entropy_gate_strength, 0.0);
    assert!(
        report.calibrated_weights.doc_recency_weight > 0.0,
        "expected --v1-only to tune active v1 doc_recency_weight, got {}",
        report.calibrated_weights.doc_recency_weight
    );

    let neg_zero = WeightVector {
        doc_recency_weight: -0.0,
        entropy_gate_strength: -0.0,
        ..WeightVector::default()
    };
    let toml = neg_zero.to_suggest_weights_toml("  ", Some("line1\nline2\rline3"));
    assert!(toml.contains("language = \"default\""));
    assert!(toml.contains("# calibration fallback_reason = line1 line2 line3"));
    assert!(!toml.contains("-0.000000"));
}

#[test]
fn recovers_planted_weights_and_lifts_lolo_top1_within_bounds() {
    let planted = WeightVector {
        trng_units_per_nat: 0.9,
        attested_word_weight: 2.4,
        doc_word_weight: 1.8,
        doc_recency_weight: 1.2,
        lm_units_per_nat: 4.5,
        entropy_gate_strength: 0.55,
        vouched_cost_scale: 0.65,
    };
    let queries = synthetic_queries(&planted, &["swh", "tur", "tam"], 60, 0xdead_c0de, 0.15);
    let bad_prior = WeightVector {
        trng_units_per_nat: 0.02,
        attested_word_weight: 0.1,
        doc_word_weight: 0.0,
        doc_recency_weight: 0.0,
        lm_units_per_nat: 0.05,
        entropy_gate_strength: 0.0,
        vouched_cost_scale: 1.8,
    };
    let cfg = CalibrationConfig {
        shrinkage_lambda: 0.05,
        min_dev_queries: 50,
        max_rare_drop_pp: 1.0,
        max_iters: 600,
        learning_rate: 0.08,
        run_lolo: true,
        prior: bad_prior,
        language: "mul".to_owned(),
        ..CalibrationConfig::default()
    };

    let report = calibrate_weights(&queries, &cfg).unwrap();
    assert!(report.fallback_reason.is_none());
    assert!(report.gates_passed);
    assert!(report.calibrated_weights.validate().is_ok());

    let lolo = report.lolo.as_ref().expect("LOLO report present");
    assert_eq!(lolo.folds.len(), 3);
    assert!(
        lolo.delta_top1_pp > 10.0,
        "expected substantial LOLO Top-1 lift, got {:.2}pp",
        lolo.delta_top1_pp
    );
    assert!(
        lolo.delta_mean_nll < -0.5,
        "expected substantial LOLO NLL drop, got {:.3}",
        lolo.delta_mean_nll
    );
    assert!(
        report.calibrated_weights.lm_units_per_nat > 1.5,
        "lm_units_per_nat={}",
        report.calibrated_weights.lm_units_per_nat
    );
    assert!(
        report.calibrated_weights.attested_word_weight > 0.8,
        "attested_word_weight={}",
        report.calibrated_weights.attested_word_weight
    );
    assert!(
        report.calibrated_weights.doc_word_weight > 0.5,
        "doc_word_weight={}",
        report.calibrated_weights.doc_word_weight
    );
    assert!(
        report.calibrated_weights.vouched_cost_scale <= bad_prior.vouched_cost_scale,
        "vouched_cost_scale={}",
        report.calibrated_weights.vouched_cost_scale
    );
}

#[test]
fn insufficient_dev_samples_falls_back_to_defaults() {
    let w = WeightVector::default();
    let queries = synthetic_queries(&w, &["swh"], 10, 7, 0.1);
    let cfg = CalibrationConfig {
        min_dev_queries: 50,
        ..CalibrationConfig::default()
    };
    let report = calibrate_weights(&queries, &cfg).unwrap();
    assert_eq!(
        report.fallback_reason.as_deref(),
        Some("insufficient_dev_samples")
    );
    assert_eq!(report.calibrated_weights, cfg.prior);
    assert_eq!(report.shrink_alpha, 0.0);
    assert!(report.lolo.is_none());
}

#[test]
fn rare_inflected_regression_triggers_shrinkage_toward_prior() {
    let mut queries = Vec::new();
    // 120 ctx_200 queries pull lm_units_per_nat past 1.2 (above the 0.50 rare flip point).
    for i in 0..120 {
        queries.push(CalibrationQuery {
            group: if i % 2 == 0 { "g1" } else { "g2" }.to_owned(),
            category: "ctx_200".to_owned(),
            candidates: vec![
                CalibrationCandidate {
                    is_gold: true,
                    edit_cost: 1.0,
                    lm_nll: 0.0,
                    ..CalibrationCandidate::default()
                },
                CalibrationCandidate {
                    is_gold: false,
                    edit_cost: 0.5,
                    lm_nll: 2.0,
                    ..CalibrationCandidate::default()
                },
            ],
        });
    }
    // 2 rare_inflected_d1 queries win at default lm_units_per_nat=0.35 but flip above 0.50.
    for i in 0..2 {
        queries.push(CalibrationQuery {
            group: if i % 2 == 0 { "g1" } else { "g2" }.to_owned(),
            category: "rare_inflected_d1".to_owned(),
            candidates: vec![
                CalibrationCandidate {
                    is_gold: true,
                    edit_cost: 1.0,
                    lm_nll: 4.0,
                    ..CalibrationCandidate::default()
                },
                CalibrationCandidate {
                    is_gold: false,
                    edit_cost: 3.0,
                    lm_nll: 0.0,
                    ..CalibrationCandidate::default()
                },
            ],
        });
    }

    let cfg = CalibrationConfig {
        min_dev_queries: 10,
        shrinkage_lambda: 0.0,
        max_rare_drop_pp: 0.5,
        max_iters: 400,
        learning_rate: 0.1,
        run_lolo: false,
        ..CalibrationConfig::default()
    };
    let report = calibrate_weights(&queries, &cfg).unwrap();
    assert!(report.gates_passed);
    assert!(
        report.raw_weights.lm_units_per_nat > 0.5,
        "expected raw lm_units_per_nat > 0.5, got {}",
        report.raw_weights.lm_units_per_nat
    );
    assert!(
        report.shrink_alpha < 1.0,
        "expected shrinkage alpha < 1.0, got {}",
        report.shrink_alpha
    );
    assert!(report.calibrated_weights.lm_units_per_nat <= 0.5001);
    assert!(matches!(
        report.fallback_reason.as_deref(),
        Some("gate_shrinkage") | Some("gate_fallback_to_default")
    ));
}

#[test]
fn vouched_hijack_violation_triggers_shrinkage_or_fallback() {
    let mut queries = Vec::new();
    // 50 ctx_200 queries encouraging lower vouched_cost_scale.
    for i in 0..50 {
        queries.push(CalibrationQuery {
            group: if i % 2 == 0 { "g1" } else { "g2" }.to_owned(),
            category: "ctx_200".to_owned(),
            candidates: vec![
                CalibrationCandidate {
                    is_gold: true,
                    edit_cost: 1.5,
                    is_vouched: true,
                    ..CalibrationCandidate::default()
                },
                CalibrationCandidate {
                    is_gold: false,
                    edit_cost: 1.0,
                    is_vouched: false,
                    ..CalibrationCandidate::default()
                },
            ],
        });
    }
    // 10 vouched_hijack queries where lower vouched_cost_scale lets distractor hijack gold.
    for i in 0..10 {
        queries.push(CalibrationQuery {
            group: if i % 2 == 0 { "g1" } else { "g2" }.to_owned(),
            category: "vouched_hijack".to_owned(),
            candidates: vec![
                CalibrationCandidate {
                    is_gold: true,
                    edit_cost: 0.9,
                    is_vouched: false,
                    ..CalibrationCandidate::default()
                },
                CalibrationCandidate {
                    is_gold: false,
                    edit_cost: 1.2,
                    is_vouched: true,
                    ..CalibrationCandidate::default()
                },
            ],
        });
    }

    let cfg = CalibrationConfig {
        min_dev_queries: 10,
        shrinkage_lambda: 0.0,
        max_hijack_rate: 0.01,
        max_iters: 300,
        learning_rate: 0.1,
        run_lolo: false,
        ..CalibrationConfig::default()
    };
    let report = calibrate_weights(&queries, &cfg).unwrap();
    assert!(report.gates_passed);
    assert!(report.shrink_alpha < 1.0);
    assert!(report.calibrated_weights.vouched_cost_scale >= 0.74);
}

#[test]
fn suggest_weights_toml_contains_all_required_v1_sections() {
    let w = WeightVector::default();
    let toml = w.to_suggest_weights_toml("swh", None);
    for section in [
        "format = \"pangloss-suggest-weights/v1\"",
        "language = \"swh\"",
        "[edit]",
        "[variant]",
        "[tier]",
        "[wordlist]",
        "[frequency]",
        "[keyboard]",
        "[morphlm]",
        "vouched_cost_scale =",
        "units_per_nat =",
        "attested_word_weight =",
        "doc_word_weight =",
        "doc_recency_weight =",
        "lm_units_per_nat =",
        "affix_weight = 0.000000",
        "bayes_lift_alpha = 0.000000",
        "entropy_gate_strength =",
        "temperature = 1.000000",
    ] {
        assert!(toml.contains(section), "missing {section:?} in:\n{toml}");
    }
    assert!(
        !toml.contains("# doc_recency_weight ="),
        "doc_recency_weight must be emitted actively under [frequency]:\n{toml}"
    );
    let freq_idx = toml.find("[frequency]").unwrap();
    let kbd_idx = toml.find("[keyboard]").unwrap();
    let freq_section = &toml[freq_idx..kbd_idx];
    assert!(
        freq_section.contains("doc_recency_weight ="),
        "doc_recency_weight missing from [frequency] section:\n{freq_section}"
    );

    let extra = MorphLmParams {
        lm_units_per_nat: 9.0,
        affix_weight: Some(0.35),
        bayes_lift_alpha: Some(0.25),
        entropy_gate_strength: Some(0.9),
        temperature: Some(1.2),
    };
    let merged = WeightVector::default().to_suggest_weights_toml_with_morphlm(
        "swh",
        None,
        Some(&extra),
        true,
    );
    assert!(merged.contains("affix_weight = 0.350000"));
    assert!(merged.contains("bayes_lift_alpha = 0.250000"));
    assert!(merged.contains("temperature = 1.200000"));
    assert!(merged.contains("lm_units_per_nat = 0.350000"));

    let v1_toml =
        WeightVector::default().to_suggest_weights_toml_with_morphlm("swh", None, None, false);
    assert!(!v1_toml.contains("[morphlm]"));
    assert!(v1_toml.contains("# lm_units_per_nat ="));
    assert!(v1_toml.contains("# entropy_gate_strength ="));
}

#[test]
fn entropy_gate_matches_pg_service_linear_clamp_and_finite_diff_gradient() {
    let w = WeightVector {
        trng_units_per_nat: 0.0,
        attested_word_weight: 0.0,
        doc_word_weight: 0.0,
        doc_recency_weight: 0.0,
        lm_units_per_nat: 2.0,
        entropy_gate_strength: 0.6,
        vouched_cost_scale: 1.0,
    };
    for (h_in, expected_h_norm) in [(-0.25, 0.0), (0.0, 0.0), (0.5, 0.5), (1.0, 1.0), (2.5, 1.0)] {
        let c = CalibrationCandidate {
            is_gold: true,
            edit_cost: 1.0,
            lm_nll: 3.0,
            lm_entropy: h_in,
            ..CalibrationCandidate::default()
        };
        let expected_gate = (1.0 - w.entropy_gate_strength * expected_h_norm).clamp(0.0, 1.0);
        let expected_cost = 1.0 + w.lm_units_per_nat * expected_gate * c.lm_nll;
        let (cost, grad) = candidate_cost_and_grad(&c, &w);
        assert!(
            (cost - expected_cost).abs() < 1e-12,
            "h_in={h_in}: got {cost}, expected {expected_cost}"
        );
        assert!((candidate_cost(&c, &w) - expected_cost).abs() < 1e-12);

        let eps = 1e-6;
        let mut wp = w;
        wp.entropy_gate_strength += eps;
        let mut wm = w;
        wm.entropy_gate_strength -= eps;
        let fd = (candidate_cost(&c, &wp) - candidate_cost(&c, &wm)) / (2.0 * eps);
        assert!(
            (grad[5] - fd).abs() < 1e-7,
            "h_in={h_in}: analytic grad {} vs fd {fd}",
            grad[5]
        );
    }
}

#[test]
fn features_v1_end_to_end_ingest_summary_calibrate_and_toml() {
    let mut jsonl = String::new();
    for i in 0..30 {
        let h_gold = 0.1 + 0.01 * ((i % 5) as f64);
        let h_bad = 0.6 + 0.02 * ((i % 4) as f64);
        let row = serde_json::json!({
            "schema": "pangloss.speller_bench.features/v1",
            "lang": "isl",
            "category": if i < 24 { "ctx_200" } else { "rare_inflected_d1" },
            "case_index": i,
            "query": "hæfilegleik",
            "gold": "hæfilegleika",
            "weights": { "language": "default" },
            "candidates": [
                {
                    "is_gold": true,
                    "is_vouched": false,
                    "edit_cost": 1.0,
                    "trng_shape_nll": 1.2,
                    "trng_attested_bonus": 0.9,
                    "lm_nll": 0.5,
                    "lm_entropy": h_gold,
                    "doc_word_bonus": 0.4,
                    "doc_recency": 0.85
                },
                {
                    "is_gold": false,
                    "is_vouched": true,
                    "edit_cost": 1.0,
                    "trng_shape_nll": 4.0,
                    "trng_attested_bonus": 0.1,
                    "lm_nll": 3.5,
                    "lm_entropy": h_bad,
                    "doc_word_bonus": 0.0,
                    "doc_recency": 0.05
                }
            ]
        });
        jsonl.push_str(&row.to_string());
        jsonl.push('\n');
    }

    let (queries, ingest) = parse_queries_jsonl(&jsonl, None).unwrap();
    assert_eq!(queries.len(), 30);
    assert!(queries.iter().all(|q| q.group == "isl"));
    assert_eq!(ingest.features_v1_rows, 30);
    assert_eq!(ingest.direct_rows, 0);
    assert_eq!(ingest.skipped_no_gold_rows, 0);
    assert_eq!(ingest.total_candidates, 60);
    assert_eq!(ingest.nonzero_trng_shape_nll, 60);
    assert_eq!(ingest.nonzero_trng_attested_bonus, 60);
    assert_eq!(ingest.nonzero_lm_nll, 60);
    assert_eq!(ingest.nonzero_lm_entropy, 60);
    assert_eq!(ingest.nonzero_doc_word_bonus, 30);
    assert_eq!(ingest.nonzero_doc_recency, 60);
    assert_eq!(ingest.vouched_candidates, 30);

    let cfg = CalibrationConfig {
        min_dev_queries: 20,
        language: "isl".to_owned(),
        run_lolo: false,
        ..CalibrationConfig::default()
    };
    let report = calibrate_weights(&queries, &cfg).unwrap();
    assert!(report.gates_passed);
    let w = report.calibrated_weights;
    assert!(w.validate().is_ok());
    assert!(w.doc_recency_weight > 0.0);

    let toml = w.to_suggest_weights_toml(&report.language, report.fallback_reason.as_deref());
    assert!(toml.contains("language = \"isl\""));
    assert!(toml.contains(&format!("doc_recency_weight = {:.6}", w.doc_recency_weight)));
    assert!(!toml.contains("# doc_recency_weight ="));
}

#[test]
fn ingest_direct_calibration_query_backward_compat_and_denies_unknown_candidate_fields() {
    let ok_line = r#"{"group":"swh","category":"ctx_200","candidates":[{"is_gold":true,"edit_cost":1.0,"trng_shape_nll":3.5,"is_vouched":true},{"is_gold":false,"edit_cost":2.0,"lm_nll":1.2}]}"#;
    let (q, summary) = parse_query_line(ok_line, None).unwrap();
    assert_eq!(q.group, "swh");
    assert_eq!(q.category, "ctx_200");
    assert_eq!(summary.direct_rows, 1);
    assert_eq!(summary.features_v1_rows, 0);
    assert_eq!(summary.total_candidates, 2);
    assert_eq!(summary.nonzero_trng_shape_nll, 1);
    assert_eq!(summary.nonzero_lm_nll, 1);
    assert_eq!(summary.vouched_candidates, 1);

    let bad_line =
        r#"{"group":"swh","candidates":[{"is_gold":true,"edit_cost":1.0,"unexpected_field":99}]}"#;
    let err = parse_query_line(bad_line, None).unwrap_err();
    assert!(matches!(err, CalibrationError::InvalidInput(_)));
    assert!(err.to_string().contains("unknown field"));
}

#[test]
fn ingest_features_v1_maps_signals_without_conflating_log_prob() {
    let no_raw = r#"{
        "schema": "pangloss.speller_bench.features/v1",
        "mode": "contextual",
        "case_index": 7,
        "category": "ctx_200",
        "query": "katab",
        "gold": "kitab",
        "left_ctx": ["the"],
        "right_ctx": ["is"],
        "lm_units_per_nat": 0.25,
        "trng_loaded": true,
        "morphlm_loaded": true,
        "elapsed_ms": 12.4,
        "complete": true,
        "stop_reason": null,
        "limits": [],
        "screen_state": "used",
        "status": "ok",
        "max_edits_applied": 2,
        "candidates_tried": 50,
        "verified": 4,
        "screened_out": 46,
        "candidates_made": 50,
        "counts_loaded": true,
        "scoring_basis": {"training_shape": true, "word_counts": true, "document_shape": false, "document_words": false, "morph_lm": true},
        "weights": {"language": "tur", "sha": "abc123"},
        "gold_rank": 1,
        "candidate_count": 2,
        "decoy": false,
        "candidates": [
            {"rank": 1, "word": "kitab", "is_gold": true, "kind": "edit", "edits": 1, "cost": 1.25, "origin": "wordlist", "log_prob": -4.2, "script_changes": 0, "reading_count": 1, "analyses": [{"morphs": [{"form": "kitab", "gloss": "book"}]}]},
            {"rank": 2, "word": "katap", "is_gold": false, "kind": "edit", "edits": 2, "origin": "grammar", "log_prob": -9.8}
        ]
    }"#;
    let (q, s) = parse_query_line(no_raw, None).unwrap();
    assert_eq!(q.group, "tur");
    assert_eq!(q.category, "ctx_200");
    assert_eq!(s.features_v1_rows, 1);
    assert_eq!(s.direct_rows, 0);
    assert_eq!(s.vouched_candidates, 1);
    assert_eq!(s.nonzero_trng_shape_nll, 0);
    assert_eq!(s.nonzero_lm_nll, 0);
    assert!(q.candidates[0].is_vouched);
    assert!((q.candidates[0].edit_cost - 1.0).abs() < 1e-12);
    assert_eq!(q.candidates[0].trng_shape_nll, 0.0);
    assert_eq!(q.candidates[0].lm_nll, 0.0);
    assert!(!q.candidates[1].is_vouched);
    assert!((q.candidates[1].edit_cost - 2.0).abs() < 1e-12);

    // `fieldworks` is vouched; ranked `cost` is never used as `edit_cost`.
    let fw_and_cost = r#"{
        "schema": "pangloss.speller_bench.features/v1",
        "weights": {"language": "swh"},
        "candidates": [
            {"is_gold": true, "edits": 2, "cost": 105.0, "origin": "fieldworks"},
            {"is_gold": false, "edits": 1, "cost": 42.0, "origin": "grammar"}
        ]
    }"#;
    let (qf, sf) = parse_query_line(fw_and_cost, None).unwrap();
    assert!(qf.candidates[0].is_vouched);
    assert!((qf.candidates[0].edit_cost - 2.0).abs() < 1e-12);
    assert!(!qf.candidates[1].is_vouched);
    assert!((qf.candidates[1].edit_cost - 1.0).abs() < 1e-12);
    assert_eq!(sf.vouched_candidates, 1);

    // Missing both edit_cost and edits must fail loudly (never fall back to cost).
    let missing_edit = r#"{
        "schema": "pangloss.speller_bench.features/v1",
        "candidates": [{"is_gold": true, "cost": 105.0}]
    }"#;
    let err = parse_query_line(missing_edit, None).unwrap_err();
    assert!(matches!(err, CalibrationError::InvalidInput(_)));
    assert!(err.to_string().contains("missing both edit_cost and edits"));

    let with_raw = r#"{
        "schema": "pangloss.speller_bench.features/v1",
        "category": "rare_inflected_d1",
        "weights": {"language": "default", "sha": "000"},
        "candidates": [
            {"is_gold": true, "edit_cost": 0.9, "cost": 1.8, "edits": 1, "is_vouched": false, "origin": "wordlist", "trng_shape_nll": 5.5, "trng_attested_bonus": 1.2, "lm_nll": 2.3, "lm_entropy": 0.7, "doc_word_bonus": 0.4, "doc_recency": 0.8},
            {"is_gold": false, "cost": 1.5, "edits": 1}
        ]
    }"#;
    let (qr, sr) = parse_query_line(with_raw, None).unwrap();
    assert_eq!(qr.group, "default");
    assert!(!qr.candidates[0].is_vouched);
    assert!((qr.candidates[0].edit_cost - 0.9).abs() < 1e-12);
    assert!((qr.candidates[0].trng_shape_nll - 5.5).abs() < 1e-12);
    assert!((qr.candidates[0].trng_attested_bonus - 1.2).abs() < 1e-12);
    assert!((qr.candidates[0].lm_nll - 2.3).abs() < 1e-12);
    assert!((qr.candidates[0].lm_entropy - 0.7).abs() < 1e-12);
    assert!((qr.candidates[0].doc_word_bonus - 0.4).abs() < 1e-12);
    assert!((qr.candidates[0].doc_recency - 0.8).abs() < 1e-12);
    assert_eq!(sr.nonzero_trng_shape_nll, 1);
    assert_eq!(sr.nonzero_trng_attested_bonus, 1);
    assert_eq!(sr.nonzero_lm_nll, 1);
    assert_eq!(sr.nonzero_lm_entropy, 1);
    assert_eq!(sr.nonzero_doc_word_bonus, 1);
    assert_eq!(sr.nonzero_doc_recency, 1);
    assert_eq!(sr.vouched_candidates, 0);
}

#[test]
fn ingest_group_override_priority_and_unknown_schema_rejection() {
    let base = r#"{"schema":"pangloss.speller_bench.features/v1","group":"row_g","lang":"row_l","weights":{"language":"w_lang"},"candidates":[{"is_gold":true,"edits":1}]}"#;
    assert_eq!(
        parse_query_line(base, Some("cli_g")).unwrap().0.group,
        "cli_g"
    );
    assert_eq!(
        parse_query_line(base, Some("   ")).unwrap().0.group,
        "row_g"
    );
    assert_eq!(parse_query_line(base, None).unwrap().0.group, "row_g");

    let no_group = r#"{"schema":"pangloss.speller_bench.features/v1","lang":"row_l","weights":{"language":"w_lang"},"candidates":[{"is_gold":true,"edits":1}]}"#;
    assert_eq!(parse_query_line(no_group, None).unwrap().0.group, "row_l");

    let only_w_lang = r#"{"schema":"pangloss.speller_bench.features/v1","weights":{"language":"isl"},"candidates":[{"is_gold":true,"edits":1}]}"#;
    assert_eq!(parse_query_line(only_w_lang, None).unwrap().0.group, "isl");

    let default_w_lang = r#"{"schema":"pangloss.speller_bench.features/v1","weights":{"language":"default"},"candidates":[{"is_gold":true,"edits":1}]}"#;
    assert_eq!(
        parse_query_line(default_w_lang, None).unwrap().0.group,
        "default"
    );

    // Direct query: override fills omitted group; whitespace-only group fails.
    let direct_no_group = r#"{"candidates":[{"is_gold":true,"edit_cost":1.0}]}"#;
    assert_eq!(
        parse_query_line(direct_no_group, Some("  ceb  "))
            .unwrap()
            .0
            .group,
        "ceb"
    );
    let direct_padded = r#"{"group":"  isl  ","candidates":[{"is_gold":true,"edit_cost":1.0}]}"#;
    assert_eq!(
        parse_query_line(direct_padded, None).unwrap().0.group,
        "isl"
    );
    let direct_blank = r#"{"group":"   ","candidates":[{"is_gold":true,"edit_cost":1.0}]}"#;
    assert!(matches!(
        parse_query_line(direct_blank, None).unwrap_err(),
        CalibrationError::InvalidInput(_)
    ));

    // Unknown, null, and non-string schema values rejected.
    for bad_schema in [
        r#"{"schema":"pangloss.speller_bench.features/v2","candidates":[{"is_gold":true,"edits":1}]}"#,
        r#"{"schema":null,"candidates":[{"is_gold":true,"edits":1}]}"#,
        r#"{"schema":123,"candidates":[{"is_gold":true,"edits":1}]}"#,
    ] {
        let err = parse_query_line(bad_schema, None).unwrap_err();
        assert!(matches!(err, CalibrationError::InvalidInput(_)));
    }

    // Negative and non-finite feature values rejected.
    for bad_val in [
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edit_cost":-0.1}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edits":1,"lm_nll":-1.0}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edits":1,"trng_shape_nll":-0.01}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edits":1,"trng_attested_bonus":-1.0}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edits":1,"lm_entropy":-0.2}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edits":1,"doc_word_bonus":-0.5}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edits":1,"doc_recency":-0.5}]}"#,
        r#"{"schema":"pangloss.speller_bench.features/v1","candidates":[{"is_gold":true,"edit_cost":1e999}]}"#,
    ] {
        let err = parse_query_line(bad_val, None).unwrap_err();
        assert!(
            matches!(err, CalibrationError::InvalidInput(_)),
            "expected InvalidInput for {bad_val}"
        );
    }
}

#[test]
fn ingest_multi_file_lolo_calibration_skips_no_gold_features_v1_rows() {
    let make_jsonl = || {
        let mut s = String::new();
        // One gold_rank: null row (zero is_gold candidates) + one empty candidates row.
        s.push_str(
            r#"{"schema":"pangloss.speller_bench.features/v1","category":"ctx_200","gold_rank":null,"candidates":[{"is_gold":false,"edits":1}]}"#,
        );
        s.push('\n');
        s.push_str(
            r#"{"schema":"pangloss.speller_bench.features/v1","category":"ctx_200","gold_rank":null,"candidates":[]}"#,
        );
        s.push('\n');
        for i in 0..30 {
            let line = format!(
                r#"{{"schema":"pangloss.speller_bench.features/v1","category":"ctx_200","weights":{{"language":"default"}},"candidates":[{{"is_gold":true,"edits":1,"cost":101.0,"lm_nll":0.2,"trng_shape_nll":{:.2}}},{{"is_gold":false,"edits":1,"cost":100.5,"lm_nll":4.0,"trng_shape_nll":{:.2}}}]}}"#,
                5.0 + (i % 3) as f64,
                14.0 + (i % 4) as f64,
            );
            s.push_str(&line);
            s.push('\n');
        }
        s
    };

    let (mut all, mut summary) = parse_queries_jsonl(&make_jsonl(), Some("swh")).unwrap();
    let (tur_q, tur_s) = parse_queries_jsonl(&make_jsonl(), Some("tur")).unwrap();
    summary.merge(&tur_s);
    all.extend(tur_q);
    assert_eq!(summary.features_v1_rows, 60);
    assert_eq!(summary.skipped_no_gold_rows, 4);
    assert_eq!(summary.direct_rows, 0);
    assert_eq!(summary.nonzero_lm_nll, 120);
    assert_eq!(summary.nonzero_trng_shape_nll, 120);

    let cfg = CalibrationConfig {
        min_dev_queries: 20,
        run_lolo: true,
        shrinkage_lambda: 0.1,
        ..CalibrationConfig::default()
    };
    let report = calibrate_weights(&all, &cfg).unwrap();
    let lolo = report.lolo.as_ref().expect("2-group LOLO present");
    assert_eq!(lolo.folds.len(), 2);
    assert_eq!(lolo.folds[0].group, "swh");
    assert_eq!(lolo.folds[1].group, "tur");
    assert!(report.gates_passed);
}
