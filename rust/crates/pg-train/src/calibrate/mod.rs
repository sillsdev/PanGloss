//! Pure-Rust L2-shrunk pack-time speller weight calibrator.

mod eval;
mod ingest;
mod morphlm_select;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use eval::{candidate_cost, candidate_cost_and_grad, evaluate_queries, loss_and_grad};
pub use ingest::{parse_queries_jsonl, parse_query_line, IngestSummary, FEATURES_V1_SCHEMA};
pub use morphlm_select::{
    parse_speller_bench_report, select_morphlm, BenchReportSummary, CandidateDeltas,
    CandidateEvaluation, MorphLmParams, MorphLmSelectConfig, MorphLmSelectError,
    MorphLmSelectReport, DEFAULT_MAX_DEADLINE_INCREASE, DEFAULT_MAX_HIJACK,
    DEFAULT_MAX_RARE_DROP_PP,
};

/// Number of tunable weights in `WeightVector`.
pub const N_WEIGHTS: usize = 7;

/// Valid inclusive box bounds `[min, max]` for each weight in `WeightVector`.
pub const WEIGHT_BOUNDS: [(f64, f64); N_WEIGHTS] = [
    (0.0, 2.0),  // trng_units_per_nat
    (0.0, 5.0),  // attested_word_weight
    (0.0, 5.0),  // doc_word_weight
    (0.0, 5.0),  // doc_recency_weight
    (0.0, 15.0), // lm_units_per_nat
    (0.0, 1.0),  // entropy_gate_strength
    (0.5, 2.0),  // vouched_cost_scale
];

/// Seven tunable speller ranking weights matching PanGloss `SuggestWeights` + `MorphLmScoringConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeightVector {
    pub trng_units_per_nat: f64,
    pub attested_word_weight: f64,
    pub doc_word_weight: f64,
    pub doc_recency_weight: f64,
    pub lm_units_per_nat: f64,
    pub entropy_gate_strength: f64,
    pub vouched_cost_scale: f64,
}

impl Default for WeightVector {
    fn default() -> Self {
        Self {
            trng_units_per_nat: 0.033,
            attested_word_weight: 0.662,
            doc_word_weight: 0.032,
            doc_recency_weight: 0.0,
            lm_units_per_nat: 0.35,
            entropy_gate_strength: 0.0,
            vouched_cost_scale: 1.0,
        }
    }
}

impl WeightVector {
    /// Convert weights to fixed-order array matching `WEIGHT_BOUNDS`.
    pub fn as_array(self) -> [f64; N_WEIGHTS] {
        [
            self.trng_units_per_nat,
            self.attested_word_weight,
            self.doc_word_weight,
            self.doc_recency_weight,
            self.lm_units_per_nat,
            self.entropy_gate_strength,
            self.vouched_cost_scale,
        ]
    }

    /// Construct from array, clamping every coordinate into `WEIGHT_BOUNDS`.
    pub fn from_array_clamped(vals: [f64; N_WEIGHTS]) -> Self {
        let mut c = [0.0f64; N_WEIGHTS];
        for i in 0..N_WEIGHTS {
            let (lo, hi) = WEIGHT_BOUNDS[i];
            c[i] = vals[i].clamp(lo, hi);
        }
        Self {
            trng_units_per_nat: c[0],
            attested_word_weight: c[1],
            doc_word_weight: c[2],
            doc_recency_weight: c[3],
            lm_units_per_nat: c[4],
            entropy_gate_strength: c[5],
            vouched_cost_scale: c[6],
        }
    }

    /// Linearly interpolate from `self` toward `other` by `alpha` in `[0, 1]`, clamped to bounds.
    pub fn lerp(self, other: Self, alpha: f64) -> Self {
        let a = self.as_array();
        let b = other.as_array();
        let t = alpha.clamp(0.0, 1.0);
        let mut out = [0.0f64; N_WEIGHTS];
        for i in 0..N_WEIGHTS {
            out[i] = a[i] + t * (b[i] - a[i]);
        }
        Self::from_array_clamped(out)
    }

    /// Verify every weight is finite and inside `WEIGHT_BOUNDS`.
    pub fn validate(self) -> Result<(), CalibrationError> {
        let names = [
            "trng_units_per_nat",
            "attested_word_weight",
            "doc_word_weight",
            "doc_recency_weight",
            "lm_units_per_nat",
            "entropy_gate_strength",
            "vouched_cost_scale",
        ];
        for (i, &val) in self.as_array().iter().enumerate() {
            let (lo, hi) = WEIGHT_BOUNDS[i];
            if !val.is_finite() || !(lo..=hi).contains(&val) {
                return Err(CalibrationError::InvalidConfig(format!(
                    "{}={val} out of bounds [{lo}, {hi}]",
                    names[i]
                )));
            }
        }
        Ok(())
    }

