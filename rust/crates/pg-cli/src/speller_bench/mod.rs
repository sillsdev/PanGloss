//! Deterministic speller benchmark engine emitting `pangloss.spellerBench/1` JSON.
//!
//! Benchmarks a PanGloss grammar and optional built-in Spellbook Hunspell incumbent across
//! coverage, false-accept rate, seeded suggest tiers, and Unicode fuzz cases. Output is
//! aggregate-only (no raw held-out words and no local filesystem paths).

mod added_words;
mod corrupt;
mod dictionary;
mod dump;
mod features;
mod fuzz;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pg_service::cost_table::CostTableWire;
use pg_service::ops::check::{CheckItem, CheckRequest};
use pg_service::ops::keyboard::{answer as keyboard_answer, KeyboardCostTableRequest};
use pg_service::ops::suggest::{
    MAX_CANDIDATES, MAX_EDITS, MAX_SUGGESTIONS, MAX_TIMEOUT_MS, MAX_WORD_CHARS,
};
use pg_service::{
    AnswerBody, CallCtx, CancelToken, GrammarInput, GrammarSource, LoadReport, Op, Request,
    Response, Session, Status,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

pub use added_words::{AddedWordStressReport, HijackBucketReport, RecallBucketReport};
pub use dictionary::IncumbentMeta;
pub use features::FEATURES_SCHEMA;
pub use fuzz::FuzzReport;

use features::{suggest_grammar_word, FeatureRecorder, SuggestWordOutcome};

/// Schema discriminator emitted in `schema`.
pub const SCHEMA: &str = "pangloss.spellerBench";
/// Integer schema version emitted in `schemaVersion`.
pub const SCHEMA_VERSION: u32 = 1;
/// Default PRNG seed for deterministic typo generation.
pub const DEFAULT_SEED: u64 = 42;
/// Default candidate cap for deterministic `suggest` runs.
pub const DEFAULT_MAX_CANDIDATES: u64 = 20_000;
/// Default target count per suggest tier.
pub const DEFAULT_SAMPLE_SIZE: usize = 200;
/// Default top-k cutoff reported for suggest recall.
pub const DEFAULT_TOP_K: usize = 5;
/// Default max edits passed to `suggest`.
pub const DEFAULT_MAX_EDITS: u64 = MAX_EDITS;
/// Default wall-clock budget per `suggest` call; `0` disables the deadline so candidate caps govern.
pub const DEFAULT_SUGGEST_BUDGET_MS: u64 = 0;

/// Typed error returned by `run_speller_bench` so CLI callers map exact exit/error codes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpellerBenchError {
    BadRequest(String),
    GrammarLoadFailed(String),
    Internal(String),
    OutputUnwritable(String),
}

impl std::fmt::Display for SpellerBenchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(msg)
            | Self::GrammarLoadFailed(msg)
            | Self::Internal(msg)
            | Self::OutputUnwritable(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for SpellerBenchError {}

/// Validates `SpellerBenchConfig` bounds identically for library and CLI callers.
pub fn validate_config(config: &SpellerBenchConfig) -> Result<(), SpellerBenchError> {
    let check = |name: &str, value: u64, min: u64, max: u64| {
        if value < min || value > max {
            Err(SpellerBenchError::BadRequest(format!(
                "{name} must be between {min} and {max}, got {value}"
            )))
        } else {
            Ok(())
        }
    };
    check("maxCandidates", config.max_candidates, 1, MAX_CANDIDATES)?;
    check("sampleSize", config.sample_size as u64, 1, 100_000)?;
    check(
        "suggestBudgetMs",
        config.suggest_budget_ms,
        0,
        MAX_TIMEOUT_MS,
    )?;
    check("maxEdits", config.max_edits, 0, MAX_EDITS)?;
    check("topK", config.top_k as u64, 1, MAX_SUGGESTIONS)?;
    if !matches!(
        config.corpus.relation.as_str(),
        "independent" | "built" | "consulted"
    ) {
        return Err(SpellerBenchError::BadRequest(format!(
            "corpus.relation must be independent, built, or consulted, got `{}`",
            config.corpus.relation
        )));
    }
    if let Some(weight) = config.lm_units_per_nat {
        if !weight.is_finite() || weight < 0.0 {
            return Err(SpellerBenchError::BadRequest(format!(
                "lmUnitsPerNat must be a finite number >= 0, got {weight}"
            )));
        }
    }
    features::validate_lm_knobs(config).map_err(SpellerBenchError::BadRequest)?;
    Ok(())
}

/// Validated configuration for one deterministic benchmark run.
#[derive(Debug, Clone)]
pub struct SpellerBenchConfig {
    pub grammar_path: String,
    pub corpus_path: String,
    pub never_forms_path: Option<String>,
    pub dictionary_path: Option<String>,
    pub incumbent_licence: Option<String>,
    pub contextual_path: Option<String>,
    pub dump_cases_path: Option<String>,
    pub dump_features_path: Option<String>,
    pub suggest_weights_path: Option<String>,
    pub lm_units_per_nat: Option<f64>,
    pub lm_affix_weight: Option<f64>,
    pub lm_bayes_lift_alpha: Option<f64>,
    pub lm_entropy_gate_strength: Option<f64>,
    pub lm_temperature: Option<f64>,
    pub added_word_stress: bool,
    pub lang: String,
    pub seed: u64,
    pub max_candidates: u64,
    pub sample_size: usize,
    pub suggest_budget_ms: u64,
    pub max_edits: u64,
    pub top_k: usize,
    pub corpus: CorpusMeta,
}

/// Public-safe corpus provenance metadata (contains no local filesystem paths).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorpusMeta {
    pub id: String,
    pub name: String,
    pub licence: String,
    pub url: Option<String>,
    pub relation: String,
}

