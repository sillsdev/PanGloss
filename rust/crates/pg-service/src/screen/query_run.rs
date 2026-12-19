//! The queries of a screen: per word and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use web_time::Instant;

use pg_cascade::screen::ScreenReason;
use pg_cascade::{
    Interrupt, InterruptReason, MarkSpec, NfaLayer, QueryAnswer, QueryBase, QueryReason, QuerySet,
};
use pg_foma::cascade_intersect::head_class;
use pg_foma::cascade_intersect::query::{MemberStatus, QuerySpec, ResolvedQuery};
use pg_foma::env_witness::WitnessIndex;
use pg_grammar::model::Grammar;
use serde_json::{json, Value};

use super::outcome::Tokenized;
use super::{Answerer, ScreenSession, Word};

/// Accounted bytes of answers one run keeps across its queries (twelve per row and query); a query that would pass it is refused with [`CELLS_BUDGET`], never answered `no`.
pub(super) const MAX_CELL_BYTES: u64 = 1 << 30;

/// The accounted bytes the queries' per-row answers already hold.
pub(super) fn cell_bytes_spent(runs: &[QueryRun], rows: usize) -> u64 {
    let row_bytes = (rows as u64).saturating_mul(std::mem::size_of::<(Cell, Option<u32>)>() as u64);
    runs.iter()
        .filter(|r| matches!(r.cells, Cells::Rows(_)))
        .count() as u64
        * row_bytes
}

/// The refusal code of a query the answer budget cannot hold.
pub(super) const CELLS_BUDGET: &str = "budget.query-answers";

/// One query's answer to one wordform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cell {
    Maybe,
    No,
    Undecided,
}

/// How one query's rows are stored: one answer per row, or one answer for every row.
pub(super) enum Cells {
    Rows(Vec<(Cell, Option<u32>)>),
    All(Cell, Option<u32>),
}

/// The answers of one query over every input row, in input order.
pub(super) struct QueryRun {
    pub(super) name: String,
    pub(super) resolved: ResolvedQuery,
    /// The refusal code of the whole query: the resolver's, [`CELLS_BUDGET`], the code the session is refused with, or the reason its marked screens were refused (`budget.query-build`).
    pub(super) refusal: Option<String>,
    pub(super) cells: Cells,
    pub(super) build_seconds: f64,
    pub(super) run_seconds: f64,
    pub(super) carriers: usize,
    pub(super) stats: Option<(u64, u64, u64)>,
    /// What the environment gate did for this query (#839), when the query was an environment query.
    pub(super) env_gate: Option<Value>,
    /// How a compound-rule query used the head restriction (#832).
    pub(super) head: Option<Value>,
}

impl QueryRun {
    pub(super) fn cell(&self, row: usize) -> (Cell, Option<u32>) {
        match &self.cells {
            Cells::Rows(rows) => rows[row],
            Cells::All(cell, reason) => (*cell, *reason),
        }
    }

    /// A word the screen answers `no` uses no object: its answer here is `no` whatever the query's own screens said; a uniform answer expands to rows only inside the cell budget `spent` tracks.
    pub(super) fn word_is_no(&mut self, row: usize, rows: usize, spent: &mut u64) {
        if self.refusal.is_some() {
            return;
        }
        if let Cells::All(cell, reason) = self.cells {
            let row_bytes =
                (rows as u64).saturating_mul(std::mem::size_of::<(Cell, Option<u32>)>() as u64);
            if cell == Cell::No || spent.saturating_add(row_bytes) > MAX_CELL_BYTES {
                return;
            }
            *spent += row_bytes;
            self.cells = Cells::Rows(vec![(cell, reason); rows]);
        }
        if let Cells::Rows(cells) = &mut self.cells {
            cells[row] = (Cell::No, None);
        }
    }

    pub(super) fn refused(&self) -> bool {
        self.refusal.is_some()
    }
}

