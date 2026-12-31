//! `classifyDelta`: read-only before/after text policy comparison aggregated by `(fromBucket, toBucket, ruleId?)`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use web_time::{Duration, Instant};

use super::pipeline::{self, ClassifyOptions};
use super::similarity::SimilarityBudget;
use super::{
    check_batch_stop, validate_range, validate_timeout_ms, validate_words, CasePolicy,
    ClassifyBucket, ClassifyStopReason, MAX_TIMEOUT_MS, MAX_WORDS,
};
use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::text_policy::{TextPolicyDelta, MAX_TEXT_POLICY_BYTES, TEXT_POLICY_FORMAT};
use crate::verdict::Verdicts;

const VERSION: u32 = 1;

/// Default maximum moved surface types sampled per `(fromBucket, toBucket, ruleId)` cell.
pub const DEFAULT_SAMPLE_LIMIT: usize = 10;
/// Hard cap on `sampleLimit`.
pub const MAX_SAMPLE_LIMIT: usize = 100;

impl ServiceOp for ClassifyDeltaRequest {
    const NAME: &'static str = "classifyDelta";
    const PANIC_MESSAGE: &'static str = "classifier delta panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "words",
        "candidatePolicy",
        "language",
        "grammarId",
        "languages",
        "casePolicy",
        "sampleLimit",
        "timeoutMs",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run(session, slot, &self, bounds)
            .map(|body| (slot, AnswerBody::ClassifyDelta(Box::new(body))))
    }
}

/// A `classifyDelta` request comparing the session's active text policy against a candidate policy without mutating session state.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassifyDeltaRequest {
    /// Non-empty tokens to compare, in input order (1..=65536).
    pub words: Vec<String>,
    /// Candidate `pangloss-text-policy/v1` TOML document (at most 256 KiB) previewed as Layer 3 (`workspace`) without mutating session state.
    pub candidate_policy: String,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
    /// Optional per-request ordered contact languages overriding `[contact_languages].ordered`.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// Optional case policy override; defaults to each side's effective text policy / session default.
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// Maximum moved surface types sampled per `(fromBucket, toBucket, ruleId)` cell (1..=100; default 10).
    #[serde(default)]
    pub sample_limit: Option<usize>,
    /// Optional whole-request wall-clock deadline in milliseconds (1..=600000).
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

impl OpRequest for ClassifyDeltaRequest {
    fn validate(&self) -> Result<(), String> {
        validate_words(&self.words)?;
        if self.candidate_policy.is_empty() {
            return Err("\"candidatePolicy\" must not be empty".to_string());
        }
        if self.candidate_policy.len() > MAX_TEXT_POLICY_BYTES {
            return Err(format!(
                "\"candidatePolicy\" has {} bytes; the most is {MAX_TEXT_POLICY_BYTES}",
                self.candidate_policy.len()
            ));
        }
        if let Some(languages) = &self.languages {
            crate::ops::check::validate_languages("\"languages\"", languages)?;
        }
        validate_range("sampleLimit", self.sample_limit, MAX_SAMPLE_LIMIT)?;
        validate_timeout_ms(self.timeout_ms)?;
        Ok(())
    }
}

/// Unique-type and token counts for unchanged tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyDeltaCounts {
    pub types: usize,
    pub tokens: usize,
}

/// Aggregated movement cell keyed by `(fromBucket, toBucket, ruleId?)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyDeltaCell {
    pub from_bucket: ClassifyBucket,
    pub to_bucket: ClassifyBucket,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    pub types: usize,
    pub tokens: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_types: Vec<String>,
}

/// The answer to `classifyDelta`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyDeltaAnswer {
    pub inputs_stamp: String,
    /// Per-grammar content stamps keyed by `grammarId`, matching `ready.grammars[].inputsStamp`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grammar_inputs_stamps: BTreeMap<String, String>,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<ClassifyStopReason>,
    pub total_tokens: usize,
    pub total_types: usize,
    pub processed_tokens: usize,
    pub processed_types: usize,
    pub unchanged: ClassifyDeltaCounts,
    pub cells: Vec<ClassifyDeltaCell>,
}

