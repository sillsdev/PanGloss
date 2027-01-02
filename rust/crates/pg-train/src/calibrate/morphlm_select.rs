//! Deterministic Morph-LM sweep selector over `pangloss speller-bench` JSON reports.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

const TIE_EPS: f64 = 1e-9;

/// Default maximum allowed Top-1 drop on `rare_inflected_d1` in percentage points.
pub const DEFAULT_MAX_RARE_DROP_PP: f64 = 0.5;
/// Default maximum allowed `vouchedHijack.hijackTop1` count.
pub const DEFAULT_MAX_HIJACK: usize = 0;
/// Default maximum allowed increase in total deadline timeouts relative to baseline.
pub const DEFAULT_MAX_DEADLINE_INCREASE: usize = 2;

/// Errors raised while parsing `speller-bench` reports or selecting a Morph-LM configuration.
#[derive(Debug, Error, PartialEq)]
pub enum MorphLmSelectError {
    #[error("invalid selection config: {0}")]
    InvalidConfig(String),
    #[error("invalid speller-bench report ({label}): {detail}")]
    InvalidReport { label: String, detail: String },
    #[error("at least one candidate report is required")]
    NoCandidates,
}

/// Gate thresholds controlling candidate acceptance relative to the baseline report.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MorphLmSelectConfig {
    pub max_rare_drop_pp: f64,
    pub max_hijack: usize,
    pub max_deadline_increase: usize,
}

impl Default for MorphLmSelectConfig {
    fn default() -> Self {
        Self {
            max_rare_drop_pp: DEFAULT_MAX_RARE_DROP_PP,
            max_hijack: DEFAULT_MAX_HIJACK,
            max_deadline_increase: DEFAULT_MAX_DEADLINE_INCREASE,
        }
    }
}

impl MorphLmSelectConfig {
    /// Validate finite, non-negative gate thresholds.
    pub fn validate(&self) -> Result<(), MorphLmSelectError> {
        if !self.max_rare_drop_pp.is_finite() || self.max_rare_drop_pp < 0.0 {
            return Err(MorphLmSelectError::InvalidConfig(format!(
                "max_rare_drop_pp must be finite and >= 0, got {}",
                self.max_rare_drop_pp
            )));
        }
        Ok(())
    }
}

/// Extracted Morph-LM scoring parameters from a `speller-bench` report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MorphLmParams {
    pub lm_units_per_nat: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub affix_weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bayes_lift_alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entropy_gate_strength: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
}

impl MorphLmParams {
    /// Validate finite bounds matching `pg-service` `SuggestRequest` Morph-LM knobs.
    pub fn validate(&self, label: &str) -> Result<(), MorphLmSelectError> {
        let check_nonneg = |name: &str, val: f64| -> Result<(), MorphLmSelectError> {
            if !val.is_finite() || val < 0.0 {
                return Err(MorphLmSelectError::InvalidReport {
                    label: label.to_owned(),
                    detail: format!("{name} must be finite and >= 0, got {val}"),
                });
            }
            Ok(())
        };
        check_nonneg("lmUnitsPerNat", self.lm_units_per_nat)?;
        if let Some(v) = self.affix_weight {
            check_nonneg("lmAffixWeight", v)?;
        }
        let check_unit = |name: &str, val: f64| -> Result<(), MorphLmSelectError> {
            if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                return Err(MorphLmSelectError::InvalidReport {
                    label: label.to_owned(),
                    detail: format!("{name} must be finite in [0, 1], got {val}"),
                });
            }
            Ok(())
        };
        if let Some(v) = self.bayes_lift_alpha {
            check_unit("lmBayesLiftAlpha", v)?;
        }
        if let Some(v) = self.entropy_gate_strength {
            check_unit("lmEntropyGateStrength", v)?;
        }
        if let Some(v) = self.temperature {
            if !v.is_finite() || v <= 0.0 || !(1.0 / v).is_finite() {
                return Err(MorphLmSelectError::InvalidReport {
                    label: label.to_owned(),
                    detail: format!(
                        "lmTemperature must be finite, > 0, and have a finite reciprocal, got {v}"
                    ),
                });
            }
        }
        Ok(())
    }

    /// Render a `[morphlm]` TOML snippet containing the recorded scoring parameters.
    pub fn to_toml_snippet(&self) -> String {
        let mut out =
            String::from("# Valid pangloss-suggest-weights/v1 [morphlm] section\n[morphlm]\n");
        out.push_str(&format!("lm_units_per_nat = {}\n", self.lm_units_per_nat));
        if let Some(v) = self.affix_weight {
            out.push_str(&format!("affix_weight = {v}\n"));
        }
        if let Some(v) = self.bayes_lift_alpha {
            out.push_str(&format!("bayes_lift_alpha = {v}\n"));
        }
        if let Some(v) = self.entropy_gate_strength {
            out.push_str(&format!("entropy_gate_strength = {v}\n"));
        }
        if let Some(v) = self.temperature {
            out.push_str(&format!("temperature = {v}\n"));
        }
        out
    }

    fn cmp_canonical(&self, other: &Self) -> Ordering {
        self.lm_units_per_nat
            .total_cmp(&other.lm_units_per_nat)
            .then_with(|| cmp_opt_f64(self.affix_weight, other.affix_weight))
            .then_with(|| cmp_opt_f64(self.bayes_lift_alpha, other.bayes_lift_alpha))
            .then_with(|| cmp_opt_f64(self.entropy_gate_strength, other.entropy_gate_strength))
            .then_with(|| cmp_opt_f64(self.temperature, other.temperature))
    }
}

