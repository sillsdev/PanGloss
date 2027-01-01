//! One run: every word of a list answered, with the per-word rows streamed out and the totals kept.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::PoisonError;

use pg_cascade::screen::{Screen, ScreenStats};
use pg_cascade::Interrupt;
#[cfg(not(target_arch = "wasm32"))]
use pg_cascade::InterruptReason;
#[cfg(not(target_arch = "wasm32"))]
use pg_cascade::QueryAnswer;
#[cfg(not(target_arch = "wasm32"))]
use pg_foma::cascade_intersect::query::{
    resolve_with_supplied, MemberStatus, QuerySpec, SuppliedQueryEntry, SuppliedQueryState,
};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde::Serialize as SerializeDerive;

use super::outcome::Verdict;
#[cfg(not(target_arch = "wasm32"))]
use super::outcome::{Tokenized, NOT_ASKED, SUPPLIED_ROOTS};
#[cfg(not(target_arch = "wasm32"))]
use super::query_run::{
    affected, run_queries_cached, run_queries_with_extra, stopped_runs, Cell, Cells,
    PreparedQueryKey, PreparedQuerySlot, QueryRun, Reasons, MAX_CELL_BYTES,
};
#[cfg(not(target_arch = "wasm32"))]
use super::query_summary::summary_json;
use super::supplied::{SuppliedOverlay, TopGuard};
#[cfg(not(target_arch = "wasm32"))]
use super::StageStatus;
use super::{Answerer, ScreenSession};
use crate::non_word_rules::NonWordRuleId;
use crate::UnsegmentableAt;
use pg_analyzer::CaseForm;

/// One wordform to answer.
#[derive(Debug, Clone)]
pub struct Word {
    /// The row's `index`: the caller's position for the word (an input line, or a place in a request).
    pub index: usize,
    pub wordform: String,
    /// How many tokens the form stands for; the totals count tokens as well as rows.
    pub count: u64,
}

/// A row's `queryReasons` object: the reason code of each undecided query.
#[derive(Debug, Clone)]
pub struct RowReasons(pub Vec<(String, String)>);

impl Serialize for RowReasons {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, code) in &self.0 {
            map.serialize_entry(name, code)?;
        }
        map.end()
    }
}

/// One `screen-row`: a wordform's screen verdict and query answers; with `reason: screen.not-asked`, `outcome` says nothing about the grammar (every query proved `no`).
#[derive(Debug, Clone, SerializeDerive)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ScreenRow {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub index: usize,
    pub wordform: String,
    pub outcome: Verdict,
    /// Why the outcome is not `yes`: a stable code (`docs/formats/screen.md`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Where the wordform stopped segmenting; present only when `reason` is `shape.invalid`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsegmentable_at: Option<UnsegmentableAt>,
    /// The queries this word may use.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// `maybe` if any query is, else `undecided` if any is, else `no`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected: Option<&'static str>,
    /// The reason code of each undecided query the run answered; a refused query (every query, when the build is refused) is in the summary only.
    #[serde(skip_serializing_if = "Option::is_none", rename = "queryReasons")]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<BTreeMap<String, String>>")
    )]
    pub query_reasons: Option<RowReasons>,
    /// With a request's `casePolicy`, on a row that is not ruled out: which form of the word the row's answer is from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<CaseForm>,
    /// For `ignored`: the non-word rule id that matched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<NonWordRuleId>,
}

/// Rows and tokens per outcome, and how often each reason code was given.
#[derive(Debug, Default)]
pub struct Tally {
    /// `yes`, `no`, `undecided`.
    pub rows: [u64; 3],
    pub tokens: [u64; 3],
    /// `undecided` rows and tokens per reason code.
    pub reasons: BTreeMap<String, (u64, u64)>,
    /// `no` rows and tokens per reason code.
    pub no_reasons: BTreeMap<String, (u64, u64)>,
}

impl Tally {
    pub(super) fn add(&mut self, verdict: Verdict, reason: Option<&str>, count: u64) {
        let slot = verdict as usize;
        self.rows[slot] += 1;
        self.tokens[slot] = self.tokens[slot].saturating_add(count);
        if let Some(reason) = reason {
            let map = if verdict == Verdict::Undecided {
                &mut self.reasons
            } else {
                &mut self.no_reasons
            };
            let entry = map.entry(reason.to_string()).or_default();
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(count);
        }
    }
}

