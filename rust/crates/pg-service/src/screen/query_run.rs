//! The queries of a screen: per word and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use web_time::Instant;

use pg_cascade::screen::ScreenReason;
use pg_cascade::{
    with_query_screen_until, Interrupt, InterruptReason, MarkSpec, NfaLayer, QueryAnswer,
    QueryReason,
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
    /// The refusal code of the whole query: the resolver's, [`CELLS_BUDGET`], the code the session is refused with, or the reason its marked screens were refused (`budget.query-carriers`, `budget.query-build`).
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

/// Answers every query for every word; queries needing no screen keep one answer for all rows.
pub(super) fn run_queries(
    session: &ScreenSession,
    specs: &[QuerySpec],
    resolve: impl Fn(&QuerySpec) -> ResolvedQuery,
    words: &[Word],
    reasons: &mut Reasons,
    max_cell_bytes: u64,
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
    let runs = specs
        .iter()
        .map(|spec| {
            let uniform = |query: ResolvedQuery,
                           refusal: Option<&str>,
                           cell: Cell,
                           code: Option<&str>,
                           reasons: &mut Reasons| QueryRun {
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
            };
            // a stopped run answers nothing more: this query and every later one is refused with the stop, never `no`
            stopped = stopped.or_else(|| interrupt.why());
            if let Some(reason) = stopped {
                let code = stop_code(reason);
                return uniform(
                    unresolved(),
                    Some(&code),
                    Cell::Undecided,
                    Some(&code),
                    reasons,
                );
            }
            let query = resolve(spec);
            if let Some(code) = query.code {
                return uniform(query, Some(code), Cell::Undecided, Some(code), reasons);
            }
            if let Some(code) = &refused {
                return uniform(query, Some(code), Cell::Undecided, Some(code), reasons);
            }
            if query.status == MemberStatus::Absent {
                return uniform(query, None, Cell::No, None, reasons);
            }
            if let Some(code) = query.undecided {
                return uniform(query, None, Cell::Undecided, Some(code), reasons);
            }
            if cell_bytes.saturating_add(row_bytes) > max_cell_bytes {
                return uniform(
                    query,
                    Some(CELLS_BUDGET),
                    Cell::Undecided,
                    Some(CELLS_BUDGET),
                    reasons,
                );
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
            let fixed = |t: &Option<Tokenized>, reasons: &mut Reasons| match t {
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
            };
            let started = Instant::now();
            let (cells, build_seconds, run_seconds, carriers, stats, head_json, screen_refusal) = if needs
                .iter()
                .any(|n| *n)
            {
                // A compound-rule query runs its compounding rules on a stack whose `Lex` holds only the roots that can head them (#832).
                let full = &analyzer.layers;
                let restricted = query
                    .head
                    .as_ref()
                    .and_then(|h| head_class::restricted_layers(grammar, full, &h.keep));
                let passes: Vec<(&[NfaLayer], &MarkSpec)> = match (&query.head, &restricted) {
                    (Some(h), Some(stack)) => {
                        let mut v: Vec<(&[NfaLayer], &MarkSpec)> =
                            vec![(stack.as_slice(), &h.compound)];
                        if let Some(o) = &h.other {
                            v.push((full.as_slice(), o));
                        }
                        v
                    }
                    _ => vec![(full.as_slice(), &query.mark)],
                };
                let mut answers: Vec<Option<QueryAnswer>> = vec![None; tokenized.len()];
                let (mut run_seconds, mut carriers) = (0.0, 0);
                let mut screen_refusal: Option<QueryReason> = None;
                let mut halted: Option<InterruptReason> = None;
                let mut sum = (0u64, 0u64, 0u64);
                let mut pass_counts = Vec::new();
                for (layers, mark) in &passes {
                    let built = with_query_screen_until(layers, mark, session.query_caps, interrupt, |screen| {
                        screen_refusal = screen_refusal.or(screen.refusal());
                        let run_started = Instant::now();
                        let mut counts = [0u64; 3];
                        for (i, t) in tokenized.iter().enumerate() {
                            if i % WORDS_PER_POLL == 0 {
                                if let Some(reason) = interrupt.why() {
                                    halted = Some(reason);
                                    break;
                                }
                            }
                            if let (None, Some(Tokenized::Tokens(tokens))) = (fixed(t, reasons), t)
                            {
                                if needs[i] {
                                    let a = screen.answer(tokens);
                                    counts[match a {
                                        QueryAnswer::Maybe => 0,
                                        QueryAnswer::No => 1,
                                        QueryAnswer::Undecided(_) => 2,
                                    }] += 1;
                                    answers[i] = Some(match answers[i] {
                                        Some(prev) => prev.or(a),
                                        None => a,
                                    });
                                }
                            }
                        }
                        let stats = screen.stats();
                        run_seconds += run_started.elapsed().as_secs_f64();
                        carriers += screen.carriers();
                        sum.0 += stats.preimages;
                        sum.1 += stats.cycle_skips;
                        sum.2 += stats.table_bytes;
                        counts
                    });
                    match built {
                        Ok(counts) if halted.is_none() => pass_counts.push(counts),
                        Ok(_) => break,
                        Err(reason) => {
                            halted = Some(reason);
                            break;
                        }
                    }
                }
                if let Some(reason) = halted {
                    stopped = Some(reason);
                    let code = stop_code(reason);
                    return uniform(query, Some(&code), Cell::Undecided, Some(&code), reasons);
                }
                let build_seconds = started.elapsed().as_secs_f64() - run_seconds;
                let cells: Vec<(Cell, Option<u32>)> = tokenized
                    .iter()
                    .enumerate()
                    .map(|(i, t)| match (fixed(t, reasons), t) {
                        (Some(cell), _) => cell,
                        (None, Some(Tokenized::Tokens(_))) if needs[i] => {
                            cell_of(answers[i].expect("a screened word has an answer"), reasons)
                        }
                        (None, _) => (Cell::No, None),
                    })
                    .collect();
                let head_json = query.head.as_ref().map(|h| {
                    let named = |c: &[u64; 3]| json!({"maybe": c[0], "no": c[1], "undecided": c[2]});
                    json!({
                        "status": if restricted.is_some() { "restricted" } else { "wide" },
                        "keptRoots": h.keep.len() - h.excluded,
                        "excludedRoots": h.excluded,
                        "closureCapFallbacks": h.cap_fallbacks,
                        "compound": pass_counts.first().map(named),
                        "other": if restricted.is_some() { pass_counts.get(1).map(named) } else { None },
                    })
                });
                (cells, build_seconds, run_seconds, carriers, Some(sum), head_json, screen_refusal)
            } else {
                let cells = tokenized
                    .iter()
                    .map(|t| fixed(t, reasons).unwrap_or((Cell::No, None)))
                    .collect();
                (cells, 0.0, started.elapsed().as_secs_f64(), 0, None, None, None)
            };
            QueryRun {
                name: spec.name.clone(),
                resolved: query,
                refusal: screen_refusal.map(|reason| reason.code().to_string()),
                cells: Cells::Rows(cells),
                build_seconds,
                run_seconds,
                carriers,
                stats,
                env_gate,
                head: head_json,
            }
        })
        .collect();
    (runs, stopped)
}

/// Words a query answers between two asks of the interrupt.
const WORDS_PER_POLL: usize = 256;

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
