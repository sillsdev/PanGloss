//! `parse`: one word through the loaded grammar, as `pangloss parse` does after loading.

use std::sync::Arc;

use web_time::Instant;

use pg_analyzer::intake::{judge_case_policy, FormOutcome};
use pg_analyzer::{CaseForm, CasePolicy};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::readings;
use crate::response_cache::{CachedTraceDetails, TraceDetailsKey};
use crate::rich_trace;
use crate::session::{ParseView, Session};
use crate::stop::StopReason;
use crate::translation::{TranslationAnswer, TranslationMode};
use crate::verdict::effective_case_eval;
use crate::UnsegmentableAt;

/// A `parse` request. `traceDetails: true` is `parse <project> <word> --trace --json --trace-details`; `false` is
/// `--trace --json`, minus the rule-trace tree unless `ruleTrace`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ParseRequest {
    /// The word to parse; not empty.
    pub word: String,
    /// Answer with the `pangloss.trace-details` document as `result`.
    #[serde(default)]
    pub trace_details: bool,
    /// With `traceDetails` false, append the JSON rule-trace tree to `result`. `traceDetails` true ignores it.
    #[serde(default)]
    pub rule_trace: bool,
    /// `true` or a positive integer N (`true` is 8): add a top-level `ruleCosts` object listing the N objects that
    /// reserved the most work steps for this word, with the unattributed remainder. It runs the parse with a stats
    /// collector, which does not change `workSteps`.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(schema_with = "rule_costs_schema"))]
    pub rule_costs: RuleCosts,
    /// Add `analyses` and `unavailable`: the readings of a `pangloss.parse-analysis` row, with no trace tree built.
    /// Cannot be combined with `traceDetails`, `ruleTrace` or `ruleCosts`.
    #[serde(default)]
    pub analyses: bool,
    /// With `analyses`, add each reading's `morphSpans` (null where no sound span exists, with a typed reason per morph).
    #[serde(default)]
    pub morph_spans: bool,
    /// With `analyses` or `traceDetails`, add each reading's surface-ordered `morphOccurrences`, preserving repeated
    /// affixes and compound members with optional `application` and `subsumed`.
    #[serde(default)]
    pub morph_occurrences: bool,
    /// With `analyses`, add `translation`: `true` for English readings, `"explain"` for per-piece
    /// provenance and named ties, or `"ir"` (native/CLI only) for gloss-independent `SemOp` IR.
    #[serde(default)]
    pub translation: TranslationMode,
    /// With `analyses` and `translation`, return an unparsed word unchanged as a proper-name reading (`#1879`).
    #[serde(default)]
    pub name: bool,
    /// With `translation`, allow opted-in human-approved FieldWorks `WfiGloss` readings to take
    /// precedence over `entry`, `composed`, and `literal` readings. Defaults to `false`.
    #[serde(default)]
    pub include_wfi_glosses: bool,
    /// Answer with `verdict`, the word's verdict and its structured analyses, each of which `generate` takes back
    /// as `analysis`. The verdict never guesses. Cannot be combined with `analyses`, `traceDetails`, `ruleTrace`,
    /// `ruleCosts` or `casePolicy`.
    #[serde(default)]
    pub verdict: bool,
    /// Parse as `check` reads a word under this policy: `written-then-lower` (try the word as written, then its
    /// lowercase form when that differs, using the session text policy's locale) or `exact`. When sent, the answer
    /// carries `form` (`written` or `lowercase`). Absent: parse `word` as sent and omit `form`.
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for ParseRequest {
    /// The refusals that read more than one field. The message names the fields.
    fn validate(&self) -> Result<(), String> {
        if self.word.is_empty() {
            return Err("\"word\" must not be empty".to_string());
        }
        if self.morph_spans && !self.analyses {
            return Err("\"morphSpans\" requires \"analyses\": true".to_string());
        }
        if self.morph_occurrences && !self.analyses && !self.trace_details {
            return Err(
                "\"morphOccurrences\" requires \"analyses\": true or \"traceDetails\": true"
                    .to_string(),
            );
        }
        if self.translation.is_enabled() && !self.analyses {
            return Err("\"translation\" requires \"analyses\": true".to_string());
        }
        if self.name && !self.translation.is_enabled() {
            return Err("\"name\" requires \"translation\" to be enabled".to_string());
        }
        if self.include_wfi_glosses && !self.translation.is_enabled() {
            return Err("\"includeWfiGlosses\" requires \"translation\"".to_string());
        }
        #[cfg(target_family = "wasm")]
        if self.translation == TranslationMode::Ir {
            return Err(
                "\"translation\": \"ir\" is only available in native/CLI builds".to_string(),
            );
        }
        if self.analyses
            && (self.trace_details || self.rule_trace || self.rule_costs.top().is_some())
        {
            return Err(
                "\"analyses\" cannot be combined with \"traceDetails\", \"ruleTrace\" or \"ruleCosts\""
                    .to_string(),
            );
        }
        if self.verdict
            && (self.analyses
                || self.trace_details
                || self.rule_trace
                || self.rule_costs.top().is_some())
        {
            return Err(
                "\"verdict\" cannot be combined with \"analyses\", \"traceDetails\", \"ruleTrace\" or \"ruleCosts\""
                    .to_string(),
            );
        }
        if self.verdict && self.case_policy.is_some() {
            return Err("\"verdict\" cannot be combined with \"casePolicy\"".to_string());
        }
        Ok(())
    }
}

/// `ruleCosts`: off, on with the default count, or on with a count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RuleCosts {
    #[default]
    Off,
    Top(usize),
}

impl RuleCosts {
    pub fn top(self) -> Option<usize> {
        match self {
            Self::Off => None,
            Self::Top(n) => Some(n),
        }
    }
}