/// What a run adds up to, once its rows are out.
#[derive(Debug)]
pub struct ScreenRun {
    pub tally: Tally,
    /// Distinct wordforms, after NFD.
    pub distinct: usize,
    /// The screen's counters for this run; `None` when the session is refused.
    pub stats: Option<ScreenStats>,
    /// The summary's `queries` object; `None` when the run had no queries.
    pub queries: Option<serde_json::Value>,
    /// Queries refused whole.
    pub queries_refused: usize,
    /// True when a refused query or build leaves nothing screened out: the whole corpus has to be parsed.
    pub whole_corpus: bool,
    /// True when `stop` ended the run before the last word; the words after the last row were not screened.
    pub stopped: bool,
}

impl ScreenRun {
    /// The run of a request that stopped while the cascade built: no word was screened, and each of `specs` is refused with the stop and undecided for every row.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stopped_in_build(specs: &[QuerySpec], words: &[Word], reason: InterruptReason) -> Self {
        let mut interned = Reasons::default();
        let runs = stopped_runs(specs, reason, &mut interned);
        let counts: Vec<u64> = words.iter().map(|w| w.count).collect();
        ScreenRun {
            tally: Tally::default(),
            distinct: 0,
            stats: None,
            queries: (!runs.is_empty()).then(|| summary_json(&runs, &interned, &counts, &[], 0)),
            queries_refused: runs.len(),
            whole_corpus: true,
            stopped: true,
        }
    }
}

impl ScreenSession {
    /// Answers `words` in order without queries, handing each row to `emit`.
    pub fn run_plain(
        &self,
        words: &[Word],
        threads: usize,
        mem_bytes: Option<u64>,
        stop: impl FnMut(u64) -> bool,
        emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        self.run_plain_until(words, threads, mem_bytes, &Interrupt::never(), stop, emit)
    }

