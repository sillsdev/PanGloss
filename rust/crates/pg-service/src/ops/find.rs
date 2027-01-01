//! `find`: occurrences of grammar queries or wordforms in text, with surrounding context and optional parse confirmation.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pg_analyzer::intake::{judge_case_policy, CaseEval, FormOutcome};
use pg_analyzer::rewrite::lowercase_for_locale;
use pg_analyzer::CasePolicy;
use pg_parse::ParseOptions;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
#[cfg(target_arch = "wasm32")]
use crate::ops::find_match::resolve_matcher_exact;
#[cfg(not(target_arch = "wasm32"))]
use crate::ops::find_match::{matcher_from_resolved, resolve_matcher_exact};
use crate::ops::find_match::{AnalysisMatch, QueryMatcher};
use crate::ops::screen_query::ScreenQueryObject;
use crate::ops::segment::{
    self, HyphenMode, SegmentMode, SegmentRequest, SpanRequest, MAX_SPANS, MAX_TEXT_BYTES,
};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::text_policy::TextPolicySnapshot;
use crate::verdict::{effective_case_eval, prepare_policy_word, WordVerdict};
use crate::wire::Utf16Index;
use crate::StopReason;

const VERSION: u32 = 1;
/// Row format schema id for `find` output rows.
pub const FIND_ROW_SCHEMA: &str = "pangloss.find-row";
/// Row format schema version for `find` output rows.
pub const FIND_ROW_VERSION: u32 = 1;
/// Maximum queries allowed in one `find` request.
pub const MAX_QUERIES: usize = 64;
/// Maximum `before` or `after` window size allowed in one `find` request.
pub const MAX_CONTEXT_WINDOW: usize = 100;
/// Default number of context words before a match when `context` is omitted.
pub const DEFAULT_CONTEXT_BEFORE: usize = 5;
/// Default number of context words after a match when `context` is omitted.
pub const DEFAULT_CONTEXT_AFTER: usize = 5;

fn default_true() -> bool {
    true
}

impl ServiceOp for FindRequest {
    const NAME: &'static str = "find";
    const PANIC_MESSAGE: &'static str = "find panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "text",
        "spans",
        "queries",
        "context",
        "confirm",
        "maxPerWordform",
        "limit",
        "hyphens",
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
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Find(body)))
    }
}

/// Unit for surrounding context in `find`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum ContextUnit {
    Words,
    Sentence,
}

/// Surrounding context window requested for each emitted `find` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FindContext {
    pub unit: ContextUnit,
    #[serde(default)]
    pub before: usize,
    #[serde(default)]
    pub after: usize,
}

impl Default for FindContext {
    fn default() -> Self {
        Self {
            unit: ContextUnit::Words,
            before: DEFAULT_CONTEXT_BEFORE,
            after: DEFAULT_CONTEXT_AFTER,
        }
    }
}

/// One `find` query: either grammar `objects` (`screen` query shape) or a literal `wordform`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FindQuery {
    /// Unique among the request's queries; echoed on each matching row's `query`.
    pub name: String,
    /// Grammar objects (`docs/formats/screen.md`). Exclusive with `wordform`.
    #[serde(default)]
    pub objects: Option<Vec<ScreenQueryObject>>,
    /// Literal wordform to match in the text. Exclusive with `objects`.
    #[serde(default)]
    pub wordform: Option<String>,
}