impl<'de> Deserialize<'de> for RuleCosts {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = RuleCosts;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a boolean or a positive integer")
            }
            fn visit_bool<E>(self, v: bool) -> Result<RuleCosts, E> {
                Ok(if v {
                    RuleCosts::Top(rich_trace::DEFAULT_RULE_COSTS)
                } else {
                    RuleCosts::Off
                })
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<RuleCosts, E> {
                if v == 0 {
                    return Err(E::invalid_value(serde::de::Unexpected::Unsigned(v), &self));
                }
                Ok(RuleCosts::Top(usize::try_from(v).unwrap_or(usize::MAX)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<RuleCosts, E> {
                match u64::try_from(v) {
                    Ok(v) => self.visit_u64(v),
                    Err(_) => Err(E::invalid_value(serde::de::Unexpected::Signed(v), &self)),
                }
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

#[cfg(feature = "schema")]
fn rule_costs_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "anyOf": [{"type": "boolean"}, {"type": "integer", "minimum": 1}],
        "default": false
    })
}

/// The `status` of a parse. Timeout counts are wall-clock dependent, so a `TIMEOUT` word is not reproducible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ParseStatus {
    /// The search finished.
    #[serde(rename = "ok")]
    Ok,
    /// The work cap stopped the search.
    #[serde(rename = "CAP")]
    Cap,
    /// A memory cap stopped the search.
    #[serde(rename = "MEMCAP")]
    MemCap,
    /// The per-word deadline stopped the search.
    #[serde(rename = "TIMEOUT")]
    Timeout,
    /// The word cannot be segmented in this grammar, so it was not searched.
    #[serde(rename = "SKIPPED")]
    Skipped,
    /// The caller cancelled before the word started; nothing was parsed.
    #[serde(rename = "CANCELLED")]
    Cancelled,
}

impl ParseStatus {
    /// The status of a finished parse, shared by `batch` and the service.
    pub fn of(outcome: &pg_parse::ParseOutcome) -> Self {
        if outcome.invalid_shape {
            Self::Skipped
        } else if outcome.timed_out {
            Self::Timeout
        } else if outcome.capture_capped || outcome.word_mem_capped {
            Self::MemCap
        } else if outcome.capped {
            Self::Cap
        } else {
            Self::Ok
        }
    }

    /// The reason a stopped parse stopped; `None` for a parse that finished or was not searched.
    pub fn stop_reason(self) -> Option<StopReason> {
        match self {
            Self::Ok | Self::Skipped => None,
            Self::Cap => Some(StopReason::WorkLimit),
            Self::MemCap => Some(StopReason::MemoryLimit),
            Self::Timeout => Some(StopReason::Deadline),
            Self::Cancelled => Some(StopReason::Cancelled),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Cap => "CAP",
            Self::MemCap => "MEMCAP",
            Self::Timeout => "TIMEOUT",
            Self::Skipped => "SKIPPED",
            Self::Cancelled => "CANCELLED",
        }
    }
}

/// The `result` field of a `parse` answer: a JSON value or pre-validated raw JSON bytes (for `traceDetails`).
#[derive(Debug, Clone)]
pub enum ParseResult {
    Value(Value),
    Raw(Arc<RawValue>),
}

impl ParseResult {
    /// Materializes `result` as a [`serde_json::Value`] (zero-cost clone for `Value`, parses once for `Raw`).
    pub fn to_value(&self) -> Value {
        match self {
            Self::Value(v) => v.clone(),
            Self::Raw(raw) => {
                serde_json::from_str(raw.get()).expect("raw parse result is valid JSON")
            }
        }
    }

    /// Returns the pre-serialized JSON slice when backed by `RawValue`.
    pub fn as_raw(&self) -> Option<&RawValue> {
        match self {
            Self::Value(_) => None,
            Self::Raw(raw) => Some(raw),
        }
    }
}

impl Serialize for ParseResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Value(v) => v.serialize(serializer),
            Self::Raw(raw) => raw.serialize(serializer),
        }
    }
}

/// Why a candidate guessed root was refused before synthesis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GuessRefusalReasonWire {
    MatchesListedStem,
}

/// Which listed stem matched a refused guessed root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MatchedListedStemWire {
    #[serde(rename_all = "camelCase")]
    Grammar {
        entry_id: String,
        allomorph_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Supplied {
        entry_id: String,
        realization_id: String,
    },
}

/// One candidate guessed root refused before synthesis under `--refuse-listed-stem-guesses`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct RefusedListedStemGuessWire {
    pub guess: String,
    pub matched: MatchedListedStemWire,
    pub stratum: u32,
    pub reason: GuessRefusalReasonWire,
}

/// Projects engine-level refused listed-stem guesses to their wire representation using `grammar` ids.
pub fn project_refused_listed_stem_guesses(
    refused: &[pg_parse::RefusedListedStemGuess],
    grammar: &pg_grammar::model::Grammar,
) -> Vec<RefusedListedStemGuessWire> {
    refused
        .iter()
        .map(|item| {
            let matched = match &item.matched {
                pg_parse::MatchedListedStem::Grammar { allomorph, entry } => {
                    MatchedListedStemWire::Grammar {
                        entry_id: grammar
                            .entries
                            .get(entry.0 as usize)
                            .map(|e| e.authored_id.clone())
                            .unwrap_or_else(|| entry.0.to_string()),
                        allomorph_id: grammar
                            .allomorph_xml_key(*allomorph)
                            .map(str::to_owned)
                            .unwrap_or_else(|| allomorph.0.to_string()),
                    }
                }
                pg_parse::MatchedListedStem::Supplied {
                    entry_id,
                    realization_id,
                } => MatchedListedStemWire::Supplied {
                    entry_id: entry_id.clone(),
                    realization_id: realization_id.clone(),
                },
            };
            let reason = match item.reason {
                pg_parse::GuessRefusalReason::MatchesListedStem => {
                    GuessRefusalReasonWire::MatchesListedStem
                }
            };
            RefusedListedStemGuessWire {
                guess: item.guess.clone(),
                matched,
                stratum: u32::from(item.stratum.0),
                reason,
            }
        })
        .collect()
}

