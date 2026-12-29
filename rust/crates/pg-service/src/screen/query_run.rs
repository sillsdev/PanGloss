//! The queries of a screen: per word and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use pg_cascade::query_engine::{
    BitSet, FullPassJob, QueryEngine, QueryEngineConfig, QueryPass, QueryState,
};
use pg_cascade::screen::ScreenReason;
use pg_cascade::{Interrupt, InterruptReason, MarkSpec, QueryAnswer, QueryReason};
use pg_foma::cascade_intersect::head_class;
use pg_foma::cascade_intersect::query::{MemberStatus, QuerySpec, ResolvedQuery};
use pg_foma::env_witness::WitnessIndex;
use pg_grammar::model::Grammar;
use serde_json::{json, Value};

use super::outcome::{Tokenized, SUPPLIED_ROOTS};
use super::{Answerer, ScreenSession, Word};

/// Accounted bytes per per-row answer slot (`Option<QueryAnswer>` is niche-packed into 1 byte).
pub(super) const CELL_BYTES: usize = std::mem::size_of::<Option<QueryAnswer>>();
const _: () = assert!(CELL_BYTES == 1);

/// Accounted bytes of answers one run keeps across its queries (1 byte per row and query); a query that would pass it is refused with `CELLS_BUDGET`, never answered `no`.
pub(super) const MAX_CELL_BYTES: u64 = 1 << 30;

/// The refusal code of a query the answer budget cannot hold.
pub(super) const CELLS_BUDGET: &str = "budget.query-answers";

/// One query's answer to one wordform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Maybe,
    No,
    Undecided,
}

/// How one query's rows are stored: compact 1-byte answers per row, or one uniform answer for every row.
pub(super) enum Cells {
    Answers(Vec<Option<QueryAnswer>>),
    All(Cell, Option<u32>),
    /// Each row's answer after its case variants were put together.
    Merged(Vec<(Cell, Option<u32>)>),
}

/// The answers of one query over every input row, in input order.
pub(super) struct QueryRun {
    pub(super) name: String,
    pub(super) resolved: ResolvedQuery,
    /// The refusal code of the whole query: the resolver's, `CELLS_BUDGET`, the code the session is refused with, or the reason its marked screens were refused (`budget.query-build`).
    pub(super) refusal: Option<String>,
    pub(super) cells: Cells,
    /// Some pass has a skip track, so a plain `no` does not settle this query.
    pub(super) skips: bool,
    pub(super) build_seconds: f64,
    pub(super) run_seconds: f64,
    pub(super) carriers: usize,
    pub(super) stats: Option<(u64, u64, u64)>,
    /// What the environment gate did for this query, when the query was an environment query.
    pub(super) env_gate: Option<Value>,
    /// How a compound-rule query used the head restriction.
    pub(super) head: Option<Value>,
}

impl QueryRun {
    /// Converts `row` into `(Cell, Option<&str>)`, returning `No` when `override_no` applies to an unrefused query; with added stems a `No` is `Undecided`.
    pub(super) fn cell_code<'a>(
        &self,
        row: usize,
        reasons: &'a Reasons,
        override_no: bool,
    ) -> (Cell, Option<&'a str>) {
        match self.grammar_cell_code(row, reasons, override_no) {
            (Cell::No, _) if reasons.added_stems => (Cell::Undecided, Some(SUPPLIED_ROOTS)),
            cell => cell,
        }
    }

    /// [`Self::cell_code`] by the grammar's own roots.
    fn grammar_cell_code<'a>(
        &self,
        row: usize,
        reasons: &'a Reasons,
        override_no: bool,
    ) -> (Cell, Option<&'a str>) {
        if override_no && !self.refused() {
            return (Cell::No, None);
        }
        match &self.cells {
            Cells::Answers(answers) => match answers[row].expect("finished cell has an answer") {
                QueryAnswer::Maybe => (Cell::Maybe, None),
                QueryAnswer::No => (Cell::No, None),
                QueryAnswer::Undecided(reason) => (Cell::Undecided, Some(reason.code())),
            },
            Cells::All(cell, reason) => (*cell, reason.map(|id| reasons.code(id))),
            Cells::Merged(rows) => (rows[row].0, rows[row].1.map(|id| reasons.code(id))),
        }
    }

    pub(super) fn refused(&self) -> bool {
        self.refusal.is_some()
    }
}

