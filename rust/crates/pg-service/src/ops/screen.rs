//! `screen`: the FST-only yes/no/undecided answer for a list of wordforms, with optional named queries. The outcome
//! rules live in [`crate::screen`]; this file holds the wire shape. Wire shape: `docs/formats/serve-protocol.md`, "Op `screen`".

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::screen::{ScreenRow, StageStatus, Verdict, Word, QUERIES_SCHEMA, QUERIES_VERSION};
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 2;

impl ServiceOp for ScreenRequest {
    const NAME: &'static str = "screen";
    const PANIC_MESSAGE: &'static str = "screen panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &["words", "queries", "language", "grammarId"];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "too_many_words", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Screen(body)))
    }
}

/// Wordforms one request may carry; a longer list is several requests, which cost nothing extra on a resident session.
pub const MAX_WORDS: usize = 100_000;

/// One query: a name and the grammar objects whose use it asks about.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScreenQuery {
    /// Unique among the request's queries; the key of the answer's `queries` and of each row's.
    pub name: String,
    /// The objects the word is asked to use: at least one.
    pub objects: Vec<ScreenQueryObject>,
}

/// One grammar object of a query, as `docs/formats/screen.md` lists the kinds.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScreenQueryObject {
    pub kind: String,
    /// The object's id; required for the kinds that name one.
    #[serde(default)]
    pub id: Option<String>,
    /// The word may leave the object out and still be `maybe`.
    #[serde(default)]
    pub may_be_absent: Option<bool>,
}

/// A `screen` request: the wordforms, and queries to answer beside each one's outcome.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScreenRequest {
    /// The wordforms, in the order the rows come back; at most 100,000, none blank.
    pub words: Vec<String>,
    /// Named queries, at most one answer cell per word each; absent means the plain screen.
    #[serde(default)]
    pub queries: Option<Vec<ScreenQuery>>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl ScreenRequest {
    fn specs(&self) -> Result<Vec<pg_foma::cascade_intersect::query::QuerySpec>, String> {
        let Some(queries) = &self.queries else {
            return Ok(Vec::new());
        };
        let list: Vec<Value> = queries
            .iter()
            .map(|query| {
                let objects: Vec<Value> = query
                    .objects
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
                json!({"name": query.name, "objects": objects})
            })
            .collect();
        let document = json!({
            "schema": QUERIES_SCHEMA,
            "schemaVersion": QUERIES_VERSION,
            "queries": list,
        });
        crate::screen::parse_queries_value(&document, "queries")
    }
}

impl OpRequest for ScreenRequest {
    fn validate(&self) -> Result<(), String> {
        if self.words.is_empty() {
            return Err("\"words\" must hold at least one wordform".to_string());
        }
        if let Some(position) = self.words.iter().position(|w| w.trim().is_empty()) {
            return Err(format!("\"words\"[{position}]: the wordform is empty"));
        }
        self.specs().map(|_| ())
    }
}

/// How the cascade the screen reads was built.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScreenBuild {
    /// `built`; `refused` (the cascade was not built, or the screen refused its layer tables), in which case every word is `undecided` with `reason`; or `stopped` (the request was cancelled or ran out of time while the cascade built), in which case `reason` is the stop reason and no row is returned; the build goes on in the background, so a later request finds it done.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// How the template stage stands on a built screen: `built`, `none` (no suffix-only template stratum), `none (vacuous)` (such strata exist but allow every rule sequence the plain screen does, so no stage is built), `none (short templates)` (no template has three or more slots, so the stage would cost more start-up than it saves), or the code that refused it, in which case the plain screen answers alone.
    #[serde(skip_serializing_if = "Option::is_none", rename = "templateStage")]
    pub template_stage: Option<Box<str>>,
}

/// Rows per outcome.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScreenCounts {
    pub yes: u64,
    pub no: u64,
    pub undecided: u64,
}

/// What the screen did for this request.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScreenCounters {
    pub table_bytes: u64,
    pub preimages: u64,
    pub cycle_skips: u64,
    pub peak_states: u64,
    pub steps: u64,
}

/// The answer to `screen`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScreenAnswer {
    pub build: ScreenBuild,
    pub counts: ScreenCounts,
    /// One row per word, in request order.
    pub rows: Vec<ScreenRow>,
    /// Absent when the build was refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen: Option<ScreenCounters>,
    /// One entry per query, keyed by name: its status, counts and reasons (`docs/formats/screen.md`, "queries").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queries: Option<Value>,
    /// How many queries were refused whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queries_refused: Option<u64>,
    /// True when a refused query or build leaves nothing screened out: the whole corpus has to be parsed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whole_corpus: Option<bool>,
    /// Why the run ended before the last word: `rows` holds the words answered so far and the rest were not screened. Absent when every word was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

