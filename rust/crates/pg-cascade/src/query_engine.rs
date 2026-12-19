//! Scheduled execution of marked cascade queries over tokenized words.
//!
//! Coordinates `QueryBase` reuse, Phase 1 `M_agg` pre-filtering, `SET_TABLE_BYTES`-bounded
//! `QuerySet` batching, and parallel wave building / block answering while keeping `wasm32`
//! execution serial and unsafe-free.

use std::sync::atomic::{AtomicUsize, Ordering};

use rustc_hash::{FxHashMap, FxHashSet};
use web_time::Instant;

use super::budget::{Interrupt, InterruptReason};
use super::layer::{NfaLayer, Tag, Token};
use super::query::{
    MarkSpec, MarkedQuery, QueryAnswer, QueryBase, QueryCaps, QueryReason, QuerySet,
};

/// Default accounted table bytes a set of queries may hold before words run over it and the next set is built.
pub const SET_TABLE_BYTES: u64 = 256 << 20;

/// Minimum eligible non-skip passes before Phase 1 `M_agg` pre-filtering runs.
pub const MAGG_MIN_QUERIES: usize = 4;

/// Words a worker takes in one block between interrupt checks.
pub const WORDS_PER_POLL: usize = 256;

/// Configuration for `QueryEngine`.
#[derive(Clone, Copy, Debug)]
pub struct QueryEngineConfig {
    pub caps: QueryCaps,
    /// Worker threads for wave building and word answering; wasm32 always runs serial.
    pub threads: usize,
    /// Distinct table byte budget per `QuerySet` batch before running words and rotating.
    pub set_table_bytes: u64,
    /// Disables Phase 1 `M_agg` pre-filtering when true; intended for differential tests.
    pub skip_magg: bool,
}

impl Default for QueryEngineConfig {
    fn default() -> Self {
        Self {
            caps: QueryCaps::default(),
            threads: 1,
            set_table_bytes: SET_TABLE_BYTES,
            skip_magg: false,
        }
    }
}

impl QueryEngineConfig {
    /// Returns a config with `threads` clamped to at least `1`.
    pub fn with_threads(mut self, threads: usize) -> Self {
        self.threads = threads.max(1);
        self
    }

    /// Overrides the query caps.
    pub fn with_caps(mut self, caps: QueryCaps) -> Self {
        self.caps = caps;
        self
    }

    /// Overrides the distinct table byte budget per `QuerySet` batch.
    pub fn with_set_table_bytes(mut self, bytes: u64) -> Self {
        self.set_table_bytes = bytes;
        self
    }

    /// Enables or disables Phase 1 `M_agg` pre-filtering.
    pub fn with_skip_magg(mut self, skip_magg: bool) -> Self {
        self.skip_magg = skip_magg;
        self
    }
}

/// Compact bit-packed per-word mask (1 bit per word, 8x smaller than `Vec<bool>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitSet {
    words: Vec<u64>,
    len: usize,
}

impl BitSet {
    /// Creates a bitset of length `len` with every bit set to `value`.
    pub fn filled(len: usize, value: bool) -> Self {
        let word_count = len.div_ceil(64);
        let fill = if value { u64::MAX } else { 0 };
        let mut words = vec![fill; word_count];
        let rem = len % 64;
        if value && rem != 0 {
            if let Some(last) = words.last_mut() {
                *last = (1u64 << rem) - 1;
            }
        }
        Self { words, len }
    }

    /// Builds a bitset from a boolean slice.
    pub fn from_bools(bools: &[bool]) -> Self {
        let mut bits = Self::filled(bools.len(), false);
        for (i, &b) in bools.iter().enumerate() {
            if b {
                bits.set(i, true);
            }
        }
        bits
    }

    /// Number of bits tracked by this set.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when `self.len() == 0`.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reads bit `index`; panics when `index >= self.len()`.
    #[inline]
    pub fn get(&self, index: usize) -> bool {
        assert!(
            index < self.len,
            "BitSet index {index} out of bounds for len {}",
            self.len
        );
        (self.words[index / 64] >> (index % 64)) & 1 != 0
    }

    /// Writes bit `index`; panics when `index >= self.len()`.
    #[inline]
    pub fn set(&mut self, index: usize, value: bool) {
        assert!(
            index < self.len,
            "BitSet index {index} out of bounds for len {}",
            self.len
        );
        let mask = 1u64 << (index % 64);
        if value {
            self.words[index / 64] |= mask;
        } else {
            self.words[index / 64] &= !mask;
        }
    }

    /// Returns `true` if any bit is set.
    #[inline]
    pub fn any(&self) -> bool {
        self.words.iter().any(|&w| w != 0)
    }

    /// Sets every bit in `self` that is set in `other`.
    pub fn or_with(&mut self, other: &BitSet) {
        assert_eq!(self.len, other.len, "BitSet length mismatch");
        for (dst, src) in self.words.iter_mut().zip(&other.words) {
            *dst |= *src;
        }
    }

    /// Backing storage size in bytes.
    #[inline]
    pub fn byte_len(&self) -> usize {
        self.words.len() * std::mem::size_of::<u64>()
    }

    /// Iterates over every bit in index order.
    pub fn iter(&self) -> impl Iterator<Item = bool> + '_ {
        (0..self.len).map(|i| (self.words[i / 64] >> (i % 64)) & 1 != 0)
    }
}

