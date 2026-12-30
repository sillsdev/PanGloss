//! Deterministic `pangloss speller-bench` runner emitting `pangloss.spellerBench/1` JSON.
//!
//! Benchmarks a PanGloss grammar and optional built-in Spellbook Hunspell incumbent across
//! coverage, false-accept rate, seeded suggest tiers, and Unicode fuzz cases. Output is
//! aggregate-only (no raw held-out words and no local filesystem paths).

mod corrupt;
mod dictionary;
mod fuzz;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pg_service::cost_table::CostTableWire;
use pg_service::ops::check::{CheckItem, CheckRequest};
use pg_service::ops::keyboard::{answer as keyboard_answer, KeyboardCostTableRequest};
use pg_service::ops::suggest::{
    SuggestRequest, MAX_CANDIDATES, MAX_EDITS, MAX_SUGGESTIONS, MAX_TIMEOUT_MS, MAX_WORD_CHARS,
};
use pg_service::{
    AnswerBody, CallCtx, CancelToken, GrammarInput, GrammarSource, LoadReport, Op, Request,
    Response, Session, Status,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::surface::FlagSpec;

/// Schema discriminator emitted in both `schema` and `schema_version`.
pub(crate) const SCHEMA_ID: &str = "pangloss.spellerBench/1";
/// Default PRNG seed for deterministic typo generation.
pub(crate) const DEFAULT_SEED: u64 = 42;
/// Default candidate cap for deterministic `suggest` runs.
pub(crate) const DEFAULT_MAX_CANDIDATES: u64 = 20_000;
/// Default target count per suggest tier.
pub(crate) const DEFAULT_SAMPLE_SIZE: usize = 200;
/// Default top-k cutoff reported for suggest recall.
pub(crate) const DEFAULT_TOP_K: usize = 5;
/// Default max edits passed to `suggest`.
pub(crate) const DEFAULT_MAX_EDITS: u64 = MAX_EDITS;
/// Default wall-clock budget per `suggest` call so candidate caps dominate.
pub(crate) const DEFAULT_SUGGEST_BUDGET_MS: u64 = MAX_TIMEOUT_MS;

/// CLI flags accepted by `pangloss speller-bench`.
pub(crate) const FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--grammar",
        takes_value: true,
        summary: "grammar file (.xml, .json, .fwdata, .fwbackup, or .pgpack) to benchmark",
    },
    FlagSpec {
        name: "--corpus",
        takes_value: true,
        summary: "corpus file (word per line, word<TAB>count TSV, or JSON word->count object)",
    },
    FlagSpec {
        name: "--never-forms",
        takes_value: true,
        summary: "optional never-forms file (one word per line or TSV) for false-accept rate",
    },
    FlagSpec {
        name: "--dictionary",
        takes_value: true,
        summary: "optional Hunspell dictionary (<prefix>, .aff, or .dic) for Spellbook incumbent comparison",
    },
    FlagSpec {
        name: "--lang",
        takes_value: true,
        summary: "BCP 47 language tag (default: und); selects CLDR keyboard layout when available",
    },
    FlagSpec {
        name: "--seed",
        takes_value: true,
        summary: "deterministic PRNG seed for suggest perturbations (default: 42)",
    },
    FlagSpec {
        name: "--max-candidates",
        takes_value: true,
        summary: "candidate cap per suggest request (default: 20000)",
    },
    FlagSpec {
        name: "--sample-size",
        takes_value: true,
        summary: "maximum targets evaluated per suggest tier (default: 200)",
    },
    FlagSpec {
        name: "--suggest-budget-ms",
        takes_value: true,
        summary: "wall-clock timeoutMs per suggest request, 1..=10000 (default: 10000)",
    },
    FlagSpec {
        name: "--max-edits",
        takes_value: true,
        summary: "maximum edit distance for suggest, 0..=2 (default: 2)",
    },
    FlagSpec {
        name: "--top-k",
        takes_value: true,
        summary: "maximum suggestions inspected per target, 1..=50 (default: 5)",
    },
    FlagSpec {
        name: "--corpus-id",
        takes_value: true,
        summary: "public-safe corpus identifier (default: basename stem of --corpus)",
    },
    FlagSpec {
        name: "--corpus-name",
        takes_value: true,
        summary: "public-safe corpus display name (default: basename of --corpus)",
    },
    FlagSpec {
        name: "--corpus-licence",
        takes_value: true,
        summary: "public-safe corpus licence label (default: unknown)",
    },
    FlagSpec {
        name: "--corpus-url",
        takes_value: true,
        summary: "optional public URL for the corpus",
    },
    FlagSpec {
        name: "--corpus-relation",
        takes_value: true,
        summary: "corpus relation to grammar: independent, built, or consulted (default: consulted)",
    },
    FlagSpec {
        name: "--output",
        takes_value: true,
        summary: "write the pangloss.spellerBench/1 JSON report to this path (default: stdout)",
    },
    crate::cli_error::FAILURE_JSON_FLAG,
];

