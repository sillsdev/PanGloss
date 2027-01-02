//! Per-candidate feature logging for `pangloss speller-bench --dump-features <path.jsonl>`.

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use pg_service::cost_table::CostTableWire;
use pg_service::ops::keyboard::{answer as keyboard_answer, KeyboardCostTableRequest};
use pg_service::ops::suggest::{
    SuggestGroup, SuggestReading, SuggestRequest, SuggestWeightsUsed, SuggestionKind,
};
use pg_service::ranking::CandidateSignalBreakdown;
use pg_service::suggest_weights::SuggestWeights;
use pg_service::{CallCtx, CancelToken, Op, Request, Response, Session, Source};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use super::{opt_pct, percentile_ms, SpellerBenchConfig, SpellerBenchError, SuggestTierReport};

/// Versioned schema discriminator emitted on every `--dump-features` JSONL line.
pub const FEATURES_SCHEMA: &str = "pangloss.speller_bench.features/v1";

/// Optional Morph-LM scoring overrides forwarded to `SuggestRequest`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct LmKnobs {
    pub(super) affix_weight: Option<f64>,
    pub(super) bayes_lift_alpha: Option<f64>,
    pub(super) entropy_gate_strength: Option<f64>,
    pub(super) temperature: Option<f64>,
}

impl LmKnobs {
    pub(super) fn from_config(config: &SpellerBenchConfig) -> Self {
        Self {
            affix_weight: config.lm_affix_weight,
            bayes_lift_alpha: config.lm_bayes_lift_alpha,
            entropy_gate_strength: config.lm_entropy_gate_strength,
            temperature: config.lm_temperature,
        }
    }
}

/// Validates optional Morph-LM scoring overrides identically to `SuggestRequest::validate`.
pub(super) fn validate_lm_knobs(config: &SpellerBenchConfig) -> Result<(), String> {
    if let Some(v) = config.lm_affix_weight {
        if !v.is_finite() || v < 0.0 {
            return Err(format!(
                "lmAffixWeight must be a finite number >= 0, got {v}"
            ));
        }
    }
    if let Some(v) = config.lm_bayes_lift_alpha {
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(format!(
                "lmBayesLiftAlpha must be a finite number from 0 to 1, got {v}"
            ));
        }
    }
    if let Some(v) = config.lm_entropy_gate_strength {
        if !v.is_finite() || !(0.0..=1.0).contains(&v) {
            return Err(format!(
                "lmEntropyGateStrength must be a finite number from 0 to 1, got {v}"
            ));
        }
    }
    if let Some(v) = config.lm_temperature {
        if !v.is_finite() || v <= 0.0 || !(1.0 / v).is_finite() {
            return Err(format!(
                "lmTemperature must be a finite positive number with a finite reciprocal, got {v}"
            ));
        }
    }
    Ok(())
}

/// Checks obvious writability failures before a potentially long benchmark run.
pub(crate) fn check_target_writable(path: &str) -> Result<(), String> {
    if path.is_empty() {
        return Err("write --dump-features: path is empty".to_string());
    }
    let p = Path::new(path);
    if p.is_dir() {
        return Err(format!("write {path}: target is a directory"));
    }
    if let Some(parent) = p.parent() {
        if !parent.as_os_str().is_empty() && !parent.is_dir() {
            return Err(format!(
                "write {path}: parent directory does not exist: {}",
                parent.display()
            ));
        }
    }
    Ok(())
}

/// Preloaded `--suggest-weights` TOML text and parsed weights shared across every query in a run.
pub(super) struct LoadedSuggestWeights {
    pub(super) weights: SuggestWeights,
    pub(super) text: String,
}

/// Loads and validates an optional `--suggest-weights` TOML file once before evaluation.
pub(super) fn load_suggest_weights(
    path: Option<&str>,
) -> Result<Option<LoadedSuggestWeights>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read --suggest-weights {path}: {e}"))?;
    let weights = SuggestWeights::from_text(&text)
        .map_err(|e| format!("invalid --suggest-weights {path}: {}", e.message))?;
    Ok(Some(LoadedSuggestWeights { weights, text }))
}

