//! Per-candidate feature logging for `pangloss speller-bench --dump-features <path.jsonl>`.

use std::io::Write;
use std::path::Path;

use pg_service::cost_table::CostTableWire;
use pg_service::ops::suggest::{SuggestGroup, SuggestReading, SuggestRequest, SuggestionKind};
use pg_service::{CallCtx, CancelToken, Op, Request, Response, Session, Source};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use super::SpellerBenchConfig;

/// Versioned schema discriminator emitted on every `--dump-features` JSONL line.
pub const FEATURES_SCHEMA: &str = "pangloss.speller_bench.features/v1";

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

/// Summary of one `suggest` call returned to benchmark evaluators.
pub(super) struct SuggestWordOutcome {
    pub(super) words: Vec<String>,
    pub(super) complete: bool,
    pub(super) screen_state: Option<String>,
    pub(super) limits: Vec<String>,
    pub(super) stop_reason: Option<String>,
    pub(super) morph_lm_applied: bool,
    pub(super) captured: Option<CapturedSuggest>,
}

/// Rich group- and candidate-level signal metadata captured only when `--dump-features` is set.
#[derive(Debug, Clone)]
pub(super) struct CapturedSuggest {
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
    category: String,
    query: String,
    gold: String,
    left_ctx: Vec<String>,
    right_ctx: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lm_units_per_nat: Option<f64>,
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

fn capture_group(group: &SuggestGroup) -> CapturedSuggest {
    let status = serde_json::to_value(group.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_string());
    let candidates = group
        .suggestions
        .iter()
        .map(|s| {
            let analyses = s.analyses.clone().map(convert_analyses);
            let reading_count = analyses.as_ref().map(Vec::len);
            let cost = serde_json::to_value(s)
                .ok()
                .and_then(|v| v["cost"].as_f64())
                .unwrap_or(0.0);
            CapturedCandidate {
                word: s.word.clone(),
                kind: kind_label(s.kind),
                edits: s.edits,
                cost,
                origin: s.source.map(source_label),
                log_prob: s.log_prob,
                script_changes: s.changes.len(),
                reading_count,
                analyses,
            }
        })
        .collect();
    CapturedSuggest {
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
pub(super) fn suggest_grammar_word(
    session: &Session,
    word: &str,
    config: &SpellerBenchConfig,
    cost_table: Option<&CostTableWire>,
    context_left: &[String],
    context_right: &[String],
    capture_features: bool,
) -> Result<SuggestWordOutcome, String> {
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
            include_analyses: capture_features,
            lm_units_per_nat: config.lm_units_per_nat,
            lm_affix_weight: None,
            lm_bayes_lift_alpha: None,
            lm_entropy_gate_strength: None,
            lm_temperature: None,
            context_left: context_left.to_vec(),
            context_right: context_right.to_vec(),
        }),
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
                        captured: capture_features.then(|| CapturedSuggest {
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
                let captured = capture_features.then(|| capture_group(&group));
                let stop_reason = group.stop_reason.and_then(|r| {
                    serde_json::to_value(r)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                });
                let morph_lm_applied = group.scoring_basis.morph_lm;
                let words = group.suggestions.into_iter().map(|s| s.word).collect();
                Ok(SuggestWordOutcome {
                    words,
                    complete: group.complete,
                    screen_state,
                    limits: group.limits,
                    stop_reason,
                    morph_lm_applied,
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

/// Deterministic accumulator writing `--dump-features` JSONL atomically at the end of a run.
pub(super) struct FeatureRecorder {
    rows: Vec<FeatureRow>,
    lm_units_per_nat: Option<f64>,
    trng_loaded: bool,
    morphlm_loaded: bool,
}

impl FeatureRecorder {
    pub(super) fn new(
        lm_units_per_nat: Option<f64>,
        trng_loaded: bool,
        morphlm_loaded: bool,
    ) -> Self {
        Self {
            rows: Vec::new(),
            lm_units_per_nat,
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
        left_ctx: &[String],
        right_ctx: &[String],
        elapsed_ms: f64,
        outcome: &SuggestWordOutcome,
    ) {
        let Some(captured) = outcome.captured.clone() else {
            return;
        };
        let gold_nfc: String = gold.nfc().collect();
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
                    script_changes: c.script_changes,
                    reading_count: c.reading_count,
                    analyses: c.analyses,
                }
            })
            .collect();
        let candidate_count = candidates.len();
        let case_index = self.rows.len();
        self.rows.push(FeatureRow {
            schema: FEATURES_SCHEMA,
            mode,
            case_index,
            category: category.to_string(),
            query: query.nfc().collect(),
            gold: gold_nfc,
            left_ctx: left_ctx.to_vec(),
            right_ctx: right_ctx.to_vec(),
            lm_units_per_nat: self.lm_units_per_nat,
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
        });
    }

    pub(super) fn to_jsonl(&self) -> Result<String, String> {
        let mut out = String::new();
        for row in &self.rows {
            let line =
                serde_json::to_string(row).map_err(|e| format!("serialize feature row: {e}"))?;
            out.push_str(&line);
            out.push('\n');
        }
        Ok(out)
    }

    /// Writes all recorded JSONL rows atomically via a same-directory temp file and rename.
    pub(super) fn write_atomic(&self, path: &str) -> Result<(), String> {
        check_target_writable(path)?;
        let target = Path::new(path);
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let payload = self.to_jsonl()?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| format!("create temp file for {path}: {e}"))?;
        temp.write_all(payload.as_bytes())
            .and_then(|()| temp.flush())
            .map_err(|e| format!("write temp file for {path}: {e}"))?;
        temp.persist(target)
            .map_err(|e| format!("persist {path}: {}", e.error))?;
        Ok(())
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
    fn feature_recorder_writes_versioned_jsonl_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        let out_path = dir.path().join("features.jsonl");
        let mut rec = FeatureRecorder::new(Some(30.0), true, false);
        let outcome = SuggestWordOutcome {
            words: vec!["tak".to_string(), "kat".to_string()],
            complete: true,
            screen_state: Some("used".to_string()),
            limits: Vec::new(),
            stop_reason: None,
            morph_lm_applied: false,
            captured: Some(CapturedSuggest {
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
                        script_changes: 0,
                        reading_count: Some(0),
                        analyses: Some(Vec::new()),
                    },
                ],
            }),
        };
        rec.record(
            "isolated",
            "d1_rand",
            "kot",
            "kat",
            &[],
            &[],
            1.23456,
            &outcome,
        );
        rec.write_atomic(&out_path.display().to_string())
            .expect("atomic write");
        let text = std::fs::read_to_string(&out_path).expect("read jsonl");
        let rows: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).expect("valid json"))
            .collect();
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["schema"], FEATURES_SCHEMA);
        assert_eq!(row["mode"], "isolated");
        assert_eq!(row["case_index"], 0);
        assert_eq!(row["category"], "d1_rand");
        assert_eq!(row["gold_rank"], 2);
        assert_eq!(row["candidate_count"], 2);
        assert_eq!(row["elapsed_ms"], 1.235);
        assert_eq!(row["candidates"][0]["rank"], 1);
        assert_eq!(row["candidates"][0]["is_gold"], false);
        assert_eq!(row["candidates"][1]["rank"], 2);
        assert_eq!(row["candidates"][1]["is_gold"], true);
        assert_eq!(row["candidates"][1]["origin"], "wordlist");
    }
}
