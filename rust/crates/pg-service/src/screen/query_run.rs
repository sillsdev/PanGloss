//! The queries of a screen: per word and named query, `maybe`, `no` or `undecided` (docs/formats/screen.md).

use std::sync::{Arc, Mutex, Weak};

use pg_cascade::query_engine::{
    BitSet, FullPassJob, QueryEngine, QueryEngineConfig, QueryPass, QueryState,
};
use pg_cascade::screen::ScreenReason;
use pg_cascade::{
    Interrupt, InterruptReason, MarkSpec, QueryAnswer, QueryBase, QueryReason, QuerySet,
};
use pg_foma::cascade_intersect::head_class;
use pg_foma::cascade_intersect::query::{MemberStatus, QuerySpec, ResolvedQuery};
use pg_foma::env_witness::{CompiledEnv, WitnessIndex};
use pg_grammar::model::Grammar;
use serde_json::{json, Value};
use web_time::Instant;

use super::outcome::{Tokenized, SUPPLIED_ROOTS};
use super::{Answerer, ScreenSession, Word};

/// Accounted bytes per per-row answer slot (`Option<QueryAnswer>` is niche-packed into 1 byte).
pub(super) const CELL_BYTES: usize = std::mem::size_of::<Option<QueryAnswer>>();
const _: () = assert!(CELL_BYTES == 1);

/// Accounted bytes of answers one run keeps across its queries (1 byte per row and query); a query that would pass it is refused with `CELLS_BUDGET`, never answered `no`.
pub(super) const MAX_CELL_BYTES: u64 = 1 << 30;

/// The refusal code of a query the answer budget cannot hold.
pub(super) const CELLS_BUDGET: &str = "budget.query-answers";

/// The refusal code of every query on a screen that keeps the guessed-root overlay: the query cascade has no layer for a guessed root.
pub(super) const GUESS_QUERY_REFUSAL: &str = super::guess::PATTERN_ROOT_REFUSAL;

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
    /// Pass-level refusal reason for `Cells::Answers` queries, used when expanding settled rows.
    pub(super) refusal_reason: Option<pg_cascade::QueryReason>,
    pub(super) cells: Cells,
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
    /// Times this thread has built a `PreparedQuery` on a cache miss.
    pub(crate) static PREPARED_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Times this thread has reused a cached `PreparedQuery`.
    pub(crate) static PREPARED_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Times this thread declined to retain a `PreparedQuery` because it exceeded the byte cap.
    pub(crate) static PREPARED_SKIPPED_CAP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Times this thread compiled `env_gate` environments for a `PreparedQuery`.
    pub(crate) static ENV_GATE_COMPILES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Hard retained-byte cap for one grammar slot's `PreparedQueryCache` (1 MiB standing policy).
pub(crate) const MAX_PREPARED_QUERY_BYTES: u64 = 1024 * 1024;

/// Key identifying a cached prepared query screen for one grammar slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PreparedQueryKey {
    pub(crate) lexicon_revision: pg_lexicon::Revision,
    pub(crate) added_stems: bool,
    pub(crate) universe: Option<u32>,
    pub(crate) specs: Vec<QuerySpec>,
}

/// Mutex-guarded slot holding a grammar's cached `PreparedQueryCache` and an invalidation generation counter.
#[derive(Default)]
pub(crate) struct PreparedQuerySlot {
    generation: u64,
    entry: Option<PreparedQueryCache>,
}

impl PreparedQuerySlot {
    /// Clears any cached prepared query and bumps the generation so in-flight builds cannot resurrect stale entries.
    pub(crate) fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.entry = None;
    }

    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.entry.is_none()
    }

    #[cfg(test)]
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}

/// Cached prepared query artifact scoped to one grammar slot's `ScreenSession`.
pub(crate) struct PreparedQueryCache {
    grammar: Weak<Grammar>,
    analyzer: Option<Weak<pg_cascade::CascadeLayers>>,
    table_limit: u64,
    key: PreparedQueryKey,
    prepared: PreparedQuery,
}