    /// [`Self::run_plain`] where `interrupt` also stops the run.
    pub fn run_plain_until(
        &self,
        words: &[Word],
        threads: usize,
        mem_bytes: Option<u64>,
        interrupt: &Interrupt,
        stop: impl FnMut(u64) -> bool,
        emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        self.plain_over(
            words,
            &SuppliedOverlay::None,
            threads,
            mem_bytes,
            interrupt,
            stop,
            emit,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plain_over(
        &self,
        words: &[Word],
        supplied: &SuppliedOverlay,
        threads: usize,
        mem_bytes: Option<u64>,
        interrupt: &Interrupt,
        mut stop: impl FnMut(u64) -> bool,
        mut emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        let mut screen = match &self.answerer {
            Answerer::Screen(screen) => Some(screen.lock().unwrap_or_else(PoisonError::into_inner)),
            Answerer::Refused(_) => None,
        };
        if let Some(screen) = screen.as_mut() {
            screen.begin_run(mem_bytes);
        }
        let (mut guard, added_stems) = TopGuard::attach(screen.as_deref_mut(), supplied);
        #[cfg(not(target_arch = "wasm32"))]
        let nh_witness = if added_stems {
            None
        } else {
            supplied.nh_witness().map(std::sync::Arc::as_ref)
        };
        let mut tally = Tally::default();
        let mut distinct = HashSet::new();
        let mut answers = match guard.screen_mut() {
            Some(primary)
                if !cfg!(target_arch = "wasm32") && threads > 1 && words.len() > BLOCK =>
            {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.answer_in_parallel(
                        primary,
                        words,
                        added_stems,
                        nh_witness,
                        mem_bytes,
                        threads,
                        interrupt,
                    )
                }
                #[cfg(target_arch = "wasm32")]
                unreachable!("wasm32 runs serial")
            }
            primary => {
                #[cfg(not(target_arch = "wasm32"))]
                let witness = nh_witness;
                #[cfg(target_arch = "wasm32")]
                let witness = ();
                Answers::Serial(primary, added_stems, witness, mem_bytes)
            }
        };
        let mut stopped = false;
        for word in words {
            let steps = answers.steps();
            if stop(steps) {
                stopped = true;
                break;
            }
            let Some((verdict, reason, unsegmentable_at)) = answers.next(self, word, interrupt)
            else {
                stopped = true;
                break;
            };
            tally.add(verdict, reason.as_deref(), word.count);
            distinct.insert(pg_grammar::nfd::nfd(&word.wordform));
            emit(plain_row_of(word, verdict, reason, unsegmentable_at))?;
        }
        drop(answers);
        drop(guard);
        let stats = screen.as_ref().map(|screen| screen.stats());
        drop(screen);
        Ok(ScreenRun {
            tally,
            distinct: distinct.len(),
            stats,
            queries: None,
            queries_refused: 0,
            whole_corpus: self.refusal.is_some(),
            stopped,
        })
    }

    /// Screens `words` serially with a per-word step cap and cooperative `interrupted` poll, calling `on_reject` only for proven `Verdict::No` rows.
    pub(crate) fn screen_rejects_over(
        &self,
        words: &[Word],
        supplied: &SuppliedOverlay,
        mem_bytes: Option<u64>,
        max_steps: u64,
        interrupted: impl Fn() -> bool,
        mut on_reject: impl FnMut(usize),
    ) -> bool {
        let mut screen = match &self.answerer {
            Answerer::Screen(screen) => Some(screen.lock().unwrap_or_else(PoisonError::into_inner)),
            Answerer::Refused(_) => None,
        };
        let mut forked;
        let mut target = match screen.as_deref_mut() {
            Some(s) if self.guess_overlay => {
                // Non-guessing callers (suggest, classify) never accept guessed roots, so prune without Σ*.
                forked = s.fork_without_guess_top();
                Some(&mut forked)
            }
            other => other,
        };
        if let Some(screen) = target.as_deref_mut() {
            screen.begin_run(mem_bytes);
        }
        let (mut guard, added_stems) = TopGuard::attach(target, supplied);
        #[cfg(not(target_arch = "wasm32"))]
        let nh_witness = if added_stems {
            None
        } else {
            supplied.nh_witness().map(std::sync::Arc::as_ref)
        };
        let mut stopped = false;
        let mut stop = |_steps: u64| interrupted();
        for word in words {
            if interrupted() {
                stopped = true;
                break;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let answer = self.answer_witnessed_with_stop(
                guard.screen_mut(),
                &word.wordform,
                added_stems,
                nh_witness,
                mem_bytes,
                Some((max_steps, &mut stop)),
            );
            #[cfg(target_arch = "wasm32")]
            let answer = self.answer_with_stop(
                guard.screen_mut(),
                &word.wordform,
                added_stems,
                Some((max_steps, &mut stop)),
            );
            let Some((verdict, _, _)) = answer else {
                stopped = true;
                break;
            };
            if verdict == Verdict::No {
                on_reject(word.index);
            }
        }
        stopped
    }

    /// Answers `words` in order, handing each row to `emit`; an `Err` from `emit` stops the run. `stop` is asked before each word with the screen steps this run has used, and a `true` ends the run there. On several threads the steps are those the words before it used, so `stop` ends the run at the same word and the rows are a prefix in input order; the workers' counters still cover every word they answered before the run ended.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run(
        &self,
        words: &[Word],
        specs: &[QuerySpec],
        threads: usize,
        mem_bytes: Option<u64>,
        stop: impl FnMut(u64) -> bool,
        emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        self.run_until(
            words,
            specs,
            threads,
            mem_bytes,
            &Interrupt::never(),
            stop,
            emit,
        )
    }

    /// [`Self::run`] where `interrupt` also ends the run: every worker thread asks it before each word, so a threaded run stops within one word per thread. The rows written are the words answered in input order up to the first word no worker reached, and `stopped` is set.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub fn run_until(
        &self,
        words: &[Word],
        specs: &[QuerySpec],
        threads: usize,
        mem_bytes: Option<u64>,
        interrupt: &Interrupt,
        stop: impl FnMut(u64) -> bool,
        emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        self.run_over(
            words,
            specs,
            false,
            &SuppliedOverlay::None,
            &[],
            threads,
            mem_bytes,
            interrupt,
            stop,
            emit,
        )
    }