pub(super) fn evaluate_suggest_tiers<F>(
    tiers: &BTreeMap<String, Vec<(String, String)>>,
    mut recorder: Option<&mut FeatureRecorder>,
    mut suggest_fn: F,
) -> Result<BTreeMap<String, SuggestTierReport>, SpellerBenchError>
where
    F: FnMut(&str) -> Result<SuggestWordOutcome, String>,
{
    let mut out = BTreeMap::new();
    for (tier, pairs) in tiers {
        let mut top1 = 0usize;
        let mut top3 = 0usize;
        let mut top5 = 0usize;
        let mut complete_count = 0usize;
        let mut limit_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut stop_reason_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut morph_lm_applied_count = 0u64;
        let mut latencies = Vec::with_capacity(pairs.len());
        for (typo, target) in pairs {
            let target_nfc: String = target.nfc().collect();
            let started = Instant::now();
            let outcome = suggest_fn(typo).map_err(SpellerBenchError::Internal)?;
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            latencies.push(elapsed_ms);
            if let Some(rec) = recorder.as_deref_mut() {
                rec.record(
                    "isolated",
                    tier,
                    typo,
                    &target_nfc,
                    None,
                    &[],
                    &[],
                    elapsed_ms,
                    &outcome,
                )
                .map_err(SpellerBenchError::OutputUnwritable)?;
            }
            if outcome.complete {
                complete_count += 1;
            }
            for limit in outcome.limits {
                *limit_counts.entry(limit).or_insert(0) += 1;
            }
            if let Some(reason) = outcome.stop_reason {
                *stop_reason_counts.entry(reason).or_insert(0) += 1;
            }
            if outcome.morph_lm_applied {
                morph_lm_applied_count += 1;
            }
            if let Some(pos) = outcome.words.iter().position(|s| s == &target_nfc) {
                if pos < 1 {
                    top1 += 1;
                }
                if pos < 3 {
                    top3 += 1;
                }
                if pos < 5 {
                    top5 += 1;
                }
            }
        }
        let count = pairs.len();
        out.insert(
            tier.clone(),
            SuggestTierReport {
                count,
                top1,
                top3,
                top5,
                top1_pct: opt_pct(top1, count),
                top3_pct: opt_pct(top3, count),
                top5_pct: opt_pct(top5, count),
                complete_count,
                complete_pct: opt_pct(complete_count, count),
                latency_p50_ms: percentile_ms(&mut latencies, 0.50),
                latency_p95_ms: percentile_ms(&mut latencies, 0.95),
                limit_counts,
                stop_reason_counts,
                morph_lm_applied_count,
            },
        );
    }
    Ok(out)
}

pub(super) fn load_cost_table(lang: &str) -> Option<(CostTableWire, String)> {
    if lang.eq_ignore_ascii_case("und") {
        return None;
    }
    let req = KeyboardCostTableRequest {
        language: Some(lang.to_string()),
        ..Default::default()
    };
    let ans = keyboard_answer(&req).ok()?;
    let id = ans.cost_table.id.clone();
    Some((ans.cost_table, id))
}

/// Summary of one `suggest` call returned to benchmark evaluators.
pub(super) struct SuggestWordOutcome {
    pub(super) words: Vec<String>,
    pub(super) complete: bool,
    pub(super) screen_state: Option<String>,
    pub(super) limits: Vec<String>,
    pub(super) stop_reason: Option<String>,
    pub(super) morph_lm_applied: bool,
    pub(super) weights_used: Option<SuggestWeightsUsed>,
    pub(super) captured: Option<CapturedSuggest>,
}