impl ScreenAnswer {
    /// The answer of a request stopped while the cascade built: no word was screened, so no row says `no`.
    fn stopped(reason: StopReason) -> Self {
        ScreenAnswer {
            build: ScreenBuild {
                status: "stopped",
                reason: Some(reason.code().to_string()),
                detail: None,
                template_stage: None,
            },
            counts: ScreenCounts {
                yes: 0,
                no: 0,
                undecided: 0,
            },
            rows: Vec::new(),
            screen: None,
            queries: None,
            queries_refused: None,
            whole_corpus: None,
            stop_reason: Some(reason),
        }
    }
}

/// The `interfaces.serveOps.screen` capability object; derived from the same constants the handler uses.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": ScreenRequest::REQUEST_FIELDS,
        "errors": ScreenRequest::ERROR_CODES,
        "outcomes": ["yes", "no", "undecided"],
        "queryAnswers": ["maybe", "no", "undecided"],
        "rowFields": ["type", "index", "wordform", "outcome", "reason", "uses", "affected", "queryReasons", "unsegmentableAt"],
        "queriesDocument": {"schema": QUERIES_SCHEMA, "schemaVersion": QUERIES_VERSION},
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
        "limits": {"words": MAX_WORDS},
        "session": "the cascade is built once per session, in the background, from the first screen request; a request cancelled or out of time while it builds answers build.status stopped and the build goes on for the next request",
    })
}

/// Answers one `screen` request.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &ScreenRequest,
    bounds: &Bounds,
) -> Result<ScreenAnswer, ErrorBody> {
    if request.words.len() > MAX_WORDS {
        return Err(ErrorBody::new(
            ErrorCode::TooManyWords,
            format!(
                "{} words exceed the limit of {MAX_WORDS}",
                request.words.len()
            ),
        )
        .with_field("words", request.words.len())
        .with_field("maxWords", MAX_WORDS));
    }
    let specs = request
        .specs()
        .map_err(|message| ErrorBody::new(ErrorCode::BadRequest, message))?;
    let words: Vec<Word> = request
        .words
        .iter()
        .enumerate()
        .map(|(index, wordform)| Word {
            index,
            wordform: wordform.clone(),
            count: 1,
        })
        .collect();
    let screen = match session.screen_of(slot_idx, &bounds.interrupt()) {
        Ok(screen) => screen,
        Err(crate::screen::ScreenWaitError::Interrupted(reason)) => {
            return Ok(ScreenAnswer::stopped(StopReason::from(reason)))
        }
        Err(crate::screen::ScreenWaitError::BuildFailed(why)) => {
            return Err(ErrorBody::new(ErrorCode::Internal, why))
        }
    };
    let mut rows = Vec::with_capacity(words.len());
    let mut stop_reason = None;
    let run = screen
        .run(
            &words,
            &specs,
            1,
            bounds.mem_bytes().map(|bytes| bytes as u64),
            |steps| {
                stop_reason = bounds.stop_now(usize::try_from(steps).unwrap_or(usize::MAX));
                stop_reason.is_some()
            },
            |row| {
                rows.push(row);
                Ok(())
            },
        )
        .map_err(|message| ErrorBody::new(ErrorCode::Internal, message))?;
    let build = match screen.refusal() {
        None => ScreenBuild {
            status: "built",
            reason: None,
            detail: None,
            template_stage: (*screen.template_stage() != StageStatus::Off)
                .then(|| screen.template_stage().code().into()),
        },
        Some(refusal) => ScreenBuild {
            status: "refused",
            reason: Some(refusal.code.clone()),
            detail: Some(refusal.detail.clone()),
            template_stage: None,
        },
    };
    let has_queries = run.queries.is_some();
    Ok(ScreenAnswer {
        build,
        counts: ScreenCounts {
            yes: run.tally.rows[Verdict::Yes as usize],
            no: run.tally.rows[Verdict::No as usize],
            undecided: run.tally.rows[Verdict::Undecided as usize],
        },
        rows,
        screen: run.stats.map(|s| ScreenCounters {
            table_bytes: s.table_bytes,
            preimages: s.preimages,
            cycle_skips: s.cycle_skips,
            peak_states: s.peak_states as u64,
            steps: s.steps,
        }),
        queries: run.queries,
        queries_refused: has_queries.then_some(run.queries_refused as u64),
        whole_corpus: has_queries.then_some(run.whole_corpus),
        stop_reason,
    })
}