/// Validated configuration for one `speller-bench` run.
#[derive(Debug, Clone)]
pub(crate) struct BenchConfig {
    pub(crate) grammar_path: String,
    pub(crate) corpus_path: String,
    pub(crate) never_forms_path: Option<String>,
    pub(crate) dictionary_path: Option<String>,
    pub(crate) lang: String,
    pub(crate) seed: u64,
    pub(crate) max_candidates: u64,
    pub(crate) sample_size: usize,
    pub(crate) suggest_budget_ms: u64,
    pub(crate) max_edits: u64,
    pub(crate) top_k: usize,
    pub(crate) corpus: CorpusMeta,
    pub(crate) output_path: Option<String>,
}

/// Public-safe corpus provenance metadata (contains no local filesystem paths).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct CorpusMeta {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) licence: String,
    pub(crate) url: Option<String>,
    pub(crate) relation: String,
}

/// Coverage suite aggregate metrics.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct CoverageReport {
    pub(crate) types_total: usize,
    pub(crate) tokens_total: u64,
    pub(crate) types_accepted: usize,
    pub(crate) tokens_accepted: u64,
    pub(crate) type_pct: f64,
    pub(crate) token_pct: f64,
    pub(crate) incomplete_count: u64,
    pub(crate) status_breakdown: BTreeMap<String, u64>,
}

/// False-accept rate aggregate metrics on never-forms.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FarReport {
    pub(crate) total: usize,
    pub(crate) accepted: usize,
    pub(crate) accepted_pct: f64,
    pub(crate) incomplete_count: u64,
    pub(crate) status_breakdown: BTreeMap<String, u64>,
}

/// Aggregate accuracy and latency metrics for one suggest perturbation tier.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct SuggestTierReport {
    pub(crate) count: usize,
    pub(crate) top1: usize,
    pub(crate) top3: usize,
    pub(crate) top5: usize,
    pub(crate) top1_pct: Option<f64>,
    pub(crate) top3_pct: Option<f64>,
    pub(crate) top5_pct: Option<f64>,
    pub(crate) complete_count: usize,
    pub(crate) complete_pct: Option<f64>,
    pub(crate) latency_p50_ms: f64,
    pub(crate) latency_p95_ms: f64,
}

/// Full benchmark metrics for one speller engine (grammar or incumbent dictionary).
#[derive(Debug, Clone, Serialize)]
pub(crate) struct EngineReport {
    pub(crate) coverage: CoverageReport,
    pub(crate) far: Option<FarReport>,
    pub(crate) suggest: BTreeMap<String, SuggestTierReport>,
    pub(crate) fuzz: fuzz::FuzzReport,
}