/// Reasons interned across the queries of one run for uniform (`Cells::All`) answers.
#[derive(Default)]
pub(super) struct Reasons {
    pub(super) list: Vec<String>,
    /// The session's lexicon adds stems to the grammar.
    pub(super) added_stems: bool,
}

impl Reasons {
    pub(super) fn id(&mut self, code: &str) -> u32 {
        if let Some(i) = self.list.iter().position(|r| r == code) {
            return i as u32;
        }
        self.list.push(code.to_string());
        (self.list.len() - 1) as u32
    }

    pub(super) fn code(&self, id: u32) -> &str {
        &self.list[id as usize]
    }
}

/// The row's `affected`: `maybe` if any query is, else `undecided` if any is, else `no`; a row the screen answers `no` is `no`.
pub(super) fn affected(cells: impl Iterator<Item = Cell>, screen_no: bool) -> &'static str {
    if screen_no {
        return "no";
    }
    let mut undecided = false;
    for cell in cells {
        match cell {
            Cell::Maybe => return "maybe",
            Cell::Undecided => undecided = true,
            Cell::No => {}
        }
    }
    if undecided {
        "undecided"
    } else {
        "no"
    }
}

/// A row's answer when no screen is needed for it, or `None` when it is screened.
fn fixed_answer(t: &Option<Tokenized>) -> Option<QueryAnswer> {
    match t {
        Some(Tokenized::Tokens(_)) => None,
        Some(Tokenized::InvalidShape(_)) => Some(QueryAnswer::No),
        Some(Tokenized::NoLayers) => Some(QueryAnswer::Undecided(QueryReason::Screen(
            ScreenReason::NoLayers,
        ))),
        Some(Tokenized::UnknownCharacter) | None => Some(QueryAnswer::Undecided(
            QueryReason::Screen(ScreenReason::TokenOutsideAlphabet),
        )),
    }
}

/// Which layers and which marks one pass of a query runs.
#[derive(Clone, Copy)]
enum Pass {
    Restricted,
    Other,
    Whole,
    Env,
}

/// Prepared inputs of one query scheduled onto `pg_cascade::query_engine`.
struct PlanInputs {
    spec_index: usize,
    query: ResolvedQuery,
    env_gate: Option<Value>,
    needs: BitSet,
    was_restricted: bool,
    passes: Vec<(Pass, QueryPass)>,
}

/// One query's answers, or the plan to screen it.
enum Slot {
    Done(Box<QueryRun>),
    Screen(Box<PlanInputs>, usize),
}

#[cfg(test)]
thread_local! {
    /// Times this thread has built and run a set of queries.
    pub(crate) static QUERY_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    static FORCE_SKIP_MAGG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn set_skip_magg_for_test(skip: bool) {
    FORCE_SKIP_MAGG.with(|f| f.set(skip));
}

fn mark_for(pass: Pass, query: &ResolvedQuery) -> MarkSpec {
    match (pass, &query.head, &query.env_split) {
        (Pass::Restricted, Some(h), _) => h.compound.clone(),
        (Pass::Other, Some(h), _) => h.other.clone().expect("an `other` pass has a mark"),
        (Pass::Whole, _, Some(es)) => es.other.clone(),
        (Pass::Env, _, Some(es)) => es.env.clone(),
        _ => query.mark.clone(),
    }
}

/// Answers every query for every word, one plain chain per word and set of queries; queries needing no screen keep one answer for all rows.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn run_queries(
    session: &ScreenSession,
    specs: &[QuerySpec],
    resolve: impl Fn(&QuerySpec) -> ResolvedQuery,
    words: &[Word],
    plain_no: &[bool],
    reasons: &mut Reasons,
    max_cell_bytes: u64,
    threads: usize,
    interrupt: &Interrupt,
) -> (Vec<QueryRun>, Option<InterruptReason>) {
    run_queries_with_extra(
        session,
        specs,
        resolve,
        None,
        words,
        plain_no,
        reasons,
        max_cell_bytes,
        threads,
        interrupt,
    )
}