/// One pass of a query: a mark specification and a per-word mask of tokenized words that need it.
#[derive(Clone, Debug)]
pub struct QueryPass {
    pub mark: MarkSpec,
    /// Length must match the word slice; a set bit selects a word for this pass.
    pub needs: BitSet,
}

/// A query's passes to execute on the main cascade layer stack.
#[derive(Clone, Debug)]
pub struct QueryTask {
    pub passes: Vec<QueryPass>,
}

/// Borrowed descriptor of one pass targeting a `QueryState` slot.
#[derive(Clone, Copy, Debug)]
pub struct FullPassJob<'a> {
    pub query_index: usize,
    pub pass_index: usize,
    pub mark: &'a MarkSpec,
    pub needs: &'a BitSet,
}

/// Accumulated results and counters for one query across its passes.
#[derive(Clone, Debug)]
pub struct QueryState {
    pub answers: Vec<Option<QueryAnswer>>,
    pub pass_counts: Vec<[u64; 3]>,
    pub pass_refusals: Vec<Option<QueryReason>>,
    pub finished_passes: usize,
    pub build_seconds: f64,
    pub run_seconds: f64,
    pub carriers: usize,
    pub preimages: u64,
    pub cycle_skips: u64,
    pub table_bytes: u64,
}

impl QueryState {
    /// Initializes an empty result state for `word_count` words and `pass_count` passes.
    pub fn new(word_count: usize, pass_count: usize) -> Self {
        Self {
            answers: vec![None; word_count],
            pass_counts: vec![[0; 3]; pass_count],
            pass_refusals: vec![None; pass_count],
            finished_passes: 0,
            build_seconds: 0.0,
            run_seconds: 0.0,
            carriers: 0,
            preimages: 0,
            cycle_skips: 0,
            table_bytes: 0,
        }
    }

    /// The first pass-level refusal code, if any pass could not be built or read.
    pub fn first_refusal(&self) -> Option<QueryReason> {
        self.pass_refusals.iter().flatten().copied().next()
    }
}

/// Result of running a batch of `QueryTask`s via `QueryEngine::run`.
#[derive(Clone, Debug)]
pub struct QueryOutcome {
    pub queries: Vec<QueryState>,
    pub stopped: Option<InterruptReason>,
}

/// Pure-cascade query execution engine.
pub struct QueryEngine;

impl QueryEngine {
    /// Executes every pass of `tasks` over `layers` and tokenized `words`.
    pub fn run(
        layers: &[NfaLayer],
        words: &[Option<&[Token]>],
        tasks: &[QueryTask],
        plain_no: &[bool],
        config: QueryEngineConfig,
        interrupt: &Interrupt,
    ) -> QueryOutcome {
        let mut states: Vec<QueryState> = tasks
            .iter()
            .map(|task| QueryState::new(words.len(), task.passes.len()))
            .collect();
        let jobs: Vec<FullPassJob<'_>> = tasks
            .iter()
            .enumerate()
            .flat_map(|(query_index, task)| {
                task.passes
                    .iter()
                    .enumerate()
                    .map(move |(pass_index, pass)| FullPassJob {
                        query_index,
                        pass_index,
                        mark: &pass.mark,
                        needs: &pass.needs,
                    })
            })
            .collect();
        let res = Self::run_full_passes(
            layers,
            &jobs,
            &mut states,
            words,
            plain_no,
            config,
            interrupt,
        );
        let stopped = res.err();
        if stopped.is_some() {
            clear_unfinished_states(&mut states);
        }
        QueryOutcome {
            queries: states,
            stopped,
        }
    }

    /// Executes one pass over a dedicated `layers` stack (for example a restricted-lexicon stack)
    /// and merges its answers and counters into `states[job.query_index]` at `job.pass_index`.
    #[allow(clippy::too_many_arguments)]
    pub fn run_pass_on_stack(
        layers: &[NfaLayer],
        caps: QueryCaps,
        job: FullPassJob<'_>,
        states: &mut [QueryState],
        words: &[Option<&[Token]>],
        plain_no: &[bool],
        threads: usize,
        interrupt: &Interrupt,
    ) -> Result<(), InterruptReason> {
        let started = Instant::now();
        let base = QueryBase::new(layers, caps, interrupt)?;
        let member = base.build_query(job.mark, interrupt)?;
        let set = base.build_set(vec![member]);
        let build = started.elapsed().as_secs_f64();
        let p2 = Phase2Job {
            mark: job.mark,
            jobs: vec![job],
            needs: job.needs.clone(),
        };
        let res = run_members(
            set,
            &[p2],
            build,
            states,
            words,
            plain_no,
            threads,
            interrupt,
        );
        if res.is_err() {
            clear_unfinished_states(&mut states[job.query_index..=job.query_index]);
        }
        res
    }