/// Top-level `pangloss.spellerBench/1` JSON report.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct BenchReport {
    pub(crate) schema: String,
    pub(crate) schema_version: String,
    pub(crate) lang: String,
    pub(crate) seed: u64,
    pub(crate) max_candidates: u64,
    pub(crate) max_edits: u64,
    pub(crate) top_k: usize,
    pub(crate) suggest_budget_ms: u64,
    pub(crate) sample_size: usize,
    pub(crate) timestamp: String,
    pub(crate) pangloss_version: String,
    pub(crate) grammar_sha: String,
    pub(crate) grammar_id: String,
    pub(crate) config_hash: String,
    pub(crate) inputs_stamp: String,
    pub(crate) cost_table_id: Option<String>,
    pub(crate) warmup_screen: bool,
    pub(crate) screen_states: Vec<String>,
    pub(crate) corpus: CorpusMeta,
    pub(crate) incumbent: Option<dictionary::IncumbentMeta>,
    pub(crate) grammar: EngineReport,
    pub(crate) incumbent_results: Option<EngineReport>,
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
pub(crate) fn load_corpus(text: &str) -> Result<Vec<(String, u64)>, String> {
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
pub(crate) fn load_never_forms(text: &str) -> Vec<String> {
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

fn open_grammar_session(path: &str) -> Result<Session, String> {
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
    let loaded = crate::serve::load_grammar_for_serve(path)?;
    let source = GrammarSource {
        semantic_hash: loaded.metadata.grammar_hash.clone().unwrap_or_default(),
        writing_system_digest: loaded.metadata.writing_system_digest.clone(),
    };
    let report = LoadReport {
        diagnostics: serde_json::to_value(crate::grammar_health::load_diagnostics(
            &loaded.warnings,
        ))
        .expect("diagnostics serialize"),
        metadata: loaded.metadata,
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

fn check_grammar_words(session: &Session, words: &[String]) -> Result<Vec<Status>, String> {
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
                    out.extend(body.results.into_iter().map(|r| r.status));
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

fn suggest_grammar_word(
    session: &Session,
    word: &str,
    config: &BenchConfig,
    cost_table: Option<&CostTableWire>,
) -> Result<(Vec<String>, bool, bool, Option<String>), String> {
    let token = CancelToken::new();
    let ctx = CallCtx {
        cancel: &token,
        marks: None,
    };
    let req = Request {
        id: "bench-suggest".to_string(),
        schema_version: None,
        max_work: None,
        word_timeout_ms: None,
        max_mem_mib: None,
        op: Op::Suggest(SuggestRequest {
            word: word.to_string(),
            languages: None,
            max_suggestions: Some(config.top_k as u64),
            max_edits: Some(config.max_edits),
            timeout_ms: Some(config.suggest_budget_ms),
            cost_table: cost_table.map(|t| Box::new(t.clone())),
            max_cost: None,
            first_answer_ms: None,
            max_candidates: Some(config.max_candidates),
            suggest_weights: None,
            suggest_weights_path: None,
            document_id: None,
        }),
    };
    match pg_service::handle(session, req, &ctx) {
        Response::Result(ans) => {
            if let AnswerBody::Suggest(body) = ans.body {
                let screen_state = body.screen.and_then(|s| {
                    serde_json::to_value(s)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                });
                let Some(group) = body.results.into_iter().next() else {
                    return Ok((Vec::new(), true, false, screen_state));
                };
                let timed_out = group.stop_reason == Some(pg_service::StopReason::Deadline);
                let words = group.suggestions.into_iter().map(|s| s.word).collect();
                Ok((words, group.complete, timed_out, screen_state))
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
                "d1_kbd" => corrupt::perturb_d1_kbd(target, adj, &mut rng),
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
    mut suggest_fn: F,
) -> Result<BTreeMap<String, SuggestTierReport>, String>
where
    F: FnMut(&str) -> Result<(Vec<String>, bool), String>,
{
    let mut out = BTreeMap::new();
    for (tier, pairs) in tiers {
        let mut top1 = 0usize;
        let mut top3 = 0usize;
        let mut top5 = 0usize;
        let mut complete_count = 0usize;
        let mut latencies = Vec::with_capacity(pairs.len());
        for (typo, target) in pairs {
            let target_nfc: String = target.nfc().collect();
            let started = Instant::now();
            let (suggestions, complete) = suggest_fn(typo)?;
            latencies.push(started.elapsed().as_secs_f64() * 1000.0);
            if complete {
                complete_count += 1;
            }
            if let Some(pos) = suggestions.iter().position(|s| s == &target_nfc) {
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
pub(crate) fn run_bench(config: &BenchConfig) -> Result<BenchReport, String> {
    let corpus_text = std::fs::read_to_string(&config.corpus_path)
        .map_err(|e| format!("read corpus {}: {e}", config.corpus_path))?;
    let corpus = load_corpus(&corpus_text)?;
    let never_forms = match &config.never_forms_path {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("read never-forms {path}: {e}"))?;
            load_never_forms(&text)
        }
        None => Vec::new(),
    };
    let incumbent = match &config.dictionary_path {
        Some(path) => Some(dictionary::load_incumbent(&config.lang, path)?),
        None => None,
    };

    let grammar_sha = read_grammar_sha(&config.grammar_path)?;
    let session = open_grammar_session(&config.grammar_path)?;
    // Build the screen synchronously so `screen_states` and suggest accuracy do not race warmup.
    session.build_screens();
    let ready = session.ready();
    let (cost_table, cost_table_id) = match load_cost_table(&config.lang) {
        Some((table, id)) => (Some(table), Some(id)),
        None => (None, None),
    };
    let adj = corrupt::keyboard_adjacency(cost_table.as_ref());

    let corpus_words: Vec<String> = corpus.iter().map(|(w, _)| w.clone()).collect();
    let grammar_cov_statuses = check_grammar_words(&session, &corpus_words)?;
    let grammar_coverage = coverage_from_statuses(&corpus, &grammar_cov_statuses);
    let grammar_far = config.never_forms_path.as_ref().map(|_| {
        check_grammar_words(&session, &never_forms)
            .map(|statuses| far_from_statuses(never_forms.len(), &statuses))
    });
    let grammar_far = match grammar_far {
        Some(res) => Some(res?),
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

    let mut screen_states_set = BTreeSet::new();
    let grammar_suggest = evaluate_suggest_tiers(&tiers, |typo| {
        let (suggestions, complete, _, state) =
            suggest_grammar_word(&session, typo, config, cost_table.as_ref())?;
        if let Some(s) = state {
            screen_states_set.insert(s);
        }
        Ok((suggestions, complete))
    })?;

    let grammar_fuzz = fuzz::run_fuzz(|word| {
        if word.is_empty() || word.chars().any(char::is_whitespace) {
            return Ok((false, false));
        }
        let statuses = check_grammar_words(&session, &[word.to_string()]).map_err(|_| ())?;
        let status = statuses.first().copied().unwrap_or(Status::Incomplete);
        let timed_out = status == Status::Incomplete && word.chars().count() > MAX_WORD_CHARS;
        Ok((status == Status::Accepted, timed_out))
    });

    let incumbent_results = incumbent
        .as_ref()
        .map(|inc| -> Result<EngineReport, String> {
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
            let suggest = evaluate_suggest_tiers(&tiers, |typo| {
                let (suggestions, complete, _) = dictionary::suggest(&inc.pack, typo, config.top_k);
                Ok((suggestions, complete))
            })?;
            let fuzz_report = fuzz::run_fuzz(|word| {
                let accepted = dictionary::accepts(&inc.pack, word);
                Ok((accepted, false))
            });
            Ok(EngineReport {
                coverage,
                far,
                suggest,
                fuzz: fuzz_report,
            })
        });
    let incumbent_results = match incumbent_results {
        Some(res) => Some(res?),
        None => None,
    };

    let screen_states = screen_states_set.into_iter().collect();
    Ok(BenchReport {
        schema: SCHEMA_ID.to_string(),
        schema_version: SCHEMA_ID.to_string(),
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
        screen_states,
        corpus: config.corpus.clone(),
        incumbent: incumbent.map(|i| i.meta),
        grammar: EngineReport {
            coverage: grammar_coverage,
            far: grammar_far,
            suggest: grammar_suggest,
            fuzz: grammar_fuzz,
        },
        incumbent_results,
    })
}

fn default_corpus_meta(corpus_path: &str) -> (String, String) {
    let path = Path::new(corpus_path);
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "corpus".to_string());
    let id = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.clone());
    (id, name)
}

fn parse_bounded_u64(
    flag: &str,
    value: Option<&str>,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    let Some(raw) = value else {
        return Ok(default);
    };
    let parsed = raw
        .parse::<u64>()
        .map_err(|_| crate::cli_error::usage(format!("{flag} expects an integer, got `{raw}`")))?;
    if parsed < min || parsed > max {
        return Err(crate::cli_error::usage(format!(
            "{flag} must be between {min} and {max}, got {parsed}"
        )));
    }
    Ok(parsed)
}

fn parse_args(args: &[String]) -> Result<BenchConfig, String> {
    let parsed = crate::cli_args::parse("speller-bench", args)?;
    let grammar_path = parsed
        .value("--grammar")
        .ok_or_else(|| crate::cli_args::usage("--grammar is required"))?
        .to_string();
    let corpus_path = parsed
        .value("--corpus")
        .ok_or_else(|| crate::cli_args::usage("--corpus is required"))?
        .to_string();
    let lang = parsed.value("--lang").unwrap_or("und").to_string();
    let seed = parse_bounded_u64("--seed", parsed.value("--seed"), DEFAULT_SEED, 0, u64::MAX)?;
    let max_candidates = parse_bounded_u64(
        "--max-candidates",
        parsed.value("--max-candidates"),
        DEFAULT_MAX_CANDIDATES,
        1,
        MAX_CANDIDATES,
    )?;
    let sample_size = parse_bounded_u64(
        "--sample-size",
        parsed.value("--sample-size"),
        DEFAULT_SAMPLE_SIZE as u64,
        1,
        100_000,
    )? as usize;
    let suggest_budget_ms = parse_bounded_u64(
        "--suggest-budget-ms",
        parsed.value("--suggest-budget-ms"),
        DEFAULT_SUGGEST_BUDGET_MS,
        1,
        MAX_TIMEOUT_MS,
    )?;
    let max_edits = parse_bounded_u64(
        "--max-edits",
        parsed.value("--max-edits"),
        DEFAULT_MAX_EDITS,
        0,
        MAX_EDITS,
    )?;
    let top_k = parse_bounded_u64(
        "--top-k",
        parsed.value("--top-k"),
        DEFAULT_TOP_K as u64,
        1,
        MAX_SUGGESTIONS,
    )? as usize;
    let relation = parsed
        .value("--corpus-relation")
        .unwrap_or("consulted")
        .to_string();
    if !matches!(relation.as_str(), "independent" | "built" | "consulted") {
        return Err(crate::cli_error::usage(format!(
            "--corpus-relation must be independent, built, or consulted, got `{relation}`"
        )));
    }
    let (default_id, default_name) = default_corpus_meta(&corpus_path);
    Ok(BenchConfig {
        grammar_path,
        corpus_path,
        never_forms_path: parsed.value("--never-forms").map(str::to_owned),
        dictionary_path: parsed.value("--dictionary").map(str::to_owned),
        lang,
        seed,
        max_candidates,
        sample_size,
        suggest_budget_ms,
        max_edits,
        top_k,
        corpus: CorpusMeta {
            id: parsed
                .value("--corpus-id")
                .map_or(default_id, str::to_owned),
            name: parsed
                .value("--corpus-name")
                .map_or(default_name, str::to_owned),
            licence: parsed
                .value("--corpus-licence")
                .unwrap_or("unknown")
                .to_string(),
            url: parsed.value("--corpus-url").map(str::to_owned),
            relation,
        },
        output_path: parsed.value("--output").map(str::to_owned),
    })
}

/// CLI entrypoint for `pangloss speller-bench`.
pub(crate) fn run_speller_bench(args: &[String]) -> Result<(), String> {
    let config = parse_args(args)?;
    let report = run_bench(&config)?;
    let json =
        serde_json::to_string_pretty(&report).map_err(|e| format!("serialize report: {e}"))?;
    match &config.output_path {
        Some(path) => std::fs::write(path, format!("{json}\n")).map_err(|e| {
            crate::cli_error::typed("output_unwritable", format!("write {path}: {e}"))
        }),
        None => {
            println!("{json}");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let cfg = BenchConfig {
            grammar_path: grammar_path.display().to_string(),
            corpus_path: corpus_path.display().to_string(),
            never_forms_path: Some(never_path.display().to_string()),
            dictionary_path: None,
            lang: "und".to_string(),
            seed: 42,
            max_candidates: 20_000,
            sample_size: 10,
            suggest_budget_ms: 10_000,
            max_edits: 2,
            top_k: 5,
            corpus: CorpusMeta {
                id: "fixture".to_string(),
                name: "fixture".to_string(),
                licence: "CC0-1.0".to_string(),
                url: None,
                relation: "consulted".to_string(),
            },
            output_path: None,
        };
        let mut r1 = serde_json::to_value(run_bench(&cfg).expect("run 1")).unwrap();
        let mut r2 = serde_json::to_value(run_bench(&cfg).expect("run 2")).unwrap();
        strip_wall_clock_fields(&mut r1);
        strip_wall_clock_fields(&mut r2);
        assert_eq!(r1, r2);
        assert_eq!(r1["schema"], SCHEMA_ID);
        assert_eq!(r1["schema_version"], SCHEMA_ID);
        assert_eq!(r1["grammar"]["coverage"]["type_pct"], 100.0);
        assert_eq!(r1["grammar"]["coverage"]["token_pct"], 100.0);
        assert_eq!(r1["grammar"]["far"]["total"], 3);
        assert_eq!(r1["grammar"]["far"]["accepted"], 1);
    }

    fn strip_wall_clock_fields(value: &mut serde_json::Value) {
        if let Some(obj) = value.as_object_mut() {
            for key in ["timestamp", "latency_p50_ms", "latency_p95_ms", "max_ms"] {
                obj.remove(key);
            }
            for v in obj.values_mut() {
                strip_wall_clock_fields(v);
            }
        }
    }
}