/// A `find` request: text, optional spans, one or more queries, and context/confirmation controls.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FindRequest {
    /// Decoded UTF-8 text to search (at most 1,048,576 UTF-8 bytes).
    pub text: String,
    /// Optional decoded UTF-16 ranges of `text` to search (same shape as `segment`).
    #[serde(default)]
    pub spans: Option<Vec<SpanRequest>>,
    /// One or more named queries (grammar `objects` or literal `wordform`).
    pub queries: Vec<FindQuery>,
    /// Context window around each occurrence. Absent defaults to `{unit: "words", before: 5, after: 5}`.
    #[serde(default)]
    pub context: Option<FindContext>,
    /// Confirm candidate occurrences via parse (default `true`). When `false`, returns screen `maybe`/`undecided` without parsing.
    #[serde(default = "default_true")]
    pub confirm: bool,
    /// Optional cap on emitted rows per distinct wordform per query.
    #[serde(default)]
    pub max_per_wordform: Option<usize>,
    /// Optional cap on total emitted rows; sets `truncated: true` when cut off.
    #[serde(default)]
    pub limit: Option<usize>,
    /// Hyphen rule passed to `segment` (`end` default or `join`).
    #[serde(default)]
    pub hyphens: Option<HyphenMode>,
    /// Case policy matching `check`; absent inherits the active text policy (or `written-then-lower` by default).
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for FindRequest {
    fn validate(&self) -> Result<(), String> {
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(format!(
                "\"text\" is {} bytes; the most is {MAX_TEXT_BYTES}",
                self.text.len()
            ));
        }
        if self.spans.as_ref().is_some_and(|s| s.len() > MAX_SPANS) {
            return Err(format!("\"spans\" has more than {MAX_SPANS} entries"));
        }
        if self.queries.is_empty() {
            return Err("\"queries\" must hold at least one query".to_string());
        }
        if self.queries.len() > MAX_QUERIES {
            return Err(format!(
                "\"queries\" has {} entries; the most is {MAX_QUERIES}",
                self.queries.len()
            ));
        }
        let mut names = HashSet::new();
        for (i, query) in self.queries.iter().enumerate() {
            let at = format!("\"queries\"[{i}]");
            if query.name.trim().is_empty() {
                return Err(format!("{at}: \"name\" must not be empty"));
            }
            if !names.insert(query.name.as_str()) {
                return Err(format!("{at}: duplicate query name {:?}", query.name));
            }
            match (&query.objects, &query.wordform) {
                (Some(_), Some(_)) => {
                    return Err(format!("{at}: \"objects\" and \"wordform\" are exclusive"));
                }
                (None, None) => {
                    return Err(format!("{at}: needs \"objects\" or \"wordform\""));
                }
                (Some(objs), None) => {
                    if objs.is_empty() {
                        return Err(format!("{at}: \"objects\" must not be empty"));
                    }
                    validate_objects(&query.name, objs)?;
                }
                (None, Some(wf)) => {
                    if wf.trim().is_empty() {
                        return Err(format!("{at}: \"wordform\" must not be empty"));
                    }
                }
            }
        }
        if let Some(ctx) = self.context {
            if ctx.before > MAX_CONTEXT_WINDOW {
                return Err(format!(
                    "\"context.before\" is {}; the most is {MAX_CONTEXT_WINDOW}",
                    ctx.before
                ));
            }
            if ctx.after > MAX_CONTEXT_WINDOW {
                return Err(format!(
                    "\"context.after\" is {}; the most is {MAX_CONTEXT_WINDOW}",
                    ctx.after
                ));
            }
        }
        if self.max_per_wordform == Some(0) {
            return Err("\"maxPerWordform\" must be at least 1".to_string());
        }
        if self.limit == Some(0) {
            return Err("\"limit\" must be at least 1".to_string());
        }
        Ok(())
    }
}

/// UTF-16 half-open range of an occurrence in `text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FindRange {
    pub start: usize,
    pub end: usize,
}

/// Confirmation outcome for one `find` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum FindOutcome {
    Confirmed,
    Maybe,
    Undecided,
}

/// One `pangloss.find-row` v1 row.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FindRow {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub query: String,
    pub wordform: String,
    pub range: FindRange,
    pub sentence: usize,
    pub left: Vec<String>,
    pub right: Vec<String>,
    pub outcome: FindOutcome,
    /// Canonical parse signature of matching analyses when confirmed by parse; omitted otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// Returned row counts by outcome.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FindCounts {
    pub confirmed: u64,
    pub maybe: u64,
    pub undecided: u64,
}