    /// [`Self::run_until`] with supplied roots: uses the `ExtraTop` overlay for both plain and query runs when ready (#1582).
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_over(
        &self,
        words: &[Word],
        specs: &[QuerySpec],
        added_stems: bool,
        supplied: &SuppliedOverlay,
        supplied_entries: &[SuppliedQueryEntry],
        threads: usize,
        mem_bytes: Option<u64>,
        interrupt: &Interrupt,
        stop: impl FnMut(u64) -> bool,
        emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        self.run_over_inner(
            words,
            specs,
            added_stems,
            supplied,
            supplied_entries,
            threads,
            mem_bytes,
            None,
            interrupt,
            stop,
            emit,
        )
    }

    /// `Self::run_over` reusing a slot's cached prepared query artifact across chunks.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_over_cached(
        &self,
        words: &[Word],
        specs: &[QuerySpec],
        added_stems: bool,
        supplied: &SuppliedOverlay,
        supplied_entries: &[SuppliedQueryEntry],
        threads: usize,
        mem_bytes: Option<u64>,
        cache: (&pg_lexicon::Revision, &std::sync::Mutex<PreparedQuerySlot>),
        interrupt: &Interrupt,
        stop: impl FnMut(u64) -> bool,
        emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        self.run_over_inner(
            words,
            specs,
            added_stems,
            supplied,
            supplied_entries,
            threads,
            mem_bytes,
            Some(cache),
            interrupt,
            stop,
            emit,
        )
    }

    /// The plain answers of `rows` of `words`, in order and cut short where `stop` or `interrupt` ends the run, with the screen's counters after them and whether workers answered them.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn plain_rows(
        &self,
        words: &[Word],
        rows: &[usize],
        supplied: &SuppliedOverlay,
        effective_added: bool,
        threads: usize,
        mem_bytes: Option<u64>,
        interrupt: &Interrupt,
        stop: &mut impl FnMut(u64) -> bool,
    ) -> (Vec<Timed>, Option<ScreenStats>, bool) {
        let mut screen = match &self.answerer {
            Answerer::Screen(screen) => Some(screen.lock().unwrap_or_else(PoisonError::into_inner)),
            Answerer::Refused(_) => None,
        };
        if let Some(screen) = screen.as_mut() {
            screen.begin_run(mem_bytes);
        }
        let (mut guard, plain_added_stems) = TopGuard::attach(screen.as_deref_mut(), supplied);
        let effective_added = effective_added || plain_added_stems;
        let nh_witness = if effective_added {
            None
        } else {
            supplied.nh_witness().map(std::sync::Arc::as_ref)
        };
        let parallel = guard.screen_ref().is_some() && threads > 1 && rows.len() > BLOCK;
        let answered: Vec<Timed> = if parallel {
            let subset: Vec<Word> = rows.iter().map(|&row| words[row].clone()).collect();
            let primary = guard.screen_mut().expect("checked is_some");
            let Answers::Ready(iter, _) = self.answer_in_parallel(
                primary,
                &subset,
                effective_added,
                nh_witness,
                mem_bytes,
                threads,
                interrupt,
            ) else {
                unreachable!("parallel answerer returns Ready");
            };
            iter.collect()
        } else {
            let mut collected = Vec::with_capacity(rows.len());
            let mut steps = 0u64;
            for &row in rows {
                if stop(steps) || interrupt.why().is_some() {
                    break;
                }
                let answer = self.answer_witnessed(
                    guard.screen_mut(),
                    &words[row].wordform,
                    effective_added,
                    nh_witness,
                    mem_bytes,
                );
                let after = guard.screen_ref().map_or(0, |s| s.stats().steps);
                collected.push((answer, after.saturating_sub(steps)));
                steps = after;
            }
            collected
        };
        drop(guard);
        let stats = screen.as_ref().map(|screen| screen.stats());
        (answered, stats, parallel)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn run_over_inner(
        &self,
        words: &[Word],
        specs: &[QuerySpec],
        added_stems: bool,
        supplied: &SuppliedOverlay,
        supplied_entries: &[SuppliedQueryEntry],
        threads: usize,
        mem_bytes: Option<u64>,
        cache: Option<(&pg_lexicon::Revision, &std::sync::Mutex<PreparedQuerySlot>)>,
        interrupt: &Interrupt,
        mut stop: impl FnMut(u64) -> bool,
        mut emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        if specs.is_empty() {
            return self.plain_over(words, supplied, threads, mem_bytes, interrupt, stop, emit);
        }
        let analyzer = match self.ensure_analyzer(interrupt) {
            Ok(a) => Some(a),
            Err(super::EnsureAnalyzerError::Interrupted) => {
                return Ok(ScreenRun {
                    tally: Tally::default(),
                    distinct: 0,
                    stats: None,
                    queries: None,
                    queries_refused: 0,
                    whole_corpus: self.refusal.is_some(),
                    stopped: true,
                });
            }
            Err(super::EnsureAnalyzerError::Refused(_)) if self.refusal.is_some() => None,
            Err(super::EnsureAnalyzerError::Refused(detail)) => {
                return Err(detail.unwrap_or_else(|| {
                    "cascade layers could not be loaded for queries".to_string()
                }));
            }
        };
        let phonology = analyzer.map_or(&[][..], |a| a.phonology.as_slice());
        let lock = || match &self.answerer {
            Answerer::Screen(screen) => Some(screen.lock().unwrap_or_else(PoisonError::into_inner)),
            Answerer::Refused(_) => None,
        };
        let effective_added = {
            let mut screen = lock();
            let (_guard, plain_added_stems) = TopGuard::attach(screen.as_deref_mut(), supplied);
            added_stems || plain_added_stems
        };
        let mut tally = Tally::default();
        let mut distinct = HashSet::new();
        let mut interned = Reasons {
            added_stems: effective_added,
            ..Reasons::default()
        };
        let fallback_active = effective_added;
        let resolve = |spec: &QuerySpec| {
            let mut q = resolve_with_supplied(&self.grammar, phonology, spec, supplied_entries);
            if fallback_active
                && q.status == MemberStatus::Followed
                && q.undecided.is_none()
                && supplied_entries.iter().any(|e| match &e.state {
                    SuppliedQueryState::Active { tag, .. } => q.mark.tags.contains(tag),
                    _ => false,
                })
            {
                q.undecided = Some(SUPPLIED_ROOTS);
            }
            q
        };
        let plain_first = plain_first_pays(specs);
        let mut early = plain_first.then(|| {
            let every_row: Vec<usize> = (0..words.len()).collect();
            self.plain_rows(
                words,
                &every_row,
                supplied,
                effective_added,
                threads,
                mem_bytes,
                interrupt,
                &mut stop,
            )
        });
        let settled: Vec<bool> = early.as_ref().map_or_else(Vec::new, |(answers, _, _)| {
            answers
                .iter()
                .map(|((verdict, _, _), _)| *verdict == Verdict::No)
                .collect()
        });
        let is_settled = |row: usize| settled.get(row).copied().unwrap_or(false);
        // A plain `no` settles every screened answer, so the chains run only on the other words.
        let live: Vec<usize> = (0..words.len()).filter(|&row| !is_settled(row)).collect();
        let subset = live.len() < words.len();
        let live_words: Cow<[Word]> = if subset {
            Cow::Owned(live.iter().map(|&row| words[row].clone()).collect())
        } else {
            Cow::Borrowed(words)
        };
        // Without a plain answer yet, no query may be narrowed by one.
        let unscreened = vec![false; live_words.len()];
        // Scale the cell budget to `live_words` so expanded `Cells::Answers` stay within `MAX_CELL_BYTES`.
        let query_cell_budget = if subset && !words.is_empty() {
            ((MAX_CELL_BYTES as u128 * live_words.len() as u128) / words.len() as u128) as u64
        } else {
            MAX_CELL_BYTES
        };
        let (mut query_runs, queries_stopped) = match cache {
            Some((lexicon_revision, slot_cache)) => {
                let key = PreparedQueryKey {
                    lexicon_revision: lexicon_revision.clone(),
                    added_stems: effective_added,
                    universe: self.universe(),
                    specs: specs.to_vec(),
                };
                run_queries_cached(
                    self,
                    &key,
                    slot_cache,
                    resolve,
                    supplied.extra_raw(),
                    &live_words,
                    &unscreened,
                    &mut interned,
                    query_cell_budget,
                    interrupt,
                )
            }
            None => run_queries_with_extra(
                self,
                specs,
                resolve,
                supplied.extra_raw(),
                &live_words,
                &unscreened,
                &mut interned,
                query_cell_budget,
                threads,
                interrupt,
            ),
        };
        if subset {
            expand_settled_answers(&mut query_runs, words.len(), is_settled);
        }
        // `screen.not-asked` needs every query's `no` to be proven; with added stems that may be unproven, every word is asked.
        let early_len = early.as_ref().map(|(answers, _, _)| answers.len());
        let asked: Vec<usize> = if queries_stopped.is_some() {
            Vec::new()
        } else {
            (0..early_len.unwrap_or(words.len()))
                .filter(|&row| {
                    let tokens = self.tokenize(&words[row].wordform);
                    is_settled(row)
                        || effective_added
                        || !matches!(tokens, Some(Tokenized::Tokens(_)))
                        || query_runs
                            .iter()
                            .any(|run| run.cell_code(row, &interned, false).0 != Cell::No)
                })
                .collect()
        };
        let not_asked: Timed = ((Verdict::Undecided, Some(NOT_ASKED.to_string()), None), 0);
        let mut plain_answers = vec![not_asked; words.len()];
        let (answered, stats, parallel_plain) = match early.take() {
            Some((answers, stats, parallel)) => {
                let mut by_row: Vec<Option<Timed>> = answers.into_iter().map(Some).collect();
                let kept = asked
                    .iter()
                    .map(|&row| by_row[row].take().expect("each row is asked once"))
                    .collect();
                (kept, stats, parallel)
            }
            None => self.plain_rows(
                words,
                &asked,
                supplied,
                effective_added,
                threads,
                mem_bytes,
                interrupt,
                &mut stop,
            ),
        };
        // A run cut short keeps the rows before the first word still waiting for its plain answer.
        let cut_at = match early_len {
            Some(len) => (len < words.len()).then_some(len),
            None => asked.get(answered.len()).copied(),
        };
        for (&row, timed) in asked.iter().zip(answered) {
            // A plain `no` settles every screened answer; an answer given for all words at once is left as it is.
            if timed.0 .0 == Verdict::No {
                for run in query_runs.iter_mut().filter(|run| !run.refused()) {
                    if let Cells::Answers(answers) = &mut run.cells {
                        answers[row] = Some(QueryAnswer::No);
                    }
                }
            }
            plain_answers[row] = timed;
        }
        if let Some(cut_at) = cut_at {
            plain_answers.truncate(cut_at);
        }
        if queries_stopped.is_some() {
            plain_answers.clear();
        }
        let plain_no: Vec<bool> = (0..words.len())
            .map(|i| {
                plain_answers
                    .get(i)
                    .is_some_and(|((verdict, _, _), _)| *verdict == Verdict::No)
            })
            .collect();
        let staged = *self.template_stage() == StageStatus::Built;
        let mut staged_no_limit = 0usize;
        let mut stopped = cut_at.is_some() || queries_stopped.is_some();
        if queries_stopped.is_none() {
            let mut steps = 0u64;
            for (row_index, ((verdict, reason, unsegmentable_at), used)) in
                plain_answers.into_iter().enumerate()
            {
                if parallel_plain && stop(steps) {
                    stopped = true;
                    break;
                }
                steps = steps.saturating_add(used);
                let word = &words[row_index];
                let staged_no = staged && verdict == Verdict::No;
                if staged {
                    staged_no_limit = row_index + 1;
                }
                tally.add(verdict, reason.as_deref(), word.count);
                distinct.insert(pg_grammar::nfd::nfd(&word.wordform));
                emit(row_of(
                    word,
                    verdict,
                    reason,
                    unsegmentable_at,
                    &query_runs,
                    &interned,
                    row_index,
                    staged_no,
                ))?;
            }
        }
        let counts: Vec<u64> = words.iter().map(|w| w.count).collect();
        let queries = (!query_runs.is_empty())
            .then(|| summary_json(&query_runs, &interned, &counts, &plain_no, staged_no_limit));
        let queries_refused = query_runs.iter().filter(|run| run.refused()).count();
        Ok(ScreenRun {
            tally,
            distinct: distinct.len(),
            stats,
            queries,
            queries_refused,
            whole_corpus: queries_refused > 0 || self.refusal.is_some(),
            stopped,
        })
    }
}