fn cmp_opt_f64(a: Option<f64>, b: Option<f64>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(x), Some(y)) => x.total_cmp(&y),
    }
}

/// Summary metrics extracted from one `pangloss speller-bench` JSON report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchReportSummary {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
    pub primary_tier: String,
    pub primary_count: usize,
    pub primary_top1_pct: f64,
    pub primary_top5_pct: f64,
    pub primary_p50_ms: f64,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub grammar_suggest_tiers: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rare_inflected_d1_top1_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vouched_hijack_top1: Option<usize>,
    pub deadlines: usize,
    pub params: MorphLmParams,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawBenchReport {
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    grammar: Option<RawEngineReport>,
    #[serde(default)]
    contextual: Option<BTreeMap<String, RawTierReport>>,
    #[serde(default)]
    added_word_stress: Option<RawAddedWordStress>,
    #[serde(default)]
    lm_units_per_nat: Option<f64>,
    #[serde(default)]
    lm_affix_weight: Option<f64>,
    #[serde(default)]
    lm_bayes_lift_alpha: Option<f64>,
    #[serde(default)]
    lm_entropy_gate_strength: Option<f64>,
    #[serde(default)]
    lm_temperature: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEngineReport {
    #[serde(default)]
    suggest: BTreeMap<String, RawTierReport>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTierReport {
    count: usize,
    #[serde(default)]
    top1: usize,
    #[serde(default)]
    top5: usize,
    #[serde(default)]
    top1_pct: Option<f64>,
    #[serde(default)]
    top5_pct: Option<f64>,
    latency_p50_ms: f64,
    #[serde(default)]
    stop_reason_counts: BTreeMap<String, u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAddedWordStress {
    #[serde(default)]
    vouched_hijack: Option<RawHijackBucket>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHijackBucket {
    #[serde(default)]
    cases: usize,
    #[serde(default)]
    hijack_top1: usize,
    #[serde(default)]
    skipped_reason: Option<String>,
}

fn tier_pct(
    tier: &RawTierReport,
    explicit: Option<f64>,
    hits: usize,
    label: &str,
    field: &str,
) -> Result<f64, MorphLmSelectError> {
    let pct = match explicit {
        Some(v) => v,
        None if tier.count > 0 => 100.0 * (hits as f64) / (tier.count as f64),
        None => {
            return Err(MorphLmSelectError::InvalidReport {
                label: label.to_owned(),
                detail: format!("{field} missing for zero-count tier"),
            });
        }
    };
    if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
        return Err(MorphLmSelectError::InvalidReport {
            label: label.to_owned(),
            detail: format!("{field} must be finite in [0, 100], got {pct}"),
        });
    }
    Ok(pct)
}

fn pick_primary_tier<'a>(
    raw: &'a RawBenchReport,
    label: &str,
) -> Result<(String, &'a RawTierReport), MorphLmSelectError> {
    if let Some(ctx) = raw.contextual.as_ref().filter(|m| !m.is_empty()) {
        for key in ["ctx_200", "contextual"] {
            if let Some(tier) = ctx.get(key) {
                return Ok((key.to_owned(), tier));
            }
        }
        let (k, tier) = ctx.iter().next().expect("checked non-empty");
        return Ok((k.clone(), tier));
    }
    if let Some(suggest) = raw.grammar.as_ref().map(|g| &g.suggest) {
        if let Some((k, tier)) = suggest.iter().find(|(_, t)| t.count > 0) {
            return Ok((k.clone(), tier));
        }
    }
    Err(MorphLmSelectError::InvalidReport {
        label: label.to_owned(),
        detail: "missing non-empty contextual or grammar.suggest tier".to_owned(),
    })
}

/// Parse one `pangloss speller-bench` JSON report into gate and ranking metrics.
pub fn parse_speller_bench_report(
    label: &str,
    json_text: &str,
) -> Result<BenchReportSummary, MorphLmSelectError> {
    let raw: RawBenchReport =
        serde_json::from_str(json_text).map_err(|e| MorphLmSelectError::InvalidReport {
            label: label.to_owned(),
            detail: e.to_string(),
        })?;
    let (primary_tier, tier) = pick_primary_tier(&raw, label)?;
    if tier.count == 0 {
        return Err(MorphLmSelectError::InvalidReport {
            label: label.to_owned(),
            detail: format!("primary tier '{primary_tier}' has count == 0"),
        });
    }
    if !tier.latency_p50_ms.is_finite() || tier.latency_p50_ms < 0.0 {
        return Err(MorphLmSelectError::InvalidReport {
            label: label.to_owned(),
            detail: format!(
                "primary tier '{primary_tier}' latencyP50Ms must be finite and >= 0, got {}",
                tier.latency_p50_ms
            ),
        });
    }
    let primary_top1_pct = tier_pct(tier, tier.top1_pct, tier.top1, label, "top1Pct")?;
    let primary_top5_pct = tier_pct(tier, tier.top5_pct, tier.top5, label, "top5Pct")?;

    let rare_inflected_d1_top1_pct = raw
        .grammar
        .as_ref()
        .and_then(|g| g.suggest.get("rare_inflected_d1"))
        .filter(|t| t.count > 0)
        .map(|t| tier_pct(t, t.top1_pct, t.top1, label, "rare_inflected_d1.top1Pct"))
        .transpose()?;

    let vouched_hijack_top1 = raw
        .added_word_stress
        .as_ref()
        .and_then(|a| a.vouched_hijack.as_ref())
        .filter(|h| h.skipped_reason.is_none() && h.cases > 0)
        .map(|h| h.hijack_top1);

    let mut deadlines: u64 = 0;
    if let Some(ctx) = &raw.contextual {
        for t in ctx.values() {
            deadlines = deadlines
                .saturating_add(t.stop_reason_counts.get("deadline").copied().unwrap_or(0));
        }
    }
    if let Some(g) = &raw.grammar {
        for t in g.suggest.values() {
            deadlines = deadlines
                .saturating_add(t.stop_reason_counts.get("deadline").copied().unwrap_or(0));
        }
    }
    let deadlines = usize::try_from(deadlines).unwrap_or(usize::MAX);

    let params = MorphLmParams {
        lm_units_per_nat: raw.lm_units_per_nat.unwrap_or(0.0),
        affix_weight: raw.lm_affix_weight,
        bayes_lift_alpha: raw.lm_bayes_lift_alpha,
        entropy_gate_strength: raw.lm_entropy_gate_strength,
        temperature: raw.lm_temperature,
    };
    params.validate(label)?;

    let primary_count = tier.count;
    let primary_p50_ms = tier.latency_p50_ms;
    let grammar_suggest_tiers: BTreeSet<String> = raw
        .grammar
        .as_ref()
        .map(|g| g.suggest.keys().cloned().collect())
        .unwrap_or_default();
    Ok(BenchReportSummary {
        label: label.to_owned(),
        lang: raw.lang,
        primary_tier,
        primary_count,
        primary_top1_pct,
        primary_top5_pct,
        primary_p50_ms,
        grammar_suggest_tiers,
        rare_inflected_d1_top1_pct,
        vouched_hijack_top1,
        deadlines,
        params,
    })
}

/// Delta metrics of a candidate relative to the baseline report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateDeltas {
    pub top1_pp: f64,
    pub top5_pp: f64,
    pub p50_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rare_inflected_d1_top1_pp: Option<f64>,
    pub deadlines: isize,
}

/// Gate result and ranking entry for one candidate report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateEvaluation {
    pub rank: Option<usize>,
    pub passed: bool,
    pub failure_reasons: Vec<String>,
    pub deltas: CandidateDeltas,
    pub summary: BenchReportSummary,
}

