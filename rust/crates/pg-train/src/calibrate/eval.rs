//! Listwise softmax NLL, analytic gradients, metrics, and non-regression gates for calibration.

use std::collections::BTreeMap;

use super::{
    CalibrationCandidate, CalibrationConfig, CalibrationMetrics, CalibrationQuery, CategoryMetrics,
    GateVerdict, WeightVector, N_WEIGHTS,
};

const RARE_CATEGORY: &str = "rare_inflected_d1";
const HIJACK_CATEGORY: &str = "vouched_hijack";

/// Compute total ranking cost for a candidate under `weights` (lower cost ranks first).
pub fn candidate_cost(c: &CalibrationCandidate, w: &WeightVector) -> f64 {
    let gate_term = c.lm_entropy.clamp(0.0, 1.0);
    let lm_gate = (1.0 - w.entropy_gate_strength * gate_term).max(0.0);
    let lm_term = w.lm_units_per_nat * lm_gate * c.lm_nll;
    if c.is_vouched {
        let scaled_edit = w.vouched_cost_scale * c.edit_cost;
        let raw_doc_bonus =
            w.doc_word_weight * c.doc_word_bonus + w.doc_recency_weight * c.doc_recency;
        return c.tier_offset + (scaled_edit - raw_doc_bonus).max(0.0) + lm_term;
    }
    c.tier_offset + c.edit_cost + w.trng_units_per_nat * c.trng_shape_nll
        - w.attested_word_weight * c.trng_attested_bonus
        - w.doc_word_weight * c.doc_word_bonus
        - w.doc_recency_weight * c.doc_recency
        + lm_term
}

/// Compute ranking cost and partial derivatives `dcost/dw_k` for one candidate.
pub fn candidate_cost_and_grad(
    c: &CalibrationCandidate,
    w: &WeightVector,
) -> (f64, [f64; N_WEIGHTS]) {
    let gate_term = c.lm_entropy.clamp(0.0, 1.0);
    let raw_gate = 1.0 - w.entropy_gate_strength * gate_term;
    let gate_active = raw_gate >= 0.0;
    let lm_gate = raw_gate.max(0.0);
    let lm_term = w.lm_units_per_nat * lm_gate * c.lm_nll;
    let lm_unit_grad = lm_gate * c.lm_nll;
    let lm_ent_grad = if gate_active {
        -w.lm_units_per_nat * gate_term * c.lm_nll
    } else {
        0.0
    };

    if c.is_vouched {
        let scaled_edit = w.vouched_cost_scale * c.edit_cost;
        let raw_doc_bonus =
            w.doc_word_weight * c.doc_word_bonus + w.doc_recency_weight * c.doc_recency;
        let doc_active = raw_doc_bonus < scaled_edit;
        let cost = c.tier_offset + (scaled_edit - raw_doc_bonus).max(0.0) + lm_term;
        let grad = [
            0.0,
            0.0,
            if doc_active { -c.doc_word_bonus } else { 0.0 },
            if doc_active { -c.doc_recency } else { 0.0 },
            lm_unit_grad,
            lm_ent_grad,
            if doc_active { c.edit_cost } else { 0.0 },
        ];
        return (cost, grad);
    }

    let cost = c.tier_offset + c.edit_cost + w.trng_units_per_nat * c.trng_shape_nll
        - w.attested_word_weight * c.trng_attested_bonus
        - w.doc_word_weight * c.doc_word_bonus
        - w.doc_recency_weight * c.doc_recency
        + lm_term;

    let grad = [
        c.trng_shape_nll,
        -c.trng_attested_bonus,
        -c.doc_word_bonus,
        -c.doc_recency,
        lm_unit_grad,
        lm_ent_grad,
        0.0,
    ];
    (cost, grad)
}