/// A `parse` answer.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ParseAnswer {
    /// The cold command's exit code; always 0, a stopped word is a result.
    pub exit_code: i32,
    pub status: ParseStatus,
    /// The word's parser work steps.
    pub work_steps: usize,
    /// Why the search stopped early; absent for a word that finished or was not searched. The code of a `status`
    /// other than `ok` and `SKIPPED`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// Where the word stopped segmenting; present only when `status` is `SKIPPED` and the failing position is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsegmentable_at: Option<UnsegmentableAt>,
    /// Whether the guesser found the analyses, whatever the `--guess` flag.
    pub guessed: bool,
    /// Guessed roots dropped because they matched a listed stem case-sensitively in NFD.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_listed_stem_guesses: Vec<RefusedListedStemGuessWire>,
    /// Which form of the word was read (`written` or `lowercase`), using `check`'s naming. Present only when the
    /// request sent `casePolicy` and at least one form ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<CaseForm>,
    /// The cold command's stdout: the `pangloss.trace-details` document under `traceDetails`, else the text
    /// `<word>\t<signature>\n` (plus the rule-trace tree under `ruleTrace`).
    #[cfg_attr(feature = "schema", schemars(schema_with = "result_schema"))]
    pub result: ParseResult,
    /// The `ruleCosts` object, when asked for and not already inside the trace-details document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "rule_costs_answer_schema"))]
    pub rule_costs: Option<Value>,
    /// The readings of the word, when `analyses` was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "analyses_schema"))]
    pub analyses: Option<Value>,
    /// One diagnostic per reading that could not be projected, when `analyses` was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<Vec<String>>,
    /// The word's meaning, when `translation` was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<TranslationAnswer>,
    /// Phase timings, present only when the server was started with `--timing`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<ParseTiming>,
}

/// Wall-clock milliseconds, so never compared across runs.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ParseTiming {
    pub parse_ms: u64,
    pub render_ms: u64,
}

/// A `parse` answer: the parse, or under `verdict` the word's verdict alone.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum ParseReply {
    Parse(Box<ParseAnswer>),
    Verdict(VerdictAnswer),
}

/// The answer to `parse` with `verdict`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VerdictAnswer {
    /// The word verdict (`docs/formats/serve-protocol.md`, "`parse` with `verdict`").
    #[cfg_attr(feature = "schema", schemars(schema_with = "verdict_schema"))]
    pub verdict: Value,
}

/// [`Session::check_word_bounded`]'s verdict on `word`, under the request's bounds.
fn verdict_of(
    session: &Session,
    slot_idx: usize,
    word: &str,
    bounds: &Bounds,
) -> Result<VerdictAnswer, ErrorBody> {
    let verdict = session.check_word_bounded_of(slot_idx, word, bounds);
    let verdict = serde_json::to_value(&*verdict)
        .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?;
    Ok(VerdictAnswer { verdict })
}

#[cfg(feature = "schema")]
fn verdict_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let status = generator.subschema_for::<crate::verdict::Status>();
    let flag = json!({"type": "boolean"});
    schemars::json_schema!({
        "type": "object",
        "properties": {
            "status": status,
            "analyses": {"type": "array", "items": {"type": "array", "items": {"type": "string"}, "minItems": 2, "maxItems": 2}},
            "structured": {"type": "array", "items": {"type": "object"}},
            "capped": flag,
            "captureCapped": flag,
            "wordMemCapped": flag,
            "depthCapped": flag,
            "invalidShape": flag,
            "timedOut": flag,
            "cancelled": flag,
            "guessed": flag,
            "candidatesGenerated": {"type": "integer"},
            "revision": {"type": "string"}
        },
        "required": ["status", "analyses", "structured", "capped", "captureCapped", "wordMemCapped", "invalidShape", "timedOut", "guessed", "candidatesGenerated", "revision"]
    })
}

/// The `interfaces.serveOps.parse` capability object.
pub fn describe() -> Value {
    json!({
        // Hand-kept; describe_declares_the_parse_request_fields pins ruleTrace and traceDetails.
        "request": ["id", "op", "word", "traceDetails", "ruleTrace", "ruleCosts", "analyses", "morphSpans", "morphOccurrences", "translation", "name", "includeWfiGlosses", "verdict", "casePolicy", "language", "grammarId"],
        "casePolicies": ["written-then-lower", "exact"],
        "forms": ["written", "lowercase"],
        "casePolicy": "optional written-then-lower or exact, judged by check's judge_case_policy helper using the session text policy's locale; when sent, the answer carries form (written or lowercase) and the other fields describe that form. Cannot be combined with verdict. Absent: parses word as sent and omits form",
        "defaultAnalyses": false,
        "defaultMorphSpans": false,
        "defaultMorphOccurrences": false,
        "splitOfListedEntry": "a reading of two or more stems carries the entry id of a listed stem that another reading of the word has, with the same part of speech, syntactic and MPR features and the same morphs before and after the stems; in analyses and in traceDetails result.analyses, never removing or reordering a reading",
        "analyses": "true adds top-level analyses and unavailable members: the readings of a pangloss.parse-analysis row (docs/parse-analysis-format.md), the values pangloss batch --analyses writes for the word (and batch --lexicon reads the same LexiconDocument as serve lexicon): a root supplied by lexicon is a morph with suppliedEntry and null form and msa. No trace tree is built. It cannot be combined with traceDetails, ruleTrace or ruleCosts",
        "morphSpans": "true, only with analyses, adds each reading's morphSpans exactly as pangloss batch --analyses --morph-spans writes it (null where no sound span exists, with a typed reason per morph)",
        "morphOccurrences": "true, with analyses or traceDetails, adds each reading's surface-ordered morphOccurrences preserving repeated affixes and compound members with optional application and subsumed",
        "defaultTranslation": false,
        "translation": "true, \"explain\", or native-only \"ir\" (only with analyses) adds a top-level translation member: status (ok, partial after a limit, or unavailable with a reason), readings in English best first, leftOut for omitted literal readings, optional per-piece explain provenance and named ties for \"explain\", and irSchemaVersion/translationRevision/irReadings for \"ir\" (docs/formats/serve-protocol.md, \"`parse` with `translation`\")",
        "defaultName": false,
        "name": "true, with analyses and translation, adds the word as written as a name reading only when the word has no parse",
        "defaultIncludeWfiGlosses": false,
        "includeWfiGlosses": "true, only with translation, allows opted-in human-approved FieldWorks WfiGloss entries (loaded via --include-wfi-glosses) to precede entry, composed, and literal readings in deterministic deduped order",
        "defaultTraceDetails": false,
        "defaultRuleTrace": false,
        "defaultRuleCosts": false,
        "defaultVerdict": false,
        "verdict": "true answers with the one member verdict: status, analyses, structured, revision and the stop flags of the word, never guessed. Each structured analysis goes back to generate as analysis, with the verdict's revision. It cannot be combined with analyses, traceDetails, ruleTrace or ruleCosts",
        "ruleCosts": "true or a positive integer N (true is 8): the response gains a top-level ruleCosts object listing the N objects that reserved the most work steps for this word, with the unattributed remainder; it works on a word the parser stops on. It runs the parse with a stats collector, which does not change workSteps; with traceDetails false and no ruleTrace the parse stays untraced",
        "ruleTrace": "with traceDetails false, the JSON rule-trace tree is appended to result only when ruleTrace is true; it is neither built nor sent otherwise. traceDetails true ignores ruleTrace",
    })
}