/// Coverage suite aggregate metrics.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageReport {
    pub types_total: usize,
    pub tokens_total: u64,
    pub types_accepted: usize,
    pub tokens_accepted: u64,
    pub type_pct: f64,
    pub token_pct: f64,
    pub incomplete_count: u64,
    pub status_breakdown: BTreeMap<String, u64>,
}

/// False-accept rate aggregate metrics on never-forms.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FarReport {
    pub total: usize,
    pub accepted: usize,
    pub accepted_pct: f64,
    pub incomplete_count: u64,
    pub status_breakdown: BTreeMap<String, u64>,
}

fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

/// Aggregate accuracy and latency metrics for one suggest perturbation tier.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SuggestTierReport {
    pub count: usize,
    pub top1: usize,
    pub top3: usize,
    pub top5: usize,
    pub top1_pct: Option<f64>,
    pub top3_pct: Option<f64>,
    pub top5_pct: Option<f64>,
    pub complete_count: usize,
    pub complete_pct: Option<f64>,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub limit_counts: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stop_reason_counts: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub morph_lm_applied_count: u64,
}

/// Full benchmark metrics for one speller engine (grammar or incumbent dictionary).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineReport {
    pub coverage: CoverageReport,
    pub far: Option<FarReport>,
    pub suggest: BTreeMap<String, SuggestTierReport>,
    pub fuzz: FuzzReport,
}

/// Top-level `pangloss.spellerBench/1` JSON report.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpellerBenchReport {
    pub schema: String,
    pub schema_version: u32,
    pub lang: String,
    pub seed: u64,
    pub max_candidates: u64,
    pub max_edits: u64,
    pub top_k: usize,
    pub suggest_budget_ms: u64,
    pub sample_size: usize,
    pub timestamp: String,
    pub pangloss_version: String,
    pub grammar_sha: String,
    pub grammar_id: String,
    pub config_hash: String,
    pub inputs_stamp: String,
    pub cost_table_id: Option<String>,
    pub warmup_screen: bool,
    pub screen_states: Vec<String>,
    pub corpus: CorpusMeta,
    pub incumbent: Option<IncumbentMeta>,
    pub grammar: EngineReport,
    pub incumbent_results: Option<EngineReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lm_units_per_nat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lm_affix_weight: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lm_bayes_lift_alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lm_entropy_gate_strength: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lm_temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contextual: Option<BTreeMap<String, SuggestTierReport>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morphlm: Option<pg_service::ranking::MorphLmReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weights_used: Option<pg_service::ops::suggest::SuggestWeightsUsed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_word_stress: Option<AddedWordStressReport>,
}

/// Sentence field in `--contextual` JSONL: either pre-tokenized words or whitespace-delimited text.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum SentenceTokens {
    Words(Vec<String>),
    Text(String),
}

impl SentenceTokens {
    fn into_tokens(self) -> Vec<String> {
        match self {
            Self::Words(words) => words,
            Self::Text(text) => text.split_whitespace().map(str::to_owned).collect(),
        }
    }
}

/// One row from a `--contextual <jsonl>` evaluation file.
#[derive(Debug, Clone, Deserialize)]
struct ContextualRowRaw {
    #[serde(default)]
    sentence: Option<SentenceTokens>,
    #[serde(default)]
    target_idx: Option<usize>,
    #[serde(default)]
    left: Option<Vec<String>>,
    #[serde(default)]
    right: Option<Vec<String>>,
    typo: String,
    gold: String,
    #[serde(default)]
    bucket: Option<String>,
}

struct ContextualCase {
    bucket: String,
    left: Vec<String>,
    right: Vec<String>,
    typo: String,
    gold: String,
}

fn load_contextual_cases(text: &str) -> Result<Vec<ContextualCase>, String> {
    let mut out = Vec::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let row: ContextualRowRaw = serde_json::from_str(line)
            .map_err(|e| format!("contextual line {}: invalid JSON: {e}", idx + 1))?;
        let (left, right) = match (row.sentence, row.target_idx, row.left, row.right) {
            (Some(sentence), Some(target_idx), _, _) => {
                let tokens = sentence.into_tokens();
                if target_idx >= tokens.len() {
                    return Err(format!(
                        "contextual line {}: target_idx {} out of bounds for sentence len {}",
                        idx + 1,
                        target_idx,
                        tokens.len()
                    ));
                }
                (
                    tokens[..target_idx].to_vec(),
                    tokens[target_idx + 1..].to_vec(),
                )
            }
            (None, None, left, right) => (left.unwrap_or_default(), right.unwrap_or_default()),
            _ => {
                return Err(format!(
                    "contextual line {}: provide both sentence and target_idx, or left/right",
                    idx + 1
                ));
            }
        };
        let bucket = row
            .bucket
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "contextual".to_string());
        out.push(ContextualCase {
            bucket,
            left,
            right,
            typo: row.typo,
            gold: row.gold,
        });
    }
    Ok(out)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn pct(num: u64, denom: u64) -> f64 {
    if denom == 0 {
        0.0
    } else {
        ((num as f64 / denom as f64) * 10_000.0).round() / 100.0
    }
}

fn opt_pct(num: usize, denom: usize) -> Option<f64> {
    (denom > 0).then(|| pct(num as u64, denom as u64))
}

fn percentile_ms(samples: &mut [f64], p: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    let idx = ((samples.len() - 1) as f64 * p).round() as usize;
    ((samples[idx.min(samples.len() - 1)]) * 1000.0).round() / 1000.0
}

fn status_key(status: Status) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_string())
}

/// Formats current UTC time as ISO 8601 `YYYY-MM-DDTHH:MM:SSZ` using Howard Hinnant's civil-from-days conversion.
fn utc_timestamp_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let hour = sod / 3_600;
    let min = (sod % 3_600) / 60;
    let sec = sod % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Loads a corpus as NFC-normalized `(word, count)` pairs sorted canonically by `(-count, word)`.