/// Compute mean listwise softmax NLL (`-ln sum_{g in gold} P(g | candidates; w)`) plus L2 shrinkage and gradients.
pub fn loss_and_grad(
    queries: &[CalibrationQuery],
    w: &WeightVector,
    cfg: &CalibrationConfig,
) -> (f64, [f64; N_WEIGHTS]) {
    if queries.is_empty() || !cfg.tau_loss.is_finite() || cfg.tau_loss <= 0.0 {
        return (f64::NAN, [0.0; N_WEIGHTS]);
    }
    let n = queries.len() as f64;
    let inv_tau = cfg.tau_loss.recip();
    let mut nll_sum = 0.0f64;
    let mut grad = [0.0f64; N_WEIGHTS];

    for q in queries {
        if q.candidates.is_empty() || !q.candidates.iter().any(|c| c.is_gold) {
            return (f64::NAN, [0.0; N_WEIGHTS]);
        }
        let mut costs = Vec::with_capacity(q.candidates.len());
        let mut cgrads = Vec::with_capacity(q.candidates.len());
        let mut max_logit = f64::NEG_INFINITY;
        let mut max_gold_logit = f64::NEG_INFINITY;

        for c in &q.candidates {
            let (cost, cg) = candidate_cost_and_grad(c, w);
            let logit = -cost * inv_tau;
            if logit > max_logit {
                max_logit = logit;
            }
            if c.is_gold && logit > max_gold_logit {
                max_gold_logit = logit;
            }
            costs.push(logit);
            cgrads.push(cg);
        }

        let all_exp: Vec<f64> = costs.iter().map(|&l| (l - max_logit).exp()).collect();
        let all_sum: f64 = all_exp.iter().sum();

        let gold_exp: Vec<f64> = q
            .candidates
            .iter()
            .zip(costs.iter())
            .map(|(c, &l)| {
                if c.is_gold {
                    (l - max_gold_logit).exp()
                } else {
                    0.0
                }
            })
            .collect();
        let gold_sum: f64 = gold_exp.iter().sum();

        let lse_all = max_logit + all_sum.ln();
        let lse_gold = max_gold_logit + gold_sum.ln();
        nll_sum += lse_all - lse_gold;

        let scale = inv_tau / n;
        for i in 0..q.candidates.len() {
            let p_all = all_exp[i] / all_sum;
            let p_gold = gold_exp[i] / gold_sum;
            // d(lse_all - lse_gold)/dcost_i = (p_gold_i - p_all_i) / tau.
            let coeff = (p_gold - p_all) * scale;
            for (g, &cg) in grad.iter_mut().zip(cgrads[i].iter()) {
                *g += coeff * cg;
            }
        }
    }

    let eff_lambda = cfg.shrinkage_lambda / n.sqrt();
    let wa = w.as_array();
    let pa = cfg.effective_prior().as_array();
    let mut reg = 0.0f64;
    for i in 0..N_WEIGHTS {
        let diff = wa[i] - pa[i];
        reg += 0.5 * eff_lambda * diff * diff;
        grad[i] += eff_lambda * diff;
    }

    (nll_sum / n + reg, grad)
}

/// Evaluate mean NLL, Top-1, Top-5, and vouched hijack rate overall and per stress category.
pub fn evaluate_queries(
    queries: &[CalibrationQuery],
    w: &WeightVector,
    tau_loss: f64,
) -> CalibrationMetrics {
    if queries.is_empty() || !tau_loss.is_finite() || tau_loss <= 0.0 {
        return CalibrationMetrics {
            n_queries: 0,
            mean_nll: 0.0,
            top1_rate: 0.0,
            top5_rate: 0.0,
            by_category: BTreeMap::new(),
        };
    }
    let inv_tau = tau_loss.recip();
    let mut total_nll = 0.0f64;
    let mut total_top1 = 0usize;
    let mut total_top5 = 0usize;
    let mut buckets: BTreeMap<String, (usize, f64, usize, usize, usize)> = BTreeMap::new();

    for q in queries {
        if q.candidates.is_empty() || !q.candidates.iter().any(|c| c.is_gold) {
            return CalibrationMetrics {
                n_queries: 0,
                mean_nll: f64::NAN,
                top1_rate: 0.0,
                top5_rate: 0.0,
                by_category: BTreeMap::new(),
            };
        }
        let mut ranked: Vec<(usize, f64, bool, bool)> = q
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| (i, candidate_cost(c, w), c.is_gold, c.is_vouched))
            .collect();
        let mut max_logit = f64::NEG_INFINITY;
        let mut max_gold = f64::NEG_INFINITY;
        for &(_, cost, is_gold, _) in &ranked {
            let l = -cost * inv_tau;
            if l > max_logit {
                max_logit = l;
            }
            if is_gold && l > max_gold {
                max_gold = l;
            }
        }
        let all_sum: f64 = ranked
            .iter()
            .map(|&(_, cost, _, _)| (-cost * inv_tau - max_logit).exp())
            .sum();
        let gold_sum: f64 = ranked
            .iter()
            .filter(|&&(_, _, is_gold, _)| is_gold)
            .map(|&(_, cost, _, _)| (-cost * inv_tau - max_gold).exp())
            .sum();
        let nll = (max_logit + all_sum.ln()) - (max_gold + gold_sum.ln());

        ranked.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let hit1 = usize::from(ranked.first().is_some_and(|r| r.2));
        let hit5 = usize::from(ranked.iter().take(5).any(|r| r.2));
        let vouched_hijack = usize::from(ranked.first().is_some_and(|r| r.3 && !r.2));

        total_nll += nll;
        total_top1 += hit1;
        total_top5 += hit5;

        let entry = buckets
            .entry(q.category.clone())
            .or_insert((0, 0.0, 0, 0, 0));
        entry.0 += 1;
        entry.1 += nll;
        entry.2 += hit1;
        entry.3 += hit5;
        entry.4 += vouched_hijack;
    }

    let n = queries.len();
    let by_category = buckets
        .into_iter()
        .map(|(k, (cnt, nll, t1, t5, hj))| {
            let d = cnt as f64;
            (
                k,
                CategoryMetrics {
                    n_queries: cnt,
                    mean_nll: nll / d,
                    top1_rate: (t1 as f64) / d,
                    top5_rate: (t5 as f64) / d,
                    vouched_hijack_rate: (hj as f64) / d,
                },
            )
        })
        .collect();

    let d = n as f64;
    CalibrationMetrics {
        n_queries: n,
        mean_nll: total_nll / d,
        top1_rate: (total_top1 as f64) / d,
        top5_rate: (total_top5 as f64) / d,
        by_category,
    }
}