/// What a finished search says about itself: a cancel outranks the engine's own stops, which are the budget's.
fn status_of(
    outcome: &pg_parse::ParseOutcome,
    budget: &pg_rules::stratum::WordBudget,
) -> ParseStatus {
    if budget.cancelled() {
        ParseStatus::Cancelled
    } else {
        ParseStatus::of(outcome)
    }
}

/// The `internal` error text when a parse panics, for the dispatcher and the in-process call alike.
pub(crate) const PANICKED: &str = "parser panicked; see stderr";

impl ServiceOp for ParseRequest {
    const NAME: &'static str = "parse";
    const PANIC_MESSAGE: &'static str = PANICKED;
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "word",
        "traceDetails",
        "ruleTrace",
        "ruleCosts",
        "analyses",
        "morphSpans",
        "morphOccurrences",
        "translation",
        "name",
        "includeWfiGlosses",
        "verdict",
        "casePolicy",
        "language",
        "grammarId",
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
        let reply = if self.verdict {
            ParseReply::Verdict(verdict_of(session, slot, &self.word, bounds)?)
        } else {
            ParseReply::Parse(Box::new(
                run_slot(session, slot, self, bounds).and_then(ParseParts::into_answer)?,
            ))
        };
        Ok((slot, AnswerBody::Parse(reply)))
    }
}

impl ParseAnswer {
    /// Streams `ParseAnswer`'s JSON fields into a map serializer without `#[serde(tag)]` buffering so `RawValue` passes through verbatim.
    pub(crate) fn serialize_entries<M: serde::ser::SerializeMap>(
        &self,
        map: &mut M,
    ) -> Result<(), M::Error> {
        map.serialize_entry("exitCode", &self.exit_code)?;
        map.serialize_entry("status", &self.status)?;
        map.serialize_entry("workSteps", &self.work_steps)?;
        if let Some(reason) = &self.stop_reason {
            map.serialize_entry("stopReason", reason)?;
        }
        if let Some(at) = &self.unsegmentable_at {
            map.serialize_entry("unsegmentableAt", at)?;
        }
        map.serialize_entry("guessed", &self.guessed)?;
        if !self.refused_listed_stem_guesses.is_empty() {
            map.serialize_entry(
                "refusedListedStemGuesses",
                &self.refused_listed_stem_guesses,
            )?;
        }
        if let Some(form) = &self.form {
            map.serialize_entry("form", form)?;
        }
        map.serialize_entry("result", &self.result)?;
        if let Some(costs) = &self.rule_costs {
            map.serialize_entry("ruleCosts", costs)?;
        }
        if let Some(analyses) = &self.analyses {
            map.serialize_entry("analyses", analyses)?;
        }
        if let Some(unavailable) = &self.unavailable {
            map.serialize_entry("unavailable", unavailable)?;
        }
        if let Some(translation) = &self.translation {
            map.serialize_entry("translation", translation)?;
        }
        if let Some(timing) = &self.timing {
            map.serialize_entry("timing", timing)?;
        }
        Ok(())
    }
}

/// The document a parse writes after its head.
#[derive(Debug, Clone)]
pub enum Document {
    /// Nothing follows the head.
    None,
    /// The JSON rule-trace tree, appended to the head.
    Tree(String),
    /// The `pangloss.trace-details` document, which is the whole output.
    Details(String),
    /// Pre-validated `pangloss.trace-details` JSON shared directly from cache without cloning or reparsing.
    DetailsRaw(Arc<RawValue>),
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::Tree(a), Self::Tree(b)) => a == b,
            (Self::Details(a), Self::Details(b)) => a == b,
            (Self::DetailsRaw(a), Self::DetailsRaw(b)) => a.get() == b.get(),
            (Self::Details(a), Self::DetailsRaw(b)) | (Self::DetailsRaw(b), Self::Details(a)) => {
                a == b.get()
            }
            _ => false,
        }
    }
}

impl Eq for Document {}

/// One parse before it is laid out: the exact cold-command bytes (`head` then `document`) and the parts the command
/// reads for its `--gloss` lines and its stop note. [`ParseParts::into_answer`] is the wire form.
#[derive(Debug, Clone)]
pub struct ParseParts {
    pub status: ParseStatus,
    pub work_steps: usize,
    pub guessed: bool,
    pub refused_listed_stem_guesses: Vec<RefusedListedStemGuessWire>,
    /// `<word>\t<signature>\n`, then the `guessed:` line when the session asked for guessing.
    pub head: String,
    pub document: Document,
    pub rule_costs: Option<Value>,
    /// The `analyses` and `unavailable` members, when `analyses` was asked for.
    pub readings: Option<(Value, Vec<String>)>,
    /// The `translation` member, when asked for.
    pub translation: Option<TranslationAnswer>,
    /// The word's readings, the input of `--gloss`.
    pub structured: Vec<pg_parse::WordAnalysis>,
    pub stops: pg_parse::StopReasons,
    pub unsegmentable_at: Option<UnsegmentableAt>,
    pub form: Option<CaseForm>,
    pub timing: Option<ParseTiming>,
}

impl ParseParts {
    fn cancelled() -> Self {
        Self {
            status: ParseStatus::Cancelled,
            work_steps: 0,
            guessed: false,
            refused_listed_stem_guesses: Vec::new(),
            head: String::new(),
            document: Document::None,
            rule_costs: None,
            readings: None,
            translation: None,
            structured: Vec::new(),
            stops: pg_parse::StopReasons::default(),
            unsegmentable_at: None,
            form: None,
            timing: None,
        }
    }