/// Like [`run_queries`], attaching an optional supplied-root overlay layer `S` (#1582).
#[allow(clippy::too_many_arguments)]
pub(super) fn run_queries_with_extra(
    session: &ScreenSession,
    specs: &[QuerySpec],
    resolve: impl Fn(&QuerySpec) -> ResolvedQuery,
    extra_top: Option<&pg_cascade::NfaLayer>,
    words: &[Word],
    plain_no: &[bool],
    reasons: &mut Reasons,
    max_cell_bytes: u64,
    threads: usize,
    interrupt: &Interrupt,
) -> (Vec<QueryRun>, Option<InterruptReason>) {
    if specs.is_empty() {
        return (Vec::new(), None);
    }
    #[cfg(test)]
    QUERY_RUNS.with(|count| count.set(count.get() + 1));
    let tokenized: Vec<Option<Tokenized>> = words
        .iter()
        .map(|w| session.tokenize(&w.wordform))
        .collect();
    let word_tokens: Vec<Option<&[u32]>> = tokenized
        .iter()
        .map(|t| match t.as_ref() {
            Some(Tokenized::Tokens(tokens)) => Some(tokens.as_slice()),
            _ => None,
        })
        .collect();
    let refused = match &session.answerer {
        Answerer::Refused(code) => Some(code.clone()),
        Answerer::Screen(_) => None,
    };
    let mut witness: Option<Result<WitnessIndex, String>> = None;
    let mut cell_bytes: u64 = 0;
    let row_bytes = (words.len() as u64).saturating_mul(CELL_BYTES as u64);
    let mut stopped: Option<InterruptReason> = None;
    let mut slots: Vec<Slot> = Vec::with_capacity(specs.len());
    let mut states: Vec<QueryState> = Vec::new();
    for (spec_index, spec) in specs.iter().enumerate() {
        let uniform = |query: ResolvedQuery,
                       refusal: Option<&str>,
                       cell: Cell,
                       code: Option<&str>,
                       reasons: &mut Reasons| {
            Slot::Done(Box::new(QueryRun {
                name: spec.name.clone(),
                resolved: query,
                refusal: refusal.map(str::to_string),
                cells: Cells::All(cell, code.map(|c| reasons.id(c))),
                skips: false,
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate: None,
                head: None,
            }))
        };
        // A stopped run answers nothing more: this query and every later one is refused with the stop.
        stopped = stopped.or_else(|| interrupt.why());
        if let Some(reason) = stopped {
            let code = stop_code(reason);
            slots.push(uniform(
                unresolved(),
                Some(&code),
                Cell::Undecided,
                Some(&code),
                reasons,
            ));
            continue;
        }
        let query = resolve(spec);
        if let Some(code) = query.code {
            slots.push(uniform(
                query,
                Some(code),
                Cell::Undecided,
                Some(code),
                reasons,
            ));
            continue;
        }
        if let Some(code) = &refused {
            slots.push(uniform(
                query,
                Some(code),
                Cell::Undecided,
                Some(code),
                reasons,
            ));
            continue;
        }
        if query.status == MemberStatus::Absent {
            slots.push(uniform(query, None, Cell::No, None, reasons));
            continue;
        }
        if let Some(code) = query.undecided {
            slots.push(uniform(query, None, Cell::Undecided, Some(code), reasons));
            continue;
        }
        if cell_bytes.saturating_add(row_bytes) > max_cell_bytes {
            slots.push(uniform(
                query,
                Some(CELLS_BUDGET),
                Cell::Undecided,
                Some(CELLS_BUDGET),
                reasons,
            ));
            continue;
        }
        cell_bytes += row_bytes;
        let analyzer = session
            .analyzer
            .as_ref()
            .expect("a screen answerer has its layers");
        let grammar: &Grammar = &session.grammar;
        let mut env_gate = None;
        let mut gate_needs = BitSet::filled(tokenized.len(), true);
        if let Some(gate) = &query.env_gate {
            match witness.get_or_insert_with(|| WitnessIndex::build(grammar)) {
                Ok(index) if index.informative() => {
                    let compiled: Vec<_> = gate
                        .envs
                        .iter()
                        .map(|e| index.compile(grammar, e))
                        .collect();
                    let mut answered = 0u64;
                    for (i, t) in tokenized.iter().enumerate() {
                        if let Some(Tokenized::Tokens(_)) = t {
                            let word: Vec<char> =
                                pg_grammar::nfd::nfd(&words[i].wordform).chars().collect();
                            if !compiled.iter().any(|c| index.witness(c, &word)) {
                                gate_needs.set(i, false);
                                answered += 1;
                            }
                        }
                    }
                    env_gate = Some(json!({
                        "status": "applied",
                        "environments": gate.envs.len(),
                        "answeredNo": answered,
                    }));
                }
                Ok(_) => {
                    env_gate = Some(json!({
                        "status": "unavailable",
                        "reason": "construct.morphology-rows",
                    }));
                }
                Err(reason) => {
                    env_gate = Some(json!({"status": "unavailable", "reason": reason}));
                }
            }
        } else if let Some(why) = query.env_gate_wide {
            env_gate = Some(json!({"status": "wide", "reason": why}));
        }
        let is_env_split = query.env_split.is_some();
        if !is_env_split && !gate_needs.any() {
            let answers = tokenized
                .iter()
                .map(|t| Some(fixed_answer(t).unwrap_or(QueryAnswer::No)))
                .collect();
            slots.push(Slot::Done(Box::new(QueryRun {
                name: spec.name.clone(),
                resolved: query,
                refusal: None,
                cells: Cells::Answers(answers),
                skips: false,
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate,
                head: None,
            })));
            continue;
        }
        let (needs, gate_env_needs) = if is_env_split {
            (BitSet::filled(tokenized.len(), true), Some(gate_needs))
        } else {
            (gate_needs, None)
        };
        let restricted = query
            .head
            .as_ref()
            .and_then(|h| head_class::restricted_layers(grammar, &analyzer.layers, &h.keep));
        let mut pass_kinds = match (&query.head, &restricted) {
            (Some(h), Some(_)) => {
                let mut v = vec![Pass::Restricted];
                if h.other.is_some() {
                    v.push(Pass::Other);
                }
                v
            }
            _ => vec![Pass::Whole],
        };
        let env_needs = gate_env_needs.filter(|en| {
            tokenized
                .iter()
                .enumerate()
                .any(|(i, t)| en.get(i) && matches!(t, Some(Tokenized::Tokens(_))))
        });
        if env_needs.is_some() {
            pass_kinds.push(Pass::Env);
        }
        let passes: Vec<(Pass, QueryPass)> = pass_kinds
            .into_iter()
            .map(|kind| {
                let pass_needs = match kind {
                    Pass::Env => env_needs
                        .as_ref()
                        .expect("an `env` pass has env_needs")
                        .clone(),
                    Pass::Restricted | Pass::Other | Pass::Whole => needs.clone(),
                };
                (
                    kind,
                    QueryPass {
                        mark: mark_for(kind, &query),
                        needs: pass_needs,
                    },
                )
            })
            .collect();
        let state_index = states.len();
        states.push(QueryState::new(tokenized.len(), passes.len()));
        slots.push(Slot::Screen(
            Box::new(PlanInputs {
                spec_index,
                query,
                env_gate,
                needs,
                was_restricted: restricted.is_some(),
                passes,
            }),
            state_index,
        ));
        // Build, run, and drop each restricted stack immediately so at most one is held at a time.
        if let Some(layers) = restricted {
            let Slot::Screen(plan, si) = slots.last().expect("pushed above") else {
                unreachable!("pushed Slot::Screen");
            };
            let job = FullPassJob {
                query_index: *si,
                pass_index: 0,
                mark: &plan.passes[0].1.mark,
                needs: &plan.passes[0].1.needs,
            };
            if let Err(reason) = QueryEngine::run_pass_on_stack_with_extra(
                &layers,
                extra_top,
                session.query_caps,
                job,
                &mut states,
                &word_tokens,
                plain_no,
                threads,
                interrupt,
            ) {
                stopped = Some(reason);
            }
        }
    }
    // `WitnessIndex` is only consulted while building `gate_needs` above; drop it before Phase 1/2 allocate.
    drop(witness);
    if stopped.is_none() {
        let full_jobs: Vec<FullPassJob<'_>> = slots
            .iter()
            .filter_map(|slot| match slot {
                Slot::Screen(plan, si) => Some((plan, *si)),
                Slot::Done(_) => None,
            })
            .flat_map(|(plan, query_index)| {
                plan.passes
                    .iter()
                    .enumerate()
                    .filter(|(_, (kind, _))| !matches!(kind, Pass::Restricted))
                    .map(move |(pass_index, (_, pass))| FullPassJob {
                        query_index,
                        pass_index,
                        mark: &pass.mark,
                        needs: &pass.needs,
                    })
            })
            .collect();
        if !full_jobs.is_empty() {
            let analyzer = session
                .analyzer
                .as_ref()
                .expect("a screen answerer has its layers");
            #[cfg(test)]
            let skip_magg = FORCE_SKIP_MAGG.with(|f| f.get());
            #[cfg(not(test))]
            let skip_magg = false;
            let config = QueryEngineConfig::default()
                .with_caps(session.query_caps)
                .with_threads(threads)
                .with_set_table_bytes(
                    session
                        .query_table_bytes
                        .load(std::sync::atomic::Ordering::Relaxed) as u64,
                )
                .with_skip_magg(skip_magg);
            if let Err(reason) = QueryEngine::run_full_passes_with_extra(
                &analyzer.layers,
                extra_top,
                &full_jobs,
                &mut states,
                &word_tokens,
                plain_no,
                config,
                interrupt,
            ) {
                stopped = Some(reason);
            }
        }
    }
    let mut state_slots: Vec<Option<QueryState>> = states.into_iter().map(Some).collect();
    let runs = slots
        .into_iter()
        .map(|slot| match slot {
            Slot::Done(run) => *run,
            Slot::Screen(plan, state_index) => {
                let state = state_slots[state_index]
                    .take()
                    .expect("each state index belongs to one slot");
                let spec = &specs[plan.spec_index];
                match stopped {
                    Some(reason) if state.finished_passes < plan.passes.len() => {
                        refused_by_stop(spec, plan.query, reason, reasons)
                    }
                    _ => finish(*plan, state, spec, &tokenized),
                }
            }
        })
        .collect();
    (runs, stopped)
}