pub fn load_corpus(text: &str) -> Result<Vec<(String, u64)>, String> {
    let trimmed = text.trim();
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    if trimmed.starts_with('{') {
        let map: BTreeMap<String, u64> =
            serde_json::from_str(trimmed).map_err(|e| format!("parse JSON corpus: {e}"))?;
        for (raw_word, count) in map {
            let word: String = raw_word.trim().nfc().collect();
            if !word.is_empty() && count > 0 {
                *counts.entry(word).or_insert(0) += count;
            }
        }
    } else {
        for (line_no, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (raw_word, count) = match line.split_once('\t') {
                Some((w, c)) => {
                    let parsed = c.trim().parse::<u64>().map_err(|e| {
                        format!("corpus line {}: invalid count `{}`: {e}", line_no + 1, c)
                    })?;
                    (w, parsed)
                }
                None => (line, 1),
            };
            let word: String = raw_word.trim().nfc().collect();
            if !word.is_empty() && count > 0 {
                *counts.entry(word).or_insert(0) += count;
            }
        }
    }
    let mut rows: Vec<(String, u64)> = counts.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(rows)
}

/// Loads never-forms as deduplicated, canonically sorted NFC strings.
pub fn load_never_forms(text: &str) -> Vec<String> {
    let mut set = BTreeSet::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let raw_word = line.split_once('\t').map_or(line, |(w, _)| w);
        let word: String = raw_word.trim().nfc().collect();
        if !word.is_empty() {
            set.insert(word);
        }
    }
    set.into_iter().collect()
}

fn read_grammar_sha(path: &str) -> Result<String, String> {
    let p = Path::new(path);
    if p.is_file() {
        let bytes = std::fs::read(p).map_err(|e| format!("read {path}: {e}"))?;
        return Ok(sha256_hex(&bytes));
    }
    Err(format!("grammar path is not a readable file: {path}"))
}

fn open_grammar_session(path: &str, grammar_sha: &str) -> Result<Session, String> {
    let config = pg_parse::EngineConfig::cli();
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".pgpack") {
        let limits = pg_pack::PackLimits::untrusted_native();
        let bytes = std::fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
        let read = pg_pack::read_pack_with_limits(&bytes, limits)
            .map_err(|e| format!("invalid pack {path}: {e}"))?;
        let bundle = pg_service::decode_pack_bundle(&read, &limits)
            .map_err(|e| format!("invalid pack payload {path}: {e}"))?;
        let session = Session::open_multi(vec![GrammarInput {
            grammar: Arc::clone(&bundle.grammar),
            source: bundle.source.clone(),
            config,
            report: LoadReport {
                diagnostics: bundle.load_diagnostics(),
                metadata: bundle.trace_metadata.clone(),
                ..LoadReport::default()
            },
            language_override: None,
        }])
        .map_err(|e| e.message)?;
        return pg_service::attach_pack_bundle_to_session(session, 0, &bundle)
            .map_err(|e| format!("cannot apply pack extras: {e}"));
    }
    let loaded = pg_load::load(
        pg_load::Source::Path(Path::new(path)),
        &pg_load::LoadOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    let diagnostics: Vec<_> = loaded
        .diagnostics
        .iter()
        .map(pg_grammar::grammar_health::diagnostic::GrammarHealthDiagnostic::from_import_warning)
        .collect();
    let source = GrammarSource {
        semantic_hash: grammar_sha.to_string(),
        writing_system_digest: None,
    };
    let report = LoadReport {
        diagnostics: serde_json::to_value(diagnostics).expect("diagnostics serialize"),
        ..LoadReport::default()
    };
    Session::open_multi(vec![GrammarInput {
        grammar: loaded.grammar,
        source,
        config,
        report,
        language_override: None,
    }])
    .map_err(|e| e.message)
}

fn check_grammar_words(
    session: &Session,
    words: &[String],
) -> Result<Vec<(Status, Vec<String>)>, String> {
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let token = CancelToken::new();
    let ctx = CallCtx {
        cancel: &token,
        marks: None,
    };
    let mut out = Vec::with_capacity(words.len());
    for chunk in words.chunks(pg_service::ops::check::MAX_CHECKS) {
        let checks = chunk
            .iter()
            .map(|w| CheckItem {
                word: Some(w.clone()),
                runs: None,
                languages: None,
                detected_language: None,
                sentence: None,
                explicit: None,
            })
            .collect();
        let req = Request {
            id: "bench-check".to_string(),
            schema_version: None,
            max_work: None,
            word_timeout_ms: None,
            max_mem_mib: None,
            op: Op::Check(CheckRequest {
                checks,
                text: None,
                spans: None,
                hyphens: None,
                languages: None,
                case_policy: None,
                detect_languages: false,
            }),
        };
        match pg_service::handle(session, req, &ctx) {
            Response::Result(ans) => {
                if let AnswerBody::Check(body) = ans.body {
                    out.extend(body.results.into_iter().map(|r| (r.status, r.limits)));
                } else {
                    return Err("unexpected answer body for check".to_string());
                }
            }
            Response::Error(err) => return Err(format!("check failed: {}", err.message)),
            Response::Partial(_) | Response::Bye(_) => {
                return Err("unexpected non-result response for check".to_string())
            }
        }
    }
    Ok(out)
}