    /// The wire answer: `result` is the details document as raw JSON, else `head` followed by `document`.
    pub fn into_answer(self) -> Result<ParseAnswer, ErrorBody> {
        let result = match self.document {
            Document::DetailsRaw(raw) => ParseResult::Raw(raw),
            Document::Details(text) => RawValue::from_string(text)
                .map(|raw| ParseResult::Raw(Arc::from(raw)))
                .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?,
            Document::Tree(tree) => {
                let mut text = self.head;
                text.push_str(&tree);
                ParseResult::Value(Value::String(text))
            }
            Document::None => ParseResult::Value(Value::String(self.head)),
        };
        let (analyses, unavailable) = match self.readings {
            Some((analyses, unavailable)) => (Some(analyses), Some(unavailable)),
            None => (None, None),
        };
        Ok(ParseAnswer {
            exit_code: 0,
            status: self.status,
            work_steps: self.work_steps,
            stop_reason: self.status.stop_reason(),
            unsegmentable_at: self.unsegmentable_at,
            guessed: self.guessed,
            refused_listed_stem_guesses: self.refused_listed_stem_guesses,
            form: self.form,
            result,
            rule_costs: self.rule_costs,
            analyses,
            unavailable,
            translation: self.translation,
            timing: self.timing,
        })
    }
}

fn unsegmentable_at_of(
    word: &str,
    outcome: &pg_parse::ParseOutcome,
    budget: &pg_rules::stratum::WordBudget,
) -> Option<UnsegmentableAt> {
    if budget.cancelled() {
        return None;
    }
    outcome
        .invalid_shape_position
        .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(word, pos))
}

/// Which rule-trace renderer `run_slot_with_trace` uses when `rule_trace` is true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraceFormat {
    Json,
    Text,
}

/// Runs one parse under `bounds`: the request's work, time and memory limits replace the session's, and a cancel,
/// asked for before the word starts or while it runs, stops it with `CANCELLED`.
pub(crate) fn run(
    session: &Session,
    request: ParseRequest,
    bounds: &Bounds,
) -> Result<ParseParts, ErrorBody> {
    run_slot_with_trace(session, 0, request, bounds, TraceFormat::Json)
}

/// Runs one parse under `bounds`, rendering the rule-trace tree as text instead of JSON.
pub(crate) fn run_text_trace(
    session: &Session,
    request: ParseRequest,
    bounds: &Bounds,
) -> Result<ParseParts, ErrorBody> {
    run_slot_with_trace(session, 0, request, bounds, TraceFormat::Text)
}

pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: ParseRequest,
    bounds: &Bounds,
) -> Result<ParseParts, ErrorBody> {
    run_slot_with_trace(session, slot_idx, request, bounds, TraceFormat::Json)
}

fn form_outcome_of(parts: &Result<ParseParts, ErrorBody>) -> FormOutcome {
    let Ok(parts) = parts else {
        return FormOutcome::Stopped;
    };
    if !parts.structured.is_empty() {
        FormOutcome::Accepted
    } else if parts.status == ParseStatus::Cancelled
        || parts.stops.capped
        || parts.stops.capture_capped
        || parts.stops.word_mem_capped
        || parts.stops.timed_out
    {
        FormOutcome::Stopped
    } else if parts.stops.invalid_shape || parts.status == ParseStatus::Skipped {
        FormOutcome::Unsearchable
    } else {
        FormOutcome::Rejected
    }
}

fn held_language_of(session: &Session, slot_idx: usize, language: Option<&str>) -> Option<String> {
    if let Some(tag) = language {
        return session.spelling_source(tag).map(|(own, _)| own.to_string());
    }
    if session.is_multi_grammar() {
        return session.grammars[slot_idx].bound_languages.first().cloned();
    }
    session.check_language().map(str::to_string)
}

fn run_slot_with_trace(
    session: &Session,
    slot_idx: usize,
    request: ParseRequest,
    bounds: &Bounds,
    trace_format: TraceFormat,
) -> Result<ParseParts, ErrorBody> {
    if bounds.is_cancelled() {
        return Ok(ParseParts::cancelled());
    }
    let Some(policy) = request.case_policy else {
        return run_single_form(
            session,
            slot_idx,
            &request,
            request.word.as_str(),
            bounds,
            trace_format,
        );
    };
    let policy_snap = bounds.text_policy_of(slot_idx);
    let language = held_language_of(session, slot_idx, request.language.as_deref());
    let case_eval = effective_case_eval(session, policy_snap, Some(policy), language.as_deref());
    let ran_lower = std::cell::Cell::new(false);
    let eval = judge_case_policy(
        request.word.as_str(),
        case_eval,
        |form_word| {
            let is_lower = form_word != request.word.as_str();
            if is_lower && bounds.is_cancelled() {
                return Ok(ParseParts::cancelled());
            }
            if is_lower {
                ran_lower.set(true);
            }
            run_single_form(session, slot_idx, &request, form_word, bounds, trace_format)
        },
        form_outcome_of,
        |res| res.is_err() || parts_cancelled(res),
    );
    let (form, parts) = match eval.accepted {
        Some((form, parts)) => (form, parts?),
        None => {
            let mut outcomes = eval.outcomes;
            if let Some(err_idx) = outcomes.iter().position(|(_, _, res)| res.is_err()) {
                let (_, _, res) = outcomes.swap_remove(err_idx);
                return Err(res.expect_err("err_idx points to Err"));
            }
            let pick = outcomes
                .iter()
                .position(|(_, o, _)| *o == FormOutcome::Stopped)
                .or_else(|| {
                    outcomes
                        .iter()
                        .position(|(_, o, _)| *o == FormOutcome::Rejected)
                })
                .unwrap_or(0);
            let (form, _, res) = outcomes.swap_remove(pick);
            (form, res?)
        }
    };
    let form = (form != CaseForm::Lowercase || ran_lower.get()).then_some(form);
    Ok(ParseParts { form, ..parts })
}

fn parts_cancelled(res: &Result<ParseParts, ErrorBody>) -> bool {
    matches!(res, Ok(parts) if parts.status == ParseStatus::Cancelled)
}

/// The meaning of the parsed word; a parse that a limit stopped may lack a reading.
fn translation_of(
    session: &Session,
    slot_idx: usize,
    view: &ParseView,
    word: &str,
    parts: &ParseParts,
    projected: Option<Vec<(usize, Vec<pg_parse::ParseMorphOccurrence>)>>,
    request: &ParseRequest,
) -> TranslationAnswer {
    let translator = session.grammars[slot_idx].translator();
    crate::translation::answer_for_projected(
        translator.map_err(|why| why.reason()),
        session.grammar_of(slot_idx),
        word,
        &parts.structured,
        projected,
        parts.status,
        crate::translation::BatchTranslateOptions {
            gloss_language: view.gloss_language.as_deref(),
            mode: request.translation,
            name: request.name,
            include_wfi_glosses: request.include_wfi_glosses,
        },
    )
}