    /// Emit strict `pangloss-suggest-weights/v1` TOML accepted by `pg-service`.
    pub fn to_suggest_weights_toml(&self, language: &str, fallback_reason: Option<&str>) -> String {
        self.to_suggest_weights_toml_with_morphlm(language, fallback_reason, None, true)
    }

    /// Emit `pangloss-suggest-weights/v1` TOML, optionally merging `[morphlm]` parameters from `select-morphlm`.
    pub fn to_suggest_weights_toml_with_morphlm(
        &self,
        language: &str,
        fallback_reason: Option<&str>,
        morphlm_extra: Option<&MorphLmParams>,
        include_morphlm_section: bool,
    ) -> String {
        let lang = normalize_language(language);
        let lang_toml = serde_json::to_string(&lang).unwrap_or_else(|_| "\"default\"".to_owned());
        let note = match fallback_reason {
            Some(reason) => {
                let clean: String = reason
                    .chars()
                    .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
                    .collect();
                format!("# calibration fallback_reason = {clean}")
            }
            None => "# calibration fallback_reason = none".to_owned(),
        };
        let header_morphlm = if include_morphlm_section {
            String::new()
        } else {
            format!(
                "# lm_units_per_nat = {:.6}\n# entropy_gate_strength = {:.6}\n",
                self.lm_units_per_nat + 0.0,
                self.entropy_gate_strength + 0.0,
            )
        };
        let morphlm_section = if include_morphlm_section {
            let affix_weight = morphlm_extra.and_then(|p| p.affix_weight).unwrap_or(0.0) + 0.0;
            let bayes_lift_alpha = morphlm_extra
                .and_then(|p| p.bayes_lift_alpha)
                .unwrap_or(0.0)
                + 0.0;
            let temperature = morphlm_extra.and_then(|p| p.temperature).unwrap_or(1.0) + 0.0;
            format!(
                "\n[morphlm]\n\
                 lm_units_per_nat = {:.6}\n\
                 affix_weight = {:.6}\n\
                 bayes_lift_alpha = {:.6}\n\
                 entropy_gate_strength = {:.6}\n\
                 temperature = {:.6}\n",
                self.lm_units_per_nat + 0.0,
                affix_weight,
                bayes_lift_alpha,
                self.entropy_gate_strength + 0.0,
                temperature,
            )
        } else {
            String::new()
        };
        format!(
            "# pangloss-suggest-weights/v1 generated by pg-train calibrate-weights\n\
             {note}\n\
             {header_morphlm}\n\
             format = \"pangloss-suggest-weights/v1\"\n\
             language = {lang_toml}\n\
             \n\
             [edit]\n\
             sub = 1.0\n\
             ins = 1.0\n\
             del = 1.0\n\
             trans = 1.0\n\
             \n\
             [variant]\n\
             case = 0.0\n\
             diacritic = 0.0\n\
             script = 0.0\n\
             \n\
             [tier]\n\
             edit1_offset = 0.0\n\
             edit2_offset = 101.0\n\
             \n\
             [wordlist]\n\
             vouched_cost_scale = {:.6}\n\
             \n\
             [frequency]\n\
             units_per_nat = {:.6}\n\
             document_weight = 0.0\n\
             attested_word_weight = {:.6}\n\
             doc_word_weight = {:.6}\n\
             doc_recency_weight = {:.6}\n\
             \n\
             [keyboard]\n\
             scale = 1.0\n\
             {morphlm_section}",
            self.vouched_cost_scale + 0.0,
            self.trng_units_per_nat + 0.0,
            self.attested_word_weight + 0.0,
            self.doc_word_weight + 0.0,
            self.doc_recency_weight + 0.0,
        )
    }
}

/// One candidate ranking item in a calibration query.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct CalibrationCandidate {
    pub is_gold: bool,
    pub tier_offset: f64,
    pub edit_cost: f64,
    pub trng_shape_nll: f64,
    pub trng_attested_bonus: f64,
    pub lm_nll: f64,
    pub lm_entropy: f64,
    pub doc_word_bonus: f64,
    pub doc_recency: f64,
    pub is_vouched: bool,
}

fn default_category() -> String {
    "default".to_owned()
}