    /// Executes `jobs` over one shared `layers` stack using `M_agg` pre-filtering and
    /// `SET_TABLE_BYTES` batching, writing results into `states`.
    pub fn run_full_passes(
        layers: &[NfaLayer],
        jobs: &[FullPassJob<'_>],
        states: &mut [QueryState],
        words: &[Option<&[Token]>],
        plain_no: &[bool],
        config: QueryEngineConfig,
        interrupt: &Interrupt,
    ) -> Result<(), InterruptReason> {
        let res =
            Self::run_full_passes_inner(layers, jobs, states, words, plain_no, config, interrupt);
        if res.is_err() {
            clear_unfinished_states(states);
        }
        res
    }

    fn run_full_passes_inner(
        layers: &[NfaLayer],
        jobs: &[FullPassJob<'_>],
        states: &mut [QueryState],
        words: &[Option<&[Token]>],
        plain_no: &[bool],
        config: QueryEngineConfig,
        interrupt: &Interrupt,
    ) -> Result<(), InterruptReason> {
        if jobs.is_empty() {
            return Ok(());
        }
        let base_started = Instant::now();
        let base = QueryBase::new(layers, config.caps, interrupt)?;
        let mut build = base_started.elapsed().as_secs_f64();
        let groups = deduplicate_jobs(jobs, words.len());
        let agg_eligible: Vec<bool> = groups.iter().map(|g| is_agg_eligible(g.mark)).collect();
        let agg_count = agg_eligible.iter().filter(|&&e| e).count();
        let agg_outcome = if !config.skip_magg && agg_count >= MAGG_MIN_QUERIES {
            run_magg_phase(
                &base,
                &groups,
                &agg_eligible,
                words,
                plain_no,
                config.threads,
                interrupt,
            )?
        } else {
            AggOutcome::Fallback
        };
        let mut phase2_jobs =
            prepare_phase2_jobs(groups, &agg_eligible, agg_outcome, states, words);
        if phase2_jobs.is_empty() {
            return Ok(());
        }
        let mut members = Vec::new();
        let mut batch_jobs: Vec<Phase2Job<'_>> = Vec::new();
        let mut seen_tables: FxHashSet<usize> = FxHashSet::default();
        let mut bytes = 0u64;
        let mut est_per_query = 0u64;
        if cfg!(target_arch = "wasm32") || config.threads <= 1 || phase2_jobs.len() <= 1 {
            for p2job in phase2_jobs {
                let started = Instant::now();
                let member = base.build_query(p2job.mark, interrupt)?;
                build += started.elapsed().as_secs_f64();
                bytes += member.add_distinct_table_bytes(&mut seen_tables);
                members.push(member);
                batch_jobs.push(p2job);
                if bytes >= config.set_table_bytes {
                    let started = Instant::now();
                    let set = base.build_set(std::mem::take(&mut members));
                    build += started.elapsed().as_secs_f64();
                    run_members(
                        set,
                        &std::mem::take(&mut batch_jobs),
                        build,
                        states,
                        words,
                        plain_no,
                        config.threads,
                        interrupt,
                    )?;
                    seen_tables.clear();
                    (bytes, build) = (0, 0.0);
                }
            }
        } else {
            let mut pos = 0usize;
            while pos < phase2_jobs.len() {
                let started = Instant::now();
                let wave = build_wave(
                    &base,
                    &phase2_jobs,
                    pos,
                    bytes,
                    members.len() as u64,
                    est_per_query,
                    config.set_table_bytes,
                    &mut seen_tables,
                    config.threads,
                    interrupt,
                )?;
                build += started.elapsed().as_secs_f64();
                let wave_len = wave.len();
                for (offset, member) in wave.into_iter().enumerate() {
                    let idx = pos + offset;
                    bytes += member.add_distinct_table_bytes(&mut seen_tables);
                    members.push(member);
                    batch_jobs.push(Phase2Job {
                        mark: phase2_jobs[idx].mark,
                        jobs: std::mem::take(&mut phase2_jobs[idx].jobs),
                        needs: std::mem::replace(
                            &mut phase2_jobs[idx].needs,
                            BitSet::filled(0, false),
                        ),
                    });
                    if !members.is_empty() {
                        est_per_query = est_per_query.max(bytes / members.len() as u64);
                    }
                    if bytes >= config.set_table_bytes {
                        let started = Instant::now();
                        let set = base.build_set(std::mem::take(&mut members));
                        build += started.elapsed().as_secs_f64();
                        run_members(
                            set,
                            &std::mem::take(&mut batch_jobs),
                            build,
                            states,
                            words,
                            plain_no,
                            config.threads,
                            interrupt,
                        )?;
                        seen_tables.clear();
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
                states,
                words,
                plain_no,
                config.threads,
                interrupt,
            )?;
        }
        Ok(())
    }
}

/// Clears partial answers and counts on unfinished queries so a stopped run never leaks partial `No`s.
fn clear_unfinished_states(states: &mut [QueryState]) {
    for state in states {
        if state.finished_passes < state.pass_counts.len() {
            state.answers.fill(None);
            state.pass_counts.fill([0; 3]);
            state.pass_refusals.fill(None);
            state.finished_passes = 0;
        }
    }
}

/// Canonical key for exact `MarkSpec` equality independent of hash insertion order or duplicate layers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct CanonicalMark {
    tags: Vec<Tag>,
    any_nonhead: bool,
    changed_layers: Vec<usize>,
}

impl CanonicalMark {
    fn from_spec(spec: &MarkSpec) -> Self {
        let mut tags: Vec<Tag> = spec.tags.iter().copied().collect();
        tags.sort_unstable();
        let mut changed_layers = spec.changed_layers.clone();
        changed_layers.sort_unstable();
        changed_layers.dedup();
        Self {
            tags,
            any_nonhead: spec.any_nonhead,
            changed_layers,
        }
    }
}

/// One canonical `MarkSpec` paired with every job sharing it and the union of their `needs` masks.
struct JobGroup<'a> {
    mark: &'a MarkSpec,
    union_needs: BitSet,
    jobs: Vec<FullPassJob<'a>>,
}

/// Groups jobs sharing an identical canonical `MarkSpec` in deterministic order of first appearance.
fn deduplicate_jobs<'a>(jobs: &[FullPassJob<'a>], word_count: usize) -> Vec<JobGroup<'a>> {
    let mut index: FxHashMap<CanonicalMark, usize> = FxHashMap::default();
    let mut groups: Vec<JobGroup<'a>> = Vec::new();
    for &job in jobs {
        let key = CanonicalMark::from_spec(job.mark);
        if let Some(&slot) = index.get(&key) {
            let group = &mut groups[slot];
            group.union_needs.or_with(job.needs);
            group.jobs.push(job);
        } else {
            let slot = groups.len();
            index.insert(key, slot);
            let mut union_needs = BitSet::filled(word_count, false);
            union_needs.or_with(job.needs);
            groups.push(JobGroup {
                mark: job.mark,
                union_needs,
                jobs: vec![job],
            });
        }
    }
    groups
}

