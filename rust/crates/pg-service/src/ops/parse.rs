//! `parse`: one word through the loaded grammar, as `pangloss parse` does after loading.

use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::envelope::{CallCtx, ErrorBody, ErrorCode, OpRequest};
use crate::readings;
use crate::rich_trace;
use crate::session::Session;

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
        if self.analyses
            && (self.trace_details || self.rule_trace || self.rule_costs.top().is_some())
        {
            return Err(
                "\"analyses\" cannot be combined with \"traceDetails\", \"ruleTrace\" or \"ruleCosts\""
                    .to_string(),
            );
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
    /// Whether the guesser found the analyses, whatever the `--guess` flag.
    pub guessed: bool,
    /// The cold command's stdout: the `pangloss.trace-details` document under `traceDetails`, else the text
    /// `<word>\t<signature>\n` (plus the rule-trace tree under `ruleTrace`).
    #[cfg_attr(feature = "schema", schemars(schema_with = "result_schema"))]
    pub result: Value,
    /// The `ruleCosts` object, when asked for and not already inside the trace-details document.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "rule_costs_answer_schema"))]
    pub rule_costs: Option<Value>,
    /// The readings of the word, when `analyses` was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "analyses_schema"))]
    pub analyses: Option<Value>,
    /// One diagnostic per reading that could not be projected, when `analyses` was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<Vec<String>>,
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

/// The `interfaces.serveOps.parse` capability object.
pub fn describe() -> Value {
    json!({
        // Hand-kept; describe_declares_the_parse_request_fields pins ruleTrace and traceDetails.
        "request": ["id", "op", "word", "traceDetails", "ruleTrace", "ruleCosts", "analyses", "morphSpans"],
        "defaultAnalyses": false,
        "defaultMorphSpans": false,
        "analyses": "true adds top-level analyses and unavailable members: the readings of a pangloss.parse-analysis row (docs/parse-analysis-format.md), the same values pangloss batch --analyses writes for the word, with no trace tree built. It cannot be combined with traceDetails, ruleTrace or ruleCosts",
        "morphSpans": "true, only with analyses, adds each reading's morphSpans exactly as pangloss batch --analyses --morph-spans writes it (null where no sound span exists, with a typed reason per morph)",
        "defaultTraceDetails": false,
        "defaultRuleTrace": false,
        "defaultRuleCosts": false,
        "ruleCosts": "true or a positive integer N (true is 8): the response gains a top-level ruleCosts object listing the N objects that reserved the most work steps for this word, with the unattributed remainder; it works on a word the parser stops on. It runs the parse with a stats collector, which does not change workSteps; with traceDetails false and no ruleTrace the parse stays untraced",
        "ruleTrace": "with traceDetails false, the JSON rule-trace tree is appended to result only when ruleTrace is true; it is neither built nor sent otherwise. traceDetails true ignores ruleTrace",
    })
}

/// Runs one parse. A cancel seen before the word starts answers `CANCELLED` and parses nothing; the parser does not poll
/// the token while it runs.
pub(crate) fn run(
    session: &Session<'_>,
    request: ParseRequest,
    ctx: &CallCtx<'_>,
) -> Result<ParseAnswer, ErrorBody> {
    if ctx.cancel.is_cancelled() {
        return Ok(ParseAnswer {
            exit_code: 0,
            status: ParseStatus::Cancelled,
            work_steps: 0,
            guessed: false,
            result: Value::String(String::new()),
            rule_costs: None,
            analyses: None,
            unavailable: None,
            timing: None,
        });
    }
    let render_err = |e: String| ErrorBody::new(ErrorCode::RenderFailed, e);
    let word = request.word.as_str();
    let rule_costs = request.rule_costs.top();
    let timing = |parse_ms: u64, render_ms: u64| {
        session.timing_enabled().then_some(ParseTiming {
            parse_ms,
            render_ms,
        })
    };
    if request.trace_details {
        let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
        let started = Instant::now();
        let (outcome, rows) =
            session
                .morpher()
                .parse_word_traced_with_stats(word, session.parse_options(), &sink);
        let parse_ms = started.elapsed().as_millis() as u64;
        let rendered = rich_trace::render(
            session.grammar(),
            &sink,
            sink.root(),
            word,
            &outcome,
            &rows,
            started.elapsed(),
            session.trace_metadata(),
            rule_costs,
        )
        .map_err(render_err)?;
        let render_ms = (started.elapsed().as_millis() as u64).saturating_sub(parse_ms);
        let value = serde_json::from_str(&rendered).map_err(|e| render_err(e.to_string()))?;
        // The document carries ruleCosts itself (v6), so the answer does not repeat it.
        return Ok(ParseAnswer {
            exit_code: 0,
            status: ParseStatus::of(&outcome),
            work_steps: outcome.work_steps,
            guessed: outcome.guessed,
            result: value,
            rule_costs: None,
            analyses: None,
            unavailable: None,
            timing: timing(parse_ms, render_ms),
        });
    }
    if request.analyses {
        return parse_readings(session, word, request.morph_spans, timing);
    }
    let sink = pg_rules::trace::TreeTraceSink::new();
    let started = Instant::now();
    // The tree sink is the cost; without ruleTrace the parse runs on the no-op sink.
    let opts = session.parse_options();
    let mut rows = Vec::new();
    let outcome = match (request.rule_trace, rule_costs.is_some()) {
        (true, true) => {
            let (outcome, collected) = session
                .morpher()
                .parse_word_traced_with_stats(word, opts, &sink);
            rows = collected;
            outcome
        }
        (true, false) => session.morpher().parse_word_traced(word, opts, &sink),
        (false, true) => {
            let (outcome, collected) = session.morpher().parse_word_with_stats(word, opts);
            rows = collected;
            outcome
        }
        (false, false) => session.morpher().parse_word_opts(word, opts),
    };
    let rule_costs = match rule_costs {
        Some(top_n) => Some(
            rich_trace::rule_costs_json(
                session.grammar(),
                session.identities(),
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
    let mut stdout = signature_text(session, word, &outcome);
    if let Some(root) = sink.root().filter(|_| request.rule_trace) {
        stdout.push_str(&crate::trace_render::render_json(
            session.grammar(),
            &sink,
            root,
        ));
    }
    Ok(ParseAnswer {
        exit_code: 0,
        status: ParseStatus::of(&outcome),
        work_steps: outcome.work_steps,
        guessed: outcome.guessed,
        result: Value::String(stdout),
        rule_costs,
        analyses: None,
        unavailable: None,
        timing: timing(parse_ms, render_started.elapsed().as_millis() as u64),
    })
}

/// The cold command's plain stdout for a word.
fn signature_text(session: &Session<'_>, word: &str, outcome: &pg_parse::ParseOutcome) -> String {
    let mut stdout = format!("{}\t{}\n", word, outcome.signature());
    if session.guess() {
        stdout.push_str(&format!("guessed:\t{}\n", outcome.guessed));
    }
    stdout
}

/// An untraced parse with each reading projected as `batch --analyses` does; `result` is the plain text.
fn parse_readings(
    session: &Session<'_>,
    word: &str,
    morph_spans: bool,
    timing: impl Fn(u64, u64) -> Option<ParseTiming>,
) -> Result<ParseAnswer, ErrorBody> {
    let started = Instant::now();
    let opts = session.parse_options().with_morph_spans(morph_spans);
    let (outcome, reports) = session.morpher().parse_word_reports(word, &opts);
    let parse_ms = started.elapsed().as_millis() as u64;
    let render_started = Instant::now();
    let (analyses, unavailable) =
        readings::project_readings(word, &outcome, session.grammar(), &reports, morph_spans);
    let render_err = |e: serde_json::Error| ErrorBody::new(ErrorCode::RenderFailed, e.to_string());
    Ok(ParseAnswer {
        exit_code: 0,
        status: ParseStatus::of(&outcome),
        work_steps: outcome.work_steps,
        guessed: outcome.guessed,
        result: Value::String(signature_text(session, word, &outcome)),
        rule_costs: None,
        analyses: Some(serde_json::to_value(analyses).map_err(render_err)?),
        unavailable: Some(unavailable),
        timing: timing(parse_ms, render_started.elapsed().as_millis() as u64),
    })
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
    schemars::json_schema!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "morphs": {"type": "array", "items": {"type": "object"}},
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