fn normalize_language(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "default".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// One candidate-ranked query with group/language tag and stress category; extra metadata keys are allowed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationQuery {
    #[serde(alias = "lang")]
    pub group: String,
    #[serde(default = "default_category")]
    pub category: String,
    pub candidates: Vec<CalibrationCandidate>,
}

/// Configuration for L2-shrunk calibration, non-regression gates, and LOLO cross-validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CalibrationConfig {
    pub tau_loss: f64,
    pub shrinkage_lambda: f64,
    pub min_dev_queries: usize,
    pub max_rare_drop_pp: f64,
    pub max_hijack_rate: f64,
    pub max_iters: usize,
    pub learning_rate: f64,
    pub tol: f64,
    pub run_lolo: bool,
    pub v1_only: bool,
    pub language: String,
    pub prior: WeightVector,
}

impl Default for CalibrationConfig {
    fn default() -> Self {
        Self {
            tau_loss: 1.0,
            shrinkage_lambda: 1.0,
            min_dev_queries: 50,
            max_rare_drop_pp: 0.5,
            max_hijack_rate: 0.01,
            max_iters: 400,
            learning_rate: 0.05,
            tol: 1e-7,
            run_lolo: true,
            v1_only: false,
            language: "default".to_owned(),
            prior: WeightVector::default(),
        }
    }
}

impl CalibrationConfig {
    /// Return the effective prior, zeroing non-v1 Morph-LM weights when `v1_only` is enabled.
    pub fn effective_prior(&self) -> WeightVector {
        let mut p = self.prior;
        if self.v1_only {
            p.lm_units_per_nat = 0.0;
            p.entropy_gate_strength = 0.0;
        }
        p
    }
    /// Validate every calibration hyperparameter is finite and within safe domain bounds.
    pub fn validate(&self) -> Result<(), CalibrationError> {
        if !self.tau_loss.is_finite() || self.tau_loss <= 0.0 {
            return Err(CalibrationError::InvalidConfig(format!(
                "tau_loss={} must be finite and > 0",
                self.tau_loss
            )));
        }
        if !self.shrinkage_lambda.is_finite() || self.shrinkage_lambda < 0.0 {
            return Err(CalibrationError::InvalidConfig(format!(
                "shrinkage_lambda={} must be finite and >= 0",
                self.shrinkage_lambda
            )));
        }
        if !self.max_rare_drop_pp.is_finite() || self.max_rare_drop_pp < 0.0 {
            return Err(CalibrationError::InvalidConfig(format!(
                "max_rare_drop_pp={} must be finite and >= 0",
                self.max_rare_drop_pp
            )));
        }
        if !self.max_hijack_rate.is_finite() || !(0.0..=1.0).contains(&self.max_hijack_rate) {
            return Err(CalibrationError::InvalidConfig(format!(
                "max_hijack_rate={} must be in [0, 1]",
                self.max_hijack_rate
            )));
        }
        if self.max_iters == 0 {
            return Err(CalibrationError::InvalidConfig(
                "max_iters must be >= 1".to_owned(),
            ));
        }
        if !self.learning_rate.is_finite() || self.learning_rate <= 0.0 {
            return Err(CalibrationError::InvalidConfig(format!(
                "learning_rate={} must be finite and > 0",
                self.learning_rate
            )));
        }
        if !self.tol.is_finite() || self.tol < 0.0 {
            return Err(CalibrationError::InvalidConfig(format!(
                "tol={} must be finite and >= 0",
                self.tol
            )));
        }
        self.prior.validate()
    }
}

/// Per-category accuracy, mean NLL, and vouched hijack metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoryMetrics {
    pub n_queries: usize,
    pub mean_nll: f64,
    pub top1_rate: f64,
    pub top5_rate: f64,
    pub vouched_hijack_rate: f64,
}

/// Aggregate evaluation metrics across a query set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationMetrics {
    pub n_queries: usize,
    pub mean_nll: f64,
    pub top1_rate: f64,
    pub top5_rate: f64,
    pub by_category: BTreeMap<String, CategoryMetrics>,
}

/// Verdict for one non-regression safety gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateVerdict {
    pub name: String,
    pub passed: bool,
    #[serde(default)]
    pub skipped: bool,
    pub value: f64,
    pub threshold: f64,
    pub detail: String,
}

/// One held-out group fold in Leave-One-Group-Out cross-validation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoloFoldReport {
    pub group: String,
    pub n_train: usize,
    pub n_eval: usize,
    pub weights: WeightVector,
    pub fallback_reason: Option<String>,
    pub default_metrics: CalibrationMetrics,
    pub oof_metrics: CalibrationMetrics,
}