/// Expands `Cells::Answers` computed on the non-settled subset back to `total_rows`, filling settled rows with `No` (or the pass refusal when refused).
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn expand_settled_answers(
    query_runs: &mut [QueryRun],
    total_rows: usize,
    is_settled: impl Fn(usize) -> bool,
) {
    for run in query_runs.iter_mut() {
        if let Cells::Answers(answers) = &mut run.cells {
            let settled_answer = match run.refusal_reason {
                Some(reason) => QueryAnswer::Undecided(reason),
                None => QueryAnswer::No,
            };
            let mut live_answers = std::mem::take(answers).into_iter();
            *answers = (0..total_rows)
                .map(|row| {
                    if is_settled(row) {
                        Some(settled_answer)
                    } else {
                        live_answers.next().expect("a live row has its answer")
                    }
                })
                .collect();
        }
    }
}

/// Whether the plain screen goes first: with enough queries, settling plain-`no` words once saves more than running the plain screen on every word costs.
#[cfg(not(target_arch = "wasm32"))]
fn plain_first_pays(specs: &[QuerySpec]) -> bool {
    specs.len() >= PLAIN_FIRST_QUERIES
}

/// Queries at which the plain screen goes first.
#[cfg(not(target_arch = "wasm32"))]
const PLAIN_FIRST_QUERIES: usize = 4;

