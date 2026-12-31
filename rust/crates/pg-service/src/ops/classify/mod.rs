//! `classify`: batch token classification across 12 deterministic buckets with optional summary and bounded similarity.

mod delta;
mod pipeline;
mod similarity;

pub use delta::{
    ClassifyDeltaAnswer, ClassifyDeltaCell, ClassifyDeltaCounts, ClassifyDeltaRequest,
    DEFAULT_SAMPLE_LIMIT, MAX_SAMPLE_LIMIT,
};

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use web_time::{Duration, Instant};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::non_word_rules::NonWordEvidence;
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::{EncodingDefect, ForeignLetter, ScriptFix, UnsegmentableAt};

pub use super::check::CasePolicy;
use super::check::Verdicts;

const VERSION: u32 = 1;

impl ServiceOp for ClassifyRequest {
    const NAME: &'static str = "classify";
    const PANIC_MESSAGE: &'static str = "classifier panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "words",
        "language",
        "grammarId",
        "languages",
        "casePolicy",
        "includeSummary",
        "similarity",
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
        run(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Classify(body)))
    }
}

/// Most words one `classify` request may carry.
pub const MAX_WORDS: usize = 65_536;
/// Default cap on unique eligible rejected types examined by bounded similarity.
pub const DEFAULT_MAX_SIMILARITY_WORDS: usize = 500;
/// Hard cap on `similarity.maxSimilarityWords`.
pub const MAX_SIMILARITY_WORDS: usize = 2_000;
/// Default per-word candidate verification budget for bounded similarity.
pub const DEFAULT_MAX_CANDIDATES: usize = 64;
/// Hard cap on `similarity.maxCandidates`.
pub const MAX_CANDIDATES: usize = 256;
/// Default maximum near-miss suggestions returned per `likely-typo` token.
pub const DEFAULT_MAX_RESULTS: usize = 5;
/// Hard cap on `similarity.maxResults`.
pub const MAX_RESULTS: usize = 20;
/// Hard cap on `timeoutMs`.
pub const MAX_TIMEOUT_MS: u64 = crate::bounds::MAX_WORD_TIMEOUT_MS;

/// Options controlling bounded similarity fallback on remaining `misspelled` tokens.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassifySimilarityOptions {
    /// Enable bounded edit-distance near-miss lookup on remaining `misspelled` tokens.
    #[serde(default)]
    pub enabled: bool,
    /// Cap on unique eligible rejected types evaluated via similarity (1..=2000; default 500).
    #[serde(default)]
    pub max_similarity_words: Option<usize>,
    /// Per-word candidate verification cap (1..=256; default 64).
    #[serde(default)]
    pub max_candidates: Option<usize>,
    /// Maximum near-misses emitted per token (1..=20; default 5).
    #[serde(default)]
    pub max_results: Option<usize>,
}

/// A `classify` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassifyRequest {
    /// Non-empty tokens to classify, in input order (1..=65536).
    pub words: Vec<String>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
    /// Optional per-request ordered contact languages overriding `[contact_languages].ordered`.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// Optional case policy override; defaults to the effective text policy / session default.
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// Emit `summary` totals and bucket counts when `true`.
    #[serde(default)]
    pub include_summary: bool,
    /// Optional bounded similarity search settings for remaining `misspelled` tokens.
    #[serde(default)]
    pub similarity: Option<ClassifySimilarityOptions>,
    /// Optional whole-request wall-clock deadline in milliseconds (1..=600000).
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

pub(super) fn validate_range(field: &str, value: Option<usize>, max: usize) -> Result<(), String> {
    if let Some(n) = value {
        if n == 0 || n > max {
            return Err(format!("\"{field}\" must be an integer from 1 to {max}"));
        }
    }
    Ok(())
}

pub(super) fn validate_words(words: &[String]) -> Result<(), String> {
    if words.is_empty() {
        return Err("\"words\" must not be empty".to_string());
    }
    if words.len() > MAX_WORDS {
        return Err(format!(
            "\"words\" has {} entries; the most is {MAX_WORDS}",
            words.len()
        ));
    }
    for (i, word) in words.iter().enumerate() {
        if word.is_empty() {
            return Err(format!("\"words\"[{i}] must not be empty"));
        }
    }
    Ok(())
}

pub(super) fn validate_timeout_ms(timeout_ms: Option<u64>) -> Result<(), String> {
    if let Some(ms) = timeout_ms {
        if ms == 0 || ms > MAX_TIMEOUT_MS {
            return Err(format!(
                "\"timeoutMs\" must be an integer from 1 to {MAX_TIMEOUT_MS}"
            ));
        }
    }
    Ok(())
}

impl OpRequest for ClassifyRequest {
    fn validate(&self) -> Result<(), String> {
        validate_words(&self.words)?;
        if let Some(languages) = &self.languages {
            super::check::validate_languages("\"languages\"", languages)?;
        }
        if let Some(sim) = &self.similarity {
            validate_range(
                "similarity.maxSimilarityWords",
                sim.max_similarity_words,
                MAX_SIMILARITY_WORDS,
            )?;
            validate_range(
                "similarity.maxCandidates",
                sim.max_candidates,
                MAX_CANDIDATES,
            )?;
            validate_range("similarity.maxResults", sim.max_results, MAX_RESULTS)?;
        }
        validate_timeout_ms(self.timeout_ms)?;
        Ok(())
    }
}