/// Evaluate non-regression safety gates comparing `candidate` against `baseline` defaults.
pub(super) fn check_gates(
    baseline: &CalibrationMetrics,
    candidate: &CalibrationMetrics,
    cfg: &CalibrationConfig,
) -> Vec<GateVerdict> {
    let mut verdicts = Vec::with_capacity(2);

    match (
        baseline.by_category.get(RARE_CATEGORY),
        candidate.by_category.get(RARE_CATEGORY),
    ) {
        (Some(b), Some(c)) => {
            let drop_pp = (b.top1_rate - c.top1_rate) * 100.0;
            let passed = drop_pp <= cfg.max_rare_drop_pp + 1e-12;
            verdicts.push(GateVerdict {
                name: "rare_inflected_d1_top1_drop_pp".to_owned(),
                passed,
                skipped: false,
                value: drop_pp,
                threshold: cfg.max_rare_drop_pp,
                detail: format!(
                    "baseline={:.2}% candidate={:.2}% drop={:.2}pp",
                    b.top1_rate * 100.0,
                    c.top1_rate * 100.0,
                    drop_pp
                ),
            });
        }
        _ => verdicts.push(GateVerdict {
            name: "rare_inflected_d1_top1_drop_pp".to_owned(),
            passed: true,
            skipped: true,
            value: 0.0,
            threshold: cfg.max_rare_drop_pp,
            detail: "skipped: 0 queries in bucket".to_owned(),
        }),
    }

    match candidate.by_category.get(HIJACK_CATEGORY) {
        Some(c) => {
            let hijack_rate = c.vouched_hijack_rate;
            let passed = hijack_rate <= cfg.max_hijack_rate + 1e-12;
            verdicts.push(GateVerdict {
                name: "vouched_hijack_rate".to_owned(),
                passed,
                skipped: false,
                value: hijack_rate,
                threshold: cfg.max_hijack_rate,
                detail: format!("hijacked={:.2}% (n={})", hijack_rate * 100.0, c.n_queries),
            });
        }
        None => verdicts.push(GateVerdict {
            name: "vouched_hijack_rate".to_owned(),
            passed: true,
            skipped: true,
            value: 0.0,
            threshold: cfg.max_hijack_rate,
            detail: "skipped: 0 queries in bucket".to_owned(),
        }),
    }

    verdicts
}

/// Shrink `raw` toward `prior` by binary-searching `alpha` in `[0, 1]` until all gates pass.
pub(super) fn shrink_to_pass_gates(
    queries: &[CalibrationQuery],
    baseline: &CalibrationMetrics,
    prior: &WeightVector,
    raw: &WeightVector,
    cfg: &CalibrationConfig,
) -> (f64, WeightVector, CalibrationMetrics, Vec<GateVerdict>) {
    let base_verdicts = check_gates(baseline, baseline, cfg);
    if !base_verdicts.iter().all(|v| v.passed) {
        return (0.0, *prior, baseline.clone(), base_verdicts);
    }

    let mut lo = 0.0f64;
    let mut hi = 1.0f64;
    let mut best_w = *prior;
    let mut best_m = baseline.clone();
    let mut best_v = base_verdicts;

    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        let cand_w = prior.lerp(*raw, mid);
        let cand_m = evaluate_queries(queries, &cand_w, cfg.tau_loss);
        let cand_v = check_gates(baseline, &cand_m, cfg);
        if cand_v.iter().all(|v| v.passed) {
            lo = mid;
            best_w = cand_w;
            best_m = cand_m;
            best_v = cand_v;
        } else {
            hi = mid;
        }
    }

    (lo, best_w, best_m, best_v)
}