/// Rich group- and candidate-level signal metadata captured only when `--dump-features` is set.
#[derive(Debug, Clone)]
pub(super) struct CapturedSuggest {
    lang: Option<String>,
    status: String,
    max_edits_applied: u64,
    candidates_tried: u64,
    verified: u64,
    screened_out: u64,
    candidates_made: u64,
    counts_loaded: bool,
    scoring_basis: FeatureScoringBasis,
    weights: FeatureWeights,
    candidates: Vec<CapturedCandidate>,
}

#[derive(Debug, Clone)]
struct CapturedCandidate {
    word: String,
    kind: &'static str,
    edits: u8,
    cost: f64,
    origin: Option<&'static str>,
    log_prob: Option<f64>,
    edit_cost: f64,
    tier_offset: f64,
    trng_shape_nll: f64,
    trng_attested_bonus: f64,
    lm_nll: f64,
    lm_entropy: f64,
    doc_word_bonus: f64,
    doc_recency: f64,
    is_vouched: bool,
    script_changes: usize,
    reading_count: Option<usize>,
    analyses: Option<Vec<FeatureReading>>,
}

#[derive(Debug, Clone, Serialize)]
struct FeatureScoringBasis {
    training_shape: bool,
    word_counts: bool,
    document_shape: bool,
    document_words: bool,
    morph_lm: bool,
}

#[derive(Debug, Clone, Serialize)]
struct FeatureWeights {
    language: String,
    sha: String,
}

#[derive(Debug, Clone, Serialize)]
struct FeatureMorph {
    form: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    gloss: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    entry_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct FeatureReading {
    morphs: Vec<FeatureMorph>,
}

#[derive(Debug, Clone, Serialize)]
struct FeatureCandidate {
    rank: usize,
    word: String,
    is_gold: bool,
    kind: &'static str,
    edits: u8,
    cost: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_prob: Option<f64>,
    edit_cost: f64,
    tier_offset: f64,
    trng_shape_nll: f64,
    trng_attested_bonus: f64,
    lm_nll: f64,
    lm_entropy: f64,
    doc_word_bonus: f64,
    doc_recency: f64,
    is_vouched: bool,
    script_changes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    reading_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    analyses: Option<Vec<FeatureReading>>,
}

#[derive(Debug, Clone, Serialize)]
struct FeatureRow {
    schema: &'static str,
    mode: &'static str,
    case_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    lang: Option<String>,
    category: String,
    query: String,
    gold: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    decoy: Option<String>,
    left_ctx: Vec<String>,
    right_ctx: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lm_units_per_nat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lm_affix_weight: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lm_bayes_lift_alpha: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lm_entropy_gate_strength: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lm_temperature: Option<f64>,
    trng_loaded: bool,
    morphlm_loaded: bool,
    elapsed_ms: f64,
    complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stop_reason: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    limits: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    screen_state: Option<String>,
    status: String,
    max_edits_applied: u64,
    candidates_tried: u64,
    verified: u64,
    screened_out: u64,
    candidates_made: u64,
    counts_loaded: bool,
    scoring_basis: FeatureScoringBasis,
    weights: FeatureWeights,
    gold_rank: Option<usize>,
    candidate_count: usize,
    candidates: Vec<FeatureCandidate>,
}

fn kind_label(kind: SuggestionKind) -> &'static str {
    match kind {
        SuggestionKind::Script => "script",
        SuggestionKind::Case => "case",
        SuggestionKind::Diacritic => "diacritic",
        SuggestionKind::Edit => "edit",
    }
}

fn source_label(source: Source) -> &'static str {
    match source {
        Source::Grammar => "grammar",
        Source::Dictionary => "dictionary",
        Source::Wordlist => "wordlist",
        Source::Fieldworks => "fieldworks",
        Source::Policy => "policy",
    }
}

fn convert_analyses(readings: Vec<SuggestReading>) -> Vec<FeatureReading> {
    readings
        .into_iter()
        .map(|r| FeatureReading {
            morphs: r
                .morphs
                .into_iter()
                .map(|m| FeatureMorph {
                    form: m.form,
                    gloss: m.gloss,
                    category: m.category,
                    entry_id: m.entry_id,
                })
                .collect(),
        })
        .collect()
}