/// Words a worker takes at a time: small enough to balance a skewed list, large enough that the counter is not contended.
const BLOCK: usize = 32;

pub(super) type Answer = (Verdict, Option<String>, Option<UnsegmentableAt>);

/// An answer and the screen steps its word used.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
type Timed = (Answer, u64);

/// One worker's finished blocks (block number, answers) and its counters.
#[cfg(not(target_arch = "wasm32"))]
type WorkerDone = (Vec<(usize, Vec<Timed>)>, ScreenStats);

#[cfg(not(target_arch = "wasm32"))]
type WitnessRef<'a> = Option<&'a super::nh_witness::NonHeadWitness>;
#[cfg(target_arch = "wasm32")]
type WitnessRef<'a> = ();

/// The answers to a word list, in input order: made one by one on the caller's screen, or all ready from the workers.
enum Answers<'a> {
    Serial(Option<&'a mut Screen>, bool, WitnessRef<'a>, Option<u64>),
    /// The answers in order, and the steps the words handed out so far used.
    #[cfg(not(target_arch = "wasm32"))]
    Ready(std::vec::IntoIter<Timed>, u64),
}

impl Answers<'_> {
    /// Steps the words handed out so far used.
    fn steps(&self) -> u64 {
        match self {
            Answers::Serial(screen, ..) => screen.as_ref().map_or(0, |screen| screen.stats().steps),
            #[cfg(not(target_arch = "wasm32"))]
            Answers::Ready(_, steps) => *steps,
        }
    }

    /// The answer for `word`; `None` when interrupted or when the workers were interrupted before reaching it.
    fn next(
        &mut self,
        session: &ScreenSession,
        word: &Word,
        interrupt: &Interrupt,
    ) -> Option<Answer> {
        match self {
            Answers::Serial(screen, added_stems, nh_witness, mem_bytes) => {
                if interrupt.why().is_some() {
                    return None;
                }
                #[cfg(not(target_arch = "wasm32"))]
                return Some(session.answer_witnessed(
                    screen.as_deref_mut(),
                    &word.wordform,
                    *added_stems,
                    *nh_witness,
                    *mem_bytes,
                ));
                #[cfg(target_arch = "wasm32")]
                {
                    let ((), _) = (*nh_witness, *mem_bytes);
                    Some(session.answer(screen.as_deref_mut(), &word.wordform, *added_stems))
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            Answers::Ready(answers, steps) => {
                let (answer, used) = answers.next()?;
                *steps = steps.saturating_add(used);
                Some(answer)
            }
        }
    }
}

impl ScreenSession {
    /// Splits `words` into blocks that `threads` workers take in turn, each on its own fork of `primary` (the tables are shared, the working state is not), and returns the answers in input order; the workers' counters are added to `primary`.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn answer_in_parallel<'a>(
        &self,
        primary: &mut Screen,
        words: &[Word],
        added_stems: bool,
        nh_witness: Option<&super::nh_witness::NonHeadWitness>,
        mem_bytes: Option<u64>,
        threads: usize,
        interrupt: &Interrupt,
    ) -> Answers<'a> {
        let blocks = words.len().div_ceil(BLOCK);
        let next = AtomicUsize::new(0);
        let workers = threads.min(blocks);
        let done: Vec<WorkerDone> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let mut screen = primary.fork();
                    let mut witness = nh_witness.map(super::nh_witness::NonHeadWitness::fork);
                    let next = &next;
                    scope.spawn(move || {
                        let mut mine = Vec::new();
                        loop {
                            let block = next.fetch_add(1, Ordering::Relaxed);
                            if block >= blocks {
                                break;
                            }
                            let start = block * BLOCK;
                            let end = (start + BLOCK).min(words.len());
                            let mut answers = Vec::with_capacity(end - start);
                            for w in &words[start..end] {
                                if interrupt.why().is_some() {
                                    break;
                                }
                                let before = screen.stats().steps;
                                let answer = self.answer_witnessed_forked(
                                    Some(&mut screen),
                                    &w.wordform,
                                    added_stems,
                                    witness.as_deref_mut(),
                                    mem_bytes,
                                );
                                answers.push((answer, screen.stats().steps.saturating_sub(before)));
                            }
                            let cut_short = answers.len() < end - start;
                            mine.push((block, answers));
                            if cut_short {
                                break;
                            }
                        }
                        (mine, screen.stats())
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
        let mut by_block: Vec<(usize, Vec<Timed>)> = Vec::with_capacity(blocks);
        for (mine, stats) in done {
            by_block.extend(mine);
            primary.absorb(&stats);
        }
        by_block.sort_by_key(|(block, _)| *block);
        // an interrupted run keeps the words before the first one no worker answered, so the rows stay a prefix in input order
        let mut all: Vec<Timed> = Vec::new();
        for (expected, (block, answers)) in by_block.into_iter().enumerate() {
            if block != expected {
                break;
            }
            let whole = answers.len() == BLOCK.min(words.len() - block * BLOCK);
            all.extend(answers);
            if !whole {
                break;
            }
        }
        Answers::Ready(all.into_iter(), 0)
    }

    #[cfg(target_arch = "wasm32")]
    fn answer_in_parallel<'a>(
        &self,
        _primary: &mut Screen,
        _words: &[Word],
        _added_stems: bool,
        _threads: usize,
        _interrupt: &Interrupt,
    ) -> Answers<'a> {
        unreachable!("wasm32 runs serial")
    }
}