/// The `interfaces.serveOps.classifyDelta` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": ClassifyDeltaRequest::REQUEST_FIELDS,
        "documentFormat": TEXT_POLICY_FORMAT,
        "buckets": [
            "accepted",
            "ignored",
            "non-word",
            "encoding-defect",
            "other-script",
            "wrong-script",
            "mixed-script",
            "out-of-inventory",
            "other-language",
            "likely-typo",
            "incomplete",
            "unknown",
        ],
        "casePolicies": ["written-then-lower", "exact"],
        "errors": ClassifyDeltaRequest::ERROR_CODES,
        "stopReasons": ["timed_out", "cancelled"],
        "limits": {
            "words": MAX_WORDS,
            "candidatePolicyBytes": MAX_TEXT_POLICY_BYTES,
            "sampleLimit": MAX_SAMPLE_LIMIT,
            "timeoutMs": MAX_TIMEOUT_MS,
        },
        "defaults": {
            "sampleLimit": DEFAULT_SAMPLE_LIMIT,
        },
    })
}

type CellKey = (ClassifyBucket, ClassifyBucket, Option<String>);

fn sync_views(
    dst: &mut [Option<crate::session::ParseView>],
    src: &[Option<crate::session::ParseView>],
) {
    for (dst_slot, src_slot) in dst.iter_mut().zip(src.iter()) {
        if dst_slot.is_none() {
            if let Some(view) = src_slot {
                *dst_slot = Some(crate::session::ParseView {
                    revision: view.revision.clone(),
                    morpher: Arc::clone(&view.morpher),
                    overridden: view.overridden.clone(),
                    lexicon_hash: view.lexicon_hash.clone(),
                    gloss_language: view.gloss_language.clone(),
                });
            }
        }
    }
}