fn coverage_from_statuses(corpus: &[(String, u64)], statuses: &[Status]) -> CoverageReport {
    let mut types_accepted = 0usize;
    let mut tokens_total = 0u64;
    let mut tokens_accepted = 0u64;
    let mut incomplete_count = 0u64;
    let mut status_breakdown: BTreeMap<String, u64> = BTreeMap::new();
    for ((_, count), status) in corpus.iter().zip(statuses.iter().copied()) {
        tokens_total += *count;
        if status == Status::Accepted {
            types_accepted += 1;
            tokens_accepted += *count;
        }
        if status == Status::Incomplete {
            incomplete_count += 1;
        }
        *status_breakdown.entry(status_key(status)).or_insert(0) += 1;
    }
    CoverageReport {
        types_total: corpus.len(),
        tokens_total,
        types_accepted,
        tokens_accepted,
        type_pct: pct(types_accepted as u64, corpus.len() as u64),
        token_pct: pct(tokens_accepted, tokens_total),
        incomplete_count,
        status_breakdown,
    }
}

fn far_from_statuses(total: usize, statuses: &[Status]) -> FarReport {
    let mut accepted = 0usize;
    let mut incomplete_count = 0u64;
    let mut status_breakdown: BTreeMap<String, u64> = BTreeMap::new();
    for status in statuses.iter().copied() {
        if status == Status::Accepted {
            accepted += 1;
        }
        if status == Status::Incomplete {
            incomplete_count += 1;
        }
        *status_breakdown.entry(status_key(status)).or_insert(0) += 1;
    }
    FarReport {
        total,
        accepted,
        accepted_pct: pct(accepted as u64, total as u64),
        incomplete_count,
        status_breakdown,
    }
}

fn build_tier_targets(
    corpus: &[(String, u64)],
    accepted_words: &[String],
    rare_words: &[String],
    adj: &BTreeMap<char, Vec<char>>,
    sample_size: usize,
    seed: u64,
) -> BTreeMap<String, Vec<(String, String)>> {
    let alphabet = corrupt::corpus_alphabet(corpus);
    let mut rng = corrupt::Rng::new(seed);
    let mut tiers: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for key in corrupt::TIER_KEYS {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let source = if key == "rare_inflected_d1" {
            rare_words
        } else {
            accepted_words
        };
        for target in source {
            if pairs.len() >= sample_size {
                break;
            }
            if target.chars().count() > MAX_WORD_CHARS || target.chars().any(char::is_whitespace) {
                continue;
            }
            let mutated = match key {
                "tier0" => corrupt::perturb_tier0(target, &mut rng),
                "tier0_diacritic" => corrupt::perturb_tier0_diacritic(target),
                "tier0_case" => corrupt::perturb_tier0_case(target, &mut rng),
                "d1_kbd" => corrupt::perturb_d1_kbd(target, adj, &mut rng),
                "d1_kbd_alpha" => corrupt::perturb_d1_kbd_alpha(target, adj, &mut rng),
                "d1_rand" => corrupt::perturb_d1_rand(target, &alphabet, &mut rng),
                "d2" => corrupt::perturb_d2(target, &alphabet, &mut rng),
                "rare_inflected_d1" => corrupt::perturb_d1_kbd(target, adj, &mut rng)
                    .or_else(|| corrupt::perturb_d1_rand(target, &alphabet, &mut rng)),
                _ => None,
            };
            if let Some(typo) = mutated {
                pairs.push((typo, target.clone()));
            }
        }
        tiers.insert(key.to_string(), pairs);
    }
    tiers
}

