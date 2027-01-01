//! `screen`: the FST-only yes/no/undecided answer for a list of wordforms, with optional named queries. The outcome
//! rules live in [`crate::screen`]; this file holds the wire shape and, for a request with a `casePolicy`, prepares each
//! word as `check` does. Wire shape: `docs/formats/serve-protocol.md`, "Op `screen`".

use std::collections::HashSet;

use pg_analyzer::CasePolicy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use super::check::check_non_word_policy;
use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::screen::{
    CasedWord, ScreenRow, ScreenRun, ScreenSession, StageStatus, Verdict, Word, QUERIES_SCHEMA,
    QUERIES_VERSION,
};
use crate::session::{Session, SpellingSource};
use crate::verdict::{effective_case_eval, prepare_policy_word, remap_script_evidence, Verdicts};
use crate::{Source, StopReason};

const VERSION: u32 = 2;

impl ServiceOp for ScreenRequest {
    const NAME: &'static str = "screen";
    const PANIC_MESSAGE: &'static str = "screen panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] =
        &["words", "queries", "language", "grammarId", "casePolicy"];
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
    /// Screen as `check` under this policy reads a word: the session's text policy (normalization, equivalences, non-word rules) and, for `written-then-lower`, the lowercase form too when it differs, keeping the word if either form is kept; without queries the lowercase form is skipped when the written one is already `yes`. Absent: the words are screened exactly as written and no text policy applies.
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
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
    /// How the template stage stands on a built screen: `built`, `none` (no suffix-only template stratum), `none (vacuous)` (such strata exist but allow every rule sequence the plain screen does, so no stage is built), `none (short templates)` (no template has three or more slots, so the stage would cost more start-up than it saves), `none (fewer than 800 words)` (the request is too short to repay the stage's build), `building` (the plain screen answers while the second screen builds), `failed (...)` (that build broke off for the reason named and is not tried again), or the code that refused it. In every case but `built` the plain screen answers alone.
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
    /// Words the text policy calls non-words; only with a `casePolicy`, and absent when there are none.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ignored: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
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
                ignored: 0,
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
        "outcomes": ["yes", "no", "undecided", "ignored"],
        "queryAnswers": ["maybe", "no", "undecided", "ignored"],
        "rowFields": ["type", "index", "wordform", "outcome", "reason", "uses", "affected", "queryReasons", "unsegmentableAt", "form", "ruleId"],
        "casePolicies": ["written-then-lower", "exact"],
        "forms": ["written", "lowercase"],
        "queriesDocument": {"schema": QUERIES_SCHEMA, "schemaVersion": QUERIES_VERSION},
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
        "limits": {"words": MAX_WORDS},
        "session": "the cascade is built once per session, in the background, from the first screen request; the first request of 800 words or more also starts a second screen with the template stage, for a grammar the stage helps: the plain screen answers until it is ready, and build.templateStage says which one answered and why; a request cancelled or out of time while the first screen builds answers build.status stopped and the build goes on for the next request",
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
    let interrupt = bounds.interrupt();
    let found = session.screen_for_words(slot_idx, request.words.len(), &interrupt);
    let (screen, stage) = match found {
        Ok(found) => found,
        Err(crate::screen::ScreenWaitError::Interrupted(reason)) => {
            return Ok(ScreenAnswer::stopped(StopReason::from(reason)))
        }
        Err(crate::screen::ScreenWaitError::BuildFailed(why)) => {
            return Err(ErrorBody::new(ErrorCode::Internal, why))
        }
    };
    let mut rows = Vec::with_capacity(request.words.len());
    let mut stop_reason = None;
    let stop = |steps: u64| {
        stop_reason = bounds.stop_now(usize::try_from(steps).unwrap_or(usize::MAX));
        stop_reason.is_some()
    };
    // Capture the lexicon snapshot ONCE per request to avoid revision races.
    let snapshot = session.overlay.lexicon_entries_snapshot_of(slot_idx);
    let supplied = if snapshot.as_deref().is_some_and(|s| s.has_roots()) {
        match screen.universe() {
            Some(universe) => match session.overlay.supplied_overlay_of(
                slot_idx,
                screen.grammar(),
                universe,
                snapshot.as_deref(),
                || {
                    screen
                        .ensure_analyzer(&interrupt)
                        .map(std::sync::Arc::as_ref)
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
                    return Ok(ScreenAnswer::stopped(StopReason::from(reason)));
                }
                Err(crate::screen::CompileSuppliedErr::Fallback) => {
                    crate::screen::SuppliedOverlay::Fallback
                }
            },
            None => crate::screen::SuppliedOverlay::Fallback,
        }
    } else {
        crate::screen::SuppliedOverlay::None
    };
    let mut added_stems = matches!(supplied, crate::screen::SuppliedOverlay::Fallback)
        || (!specs.is_empty() && supplied.has_nh_witness());
    let owned_entries;
    let supplied_entries: &[pg_foma::cascade_intersect::query::SuppliedQueryEntry] = match &supplied
    {
        crate::screen::SuppliedOverlay::Ready(top) => top.query_entries(),
        crate::screen::SuppliedOverlay::None | crate::screen::SuppliedOverlay::Fallback => {
            match snapshot.as_deref() {
                Some(snap) if !specs.is_empty() => {
                    match crate::screen::build_query_entries(screen.grammar(), snap) {
                        Some(entries) => {
                            owned_entries = entries;
                            &owned_entries
                        }
                        None => {
                            added_stems = true;
                            &[]
                        }
                    }
                }
                _ => &[],
            }
        }
    };
    let run = match request.case_policy {
        None => {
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
            screen.run_over(
                &words,
                &specs,
                added_stems,
                &supplied,
                supplied_entries,
                1,
                bounds.mem_bytes().map(|bytes| bytes as u64),
                &interrupt,
                stop,
                |row| {
                    rows.push(row);
                    Ok(())
                },
            )
        }
        Some(policy) => run_as_check(
            session,
            slot_idx,
            request,
            policy,
            added_stems,
            &supplied,
            supplied_entries,
            bounds,
            screen,
            &specs,
            stop,
            &mut rows,
        ),
    }
    .map_err(|message| ErrorBody::new(ErrorCode::Internal, message))?;
    let ignored = rows
        .iter()
        .filter(|r| r.outcome == Verdict::Ignored)
        .count() as u64;
    let build = match screen.refusal() {
        None => ScreenBuild {
            status: "built",
            reason: None,
            detail: None,
            template_stage: (stage != StageStatus::Off).then(|| stage.code().into()),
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
            ignored,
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

/// The tag whose casing rules apply: the one a `check` of this grammar's words would name.
fn held_language(session: &Session, slot_idx: usize, request: &ScreenRequest) -> Option<String> {
    if let Some(tag) = &request.language {
        return session.spelling_source(tag).map(|(own, _)| own.to_string());
    }
    if session.is_multi_grammar() {
        return session.grammars[slot_idx].bound_languages.first().cloned();
    }
    session.check_language().map(str::to_string)
}

/// Screens each word as `check` would read it under `policy`: the text policy's preparation and non-word rules, then the case variants.
#[allow(clippy::too_many_arguments)]
fn run_as_check(
    session: &Session,
    slot_idx: usize,
    request: &ScreenRequest,
    policy: CasePolicy,
    added_stems: bool,
    supplied: &crate::screen::SuppliedOverlay,
    supplied_entries: &[pg_foma::cascade_intersect::query::SuppliedQueryEntry],
    bounds: &Bounds,
    screen: &ScreenSession,
    specs: &[pg_foma::cascade_intersect::query::QuerySpec],
    stop: impl FnMut(u64) -> bool,
    rows: &mut Vec<ScreenRow>,
) -> Result<ScreenRun, String> {
    let policy_snap = bounds.text_policy_of(slot_idx);
    let language = held_language(session, slot_idx, request);
    let eval = effective_case_eval(session, policy_snap, Some(policy), language.as_deref());
    let held = [(language.clone(), SpellingSource::Grammar(slot_idx))];
    let verdicts = Verdicts::new(session, bounds);
    let nfds: Vec<String> = request.words.iter().map(|w| w.nfd().collect()).collect();
    let prepared: Vec<_> = request
        .words
        .iter()
        .zip(&nfds)
        .map(|(sent, nfd)| prepare_policy_word(policy_snap, sent, nfd))
        .collect();
    let mut ignored = Vec::new();
    let mut words = Vec::with_capacity(prepared.len());
    for (index, pw) in prepared.iter().enumerate() {
        let non_word = policy_snap
            .effective
            .non_word_rules
            .any_enabled()
            .then(|| {
                check_non_word_policy(
                    Some(policy),
                    &verdicts,
                    &mut HashSet::new(),
                    &held,
                    policy_snap,
                    &request.words[index],
                    &nfds[index],
                    pw,
                )
            })
            .flatten()
            .filter(|answer| answer.source == Some(Source::Policy));
        match non_word {
            Some(answer) => ignored.push(ScreenRow {
                kind: "screen-row",
                index,
                wordform: request.words[index].clone(),
                outcome: Verdict::Ignored,
                reason: None,
                unsegmentable_at: None,
                uses: Vec::new(),
                affected: (!specs.is_empty()).then_some("ignored"),
                query_reasons: None,
                form: None,
                rule_id: answer.rule_id,
            }),
            None => words.push(CasedWord {
                word: Word {
                    index,
                    wordform: pw.sent.to_string(),
                    count: 1,
                },
                nfd: pw.nfd.to_string(),
            }),
        }
    }
    let mut ignored = ignored.into_iter().peekable();
    let run = screen.run_cased(
        &words,
        eval,
        specs,
        added_stems,
        supplied,
        supplied_entries,
        bounds.mem_bytes().map(|bytes| bytes as u64),
        &bounds.interrupt(),
        stop,
        |mut row| {
            while let Some(skipped) = ignored.next_if(|skipped| skipped.index < row.index) {
                rows.push(skipped);
            }
            let pw = &prepared[row.index];
            row.wordform.clone_from(&request.words[row.index]);
            remap_script_evidence(pw, &mut row.unsegmentable_at, &mut None, &mut [], &mut []);
            rows.push(row);
            Ok(())
        },
    )?;
    // A stopped run keeps a prefix: a non-word after the first word not screened is left out with it.
    let end = match run.stopped {
        true => words
            .get(
                rows.iter()
                    .filter(|r| r.outcome != Verdict::Ignored)
                    .count(),
            )
            .map_or(request.words.len(), |unanswered| unanswered.word.index),
        false => request.words.len(),
    };
    rows.extend(std::iter::from_fn(|| {
        ignored.next_if(|skipped| skipped.index < end)
    }));
    Ok(run)
}

#[cfg(test)]
#[path = "screen_stage_tests.rs"]
mod stage_tests;

#[cfg(test)]
#[path = "screen_case_tests.rs"]
mod case_tests;

#[cfg(test)]
#[path = "screen_precompiled_tests.rs"]
mod precompiled_tests;