/// Answers one `classifyDelta` request without mutating session state.
pub(crate) fn run(
    session: &Session,
    primary_slot: usize,
    request: &ClassifyDeltaRequest,
    bounds: &Bounds,
) -> Result<ClassifyDeltaAnswer, ErrorBody> {
    let candidate_delta = TextPolicyDelta::from_text(&request.candidate_policy)?;
    session.validate_text_policy_language_of(primary_slot, &candidate_delta)?;
    let after_snapshot = Arc::new(
        session
            .overlay
            .preview_workspace_text_policy_of(primary_slot, &candidate_delta)?,
    );
    let after_policies = (0..session.grammar_count())
        .map(|slot_idx| {
            if slot_idx == primary_slot {
                Arc::clone(&after_snapshot)
            } else {
                bounds.text_policy_or_session_of(session, slot_idx)
            }
        })
        .collect();
    let after_bounds = bounds.clone().with_text_policies(after_policies);

    let deadline = request
        .timeout_ms
        .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
    let sample_limit = request.sample_limit.unwrap_or(DEFAULT_SAMPLE_LIMIT);
    let options = ClassifyOptions {
        languages: request.languages.as_deref(),
        case_policy: request.case_policy,
    };
    let total_types = request
        .words
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>()
        .len();

    let mut before_verdicts = Verdicts::new(session, bounds);
    let mut after_verdicts = Verdicts::new(session, &after_bounds);
    let mut before_sim = SimilarityBudget::from_options(None);
    let mut after_sim = SimilarityBudget::from_options(None);

    let mut seen: HashMap<&str, Option<usize>> = HashMap::new();
    let mut cell_lookup: HashMap<CellKey, usize> = HashMap::new();
    let mut cells: Vec<ClassifyDeltaCell> = Vec::new();
    let mut unchanged = ClassifyDeltaCounts::default();
    let mut processed_tokens = 0usize;
    let mut stop_reason = None;

    for raw_word in &request.words {
        if let Some(reason) = check_batch_stop(bounds, &before_verdicts, deadline)
            .or_else(|| check_batch_stop(&after_bounds, &after_verdicts, deadline))
        {
            stop_reason = Some(reason);
            break;
        }
        if let Some(&outcome) = seen.get(raw_word.as_str()) {
            match outcome {
                Some(idx) => cells[idx].tokens += 1,
                None => unchanged.tokens += 1,
            }
            processed_tokens += 1;
            continue;
        }

        let before = match pipeline::classify_one(
            session,
            primary_slot,
            ClassifyOptions {
                languages: options.languages,
                case_policy: options.case_policy,
            },
            raw_word,
            &mut before_verdicts,
            &mut before_sim,
            deadline,
        ) {
            Ok(res) => res,
            Err(reason) => {
                stop_reason = Some(reason);
                break;
            }
        };

        // Keep both sides pinned to the exact same lexicon snapshot per slot.
        sync_views(&mut after_verdicts.views, &before_verdicts.views);

        let after = match pipeline::classify_one(
            session,
            primary_slot,
            ClassifyOptions {
                languages: options.languages,
                case_policy: options.case_policy,
            },
            raw_word,
            &mut after_verdicts,
            &mut after_sim,
            deadline,
        ) {
            Ok(res) => res,
            Err(reason) => {
                stop_reason = Some(reason);
                break;
            }
        };

        // Back-propagate views first loaded on the candidate side so later before-side words stay pinned.
        sync_views(&mut before_verdicts.views, &after_verdicts.views);

        if before.bucket == after.bucket && before.rule_id == after.rule_id {
            unchanged.types += 1;
            unchanged.tokens += 1;
            seen.insert(raw_word.as_str(), None);
        } else {
            let key: CellKey = (before.bucket, after.bucket, after.rule_id);
            let idx = if let Some(&existing) = cell_lookup.get(&key) {
                existing
            } else {
                let next = cells.len();
                let (from_bucket, to_bucket, rule_id) = key.clone();
                cell_lookup.insert(key, next);
                cells.push(ClassifyDeltaCell {
                    from_bucket,
                    to_bucket,
                    rule_id,
                    types: 0,
                    tokens: 0,
                    sample_types: Vec::new(),
                });
                next
            };
            let cell = &mut cells[idx];
            cell.types += 1;
            cell.tokens += 1;
            if cell.sample_types.len() < sample_limit {
                cell.sample_types.push(raw_word.clone());
            }
            seen.insert(raw_word.as_str(), Some(idx));
        }
        processed_tokens += 1;
    }

    cells.sort_by(|a, b| {
        (a.from_bucket, a.to_bucket, a.rule_id.as_deref()).cmp(&(
            b.from_bucket,
            b.to_bucket,
            b.rule_id.as_deref(),
        ))
    });

    let complete = stop_reason.is_none();
    let (inputs_stamp, grammar_inputs_stamps) =
        crate::ops::check::reply_inputs_stamps(session, bounds, &before_verdicts);

    Ok(ClassifyDeltaAnswer {
        inputs_stamp,
        grammar_inputs_stamps,
        complete,
        stop_reason,
        total_tokens: request.words.len(),
        total_types,
        processed_tokens,
        processed_types: seen.len(),
        unchanged,
        cells,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_checks_words_policy_sample_limit_and_timeout() {
        let valid_policy = format!("format = \"{TEXT_POLICY_FORMAT}\"\n");
        let base = ClassifyDeltaRequest {
            words: vec!["vem".to_string()],
            candidate_policy: valid_policy.clone(),
            language: None,
            grammar_id: None,
            languages: None,
            case_policy: None,
            sample_limit: None,
            timeout_ms: None,
        };
        assert!(base.validate().is_ok());

        for bad in [
            ClassifyDeltaRequest {
                words: vec![],
                ..base.clone()
            },
            ClassifyDeltaRequest {
                words: vec!["vem".to_string(), String::new()],
                ..base.clone()
            },
            ClassifyDeltaRequest {
                candidate_policy: String::new(),
                ..base.clone()
            },
            ClassifyDeltaRequest {
                candidate_policy: "x".repeat(MAX_TEXT_POLICY_BYTES + 1),
                ..base.clone()
            },
            ClassifyDeltaRequest {
                sample_limit: Some(0),
                ..base.clone()
            },
            ClassifyDeltaRequest {
                sample_limit: Some(MAX_SAMPLE_LIMIT + 1),
                ..base.clone()
            },
            ClassifyDeltaRequest {
                timeout_ms: Some(0),
                ..base.clone()
            },
            ClassifyDeltaRequest {
                timeout_ms: Some(MAX_TIMEOUT_MS + 1),
                ..base.clone()
            },
        ] {
            assert!(bad.validate().is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn describe_declares_expected_metadata_and_limits() {
        let doc = describe();
        assert_eq!(doc["readOnly"], true);
        assert_eq!(doc["serveOnly"], true);
        assert_eq!(doc["documentFormat"], TEXT_POLICY_FORMAT);
        assert_eq!(doc["defaults"]["sampleLimit"], DEFAULT_SAMPLE_LIMIT);
        assert_eq!(doc["limits"]["sampleLimit"], MAX_SAMPLE_LIMIT);
        assert_eq!(doc["limits"]["candidatePolicyBytes"], MAX_TEXT_POLICY_BYTES);
    }
}