fn capture_group(group: &SuggestGroup, breakdowns: &[CandidateSignalBreakdown]) -> CapturedSuggest {
    let status = serde_json::to_value(group.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_string());
    let lang = group.language.clone().filter(|l| !l.trim().is_empty());
    let candidates = group
        .suggestions
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            let analyses = s.analyses.clone().map(convert_analyses);
            let reading_count = analyses.as_ref().map(Vec::len);
            let cost = serde_json::to_value(s)
                .ok()
                .and_then(|v| v["cost"].as_f64())
                .unwrap_or(0.0);
            let bd = breakdowns
                .get(idx)
                .copied()
                .unwrap_or_else(|| CandidateSignalBreakdown {
                    edit_cost: f64::from(s.edits),
                    is_vouched: matches!(s.source, Some(Source::Wordlist | Source::Fieldworks)),
                    ..CandidateSignalBreakdown::default()
                });
            CapturedCandidate {
                word: s.word.clone(),
                kind: kind_label(s.kind),
                edits: s.edits,
                cost,
                origin: s.source.map(source_label),
                log_prob: s.log_prob,
                edit_cost: bd.edit_cost,
                tier_offset: bd.tier_offset,
                trng_shape_nll: bd.trng_shape_nll,
                trng_attested_bonus: bd.trng_attested_bonus,
                lm_nll: bd.lm_nll,
                lm_entropy: bd.lm_entropy,
                doc_word_bonus: bd.doc_word_bonus,
                doc_recency: bd.doc_recency,
                is_vouched: bd.is_vouched,
                script_changes: s.changes.len(),
                reading_count,
                analyses,
            }
        })
        .collect();
    CapturedSuggest {
        lang,
        status,
        max_edits_applied: group.max_edits_applied,
        candidates_tried: group.candidates_tried,
        verified: group.verified,
        screened_out: group.screened_out,
        candidates_made: group.candidates_made,
        counts_loaded: group.counts_loaded,
        scoring_basis: FeatureScoringBasis {
            training_shape: group.scoring_basis.training_shape,
            word_counts: group.scoring_basis.word_counts,
            document_shape: group.scoring_basis.document_shape,
            document_words: group.scoring_basis.document_words,
            morph_lm: group.scoring_basis.morph_lm,
        },
        weights: FeatureWeights {
            language: group.weights.language.clone(),
            sha: group.weights.sha.clone(),
        },
        candidates,
    }
}

