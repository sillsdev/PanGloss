//! `queryWords`: resolves a `motif.query.v2` morph query over a batch of wordforms using
//! `MorphemeIndex` + `VerdictCache`, native `screen` (skipped on `wasm32` or when disabled),
//! and untraced `parse` confirmation.

pub(crate) mod prescreen;
pub(crate) mod resolve;

use std::collections::HashSet;
use std::sync::Arc;

use pg_analyzer::intake::{judge_case_policy, FormOutcome};
use pg_analyzer::{CaseForm, CasePolicy};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::non_word_rules::NonWordRuleId;
use crate::ops::check::check_non_word_policy;
use crate::ops::ServiceOp;
use crate::readings::project_structured_readings;
use crate::session::{Session, SpellingSource};
use crate::verdict::{effective_case_eval, prepare_policy_word, Verdicts, WordVerdict};
use crate::verdict_cache::CachedMorphMatch;
use crate::{Source, StopReason};

use self::prescreen::is_outside_script;
use self::resolve::{resolve_query, QueryStatus, ResolvedTargets};

const VERSION: u32 = 1;
/// Maximum wordforms one `queryWords` request may carry.
pub const MAX_WORDS: usize = 10_000;
const SCRIPT_OUTSIDE_REASON: &str = "script.outside";

impl ServiceOp for QueryWordsRequest {
    const NAME: &'static str = "queryWords";
    const PANIC_MESSAGE: &'static str = "queryWords panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "query",
        "words",
        "casePolicy",
        "scriptFilter",
        "includeAnalyses",
        "language",
        "grammarId",
    ];
    const ERROR_CODES: &'static [&'static str] = &[
        "bad_request",
        "too_many_words",
        "unsupported_query",
        "query_refused",
        "render_failed",
        "internal",
    ];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds)
            .map(|body| (slot, AnswerBody::QueryWords(Box::new(body))))
    }
}

/// A `queryWords` request: one `motif.query.v2` morph query and a caller-chunked list of wordforms.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct QueryWordsRequest {
    /// `motif.query.v2` object (`version: "motif.query.v2"`, `from: "wordforms"`, `where: <morph | or>`).
    pub query: Value,
    /// Wordforms in caller order (at most 10,000, none blank).
    pub words: Vec<String>,
    /// Case and text-policy mode; absent defaults to `"exact"` with no text policy.
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// When `true`, letterless tokens and words wholly outside the slot's script inventory return `ignored` (`reason: "script.outside"`); mixed-script and look-alike words are kept. Defaults to `true` when `casePolicy` is set, else `false`.
    #[serde(default)]
    pub script_filter: Option<bool>,
    /// When `true`, attaches projected untraced `ParseAnalysis[]` for `used` words.
    #[serde(default)]
    pub include_analyses: bool,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for QueryWordsRequest {
    fn validate(&self) -> Result<(), String> {
        if self.words.is_empty() {
            return Err("\"words\" must hold at least one wordform".to_string());
        }
        if let Some(pos) = self.words.iter().position(|w| w.trim().is_empty()) {
            return Err(format!("\"words\"[{pos}]: the wordform is empty"));
        }
        Ok(())
    }
}

/// Per-word verdict returned by `queryWords`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum QueryWordAnswer {
    Used,
    NotUsed,
    Undecided,
    Ignored,
}

/// Which stage settled a `queryWords` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum QueryRowSource {
    Index,
    Screen,
    Parse,
    Query,
}

/// One settled wordform row in request order.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QueryWordRow {
    pub index: usize,
    pub wordform: String,
    pub answer: QueryWordAnswer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<CaseForm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<QueryRowSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<NonWordRuleId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(schema_with = "analyses_opt_schema"))]
    pub analyses: Option<Vec<Value>>,
    /// Ascending indices into `analyses` of the readings that satisfy the query; only on a `used` row that carries `analyses`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched: Option<Vec<usize>>,
}

/// Row totals across settled rows.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QueryWordCounts {
    pub used: u64,
    pub not_used: u64,
    pub undecided: u64,
    pub ignored: u64,
}

/// Stage counters showing how many words were resolved by each layer.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QueryCacheStats {
    pub index_hits: u64,
    pub screened: u64,
    pub parsed: u64,
    pub prescreened: u64,
}