pub(super) fn plain_row_of(
    word: &Word,
    verdict: Verdict,
    reason: Option<String>,
    unsegmentable_at: Option<UnsegmentableAt>,
) -> ScreenRow {
    ScreenRow {
        kind: "screen-row",
        index: word.index,
        wordform: word.wordform.clone(),
        outcome: verdict,
        reason,
        unsegmentable_at,
        uses: Vec::new(),
        affected: None,
        query_reasons: None,
        form: None,
        rule_id: None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub(super) fn row_of(
    word: &Word,
    verdict: Verdict,
    reason: Option<String>,
    unsegmentable_at: Option<UnsegmentableAt>,
    query_runs: &[QueryRun],
    interned: &Reasons,
    row_index: usize,
    staged_no: bool,
) -> ScreenRow {
    let mut row = plain_row_of(word, verdict, reason, unsegmentable_at);
    row.query_reasons = (!query_runs.is_empty())
        .then(|| {
            query_runs
                .iter()
                .filter(|run| !run.refused())
                .filter_map(|run| {
                    run.cell_code(row_index, interned, staged_no)
                        .1
                        .map(|r| (run.name.clone(), r.to_string()))
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .map(RowReasons);
    row.uses = query_runs
        .iter()
        .filter(|run| run.cell_code(row_index, interned, staged_no).0 == Cell::Maybe)
        .map(|run| run.name.clone())
        .collect();
    row.affected = (!query_runs.is_empty()).then(|| {
        affected(
            query_runs
                .iter()
                .map(|run| run.cell_code(row_index, interned, staged_no).0),
            verdict == Verdict::No,
        )
    });
    row
}