/// The answer to `find`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FindAnswer {
    pub rows: Vec<FindRow>,
    pub counts: FindCounts,
    pub truncated: bool,
    /// Screen prefilter status when grammar queries ran: `built`, `refused`, `disabled`, or `not_needed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_status: Option<String>,
    /// Present when a bound or cancellation ended the search before completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.find` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": FindRequest::REQUEST_FIELDS,
        "errors": FindRequest::ERROR_CODES,
        "rowFormat": {"schema": FIND_ROW_SCHEMA, "schemaVersion": FIND_ROW_VERSION},
        "contextUnits": ["words", "sentence"],
        "defaultContext": {"unit": "words", "before": DEFAULT_CONTEXT_BEFORE, "after": DEFAULT_CONTEXT_AFTER},
        "outcomes": ["confirmed", "maybe", "undecided"],
        "casePolicies": ["written-then-lower", "exact"],
        "hyphens": {"modes": ["end", "join"], "default": "end"},
        "limits": {
            "textBytes": MAX_TEXT_BYTES,
            "spans": MAX_SPANS,
            "queries": MAX_QUERIES,
            "contextWindow": MAX_CONTEXT_WINDOW
        },
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_objects(name: &str, objects: &[ScreenQueryObject]) -> Result<(), String> {
    let list: Vec<Value> = objects
        .iter()
        .map(|object| {
            let mut value = serde_json::Map::new();
            value.insert("kind".into(), json!(object.kind));
            if let Some(id) = &object.id {
                value.insert("id".into(), json!(id));
            }
            if let Some(absent) = object.may_be_absent {
                value.insert("mayBeAbsent".into(), json!(absent));
            }
            Value::Object(value)
        })
        .collect();
    let doc = json!({
        "schema": crate::screen::QUERIES_SCHEMA,
        "schemaVersion": crate::screen::QUERIES_VERSION,
        "queries": [{"name": name, "objects": list}],
    });
    crate::screen::parse_queries_value(&doc, "queries").map(|_| ())
}