fn evaluate_suggest_tiers<F>(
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

fn load_cost_table(lang: &str) -> Option<(CostTableWire, String)> {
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

/// Runs the full deterministic benchmark and returns the `pangloss.spellerBench/1` report.
pub fn run_speller_bench(
    config: &SpellerBenchConfig,
) -> Result<SpellerBenchReport, SpellerBenchError> {
    validate_config(config)?;
    if let Some(path) = config.dump_cases_path.as_deref() {
        dump::check_target_writable(path).map_err(SpellerBenchError::OutputUnwritable)?;
    }
    if let Some(path) = config.dump_features_path.as_deref() {
        features::check_target_writable(path).map_err(SpellerBenchError::OutputUnwritable)?;
    }
    let suggest_weights = features::load_suggest_weights(config.suggest_weights_path.as_deref())
        .map_err(SpellerBenchError::BadRequest)?;
    let corpus_text = std::fs::read_to_string(&config.corpus_path).map_err(|e| {
        SpellerBenchError::BadRequest(format!("read corpus {}: {e}", config.corpus_path))
    })?;
    let corpus = load_corpus(&corpus_text).map_err(SpellerBenchError::BadRequest)?;
    let never_forms = match &config.never_forms_path {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                SpellerBenchError::BadRequest(format!("read never-forms {path}: {e}"))
            })?;
            load_never_forms(&text)
        }
        None => Vec::new(),
    };
    let incumbent = match &config.dictionary_path {
        Some(path) => Some(
            dictionary::load_incumbent(&config.lang, path, config.incumbent_licence.as_deref())
                .map_err(SpellerBenchError::BadRequest)?,
        ),
        None => None,
    };

    let grammar_sha =
        read_grammar_sha(&config.grammar_path).map_err(SpellerBenchError::GrammarLoadFailed)?;
    let session = open_grammar_session(&config.grammar_path, &grammar_sha)
        .map_err(SpellerBenchError::GrammarLoadFailed)?;
    // Build the screen synchronously so `screenStates` and suggest accuracy do not race warmup.
    session.build_screens();
    let ready = session.ready();
    let (cost_table, cost_table_id) = match load_cost_table(&config.lang) {
        Some((table, id)) => (Some(table), Some(id)),
        None => (None, None),
    };
    let adj = corrupt::keyboard_adjacency(cost_table.as_ref());

    let corpus_words: Vec<String> = corpus.iter().map(|(w, _)| w.clone()).collect();
    let grammar_cov_rows =
        check_grammar_words(&session, &corpus_words).map_err(SpellerBenchError::Internal)?;
    let grammar_cov_statuses: Vec<Status> = grammar_cov_rows.iter().map(|(s, _)| *s).collect();
    let grammar_coverage = coverage_from_statuses(&corpus, &grammar_cov_statuses);
    let grammar_far = match config.never_forms_path.as_ref() {
        Some(_) => {
            let rows =
                check_grammar_words(&session, &never_forms).map_err(SpellerBenchError::Internal)?;
            let statuses: Vec<Status> = rows.iter().map(|(s, _)| *s).collect();
            Some(far_from_statuses(never_forms.len(), &statuses))
        }
        None => None,
    };

    let accepted_words: Vec<String> = corpus_words
        .iter()
        .zip(grammar_cov_statuses.iter())
        .filter(|(_, status)| **status == Status::Accepted)
        .map(|(w, _)| w.clone())
        .collect();
    let rare_words: Vec<String> = match &incumbent {
        Some(inc) => accepted_words
            .iter()
            .filter(|w| !dictionary::accepts(&inc.pack, w))
            .cloned()
            .collect(),
        None => Vec::new(),
    };

    let tiers = build_tier_targets(
        &corpus,
        &accepted_words,
        &rare_words,
        &adj,
        config.sample_size,
        config.seed,
    );
    if let Some(path) = config.dump_cases_path.as_deref() {
        dump::write_cases_jsonl(path, &never_forms, &corpus, &tiers)
            .map_err(SpellerBenchError::OutputUnwritable)?;
    }

    let capture_features = config.dump_features_path.is_some();
    let trng_loaded = session.training().is_some();
    let morphlm_loaded = session
        .morphlm_report_of(0)
        .is_some_and(|r| r.status == pg_service::ranking::MorphLmStatus::Loaded);
    let mut feature_recorder = match config.dump_features_path.as_deref() {
        Some(path) => Some(
            FeatureRecorder::new_streaming(
                path,
                config.lm_units_per_nat,
                features::LmKnobs::from_config(config),
                trng_loaded,
                morphlm_loaded,
            )
            .map_err(SpellerBenchError::OutputUnwritable)?,
        ),
        None => None,
    };

    let mut screen_states_set = BTreeSet::new();
    let mut weights_used = None;
    let grammar_suggest = evaluate_suggest_tiers(&tiers, feature_recorder.as_mut(), |typo| {
        let out = suggest_grammar_word(
            &session,
            typo,
            config,
            cost_table.as_ref(),
            suggest_weights.as_ref(),
            &[],
            &[],
            capture_features,
        )?;
        if weights_used.is_none() {
            weights_used = out.weights_used.clone();
        }
        if let Some(s) = out.screen_state.as_deref() {
            screen_states_set.insert(s.to_owned());
        }
        Ok(out)
    })?;

    let contextual = match config.contextual_path.as_deref() {
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| {
                SpellerBenchError::BadRequest(format!("read contextual {path}: {e}"))
            })?;
            let cases = load_contextual_cases(&text).map_err(SpellerBenchError::BadRequest)?;
            let mut by_bucket: BTreeMap<String, Vec<ContextualCase>> = BTreeMap::new();
            for case in cases {
                by_bucket.entry(case.bucket.clone()).or_default().push(case);
            }
            let mut report = BTreeMap::new();
            for (bucket, rows) in by_bucket {
                let mut top1 = 0usize;
                let mut top3 = 0usize;
                let mut top5 = 0usize;
                let mut complete_count = 0usize;
                let mut limit_counts: BTreeMap<String, u64> = BTreeMap::new();
                let mut stop_reason_counts: BTreeMap<String, u64> = BTreeMap::new();
                let mut morph_lm_applied_count = 0u64;
                let mut latencies = Vec::with_capacity(rows.len());
                for row in &rows {
                    let gold_nfc: String = row.gold.nfc().collect();
                    let started = Instant::now();
                    let out = suggest_grammar_word(
                        &session,
                        &row.typo,
                        config,
                        cost_table.as_ref(),
                        suggest_weights.as_ref(),
                        &row.left,
                        &row.right,
                        capture_features,
                    )
                    .map_err(SpellerBenchError::Internal)?;
                    if weights_used.is_none() {
                        weights_used = out.weights_used.clone();
                    }
                    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                    latencies.push(elapsed_ms);
                    if let Some(rec) = feature_recorder.as_mut() {
                        rec.record(
                            "contextual",
                            &bucket,
                            &row.typo,
                            &gold_nfc,
                            None,
                            &row.left,
                            &row.right,
                            elapsed_ms,
                            &out,
                        )
                        .map_err(SpellerBenchError::OutputUnwritable)?;
                    }
                    if let Some(s) = out.screen_state {
                        screen_states_set.insert(s);
                    }
                    if out.complete {
                        complete_count += 1;
                    }
                    for limit in out.limits {
                        *limit_counts.entry(limit).or_insert(0) += 1;
                    }
                    if let Some(reason) = out.stop_reason {
                        *stop_reason_counts.entry(reason).or_insert(0) += 1;
                    }
                    if out.morph_lm_applied {
                        morph_lm_applied_count += 1;
                    }
                    if let Some(pos) = out.words.iter().position(|s| s == &gold_nfc) {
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
                let count = rows.len();
                report.insert(
                    bucket,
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
            Some(report)
        }
        None => None,
    };

    let grammar_fuzz = fuzz::run_fuzz(|word| {
        if word.is_empty() || word.chars().any(char::is_whitespace) {
            return Ok((false, false));
        }
        let rows = check_grammar_words(&session, &[word.to_string()]).map_err(|_| ())?;
        let Some((status, limits)) = rows.first() else {
            return Ok((false, false));
        };
        let timed_out = limits.iter().any(|l| l == "timed_out");
        Ok((*status == Status::Accepted, timed_out))
    });

    let casing = (!config.lang.eq_ignore_ascii_case("und")).then_some(config.lang.as_str());
    let incumbent_results = match incumbent.as_ref() {
        Some(inc) => {
            let cov_statuses: Vec<Status> = corpus_words
                .iter()
                .map(|w| {
                    if dictionary::accepts(&inc.pack, w) {
                        Status::Accepted
                    } else {
                        Status::Misspelled
                    }
                })
                .collect();
            let coverage = coverage_from_statuses(&corpus, &cov_statuses);
            let far = config.never_forms_path.as_ref().map(|_| {
                let statuses: Vec<Status> = never_forms
                    .iter()
                    .map(|w| {
                        if dictionary::accepts(&inc.pack, w) {
                            Status::Accepted
                        } else {
                            Status::Misspelled
                        }
                    })
                    .collect();
                far_from_statuses(never_forms.len(), &statuses)
            });
            let suggest = evaluate_suggest_tiers(&tiers, None, |typo| {
                let (words, complete, _) =
                    dictionary::suggest(&inc.pack, typo, config.max_edits, config.top_k, casing);
                Ok(SuggestWordOutcome {
                    words,
                    complete,
                    screen_state: None,
                    limits: Vec::new(),
                    stop_reason: None,
                    morph_lm_applied: false,
                    weights_used: None,
                    captured: None,
                })
            })?;
            let fuzz_report = fuzz::run_fuzz(|word| {
                let accepted = dictionary::accepts(&inc.pack, word);
                Ok((accepted, false))
            });
            Some(EngineReport {
                coverage,
                far,
                suggest,
                fuzz: fuzz_report,
            })
        }
        None => None,
    };

    let added_word_stress = if config.added_word_stress {
        let alphabet = corrupt::corpus_alphabet(&corpus);
        Some(added_words::run_added_word_stress(
            &session,
            &grammar_sha,
            &accepted_words,
            &alphabet,
            config,
            cost_table.as_ref(),
            suggest_weights.as_ref(),
            feature_recorder.as_mut(),
        )?)
    } else {
        None
    };

    if let Some(rec) = feature_recorder {
        rec.finish().map_err(SpellerBenchError::OutputUnwritable)?;
    }

    Ok(SpellerBenchReport {
        schema: SCHEMA.to_string(),
        schema_version: SCHEMA_VERSION,
        lang: config.lang.clone(),
        seed: config.seed,
        max_candidates: config.max_candidates,
        max_edits: config.max_edits,
        top_k: config.top_k,
        suggest_budget_ms: config.suggest_budget_ms,
        sample_size: config.sample_size,
        timestamp: utc_timestamp_iso8601(),
        pangloss_version: env!("CARGO_PKG_VERSION").to_string(),
        grammar_sha,
        grammar_id: ready.grammar_id,
        config_hash: ready.config_hash,
        inputs_stamp: ready.inputs_stamp,
        cost_table_id,
        warmup_screen: true,
        screen_states: screen_states_set.into_iter().collect(),
        corpus: config.corpus.clone(),
        incumbent: incumbent.map(|i| i.meta),
        grammar: EngineReport {
            coverage: grammar_coverage,
            far: grammar_far,
            suggest: grammar_suggest,
            fuzz: grammar_fuzz,
        },
        incumbent_results,
        lm_units_per_nat: config.lm_units_per_nat,
        lm_affix_weight: config.lm_affix_weight,
        lm_bayes_lift_alpha: config.lm_bayes_lift_alpha,
        lm_entropy_gate_strength: config.lm_entropy_gate_strength,
        lm_temperature: config.lm_temperature,
        contextual,
        morphlm: session.morphlm_report_of(0).cloned(),
        weights_used,
        added_word_stress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config(grammar_path: String, corpus_path: String) -> SpellerBenchConfig {
        SpellerBenchConfig {
            grammar_path,
            corpus_path,
            never_forms_path: None,
            dictionary_path: None,
            incumbent_licence: None,
            contextual_path: None,
            dump_cases_path: None,
            dump_features_path: None,
            suggest_weights_path: None,
            lm_units_per_nat: None,
            lm_affix_weight: None,
            lm_bayes_lift_alpha: None,
            lm_entropy_gate_strength: None,
            lm_temperature: None,
            added_word_stress: false,
            lang: "und".to_string(),
            seed: 42,
            max_candidates: 20_000,
            sample_size: 10,
            suggest_budget_ms: 0,
            max_edits: 2,
            top_k: 5,
            corpus: CorpusMeta {
                id: "fixture".to_string(),
                name: "fixture".to_string(),
                licence: "CC0-1.0".to_string(),
                url: None,
                relation: "consulted".to_string(),
            },
        }
    }

    #[test]
    fn corpus_loader_normalizes_nfc_and_sorts_canonically() {
        let input = "cafe\u{0301}\t2\nalpha\t5\ncaf\u{00E9}\t3\nbeta\t5\n";
        let rows = load_corpus(input).expect("corpus parses");
        assert_eq!(
            rows,
            vec![
                ("alpha".to_string(), 5),
                ("beta".to_string(), 5),
                ("caf\u{00E9}".to_string(), 5),
            ]
        );
    }

    #[test]
    fn corpus_loader_accepts_json_object_and_plain_lines() {
        let json_rows = load_corpus(r#"{"tak": 3, "kat": 9}"#).expect("json corpus parses");
        assert_eq!(
            json_rows,
            vec![("kat".to_string(), 9), ("tak".to_string(), 3)]
        );
        let plain_rows = load_corpus("kat\n# comment\ntak\nkat\n").expect("plain corpus parses");
        assert_eq!(
            plain_rows,
            vec![("kat".to_string(), 2), ("tak".to_string(), 1)]
        );
    }

    #[test]
    fn speller_bench_report_is_deterministic_across_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let grammar_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/speller_measure_fixture.xml");
        let corpus_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/speller_measure_fixture_types.txt");
        let never_path = dir.path().join("never.txt");
        std::fs::write(&never_path, "zzz\nqqq\nkat\n").expect("write never forms");
        let cfg = SpellerBenchConfig {
            never_forms_path: Some(never_path.display().to_string()),
            ..test_config(
                grammar_path.display().to_string(),
                corpus_path.display().to_string(),
            )
        };
        let mut r1 = serde_json::to_value(run_speller_bench(&cfg).expect("run 1")).unwrap();
        let mut r2 = serde_json::to_value(run_speller_bench(&cfg).expect("run 2")).unwrap();
        strip_wall_clock_fields(&mut r1);
        strip_wall_clock_fields(&mut r2);
        assert_eq!(r1, r2);
        assert_eq!(r1["schema"], SCHEMA);
        assert_eq!(r1["schemaVersion"], SCHEMA_VERSION);
        assert_eq!(r1["suggestBudgetMs"], 0);
        assert_eq!(r1["grammar"]["fuzz"]["timeouts"], 0);
        assert_eq!(r1["grammar"]["coverage"]["typePct"], 100.0);
        assert_eq!(r1["grammar"]["coverage"]["tokenPct"], 100.0);
        assert_eq!(r1["grammar"]["far"]["total"], 3);
        assert_eq!(r1["grammar"]["far"]["accepted"], 1);
    }

    #[test]
    fn validate_config_rejects_out_of_range_library_inputs() {
        let mut cfg = test_config("g.xml".to_string(), "c.txt".to_string());
        cfg.max_candidates = 1;
        cfg.sample_size = 1;
        cfg.corpus.id = "c".to_string();
        cfg.corpus.name = "c".to_string();
        cfg.corpus.licence = "unknown".to_string();
        assert!(validate_config(&cfg).is_ok());
        cfg.max_edits = 3;
        assert!(matches!(
            validate_config(&cfg),
            Err(SpellerBenchError::BadRequest(_))
        ));
        cfg.max_edits = 2;
        cfg.top_k = 0;
        assert!(matches!(
            validate_config(&cfg),
            Err(SpellerBenchError::BadRequest(_))
        ));
        cfg.top_k = 5;
        cfg.corpus.relation = "invalid".to_string();
        assert!(matches!(
            validate_config(&cfg),
            Err(SpellerBenchError::BadRequest(_))
        ));
        cfg.corpus.relation = "consulted".to_string();
        cfg.lm_units_per_nat = Some(-0.5);
        assert!(matches!(
            validate_config(&cfg),
            Err(SpellerBenchError::BadRequest(_))
        ));
        cfg.lm_units_per_nat = Some(f64::NAN);
        assert!(matches!(
            validate_config(&cfg),
            Err(SpellerBenchError::BadRequest(_))
        ));
        cfg.lm_units_per_nat = Some(10.0);
        assert!(validate_config(&cfg).is_ok());
        cfg.lm_affix_weight = Some(-0.1);
        assert!(validate_config(&cfg).is_err());
        cfg.lm_affix_weight = Some(0.0);
        cfg.lm_bayes_lift_alpha = Some(1.1);
        assert!(validate_config(&cfg).is_err());
        cfg.lm_bayes_lift_alpha = Some(0.5);
        cfg.lm_entropy_gate_strength = Some(-0.1);
        assert!(validate_config(&cfg).is_err());
        cfg.lm_entropy_gate_strength = Some(0.5);
        cfg.lm_temperature = Some(0.0);
        assert!(validate_config(&cfg).is_err());
        cfg.lm_temperature = Some(1e-320);
        assert!(validate_config(&cfg).is_err());
        cfg.lm_temperature = Some(1.5);
        assert!(validate_config(&cfg).is_ok());
    }

    #[test]
    fn contextual_loader_and_bench_smoke_test() {
        let jsonl = "\
{\"sentence\": [\"kat\", \"tak\", \"kat\"], \"target_idx\": 1, \"typo\": \"tok\", \"gold\": \"tak\"}\n\
{\"sentence\": \"Yesu alimpedna Martha na dada yake na Lazaro.\", \"target_idx\": 1, \"typo\": \"alimpedna\", \"gold\": \"alimpenda\"}\n\
{\"left\": [\"kat\"], \"right\": [\"tak\"], \"typo\": \"kot\", \"gold\": \"kat\", \"bucket\": \"d1\"}\n";
        let cases = load_contextual_cases(jsonl).expect("contextual cases parse");
        assert_eq!(cases.len(), 3);
        assert_eq!(cases[0].bucket, "contextual");
        assert_eq!(cases[0].left, vec!["kat"]);
        assert_eq!(cases[0].right, vec!["kat"]);
        assert_eq!(cases[1].bucket, "contextual");
        assert_eq!(cases[1].left, vec!["Yesu"]);
        assert_eq!(
            cases[1].right,
            vec!["Martha", "na", "dada", "yake", "na", "Lazaro."]
        );
        assert_eq!(cases[2].bucket, "d1");
        assert!(load_contextual_cases(
            r#"{"sentence": ["kat"], "target_idx": 1, "typo": "k", "gold": "kat"}"#
        )
        .is_err());
        assert!(load_contextual_cases(
            r#"{"sentence": "kat", "target_idx": 1, "typo": "k", "gold": "kat"}"#
        )
        .is_err());

        let dir = tempfile::tempdir().expect("tempdir");
        let grammar_path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/speller_measure_fixture.xml");
        let corpus_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/speller_measure_fixture_types.txt");
        let ctx_path = dir.path().join("ctx.jsonl");
        std::fs::write(&ctx_path, jsonl).expect("write ctx jsonl");

        let cfg = SpellerBenchConfig {
            contextual_path: Some(ctx_path.display().to_string()),
            lm_units_per_nat: Some(0.0),
            sample_size: 2,
            ..test_config(
                grammar_path.display().to_string(),
                corpus_path.display().to_string(),
            )
        };
        let report = run_speller_bench(&cfg).expect("contextual bench run");
        assert_eq!(report.lm_units_per_nat, Some(0.0));
        assert!(report.morphlm.is_none());
        let ctx = report.contextual.expect("contextual report present");
        assert_eq!(ctx.get("contextual").expect("default bucket").count, 2);
        assert_eq!(ctx.get("d1").expect("named bucket").count, 1);
    }

    #[test]
    fn evaluate_suggest_tiers_counts_limit_codes_per_tier() {
        let tiers = BTreeMap::from([(
            "d2".to_string(),
            vec![
                ("ab".to_string(), "cd".to_string()),
                ("ef".to_string(), "gh".to_string()),
            ],
        )]);
        let mut idx = 0usize;
        let report = evaluate_suggest_tiers(&tiers, None, |_| {
            idx += 1;
            if idx == 1 {
                Ok(SuggestWordOutcome {
                    words: vec!["cd".to_string()],
                    complete: false,
                    screen_state: None,
                    limits: vec!["ball_capped".to_string(), "ball_capped_strings".to_string()],
                    stop_reason: Some("deadline".to_string()),
                    morph_lm_applied: true,
                    weights_used: None,
                    captured: None,
                })
            } else {
                Ok(SuggestWordOutcome {
                    words: vec![],
                    complete: false,
                    screen_state: None,
                    limits: vec!["ball_capped".to_string()],
                    stop_reason: Some("max_suggestions".to_string()),
                    morph_lm_applied: false,
                    weights_used: None,
                    captured: None,
                })
            }
        })
        .expect("evaluate tiers");
        let d2 = &report["d2"];
        assert_eq!(d2.limit_counts.get("ball_capped"), Some(&2));
        assert_eq!(d2.limit_counts.get("ball_capped_strings"), Some(&1));
        assert_eq!(d2.stop_reason_counts.get("deadline"), Some(&1));
        assert_eq!(d2.stop_reason_counts.get("max_suggestions"), Some(&1));
        assert_eq!(d2.morph_lm_applied_count, 1);
        let json = serde_json::to_value(d2).expect("serialize SuggestTierReport");
        assert_eq!(
            json["limitCounts"],
            serde_json::json!({
                "ball_capped": 2,
                "ball_capped_strings": 1,
            })
        );
        assert_eq!(
            json["stopReasonCounts"],
            serde_json::json!({
                "deadline": 1,
                "max_suggestions": 1,
            })
        );
        assert_eq!(json["morphLmAppliedCount"], serde_json::json!(1));
        let empty = SuggestTierReport {
            count: 0,
            top1: 0,
            top3: 0,
            top5: 0,
            top1_pct: None,
            top3_pct: None,
            top5_pct: None,
            complete_count: 0,
            complete_pct: None,
            latency_p50_ms: 0.0,
            latency_p95_ms: 0.0,
            limit_counts: BTreeMap::new(),
            stop_reason_counts: BTreeMap::new(),
            morph_lm_applied_count: 0,
        };
        let empty_json = serde_json::to_value(&empty).expect("serialize empty SuggestTierReport");
        assert!(empty_json.get("limitCounts").is_none());
        assert!(empty_json.get("stopReasonCounts").is_none());
        assert!(empty_json.get("morphLmAppliedCount").is_none());
    }

    #[test]
    fn build_tier_targets_preserves_original_five_buckets_and_adds_three() {
        let corpus = vec![
            ("kat".to_string(), 10),
            ("caf\u{00E9}".to_string(), 8),
            ("tak".to_string(), 5),
        ];
        let accepted: Vec<String> = corpus.iter().map(|(w, _)| w.clone()).collect();
        let rare = vec!["tak".to_string()];
        let adj = corrupt::keyboard_adjacency(None);
        let alphabet = corrupt::corpus_alphabet(&corpus);

        let full = build_tier_targets(&corpus, &accepted, &rare, &adj, 10, 42);
        assert_eq!(full.len(), 8);
        assert_eq!(
            full["tier0_diacritic"],
            vec![("cafe".to_string(), "caf\u{00E9}".to_string())]
        );
        assert_eq!(full["tier0_case"].len(), 3);
        for (typo, gold) in &full["d1_kbd_alpha"] {
            assert_ne!(typo, gold);
            assert!(typo.chars().all(char::is_alphabetic));
        }

        // Replaying only the original 5 tiers with the same seed must match bit-for-bit.
        let mut rng = corrupt::Rng::new(42);
        for key in ["tier0", "d1_kbd", "d1_rand", "d2", "rare_inflected_d1"] {
            let source = if key == "rare_inflected_d1" {
                &rare
            } else {
                &accepted
            };
            let mut expected = Vec::new();
            for target in source {
                let mutated = match key {
                    "tier0" => corrupt::perturb_tier0(target, &mut rng),
                    "d1_kbd" => corrupt::perturb_d1_kbd(target, &adj, &mut rng),
                    "d1_rand" => corrupt::perturb_d1_rand(target, &alphabet, &mut rng),
                    "d2" => corrupt::perturb_d2(target, &alphabet, &mut rng),
                    "rare_inflected_d1" => corrupt::perturb_d1_kbd(target, &adj, &mut rng)
                        .or_else(|| corrupt::perturb_d1_rand(target, &alphabet, &mut rng)),
                    _ => unreachable!(),
                };
                if let Some(typo) = mutated {
                    expected.push((typo, target.clone()));
                }
            }
            assert_eq!(full[key], expected, "RNG drift detected in bucket {key}");
        }
    }

    fn strip_wall_clock_fields(value: &mut serde_json::Value) {
        if let Some(obj) = value.as_object_mut() {
            for key in ["timestamp", "latencyP50Ms", "latencyP95Ms", "maxMs"] {
                obj.remove(key);
            }
            for v in obj.values_mut() {
                strip_wall_clock_fields(v);
            }
        }
    }
}
