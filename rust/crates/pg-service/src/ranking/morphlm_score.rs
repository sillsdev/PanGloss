//! Pure scoring math and configuration for `PGMLM1` candidate reranking.

/// Cap on individual candidate LM NLLs (or post-shift deltas, in nats) so `max_frequency_swing()` is finite.
pub(super) const MAX_LM_NATS: f64 = 20.0;
/// Cap on per-candidate raw affix-head BCE NLL (nats) for single-candidate `score_suggest` bounds.
pub(super) const MAX_AFFIX_NATS: f64 = 200.0;
/// Fallback OOV root NLL (nats) when `root_logits` is empty or degenerate.
pub(super) const MAX_OOV_ROOT_NLL: f64 = 12.0;

/// Optional `PGMLM1` scoring knobs; `Default` matches exact S0 behavior (pos+root only, T=1, no gating/lift).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MorphLmScoringConfig {
    /// Multiplier on candidate affix-head NLL (`excl_logits` + `rep_logits`); `0.0` skips affix heads.
    pub affix_weight: f64,
    /// Bayes context-lift coefficient in `[0.0, 1.0]` subtracting `alpha * shape_nll` (blended `TRNG` + document word-shape NLL).
    pub bayes_lift_alpha: f64,
    /// Predictive entropy gate strength in `[0.0, 1.0]`; scales LM weight by `(1.0 - s * H_norm)`.
    pub entropy_gate_strength: f64,
    /// Logit softmax/BCE temperature (`> 0.0`); `1.0` leaves logits unscaled.
    pub temperature: f64,
}

impl Default for MorphLmScoringConfig {
    fn default() -> Self {
        Self {
            affix_weight: 0.0,
            bayes_lift_alpha: 0.0,
            entropy_gate_strength: 0.0,
            temperature: 1.0,
        }
    }
}