/// Decision report emitted by `select_morphlm`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MorphLmSelectReport {
    pub selected_baseline: bool,
    pub decision_reason: String,
    pub selected_label: String,
    pub selected_params: MorphLmParams,
    pub selected_deltas: CandidateDeltas,
    pub config: MorphLmSelectConfig,
    pub baseline: BenchReportSummary,
    pub candidates: Vec<CandidateEvaluation>,
}

fn evaluate_candidate(
    baseline: &BenchReportSummary,
    cand: &BenchReportSummary,
    cfg: &MorphLmSelectConfig,
) -> CandidateEvaluation {
    let mut failure_reasons = Vec::new();

    if baseline.lang != cand.lang {
        failure_reasons.push(format!(
            "lang mismatch: baseline {:?} vs candidate {:?}",
            baseline.lang, cand.lang
        ));
    }
    if baseline.primary_tier != cand.primary_tier {
        failure_reasons.push(format!(
            "primary_tier mismatch: baseline '{}' vs candidate '{}'",
            baseline.primary_tier, cand.primary_tier
        ));
    }
    if baseline.primary_count != cand.primary_count {
        failure_reasons.push(format!(
            "primary_count mismatch: baseline {} vs candidate {}",
            baseline.primary_count, cand.primary_count
        ));
    }

    match (baseline.vouched_hijack_top1, cand.vouched_hijack_top1) {
        (_, Some(h)) if h > cfg.max_hijack => {
            failure_reasons.push(format!(
                "vouched_hijack_top1 {h} exceeds max_hijack {}",
                cfg.max_hijack
            ));
        }
        (Some(_), None) => {
            failure_reasons
                .push("missing or skipped vouched_hijack gate present in baseline".to_owned());
        }
        _ => {}
    }

    let rare_delta = match (
        baseline.rare_inflected_d1_top1_pct,
        cand.rare_inflected_d1_top1_pct,
    ) {
        (Some(b), Some(c)) => {
            let drop = b - c;
            if drop > cfg.max_rare_drop_pp + TIE_EPS {
                failure_reasons.push(format!(
                    "rare_inflected_d1 top1 dropped by {drop:.3} pp (max {:.3} pp)",
                    cfg.max_rare_drop_pp
                ));
            }
            Some(c - b)
        }
        (Some(_), None) => {
            failure_reasons.push("missing rare_inflected_d1 tier present in baseline".to_owned());
            None
        }
        _ => None,
    };

    if !baseline.grammar_suggest_tiers.is_empty() {
        let missing: Vec<&str> = baseline
            .grammar_suggest_tiers
            .difference(&cand.grammar_suggest_tiers)
            .map(String::as_str)
            .collect();
        if !missing.is_empty() {
            failure_reasons.push(format!(
                "missing grammar.suggest deadline tier(s) present in baseline: {}",
                missing.join(", ")
            ));
        }
    }

    let deadline_limit = baseline.deadlines.saturating_add(cfg.max_deadline_increase);
    if cand.deadlines > deadline_limit {
        failure_reasons.push(format!(
            "deadlines increased from {} to {} (max increase {})",
            baseline.deadlines, cand.deadlines, cfg.max_deadline_increase
        ));
    }

    let deltas = CandidateDeltas {
        top1_pp: cand.primary_top1_pct - baseline.primary_top1_pct,
        top5_pp: cand.primary_top5_pct - baseline.primary_top5_pct,
        p50_ms: cand.primary_p50_ms - baseline.primary_p50_ms,
        rare_inflected_d1_top1_pp: rare_delta,
        deadlines: cand.deadlines as isize - baseline.deadlines as isize,
    };

    CandidateEvaluation {
        rank: None,
        passed: failure_reasons.is_empty(),
        failure_reasons,
        deltas,
        summary: cand.clone(),
    }
}