fn run_single_form(
    session: &Session,
    slot_idx: usize,
    request: &ParseRequest,
    word: &str,
    bounds: &Bounds,
    trace_format: TraceFormat,
) -> Result<ParseParts, ErrorBody> {
    if bounds.is_cancelled() {
        return Ok(ParseParts::cancelled());
    }
    let view = session.parse_view_of(slot_idx);
    let morpher = &view.morpher;
    let grammar = session.grammar_of(slot_idx);
    let parse_opts = session.parse_options_of(slot_idx);
    let budget = morpher.bounded_word_budget(&bounds.run_bounds());
    let render_err = |e: String| ErrorBody::new(ErrorCode::RenderFailed, e);
    let rule_costs = request.rule_costs.top();
    let timing = |parse_ms: u64, render_ms: u64| {
        session.timing_enabled_of(slot_idx).then_some(ParseTiming {
            parse_ms,
            render_ms,
        })
    };
    if request.trace_details {
        let started = Instant::now();
        let cache_key = (!bounds.names_a_bound()).then(|| TraceDetailsKey {
            slot_idx,
            slot_revision: view.revision.clone(),
            word: word.to_string(),
            morph_occurrences: request.morph_occurrences,
            rule_costs,
        });
        if let Some(key) = &cache_key {
            if let Some(hit) = session
                .overlay
                .trace_details
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(key)
            {
                let parse_ms = started.elapsed().as_millis() as u64;
                return Ok(hit.to_parts(timing(parse_ms, 0)));
            }
        }
        let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
        let stats = pg_rules::stats::StatsCollector::new(grammar);
        let run = pg_parse::ParseRun::default()
            .trace(&sink)
            .stats(&stats)
            .budget(&budget);
        let trace_opts = parse_opts.with_rules_fired(true);
        let (mut outcome, reports) = morpher.parse_word_run(word, &trace_opts, &run);
        let rows = stats.rows();
        let parse_ms = started.elapsed().as_millis() as u64;
        let rendered = rich_trace::render_with_details(
            grammar,
            &sink,
            sink.root(),
            word,
            &outcome,
            &rows,
            started.elapsed(),
            session.trace_metadata_of(slot_idx),
            rule_costs,
            request.morph_occurrences,
            Some(&reports.rules_fired),
        )
        .map_err(render_err)?;
        let render_ms = (started.elapsed().as_millis() as u64).saturating_sub(parse_ms);
        let status = status_of(&outcome, &budget);
        let stops = outcome.stop_reasons();
        let unsegmentable_at = unsegmentable_at_of(word, &outcome, &budget);
        let structured = std::mem::take(&mut outcome.structured);
        let refused_listed_stem_guesses =
            project_refused_listed_stem_guesses(&outcome.refused_listed_stem_guesses, grammar);
        let raw_doc: Arc<RawValue> = Arc::from(
            RawValue::from_string(rendered)
                .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?,
        );
        if let Some(key) = cache_key {
            let entry = Arc::new(CachedTraceDetails {
                status,
                work_steps: outcome.work_steps,
                guessed: outcome.guessed,
                refused_listed_stem_guesses: refused_listed_stem_guesses.clone(),
                document: Arc::clone(&raw_doc),
                structured: structured.clone(),
                stops,
                unsegmentable_at,
            });
            if entry.is_cacheable() {
                session
                    .overlay
                    .trace_details
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(key, entry);
            }
        }
        // The document carries ruleCosts itself (v6), so the answer does not repeat it.
        return Ok(ParseParts {
            status,
            work_steps: outcome.work_steps,
            guessed: outcome.guessed,
            refused_listed_stem_guesses,
            head: String::new(),
            document: Document::DetailsRaw(raw_doc),
            rule_costs: None,
            readings: None,
            translation: None,
            structured,
            stops,
            unsegmentable_at,
            form: None,
            timing: timing(parse_ms, render_ms),
        });
    }
    if request.analyses {
        let translate = request.translation.is_enabled();
        let (mut parts, projected) = parse_readings(
            session,
            slot_idx,
            &view,
            word,
            request.morph_spans,
            request.morph_occurrences || translate,
            translate,
            bounds,
            &budget,
            timing,
        )?;
        if translate {
            parts.translation = Some(translation_of(
                session, slot_idx, &view, word, &parts, projected, request,
            ));
        }
        return Ok(parts);
    }
    let sink = pg_rules::trace::TreeTraceSink::new();
    let started = Instant::now();
    // The tree sink is the cost; without ruleTrace the parse runs on the no-op sink.
    let stats = rule_costs
        .is_some()
        .then(|| pg_rules::stats::StatsCollector::new(grammar));
    let trace = request
        .rule_trace
        .then_some(&sink as &dyn pg_rules::trace::TraceSink);
    let mut run = pg_parse::ParseRun::default().budget(&budget);
    if let Some(trace) = trace {
        run = run.trace(trace);
    }
    if let Some(stats) = stats.as_ref() {
        run = run.stats(stats);
    }
    let (mut outcome, _) = morpher.parse_word_run(word, parse_opts, &run);
    let rows = stats.as_ref().map(|s| s.rows()).unwrap_or_default();
    let rule_costs = match rule_costs {
        Some(top_n) => Some(
            rich_trace::rule_costs_json(
                grammar,
                session.identities_of(slot_idx),
                &rows,
                &outcome,
                top_n,
            )
            .map_err(render_err)?,
        ),
        None => None,
    };
    let parse_ms = started.elapsed().as_millis() as u64;
    let render_started = Instant::now();
    let document = match sink.root().filter(|_| request.rule_trace) {
        Some(root) => Document::Tree(match trace_format {
            TraceFormat::Json => crate::trace_render::render_json(grammar, &sink, root),
            TraceFormat::Text => crate::trace_render::render_text(grammar, &sink, root),
        }),
        None => Document::None,
    };
    Ok(ParseParts {
        status: status_of(&outcome, &budget),
        work_steps: outcome.work_steps,
        guessed: outcome.guessed,
        refused_listed_stem_guesses: project_refused_listed_stem_guesses(
            &outcome.refused_listed_stem_guesses,
            grammar,
        ),
        head: signature_text(session, slot_idx, word, &outcome),
        document,
        rule_costs,
        readings: None,
        translation: None,
        structured: std::mem::take(&mut outcome.structured),
        stops: outcome.stop_reasons(),
        unsegmentable_at: unsegmentable_at_of(word, &outcome, &budget),
        form: None,
        timing: timing(parse_ms, render_started.elapsed().as_millis() as u64),
    })
}