/// Aggregated Leave-One-Group-Out cross-validation summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoloReport {
    pub folds: Vec<LoloFoldReport>,
    pub n_queries: usize,
    pub default_top1_rate: f64,
    pub oof_top1_rate: f64,
    pub delta_top1_pp: f64,
    pub default_top5_rate: f64,
    pub oof_top5_rate: f64,
    pub delta_top5_pp: f64,
    pub default_mean_nll: f64,
    pub oof_mean_nll: f64,
    pub delta_mean_nll: f64,
}

/// Structured report emitted by `calibrate_weights`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CalibrationReport {
    pub language: String,
    pub n_dev: usize,
    pub prior_weights: WeightVector,
    pub raw_weights: WeightVector,
    pub calibrated_weights: WeightVector,
    pub shrink_alpha: f64,
    pub effective_shrinkage_lambda: f64,
    pub fallback_reason: Option<String>,
    pub gates_passed: bool,
    pub gate_verdicts: Vec<GateVerdict>,
    pub default_metrics: CalibrationMetrics,
    pub calibrated_metrics: CalibrationMetrics,
    pub lolo: Option<LoloReport>,
}

/// Errors returned while validating inputs or calibrating speller weights.
#[derive(Debug, Error)]
pub enum CalibrationError {
    #[error("invalid calibration config: {0}")]
    InvalidConfig(String),
    #[error("invalid calibration query: {0}")]
    InvalidQuery(String),
    #[error("invalid calibration input: {0}")]
    InvalidInput(String),
    #[error("numerical failure during calibration: {0}")]
    NonFinite(String),
}

/// Validate query candidates contain finite features and at least one gold candidate.
pub fn validate_queries(queries: &[CalibrationQuery]) -> Result<(), CalibrationError> {
    if queries.is_empty() {
        return Err(CalibrationError::InvalidQuery(
            "feature query list must be non-empty".to_owned(),
        ));
    }
    for (qi, q) in queries.iter().enumerate() {
        if q.group.trim().is_empty() {
            return Err(CalibrationError::InvalidQuery(format!(
                "query {qi}: group/lang must be non-empty"
            )));
        }
        if q.candidates.is_empty() {
            return Err(CalibrationError::InvalidQuery(format!(
                "query {qi}: candidates must be non-empty"
            )));
        }
        let mut has_gold = false;
        for (ci, c) in q.candidates.iter().enumerate() {
            let vals = [
                c.tier_offset,
                c.edit_cost,
                c.trng_shape_nll,
                c.trng_attested_bonus,
                c.lm_nll,
                c.lm_entropy,
                c.doc_word_bonus,
                c.doc_recency,
            ];
            if vals.iter().any(|v| !v.is_finite()) {
                return Err(CalibrationError::InvalidQuery(format!(
                    "query {qi} candidate {ci}: contains non-finite feature"
                )));
            }
            if c.tier_offset < 0.0 {
                return Err(CalibrationError::InvalidQuery(format!(
                    "query {qi} candidate {ci}: tier_offset must be >= 0, got {}",
                    c.tier_offset
                )));
            }
            if c.is_gold {
                has_gold = true;
            }
        }
        if !has_gold {
            return Err(CalibrationError::InvalidQuery(format!(
                "query {qi}: must contain at least one is_gold candidate"
            )));
        }
    }
    Ok(())
}