/// A query a stop ended before it answered: refused with the stop, undecided for every row.
fn refused_by_stop(
    spec: &QuerySpec,
    query: ResolvedQuery,
    reason: InterruptReason,
    reasons: &mut Reasons,
) -> QueryRun {
    let code = stop_code(reason);
    QueryRun {
        name: spec.name.clone(),
        resolved: query,
        refusal: Some(code.clone()),
        cells: Cells::All(Cell::Undecided, Some(reasons.id(&code))),
        skips: false,
        build_seconds: 0.0,
        run_seconds: 0.0,
        carriers: 0,
        stats: None,
        env_gate: None,
        head: None,
    }
}

/// The cells and summary of a screened query, reusing `state.answers` in place (1 B/cell).
fn finish(
    plan: PlanInputs,
    state: QueryState,
    spec: &QuerySpec,
    tokenized: &[Option<Tokenized>],
) -> QueryRun {
    let restricted = plan.was_restricted;
    let refusal = state
        .first_refusal()
        .map(|reason| reason.code().to_string());
    let mut answers = state.answers;
    for (i, t) in tokenized.iter().enumerate() {
        answers[i] = Some(match fixed_answer(t) {
            Some(answer) => answer,
            None if matches!(t, Some(Tokenized::Tokens(_))) && plan.needs.get(i) => {
                answers[i].expect("a screened word has an answer")
            }
            None => QueryAnswer::No,
        });
    }
    let skips = plan
        .passes
        .iter()
        .any(|(_, pass)| !pass.mark.changed_layers.is_empty());
    let head_json = plan.query.head.as_ref().map(|h| {
        let named = |c: &[u64; 3]| json!({"maybe": c[0], "no": c[1], "undecided": c[2]});
        let compound_idx = plan
            .passes
            .iter()
            .position(|(p, _)| matches!(p, Pass::Restricted));
        let other_idx = plan
            .passes
            .iter()
            .position(|(p, _)| matches!(p, Pass::Other));
        json!({
            "status": if restricted { "restricted" } else { "wide" },
            "keptRoots": h.keep.len() - h.excluded,
            "excludedRoots": h.excluded,
            "closureCapFallbacks": h.cap_fallbacks,
            "compound": if restricted {
                compound_idx
                    .and_then(|i| state.pass_counts.get(i))
                    .map(named)
            } else {
                state.pass_counts.first().map(named)
            },
            "other": if restricted {
                other_idx.and_then(|i| state.pass_counts.get(i)).map(named)
            } else {
                None
            },
        })
    });
    QueryRun {
        name: spec.name.clone(),
        resolved: plan.query,
        refusal,
        cells: Cells::Answers(answers),
        build_seconds: state.build_seconds,
        run_seconds: state.run_seconds,
        carriers: state.carriers,
        stats: Some((state.preimages, state.cycle_skips, state.table_bytes)),
        env_gate: plan.env_gate,
        head: head_json,
        skips,
    }
}