fn pct_bucket(x: f64) -> i64 {
    // Validated percentages sit in [0.0, 100.0], so x / TIE_EPS stays within +/-1e11 (<< i64::MAX).
    (x / TIE_EPS).round() as i64
}

fn cmp_candidate(a: &BenchReportSummary, b: &BenchReportSummary) -> Ordering {
    pct_bucket(b.primary_top1_pct)
        .cmp(&pct_bucket(a.primary_top1_pct))
        .then_with(|| pct_bucket(b.primary_top5_pct).cmp(&pct_bucket(a.primary_top5_pct)))
        .then_with(|| a.primary_p50_ms.total_cmp(&b.primary_p50_ms))
        .then_with(|| a.params.cmp_canonical(&b.params))
        .then_with(|| a.label.cmp(&b.label))
}

fn improves_over_baseline(baseline: &BenchReportSummary, cand: &BenchReportSummary) -> bool {
    if cand.primary_top1_pct > baseline.primary_top1_pct + TIE_EPS {
        return true;
    }
    (cand.primary_top1_pct - baseline.primary_top1_pct).abs() <= TIE_EPS
        && cand.primary_top5_pct > baseline.primary_top5_pct + TIE_EPS
}

/// Evaluate, gate, and deterministically select the winning Morph-LM configuration.
pub fn select_morphlm(
    baseline: &BenchReportSummary,
    candidates: &[BenchReportSummary],
    cfg: &MorphLmSelectConfig,
) -> Result<MorphLmSelectReport, MorphLmSelectError> {
    cfg.validate()?;
    if candidates.is_empty() {
        return Err(MorphLmSelectError::NoCandidates);
    }

    let mut evals: Vec<CandidateEvaluation> = candidates
        .iter()
        .map(|c| evaluate_candidate(baseline, c, cfg))
        .collect();

    let mut passing_indices: Vec<usize> = evals
        .iter()
        .enumerate()
        .filter(|(_, e)| e.passed)
        .map(|(i, _)| i)
        .collect();
    passing_indices.sort_by(|&ia, &ib| cmp_candidate(&evals[ia].summary, &evals[ib].summary));

    for (pos, &idx) in passing_indices.iter().enumerate() {
        evals[idx].rank = Some(pos + 1);
    }

    let (selected_baseline, decision_reason, selected_label, selected_params, selected_deltas) =
        match passing_indices.first().copied() {
            Some(best_idx) if improves_over_baseline(baseline, &evals[best_idx].summary) => {
                let best = &evals[best_idx];
                (
                    false,
                    "selected_candidate".to_owned(),
                    best.summary.label.clone(),
                    best.summary.params.clone(),
                    best.deltas.clone(),
                )
            }
            Some(_) => (
                true,
                "no_improvement_over_baseline".to_owned(),
                baseline.label.clone(),
                baseline.params.clone(),
                CandidateDeltas {
                    top1_pp: 0.0,
                    top5_pp: 0.0,
                    p50_ms: 0.0,
                    rare_inflected_d1_top1_pp: baseline.rare_inflected_d1_top1_pct.map(|_| 0.0),
                    deadlines: 0,
                },
            ),
            None => (
                true,
                "all_candidates_failed_gates".to_owned(),
                baseline.label.clone(),
                baseline.params.clone(),
                CandidateDeltas {
                    top1_pp: 0.0,
                    top5_pp: 0.0,
                    p50_ms: 0.0,
                    rare_inflected_d1_top1_pp: baseline.rare_inflected_d1_top1_pct.map(|_| 0.0),
                    deadlines: 0,
                },
            ),
        };

    // Order output table with ranked passing candidates first, then failed candidates by label.
    evals.sort_by(|a, b| match (a.rank, b.rank) {
        (Some(ra), Some(rb)) => ra.cmp(&rb),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.summary.label.cmp(&b.summary.label),
    });

    Ok(MorphLmSelectReport {
        selected_baseline,
        decision_reason,
        selected_label,
        selected_params,
        selected_deltas,
        config: *cfg,
        baseline: baseline.clone(),
        candidates: evals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn report_json(
        top1: f64,
        top5: f64,
        p50: f64,
        rare_top1: Option<f64>,
        hijack_top1: Option<usize>,
        deadlines: u64,
        w: f64,
        affix: Option<f64>,
    ) -> String {
        let mut rare_obj = serde_json::Map::new();
        rare_obj.insert(
            "d1_kbd".to_owned(),
            serde_json::json!({
                "count": 200,
                "top1Pct": 90.0,
                "top5Pct": 99.0,
                "latencyP50Ms": 10.0,
                "stopReasonCounts": {"deadline": deadlines}
            }),
        );
        if let Some(r) = rare_top1 {
            rare_obj.insert(
                "rare_inflected_d1".to_owned(),
                serde_json::json!({
                    "count": 50,
                    "top1Pct": r,
                    "top5Pct": 98.0,
                    "latencyP50Ms": 12.0
                }),
            );
        }
        let mut root = serde_json::json!({
            "schema": "pangloss.spellerBench/1",
            "lang": "tur",
            "lmUnitsPerNat": w,
            "contextual": {
                "ctx_200": {
                    "count": 200,
                    "top1Pct": top1,
                    "top5Pct": top5,
                    "latencyP50Ms": p50
                }
            },
            "grammar": {
                "suggest": rare_obj
            }
        });
        if let Some(a) = affix {
            root["lmAffixWeight"] = serde_json::json!(a);
        }
        if let Some(h) = hijack_top1 {
            root["addedWordStress"] = serde_json::json!({
                "vouchedHijack": {
                    "cases": 10,
                    "goldTop1": 10 - h,
                    "goldTopK": 10,
                    "hijackTop1": h,
                    "hijackTopK": h,
                    "medianMs": 5.0
                }
            });
        }
        root.to_string()
    }

    #[test]
    fn selects_best_passing_candidate_and_renders_toml_snippet() {
        let base = parse_speller_bench_report(
            "base",
            &report_json(88.0, 98.5, 50.0, Some(94.0), Some(0), 1, 0.0, None),
        )
        .unwrap();
        let c1 = parse_speller_bench_report(
            "w0.5",
            &report_json(90.0, 98.5, 55.0, Some(93.8), Some(0), 2, 0.5, Some(0.2)),
        )
        .unwrap();
        let c2 = parse_speller_bench_report(
            "w1.0",
            &report_json(91.5, 99.0, 60.0, Some(93.6), Some(0), 3, 1.0, Some(0.4)),
        )
        .unwrap();

        let sel = select_morphlm(&base, &[c1, c2], &MorphLmSelectConfig::default()).unwrap();
        assert!(!sel.selected_baseline);
        assert_eq!(sel.decision_reason, "selected_candidate");
        assert_eq!(sel.selected_label, "w1.0");
        assert!((sel.selected_deltas.top1_pp - 3.5).abs() < 1e-9);
        assert_eq!(sel.selected_deltas.deadlines, 2);
        let toml = sel.selected_params.to_toml_snippet();
        assert!(toml.contains("[morphlm]"));
        assert!(toml.contains("lm_units_per_nat = 1"));
        assert!(toml.contains("affix_weight = 0.4"));
    }

    #[test]
    fn rejects_hijack_rare_drop_and_deadline_spike() {
        let base = parse_speller_bench_report(
            "base",
            &report_json(88.0, 98.0, 50.0, Some(94.0), Some(0), 1, 0.0, None),
        )
        .unwrap();
        let hijack = parse_speller_bench_report(
            "hijack",
            &report_json(95.0, 99.0, 40.0, Some(94.0), Some(1), 1, 2.0, None),
        )
        .unwrap();
        let rare_drop = parse_speller_bench_report(
            "rare_drop",
            &report_json(95.0, 99.0, 40.0, Some(93.4), Some(0), 1, 2.0, None),
        )
        .unwrap();
        let deadline_spike = parse_speller_bench_report(
            "deadline_spike",
            &report_json(95.0, 99.0, 40.0, Some(94.0), Some(0), 4, 2.0, None),
        )
        .unwrap();

        let sel = select_morphlm(
            &base,
            &[hijack, rare_drop, deadline_spike],
            &MorphLmSelectConfig::default(),
        )
        .unwrap();
        assert!(sel.selected_baseline);
        assert_eq!(sel.decision_reason, "all_candidates_failed_gates");
        assert_eq!(sel.selected_label, "base");
        assert!(sel.candidates.iter().all(|c| !c.passed && c.rank.is_none()));
        assert!(sel.candidates[0]
            .failure_reasons
            .iter()
            .any(|r| r.contains("deadlines")));
        assert!(sel.candidates[1]
            .failure_reasons
            .iter()
            .any(|r| r.contains("vouched_hijack_top1")));
        assert!(sel.candidates[2]
            .failure_reasons
            .iter()
            .any(|r| r.contains("rare_inflected_d1")));
    }

    #[test]
    fn tie_breaks_deterministically_by_top5_p50_and_lm_weight() {
        let base = parse_speller_bench_report(
            "base",
            &report_json(88.0, 97.0, 50.0, None, None, 0, 0.0, None),
        )
        .unwrap();
        let worse_top5 = parse_speller_bench_report(
            "a_worse_top5",
            &report_json(90.0, 98.0, 10.0, None, None, 0, 0.2, None),
        )
        .unwrap();
        let slower = parse_speller_bench_report(
            "b_slower",
            &report_json(90.0, 99.0, 60.0, None, None, 0, 0.2, None),
        )
        .unwrap();
        let higher_w = parse_speller_bench_report(
            "c_higher_w",
            &report_json(90.0, 99.0, 45.0, None, None, 0, 1.5, None),
        )
        .unwrap();
        let winner = parse_speller_bench_report(
            "d_winner",
            &report_json(90.0, 99.0, 45.0, None, None, 0, 0.5, None),
        )
        .unwrap();

        let sel = select_morphlm(
            &base,
            &[worse_top5, slower, higher_w, winner],
            &MorphLmSelectConfig::default(),
        )
        .unwrap();
        assert!(!sel.selected_baseline);
        assert_eq!(sel.selected_label, "d_winner");
        let order: Vec<&str> = sel
            .candidates
            .iter()
            .map(|c| c.summary.label.as_str())
            .collect();
        assert_eq!(
            order,
            vec!["d_winner", "c_higher_w", "b_slower", "a_worse_top5"]
        );
    }

    #[test]
    fn falls_back_to_baseline_when_candidates_do_not_improve() {
        let base = parse_speller_bench_report(
            "base",
            &report_json(88.0, 98.5, 50.0, Some(94.0), Some(0), 0, 0.0, None),
        )
        .unwrap();
        let tied = parse_speller_bench_report(
            "tied_faster",
            &report_json(88.0, 98.5, 42.0, Some(94.0), Some(0), 0, 0.5, None),
        )
        .unwrap();
        let sel = select_morphlm(&base, &[tied], &MorphLmSelectConfig::default()).unwrap();
        assert!(sel.selected_baseline);
        assert_eq!(sel.decision_reason, "no_improvement_over_baseline");
        assert_eq!(sel.selected_label, "base");
        assert_eq!(sel.selected_params.lm_units_per_nat, 0.0);
    }

    #[test]
    fn parses_real_contextual_key_and_computes_pct_from_counts() {
        let raw = r#"{
            "lang": "isl",
            "lmUnitsPerNat": 0.75,
            "lmAffixWeight": 0.3,
            "lmBayesLiftAlpha": 0.2,
            "lmEntropyGateStrength": 0.1,
            "lmTemperature": 1.2,
            "contextual": {
                "contextual": {
                    "count": 200,
                    "top1": 176,
                    "top5": 198,
                    "latencyP50Ms": 44.5,
                    "stopReasonCounts": {"deadline": 1, "work_limit": 2}
                }
            },
            "grammar": {
                "suggest": {
                    "rare_inflected_d1": {
                        "count": 40,
                        "top1": 36,
                        "top5": 39,
                        "latencyP50Ms": 20.0
                    }
                }
            }
        }"#;
        let parsed = parse_speller_bench_report("isl_cand", raw).unwrap();
        assert_eq!(parsed.primary_tier, "contextual");
        assert!((parsed.primary_top1_pct - 88.0).abs() < 1e-9);
        assert!((parsed.primary_top5_pct - 99.0).abs() < 1e-9);
        assert_eq!(parsed.rare_inflected_d1_top1_pct, Some(90.0));
        assert_eq!(parsed.deadlines, 1);
        let toml = parsed.params.to_toml_snippet();
        assert!(toml.contains("bayes_lift_alpha = 0.2"));
        assert!(toml.contains("entropy_gate_strength = 0.1"));
        assert!(toml.contains("temperature = 1.2"));
    }

    #[test]
    fn rejects_malformed_or_invalid_reports() {
        assert!(parse_speller_bench_report("empty", "{}").is_err());
        assert!(parse_speller_bench_report("bad", "not-json").is_err());
        let neg_w = report_json(80.0, 90.0, 10.0, None, None, 0, -1.0, None);
        assert!(parse_speller_bench_report("neg_w", &neg_w).is_err());
        let bad_temp = r#"{
            "lmUnitsPerNat": 1.0,
            "lmTemperature": 0.0,
            "contextual": {"ctx_200": {"count": 10, "top1Pct": 50.0, "top5Pct": 80.0, "latencyP50Ms": 1.0}}
        }"#;
        assert!(parse_speller_bench_report("zero_temp", bad_temp).is_err());

        let subnormal_temp = r#"{
            "lmUnitsPerNat": 1.0,
            "lmTemperature": 1e-320,
            "contextual": {"ctx_200": {"count": 10, "top1Pct": 50.0, "top5Pct": 80.0, "latencyP50Ms": 1.0}}
        }"#;
        assert!(parse_speller_bench_report("subnormal_temp", subnormal_temp).is_err());

        let bad_alpha = r#"{
            "lmUnitsPerNat": 1.0,
            "lmBayesLiftAlpha": 1.1,
            "contextual": {"ctx_200": {"count": 10, "top1Pct": 50.0, "top5Pct": 80.0, "latencyP50Ms": 1.0}}
        }"#;
        assert!(parse_speller_bench_report("bad_alpha", bad_alpha).is_err());

        let bad_gate = r#"{
            "lmUnitsPerNat": 1.0,
            "lmEntropyGateStrength": 1.01,
            "contextual": {"ctx_200": {"count": 10, "top1Pct": 50.0, "top5Pct": 80.0, "latencyP50Ms": 1.0}}
        }"#;
        assert!(parse_speller_bench_report("bad_gate", bad_gate).is_err());
    }

    #[test]
    fn fails_candidates_that_skip_baseline_gates_or_mismatch_comparison_keys() {
        let base = parse_speller_bench_report(
            "base",
            &report_json(88.0, 98.0, 50.0, Some(94.0), Some(0), 0, 0.0, None),
        )
        .unwrap();

        let no_hijack = parse_speller_bench_report(
            "no_hijack",
            &report_json(95.0, 99.0, 40.0, Some(94.0), None, 0, 1.0, None),
        )
        .unwrap();
        let no_rare = parse_speller_bench_report(
            "no_rare",
            &report_json(95.0, 99.0, 40.0, None, Some(0), 0, 1.0, None),
        )
        .unwrap();
        let no_suggest = parse_speller_bench_report(
            "no_suggest",
            r#"{"lang":"tur","lmUnitsPerNat":1.0,"contextual":{"ctx_200":{"count":200,"top1Pct":95.0,"top5Pct":99.0,"latencyP50Ms":40.0}},"addedWordStress":{"vouchedHijack":{"cases":10,"hijackTop1":0}}}"#,
        )
        .unwrap();
        let wrong_lang = parse_speller_bench_report(
            "wrong_lang",
            r#"{"lang":"isl","lmUnitsPerNat":1.0,"contextual":{"ctx_200":{"count":200,"top1Pct":95.0,"top5Pct":99.0,"latencyP50Ms":40.0}},"grammar":{"suggest":{"rare_inflected_d1":{"count":50,"top1Pct":94.0,"top5Pct":98.0,"latencyP50Ms":10.0}}},"addedWordStress":{"vouchedHijack":{"cases":10,"hijackTop1":0}}}"#,
        )
        .unwrap();
        let wrong_tier = parse_speller_bench_report(
            "wrong_tier",
            r#"{"lang":"tur","lmUnitsPerNat":1.0,"contextual":{"contextual":{"count":200,"top1Pct":95.0,"top5Pct":99.0,"latencyP50Ms":40.0}},"grammar":{"suggest":{"rare_inflected_d1":{"count":50,"top1Pct":94.0,"top5Pct":98.0,"latencyP50Ms":10.0}}},"addedWordStress":{"vouchedHijack":{"cases":10,"hijackTop1":0}}}"#,
        )
        .unwrap();
        let wrong_count = parse_speller_bench_report(
            "wrong_count",
            r#"{"lang":"tur","lmUnitsPerNat":1.0,"contextual":{"ctx_200":{"count":199,"top1Pct":95.0,"top5Pct":99.0,"latencyP50Ms":40.0}},"grammar":{"suggest":{"rare_inflected_d1":{"count":50,"top1Pct":94.0,"top5Pct":98.0,"latencyP50Ms":10.0}}},"addedWordStress":{"vouchedHijack":{"cases":10,"hijackTop1":0}}}"#,
        )
        .unwrap();

        let sel = select_morphlm(
            &base,
            &[
                no_hijack,
                no_rare,
                no_suggest,
                wrong_lang,
                wrong_tier,
                wrong_count,
            ],
            &MorphLmSelectConfig::default(),
        )
        .unwrap();
        assert!(sel.selected_baseline);
        assert_eq!(sel.decision_reason, "all_candidates_failed_gates");
        assert!(sel.candidates.iter().all(|c| !c.passed));
        let reason_of = |label: &str| {
            sel.candidates
                .iter()
                .find(|c| c.summary.label == label)
                .unwrap()
                .failure_reasons
                .join("; ")
        };
        assert!(reason_of("no_hijack").contains("vouched_hijack"));
        assert!(reason_of("no_rare").contains("rare_inflected_d1"));
        assert!(reason_of("no_suggest").contains("grammar.suggest"));
        assert!(reason_of("wrong_lang").contains("lang mismatch"));
        assert!(reason_of("wrong_tier").contains("primary_tier mismatch"));
        assert!(reason_of("wrong_count").contains("primary_count mismatch"));
    }

    #[test]
    fn tie_breaks_within_eps_using_p50_and_lm_weight() {
        let base = parse_speller_bench_report(
            "base",
            &report_json(88.0, 97.0, 50.0, None, None, 0, 0.0, None),
        )
        .unwrap();
        let a = parse_speller_bench_report(
            "a_slow",
            &report_json(90.0 + 1e-10, 99.0, 60.0, None, None, 0, 0.5, None),
        )
        .unwrap();
        let b = parse_speller_bench_report(
            "b_fast",
            &report_json(90.0, 99.0 - 1e-10, 40.0, None, None, 0, 0.5, None),
        )
        .unwrap();
        let sel = select_morphlm(&base, &[a, b], &MorphLmSelectConfig::default()).unwrap();
        assert_eq!(sel.selected_label, "b_fast");
    }

    #[test]
    fn candidate_sort_order_is_transitive_across_eps_steps() {
        // Three values spaced by 0.8 * TIE_EPS used to violate transitivity under epsilon equality.
        let step = 0.8 * TIE_EPS;
        let base = parse_speller_bench_report(
            "base",
            &report_json(80.0, 90.0, 50.0, None, None, 0, 0.0, None),
        )
        .unwrap();
        let items = [
            parse_speller_bench_report(
                "c0",
                &report_json(90.0, 99.0, 10.0, None, None, 0, 0.5, None),
            )
            .unwrap(),
            parse_speller_bench_report(
                "c1",
                &report_json(90.0 + step, 99.0, 20.0, None, None, 0, 0.5, None),
            )
            .unwrap(),
            parse_speller_bench_report(
                "c2",
                &report_json(90.0 + 2.0 * step, 99.0, 30.0, None, None, 0, 0.5, None),
            )
            .unwrap(),
        ];
        for i in 0..3 {
            for j in 0..3 {
                for k in 0..3 {
                    let ab = cmp_candidate(&items[i], &items[j]);
                    let bc = cmp_candidate(&items[j], &items[k]);
                    let ac = cmp_candidate(&items[i], &items[k]);
                    if ab != Ordering::Greater && bc != Ordering::Greater {
                        assert_ne!(ac, Ordering::Greater, "non-transitive at ({i}, {j}, {k})");
                    }
                    if ab == Ordering::Equal && bc == Ordering::Equal {
                        assert_eq!(ac, Ordering::Equal, "non-transitive eq at ({i}, {j}, {k})");
                    }
                }
            }
        }
        let sel = select_morphlm(&base, &items, &MorphLmSelectConfig::default()).unwrap();
        assert_eq!(sel.selected_label, "c2");
    }

    #[test]
    fn fails_candidate_missing_a_single_baseline_grammar_suggest_tier() {
        let base = parse_speller_bench_report(
            "base",
            r#"{
                "lang": "tur",
                "lmUnitsPerNat": 0.0,
                "contextual": {"ctx_200": {"count": 200, "top1Pct": 88.0, "top5Pct": 98.0, "latencyP50Ms": 50.0}},
                "grammar": {
                    "suggest": {
                        "d1_kbd": {"count": 200, "top1Pct": 90.0, "top5Pct": 99.0, "latencyP50Ms": 10.0},
                        "d2": {"count": 200, "top1Pct": 70.0, "top5Pct": 85.0, "latencyP50Ms": 20.0, "stopReasonCounts": {"deadline": 3}}
                    }
                }
            }"#,
        )
        .unwrap();
        let dropped_d2 = parse_speller_bench_report(
            "dropped_d2",
            r#"{
                "lang": "tur",
                "lmUnitsPerNat": 0.5,
                "contextual": {"ctx_200": {"count": 200, "top1Pct": 95.0, "top5Pct": 99.0, "latencyP50Ms": 40.0}},
                "grammar": {
                    "suggest": {
                        "d1_kbd": {"count": 200, "top1Pct": 90.0, "top5Pct": 99.0, "latencyP50Ms": 10.0}
                    }
                }
            }"#,
        )
        .unwrap();
        let sel = select_morphlm(&base, &[dropped_d2], &MorphLmSelectConfig::default()).unwrap();
        assert!(sel.selected_baseline);
        let reasons = sel.candidates[0].failure_reasons.join("; ");
        assert!(reasons.contains("d2"), "got {reasons}");
    }
}