/// Fit box-constrained weights minimizing listwise softmax NLL plus L2 shrinkage toward `cfg.prior`.
pub fn fit_weights(
    queries: &[CalibrationQuery],
    cfg: &CalibrationConfig,
) -> Result<WeightVector, CalibrationError> {
    cfg.validate()?;
    validate_queries(queries)?;

    let prior = cfg.effective_prior();
    let mut w = prior.as_array();
    let mut best_w = w;
    let (mut best_loss, mut grad) =
        loss_and_grad(queries, &WeightVector::from_array_clamped(w), cfg);
    if !best_loss.is_finite() || grad.iter().any(|g| !g.is_finite()) {
        return Err(CalibrationError::NonFinite("initial objective".to_owned()));
    }
    // Only lm_units_per_nat [4] and entropy_gate_strength [5] remain outside SuggestWeights v1.
    let fixed_v1 = [false, false, false, false, true, true, false];

    let mut m = [0.0f64; N_WEIGHTS];
    let mut v = [0.0f64; N_WEIGHTS];
    let beta1 = 0.9f64;
    let beta2 = 0.999f64;
    let eps = 1e-8f64;

    for iter in 0..cfg.max_iters {
        let t = (iter + 1) as f64;
        let b1_corr = 1.0 - beta1.powf(t);
        let b2_corr = 1.0 - beta2.powf(t);
        let lr_t = cfg.learning_rate / (1.0 + 0.01 * (iter as f64));
        let mut max_step = 0.0f64;
        let mut next_w = [0.0f64; N_WEIGHTS];

        for i in 0..N_WEIGHTS {
            if cfg.v1_only && fixed_v1[i] {
                next_w[i] = 0.0;
                continue;
            }
            m[i] = beta1 * m[i] + (1.0 - beta1) * grad[i];
            v[i] = beta2 * v[i] + (1.0 - beta2) * grad[i] * grad[i];
            let m_hat = m[i] / b1_corr;
            let v_hat = v[i] / b2_corr;
            let step = lr_t * m_hat / (v_hat.sqrt() + eps);
            let (lo, hi) = WEIGHT_BOUNDS[i];
            next_w[i] = (w[i] - step).clamp(lo, hi);
            let delta = (next_w[i] - w[i]).abs();
            if delta > max_step {
                max_step = delta;
            }
        }

        w = next_w;
        let (loss, next_grad) = loss_and_grad(queries, &WeightVector::from_array_clamped(w), cfg);
        if !loss.is_finite() || next_grad.iter().any(|g| !g.is_finite()) {
            return Err(CalibrationError::NonFinite(format!("iter {iter}")));
        }
        if loss < best_loss {
            best_loss = loss;
            best_w = w;
        }
        grad = next_grad;
        if max_step <= cfg.tol {
            break;
        }
    }

    Ok(WeightVector::from_array_clamped(best_w))
}

struct FitGateOutcome {
    raw_weights: WeightVector,
    calibrated_weights: WeightVector,
    shrink_alpha: f64,
    fallback_reason: Option<String>,
    gate_verdicts: Vec<GateVerdict>,
    default_metrics: CalibrationMetrics,
    calibrated_metrics: CalibrationMetrics,
}

fn fit_and_gate(
    queries: &[CalibrationQuery],
    cfg: &CalibrationConfig,
) -> Result<FitGateOutcome, CalibrationError> {
    let prior = cfg.effective_prior();
    let default_metrics = evaluate_queries(queries, &prior, cfg.tau_loss);
    let raw_weights = fit_weights(queries, cfg)?;
    let raw_metrics = evaluate_queries(queries, &raw_weights, cfg.tau_loss);
    let raw_verdicts = eval::check_gates(&default_metrics, &raw_metrics, cfg);
    if raw_verdicts.iter().all(|v| v.passed) {
        return Ok(FitGateOutcome {
            raw_weights,
            calibrated_weights: raw_weights,
            shrink_alpha: 1.0,
            fallback_reason: None,
            gate_verdicts: raw_verdicts,
            default_metrics,
            calibrated_metrics: raw_metrics,
        });
    }

    let (alpha, shrunk_w, shrunk_metrics, shrunk_verdicts) =
        eval::shrink_to_pass_gates(queries, &default_metrics, &prior, &raw_weights, cfg);
    let reason = if alpha == 0.0 {
        "gate_fallback_to_default"
    } else {
        "gate_shrinkage"
    };
    Ok(FitGateOutcome {
        raw_weights,
        calibrated_weights: shrunk_w,
        shrink_alpha: alpha,
        fallback_reason: Some(reason.to_owned()),
        gate_verdicts: shrunk_verdicts,
        default_metrics,
        calibrated_metrics: shrunk_metrics,
    })
}