/// Calls `Op::Suggest` on `session`, capturing analyses and signal metadata only when `capture_features` is true.
#[allow(clippy::too_many_arguments)]
pub(super) fn suggest_grammar_word(
    session: &Session,
    word: &str,
    config: &SpellerBenchConfig,
    cost_table: Option<&CostTableWire>,
    suggest_weights: Option<&LoadedSuggestWeights>,
    context_left: &[String],
    context_right: &[String],
    capture_features: bool,
) -> Result<SuggestWordOutcome, String> {
    let token = CancelToken::new();
    let ctx = CallCtx {
        cancel: &token,
        marks: None,
    };
    let max_suggestions = if capture_features {
        config.top_k.max(20)
    } else {
        config.top_k
    };
    let suggest_req = SuggestRequest {
        word: word.to_string(),
        languages: None,
        max_suggestions: Some(max_suggestions as u64),
        max_edits: Some(config.max_edits),
        timeout_ms: Some(config.suggest_budget_ms),
        cost_table: cost_table.map(|t| Box::new(t.clone())),
        max_cost: None,
        first_answer_ms: None,
        max_candidates: Some(config.max_candidates),
        suggest_weights: suggest_weights.map(|lw| lw.text.clone()),
        suggest_weights_path: None,
        document_id: None,
        include_analyses: capture_features,
        lm_units_per_nat: config.lm_units_per_nat,
        lm_affix_weight: config.lm_affix_weight,
        lm_bayes_lift_alpha: config.lm_bayes_lift_alpha,
        lm_entropy_gate_strength: config.lm_entropy_gate_strength,
        lm_temperature: config.lm_temperature,
        context_left: context_left.to_vec(),
        context_right: context_right.to_vec(),
    };
    let scoring_config = suggest_req.morphlm_scoring_config();
    let req = Request {
        id: "bench-suggest".to_string(),
        schema_version: None,
        max_work: None,
        word_timeout_ms: None,
        max_mem_mib: None,
        op: Op::Suggest(suggest_req),
    };
    match pg_service::handle(session, req, &ctx) {
        Response::Result(ans) => {
            if let pg_service::AnswerBody::Suggest(body) = ans.body {
                let screen_state = body.screen.and_then(|s| {
                    serde_json::to_value(s)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                });
                let Some(group) = body.results.into_iter().next() else {
                    return Ok(SuggestWordOutcome {
                        words: Vec::new(),
                        complete: true,
                        screen_state,
                        limits: Vec::new(),
                        stop_reason: None,
                        morph_lm_applied: false,
                        weights_used: None,
                        captured: capture_features.then(|| CapturedSuggest {
                            lang: None,
                            status: "none".to_string(),
                            max_edits_applied: 0,
                            candidates_tried: 0,
                            verified: 0,
                            screened_out: 0,
                            candidates_made: 0,
                            counts_loaded: false,
                            scoring_basis: FeatureScoringBasis {
                                training_shape: false,
                                word_counts: false,
                                document_shape: false,
                                document_words: false,
                                morph_lm: false,
                            },
                            weights: FeatureWeights {
                                language: String::new(),
                                sha: String::new(),
                            },
                            candidates: Vec::new(),
                        }),
                    });
                };
                let captured = capture_features.then(|| {
                    let breakdowns = session.suggest_signal_breakdowns(
                        &group,
                        None,
                        context_left,
                        context_right,
                        scoring_config,
                        suggest_weights.map(|lw| &lw.weights),
                    );
                    capture_group(&group, &breakdowns)
                });
                let weights_used = Some(group.weights.clone());
                let stop_reason = group.stop_reason.and_then(|r| {
                    serde_json::to_value(r)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                });
                let morph_lm_applied = group.scoring_basis.morph_lm;
                let mut words: Vec<String> =
                    group.suggestions.into_iter().map(|s| s.word).collect();
                words.truncate(config.top_k);
                Ok(SuggestWordOutcome {
                    words,
                    complete: group.complete,
                    screen_state,
                    limits: group.limits,
                    stop_reason,
                    morph_lm_applied,
                    weights_used,
                    captured,
                })
            } else {
                Err("unexpected answer body for suggest".to_string())
            }
        }
        Response::Error(err) => Err(format!("suggest failed: {}", err.message)),
        Response::Partial(_) | Response::Bye(_) => {
            Err("unexpected non-result response for suggest".to_string())
        }
    }
}

enum FeatureSink {
    Streaming {
        writer: BufWriter<tempfile::NamedTempFile>,
        target: PathBuf,
    },
    #[cfg(test)]
    Memory(Vec<u8>),
}

/// Deterministic streaming writer emitting `--dump-features` JSONL via a same-directory temp file.
pub(super) struct FeatureRecorder {
    sink: FeatureSink,
    next_case_index: usize,
    lm_units_per_nat: Option<f64>,
    lm_knobs: LmKnobs,
    trng_loaded: bool,
    morphlm_loaded: bool,
}