/// The refusal code of a query a stop ended before it answered: `stopped.deadline` or `stopped.cancelled`.
fn stop_code(reason: InterruptReason) -> String {
    format!("stopped.{}", crate::StopReason::from(reason).code())
}

/// What a query that was not resolved reports: refused, with no members.
fn unresolved() -> ResolvedQuery {
    ResolvedQuery {
        mark: MarkSpec::default(),
        status: MemberStatus::Refused,
        code: None,
        members: Vec::new(),
        expands: Default::default(),
        undecided: None,
        env_gate: None,
        env_gate_wide: None,
        head: None,
        env_split: None,
    }
}

/// The queries of a run that stopped before any was answered: each refused with the stop, undecided for every row.
pub(super) fn stopped_runs(
    specs: &[QuerySpec],
    reason: InterruptReason,
    reasons: &mut Reasons,
) -> Vec<QueryRun> {
    let code = stop_code(reason);
    specs
        .iter()
        .map(|spec| QueryRun {
            name: spec.name.clone(),
            resolved: unresolved(),
            refusal: Some(code.clone()),
            cells: Cells::All(Cell::Undecided, Some(reasons.id(&code))),
            skips: false,
            build_seconds: 0.0,
            run_seconds: 0.0,
            carriers: 0,
            stats: None,
            env_gate: None,
            head: None,
        })
        .collect()
}