impl PreparedQueryCache {
    fn matches(&self, screen: &ScreenSession, key: &PreparedQueryKey, table_limit: u64) -> bool {
        if self.table_limit != table_limit || self.key != *key {
            return false;
        }
        let same_grammar = self
            .grammar
            .upgrade()
            .is_some_and(|g| Arc::ptr_eq(&g, &screen.grammar));
        let same_analyzer = match (&self.analyzer, screen.analyzer.get()) {
            (None, None) => true,
            (Some(w), Some(a)) => w.upgrade().is_some_and(|l| Arc::ptr_eq(&l, a)),
            _ => false,
        };
        same_grammar && same_analyzer
    }
}

/// One resolved, pre-built `QuerySpec` whose `QuerySet`s are forked per word chunk.
struct PreparedQuery {
    spec_name: String,
    resolved: Arc<ResolvedQuery>,
    witness: Option<Arc<Result<WitnessIndex, String>>>,
    compiled_envs: Option<Arc<Vec<CompiledEnv>>>,
    restricted_set: Option<QuerySet>,
    /// Full-stack `QuerySet` batches paired with their `pass_kinds` indices, bounded by `query_table_bytes`.
    full_sets: Vec<(Vec<usize>, QuerySet)>,
    pass_kinds: Vec<Pass>,
    was_restricted: bool,
    uniform: Option<(Option<String>, Cell, Option<String>)>,
    build_seconds: f64,
}

impl PreparedQuery {
    fn has_env_pass(&self) -> bool {
        self.pass_kinds.iter().any(|k| matches!(k, Pass::Env))
    }

    /// Retained heap bytes across non-shared `QuerySet` tables, `WitnessIndex`, and compiled `env_gate` envs.
    fn retained_bytes(&self, shared: Option<&pg_cascade::screen::SharedTables>) -> u64 {
        let sets = self
            .restricted_set
            .iter()
            .chain(self.full_sets.iter().map(|(_, s)| s));
        let unique_tables = QuerySet::unique_table_bytes_across(shared, sets);
        let witness = self
            .witness
            .as_deref()
            .and_then(|res| res.as_ref().ok())
            .map_or(0, |w| w.estimated_bytes() as u64);
        let compiled_envs: u64 = self.compiled_envs.as_deref().map_or(0, |envs| {
            envs.iter()
                .map(|env| env.estimated_bytes() as u64)
                .fold(0u64, u64::saturating_add)
        });
        unique_tables
            .saturating_add(witness)
            .saturating_add(compiled_envs)
    }

    /// Clones lightweight handles and forks `QuerySet`s so callers run unlocked.
    fn fork(&self, build_seconds: f64) -> Self {
        Self {
            spec_name: self.spec_name.clone(),
            resolved: Arc::clone(&self.resolved),
            witness: self.witness.as_ref().map(Arc::clone),
            compiled_envs: self.compiled_envs.as_ref().map(Arc::clone),
            restricted_set: self.restricted_set.as_ref().map(QuerySet::fork),
            full_sets: self
                .full_sets
                .iter()
                .map(|(idxs, s)| (idxs.clone(), s.fork()))
                .collect(),
            pass_kinds: self.pass_kinds.clone(),
            was_restricted: self.was_restricted,
            uniform: self.uniform.clone(),
            build_seconds,
        }
    }