/// A Phase 2 execution group: one built `MarkedQuery` fanned out across every grouped job.
struct Phase2Job<'a> {
    mark: &'a MarkSpec,
    jobs: Vec<FullPassJob<'a>>,
    needs: BitSet,
}

/// Result of Phase 1 (`M_agg`) over the union of eligible non-skip marks.
enum AggOutcome {
    Fallback,
    Screened { survived: BitSet, agg_seconds: f64 },
}

fn is_agg_eligible(mark: &MarkSpec) -> bool {
    mark.changed_layers.is_empty() && (!mark.tags.is_empty() || mark.any_nonhead)
}

/// Phase 1: runs one unioned `MarkSpec` (`M_agg`) over non-skip query groups so `No` words skip Phase 2.
fn run_magg_phase(
    base: &QueryBase<'_>,
    groups: &[JobGroup<'_>],
    agg_eligible: &[bool],
    words: &[Option<&[Token]>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<AggOutcome, InterruptReason> {
    let mut agg_needs = BitSet::filled(words.len(), false);
    for (group, &eligible) in groups.iter().zip(agg_eligible) {
        if !eligible {
            continue;
        }
        for (i, word) in words.iter().enumerate().take(group.union_needs.len()) {
            if group.union_needs.get(i)
                && word.is_some()
                && !plain_no.get(i).copied().unwrap_or(false)
            {
                agg_needs.set(i, true);
            }
        }
    }
    if !agg_needs.any() {
        if let Some(reason) = interrupt.why() {
            return Err(reason);
        }
        return Ok(AggOutcome::Screened {
            survived: BitSet::filled(words.len(), false),
            agg_seconds: 0.0,
        });
    }
    let mut agg_spec = MarkSpec::default();
    for (group, &eligible) in groups.iter().zip(agg_eligible) {
        if !eligible {
            continue;
        }
        agg_spec.tags.extend(group.mark.tags.iter().copied());
        agg_spec.any_nonhead |= group.mark.any_nonhead;
    }
    let started = Instant::now();
    let m_agg = base.build_query(&agg_spec, interrupt)?;
    if m_agg.is_refused() {
        return Ok(AggOutcome::Fallback);
    }
    if m_agg.carriers() == 0 {
        return Ok(AggOutcome::Screened {
            survived: BitSet::filled(words.len(), false),
            agg_seconds: started.elapsed().as_secs_f64(),
        });
    }
    let mut agg_set = base.build_set(vec![m_agg]);
    let mut survived = BitSet::filled(words.len(), false);
    answer_blocks(
        &mut agg_set,
        &[&agg_needs],
        words,
        plain_no,
        threads,
        interrupt,
        |start, block| {
            for (offset, answers) in block.into_iter().enumerate() {
                let Some(answers) = answers else { continue };
                if let Some(a) = answers[0] {
                    survived.set(start + offset, !matches!(a, QueryAnswer::No));
                }
            }
        },
    )?;
    Ok(AggOutcome::Screened {
        survived,
        agg_seconds: started.elapsed().as_secs_f64(),
    })
}

/// Filters Phase 2 groups by Phase 1 survivors, recording `No` for eliminated words across every grouped job.
fn prepare_phase2_jobs<'a>(
    groups: Vec<JobGroup<'a>>,
    agg_eligible: &[bool],
    outcome: AggOutcome,
    states: &mut [QueryState],
    words: &[Option<&[Token]>],
) -> Vec<Phase2Job<'a>> {
    let AggOutcome::Screened {
        survived,
        agg_seconds,
    } = outcome
    else {
        return groups
            .into_iter()
            .map(|g| Phase2Job {
                mark: g.mark,
                jobs: g.jobs,
                needs: g.union_needs,
            })
            .collect();
    };
    let agg_jobs: usize = groups
        .iter()
        .zip(agg_eligible)
        .filter(|(_, &eligible)| eligible)
        .map(|(g, _)| g.jobs.len())
        .sum();
    let agg_share = agg_seconds / agg_jobs.max(1) as f64;
    let mut phase2 = Vec::with_capacity(groups.len());
    for (group, &eligible) in groups.into_iter().zip(agg_eligible) {
        if !eligible {
            phase2.push(Phase2Job {
                mark: group.mark,
                jobs: group.jobs,
                needs: group.union_needs,
            });
            continue;
        }
        let mut any_survived = false;
        let mut filtered = BitSet::filled(words.len(), false);
        for (i, word) in words.iter().enumerate() {
            if word.is_some() && group.union_needs.get(i) {
                if survived.get(i) {
                    filtered.set(i, true);
                    any_survived = true;
                } else {
                    for job in &group.jobs {
                        if job.needs.get(i) {
                            let state = &mut states[job.query_index];
                            state.pass_counts[job.pass_index][1] += 1;
                            state.answers[i] = Some(match state.answers[i] {
                                Some(prev) => prev.or(QueryAnswer::No),
                                None => QueryAnswer::No,
                            });
                        }
                    }
                }
            }
        }
        for job in &group.jobs {
            states[job.query_index].run_seconds += agg_share;
        }
        if any_survived {
            phase2.push(Phase2Job {
                mark: group.mark,
                jobs: group.jobs,
                needs: filtered,
            });
        } else {
            for job in &group.jobs {
                states[job.query_index].finished_passes += 1;
            }
        }
    }
    phase2
}

/// Budget tracker for parallel wave building: avoids overshooting `limit` while guaranteeing progress.
#[cfg(not(target_arch = "wasm32"))]
struct WaveBudget {
    next: usize,
    end: usize,
    limit: u64,
    claimed: u64,
    built: u64,
    est_hint: u64,
    in_flight: usize,
    seen: FxHashSet<usize>,
}

#[cfg(not(target_arch = "wasm32"))]
impl WaveBudget {
    fn try_claim(&mut self) -> Option<usize> {
        if self.next >= self.end {
            return None;
        }
        if self.built == 0 && self.in_flight == 0 {
            let idx = self.next;
            self.next += 1;
            self.in_flight += 1;
            return Some(idx);
        }
        if self.claimed >= self.limit {
            return None;
        }
        let est = self
            .claimed
            .checked_div(self.built)
            .map_or(self.est_hint, |avg| avg.max(self.est_hint));
        if est == 0 && self.in_flight > 0 {
            return None;
        }
        let projected = self
            .claimed
            .saturating_add(est.saturating_mul((self.in_flight + 1) as u64));
        if projected > self.limit && (self.built > 0 || self.in_flight > 0) {
            return None;
        }
        let idx = self.next;
        self.next += 1;
        self.in_flight += 1;
        Some(idx)
    }

    fn finish(&mut self, member: &MarkedQuery) {
        let added = member.add_distinct_table_bytes(&mut self.seen);
        self.claimed = self.claimed.saturating_add(added);
        self.built += 1;
        self.in_flight = self.in_flight.saturating_sub(1);
    }
}

/// Builds a bounded-byte wave of marked queries from `jobs[pos..]` across `threads` workers.
#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn build_wave(
    base: &QueryBase<'_>,
    jobs: &[Phase2Job<'_>],
    pos: usize,
    initial_bytes: u64,
    initial_built: u64,
    est_hint: u64,
    set_table_bytes: u64,
    seen_tables: &mut FxHashSet<usize>,
    threads: usize,
    interrupt: &Interrupt,
) -> Result<Vec<MarkedQuery>, InterruptReason> {
    use std::sync::Mutex;
    let workers = threads.min(jobs.len() - pos);
    let budget = Mutex::new(WaveBudget {
        next: pos,
        end: jobs.len(),
        limit: set_table_bytes,
        claimed: initial_bytes,
        built: initial_built,
        est_hint,
        in_flight: 0,
        seen: seen_tables.clone(),
    });
    let results: Vec<Result<Vec<(usize, MarkedQuery)>, InterruptReason>> =
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let budget = &budget;
                    scope.spawn(move || {
                        let mut mine = Vec::new();
                        loop {
                            if let Some(reason) = interrupt.why() {
                                return Err(reason);
                            }
                            let Some(idx) = budget
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .try_claim()
                            else {
                                break;
                            };
                            let member = base.build_query(jobs[idx].mark, interrupt)?;
                            budget
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .finish(&member);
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

#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
fn build_wave(
    _base: &QueryBase<'_>,
    _jobs: &[Phase2Job<'_>],
    _pos: usize,
    _initial_bytes: u64,
    _initial_built: u64,
    _est_hint: u64,
    _set_table_bytes: u64,
    _seen_tables: &mut FxHashSet<usize>,
    _threads: usize,
    _interrupt: &Interrupt,
) -> Result<Vec<MarkedQuery>, InterruptReason> {
    unreachable!("wasm32 takes the serial build loop")
}

/// One word's answers, per job of the set; `None` when no job needs the word.
type WordAnswers = Option<Vec<Option<QueryAnswer>>>;

/// Answers `words[range]` on `set`, stopping with the reason when `interrupt` fires.
fn answer_words(
    set: &mut QuerySet,
    needs: &[&BitSet],
    words: &[Option<&[Token]>],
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
            let tokens = words[i]?;
            let mut any = false;
            for (w, n) in wanted.iter_mut().zip(needs) {
                *w = n.get(i);
                any |= *w;
            }
            let skip_no = plain_no.get(i).copied().unwrap_or(false);
            any.then(|| set.answer_masked(tokens, |m| wanted[m], skip_no))
        })
        .collect())
}

/// Records one block of grouped answers from `start` into every job needing each word.
fn record(
    states: &mut [QueryState],
    groups: &[&[FullPassJob<'_>]],
    start: usize,
    block: Vec<WordAnswers>,
) {
    for (offset, answers) in block.into_iter().enumerate() {
        let Some(answers) = answers else { continue };
        let i = start + offset;
        for (jobs, answer) in groups.iter().zip(answers) {
            let Some(a) = answer else { continue };
            for job in *jobs {
                if !job.needs.get(i) {
                    continue;
                }
                let state = &mut states[job.query_index];
                state.pass_counts[job.pass_index][match a {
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
    }
}

/// Answers every word on up to `threads` workers, handing each block to `on_block` as it arrives.
fn answer_blocks(
    set: &mut QuerySet,
    needs: &[&BitSet],
    words: &[Option<&[Token]>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
    mut on_block: impl FnMut(usize, Vec<WordAnswers>),
) -> Result<(), InterruptReason> {
    let len = words.len();
    let blocks = len.div_ceil(WORDS_PER_POLL);
    let range = |block: usize| block * WORDS_PER_POLL..((block + 1) * WORDS_PER_POLL).min(len);
    let workers = if cfg!(target_arch = "wasm32") {
        1
    } else {
        threads.min(blocks)
    };
    if workers <= 1 {
        for block in 0..blocks {
            let range = range(block);
            let start = range.start;
            let answers = answer_words(set, needs, words, plain_no, range, interrupt)?;
            on_block(start, answers);
        }
        return Ok(());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let next = AtomicUsize::new(0);
        let (sender, receiver) =
            std::sync::mpsc::sync_channel::<(usize, Vec<WordAnswers>)>(workers.max(1) * 2);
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
                            match answer_words(&mut fork, needs, words, plain_no, range, interrupt)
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
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (AtomicUsize::new(0), Ordering::Relaxed);
        unreachable!("wasm32 always runs serial above")
    }
}

/// Runs words over `set` for `jobs`, recording each member's answers and counters into `states`.
#[allow(clippy::too_many_arguments)]
fn run_members(
    mut set: QuerySet,
    jobs: &[Phase2Job<'_>],
    build: f64,
    states: &mut [QueryState],
    words: &[Option<&[Token]>],
    plain_no: &[bool],
    threads: usize,
    interrupt: &Interrupt,
) -> Result<(), InterruptReason> {
    let started = Instant::now();
    let needs_refs: Vec<&BitSet> = jobs.iter().map(|p2| &p2.needs).collect();
    let grouped_jobs: Vec<&[FullPassJob<'_>]> = jobs.iter().map(|p2| p2.jobs.as_slice()).collect();
    answer_blocks(
        &mut set,
        &needs_refs,
        words,
        plain_no,
        threads,
        interrupt,
        |start, answers| record(states, &grouped_jobs, start, answers),
    )?;
    let run_seconds = started.elapsed().as_secs_f64();
    let total_jobs: usize = jobs.iter().map(|p2| p2.jobs.len()).sum();
    let share = 1.0 / total_jobs.max(1) as f64;
    for (m, p2) in jobs.iter().enumerate() {
        let member = set.member(m);
        let stats = member.stats();
        for job in &p2.jobs {
            let state = &mut states[job.query_index];
            state.pass_refusals[job.pass_index] = member.refusal();
            state.carriers += member.carriers();
            state.preimages += stats.preimages;
            state.cycle_skips += stats.cycle_skips;
            state.table_bytes += stats.table_bytes;
            state.run_seconds += run_seconds * share;
            state.build_seconds += build * share;
            state.finished_passes += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashSet;

    use super::*;
    use crate::budget::BuildMeter;
    use crate::layer::{Input, NfaBuilder, Output, Tag};

    fn test_layers() -> Vec<NfaLayer> {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("lex", 4, &mut meter);
        let s0 = b.add_state(false).unwrap();
        let s1 = b.add_state(false).unwrap();
        let s2 = b.add_state(true).unwrap();
        let s3 = b.add_state(true).unwrap();
        b.set_start(s0);
        // Path 1: token 0 tagged root(10) then token 1 -> accepts "0,1"
        b.add_arc(
            s0,
            Input::Tok(0),
            Output::Tok(0),
            s1,
            &[Tag::root(10)],
            0,
            0,
        )
        .unwrap();
        b.add_arc(s1, Input::Tok(1), Output::Tok(1), s2, &[], 0, 0)
            .unwrap();
        // Path 2: token 2 tagged root(20) -> accepts "2"
        b.add_arc(
            s0,
            Input::Tok(2),
            Output::Tok(2),
            s3,
            &[Tag::root(20)],
            0,
            0,
        )
        .unwrap();
        vec![b.finish()]
    }

    fn tag_mark(tag: u32) -> MarkSpec {
        let mut tags = FxHashSet::default();
        tags.insert(Tag::root(tag));
        MarkSpec {
            tags,
            any_nonhead: false,
            changed_layers: Vec::new(),
        }
    }

    #[test]
    fn magg_pre_filter_matches_direct_execution_across_threads() {
        let layers = test_layers();
        let w0 = [0u32, 1];
        let w1 = [2u32];
        let w2 = [3u32];
        let words = [Some(&w0[..]), Some(&w1[..]), None, Some(&w2[..])];
        let plain_no = [false, false, false, true];
        let needs = BitSet::filled(words.len(), true);
        // Five eligible passes triggers Phase 1 M_agg (>= MAGG_MIN_QUERIES).
        let tasks: Vec<QueryTask> = [10, 20, 30, 10, 20]
            .into_iter()
            .map(|t| QueryTask {
                passes: vec![QueryPass {
                    mark: tag_mark(t),
                    needs: needs.clone(),
                }],
            })
            .collect();

        let direct = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &plain_no,
            QueryEngineConfig::default().with_skip_magg(true),
            &Interrupt::never(),
        );
        assert!(direct.stopped.is_none());

        for threads in [1, 2] {
            let magg = QueryEngine::run(
                &layers,
                &words,
                &tasks,
                &plain_no,
                QueryEngineConfig::default().with_threads(threads),
                &Interrupt::never(),
            );
            assert!(magg.stopped.is_none());
            for (got, want) in magg.queries.iter().zip(&direct.queries) {
                assert_eq!(got.answers, want.answers, "threads={threads}");
                assert_eq!(got.pass_counts, want.pass_counts, "threads={threads}");
                assert_eq!(got.finished_passes, 1);
            }
        }
        assert_eq!(direct.queries[0].answers[0], Some(QueryAnswer::Maybe));
        assert_eq!(direct.queries[0].answers[1], Some(QueryAnswer::No));
        assert_eq!(direct.queries[0].answers[2], None);
        assert_eq!(direct.queries[0].answers[3], Some(QueryAnswer::No));
    }

    #[test]
    fn interrupted_run_reports_stop_reason() {
        let layers = test_layers();
        let w0 = [0u32, 1];
        let words = [Some(&w0[..])];
        let tasks = vec![QueryTask {
            passes: vec![QueryPass {
                mark: tag_mark(10),
                needs: BitSet::filled(1, true),
            }],
        }];
        let stop = Interrupt::from_poll(|| Some(InterruptReason::Cancelled));
        let outcome = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &[false],
            QueryEngineConfig::default(),
            &stop,
        );
        assert_eq!(outcome.stopped, Some(InterruptReason::Cancelled));
        assert_eq!(outcome.queries[0].finished_passes, 0);
        assert!(outcome.queries[0].answers.iter().all(Option::is_none));
    }

    #[test]
    fn magg_partial_stop_clears_unfinished_answers() {
        let layers = test_layers();
        let w0 = [0u32, 1];
        let w_none = [3u32];
        let words = [Some(&w0[..]), Some(&w_none[..])];
        let needs = BitSet::filled(2, true);
        // Four distinct marks trigger Phase 1 M_agg; duplicates test grouped clearing on stop.
        let tasks: Vec<QueryTask> = [10, 20, 30, 40, 10, 20]
            .into_iter()
            .map(|t| QueryTask {
                passes: vec![QueryPass {
                    mark: tag_mark(t),
                    needs: needs.clone(),
                }],
            })
            .collect();
        // Let QueryBase::new and M_agg finish (first 5 polls), then stop during Phase 2.
        let polls = AtomicUsize::new(0);
        let stop = Interrupt::from_poll(move || {
            (polls.fetch_add(1, Ordering::Relaxed) >= 5).then_some(InterruptReason::Cancelled)
        });
        let outcome = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &[false, false],
            QueryEngineConfig::default(),
            &stop,
        );
        assert_eq!(outcome.stopped, Some(InterruptReason::Cancelled));
        for query in &outcome.queries {
            assert_eq!(query.finished_passes, 0);
            assert!(
                query.answers.iter().all(Option::is_none),
                "unfinished query must not retain partial M_agg `No` answers: {:?}",
                query.answers
            );
            assert_eq!(query.pass_counts, vec![[0; 3]]);
        }
    }

    #[test]
    fn bitset_handles_word_boundary_lengths() {
        for len in [0usize, 1, 63, 64, 65, 1000] {
            let mut empty = BitSet::filled(len, false);
            assert_eq!(empty.len(), len);
            assert_eq!(empty.is_empty(), len == 0);
            assert!(!empty.any());
            assert!(empty.iter().all(|b| !b));

            let full = BitSet::filled(len, true);
            assert_eq!(full.len(), len);
            assert_eq!(full.any(), len > 0);
            assert!(full.iter().all(|b| b));
            for i in 0..len {
                assert!(full.get(i), "len={len}, i={i}");
            }

            if len > 0 {
                let last = len - 1;
                empty.set(0, true);
                empty.set(last, true);
                assert!(empty.any());
                assert!(empty.get(0));
                assert!(empty.get(last));
                for i in 1..last {
                    assert!(!empty.get(i), "len={len}, i={i}");
                }
                empty.set(0, false);
                empty.set(last, false);
                assert!(!empty.any());

                let bools: Vec<bool> = (0..len).map(|i| i % 3 == 0 || i == last).collect();
                let from_b = BitSet::from_bools(&bools);
                assert_eq!(from_b.iter().collect::<Vec<_>>(), bools);
            }
            if len == 1000 {
                assert_eq!(empty.byte_len(), 16 * 8);
            }
        }
    }

    #[test]
    fn small_set_table_bytes_batches_without_deadlock_and_guards_wave_overshoot() {
        let layers = test_layers();
        let w0 = [0u32, 1];
        let w1 = [2u32];
        let words = [Some(&w0[..]), Some(&w1[..])];
        let needs = BitSet::filled(words.len(), true);
        let tasks: Vec<QueryTask> = [10, 20, 30]
            .into_iter()
            .map(|t| QueryTask {
                passes: vec![QueryPass {
                    mark: tag_mark(t),
                    needs: needs.clone(),
                }],
            })
            .collect();
        let unbounded = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &[false, false],
            QueryEngineConfig::default().with_threads(4),
            &Interrupt::never(),
        );
        // Tiny budget (`1 B`) forces 1-query batches yet still makes progress.
        let tiny = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &[false, false],
            QueryEngineConfig::default()
                .with_threads(4)
                .with_set_table_bytes(1),
            &Interrupt::never(),
        );
        assert!(tiny.stopped.is_none());
        for (got, want) in tiny.queries.iter().zip(&unbounded.queries) {
            assert_eq!(got.answers, want.answers);
            assert_eq!(got.pass_counts, want.pass_counts);
            assert_eq!(got.finished_passes, 1);
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut budget = WaveBudget {
                next: 0,
                end: 10,
                limit: 100,
                claimed: 80,
                built: 4,
                est_hint: 0,
                in_flight: 0,
                seen: FxHashSet::default(),
            };
            // `est = 20`: one more query fits (`80 + 20 <= 100`), a second would overshoot (`80 + 40 > 100`).
            assert_eq!(budget.try_claim(), Some(0));
            assert_eq!(budget.try_claim(), None);

            // Empty budget always allows the first probe query so huge single queries never deadlock.
            let mut empty = WaveBudget {
                next: 0,
                end: 3,
                limit: 1,
                claimed: 0,
                built: 0,
                est_hint: 0,
                in_flight: 0,
                seen: FxHashSet::default(),
            };
            assert_eq!(empty.try_claim(), Some(0));
            assert_eq!(empty.try_claim(), None);
        }
    }

    #[test]
    fn canonical_mark_dedup_groups_identical_specs_and_matches_single_runs() {
        let layers = test_layers();
        let w0 = [0u32, 1];
        let w1 = [2u32];
        let w2 = [3u32];
        let words = [Some(&w0[..]), Some(&w1[..]), Some(&w2[..])];
        let plain_no = [false, false, true];

        let mut tags_ab = FxHashSet::default();
        tags_ab.insert(Tag::root(10));
        tags_ab.insert(Tag::root(20));
        let mut tags_ba = FxHashSet::default();
        tags_ba.insert(Tag::root(20));
        tags_ba.insert(Tag::root(10));
        let mark_a = MarkSpec {
            tags: tags_ab,
            any_nonhead: false,
            changed_layers: Vec::new(),
        };
        let mark_b = MarkSpec {
            tags: tags_ba,
            any_nonhead: false,
            changed_layers: Vec::new(),
        };
        let mark_c = MarkSpec {
            tags: FxHashSet::default(),
            any_nonhead: false,
            changed_layers: vec![0, 0],
        };
        let mark_d = MarkSpec {
            tags: FxHashSet::default(),
            any_nonhead: false,
            changed_layers: vec![0],
        };
        let tasks = vec![
            QueryTask {
                passes: vec![QueryPass {
                    mark: mark_a.clone(),
                    needs: BitSet::from_bools(&[true, false, true]),
                }],
            },
            QueryTask {
                passes: vec![QueryPass {
                    mark: mark_b,
                    needs: BitSet::from_bools(&[false, true, false]),
                }],
            },
            QueryTask {
                passes: vec![QueryPass {
                    mark: mark_a,
                    needs: BitSet::from_bools(&[true, true, false]),
                }],
            },
            QueryTask {
                passes: vec![QueryPass {
                    mark: mark_c,
                    needs: BitSet::from_bools(&[true, false, true]),
                }],
            },
            QueryTask {
                passes: vec![QueryPass {
                    mark: mark_d,
                    needs: BitSet::from_bools(&[false, true, true]),
                }],
            },
        ];
        let jobs: Vec<FullPassJob<'_>> = tasks
            .iter()
            .enumerate()
            .map(|(qi, t)| FullPassJob {
                query_index: qi,
                pass_index: 0,
                mark: &t.passes[0].mark,
                needs: &t.passes[0].needs,
            })
            .collect();
        let groups = deduplicate_jobs(&jobs, words.len());
        assert_eq!(groups.len(), 2, "5 jobs collapse to 2 canonical marks");
        assert_eq!(groups[0].jobs.len(), 3);
        assert_eq!(groups[1].jobs.len(), 2);
        assert_eq!(
            groups[0].union_needs.iter().collect::<Vec<_>>(),
            vec![true, true, true]
        );

        let grouped = QueryEngine::run(
            &layers,
            &words,
            &tasks,
            &plain_no,
            QueryEngineConfig::default().with_threads(2),
            &Interrupt::never(),
        );
        assert!(grouped.stopped.is_none());
        for (i, task) in tasks.iter().enumerate() {
            let solo = QueryEngine::run(
                &layers,
                &words,
                std::slice::from_ref(task),
                &plain_no,
                QueryEngineConfig::default().with_skip_magg(true),
                &Interrupt::never(),
            );
            let got = &grouped.queries[i];
            let want = &solo.queries[0];
            assert_eq!(got.answers, want.answers, "task {i}");
            assert_eq!(got.pass_counts, want.pass_counts, "task {i}");
            assert_eq!(got.pass_refusals, want.pass_refusals, "task {i}");
            assert_eq!(got.carriers, want.carriers, "task {i}");
            assert_eq!(got.finished_passes, 1, "task {i}");
        }
    }
}