/// The answer to `queryWords`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct QueryWordsAnswer {
    pub inputs_stamp: String,
    pub query_status: QueryStatus,
    pub counts: QueryWordCounts,
    pub cache_stats: QueryCacheStats,
    pub rows: Vec<QueryWordRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.queryWords` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": crate::envelope::with_bounds(QueryWordsRequest::REQUEST_FIELDS),
        "answer": ["inputsStamp", "queryStatus", "counts", "cacheStats", "rows", "stopReason"],
        "errors": QueryWordsRequest::ERROR_CODES,
        "answers": ["used", "not-used", "undecided", "ignored"],
        "sources": ["index", "screen", "parse", "query"],
        "matchedReadings": true,
        "splitOfListedEntry": "an analyses reading that only splits a listed stem into parts names that entry, as parse does",
        "casePolicies": ["written-then-lower", "exact"],
        "forms": ["written", "lowercase"],
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
        "limits": {"words": MAX_WORDS},
    })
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

#[derive(Clone, Debug)]
struct WordVariant {
    form: CaseForm,
    nfd: String,
    state: VariantState,
}

#[derive(Clone, Debug)]
enum VariantState {
    Pending,
    Hit {
        verdict: Arc<WordVerdict>,
        source: QueryRowSource,
    },
    Miss {
        source: QueryRowSource,
    },
    Stopped {
        reason: &'static str,
    },
}

struct WorkItem {
    index: usize,
    wordform: String,
    variants: Vec<WordVariant>,
    settled: Option<QueryWordRow>,
}

fn stop_reason_label(verdict: &WordVerdict) -> &'static str {
    if verdict.cancelled {
        "parse.cancelled"
    } else if verdict.timed_out {
        "parse.deadline"
    } else if verdict.capture_capped || verdict.word_mem_capped {
        "parse.memory_limit"
    } else {
        "parse.work_limit"
    }
}

fn stop_reason_to_parse_label(reason: StopReason) -> &'static str {
    match reason {
        StopReason::Cancelled => "parse.cancelled",
        StopReason::Deadline => "parse.deadline",
        StopReason::WorkLimit => "parse.work_limit",
        StopReason::MemoryLimit => "parse.memory_limit",
        _ => "parse.work_limit",
    }
}

fn build_row_from_variants(
    item: &WorkItem,
    session: &Session,
    slot_idx: usize,
    targets: &ResolvedTargets,
    include_analyses: bool,
) -> Result<Option<QueryWordRow>, ErrorBody> {
    if let Some(row) = &item.settled {
        return Ok(Some(row.clone()));
    }
    for variant in &item.variants {
        if let VariantState::Hit { verdict, source } = &variant.state {
            let analyses = if include_analyses {
                let (projected, unavailable) = project_structured_readings(
                    &variant.nfd,
                    verdict.invalid_shape,
                    &verdict.structured,
                    session.grammar_of(slot_idx),
                    &pg_parse::morpher::options::ReadingReports::default(),
                    false,
                    false,
                );
                if !unavailable.is_empty() {
                    return Ok(Some(QueryWordRow {
                        index: item.index,
                        wordform: item.wordform.clone(),
                        answer: QueryWordAnswer::Undecided,
                        form: Some(variant.form),
                        source: Some(*source),
                        reason: Some("confirm.incomplete".to_string()),
                        rule_id: None,
                        analyses: None,
                        matched: None,
                    }));
                }
                let mut vals = Vec::with_capacity(projected.len());
                for reading in projected {
                    vals.push(
                        serde_json::to_value(reading)
                            .map_err(|e| ErrorBody::new(ErrorCode::RenderFailed, e.to_string()))?,
                    );
                }
                Some(vals)
            } else {
                None
            };
            let matched = analyses.is_some().then(|| {
                verdict
                    .structured
                    .iter()
                    .enumerate()
                    .filter(|(_, analysis)| targets.analysis_matches(analysis))
                    .map(|(index, _)| index)
                    .collect()
            });
            return Ok(Some(QueryWordRow {
                index: item.index,
                wordform: item.wordform.clone(),
                answer: QueryWordAnswer::Used,
                form: Some(variant.form),
                source: Some(*source),
                reason: None,
                rule_id: None,
                analyses,
                matched,
            }));
        }
    }
    if item
        .variants
        .iter()
        .any(|v| matches!(v.state, VariantState::Pending))
    {
        return Ok(None);
    }
    if let Some(reason) = item.variants.iter().find_map(|v| match v.state {
        VariantState::Stopped { reason } => Some(reason),
        _ => None,
    }) {
        return Ok(Some(QueryWordRow {
            index: item.index,
            wordform: item.wordform.clone(),
            answer: QueryWordAnswer::Undecided,
            form: None,
            source: Some(QueryRowSource::Parse),
            reason: Some(reason.to_string()),
            rule_id: None,
            analyses: None,
            matched: None,
        }));
    }
    let source = if item.variants.iter().any(|v| {
        matches!(
            v.state,
            VariantState::Miss {
                source: QueryRowSource::Parse
            }
        )
    }) {
        QueryRowSource::Parse
    } else if item.variants.iter().any(|v| {
        matches!(
            v.state,
            VariantState::Miss {
                source: QueryRowSource::Screen
            }
        )
    }) {
        QueryRowSource::Screen
    } else {
        QueryRowSource::Index
    };
    Ok(Some(QueryWordRow {
        index: item.index,
        wordform: item.wordform.clone(),
        answer: QueryWordAnswer::NotUsed,
        form: None,
        source: Some(source),
        reason: None,
        rule_id: None,
        analyses: None,
        matched: None,
    }))
}

fn tally_rows(rows: &[QueryWordRow]) -> QueryWordCounts {
    let mut counts = QueryWordCounts::default();
    for row in rows {
        match row.answer {
            QueryWordAnswer::Used => counts.used += 1,
            QueryWordAnswer::NotUsed => counts.not_used += 1,
            QueryWordAnswer::Undecided => counts.undecided += 1,
            QueryWordAnswer::Ignored => counts.ignored += 1,
        }
    }
    counts
}

fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &QueryWordsRequest,
    bounds: &Bounds,
) -> Result<QueryWordsAnswer, ErrorBody> {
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

    // Step 0: Capture one consistent (view, lexicon snapshot, policy snapshot, inputsStamp) snapshot.
    let view = session.parse_view_of(slot_idx);
    let policy_snap = bounds.text_policy_of(slot_idx);
    let lexicon_hashes: Vec<String> = (0..session.grammar_count())
        .map(|i| {
            if i == slot_idx {
                view.lexicon_hash.clone()
            } else {
                session.lexicon_content_hash_of(i)
            }
        })
        .collect();
    let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
    let policy_stamps = bounds.text_policy_stamps();
    let inputs_stamp = session.inputs_stamp_with_policies(
        bounds.marks(),
        bounds.lists(),
        &hash_refs,
        &policy_stamps,
    );
    let lexicon = session.lexicon_of(slot_idx).ok();
    let supplied_snapshot = lexicon.map(|lex| lex.snapshot());
    let supplied_entries = supplied_snapshot
        .as_ref()
        .map(|s| s.entries())
        .unwrap_or(&[]);
    let supplied_catalog = lexicon.map(|lex| lex.catalog());

    // Step 1: Validate and resolve query.
    let targets = resolve_query(
        &request.query,
        session.grammar_of(slot_idx),
        supplied_entries,
        supplied_catalog,
    )?;

    let mut stats = QueryCacheStats::default();
    let script_filter = request
        .script_filter
        .unwrap_or(request.case_policy.is_some());
    let inventory = session.script_inventory_of(slot_idx);
    let language = held_language_of(session, slot_idx, request.language.as_deref());
    let eval = request
        .case_policy
        .map(|policy| effective_case_eval(session, policy_snap, Some(policy), language.as_deref()));
    let held = [(language.clone(), SpellingSource::Grammar(slot_idx))];
    let verdicts = Verdicts::new(session, bounds);
    let mut marked = HashSet::new();

    // Step 2: Prepare words, apply non-word rules and script filter, expand case variants.
    let mut items: Vec<WorkItem> = Vec::with_capacity(request.words.len());
    for (index, raw_word) in request.words.iter().enumerate() {
        let raw_nfd: String = raw_word.nfd().collect();
        let prepared_nfd = if let Some(policy) = request.case_policy {
            let pw = prepare_policy_word(policy_snap, raw_word, &raw_nfd);
            if policy_snap.effective.non_word_rules.any_enabled() {
                if let Some(answer) = check_non_word_policy(
                    Some(policy),
                    &verdicts,
                    &mut marked,
                    &held,
                    policy_snap,
                    raw_word,
                    &raw_nfd,
                    &pw,
                )
                .filter(|a| a.source == Some(Source::Policy))
                {
                    stats.prescreened += 1;
                    items.push(WorkItem {
                        index,
                        wordform: raw_word.clone(),
                        variants: Vec::new(),
                        settled: Some(QueryWordRow {
                            index,
                            wordform: raw_word.clone(),
                            answer: QueryWordAnswer::Ignored,
                            form: None,
                            source: None,
                            reason: None,
                            rule_id: answer.rule_id,
                            analyses: None,
                            matched: None,
                        }),
                    });
                    continue;
                }
            }
            pw.nfd.into_owned()
        } else {
            raw_nfd
        };

        if script_filter && is_outside_script(inventory, raw_word) {
            stats.prescreened += 1;
            items.push(WorkItem {
                index,
                wordform: raw_word.clone(),
                variants: Vec::new(),
                settled: Some(QueryWordRow {
                    index,
                    wordform: raw_word.clone(),
                    answer: QueryWordAnswer::Ignored,
                    form: None,
                    source: None,
                    reason: Some(SCRIPT_OUTSIDE_REASON.to_string()),
                    rule_id: None,
                    analyses: None,
                    matched: None,
                }),
            });
            continue;
        }

        if targets.is_absent() {
            items.push(WorkItem {
                index,
                wordform: raw_word.clone(),
                variants: Vec::new(),
                settled: Some(QueryWordRow {
                    index,
                    wordform: raw_word.clone(),
                    answer: QueryWordAnswer::NotUsed,
                    form: None,
                    source: Some(QueryRowSource::Query),
                    reason: None,
                    rule_id: None,
                    analyses: None,
                    matched: None,
                }),
            });
            continue;
        }

        let mut variants = Vec::with_capacity(2);
        match eval {
            Some(case_eval) => {
                let _ = judge_case_policy(
                    &prepared_nfd,
                    case_eval,
                    |variant_str| {
                        let form = if variant_str == prepared_nfd {
                            CaseForm::Written
                        } else {
                            CaseForm::Lowercase
                        };
                        let variant_nfd: String = variant_str.nfd().collect();
                        if !variants.iter().any(|v: &WordVariant| v.nfd == variant_nfd) {
                            variants.push(WordVariant {
                                form,
                                nfd: variant_nfd,
                                state: VariantState::Pending,
                            });
                        }
                        Ok::<(), ()>(())
                    },
                    |_| FormOutcome::Rejected,
                    |_| false,
                );
            }
            None => {
                variants.push(WordVariant {
                    form: CaseForm::Written,
                    nfd: prepared_nfd,
                    state: VariantState::Pending,
                });
            }
        }
        if variants.is_empty() {
            variants.push(WordVariant {
                form: CaseForm::Written,
                nfd: raw_word.nfd().collect(),
                state: VariantState::Pending,
            });
        }

        items.push(WorkItem {
            index,
            wordform: raw_word.clone(),
            variants,
            settled: None,
        });
    }

    if targets.is_absent() {
        if bounds.is_cancelled() {
            return Ok(QueryWordsAnswer {
                inputs_stamp,
                query_status: targets.status.clone(),
                counts: QueryWordCounts::default(),
                cache_stats: stats,
                rows: Vec::new(),
                stop_reason: Some(StopReason::Cancelled),
            });
        }
        let mut rows = Vec::with_capacity(items.len());
        for item in &items {
            if let Some(row) = build_row_from_variants(
                item,
                session,
                slot_idx,
                &targets,
                request.include_analyses,
            )? {
                rows.push(row);
            }
        }
        let counts = tally_rows(&rows);
        return Ok(QueryWordsAnswer {
            inputs_stamp,
            query_status: targets.status.clone(),
            counts,
            cache_stats: stats,
            rows,
            stop_reason: None,
        });
    }

    // Step 3: Consult Slice A MorphemeIndex + VerdictCache without touching second-chance recency.
    {
        let cache = session
            .overlay
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for item in &mut items {
            if item.settled.is_some() {
                continue;
            }
            let mut hit_word = false;
            for variant in &mut item.variants {
                if hit_word {
                    break;
                }
                match cache.match_word_with_set(
                    slot_idx,
                    &view.revision,
                    &variant.nfd,
                    &targets.all_keys,
                ) {
                    CachedMorphMatch::Hit(verdict) => {
                        if !targets.has_form_filter() || targets.verdict_matches(verdict) {
                            variant.state = VariantState::Hit {
                                verdict: Arc::clone(verdict),
                                source: QueryRowSource::Index,
                            };
                            stats.index_hits += 1;
                            hit_word = true;
                        } else {
                            variant.state = VariantState::Miss {
                                source: QueryRowSource::Index,
                            };
                        }
                    }
                    CachedMorphMatch::FinishedMiss => {
                        variant.state = VariantState::Miss {
                            source: QueryRowSource::Index,
                        };
                    }
                    CachedMorphMatch::Stopped(verdict) => {
                        if targets.verdict_matches(verdict) {
                            variant.state = VariantState::Hit {
                                verdict: Arc::clone(verdict),
                                source: QueryRowSource::Index,
                            };
                            stats.index_hits += 1;
                            hit_word = true;
                        } else {
                            variant.state = VariantState::Stopped {
                                reason: stop_reason_label(verdict),
                            };
                        }
                    }
                    CachedMorphMatch::Absent => {}
                }
            }
            if !hit_word
                && item
                    .variants
                    .iter()
                    .all(|v| !matches!(v.state, VariantState::Pending))
            {
                stats.index_hits += 1;
            }
        }
    }

    // Step 4: On native targets with screen enabled, screen remaining uncached variants.
    #[cfg(not(target_arch = "wasm32"))]
    let (screen_stop, screen_steps) = run_native_screen(
        session,
        slot_idx,
        supplied_snapshot.as_deref(),
        &targets,
        &mut items,
        &mut stats,
        bounds,
    )?;
    #[cfg(target_arch = "wasm32")]
    let (screen_stop, screen_steps): (Option<StopReason>, usize) = (None, 0);

    // Step 5: Confirm remaining pending variants with untraced parse in request order.
    let parse_opts = session.parse_options_of(slot_idx);
    let cacheable_session =
        *parse_opts == pg_parse::ParseOptions::default() && !session.guess_of(slot_idx);
    let mut stop_reason = screen_stop;
    let mut work_used = screen_steps;

    'items: for item in &mut items {
        if item.settled.is_some()
            || item
                .variants
                .iter()
                .any(|v| matches!(v.state, VariantState::Hit { .. }))
        {
            continue;
        }
        let mut word_parsed = false;
        for variant in &mut item.variants {
            if !matches!(variant.state, VariantState::Pending) {
                continue;
            }
            // Neither a deadline nor spent work stops the request's first word, so resending the rest makes progress.
            let stop = screen_stop
                .filter(|_| !bounds.is_cancelled())
                .or_else(|| bounds.stop_now(work_used))
                .filter(|&reason| {
                    !(item.index == 0
                        && matches!(reason, StopReason::Deadline | StopReason::WorkLimit))
                });
            if let Some(reason) = stop {
                if word_parsed {
                    stats.parsed += 1;
                }
                stop_reason = Some(reason);
                break 'items;
            }
            let budget = view.morpher.bounded_word_budget(&bounds.run_bounds());
            let run = pg_parse::ParseRun::default().budget(&budget);
            #[cfg(test)]
            session.overlay.record_parse_run();
            let (outcome, _) = view.morpher.parse_word_run(&variant.nfd, parse_opts, &run);
            work_used = work_used.saturating_add(outcome.work_steps);
            word_parsed = true;
            let cancelled = budget.cancelled();
            let verdict = Arc::new(Session::verdict_from_outcome(
                outcome,
                cancelled,
                view.revision.clone(),
            ));
            let stopped = verdict.stopped();
            if cacheable_session && !stopped && unicode_normalization::is_nfd(&variant.nfd) {
                session.cache_verdict_of(slot_idx, &variant.nfd, Arc::clone(&verdict));
            }
            if targets.verdict_matches(&verdict) {
                variant.state = VariantState::Hit {
                    verdict,
                    source: QueryRowSource::Parse,
                };
                if cancelled {
                    stats.parsed += 1;
                    stop_reason = Some(StopReason::Cancelled);
                    break 'items;
                }
                break;
            } else if stopped {
                let reason = if cancelled {
                    stop_reason_to_parse_label(StopReason::Cancelled)
                } else {
                    stop_reason_label(&verdict)
                };
                variant.state = VariantState::Stopped { reason };
                if cancelled {
                    stats.parsed += 1;
                    stop_reason = Some(StopReason::Cancelled);
                    break 'items;
                }
            } else {
                variant.state = VariantState::Miss {
                    source: QueryRowSource::Parse,
                };
            }
        }
        if word_parsed {
            stats.parsed += 1;
        }
    }

    let rows = if stop_reason.is_some() {
        collect_settled_prefix(
            &items,
            session,
            slot_idx,
            &targets,
            request.include_analyses,
        )?
    } else {
        let mut out = Vec::with_capacity(items.len());
        for item in &items {
            if let Some(row) = build_row_from_variants(
                item,
                session,
                slot_idx,
                &targets,
                request.include_analyses,
            )? {
                out.push(row);
            }
        }
        out
    };
    let counts = tally_rows(&rows);
    Ok(QueryWordsAnswer {
        inputs_stamp,
        query_status: targets.status.clone(),
        counts,
        cache_stats: stats,
        rows,
        stop_reason,
    })
}

fn collect_settled_prefix(
    items: &[WorkItem],
    session: &Session,
    slot_idx: usize,
    targets: &ResolvedTargets,
    include_analyses: bool,
) -> Result<Vec<QueryWordRow>, ErrorBody> {
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let Some(row) =
            build_row_from_variants(item, session, slot_idx, targets, include_analyses)?
        else {
            break;
        };
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(not(target_arch = "wasm32"))]
fn run_native_screen(
    session: &Session,
    slot_idx: usize,
    snapshot: Option<&pg_lexicon::LexiconSnapshot>,
    targets: &ResolvedTargets,
    items: &mut [WorkItem],
    stats: &mut QueryCacheStats,
    bounds: &Bounds,
) -> Result<(Option<StopReason>, usize), ErrorBody> {
    use crate::screen::{ScreenWaitError, SuppliedOverlay, Verdict, Word};

    if !session.screen_enabled() || targets.screen_specs.is_empty() {
        return Ok((None, 0));
    }

    let mut refs: Vec<(usize, usize)> = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    for (item_idx, item) in items.iter().enumerate() {
        if item.settled.is_some()
            || item
                .variants
                .iter()
                .any(|v| matches!(v.state, VariantState::Hit { .. }))
        {
            continue;
        }
        for (var_idx, variant) in item.variants.iter().enumerate() {
            if matches!(variant.state, VariantState::Pending) {
                let word_index = words.len();
                refs.push((item_idx, var_idx));
                words.push(Word {
                    index: word_index,
                    wordform: variant.nfd.clone(),
                    count: 1,
                });
            }
        }
    }
    if words.is_empty() {
        return Ok((None, 0));
    }

    let interrupt = bounds.interrupt();
    let (screen, _stage) = match session.screen_for_words(slot_idx, words.len(), &interrupt) {
        Ok(found) => found,
        Err(ScreenWaitError::Interrupted(reason)) => {
            return Ok((Some(StopReason::from(reason)), 0))
        }
        Err(ScreenWaitError::BuildFailed(_)) => return Ok((None, 0)),
    };
    if screen.refusal().is_some() {
        return Ok((None, 0));
    }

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
                    return Ok((Some(StopReason::from(reason)), 0));
                }
                Err(crate::screen::CompileSuppliedErr::Fallback) => SuppliedOverlay::Fallback,
            },
            None => SuppliedOverlay::Fallback,
        }
    } else {
        SuppliedOverlay::None
    };
    let mut added_stems = matches!(supplied, SuppliedOverlay::Fallback)
        || (!targets.screen_specs.is_empty() && supplied.has_nh_witness());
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
    let run = screen
        .run_over_cached(
            &words,
            &targets.screen_specs,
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
        )
        .map_err(|message| ErrorBody::new(ErrorCode::Internal, message))?;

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

    if run.queries_refused == 0 && !added_stems {
        let mut screened_items = HashSet::new();
        for row in &screened_rows {
            let (item_idx, var_idx) = refs[row.index];
            screened_items.insert(item_idx);
            let proved_no = row.outcome == Verdict::No || row.affected == Some("no");
            if proved_no {
                items[item_idx].variants[var_idx].state = VariantState::Miss {
                    source: QueryRowSource::Screen,
                };
            }
        }
        stats.screened = screened_items.len() as u64;
    }

    Ok((stop_reason, screen_steps))
}

#[cfg(feature = "schema")]
fn analyses_opt_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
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
    schemars::Schema::try_from(json!({
        "type": "array",
        "items": {
            "type": "object",
            "properties": {
                "morphs": {"type": "array", "items": morph},
                "splitOfListedEntry": {"type": "string"}
            },
            "required": ["morphs"]
        }
    }))
    .expect("valid analyses schema")
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