    /// Builds one reusable prepared query; `Err` returns the interrupt stop without caching.
    #[allow(clippy::too_many_arguments)]
    fn build(
        session: &ScreenSession,
        spec: &QuerySpec,
        resolve: impl Fn(&QuerySpec) -> ResolvedQuery,
        extra_top: Option<&pg_cascade::NfaLayer>,
        words: &[Word],
        tokenized: &[Option<Tokenized>],
        table_limit: u64,
        interrupt: &Interrupt,
    ) -> Result<(Self, EnvGateResult), InterruptReason> {
        let started = Instant::now();
        if let Some(reason) = interrupt.why() {
            return Err(reason);
        }
        let query = resolve(spec);
        let refused = match &session.answerer {
            Answerer::Refused(code) => Some(code.clone()),
            Answerer::Screen(_) if session.guess_overlay => Some(GUESS_QUERY_REFUSAL.to_string()),
            Answerer::Screen(_) => None,
        };
        let uniform = if let Some(code) = query.code {
            Some((
                Some(code.to_string()),
                Cell::Undecided,
                Some(code.to_string()),
            ))
        } else if let Some(code) = refused {
            Some((Some(code.clone()), Cell::Undecided, Some(code)))
        } else if query.status == MemberStatus::Absent {
            Some((None, Cell::No, None))
        } else {
            query
                .undecided
                .map(|code| (None, Cell::Undecided, Some(code.to_string())))
        };
        if uniform.is_some() {
            let empty_gate = (None, BitSet::filled(tokenized.len(), true), None);
            return Ok((
                Self {
                    spec_name: spec.name.clone(),
                    resolved: Arc::new(query),
                    witness: None,
                    compiled_envs: None,
                    restricted_set: None,
                    full_sets: Vec::new(),
                    pass_kinds: Vec::new(),
                    was_restricted: false,
                    uniform,
                    build_seconds: 0.0,
                },
                empty_gate,
            ));
        }
        let analyzer = session
            .analyzer
            .get()
            .expect("a screen answerer has its layers");
        let grammar: &Grammar = &session.grammar;
        let witness = query
            .env_gate
            .as_ref()
            .map(|_| Arc::new(WitnessIndex::build(grammar)));
        let compiled_envs = compile_env_gate(grammar, &query, witness.as_deref());
        let gate_result = eval_env_gate(
            &query,
            witness.as_deref(),
            compiled_envs.as_deref().map(Vec::as_slice),
            words,
            tokenized,
        );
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
        if gate_result.2.is_some() {
            pass_kinds.push(Pass::Env);
        }
        let shared = session.shared_tables();
        let restricted_set = if let Some(layers) = restricted.as_ref() {
            let base = QueryBase::new_with_shared(
                layers,
                extra_top,
                shared.clone(),
                session.query_caps,
                interrupt,
            )?;
            let member = base.build_query(&mark_for(Pass::Restricted, &query), interrupt)?;
            Some(base.build_set(vec![member]))
        } else {
            None
        };
        let full_jobs: Vec<(usize, MarkSpec)> = pass_kinds
            .iter()
            .enumerate()
            .filter(|(_, k)| !matches!(k, Pass::Restricted))
            .map(|(idx, &k)| (idx, mark_for(k, &query)))
            .collect();
        let mut full_sets = Vec::new();
        if !full_jobs.is_empty() {
            let base = QueryBase::new_with_shared(
                &analyzer.layers,
                extra_top,
                shared,
                session.query_caps,
                interrupt,
            )?;
            let mut batch_indices = Vec::new();
            let mut batch_members = Vec::new();
            let mut bytes = 0u64;
            for (pass_idx, mark) in &full_jobs {
                let member = base.build_query(mark, interrupt)?;
                // Conservative sum of each member's distinct table bytes; never under-counts.
                bytes = bytes.saturating_add(member.table_bytes());
                batch_indices.push(*pass_idx);
                batch_members.push(member);
                if bytes >= table_limit {
                    full_sets.push((
                        std::mem::take(&mut batch_indices),
                        base.build_set(std::mem::take(&mut batch_members)),
                    ));
                    bytes = 0;
                }
            }
            if !batch_members.is_empty() {
                full_sets.push((batch_indices, base.build_set(batch_members)));
            }
        }
        Ok((
            Self {
                spec_name: spec.name.clone(),
                resolved: Arc::new(query),
                witness,
                compiled_envs,
                restricted_set,
                full_sets,
                pass_kinds,
                was_restricted: restricted.is_some(),
                uniform: None,
                build_seconds: started.elapsed().as_secs_f64(),
            },
            gate_result,
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn run(
        mut self,
        spec: &QuerySpec,
        words: &[Word],
        tokenized: &[Option<Tokenized>],
        gate_result: EnvGateResult,
        plain_no: &[bool],
        reasons: &mut Reasons,
        max_cell_bytes: u64,
        interrupt: &Interrupt,
    ) -> (QueryRun, Option<InterruptReason>) {
        if let Some((refusal, cell, code)) = self.uniform {
            let run = QueryRun {
                name: self.spec_name,
                resolved: (*self.resolved).clone(),
                refusal,
                refusal_reason: None,
                cells: Cells::All(cell, code.as_deref().map(|c| reasons.id(c))),
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate: None,
                head: None,
            };
            return (run, None);
        }
        let row_bytes = (words.len() as u64).saturating_mul(CELL_BYTES as u64);
        if row_bytes > max_cell_bytes {
            let run = QueryRun {
                name: self.spec_name,
                resolved: (*self.resolved).clone(),
                refusal: Some(CELLS_BUDGET.to_string()),
                refusal_reason: None,
                cells: Cells::All(Cell::Undecided, Some(reasons.id(CELLS_BUDGET))),
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate: None,
                head: None,
            };
            return (run, None);
        }
        let word_tokens: Vec<Option<&[u32]>> = tokenized
            .iter()
            .map(|t| match t.as_ref() {
                Some(Tokenized::Tokens(tokens)) => Some(tokens.as_slice()),
                _ => None,
            })
            .collect();
        let (env_gate, gate_needs, env_needs) = gate_result;
        let is_env_split = self.resolved.env_split.is_some();
        if !is_env_split && !gate_needs.any() {
            let answers = tokenized
                .iter()
                .map(|t| Some(fixed_answer(t).unwrap_or(QueryAnswer::No)))
                .collect();
            let run = QueryRun {
                name: self.spec_name,
                resolved: (*self.resolved).clone(),
                refusal: None,
                refusal_reason: None,
                cells: Cells::Answers(answers),
                build_seconds: 0.0,
                run_seconds: 0.0,
                carriers: 0,
                stats: None,
                env_gate,
                head: None,
            };
            return (run, None);
        }
        let needs = if is_env_split {
            BitSet::filled(tokenized.len(), true)
        } else {
            gate_needs
        };
        let active_env_needs = env_needs;
        let passes: Vec<(Pass, QueryPass)> = self
            .pass_kinds
            .iter()
            .copied()
            .filter_map(|kind| {
                let pass_needs = match kind {
                    Pass::Env => active_env_needs.clone()?,
                    Pass::Restricted | Pass::Other | Pass::Whole => needs.clone(),
                };
                Some((
                    kind,
                    QueryPass {
                        mark: mark_for(kind, &self.resolved),
                        needs: pass_needs,
                    },
                ))
            })
            .collect();
        let mut state = QueryState::new(tokenized.len(), passes.len());
        let mut stopped = None;
        let run_started = Instant::now();
        if let Some(set) = self.restricted_set.as_mut() {
            let active = [(0usize, 0usize, &passes[0].1.needs)];
            if let Err(reason) =
                run_set_serial(set, &active, &mut state, &word_tokens, plain_no, interrupt)
            {
                stopped = Some(reason);
            } else {
                record_set_stats(set, &[(0, 0)], self.build_seconds, &mut state);
            }
        }
        if stopped.is_none() {
            for (batch_indices, set) in &mut self.full_sets {
                let active: Vec<(usize, usize, &BitSet)> = batch_indices
                    .iter()
                    .enumerate()
                    .filter_map(|(member_idx, &pass_idx)| {
                        let pass = passes.get(pass_idx)?;
                        Some((member_idx, pass_idx, &pass.1.needs))
                    })
                    .collect();
                if active.is_empty() {
                    continue;
                }
                if let Err(reason) =
                    run_set_serial(set, &active, &mut state, &word_tokens, plain_no, interrupt)
                {
                    stopped = Some(reason);
                    break;
                }
                let stat_pairs: Vec<(usize, usize)> =
                    active.iter().map(|&(m, p, _)| (m, p)).collect();
                record_set_stats(set, &stat_pairs, self.build_seconds, &mut state);
            }
        }
        state.run_seconds = run_started.elapsed().as_secs_f64();
        let query = (*self.resolved).clone();
        if let Some(reason) = stopped {
            return (refused_by_stop(spec, query, reason, reasons), Some(reason));
        }
        let plan = PlanInputs {
            spec_index: 0,
            query,
            env_gate,
            needs,
            was_restricted: self.was_restricted,
            passes,
        };
        (finish(plan, state, spec, tokenized), None)
    }
}

type EnvGateResult = (Option<Value>, BitSet, Option<BitSet>);

fn compile_env_gate(
    grammar: &Grammar,
    query: &ResolvedQuery,
    witness: Option<&Result<WitnessIndex, String>>,
) -> Option<Arc<Vec<CompiledEnv>>> {
    let gate = query.env_gate.as_ref()?;
    let Some(Ok(index)) = witness else {
        return None;
    };
    if !index.informative() {
        return None;
    }
    #[cfg(test)]
    ENV_GATE_COMPILES.with(|c| c.set(c.get() + 1));
    Some(Arc::new(
        gate.envs
            .iter()
            .map(|e| index.compile(grammar, e))
            .collect(),
    ))
}

/// Evaluates `env_gate` over `tokenized` using precompiled environments, returning `(env_gate_json, gate_needs, env_needs)`.
fn eval_env_gate(
    query: &ResolvedQuery,
    witness: Option<&Result<WitnessIndex, String>>,
    compiled_envs: Option<&[CompiledEnv]>,
    words: &[Word],
    tokenized: &[Option<Tokenized>],
) -> EnvGateResult {
    let mut env_gate = None;
    let mut gate_needs = BitSet::filled(tokenized.len(), true);
    if let Some(gate) = &query.env_gate {
        match witness {
            Some(Ok(index)) if index.informative() => {
                let compiled = compiled_envs.expect("compiled envs built for informative witness");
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
            Some(Ok(_)) => {
                env_gate = Some(json!({
                    "status": "unavailable",
                    "reason": "construct.morphology-rows",
                }));
            }
            Some(Err(reason)) => {
                env_gate = Some(json!({"status": "unavailable", "reason": reason}));
            }
            None => {}
        }
    } else if let Some(why) = query.env_gate_wide {
        env_gate = Some(json!({"status": "wide", "reason": why}));
    }
    let env_needs = if query.env_split.is_some() {
        let has_tokens = tokenized
            .iter()
            .enumerate()
            .any(|(i, t)| gate_needs.get(i) && matches!(t, Some(Tokenized::Tokens(_))));
        has_tokens.then(|| gate_needs.clone())
    } else {
        None
    };
    (env_gate, gate_needs, env_needs)
}

fn run_set_serial(
    set: &mut QuerySet,
    active: &[(usize, usize, &BitSet)],
    state: &mut QueryState,
    word_tokens: &[Option<&[u32]>],
    plain_no: &[bool],
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    // Size to `set.len()` so skipped members (e.g. `Pass::Env` when eliminated) stay masked `false`.
    let mut wanted = vec![false; set.len()];
    for (i, tokens) in word_tokens.iter().enumerate() {
        if i % 64 == 0 {
            if let Some(reason) = interrupt.why() {
                return Err(reason);
            }
        }
        let Some(tokens) = tokens else { continue };
        let mut any = false;
        for &(member_idx, _, needs) in active {
            let want = needs.get(i);
            wanted[member_idx] = want;
            any |= want;
        }
        if !any {
            continue;
        }
        let skip_no = plain_no.get(i).copied().unwrap_or(false);
        let answers = set.answer_masked(tokens, |m| wanted[m], skip_no);
        for &(member_idx, pass_idx, _) in active {
            let Some(a) = answers[member_idx] else {
                continue;
            };
            state.pass_counts[pass_idx][match a {
                QueryAnswer::Maybe => 0,
                QueryAnswer::No => 1,
                QueryAnswer::Undecided(_) => 2,
            }] += 1;
            state.answers[i] = Some(match state.answers[i] {
                Some(prev) => prev.or(a),
                None => a,
            });
        }
    }
    Ok(())
}

fn record_set_stats(
    set: &QuerySet,
    active: &[(usize, usize)],
    build_seconds: f64,
    state: &mut QueryState,
) {
    let total = state.pass_counts.len().max(1) as f64;
    for &(member_idx, pass_idx) in active {
        let member = set.member(member_idx);
        let stats = member.stats();
        state.pass_refusals[pass_idx] = member.refusal();
        state.carriers += member.carriers();
        state.preimages += stats.preimages;
        state.cycle_skips += stats.cycle_skips;
        state.table_bytes += stats.table_bytes;
        state.build_seconds += build_seconds / total;
        state.finished_passes += 1;
    }
}

/// Runs a single-spec query reusing the slot's cached `PreparedQuery` when the key matches.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_queries_cached(
    screen: &ScreenSession,
    key: &PreparedQueryKey,
    cache: &Mutex<PreparedQuerySlot>,
    resolve: impl Fn(&QuerySpec) -> ResolvedQuery,
    extra_top: Option<&pg_cascade::NfaLayer>,
    words: &[Word],
    plain_no: &[bool],
    reasons: &mut Reasons,
    max_cell_bytes: u64,
    interrupt: &Interrupt,
) -> (Vec<QueryRun>, Option<InterruptReason>) {
    if key.specs.len() != 1 {
        return run_queries_with_extra(
            screen,
            &key.specs,
            resolve,
            extra_top,
            words,
            plain_no,
            reasons,
            max_cell_bytes,
            1,
            interrupt,
        );
    }
    let tokenized: Vec<Option<Tokenized>> = words
        .iter()
        .map(|w| session_tokenize(screen, &w.wordform))
        .collect();
    let table_limit = screen
        .query_table_bytes
        .load(std::sync::atomic::Ordering::Relaxed) as u64;
    let retain_limit = MAX_PREPARED_QUERY_BYTES.min(table_limit);
    let (start_gen, cached_hit) = {
        let guard = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let hit = guard.entry.as_ref().and_then(|entry| {
            entry
                .matches(screen, key, table_limit)
                .then(|| entry.prepared.fork(0.0))
        });
        (guard.generation, hit)
    };
    let (prepared, gate_result) = if let Some(forked) = cached_hit {
        // Run `eval_env_gate` outside the cache lock and reuse its result in `PreparedQuery::run`.
        let gate_result = eval_env_gate(
            &forked.resolved,
            forked.witness.as_deref(),
            forked.compiled_envs.as_deref().map(Vec::as_slice),
            words,
            &tokenized,
        );
        if gate_result.2.is_some() && !forked.has_env_pass() {
            (None, None)
        } else {
            #[cfg(test)]
            PREPARED_HITS.with(|c| c.set(c.get() + 1));
            (Some(forked), Some(gate_result))
        }
    } else {
        (None, None)
    };
    let (prepared, gate_result) = match (prepared, gate_result) {
        (Some(p), Some(g)) => (p, g),
        _ => {
            let (built, built_gate) = match PreparedQuery::build(
                screen,
                &key.specs[0],
                resolve,
                extra_top,
                words,
                &tokenized,
                table_limit,
                interrupt,
            ) {
                Ok(pair) => pair,
                Err(reason) => return (stopped_runs(&key.specs, reason, reasons), Some(reason)),
            };
            #[cfg(test)]
            PREPARED_BUILDS.with(|c| c.set(c.get() + 1));
            let shared = screen.shared_tables();
            let mut guard = cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if guard.generation != start_gen {
                (built, built_gate)
            } else if built.retained_bytes(shared.as_deref()) <= retain_limit {
                let run_copy = built.fork(built.build_seconds);
                guard.entry = Some(PreparedQueryCache {
                    grammar: Arc::downgrade(&screen.grammar),
                    analyzer: screen.analyzer.get().map(Arc::downgrade),
                    table_limit,
                    key: key.clone(),
                    prepared: built,
                });
                (run_copy, built_gate)
            } else {
                #[cfg(test)]
                PREPARED_SKIPPED_CAP.with(|c| c.set(c.get() + 1));
                guard.entry = None;
                (built, built_gate)
            }
        }
    };
    let (run, stopped) = prepared.run(
        &key.specs[0],
        words,
        &tokenized,
        gate_result,
        plain_no,
        reasons,
        max_cell_bytes,
        interrupt,
    );
    (vec![run], stopped)
}

fn session_tokenize(screen: &ScreenSession, wordform: &str) -> Option<Tokenized> {
    screen.tokenize(wordform)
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
        Answerer::Screen(_) if session.guess_overlay => Some(GUESS_QUERY_REFUSAL.to_string()),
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
                refusal_reason: None,
                cells: Cells::All(cell, code.map(|c| reasons.id(c))),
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
            .get()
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
                refusal_reason: None,
                cells: Cells::Answers(answers),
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
                .get()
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
        refusal_reason: None,
        cells: Cells::All(Cell::Undecided, Some(reasons.id(&code))),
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
    let refusal_reason = state.first_refusal();
    let refusal = refusal_reason.map(|reason| reason.code().to_string());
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
        refusal_reason,
        cells: Cells::Answers(answers),
        build_seconds: state.build_seconds,
        run_seconds: state.run_seconds,
        carriers: state.carriers,
        stats: Some((state.preimages, state.cycle_skips, state.table_bytes)),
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
            refusal_reason: None,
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