#[cfg(target_arch = "wasm32")]
fn validate_objects(name: &str, objects: &[ScreenQueryObject]) -> Result<(), String> {
    for object in objects {
        if object.kind.is_empty() {
            return Err(format!(
                "query `{name}`: each object needs a non-empty `kind`"
            ));
        }
        if let Some(id) = &object.id {
            if id.is_empty() {
                return Err(format!("query `{name}`: `id` must be a non-empty string"));
            }
        }
        let needs_id = matches!(
            object.kind.as_str(),
            "root"
                | "affix"
                | "compound-rule"
                | "phon-rule"
                | "natural-class"
                | "environment"
                | "feature"
                | "template"
                | "slot"
                | "category"
                | "part-of-speech"
        );
        if object.id.is_none() && needs_id {
            return Err(format!(
                "query `{name}`: an object of kind `{}` needs an `id`",
                object.kind
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScreenHint {
    No,
    #[cfg(not(target_arch = "wasm32"))]
    Maybe,
    Undecided,
}

enum CompiledQuery {
    Wordform {
        name: String,
        target_nfd: String,
        target_lower_nfd: String,
    },
    Grammar {
        name: String,
        matcher: QueryMatcher,
    },
}

impl CompiledQuery {
    fn name(&self) -> &str {
        match self {
            CompiledQuery::Wordform { name, .. } | CompiledQuery::Grammar { name, .. } => name,
        }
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

fn word_variants_for(prepared_nfd: &str, eval: CaseEval<'_>) -> Vec<String> {
    let mut variants = Vec::with_capacity(2);
    let _ = judge_case_policy(
        prepared_nfd,
        eval,
        |variant| {
            let nfd: String = variant.nfd().collect();
            if !variants.contains(&nfd) {
                variants.push(nfd);
            }
            Ok::<(), ()>(())
        },
        |_| FormOutcome::Rejected,
        |_| false,
    );
    if variants.is_empty() {
        variants.push(prepared_nfd.to_string());
    }
    variants
}

fn word_span_indices(
    text: &str,
    spans: Option<&[SpanRequest]>,
    words: &[segment::Word],
) -> Vec<usize> {
    let total_len = Utf16Index::new(text).len() as u64;
    let whole = [(0u64, total_len)];
    let ranges: Vec<(u64, u64)> = match spans {
        Some(list) => list.iter().map(|s| (s.start, s.end)).collect(),
        None => whole.to_vec(),
    };
    let mut out = Vec::with_capacity(words.len());
    let mut cursor = 0usize;
    for word in words {
        let pos = word.start as u64;
        while cursor + 1 < ranges.len() && ranges[cursor].1 <= pos {
            cursor += 1;
        }
        out.push(cursor);
    }
    out
}

fn context_windows(
    words: &[segment::Word],
    span_indices: &[usize],
    idx: usize,
    ctx: FindContext,
) -> (Vec<String>, Vec<String>) {
    let my_span = span_indices[idx];
    let mut left = Vec::new();
    let mut right = Vec::new();
    match ctx.unit {
        ContextUnit::Words => {
            let mut l = idx;
            while l > 0 && left.len() < ctx.before {
                l -= 1;
                if span_indices[l] != my_span {
                    break;
                }
                left.push(words[l].text.clone());
            }
            left.reverse();
            let mut r = idx + 1;
            while r < words.len() && right.len() < ctx.after {
                if span_indices[r] != my_span {
                    break;
                }
                right.push(words[r].text.clone());
                r += 1;
            }
        }
        ContextUnit::Sentence => {
            let my_sent = words[idx].sentence.unwrap_or(0);
            let min_sent = my_sent.saturating_sub(ctx.before);
            let max_sent = my_sent.saturating_add(ctx.after);
            let mut l = idx;
            while l > 0 {
                l -= 1;
                if span_indices[l] != my_span || words[l].sentence.unwrap_or(0) < min_sent {
                    break;
                }
                left.push(words[l].text.clone());
            }
            left.reverse();
            let mut r = idx + 1;
            while r < words.len() {
                if span_indices[r] != my_span || words[r].sentence.unwrap_or(0) > max_sent {
                    break;
                }
                right.push(words[r].text.clone());
                r += 1;
            }
        }
    }
    (left, right)
}

#[cfg(not(target_arch = "wasm32"))]
fn build_query_spec(
    name: &str,
    objects: &[ScreenQueryObject],
) -> pg_foma::cascade_intersect::query::QuerySpec {
    pg_foma::cascade_intersect::query::QuerySpec {
        name: name.to_string(),
        objects: objects
            .iter()
            .map(|o| pg_foma::cascade_intersect::query::QueryObject {
                kind: o.kind.clone(),
                id: o.id.clone(),
                may_be_absent: o.may_be_absent.unwrap_or(false),
            })
            .collect(),
    }
}

fn prepare_wordform_nfd(policy_snap: &TextPolicySnapshot, wordform: &str) -> String {
    let raw_nfd: String = wordform.nfd().collect();
    let pw = prepare_policy_word(policy_snap, wordform, &raw_nfd);
    pw.nfd.nfd().collect()
}

type ScreenHintsResult = (
    String,
    HashMap<(String, String), ScreenHint>,
    Option<StopReason>,
    usize,
);

#[cfg(not(target_arch = "wasm32"))]
fn run_native_screen_hints(
    session: &Session,
    slot_idx: usize,
    snapshot: Option<&pg_lexicon::LexiconSnapshot>,
    specs: &[pg_foma::cascade_intersect::query::QuerySpec],
    unique_variants: &[String],
    bounds: &Bounds,
) -> Result<ScreenHintsResult, ErrorBody> {
    use crate::screen::{ScreenWaitError, SuppliedOverlay, Verdict, Word};

    let mut hints = HashMap::new();
    if specs.is_empty() || unique_variants.is_empty() {
        return Ok(("not_needed".to_string(), hints, None, 0));
    }
    if !session.screen_enabled() {
        return Ok(("disabled".to_string(), hints, None, 0));
    }
    let interrupt = bounds.interrupt();
    let (screen, _stage) =
        match session.screen_for_words(slot_idx, unique_variants.len(), &interrupt) {
            Ok(found) => found,
            Err(ScreenWaitError::Interrupted(reason)) => {
                return Ok((
                    "refused".to_string(),
                    hints,
                    Some(StopReason::from(reason)),
                    0,
                ));
            }
            Err(ScreenWaitError::BuildFailed(_)) => {
                return Ok(("refused".to_string(), hints, None, 0));
            }
        };
    if screen.refusal().is_some() {
        return Ok(("refused".to_string(), hints, None, 0));
    }

    let words: Vec<Word> = unique_variants
        .iter()
        .enumerate()
        .map(|(index, wf)| Word {
            index,
            wordform: wf.clone(),
            count: 1,
        })
        .collect();

    let snapshot = snapshot.filter(|s| s.has_roots() || !s.entries().is_empty());
    let supplied = if snapshot.is_some_and(|s| s.has_roots()) {
        match screen.universe() {
            Some(universe) => match session.overlay.supplied_overlay_of(
                slot_idx,
                screen.grammar(),
                universe,
                snapshot,
                || {
                    screen
                        .ensure_analyzer(&interrupt)
                        .map(Arc::as_ref)
                        .map_err(|e| match e {
                            crate::screen::EnsureAnalyzerError::Interrupted => {
                                crate::screen::CompileSuppliedErr::Transient
                            }
                            crate::screen::EnsureAnalyzerError::Refused(_) => {
                                crate::screen::CompileSuppliedErr::Fallback
                            }
                        })
                },
                &interrupt,
            ) {
                Ok(s) => s,
                Err(crate::screen::CompileSuppliedErr::Transient) => {
                    let reason = interrupt
                        .why()
                        .unwrap_or(pg_cascade::InterruptReason::Cancelled);
                    return Ok((
                        "refused".to_string(),
                        hints,
                        Some(StopReason::from(reason)),
                        0,
                    ));
                }
                Err(crate::screen::CompileSuppliedErr::Fallback) => SuppliedOverlay::Fallback,
            },
            None => SuppliedOverlay::Fallback,
        }
    } else {
        SuppliedOverlay::None
    };

    let mut added_stems =
        matches!(supplied, SuppliedOverlay::Fallback) || supplied.has_nh_witness();
    let owned_entries;
    let supplied_entries: &[pg_foma::cascade_intersect::query::SuppliedQueryEntry] = match &supplied
    {
        SuppliedOverlay::Ready(top) => top.query_entries(),
        SuppliedOverlay::None | SuppliedOverlay::Fallback => match snapshot {
            Some(snap) => match crate::screen::build_query_entries(screen.grammar(), snap) {
                Some(entries) => {
                    owned_entries = entries;
                    &owned_entries
                }
                None => {
                    added_stems = true;
                    &[]
                }
            },
            None => &[],
        },
    };

    let lexicon_revision = snapshot
        .map(|s| s.revision().clone())
        .unwrap_or_else(pg_lexicon::Revision::initial);
    let mut stop_reason = None;
    let stop = |steps: u64| {
        stop_reason = bounds.stop_now(usize::try_from(steps).unwrap_or(usize::MAX));
        stop_reason.is_some()
    };
    let mut screened_rows = Vec::with_capacity(words.len());
    let run = match screen.run_over_cached(
        &words,
        specs,
        added_stems,
        &supplied,
        supplied_entries,
        1,
        bounds.mem_bytes().map(|bytes| bytes as u64),
        (&lexicon_revision, session.overlay.query_cache_of(slot_idx)),
        &interrupt,
        stop,
        |row| {
            screened_rows.push(row);
            Ok(())
        },
    ) {
        Ok(run) => run,
        Err(_message) => return Ok(("refused".to_string(), hints, stop_reason, 0)),
    };

    let screen_steps = run
        .stats
        .map(|s| usize::try_from(s.steps).unwrap_or(usize::MAX))
        .unwrap_or(0);
    if stop_reason.is_none() && run.stopped {
        stop_reason = interrupt
            .why()
            .map(StopReason::from)
            .or_else(|| bounds.stop_now(screen_steps));
    }

    let mut refused_queries = HashSet::new();
    if let Some(qobj) = run.queries.as_ref().and_then(Value::as_object) {
        for (qname, qval) in qobj {
            if qval.get("status").and_then(Value::as_str) == Some("refused") {
                refused_queries.insert(qname.clone());
            }
        }
    }

    for row in &screened_rows {
        for spec in specs {
            let hint = if added_stems || refused_queries.contains(&spec.name) {
                ScreenHint::Undecided
            } else if row.outcome == Verdict::No {
                ScreenHint::No
            } else if row.uses.iter().any(|u| u == &spec.name) {
                ScreenHint::Maybe
            } else if row
                .query_reasons
                .as_ref()
                .is_some_and(|r| r.0.iter().any(|(n, _)| n == &spec.name))
            {
                ScreenHint::Undecided
            } else {
                ScreenHint::No
            };
            hints.insert((row.wordform.clone(), spec.name.clone()), hint);
        }
    }

    Ok(("built".to_string(), hints, stop_reason, screen_steps))
}

fn best_hint_across_variants(
    variants: &[String],
    qname: &str,
    screen_status: &str,
    hints: &HashMap<(String, String), ScreenHint>,
) -> ScreenHint {
    if screen_status != "built" {
        return ScreenHint::Undecided;
    }
    let mut best = ScreenHint::No;
    for variant in variants {
        let h = hints
            .get(&(variant.clone(), qname.to_string()))
            .copied()
            .unwrap_or(ScreenHint::Undecided);
        match (best, h) {
            #[cfg(not(target_arch = "wasm32"))]
            (_, ScreenHint::Maybe) => return ScreenHint::Maybe,
            (ScreenHint::No, ScreenHint::Undecided) => best = ScreenHint::Undecided,
            _ => {}
        }
    }
    best
}

struct ParseCtx<'a> {
    session: &'a Session,
    slot_idx: usize,
    view: &'a crate::session::ParseView,
    parse_opts: &'a ParseOptions,
    cacheable_session: bool,
    bounds: &'a Bounds,
    local_cache: HashMap<String, Arc<WordVerdict>>,
    work_used: usize,
}

impl ParseCtx<'_> {
    fn parse_or_cached(&mut self, nfd: &str) -> (Arc<WordVerdict>, bool) {
        if let Some(hit) = self.local_cache.get(nfd) {
            return (Arc::clone(hit), false);
        }
        if self.cacheable_session {
            if let Some(hit) =
                self.session
                    .cached_verdict_of(self.slot_idx, &self.view.revision, nfd)
            {
                self.local_cache.insert(nfd.to_string(), Arc::clone(&hit));
                return (hit, false);
            }
        }
        let budget = self
            .view
            .morpher
            .bounded_word_budget(&self.bounds.run_bounds());
        let run = pg_parse::ParseRun::default().budget(&budget);
        #[cfg(test)]
        self.session.overlay.record_parse_run();
        let (outcome, _) = self.view.morpher.parse_word_run(nfd, self.parse_opts, &run);
        self.work_used = self.work_used.saturating_add(outcome.work_steps);
        let cancelled = budget.cancelled();
        let verdict = Arc::new(Session::verdict_from_outcome(
            outcome,
            cancelled,
            self.view.revision.clone(),
        ));
        if self.cacheable_session && !verdict.stopped() && unicode_normalization::is_nfd(nfd) {
            self.session
                .cache_verdict_of(self.slot_idx, nfd, Arc::clone(&verdict));
        }
        if !cancelled {
            self.local_cache
                .insert(nfd.to_string(), Arc::clone(&verdict));
        }
        (verdict, cancelled)
    }
}

fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &FindRequest,
    bounds: &Bounds,
) -> Result<FindAnswer, ErrorBody> {
    let language = held_language_of(session, slot_idx, request.language.as_deref());
    let seg_spans = match &request.spans {
        Some(spans) => Some(spans.clone()),
        None if session.is_multi_grammar() => {
            if request.text.is_empty() {
                Some(Vec::new())
            } else {
                let total = Utf16Index::new(&request.text).len() as u64;
                Some(vec![SpanRequest {
                    start: 0,
                    end: total,
                    lang: language.clone(),
                }])
            }
        }
        None => None,
    };
    let seg_req = SegmentRequest {
        mode: SegmentMode::Words,
        lang: None,
        chars: None,
        text: Some(request.text.clone()),
        spans: seg_spans,
        offset_map: None,
        hyphens: request.hyphens,
        sentences: Some(true),
    };
    let seg = segment::run(session, &seg_req, bounds)?;
    if let Some(stop_reason) = seg.stop_reason {
        return Ok(FindAnswer {
            rows: Vec::new(),
            counts: FindCounts::default(),
            truncated: false,
            screen_status: None,
            stop_reason: Some(stop_reason),
        });
    }
    let words = seg.words.unwrap_or_default();
    if words.is_empty() {
        return Ok(FindAnswer {
            rows: Vec::new(),
            counts: FindCounts::default(),
            truncated: false,
            screen_status: Some("not_needed".to_string()),
            stop_reason: None,
        });
    }

    let policy_snap = bounds.text_policy_of(slot_idx);
    let eval = effective_case_eval(
        session,
        policy_snap,
        request.case_policy,
        language.as_deref(),
    );
    let ctx = request.context.unwrap_or_default();
    let span_indices = word_span_indices(&request.text, request.spans.as_deref(), &words);

    let grammar = session.grammar_of(slot_idx);
    #[cfg(not(target_arch = "wasm32"))]
    let snapshot = session.overlay.lexicon_entries_snapshot_of(slot_idx);
    #[cfg(target_arch = "wasm32")]
    let snapshot = session.overlay.lexicon_snapshot_of(slot_idx);
    let mut compiled = Vec::with_capacity(request.queries.len());
    #[cfg(not(target_arch = "wasm32"))]
    let mut screen_specs = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    let supplied_query_entries = match snapshot.as_deref() {
        Some(snap) => crate::screen::build_query_entries(grammar, snap),
        None => Some(Vec::new()),
    };

    for q in &request.queries {
        if let Some(wf) = &q.wordform {
            let target_nfd = prepare_wordform_nfd(policy_snap, wf);
            let target_lower_nfd: String = lowercase_for_locale(&target_nfd, eval.locale)
                .nfd()
                .collect();
            compiled.push(CompiledQuery::Wordform {
                name: q.name.clone(),
                target_nfd,
                target_lower_nfd,
            });
        } else if let Some(objects) = &q.objects {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let matcher = match &supplied_query_entries {
                    Some(entries) => {
                        let spec = build_query_spec(&q.name, objects);
                        let resolved = pg_foma::cascade_intersect::query::resolve_with_supplied(
                            grammar,
                            &[],
                            &spec,
                            entries,
                        );
                        let m = matcher_from_resolved(
                            grammar,
                            &spec,
                            objects,
                            &resolved,
                            snapshot.as_deref(),
                        );
                        screen_specs.push(spec);
                        m
                    }
                    None => {
                        resolve_matcher_exact(grammar, objects, snapshot.as_deref(), false, false)
                    }
                };
                compiled.push(CompiledQuery::Grammar {
                    name: q.name.clone(),
                    matcher,
                });
            }
            #[cfg(target_arch = "wasm32")]
            {
                let matcher =
                    resolve_matcher_exact(grammar, objects, snapshot.as_deref(), false, false);
                compiled.push(CompiledQuery::Grammar {
                    name: q.name.clone(),
                    matcher,
                });
            }
        }
    }

    let word_variants: Vec<Vec<String>> = words
        .iter()
        .map(|w| {
            let raw_nfd: String = w.text.nfd().collect();
            let pw = prepare_policy_word(policy_snap, &w.text, &raw_nfd);
            word_variants_for(&pw.nfd, eval)
        })
        .collect();

    let mut unique_seen = HashSet::new();
    let mut unique_variants = Vec::new();
    for variants in &word_variants {
        for v in variants {
            if unique_seen.insert(v.clone()) {
                unique_variants.push(v.clone());
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    let (screen_status, screen_hints, screen_stop, work_used) = run_native_screen_hints(
        session,
        slot_idx,
        snapshot.as_deref(),
        &screen_specs,
        &unique_variants,
        bounds,
    )?;
    #[cfg(target_arch = "wasm32")]
    let (screen_status, screen_hints, screen_stop, work_used): ScreenHintsResult = (
        if compiled
            .iter()
            .any(|q| matches!(q, CompiledQuery::Grammar { .. }))
        {
            "disabled".to_string()
        } else {
            "not_needed".to_string()
        },
        HashMap::new(),
        None,
        0,
    );

    let view = session.parse_view_of(slot_idx);
    let parse_opts = session.parse_options_of(slot_idx);
    let cacheable_session = *parse_opts == ParseOptions::default() && !session.guess_of(slot_idx);
    let mut parse_ctx = ParseCtx {
        session,
        slot_idx,
        view: &view,
        parse_opts,
        cacheable_session,
        bounds,
        local_cache: HashMap::new(),
        work_used,
    };
    let mut per_wf_counts: HashMap<(usize, String), usize> = HashMap::new();
    let mut rows = Vec::new();
    let mut counts = FindCounts::default();
    let mut truncated = false;
    let mut stop_reason = screen_stop;
    if stop_reason.is_some() {
        return Ok(FindAnswer {
            rows,
            counts,
            truncated,
            screen_status: Some(screen_status),
            stop_reason,
        });
    }

    'outer: for (occ_idx, word) in words.iter().enumerate() {
        let variants = &word_variants[occ_idx];
        let occ_nfd = &variants[0];
        let occ_lower_nfd: String = lowercase_for_locale(occ_nfd, eval.locale).nfd().collect();
        let wf_key = match eval.policy {
            CasePolicy::Exact => occ_nfd,
            CasePolicy::WrittenThenLower => &occ_lower_nfd,
        };
        for (q_idx, query) in compiled.iter().enumerate() {
            if request.max_per_wordform.is_some_and(|cap| {
                per_wf_counts
                    .get(&(q_idx, wf_key.clone()))
                    .copied()
                    .unwrap_or(0)
                    >= cap
            }) {
                continue;
            }
            if let Some(reason) = bounds.stop_now(parse_ctx.work_used) {
                stop_reason = Some(reason);
                break 'outer;
            }

            let emitted: Option<(FindOutcome, Option<String>)> = match query {
                CompiledQuery::Wordform {
                    target_nfd,
                    target_lower_nfd,
                    ..
                } => {
                    let matched = match eval.policy {
                        CasePolicy::Exact => occ_nfd == target_nfd,
                        CasePolicy::WrittenThenLower => {
                            occ_nfd == target_nfd || occ_lower_nfd == *target_lower_nfd
                        }
                    };
                    if !matched {
                        None
                    } else if !request.confirm {
                        Some((FindOutcome::Confirmed, None))
                    } else {
                        let mut outcome = FindOutcome::Confirmed;
                        let mut sig = None;
                        for v in variants {
                            let (verdict, cancelled) = parse_ctx.parse_or_cached(v);
                            if cancelled {
                                stop_reason = Some(StopReason::Cancelled);
                                break;
                            }
                            if verdict.stopped() {
                                outcome = FindOutcome::Undecided;
                                sig = None;
                            } else if !verdict.analyses.is_empty() {
                                outcome = FindOutcome::Confirmed;
                                sig = Some(pg_parse::result_signature(&verdict.analyses));
                                break;
                            }
                        }
                        if stop_reason == Some(StopReason::Cancelled) {
                            break 'outer;
                        }
                        Some((outcome, sig))
                    }
                }
                CompiledQuery::Grammar { name, matcher } => {
                    let hint =
                        best_hint_across_variants(variants, name, &screen_status, &screen_hints);
                    if hint == ScreenHint::No {
                        None
                    } else if !request.confirm {
                        let out = match hint {
                            #[cfg(not(target_arch = "wasm32"))]
                            ScreenHint::Maybe => FindOutcome::Maybe,
                            ScreenHint::Undecided => FindOutcome::Undecided,
                            ScreenHint::No => unreachable!(),
                        };
                        Some((out, None))
                    } else if matcher.refused {
                        Some((FindOutcome::Undecided, None))
                    } else {
                        let mut decided: Option<(FindOutcome, Option<String>)> = None;
                        let mut saw_stopped = false;
                        for v in variants {
                            let (verdict, cancelled) = parse_ctx.parse_or_cached(v);
                            if cancelled {
                                stop_reason = Some(StopReason::Cancelled);
                                break 'outer;
                            }
                            if verdict.stopped() {
                                saw_stopped = true;
                                continue;
                            }
                            match matcher.match_verdict(&verdict) {
                                AnalysisMatch::Confirmed(indices) => {
                                    let matching: Vec<(String, String)> = indices
                                        .iter()
                                        .map(|&i| verdict.analyses[i].clone())
                                        .collect();
                                    decided = Some((
                                        FindOutcome::Confirmed,
                                        Some(pg_parse::result_signature(&matching)),
                                    ));
                                    break;
                                }
                                AnalysisMatch::Maybe => {
                                    let sig = (!verdict.analyses.is_empty())
                                        .then(|| pg_parse::result_signature(&verdict.analyses));
                                    decided = Some((FindOutcome::Maybe, sig));
                                }
                                AnalysisMatch::No => {}
                            }
                        }
                        if stop_reason == Some(StopReason::Cancelled) {
                            break 'outer;
                        }
                        match decided {
                            Some(hit) => Some(hit),
                            None if saw_stopped => Some((FindOutcome::Undecided, None)),
                            None => None,
                        }
                    }
                }
            };

            if let Some((outcome, signature)) = emitted {
                if request.limit.is_some_and(|max| rows.len() >= max) {
                    truncated = true;
                    break 'outer;
                }
                *per_wf_counts.entry((q_idx, wf_key.clone())).or_default() += 1;
                match outcome {
                    FindOutcome::Confirmed => counts.confirmed += 1,
                    FindOutcome::Maybe => counts.maybe += 1,
                    FindOutcome::Undecided => counts.undecided += 1,
                }
                let (left, right) = context_windows(&words, &span_indices, occ_idx, ctx);
                rows.push(FindRow {
                    kind: "find-row",
                    query: query.name().to_string(),
                    wordform: word.text.clone(),
                    range: FindRange {
                        start: word.start,
                        end: word.end,
                    },
                    sentence: word.sentence.unwrap_or(0),
                    left,
                    right,
                    outcome,
                    signature,
                });
            }
        }
    }

    Ok(FindAnswer {
        rows,
        counts,
        truncated,
        screen_status: Some(screen_status),
        stop_reason,
    })
}