/// The 12 mutually exclusive classification buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ClassifyBucket {
    Accepted,
    Ignored,
    NonWord,
    EncodingDefect,
    OtherScript,
    WrongScript,
    MixedScript,
    OutOfInventory,
    OtherLanguage,
    LikelyTypo,
    Incomplete,
    Unknown,
}

/// Which resource or stage decided a classified token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ClassifySource {
    Wordlist,
    Fieldworks,
    Policy,
    Grammar,
    Dictionary,
    Similarity,
}

/// Why a `classify` request stopped before processing every token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ClassifyStopReason {
    TimedOut,
    Cancelled,
}

/// Normalized surface form when normalization or equivalence rewriting changed the input token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyNormalized {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied_equivalences: Vec<String>,
}

/// A near-miss candidate found by bounded similarity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyNearMiss {
    pub word: String,
    pub distance: u8,
}

/// Supporting evidence for a classified token; omitted completely when empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyEvidence {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<NonWordEvidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub encoding_defects: Vec<EncodingDefect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_letters: Vec<ForeignLetter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub out_of_inventory_letters: Vec<ForeignLetter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<ScriptFix>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsegmentable_at: Option<UnsegmentableAt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near_misses: Vec<ClassifyNearMiss>,
    /// Explicit reason similarity was skipped (`"max_similarity_words"` or `"word_too_long"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub similarity_skipped: Option<String>,
}

impl ClassifyEvidence {
    pub(crate) fn is_empty(&self) -> bool {
        self.matched.is_none()
            && self.encoding_defects.is_empty()
            && self.foreign_letters.is_empty()
            && self.out_of_inventory_letters.is_empty()
            && self.fix.is_none()
            && self.unsegmentable_at.is_none()
            && self.limits.is_empty()
            && self.near_misses.is_empty()
            && self.similarity_skipped.is_none()
    }
}

/// Classification result for one input token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyResult {
    pub bucket: ClassifyBucket,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ClassifySource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalized: Option<ClassifyNormalized>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub evidence: Option<ClassifyEvidence>,
}

/// Per-`(bucket, ruleId)` aggregate counts in `ClassifySummary`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyBucketSummary {
    pub bucket: ClassifyBucket,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    pub types: usize,
    pub tokens: usize,
}

/// Aggregate token and unique-type counts when `includeSummary: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifySummary {
    pub total_tokens: usize,
    pub total_types: usize,
    pub processed_tokens: usize,
    pub processed_types: usize,
    pub buckets: Vec<ClassifyBucketSummary>,
}

/// The answer to `classify`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassifyAnswer {
    pub inputs_stamp: String,
    /// Per-grammar content stamps keyed by `grammarId`, matching `ready.grammars[].inputsStamp`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grammar_inputs_stamps: BTreeMap<String, String>,
    pub complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<ClassifyStopReason>,
    pub results: Vec<ClassifyResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<ClassifySummary>,
}

/// The `interfaces.serveOps.classify` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": ClassifyRequest::REQUEST_FIELDS,
        "similarityOptions": ["enabled", "maxSimilarityWords", "maxCandidates", "maxResults"],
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
        "sources": ["wordlist", "fieldworks", "policy", "grammar", "dictionary", "similarity"],
        "casePolicies": ["written-then-lower", "exact"],
        "errors": ClassifyRequest::ERROR_CODES,
        "stopReasons": ["timed_out", "cancelled"],
        "limits": {
            "words": MAX_WORDS,
            "maxSimilarityWords": MAX_SIMILARITY_WORDS,
            "maxCandidates": MAX_CANDIDATES,
            "maxResults": MAX_RESULTS,
            "timeoutMs": MAX_TIMEOUT_MS,
        },
        "defaults": {
            "includeSummary": false,
            "maxSimilarityWords": DEFAULT_MAX_SIMILARITY_WORDS,
            "maxCandidates": DEFAULT_MAX_CANDIDATES,
            "maxResults": DEFAULT_MAX_RESULTS,
        },
    })
}

pub(crate) fn check_batch_stop(
    bounds: &Bounds,
    verdicts: &Verdicts<'_>,
    deadline: Option<Instant>,
) -> Option<ClassifyStopReason> {
    if bounds.is_cancelled() || verdicts.cancelled {
        Some(ClassifyStopReason::Cancelled)
    } else if deadline.is_some_and(|d| Instant::now() >= d) {
        Some(ClassifyStopReason::TimedOut)
    } else {
        None
    }
}