impl FeatureRecorder {
    pub(super) fn new_streaming(
        path: &str,
        lm_units_per_nat: Option<f64>,
        lm_knobs: LmKnobs,
        trng_loaded: bool,
        morphlm_loaded: bool,
    ) -> Result<Self, String> {
        check_target_writable(path)?;
        let target = PathBuf::from(path);
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let temp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| format!("create temp file for {path}: {e}"))?;
        Ok(Self {
            sink: FeatureSink::Streaming {
                writer: BufWriter::new(temp),
                target,
            },
            next_case_index: 0,
            lm_units_per_nat,
            lm_knobs,
            trng_loaded,
            morphlm_loaded,
        })
    }

    #[cfg(test)]
    pub(super) fn new_memory(
        lm_units_per_nat: Option<f64>,
        lm_knobs: LmKnobs,
        trng_loaded: bool,
        morphlm_loaded: bool,
    ) -> Self {
        Self {
            sink: FeatureSink::Memory(Vec::new()),
            next_case_index: 0,
            lm_units_per_nat,
            lm_knobs,
            trng_loaded,
            morphlm_loaded,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &mut self,
        mode: &'static str,
        category: &str,
        query: &str,
        gold: &str,
        decoy: Option<&str>,
        left_ctx: &[String],
        right_ctx: &[String],
        elapsed_ms: f64,
        outcome: &SuggestWordOutcome,
    ) -> Result<(), String> {
        let Some(captured) = outcome.captured.clone() else {
            return Ok(());
        };
        let gold_nfc: String = gold.nfc().collect();
        let decoy_nfc = decoy.map(|d| d.nfc().collect());
        let mut gold_rank = None;
        let candidates: Vec<FeatureCandidate> = captured
            .candidates
            .into_iter()
            .enumerate()
            .map(|(idx, c)| {
                let rank = idx + 1;
                let is_gold = c.word == gold_nfc;
                if is_gold && gold_rank.is_none() {
                    gold_rank = Some(rank);
                }
                FeatureCandidate {
                    rank,
                    word: c.word,
                    is_gold,
                    kind: c.kind,
                    edits: c.edits,
                    cost: c.cost,
                    origin: c.origin,
                    log_prob: c.log_prob,
                    edit_cost: c.edit_cost,
                    tier_offset: c.tier_offset,
                    trng_shape_nll: c.trng_shape_nll,
                    trng_attested_bonus: c.trng_attested_bonus,
                    lm_nll: c.lm_nll,
                    lm_entropy: c.lm_entropy,
                    doc_word_bonus: c.doc_word_bonus,
                    doc_recency: c.doc_recency,
                    is_vouched: c.is_vouched,
                    script_changes: c.script_changes,
                    reading_count: c.reading_count,
                    analyses: c.analyses,
                }
            })
            .collect();
        let candidate_count = candidates.len();
        let case_index = self.next_case_index;
        self.next_case_index += 1;
        let row = FeatureRow {
            schema: FEATURES_SCHEMA,
            mode,
            case_index,
            lang: captured.lang,
            category: category.to_string(),
            query: query.nfc().collect(),
            gold: gold_nfc,
            decoy: decoy_nfc,
            left_ctx: left_ctx.to_vec(),
            right_ctx: right_ctx.to_vec(),
            lm_units_per_nat: self.lm_units_per_nat,
            lm_affix_weight: self.lm_knobs.affix_weight,
            lm_bayes_lift_alpha: self.lm_knobs.bayes_lift_alpha,
            lm_entropy_gate_strength: self.lm_knobs.entropy_gate_strength,
            lm_temperature: self.lm_knobs.temperature,
            trng_loaded: self.trng_loaded,
            morphlm_loaded: self.morphlm_loaded,
            elapsed_ms: (elapsed_ms * 1000.0).round() / 1000.0,
            complete: outcome.complete,
            stop_reason: outcome.stop_reason.clone(),
            limits: outcome.limits.clone(),
            screen_state: outcome.screen_state.clone(),
            status: captured.status,
            max_edits_applied: captured.max_edits_applied,
            candidates_tried: captured.candidates_tried,
            verified: captured.verified,
            screened_out: captured.screened_out,
            candidates_made: captured.candidates_made,
            counts_loaded: captured.counts_loaded,
            scoring_basis: captured.scoring_basis,
            weights: captured.weights,
            gold_rank,
            candidate_count,
            candidates,
        };
        let writer: &mut dyn Write = match &mut self.sink {
            FeatureSink::Streaming { writer, .. } => writer,
            #[cfg(test)]
            FeatureSink::Memory(buf) => buf,
        };
        serde_json::to_writer(&mut *writer, &row)
            .map_err(|e| format!("serialize feature row: {e}"))?;
        writer
            .write_all(b"\n")
            .map_err(|e| format!("write feature row: {e}"))?;
        Ok(())
    }

    /// Flushes and atomically persists the streamed JSONL file to its target path.
    pub(super) fn finish(self) -> Result<(), String> {
        match self.sink {
            FeatureSink::Streaming { mut writer, target } => {
                let path = target.display().to_string();
                writer
                    .flush()
                    .map_err(|e| format!("flush temp file for {path}: {e}"))?;
                let temp = writer
                    .into_inner()
                    .map_err(|e| format!("finish buffered write for {path}: {}", e.error()))?;
                temp.persist(&target)
                    .map_err(|e| format!("persist {path}: {}", e.error))?;
                Ok(())
            }
            #[cfg(test)]
            FeatureSink::Memory(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_target_writable_rejects_invalid_paths() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert!(check_target_writable("").is_err());
        assert!(check_target_writable(&dir.path().display().to_string()).is_err());
        let missing = dir.path().join("nope").join("features.jsonl");
        assert!(check_target_writable(&missing.display().to_string()).is_err());
        assert!(
            check_target_writable(&dir.path().join("features.jsonl").display().to_string()).is_ok()
        );
    }

    #[test]
    fn feature_recorder_streams_versioned_jsonl_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out_path = dir.path().join("features.jsonl");
        let out_str = out_path.display().to_string();
        let knobs = LmKnobs {
            affix_weight: Some(1.25),
            bayes_lift_alpha: Some(0.5),
            entropy_gate_strength: Some(0.75),
            temperature: Some(1.5),
        };
        let mut rec = FeatureRecorder::new_streaming(&out_str, Some(30.0), knobs, true, false)
            .expect("open stream");
        let outcome = SuggestWordOutcome {
            words: vec!["tak".to_string(), "kat".to_string()],
            complete: true,
            screen_state: Some("used".to_string()),
            limits: Vec::new(),
            stop_reason: None,
            morph_lm_applied: false,
            weights_used: None,
            captured: Some(CapturedSuggest {
                lang: Some("isl".to_string()),
                status: "suggestions".to_string(),
                max_edits_applied: 2,
                candidates_tried: 4,
                verified: 2,
                screened_out: 2,
                candidates_made: 0,
                counts_loaded: true,
                scoring_basis: FeatureScoringBasis {
                    training_shape: true,
                    word_counts: false,
                    document_shape: false,
                    document_words: false,
                    morph_lm: false,
                },
                weights: FeatureWeights {
                    language: "default".to_string(),
                    sha: "abc".to_string(),
                },
                candidates: vec![
                    CapturedCandidate {
                        word: "tak".to_string(),
                        kind: "edit",
                        edits: 1,
                        cost: 1.0,
                        origin: None,
                        log_prob: Some(-2.5),
                        edit_cost: 1.0,
                        tier_offset: 0.0,
                        trng_shape_nll: 2.5,
                        trng_attested_bonus: 1.1,
                        lm_nll: 0.4,
                        lm_entropy: 0.65,
                        doc_word_bonus: 0.0,
                        doc_recency: 0.0,
                        is_vouched: false,
                        script_changes: 0,
                        reading_count: Some(1),
                        analyses: Some(vec![FeatureReading {
                            morphs: vec![FeatureMorph {
                                form: "tak".to_string(),
                                gloss: Some("tak".to_string()),
                                category: Some("N".to_string()),
                                entry_id: Some("e1".to_string()),
                            }],
                        }]),
                    },
                    CapturedCandidate {
                        word: "kat".to_string(),
                        kind: "edit",
                        edits: 1,
                        cost: 1.2,
                        origin: Some("wordlist"),
                        log_prob: None,
                        edit_cost: 1.0,
                        tier_offset: 0.0,
                        trng_shape_nll: 0.0,
                        trng_attested_bonus: 0.0,
                        lm_nll: 0.7,
                        lm_entropy: 0.65,
                        doc_word_bonus: 0.69,
                        doc_recency: 0.0,
                        is_vouched: true,
                        script_changes: 0,
                        reading_count: Some(0),
                        analyses: Some(Vec::new()),
                    },
                ],
            }),
        };
        rec.record(
            "added_word_stress",
            "vouched_hijack",
            "kot",
            "kat",
            Some("kit"),
            &[],
            &[],
            1.23456,
            &outcome,
        )
        .expect("record row");
        rec.finish().expect("flush atomic stream");
        let text = std::fs::read_to_string(&out_path).expect("read jsonl");
        let rows: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).expect("valid json"))
            .collect();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["schema"], FEATURES_SCHEMA);
        assert_eq!(row["mode"], "added_word_stress");
        assert_eq!(row["case_index"], 0);
        assert_eq!(row["lang"], "isl");
        assert_eq!(row["category"], "vouched_hijack");
        assert_eq!(row["decoy"], "kit");
        assert_eq!(row["lm_affix_weight"], 1.25);
        assert_eq!(row["lm_bayes_lift_alpha"], 0.5);
        assert_eq!(row["lm_entropy_gate_strength"], 0.75);
        assert_eq!(row["lm_temperature"], 1.5);
        assert_eq!(row["gold_rank"], 2);
        assert_eq!(row["candidate_count"], 2);
        assert_eq!(row["elapsed_ms"], 1.235);
        assert_eq!(row["candidates"][0]["rank"], 1);
        assert_eq!(row["candidates"][0]["is_gold"], false);
        assert_eq!(row["candidates"][0]["edit_cost"], 1.0);
        assert_eq!(row["candidates"][0]["tier_offset"], 0.0);
        assert_eq!(row["candidates"][0]["trng_shape_nll"], 2.5);
        assert_eq!(row["candidates"][0]["trng_attested_bonus"], 1.1);
        assert_eq!(row["candidates"][0]["lm_nll"], 0.4);
        assert_eq!(row["candidates"][0]["lm_entropy"], 0.65);
        assert_eq!(row["candidates"][0]["doc_word_bonus"], 0.0);
        assert_eq!(row["candidates"][0]["doc_recency"], 0.0);
        assert_eq!(row["candidates"][0]["is_vouched"], false);
        assert_eq!(row["candidates"][1]["rank"], 2);
        assert_eq!(row["candidates"][1]["is_gold"], true);
        assert_eq!(row["candidates"][1]["origin"], "wordlist");
        assert_eq!(row["candidates"][1]["is_vouched"], true);
        assert_eq!(row["candidates"][1]["doc_word_bonus"], 0.69);

        let mut mem = FeatureRecorder::new_memory(None, LmKnobs::default(), false, false);
        mem.record(
            "isolated",
            "d1_rand",
            "kot",
            "kat",
            None,
            &[],
            &[],
            0.5,
            &outcome,
        )
        .expect("record memory row");
        let FeatureSink::Memory(buf) = mem.sink else {
            unreachable!();
        };
        let v: serde_json::Value = serde_json::from_slice(&buf).expect("valid json");
        assert!(v.get("decoy").is_none());
        assert!(v.get("lm_affix_weight").is_none());
        assert!(v.get("lm_bayes_lift_alpha").is_none());
        assert!(v.get("lm_entropy_gate_strength").is_none());
        assert!(v.get("lm_temperature").is_none());
    }
}