impl MorphLmScoringConfig {
    /// Clamps and sanitizes all knobs deterministically (non-finite or invalid `T <= 0` reset safely).
    pub fn sanitized(self) -> Self {
        let affix_weight = if self.affix_weight.is_finite() && self.affix_weight > 0.0 {
            self.affix_weight
        } else {
            0.0
        };
        let bayes_lift_alpha = if self.bayes_lift_alpha.is_finite() {
            self.bayes_lift_alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let entropy_gate_strength = if self.entropy_gate_strength.is_finite() {
            self.entropy_gate_strength.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let temperature = if inv_temperature(self.temperature).is_some() {
            self.temperature
        } else {
            1.0
        };
        Self {
            affix_weight,
            bayes_lift_alpha,
            entropy_gate_strength,
            temperature,
        }
    }

    /// True when all knobs match exact S0 defaults.
    pub fn is_s0_default(&self) -> bool {
        self.affix_weight == 0.0
            && self.bayes_lift_alpha == 0.0
            && self.entropy_gate_strength == 0.0
            && self.temperature == 1.0
    }

    /// Finite upper bound (nats) for single-candidate `score_suggest` (`MAX_LM_NATS` under S0).
    pub(super) fn single_candidate_max_nats(&self) -> f64 {
        let base = MAX_LM_NATS * (1.0 + self.bayes_lift_alpha);
        if self.affix_weight > 0.0 {
            base + self.affix_weight * MAX_AFFIX_NATS
        } else {
            base
        }
    }
}

#[inline]
pub(super) fn inv_temperature(temperature: f64) -> Option<f64> {
    if !temperature.is_finite() || temperature <= 0.0 {
        return None;
    }
    let inv = if temperature == 1.0 {
        1.0
    } else {
        1.0 / temperature
    };
    inv.is_finite().then_some(inv)
}

pub(super) fn median_of_sorted(sorted: &[f64]) -> Option<f64> {
    let n = sorted.len();
    if n == 0 {
        return None;
    }
    let m = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
    };
    m.is_finite().then_some(m)
}

#[cfg(test)]
pub(super) fn logit_log_z(logits: &[f32]) -> Option<f64> {
    logit_log_z_temp(logits, 1.0)
}

pub(super) fn logit_log_z_temp(logits: &[f32], temperature: f64) -> Option<f64> {
    let inv_t = inv_temperature(temperature)?;
    if logits.is_empty() {
        return None;
    }
    let mut max_v = f64::NEG_INFINITY;
    for &v in logits {
        let vf = f64::from(v) * inv_t;
        if !vf.is_finite() {
            return None;
        }
        if vf > max_v {
            max_v = vf;
        }
    }
    let sum_exp: f64 = logits
        .iter()
        .map(|&v| (f64::from(v) * inv_t - max_v).exp())
        .sum();
    if !sum_exp.is_finite() || sum_exp <= 0.0 {
        return None;
    }
    let log_z = max_v + sum_exp.ln();
    log_z.is_finite().then_some(log_z)
}

#[cfg(test)]
pub(super) fn logit_nll_from_log_z(logits: &[f32], log_z: f64, target: usize) -> Option<f64> {
    logit_nll_from_log_z_temp(logits, log_z, target, 1.0)
}

pub(super) fn logit_nll_from_log_z_temp(
    logits: &[f32],
    log_z: f64,
    target: usize,
    temperature: f64,
) -> Option<f64> {
    let inv_t = inv_temperature(temperature)?;
    if target >= logits.len() {
        return None;
    }
    let scaled = f64::from(logits[target]) * inv_t;
    if !scaled.is_finite() {
        return None;
    }
    let nll = log_z - scaled;
    nll.is_finite().then_some(nll.max(0.0))
}

/// Median root NLL over non-special entries (`4..` when `len > 4`) via O(V) selection.
pub(super) fn median_root_nll(root_logits: &[f32], root_log_z: f64, temperature: f64) -> f64 {
    let Some(inv_t) = inv_temperature(temperature) else {
        return MAX_OOV_ROOT_NLL;
    };
    if !root_log_z.is_finite() || root_logits.is_empty() {
        return MAX_OOV_ROOT_NLL;
    }
    let slice = if root_logits.len() > 4 {
        &root_logits[4..]
    } else {
        root_logits
    };
    let mut finite: Vec<f64> = slice
        .iter()
        .map(|&v| f64::from(v) * inv_t)
        .filter(|v| v.is_finite())
        .collect();
    let n = finite.len();
    if n == 0 {
        return MAX_OOV_ROOT_NLL;
    }
    let mid = n / 2;
    let (_, &mut hi, _) = finite.select_nth_unstable_by(mid, f64::total_cmp);
    let med = if n % 2 == 1 {
        hi
    } else {
        let lo = finite[..mid]
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        0.5 * (lo + hi)
    };
    let nll = (root_log_z - med).max(0.0);
    if nll.is_finite() {
        nll
    } else {
        MAX_OOV_ROOT_NLL
    }
}

/// Marginal word NLL `-logsumexp_r(-nll_r)`, clamped to `[0.0, MAX_LM_NATS]`.
pub(super) fn combine_reading_nlls(nlls: &[f64]) -> Option<f64> {
    combine_reading_nlls_inner(nlls, true)
}

/// Marginal word NLL `-logsumexp_r(-nll_r)` without `MAX_LM_NATS` cap (for lift/affix before cohort shift).
pub(super) fn combine_reading_nlls_unclamped(nlls: &[f64]) -> Option<f64> {
    combine_reading_nlls_inner(nlls, false)
}

fn combine_reading_nlls_inner(nlls: &[f64], cap_max: bool) -> Option<f64> {
    if nlls.is_empty() {
        return None;
    }
    if nlls.len() == 1 {
        let v = nlls[0];
        if !v.is_finite() {
            return None;
        }
        return Some(if cap_max {
            v.clamp(0.0, MAX_LM_NATS)
        } else {
            v.max(0.0)
        });
    }
    let mut max_lp = f64::NEG_INFINITY;
    for &nll in nlls {
        if !nll.is_finite() {
            return None;
        }
        max_lp = max_lp.max(-nll);
    }
    let sum_exp: f64 = nlls.iter().map(|&nll| (-nll - max_lp).exp()).sum();
    if !sum_exp.is_finite() || sum_exp <= 0.0 {
        return None;
    }
    let combined = -(max_lp + sum_exp.ln());
    if !combined.is_finite() {
        return None;
    }
    Some(if cap_max {
        combined.clamp(0.0, MAX_LM_NATS)
    } else {
        combined.max(0.0)
    })
}

/// Shift-invariant normalized predictive entropy `H(p) / ln(V)` in `[0.0, 1.0]`; fails closed to `1.0` on non-finite logits.
pub(super) fn normalized_entropy(logits: &[f32], temperature: f64) -> f64 {
    let v = logits.len();
    if v <= 1 {
        return 0.0;
    }
    let Some(inv_t) = inv_temperature(temperature) else {
        return 1.0;
    };
    // Shift by max_v BEFORE subtracting to avoid catastrophic cancellation at tiny T / large logits.
    let mut max_v = f64::NEG_INFINITY;
    for &z in logits {
        let scaled = f64::from(z) * inv_t;
        if !scaled.is_finite() {
            return 1.0;
        }
        if scaled > max_v {
            max_v = scaled;
        }
    }
    let mut sum_exp = 0.0f64;
    for &z in logits {
        sum_exp += (f64::from(z) * inv_t - max_v).exp();
    }
    if !sum_exp.is_finite() || sum_exp <= 0.0 {
        return 1.0;
    }
    let ln_sum_exp = sum_exp.ln();
    let mut h = 0.0f64;
    for &z in logits {
        let log_p = (f64::from(z) * inv_t - max_v) - ln_sum_exp;
        let p = log_p.exp();
        if p > 0.0 {
            h -= p * log_p;
        }
    }
    let max_h = (v as f64).ln();
    if !h.is_finite() || !max_h.is_finite() || max_h <= 0.0 {
        return 1.0;
    }
    (h / max_h).clamp(0.0, 1.0)
}

/// Normalized predictive entropy over non-special roots (`4..` when `len > 4`); fails closed to `1.0` if any logit is non-finite.
pub(super) fn normalized_root_entropy(root_logits: &[f32], temperature: f64) -> f64 {
    if root_logits.iter().any(|&v| !v.is_finite()) {
        return 1.0;
    }
    let slice = if root_logits.len() > 4 {
        &root_logits[4..]
    } else {
        root_logits
    };
    if slice.len() <= 1 {
        return 0.0;
    }
    normalized_entropy(slice, temperature)
}

/// `P(pos | ctx)`-weighted average of conditional root entropies over `visited_pos_entropies`.
pub(super) fn weighted_conditional_entropy(
    pos_logits: &[f32],
    visited_pos_entropies: &[(usize, f64)],
    temperature: f64,
) -> Option<f64> {
    if visited_pos_entropies.is_empty() {
        return None;
    }
    let Some(inv_t) = inv_temperature(temperature) else {
        return Some(1.0);
    };
    let mut max_v = f64::NEG_INFINITY;
    for &(pos_id, _) in visited_pos_entropies {
        let Some(&z) = pos_logits.get(pos_id) else {
            return Some(1.0);
        };
        let scaled = f64::from(z) * inv_t;
        if !scaled.is_finite() {
            return Some(1.0);
        }
        if scaled > max_v {
            max_v = scaled;
        }
    }
    let mut weight_sum = 0.0f64;
    let mut weighted_h = 0.0f64;
    for &(pos_id, h_r) in visited_pos_entropies {
        let w = (f64::from(pos_logits[pos_id]) * inv_t - max_v).exp();
        let hr = if h_r.is_finite() {
            h_r.clamp(0.0, 1.0)
        } else {
            1.0
        };
        weight_sum += w;
        weighted_h += w * hr;
    }
    if !weight_sum.is_finite() || weight_sum <= 0.0 || !weighted_h.is_finite() {
        return Some(1.0);
    }
    Some((weighted_h / weight_sum).clamp(0.0, 1.0))
}

/// Combined normalized predictive entropy in `[0.0, 1.0]`, averaging `h_pos` and optional `h_root` equally.
pub(super) fn combined_normalized_entropy(h_pos: f64, h_root: Option<f64>) -> f64 {
    let hp = if h_pos.is_finite() {
        h_pos.clamp(0.0, 1.0)
    } else {
        1.0
    };
    match h_root {
        Some(hr) if hr.is_finite() => 0.5 * (hp + hr.clamp(0.0, 1.0)),
        Some(_) => 0.5 * (hp + 1.0),
        None => hp,
    }
}

/// Gate multiplier `1 - s * H_norm` in `[0.0, 1.0]`, combining `h_pos` and optional `h_root` equally.
pub(super) fn entropy_gate(h_pos: f64, h_root: Option<f64>, strength: f64) -> f64 {
    if !strength.is_finite() || strength <= 0.0 {
        return 1.0;
    }
    let s = strength.clamp(0.0, 1.0);
    let h_norm = combined_normalized_entropy(h_pos, h_root);
    (1.0 - s * h_norm).clamp(0.0, 1.0)
}

#[inline]
fn softplus(x: f64) -> f64 {
    if x > 0.0 {
        x + (-x).exp().ln_1p()
    } else {
        x.exp().ln_1p()
    }
}

/// Independent multi-label BCE-with-logits over one flat head (`None` on non-finite logits or overflow).
fn multi_label_bce_nll(logits: &[f32], active_ids: &[usize], temperature: f64) -> Option<f64> {
    let inv_t = inv_temperature(temperature)?;
    if logits.is_empty() {
        return Some(0.0);
    }
    let mut sum = 0.0f64;
    for (idx, &z) in logits.iter().enumerate() {
        let scaled = f64::from(z) * inv_t;
        if !scaled.is_finite() {
            return None;
        }
        let is_active = active_ids.binary_search(&idx).is_ok();
        let term = if is_active {
            softplus(-scaled)
        } else {
            softplus(scaled)
        };
        if !term.is_finite() {
            return None;
        }
        sum += term;
        if !sum.is_finite() {
            return None;
        }
    }
    Some(sum.max(0.0))
}

/// Combined affix-head NLL (`excl_logits` + `rep_logits`); returns `None` if any logit is non-finite.
pub(super) fn affix_nll_from_logits(
    excl_logits: &[f32],
    excl_ids: &[usize],
    rep_logits: &[f32],
    rep_ids: &[usize],
    temperature: f64,
) -> Option<f64> {
    let excl = multi_label_bce_nll(excl_logits, excl_ids, temperature)?;
    let rep = multi_label_bce_nll(rep_logits, rep_ids, temperature)?;
    let total = excl + rep;
    total.is_finite().then_some(total)
}

/// Bayes context lift: `lm_nll - alpha * bg_nll` (uses `bg_fallback_nll` when `bg_nll` is absent).
pub(super) fn apply_bayes_lift(
    lm_nll: f64,
    bg_nll: Option<f64>,
    alpha: f64,
    bg_fallback_nll: f64,
) -> f64 {
    if !alpha.is_finite() || alpha <= 0.0 {
        return lm_nll;
    }
    let a = alpha.clamp(0.0, 1.0);
    let bg = bg_nll.filter(|v| v.is_finite()).unwrap_or(bg_fallback_nll);
    if bg.is_finite() {
        lm_nll - a * bg
    } else {
        lm_nll
    }
}
