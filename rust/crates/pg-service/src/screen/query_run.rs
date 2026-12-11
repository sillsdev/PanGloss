//! The queries of a screen: per word and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use std::sync::atomic::{AtomicUsize, Ordering};

use web_time::Instant;

use pg_cascade::screen::ScreenReason;
use pg_cascade::{
    build_marked_query, Interrupt, InterruptReason, MarkSpec, NfaLayer, QueryAnswer, QueryReason,
    QuerySet,
};
use pg_foma::cascade_intersect::head_class;
use pg_foma::cascade_intersect::query::{MemberStatus, QuerySpec, ResolvedQuery};
use pg_foma::env_witness::WitnessIndex;
use pg_grammar::model::Grammar;
use serde_json::{json, Value};

use super::outcome::Tokenized;
use super::run::BLOCK;
use super::{Answerer, ScreenSession, Word};

/// Accounted bytes of answers one run keeps across its queries (twelve per row and query); a query that would pass it is refused with [`CELLS_BUDGET`], never answered `no`.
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
        Some(Tokenized::InvalidShape) => Some((Cell::No, None)),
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
    /// The whole query on the full stack.
    Whole,
}

/// A query that needs the screen: what to run and what came out.
struct Plan {
    spec_index: usize,
    query: ResolvedQuery,
    env_gate: Option<Value>,
    needs: Vec<bool>,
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
        match (pass, &self.query.head) {
            (Pass::Restricted, Some(h)) => &h.compound,
            (Pass::Other, Some(h)) => h.other.as_ref().expect("an `other` pass has a mark"),
            _ => &self.query.mark,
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
        let mut needs = vec![true; tokenized.len()];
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
                                needs[i] = false;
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
        if !needs.iter().any(|n| *n) {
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
        // A compound-rule query runs its compounding rules on a stack whose `Lex` holds only the roots that can head them (#832).
        let restricted = query
            .head
            .as_ref()
            .and_then(|h| head_class::restricted_layers(grammar, &analyzer.layers, &h.keep));
        let passes = match (&query.head, &restricted) {
            (Some(h), Some(_)) => {
                let mut v = vec![Pass::Restricted];
                if h.other.is_some() {
                    v.push(Pass::Other);
                }
                v
            }
            _ => vec![Pass::Whole],
        };
        slots.push(Slot::Screen(Box::new(Plan {
            spec_index,
            query,
            env_gate,
            needs,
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
            let job = (slots.len() - 1, 0);
            if let Err(reason) = run_set(
                &layers,
                session.query_caps,
                &[job],
                &mut slots,
                &tokenized,
                threads,
                interrupt,
            ) {
                stopped = Some(reason);
            }
        }
    }
    if stopped.is_none() {
        if let Err(reason) = run_plans(session, &mut slots, &tokenized, threads, interrupt) {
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

/// A job: one pass of one plan.
type Job = (usize, usize);

/// Runs the full-stack passes of every plan in sets (restricted passes already ran, one stack at a time).
fn run_plans(
    session: &ScreenSession,
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    if !slots.iter().any(|slot| matches!(slot, Slot::Screen(_))) {
        return Ok(());
    }
    let analyzer = session
        .analyzer
        .as_ref()
        .expect("a screen answerer has its layers");
    let caps = session.query_caps;
    let mut full_jobs: Vec<Job> = Vec::new();
    for (si, slot) in slots.iter().enumerate() {
        if let Slot::Screen(plan) = slot {
            for (pi, pass) in plan.passes.iter().enumerate() {
                match pass {
                    Pass::Restricted => {}
                    Pass::Other | Pass::Whole => full_jobs.push((si, pi)),
                }
            }
        }
    }
    let mut members = Vec::new();
    let mut jobs: Vec<Job> = Vec::new();
    let mut bytes = 0u64;
    let mut build = 0.0;
    for job in full_jobs {
        let started = Instant::now();
        let member = match &slots[job.0] {
            Slot::Screen(plan) => {
                let mark = plan.mark(plan.passes[job.1]);
                build_marked_query(&analyzer.layers, mark, caps, interrupt)?
            }
            Slot::Done(_) => unreachable!("a job belongs to a plan"),
        };
        build += started.elapsed().as_secs_f64();
        bytes += member.table_bytes();
        members.push(member);
        jobs.push(job);
        if bytes >= SET_TABLE_BYTES {
            let started = Instant::now();
            let set = QuerySet::new(&analyzer.layers, caps, std::mem::take(&mut members));
            build += started.elapsed().as_secs_f64();
            run_members(
                set,
                &std::mem::take(&mut jobs),
                build,
                slots,
                tokenized,
                threads,
                interrupt,
            )?;
            (bytes, build) = (0, 0.0);
        }
    }
    if !jobs.is_empty() {
        let started = Instant::now();
        let set = QuerySet::new(&analyzer.layers, caps, members);
        build += started.elapsed().as_secs_f64();
        run_members(set, &jobs, build, slots, tokenized, threads, interrupt)?;
    }
    Ok(())
}

/// Builds and runs a set over `layers` for `jobs`.
fn run_set(
    layers: &[NfaLayer],
    caps: pg_cascade::QueryCaps,
    jobs: &[Job],
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    let started = Instant::now();
    let members = jobs
        .iter()
        .map(|&(si, pi)| match &slots[si] {
            Slot::Screen(plan) => {
                build_marked_query(layers, plan.mark(plan.passes[pi]), caps, interrupt)
            }
            Slot::Done(_) => unreachable!("a job belongs to a plan"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    let set = QuerySet::new(layers, caps, members);
    let build = started.elapsed().as_secs_f64();
    run_members(set, jobs, build, slots, tokenized, threads, interrupt)
}

/// One word's answers, per job of the set; `None` when no job needs the word.
type WordAnswers = Option<Vec<Option<QueryAnswer>>>;

/// One worker's finished blocks (block number, answers), its fork of the set, and why it stopped.
type WorkerDone = (
    Vec<(usize, Vec<WordAnswers>)>,
    QuerySet,
    Option<InterruptReason>,
);

/// Answers the words `range` on `set`, stopping with the reason when `interrupt` fires.
fn answer_words(
    set: &mut QuerySet,
    needs: &[&[bool]],
    tokenized: &[Option<Tokenized>],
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
            any.then(|| set.answer(tokens, |m| wanted[m]))
        })
        .collect())
}

/// Runs the words over `set`, whose queries are `jobs` in order, on up to `threads` workers (each on its own fork of `set`; the answers keep input order), and records each query's answers and counters.
#[allow(clippy::too_many_arguments)]
fn run_members(
    mut set: QuerySet,
    jobs: &[Job],
    build: f64,
    slots: &mut [Slot],
    tokenized: &[Option<Tokenized>],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    let started = Instant::now();
    let results: Vec<WordAnswers> = {
        let needs: Vec<&[bool]> = jobs
            .iter()
            .map(|&(si, _)| match &slots[si] {
                Slot::Screen(plan) => plan.needs.as_slice(),
                Slot::Done(_) => unreachable!("a job belongs to a plan"),
            })
            .collect();
        let blocks = tokenized.len().div_ceil(BLOCK);
        let workers = threads.min(blocks);
        if workers <= 1 {
            let mut all = Vec::with_capacity(tokenized.len());
            for start in (0..tokenized.len()).step_by(BLOCK) {
                let end = (start + BLOCK).min(tokenized.len());
                all.extend(answer_words(
                    &mut set,
                    &needs,
                    tokenized,
                    start..end,
                    interrupt,
                )?);
            }
            all
        } else {
            let next = AtomicUsize::new(0);
            let done: Vec<WorkerDone> = std::thread::scope(|scope| {
                let handles: Vec<_> = (0..workers)
                    .map(|_| {
                        let mut fork = set.fork();
                        let (next, needs) = (&next, &needs);
                        scope.spawn(move || {
                            let mut mine = Vec::new();
                            let mut stopped = None;
                            loop {
                                let block = next.fetch_add(1, Ordering::Relaxed);
                                if block >= blocks {
                                    break;
                                }
                                let start = block * BLOCK;
                                let end = (start + BLOCK).min(tokenized.len());
                                match answer_words(
                                    &mut fork,
                                    needs,
                                    tokenized,
                                    start..end,
                                    interrupt,
                                ) {
                                    Ok(answers) => mine.push((block, answers)),
                                    Err(reason) => {
                                        stopped = Some(reason);
                                        break;
                                    }
                                }
                            }
                            (mine, fork, stopped)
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
            let mut by_block = Vec::with_capacity(blocks);
            let mut stopped = None;
            for (mine, fork, why) in done {
                set.absorb(&fork);
                by_block.extend(mine);
                stopped = stopped.or(why);
            }
            if let Some(reason) = stopped {
                return Err(reason);
            }
            by_block.sort_by_key(|(block, _)| *block);
            by_block.into_iter().flat_map(|(_, a)| a).collect()
        }
    };
    let run_seconds = started.elapsed().as_secs_f64();
    for (i, answers) in results.into_iter().enumerate() {
        let Some(answers) = answers else { continue };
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
    let share = 1.0 / jobs.len().max(1) as f64;
    for (m, &(si, pi)) in jobs.iter().enumerate() {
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
        json!({
            "status": if restricted { "restricted" } else { "wide" },
            "keptRoots": h.keep.len() - h.excluded,
            "excludedRoots": h.excluded,
            "closureCapFallbacks": h.cap_fallbacks,
            "compound": plan.counts.first().map(named),
            "other": if restricted { plan.counts.get(1).map(named) } else { None },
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