/// The cold command's plain stdout for a word.
fn signature_text(
    session: &Session,
    slot_idx: usize,
    word: &str,
    outcome: &pg_parse::ParseOutcome,
) -> String {
    let mut stdout = format!("{}\t{}\n", word, outcome.signature());
    if session.guess_of(slot_idx) {
        stdout.push_str(&format!("guessed:\t{}\n", outcome.guessed));
    }
    stdout
}

type ProjectedOccurrences = Vec<(usize, Vec<pg_parse::ParseMorphOccurrence>)>;

/// An untraced parse with projected readings, sharing `session.overlay.verdicts` when safe (unspanned, default options, NFD); never stores stopped words.
#[allow(clippy::too_many_arguments)]
fn parse_readings(
    session: &Session,
    slot_idx: usize,
    view: &crate::session::ParseView,
    word: &str,
    morph_spans: bool,
    morph_occurrences: bool,
    keep_projected: bool,
    bounds: &Bounds,
    budget: &pg_rules::stratum::WordBudget,
    timing: impl Fn(u64, u64) -> Option<ParseTiming>,
) -> Result<(ParseParts, Option<ProjectedOccurrences>), ErrorBody> {
    let started = Instant::now();
    let cacheable = !morph_spans
        && session.parse_options_of(slot_idx) == &pg_parse::ParseOptions::default()
        && !session.guess_of(slot_idx)
        && unicode_normalization::is_nfd(word);
    let cached = if cacheable {
        session.cached_verdict_of(slot_idx, &view.revision, word)
    } else {
        None
    };
    if let Some(hit) = &cached {
        // Bypass on any request-level work/mem bound so `maxWork == hit.work_steps` and suspended work units never serve stale `ok`.
        let hit_usable = !hit.stopped()
            && !hit.had_duplicates
            && bounds.requested_work().is_none()
            && bounds.mem_bytes().is_none();
        if hit_usable {
            let parse_ms = started.elapsed().as_millis() as u64;
            return parse_parts_from_verdict(
                session,
                slot_idx,
                word,
                hit,
                morph_occurrences,
                keep_projected,
                parse_ms,
                timing,
            );
        }
    }
    let opts = session
        .parse_options_of(slot_idx)
        .with_morph_spans(morph_spans);
    let run = pg_parse::ParseRun::default().budget(budget);
    #[cfg(test)]
    session.overlay.record_parse_run();
    let (mut outcome, reports) = view.morpher.parse_word_run(word, &opts, &run);
    let parse_ms = started.elapsed().as_millis() as u64;
    let cancelled = budget.cancelled();
    let finished = !outcome.capped
        && !outcome.capture_capped
        && !outcome.word_mem_capped
        && !outcome.timed_out
        && !cancelled;
    if cacheable && finished && cached.is_none() {
        let verdict =
            std::sync::Arc::new(verdict_preserving_outcome(&outcome, view.revision.clone()));
        session.cache_verdict_of(slot_idx, word, verdict);
    }
    let render_started = Instant::now();
    let (analyses, unavailable, kept_indices) = readings::project_structured_readings_indexed(
        word,
        outcome.invalid_shape,
        &outcome.structured,
        session.grammar_of(slot_idx),
        &reports,
        morph_spans,
        morph_occurrences,
    );
    let render_err = |e: serde_json::Error| ErrorBody::new(ErrorCode::RenderFailed, e.to_string());
    let readings_value = serde_json::to_value(&analyses).map_err(render_err)?;
    let projected = keep_projected.then(|| {
        kept_indices
            .into_iter()
            .zip(
                analyses
                    .into_iter()
                    .map(|row| row.morph_occurrences.unwrap_or_default()),
            )
            .collect()
    });
    Ok((
        ParseParts {
            status: status_of(&outcome, budget),
            work_steps: outcome.work_steps,
            guessed: outcome.guessed,
            refused_listed_stem_guesses: project_refused_listed_stem_guesses(
                &outcome.refused_listed_stem_guesses,
                session.grammar_of(slot_idx),
            ),
            head: signature_text(session, slot_idx, word, &outcome),
            document: Document::None,
            rule_costs: None,
            readings: Some((readings_value, unavailable)),
            translation: None,
            structured: std::mem::take(&mut outcome.structured),
            stops: outcome.stop_reasons(),
            unsegmentable_at: unsegmentable_at_of(word, &outcome, budget),
            form: None,
            timing: timing(parse_ms, render_started.elapsed().as_millis() as u64),
        },
        projected,
    ))
}

fn clone_outcome_for_verdict(outcome: &pg_parse::ParseOutcome) -> pg_parse::ParseOutcome {
    pg_parse::ParseOutcome {
        partials: Vec::new(),
        analyses: outcome.analyses.clone(),
        structured: outcome.structured.clone(),
        capped: outcome.capped,
        capture_capped: outcome.capture_capped,
        word_mem_capped: outcome.word_mem_capped,
        depth_capped: outcome.depth_capped,
        memo_capped: outcome.memo_capped,
        memo_overflow: outcome.memo_overflow,
        invalid_shape: outcome.invalid_shape,
        invalid_shape_position: outcome.invalid_shape_position,
        work_steps: outcome.work_steps,
        timed_out: outcome.timed_out,
        guessed: outcome.guessed,
        candidates_generated: outcome.candidates_generated,
        cost: None,
        wildcard: outcome.wildcard,
        refused_listed_stem_guesses: outcome.refused_listed_stem_guesses.clone(),
    }
}

fn verdict_preserving_outcome(
    outcome: &pg_parse::ParseOutcome,
    revision: pg_lexicon::Revision,
) -> crate::verdict::WordVerdict {
    Session::verdict_from_outcome(clone_outcome_for_verdict(outcome), false, revision)
}