/// Reasons interned across the queries of one run, so a cell is two words.
#[derive(Default)]
pub(super) struct Reasons {
    list: Vec<String>,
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

pub(super) fn cell_of(answer: QueryAnswer, reasons: &mut Reasons) -> (Cell, Option<u32>) {
    match answer {
        QueryAnswer::Maybe => (Cell::Maybe, None),
        QueryAnswer::No => (Cell::No, None),
        QueryAnswer::Undecided(reason) => {
            (Cell::Undecided, Some(reasons.id(QueryReason::code(reason))))
        }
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

/// Accounted table bytes a set of queries may hold before the words are run over it and the next set is built.
const SET_TABLE_BYTES: u64 = 1 << 30;

/// A row's answer when no screen is needed for it, or `None` when it is screened.
fn fixed(t: &Option<Tokenized>, reasons: &mut Reasons) -> Option<(Cell, Option<u32>)> {
    match t {
        Some(Tokenized::Tokens(_)) => None,
        Some(Tokenized::InvalidShape(_)) => Some((Cell::No, None)),
        Some(Tokenized::NoLayers) => Some((
            Cell::Undecided,
            Some(reasons.id(ScreenReason::NoLayers.code())),
        )),
        Some(Tokenized::UnknownCharacter) | None => Some((
            Cell::Undecided,
            Some(reasons.id(ScreenReason::TokenOutsideAlphabet.code())),
        )),
    }
}

/// Which layers and which marks one pass of a query runs.
#[derive(Clone, Copy)]
enum Pass {
    /// The compounding rules, on the stack whose `Lex` holds only the roots that can head them.
    Restricted,
    /// The rest of a split query, on the full stack.
    Other,
    /// The whole query (or the non-environment part of an `EnvSplit` query) on the full stack.
    Whole,
    /// The environment part of an `EnvSplit` query, on the full stack with `env_needs`.
    Env,
}

/// A query that needs the screen: what to run and what came out.
struct Plan {
    spec_index: usize,
    query: ResolvedQuery,
    env_gate: Option<Value>,
    needs: Vec<bool>,
    env_needs: Option<Vec<bool>>,
    was_restricted: bool,
    /// Passes whose words all ran; a stop leaves the rest unanswered.
    finished: usize,
    passes: Vec<Pass>,
    answers: Vec<Option<QueryAnswer>>,
    counts: Vec<[u64; 3]>,
    refusals: Vec<Option<QueryReason>>,
    build_seconds: f64,
    run_seconds: f64,
    carriers: usize,
    stats: (u64, u64, u64),
}

impl Plan {
    fn mark(&self, pass: Pass) -> &MarkSpec {
        match (pass, &self.query.head, &self.query.env_split) {
            (Pass::Restricted, Some(h), _) => &h.compound,
            (Pass::Other, Some(h), _) => h.other.as_ref().expect("an `other` pass has a mark"),
            (Pass::Whole, _, Some(es)) => &es.other,
            (Pass::Env, _, Some(es)) => &es.env,
            _ => &self.query.mark,
        }
    }

    fn pass_needs(&self, pass: Pass) -> &[bool] {
        match pass {
            Pass::Env => self
                .env_needs
                .as_deref()
                .expect("an `env` pass has env_needs"),
            Pass::Restricted | Pass::Other | Pass::Whole => &self.needs,
        }
    }
}

/// One query's answers, or the plan to screen it.
enum Slot {
    Done(Box<QueryRun>),
    Screen(Box<Plan>),
}

/// Answers every query for every word, one plain chain per word and set of queries (#1078); queries needing no screen keep one answer for all rows.
#[allow(clippy::too_many_arguments)]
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
    if specs.is_empty() {
        return (Vec::new(), None);
    }
    let tokenized: Vec<Option<Tokenized>> = words
        .iter()
        .map(|w| session.tokenize(&w.wordform))
        .collect();
    let refused = match &session.answerer {
        Answerer::Refused(code) => Some(code.clone()),
        Answerer::Screen(_) => None,
    };
    let mut witness: Option<Result<WitnessIndex, String>> = None;
    let mut cell_bytes: u64 = 0;
    let row_bytes =
        (words.len() as u64).saturating_mul(std::mem::size_of::<(Cell, Option<u32>)>() as u64);
    let mut stopped: Option<InterruptReason> = None;
    let mut slots: Vec<Slot> = Vec::with_capacity(specs.len());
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
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate: None,
                head: None,
            }))
        };
        // a stopped run answers nothing more: this query and every later one is refused with the stop, never `no`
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
        // #839: a word with no witness for any surface environment of an environment query is `no` without the marked screen.
        let mut env_gate = None;
        let mut gate_needs = vec![true; tokenized.len()];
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
                                gate_needs[i] = false;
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
        if !is_env_split && !gate_needs.iter().any(|n| *n) {
            let cells = tokenized
                .iter()
                .map(|t| fixed(t, reasons).unwrap_or((Cell::No, None)))
                .collect();
            slots.push(Slot::Done(Box::new(QueryRun {
                name: spec.name.clone(),
                resolved: query,
                refusal: None,
                cells: Cells::Rows(cells),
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
            (vec![true; tokenized.len()], Some(gate_needs))
        } else {
            (gate_needs, None)
        };
        // A compound-rule query runs its compounding rules on a stack whose `Lex` holds only the roots that can head them (#832).
        let restricted = query
            .head
            .as_ref()
            .and_then(|h| head_class::restricted_layers(grammar, &analyzer.layers, &h.keep));
        let mut passes = match (&query.head, &restricted) {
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
            en.iter()
                .zip(&tokenized)
                .any(|(&n, t)| n && matches!(t, Some(Tokenized::Tokens(_))))
        });
        if env_needs.is_some() {
            passes.push(Pass::Env);
        }
        slots.push(Slot::Screen(Box::new(Plan {
            spec_index,
            query,
            env_gate,
            needs,
            env_needs,
            was_restricted: restricted.is_some(),
            finished: 0,
            answers: vec![None; tokenized.len()],
            counts: vec![[0; 3]; passes.len()],
            refusals: vec![None; passes.len()],
            passes,
            build_seconds: 0.0,
            run_seconds: 0.0,
            carriers: 0,
            stats: (0, 0, 0),
        })));
        // the restricted stack is built, run over every word and dropped before the next query's (one held at a time)
        if let Some(layers) = restricted {
            let job = Phase2Job {
                job: (slots.len() - 1, 0),
                needs_override: None,
            };
            if let Err(reason) = run_set(
                &layers,
                session.query_caps,
                &[job],
                &mut slots,
                &tokenized,
                plain_no,
                threads,
                interrupt,
            ) {
                stopped = Some(reason);
            }
        }
    }
    if stopped.is_none() {
        if let Err(reason) = run_plans(
            session, &mut slots, &tokenized, plain_no, threads, interrupt,
        ) {
            stopped = Some(reason);
        }
    }
    let runs = slots
        .into_iter()
        .map(|slot| match slot {
            Slot::Done(run) => *run,
            Slot::Screen(plan) => {
                let spec = &specs[plan.spec_index];
                match stopped {
                    Some(reason) if plan.finished < plan.passes.len() => {
                        refused_by_stop(spec, plan.query, reason, reasons)
                    }
                    _ => finish(*plan, spec, &tokenized, reasons),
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
        build_seconds: 0.0,
        run_seconds: 0.0,
        carriers: 0,
        stats: None,
        env_gate: None,
        head: None,
    }
}

/// Minimum number of eligible non-skip queries before Phase 1 (`M_agg`) runs (#739).
const MAGG_MIN_QUERIES: usize = 4;

#[cfg(test)]
thread_local! {
    static FORCE_SKIP_MAGG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn set_skip_magg_for_test(skip: bool) {
    FORCE_SKIP_MAGG.with(|f| f.set(skip));
}

/// A job: one pass of one plan.
type Job = (usize, usize);

/// A Phase 2 job with an optional `M_agg`-filtered per-word mask (leaving `plan.needs` intact for `finish`).
struct Phase2Job {
    job: Job,
    needs_override: Option<Vec<bool>>,
}

/// Result of Phase 1 (`M_agg`) over the union of eligible non-skip marks.
enum AggOutcome {
    /// Phase 1 did not run or its build was refused; Phase 2 runs every job on its full `needs`.
    Fallback,
    /// Phase 1 answered every candidate word; `survived[i]` is true when `M_agg(word[i])` was `Maybe` or `Undecided`.
    Screened {
        survived: Vec<bool>,
        agg_seconds: f64,
    },
}

fn is_agg_eligible(plan: &Plan, pass: Pass) -> bool {
    let mark = plan.mark(pass);
    mark.changed_layers.is_empty() && (!mark.tags.is_empty() || mark.any_nonhead)
}

/// Phase 1 (#739): runs one unioned `MarkSpec` (`M_agg`) over non-skip queries so words answering `No` skip Phase 2.
#[allow(clippy::too_many_arguments)]
fn run_magg_phase(
    base: &QueryBase<'_>,
    full_jobs: &[Job],
    agg_eligible: &[bool],
    slots: &[Slot],
    tokenized: &[Option<Tokenized>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<AggOutcome, InterruptReason> {
    let mut agg_needs = vec![false; tokenized.len()];
    for (&(si, pi), &eligible) in full_jobs.iter().zip(agg_eligible) {
        if !eligible {
            continue;
        }
        let Slot::Screen(plan) = &slots[si] else {
            unreachable!("a job belongs to a plan");
        };
        for (i, &need) in plan.pass_needs(plan.passes[pi]).iter().enumerate() {
            if need
                && matches!(tokenized[i], Some(Tokenized::Tokens(_)))
                && !plain_no.get(i).copied().unwrap_or(false)
            {
                agg_needs[i] = true;
            }
        }
    }
    if !agg_needs.iter().any(|&n| n) {
        if let Some(reason) = interrupt.why() {
            return Err(reason);
        }
        return Ok(AggOutcome::Screened {
            survived: vec![false; tokenized.len()],
            agg_seconds: 0.0,
        });
    }
    let mut agg_spec = MarkSpec::default();
    for (&(si, pi), &eligible) in full_jobs.iter().zip(agg_eligible) {
        if !eligible {
            continue;
        }
        let Slot::Screen(plan) = &slots[si] else {
            unreachable!("a job belongs to a plan");
        };
        let mark = plan.mark(plan.passes[pi]);
        agg_spec.tags.extend(mark.tags.iter().copied());
        agg_spec.any_nonhead |= mark.any_nonhead;
    }
    let started = Instant::now();
    let m_agg = base.build_query(&agg_spec, interrupt)?;
    if m_agg.is_refused() {
        return Ok(AggOutcome::Fallback);
    }
    if m_agg.carriers() == 0 {
        return Ok(AggOutcome::Screened {
            survived: vec![false; tokenized.len()],
            agg_seconds: started.elapsed().as_secs_f64(),
        });
    }
    let mut agg_set = base.build_set(vec![m_agg]);
    let mut survived = vec![false; tokenized.len()];
    answer_blocks(
        &mut agg_set,
        &[&agg_needs],
        tokenized,
        plain_no,
        threads,
        interrupt,
        |start, block| {
            for (offset, answers) in block.into_iter().enumerate() {
                let Some(answers) = answers else { continue };
                if let Some(a) = answers[0] {
                    survived[start + offset] = !matches!(a, QueryAnswer::No);
                }
            }
        },
    )?;
    Ok(AggOutcome::Screened {
        survived,
        agg_seconds: started.elapsed().as_secs_f64(),
    })
}

/// Filters Phase 2 jobs by Phase 1's survivors, recording `No` for eliminated words and finishing zero-survivor jobs.
fn prepare_phase2_jobs(
    full_jobs: Vec<Job>,
    agg_eligible: &[bool],
    outcome: AggOutcome,
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
) -> Vec<Phase2Job> {
    let AggOutcome::Screened {
        survived,
        agg_seconds,
    } = outcome
    else {
        return full_jobs
            .into_iter()
            .map(|job| Phase2Job {
                job,
                needs_override: None,
            })
            .collect();
    };
    let agg_count = agg_eligible.iter().filter(|&&e| e).count().max(1);
    let agg_share = agg_seconds / agg_count as f64;
    let mut phase2 = Vec::with_capacity(full_jobs.len());
    for (job, &eligible) in full_jobs.into_iter().zip(agg_eligible) {
        if !eligible {
            phase2.push(Phase2Job {
                job,
                needs_override: None,
            });
            continue;
        }
        let Slot::Screen(plan) = &mut slots[job.0] else {
            unreachable!("a job belongs to a plan");
        };
        plan.run_seconds += agg_share;
        let mut any_survived = false;
        let mut filtered = vec![false; tokenized.len()];
        let pass = plan.passes[job.1];
        for (i, t) in tokenized.iter().enumerate() {
            if matches!(t, Some(Tokenized::Tokens(_))) && plan.pass_needs(pass)[i] {
                if survived[i] {
                    filtered[i] = true;
                    any_survived = true;
                } else {
                    plan.counts[job.1][1] += 1;
                    plan.answers[i] = Some(match plan.answers[i] {
                        Some(prev) => prev.or(QueryAnswer::No),
                        None => QueryAnswer::No,
                    });
                }
            }
        }
        if any_survived {
            phase2.push(Phase2Job {
                job,
                needs_override: Some(filtered),
            });
        } else {
            plan.finished += 1;
        }
    }
    phase2
}

/// Runs the full-stack passes of every plan in sets (restricted passes already ran, one stack at a time).
fn run_plans(
    session: &ScreenSession,
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    let mut full_jobs: Vec<Job> = Vec::new();
    for (si, slot) in slots.iter().enumerate() {
        if let Slot::Screen(plan) = slot {
            for (pi, pass) in plan.passes.iter().enumerate() {
                match pass {
                    Pass::Restricted => {}
                    Pass::Other | Pass::Whole | Pass::Env => full_jobs.push((si, pi)),
                }
            }
        }
    }
    if full_jobs.is_empty() {
        return Ok(());
    }
    let analyzer = session
        .analyzer
        .as_ref()
        .expect("a screen answerer has its layers");
    let caps = session.query_caps;
    let base_started = Instant::now();
    let base = QueryBase::new(&analyzer.layers, caps, interrupt)?;
    let mut build = base_started.elapsed().as_secs_f64();
    let agg_eligible: Vec<bool> = full_jobs
        .iter()
        .map(|&(si, pi)| match &slots[si] {
            Slot::Screen(plan) => is_agg_eligible(plan, plan.passes[pi]),
            Slot::Done(_) => unreachable!("a job belongs to a plan"),
        })
        .collect();
    let agg_count = agg_eligible.iter().filter(|&&e| e).count();
    #[cfg(test)]
    let skip_magg = FORCE_SKIP_MAGG.with(|f| f.get());
    #[cfg(not(test))]
    let skip_magg = false;
    let agg_outcome = if !skip_magg && agg_count >= MAGG_MIN_QUERIES {
        run_magg_phase(
            &base,
            &full_jobs,
            &agg_eligible,
            slots,
            tokenized,
            plain_no,
            threads,
            interrupt,
        )?
    } else {
        AggOutcome::Fallback
    };
    let mut phase2_jobs =
        prepare_phase2_jobs(full_jobs, &agg_eligible, agg_outcome, slots, tokenized);
    if phase2_jobs.is_empty() {
        return Ok(());
    }
    let mut members = Vec::new();
    let mut batch_jobs: Vec<Phase2Job> = Vec::new();
    let mut bytes = 0u64;
    if threads <= 1 || phase2_jobs.len() <= 1 {
        for p2job in phase2_jobs {
            let started = Instant::now();
            let member = match &slots[p2job.job.0] {
                Slot::Screen(plan) => {
                    let mark = plan.mark(plan.passes[p2job.job.1]);
                    base.build_query(mark, interrupt)?
                }
                Slot::Done(_) => unreachable!("a job belongs to a plan"),
            };
            build += started.elapsed().as_secs_f64();
            bytes += member.table_bytes();
            members.push(member);
            batch_jobs.push(p2job);
            if bytes >= SET_TABLE_BYTES {
                let started = Instant::now();
                let set = base.build_set(std::mem::take(&mut members));
                build += started.elapsed().as_secs_f64();
                run_members(
                    set,
                    &std::mem::take(&mut batch_jobs),
                    build,
                    slots,
                    tokenized,
                    plain_no,
                    threads,
                    interrupt,
                )?;
                (bytes, build) = (0, 0.0);
            }
        }
    } else {
        let marks: Vec<MarkSpec> = phase2_jobs
            .iter()
            .map(|p2| match &slots[p2.job.0] {
                Slot::Screen(plan) => plan.mark(plan.passes[p2.job.1]).clone(),
                Slot::Done(_) => unreachable!("a job belongs to a plan"),
            })
            .collect();
        let mut pos = 0usize;
        while pos < phase2_jobs.len() {
            let started = Instant::now();
            let wave = build_wave(&base, &marks, pos, bytes, threads, interrupt)?;
            build += started.elapsed().as_secs_f64();
            let wave_len = wave.len();
            for (offset, member) in wave.into_iter().enumerate() {
                let idx = pos + offset;
                bytes += member.table_bytes();
                members.push(member);
                batch_jobs.push(Phase2Job {
                    job: phase2_jobs[idx].job,
                    needs_override: std::mem::take(&mut phase2_jobs[idx].needs_override),
                });
                if bytes >= SET_TABLE_BYTES {
                    let started = Instant::now();
                    let set = base.build_set(std::mem::take(&mut members));
                    build += started.elapsed().as_secs_f64();
                    run_members(
                        set,
                        &std::mem::take(&mut batch_jobs),
                        build,
                        slots,
                        tokenized,
                        plain_no,
                        threads,
                        interrupt,
                    )?;
                    (bytes, build) = (0, 0.0);
                }
            }
            pos += wave_len;
        }
    }
    if !batch_jobs.is_empty() {
        let started = Instant::now();
        let set = base.build_set(members);
        build += started.elapsed().as_secs_f64();
        run_members(
            set,
            &batch_jobs,
            build,
            slots,
            tokenized,
            plain_no,
            threads,
            interrupt,
        )?;
    }
    Ok(())
}

/// Builds a bounded-byte wave of marked queries from `marks[pos..]` across up to `threads` workers, returning them in index order.
fn build_wave(
    base: &QueryBase<'_>,
    marks: &[MarkSpec],
    pos: usize,
    initial_bytes: u64,
    threads: usize,
    interrupt: &Interrupt,
) -> Result<Vec<pg_cascade::MarkedQuery>, InterruptReason> {
    let workers = threads.min(marks.len() - pos);
    let next = AtomicUsize::new(pos);
    let claimed_bytes = AtomicU64::new(initial_bytes);
    let results: Vec<Result<Vec<(usize, pg_cascade::MarkedQuery)>, InterruptReason>> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let (next, claimed_bytes) = (&next, &claimed_bytes);
                    scope.spawn(move || {
                        let mut mine = Vec::new();
                        loop {
                            if let Some(reason) = interrupt.why() {
                                return Err(reason);
                            }
                            if claimed_bytes.load(Ordering::Relaxed) >= SET_TABLE_BYTES {
                                break;
                            }
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            if idx >= marks.len() {
                                break;
                            }
                            let member = base.build_query(&marks[idx], interrupt)?;
                            claimed_bytes.fetch_add(member.table_bytes(), Ordering::Relaxed);
                            mine.push((idx, member));
                        }
                        Ok(mine)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
                })
                .collect()
        });
    let mut wave = Vec::new();
    for res in results {
        wave.extend(res?);
    }
    wave.sort_by_key(|(idx, _)| *idx);
    Ok(wave.into_iter().map(|(_, m)| m).collect())
}

/// Builds and runs a set over `layers` for `jobs`.
#[allow(clippy::too_many_arguments)]
fn run_set(
    layers: &[NfaLayer],
    caps: pg_cascade::QueryCaps,
    jobs: &[Phase2Job],
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    let started = Instant::now();
    let base = QueryBase::new(layers, caps, interrupt)?;
    let members = jobs
        .iter()
        .map(|p2| match &slots[p2.job.0] {
            Slot::Screen(plan) => base.build_query(plan.mark(plan.passes[p2.job.1]), interrupt),
            Slot::Done(_) => unreachable!("a job belongs to a plan"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let set = base.build_set(members);
    let build = started.elapsed().as_secs_f64();
    run_members(
        set, jobs, build, slots, tokenized, plain_no, threads, interrupt,
    )
}

/// One word's answers, per job of the set; `None` when no job needs the word.
type WordAnswers = Option<Vec<Option<QueryAnswer>>>;

/// Words a worker takes at a time, and between two asks of the interrupt.
const WORDS_PER_POLL: usize = 256;

/// Answers the words `range` on `set`, stopping with the reason when `interrupt` fires.
fn answer_words(
    set: &mut QuerySet,
    needs: &[&[bool]],
    tokenized: &[Option<Tokenized>],
    plain_no: &[bool],
    range: std::ops::Range<usize>,
    interrupt: &Interrupt,
) -> Result<Vec<WordAnswers>, InterruptReason> {
    if let Some(reason) = interrupt.why() {
        return Err(reason);
    }
    let mut wanted = vec![false; needs.len()];
    Ok(range
        .map(|i| {
            let Some(Tokenized::Tokens(tokens)) = &tokenized[i] else {
                return None;
            };
            let mut any = false;
            for (w, n) in wanted.iter_mut().zip(needs) {
                *w = n[i];
                any |= *w;
            }
            let skip_no = plain_no.get(i).copied().unwrap_or(false);
            any.then(|| set.answer_masked(tokens, |m| wanted[m], skip_no))
        })
        .collect())
}

/// Records one block of answers, the words from `start` on, into the plans of `jobs`.
fn record(slots: &mut [Slot], jobs: &[Job], start: usize, block: Vec<WordAnswers>) {
    for (offset, answers) in block.into_iter().enumerate() {
        let Some(answers) = answers else { continue };
        let i = start + offset;
        for (&(si, pi), answer) in jobs.iter().zip(answers) {
            let (Slot::Screen(plan), Some(a)) = (&mut slots[si], answer) else {
                continue;
            };
            plan.counts[pi][match a {
                QueryAnswer::Maybe => 0,
                QueryAnswer::No => 1,
                QueryAnswer::Undecided(_) => 2,
            }] += 1;
            plan.answers[i] = Some(match plan.answers[i] {
                Some(prev) => prev.or(a),
                None => a,
            });
        }
    }
}

/// Answers every word on up to `threads` workers, each on its own fork of `set`, handing each block to `on_block` as it arrives.
#[allow(clippy::too_many_arguments)]
fn answer_blocks(
    set: &mut QuerySet,
    needs: &[&[bool]],
    tokenized: &[Option<Tokenized>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
    mut on_block: impl FnMut(usize, Vec<WordAnswers>),
) -> Result<(), InterruptReason> {
    let len = tokenized.len();
    let blocks = len.div_ceil(WORDS_PER_POLL);
    let range = |block: usize| block * WORDS_PER_POLL..((block + 1) * WORDS_PER_POLL).min(len);
    let workers = threads.min(blocks);
    if workers <= 1 {
        for block in 0..blocks {
            let range = range(block);
            let start = range.start;
            let answers = answer_words(set, needs, tokenized, plain_no, range, interrupt)?;
            on_block(start, answers);
        }
        return Ok(());
    }
    let next = AtomicUsize::new(0);
    let (sender, receiver) = std::sync::mpsc::channel::<(usize, Vec<WordAnswers>)>();
    let done: Vec<(QuerySet, Option<InterruptReason>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                let mut fork = set.fork();
                let (next, sender) = (&next, sender.clone());
                scope.spawn(move || {
                    let mut stopped = None;
                    loop {
                        let block = next.fetch_add(1, Ordering::Relaxed);
                        if block >= blocks {
                            break;
                        }
                        let range = range(block);
                        let start = range.start;
                        match answer_words(&mut fork, needs, tokenized, plain_no, range, interrupt)
                        {
                            Ok(answers) => {
                                if sender.send((start, answers)).is_err() {
                                    break;
                                }
                            }
                            Err(reason) => {
                                stopped = Some(reason);
                                break;
                            }
                        }
                    }
                    (fork, stopped)
                })
            })
            .collect();
        drop(sender);
        for (start, answers) in receiver {
            on_block(start, answers);
        }
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    let mut stopped = None;
    for (fork, why) in done {
        set.absorb(&fork);
        stopped = stopped.or(why);
    }
    stopped.map_or(Ok(()), Err)
}

enum LentNeeds {
    Override,
    Main(Vec<bool>),
    Env(Vec<bool>),
}

/// Runs the words over `set`, whose queries are `jobs` in order, on up to `threads` workers (each on its own fork of `set`), and records each query's answers and counters. Each block is recorded as it arrives, so only the blocks in flight are held.
#[allow(clippy::too_many_arguments)]
fn run_members(
    mut set: QuerySet,
    jobs: &[Phase2Job],
    build: f64,
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    let started = Instant::now();
    // the plans' `needs` are read by the workers while the plans take the answers, so they are lent out for the run
    let lent_needs: Vec<LentNeeds> = jobs
        .iter()
        .map(|p2| {
            if p2.needs_override.is_some() {
                LentNeeds::Override
            } else {
                match &mut slots[p2.job.0] {
                    Slot::Screen(plan) => match plan.passes[p2.job.1] {
                        Pass::Env => LentNeeds::Env(
                            plan.env_needs.take().expect("an `env` pass has env_needs"),
                        ),
                        Pass::Restricted | Pass::Other | Pass::Whole => {
                            LentNeeds::Main(std::mem::take(&mut plan.needs))
                        }
                    },
                    Slot::Done(_) => unreachable!("a job belongs to a plan"),
                }
            }
        })
        .collect();
    let needs_refs: Vec<&[bool]> = jobs
        .iter()
        .zip(&lent_needs)
        .map(|(p2, lent)| match (p2.needs_override.as_deref(), lent) {
            (Some(ovr), _) => ovr,
            (None, LentNeeds::Main(n) | LentNeeds::Env(n)) => n.as_slice(),
            (None, LentNeeds::Override) => unreachable!("override lent without override"),
        })
        .collect();
    let plain_jobs: Vec<Job> = jobs.iter().map(|p2| p2.job).collect();
    let outcome = answer_blocks(
        &mut set,
        &needs_refs,
        tokenized,
        plain_no,
        threads,
        interrupt,
        |start, answers| record(slots, &plain_jobs, start, answers),
    );
    for (p2, lent) in jobs.iter().zip(lent_needs) {
        if let Slot::Screen(plan) = &mut slots[p2.job.0] {
            match lent {
                LentNeeds::Override => {}
                LentNeeds::Main(n) => plan.needs = n,
                LentNeeds::Env(n) => plan.env_needs = Some(n),
            }
        }
    }
    outcome?;
    let run_seconds = started.elapsed().as_secs_f64();
    let share = 1.0 / jobs.len().max(1) as f64;
    for (m, p2) in jobs.iter().enumerate() {
        let (si, pi) = p2.job;
        let Slot::Screen(plan) = &mut slots[si] else {
            continue;
        };
        let member = set.member(m);
        let stats = member.stats();
        plan.refusals[pi] = member.refusal();
        plan.carriers += member.carriers();
        plan.stats.0 += stats.preimages;
        plan.stats.1 += stats.cycle_skips;
        plan.stats.2 += stats.table_bytes;
        plan.run_seconds += run_seconds * share;
        plan.build_seconds += build * share;
        plan.finished += 1;
    }
    Ok(())
}

/// The cells and summary of a screened query.
fn finish(
    plan: Plan,
    spec: &QuerySpec,
    tokenized: &[Option<Tokenized>],
    reasons: &mut Reasons,
) -> QueryRun {
    let restricted = plan.was_restricted;
    let cells: Vec<(Cell, Option<u32>)> = tokenized
        .iter()
        .enumerate()
        .map(|(i, t)| match (fixed(t, reasons), t) {
            (Some(cell), _) => cell,
            (None, Some(Tokenized::Tokens(_))) if plan.needs[i] => cell_of(
                plan.answers[i].expect("a screened word has an answer"),
                reasons,
            ),
            (None, _) => (Cell::No, None),
        })
        .collect();
    let head_json = plan.query.head.as_ref().map(|h| {
        let named = |c: &[u64; 3]| json!({"maybe": c[0], "no": c[1], "undecided": c[2]});
        let compound_idx = plan
            .passes
            .iter()
            .position(|p| matches!(p, Pass::Restricted));
        let other_idx = plan.passes.iter().position(|p| matches!(p, Pass::Other));
        json!({
            "status": if restricted { "restricted" } else { "wide" },
            "keptRoots": h.keep.len() - h.excluded,
            "excludedRoots": h.excluded,
            "closureCapFallbacks": h.cap_fallbacks,
            "compound": if restricted {
                compound_idx.and_then(|i| plan.counts.get(i)).map(named)
            } else {
                plan.counts.first().map(named)
            },
            "other": if restricted {
                other_idx.and_then(|i| plan.counts.get(i)).map(named)
            } else {
                None
            },
        })
    });
    QueryRun {
        name: spec.name.clone(),
        resolved: plan.query,
        refusal: plan
            .refusals
            .iter()
            .flatten()
            .next()
            .map(|reason| reason.code().to_string()),
        cells: Cells::Rows(cells),
        build_seconds: plan.build_seconds,
        run_seconds: plan.run_seconds,
        carriers: plan.carriers,
        stats: Some(plan.stats),
        env_gate: plan.env_gate,
        head: head_json,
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
            build_seconds: 0.0,
            run_seconds: 0.0,
            carriers: 0,
            stats: None,
            env_gate: None,
            head: None,
        })
        .collect()
}