/// Answers one `classify` request.
pub(crate) fn run(
    session: &Session,
    primary_slot: usize,
    request: &ClassifyRequest,
    bounds: &Bounds,
) -> Result<ClassifyAnswer, ErrorBody> {
    let deadline = request
        .timeout_ms
        .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
    let mut verdicts = Verdicts::new(session, bounds);
    let mut seen: HashMap<&str, ClassifyResult> = HashMap::new();
    let mut results = Vec::with_capacity(request.words.len());
    let mut stop_reason = None;
    let mut sim_state = similarity::SimilarityBudget::from_options(request.similarity.as_ref());

    for raw_word in &request.words {
        if let Some(reason) = check_batch_stop(bounds, &verdicts, deadline) {
            stop_reason = Some(reason);
            break;
        }
        if let Some(cached) = seen.get(raw_word.as_str()) {
            results.push(cached.clone());
            continue;
        }
        match pipeline::classify_one(
            session,
            primary_slot,
            pipeline::ClassifyOptions {
                languages: request.languages.as_deref(),
                case_policy: request.case_policy,
            },
            raw_word,
            &mut verdicts,
            &mut sim_state,
            deadline,
        ) {
            Ok(classified) => {
                seen.insert(raw_word.as_str(), classified.clone());
                results.push(classified);
            }
            Err(reason) => {
                stop_reason = Some(reason);
                break;
            }
        }
    }

    let complete = stop_reason.is_none();
    let summary = request
        .include_summary
        .then(|| build_summary(&request.words, &results));

    let (inputs_stamp, grammar_inputs_stamps) =
        super::check::reply_inputs_stamps(session, bounds, &verdicts);

    Ok(ClassifyAnswer {
        inputs_stamp,
        grammar_inputs_stamps,
        complete,
        stop_reason,
        results,
        summary,
    })
}

fn build_summary(words: &[String], results: &[ClassifyResult]) -> ClassifySummary {
    let total_types = words
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>()
        .len();
    let processed_tokens = results.len();
    let mut seen_types: HashSet<&str> = HashSet::new();
    let mut counts: BTreeMap<(ClassifyBucket, Option<String>), (usize, usize)> = BTreeMap::new();

    for (raw_word, result) in words[..processed_tokens].iter().zip(results) {
        let is_new_type = seen_types.insert(raw_word.as_str());
        let entry = counts
            .entry((result.bucket, result.rule_id.clone()))
            .or_insert((0, 0));
        if is_new_type {
            entry.0 += 1;
        }
        entry.1 += 1;
    }

    let buckets = counts
        .into_iter()
        .map(
            |((bucket, rule_id), (types, tokens))| ClassifyBucketSummary {
                bucket,
                rule_id,
                types,
                tokens,
            },
        )
        .collect();

    ClassifySummary {
        total_tokens: words.len(),
        total_types,
        processed_tokens,
        processed_types: seen_types.len(),
        buckets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_declares_every_bucket_source_and_stop_reason() {
        let doc = describe();
        let all_buckets = [
            ClassifyBucket::Accepted,
            ClassifyBucket::Ignored,
            ClassifyBucket::NonWord,
            ClassifyBucket::EncodingDefect,
            ClassifyBucket::OtherScript,
            ClassifyBucket::WrongScript,
            ClassifyBucket::MixedScript,
            ClassifyBucket::OutOfInventory,
            ClassifyBucket::OtherLanguage,
            ClassifyBucket::LikelyTypo,
            ClassifyBucket::Incomplete,
            ClassifyBucket::Unknown,
        ];
        let emitted_buckets: Vec<Value> = all_buckets
            .into_iter()
            .map(|b| {
                match b {
                    ClassifyBucket::Accepted
                    | ClassifyBucket::Ignored
                    | ClassifyBucket::NonWord
                    | ClassifyBucket::EncodingDefect
                    | ClassifyBucket::OtherScript
                    | ClassifyBucket::WrongScript
                    | ClassifyBucket::MixedScript
                    | ClassifyBucket::OutOfInventory
                    | ClassifyBucket::OtherLanguage
                    | ClassifyBucket::LikelyTypo
                    | ClassifyBucket::Incomplete
                    | ClassifyBucket::Unknown => {}
                }
                serde_json::to_value(b).unwrap()
            })
            .collect();
        assert_eq!(doc["buckets"], Value::Array(emitted_buckets));

        let all_sources = [
            ClassifySource::Wordlist,
            ClassifySource::Fieldworks,
            ClassifySource::Policy,
            ClassifySource::Grammar,
            ClassifySource::Dictionary,
            ClassifySource::Similarity,
        ];
        let emitted_sources: Vec<Value> = all_sources
            .into_iter()
            .map(|s| {
                match s {
                    ClassifySource::Wordlist
                    | ClassifySource::Fieldworks
                    | ClassifySource::Policy
                    | ClassifySource::Grammar
                    | ClassifySource::Dictionary
                    | ClassifySource::Similarity => {}
                }
                serde_json::to_value(s).unwrap()
            })
            .collect();
        assert_eq!(doc["sources"], Value::Array(emitted_sources));

        let emitted_stops: Vec<Value> =
            [ClassifyStopReason::TimedOut, ClassifyStopReason::Cancelled]
                .into_iter()
                .map(|r| {
                    match r {
                        ClassifyStopReason::TimedOut | ClassifyStopReason::Cancelled => {}
                    }
                    serde_json::to_value(r).unwrap()
                })
                .collect();
        assert_eq!(doc["stopReasons"], Value::Array(emitted_stops));
    }
}