fn parse_status_of_verdict(verdict: &crate::verdict::WordVerdict) -> ParseStatus {
    if verdict.cancelled {
        ParseStatus::Cancelled
    } else if verdict.invalid_shape {
        ParseStatus::Skipped
    } else if verdict.timed_out {
        ParseStatus::Timeout
    } else if verdict.capture_capped || verdict.word_mem_capped {
        ParseStatus::MemCap
    } else if verdict.capped {
        ParseStatus::Cap
    } else {
        ParseStatus::Ok
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_parts_from_verdict(
    session: &Session,
    slot_idx: usize,
    word: &str,
    verdict: &crate::verdict::WordVerdict,
    morph_occurrences: bool,
    keep_projected: bool,
    parse_ms: u64,
    timing: impl Fn(u64, u64) -> Option<ParseTiming>,
) -> Result<(ParseParts, Option<ProjectedOccurrences>), ErrorBody> {
    let render_started = Instant::now();
    let empty_reports = pg_parse::morpher::options::ReadingReports::default();
    let (analyses, unavailable, kept_indices) = readings::project_structured_readings_indexed(
        word,
        verdict.invalid_shape,
        &verdict.structured,
        session.grammar_of(slot_idx),
        &empty_reports,
        false,
        morph_occurrences,
    );
    let render_err = |e: serde_json::Error| ErrorBody::new(ErrorCode::RenderFailed, e.to_string());
    let readings_value = serde_json::to_value(&analyses).map_err(render_err)?;
    let projected = keep_projected.then(|| {
        kept_indices
            .into_iter()
            .zip(
                analyses
                    .into_iter()
                    .map(|row| row.morph_occurrences.unwrap_or_default()),
            )
            .collect()
    });
    let head = format!(
        "{}\t{}\n",
        word,
        pg_parse::result_signature(&verdict.analyses)
    );
    let unsegmentable_at = if verdict.cancelled {
        None
    } else {
        verdict
            .invalid_shape_position
            .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(word, pos))
    };
    let stops = pg_parse::StopReasons {
        capped: verdict.capped,
        capture_capped: verdict.capture_capped,
        word_mem_capped: verdict.word_mem_capped,
        depth_capped: verdict.depth_capped,
        invalid_shape: verdict.invalid_shape,
        timed_out: verdict.timed_out,
    };
    Ok((
        ParseParts {
            status: parse_status_of_verdict(verdict),
            work_steps: verdict.work_steps,
            guessed: verdict.guessed,
            refused_listed_stem_guesses: Vec::new(),
            head,
            document: Document::None,
            rule_costs: None,
            readings: Some((readings_value, unavailable)),
            translation: None,
            structured: verdict.structured.clone(),
            stops,
            unsegmentable_at,
            form: None,
            timing: timing(parse_ms, render_started.elapsed().as_millis() as u64),
        },
        projected,
    ))
}

#[cfg(feature = "schema")]
fn result_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"anyOf": [{"type": "string"}, {"type": "object"}]})
}

#[cfg(feature = "schema")]
fn rule_costs_answer_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "object",
        "properties": {
            "attributedWorkSteps": {"type": "integer"},
            "objectCount": {"type": "integer"},
            "objects": {"type": "array", "items": {"type": "object"}},
            "reproducible": {"type": "boolean"},
            "stopped": {"type": "boolean"},
            "topN": {"type": "integer"},
            "unattributedWorkSteps": {"type": "integer"},
            "workSteps": {"type": "integer"}
        },
        "required": ["attributedWorkSteps", "objectCount", "objects", "reproducible", "stopped", "topN", "unattributedWorkSteps", "workSteps"]
    })
}

#[cfg(feature = "schema")]
fn analyses_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let pair = json!({"type": "array", "items": {"type": "integer"}, "minItems": 2, "maxItems": 2});
    let span = json!({
        "type": "object",
        "properties": {
            "segments": pair,
            "offsets": {"anyOf": [pair, {"type": "null"}]},
            "text": {"type": ["string", "null"]},
            "wordRange": {"anyOf": [pair, {"type": "null"}]}
        },
        "required": ["segments", "offsets", "text", "wordRange"]
    });
    let spans = json!({"type": "array", "items": span});
    let rule = json!({"anyOf": [{"type": "object"}, {"type": "null"}]});
    let id = json!({"type": ["string", "null"]});
    let morph = json!({
        "type": "object",
        "properties": {
            "form": id,
            "msa": id,
            "inflType": id,
            "guessedString": id,
            "suppliedEntry": {"type": "string"},
            "overridesEntry": {"type": "string"}
        },
        "required": ["form", "msa", "inflType", "guessedString"]
    });
    let morph_occurrence = json!({
        "type": "object",
        "properties": {
            "form": id,
            "entry": id,
            "msa": id,
            "inflType": id,
            "guessedString": id,
            "suppliedEntry": {"type": "string"},
            "overridesEntry": {"type": "string"},
            "application": {"type": "integer", "minimum": 0, "maximum": 254},
            "subsumed": {"type": "boolean"}
        },
        "required": ["form", "msa", "inflType", "guessedString"]
    });
    schemars::json_schema!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "morphs": {"type": "array", "items": morph},
                "morphOccurrences": {"type": "array", "items": morph_occurrence},
                "splitOfListedEntry": {"type": "string"},
                "morphSpans": {"anyOf": [{"type": "null"}, {
                    "type": "object",
                    "properties": {
                        "surface": {"type": "string"},
                        "segmentCount": {"type": "integer"},
                        "morphemes": {"type": "array", "items": {"type": "object", "properties": {
                            "item": {"type": "integer"},
                            "spans": {"anyOf": [spans, {"type": "null"}]},
                            "reason": {"type": ["string", "null"]},
                            "rule": rule
                        }, "required": ["item", "spans", "reason", "rule"]}},
                        "unattributed": {"type": "array", "items": {"type": "object", "properties": {
                            "segments": pair, "offsets": {"anyOf": [pair, {"type": "null"}]},
                            "text": {"type": ["string", "null"]}, "wordRange": {"anyOf": [pair, {"type": "null"}]},
                            "reason": {"type": "string"}, "rule": rule
                        }, "required": ["segments", "offsets", "text", "wordRange", "reason", "rule"]}}
                    },
                    "required": ["surface", "segmentCount", "morphemes", "unattributed"]
                }]}
            },
            "required": ["morphs"]
        }
    })
}

#[cfg(test)]
#[path = "parse_cache_tests.rs"]
mod cache_tests;

#[cfg(test)]
#[path = "parse_case_tests.rs"]
mod case_tests;

#[cfg(test)]
#[path = "parse_refuse_listed_stem_tests.rs"]
mod refuse_listed_stem_tests;