/// Run L2-shrunk calibration with `min_dev` guardrail, non-regression gates, and optional LOLO CV.
pub fn calibrate_weights(
    queries: &[CalibrationQuery],
    cfg: &CalibrationConfig,
) -> Result<CalibrationReport, CalibrationError> {
    cfg.validate()?;
    validate_queries(queries)?;

    let n_dev = queries.len();
    let eff_lambda = cfg.shrinkage_lambda / (n_dev as f64).sqrt();
    let prior = cfg.effective_prior();
    let language = normalize_language(&cfg.language);

    if n_dev < cfg.min_dev_queries {
        let default_metrics = evaluate_queries(queries, &prior, cfg.tau_loss);
        let verdicts = eval::check_gates(&default_metrics, &default_metrics, cfg);
        let gates_passed = verdicts.iter().all(|v| v.passed);
        return Ok(CalibrationReport {
            language,
            n_dev,
            prior_weights: prior,
            raw_weights: prior,
            calibrated_weights: prior,
            shrink_alpha: 0.0,
            effective_shrinkage_lambda: eff_lambda,
            fallback_reason: Some("insufficient_dev_samples".to_owned()),
            gates_passed,
            gate_verdicts: verdicts,
            calibrated_metrics: default_metrics.clone(),
            default_metrics,
            lolo: None,
        });
    }

    let FitGateOutcome {
        raw_weights,
        calibrated_weights,
        shrink_alpha,
        fallback_reason,
        gate_verdicts,
        default_metrics,
        calibrated_metrics,
    } = fit_and_gate(queries, cfg)?;
    let gates_passed = gate_verdicts.iter().all(|v| v.passed);

    let lolo = if cfg.run_lolo {
        run_lolo_cv(queries, cfg)?
    } else {
        None
    };

    Ok(CalibrationReport {
        language,
        n_dev,
        prior_weights: prior,
        raw_weights,
        calibrated_weights,
        shrink_alpha,
        effective_shrinkage_lambda: eff_lambda,
        fallback_reason,
        gates_passed,
        gate_verdicts,
        default_metrics,
        calibrated_metrics,
        lolo,
    })
}

fn run_lolo_cv(
    queries: &[CalibrationQuery],
    cfg: &CalibrationConfig,
) -> Result<Option<LoloReport>, CalibrationError> {
    let groups: BTreeSet<&str> = queries.iter().map(|q| q.group.as_str()).collect();
    if groups.len() < 2 {
        return Ok(None);
    }

    let mut folds = Vec::with_capacity(groups.len());
    let mut total_n = 0usize;
    let mut def_nll_sum = 0.0f64;
    let mut oof_nll_sum = 0.0f64;
    let mut def_top1_sum = 0.0f64;
    let mut oof_top1_sum = 0.0f64;
    let mut def_top5_sum = 0.0f64;
    let mut oof_top5_sum = 0.0f64;

    for group in groups {
        let train: Vec<CalibrationQuery> = queries
            .iter()
            .filter(|q| q.group != group)
            .cloned()
            .collect();
        let eval_set: Vec<CalibrationQuery> = queries
            .iter()
            .filter(|q| q.group == group)
            .cloned()
            .collect();

        let prior = cfg.effective_prior();
        let (weights, fallback_reason) = if train.len() < cfg.min_dev_queries {
            (prior, Some("insufficient_dev_samples".to_owned()))
        } else {
            let outcome = fit_and_gate(&train, cfg)?;
            (outcome.calibrated_weights, outcome.fallback_reason)
        };
        let default_m = evaluate_queries(&eval_set, &prior, cfg.tau_loss);
        let oof_m = evaluate_queries(&eval_set, &weights, cfg.tau_loss);

        let k = eval_set.len() as f64;
        total_n += eval_set.len();
        def_nll_sum += default_m.mean_nll * k;
        oof_nll_sum += oof_m.mean_nll * k;
        def_top1_sum += default_m.top1_rate * k;
        oof_top1_sum += oof_m.top1_rate * k;
        def_top5_sum += default_m.top5_rate * k;
        oof_top5_sum += oof_m.top5_rate * k;

        folds.push(LoloFoldReport {
            group: group.to_owned(),
            n_train: train.len(),
            n_eval: eval_set.len(),
            weights,
            fallback_reason,
            default_metrics: default_m,
            oof_metrics: oof_m,
        });
    }

    let denom = total_n as f64;
    let default_top1_rate = def_top1_sum / denom;
    let oof_top1_rate = oof_top1_sum / denom;
    let default_top5_rate = def_top5_sum / denom;
    let oof_top5_rate = oof_top5_sum / denom;
    let default_mean_nll = def_nll_sum / denom;
    let oof_mean_nll = oof_nll_sum / denom;

    Ok(Some(LoloReport {
        folds,
        n_queries: total_n,
        default_top1_rate,
        oof_top1_rate,
        delta_top1_pp: (oof_top1_rate - default_top1_rate) * 100.0,
        default_top5_rate,
        oof_top5_rate,
        delta_top5_pp: (oof_top5_rate - default_top5_rate) * 100.0,
        default_mean_nll,
        oof_mean_nll,
        delta_mean_nll: oof_mean_nll - default_mean_nll,
    }))
}
