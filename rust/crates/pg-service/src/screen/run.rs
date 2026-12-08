//! One run: every word of a list answered, with the per-word rows streamed out and the totals kept.

use std::collections::{BTreeMap, HashSet};
use std::sync::PoisonError;

use pg_cascade::screen::ScreenStats;
use pg_foma::cascade_intersect::query::{resolve, QuerySpec, ResolvedQuery};
use serde::ser::{Serialize, SerializeMap, Serializer};
use serde::Serialize as SerializeDerive;

use super::outcome::Verdict;
use super::query_run::{affected, run_queries, Cell, QueryRun, Reasons, MAX_CELL_BYTES};
use super::query_summary::summary_json;
use super::{Answerer, ScreenSession};

/// One wordform to answer.
#[derive(Debug, Clone)]
pub struct Word {
    /// The row's `index`: the caller's position for the word (an input line, or a place in a request).
    pub index: usize,
    pub wordform: String,
    /// How many tokens the form stands for; the totals count tokens as well as rows.
    pub count: u64,
}

/// A row's `queries` object: query name to `maybe`, `no` or `undecided`, in query order.
#[derive(Debug, Clone)]
pub struct RowQueries(pub Vec<(String, &'static str)>);

impl Serialize for RowQueries {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (name, label) in &self.0 {
            map.serialize_entry(name, label)?;
        }
        map.end()
    }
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

/// One `screen-row`: the screen's answer for one wordform, and each query's.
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
    /// Query name to `maybe`, `no` or `undecided`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<BTreeMap<String, String>>")
    )]
    pub queries: Option<RowQueries>,
    /// The queries this word may use.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// `maybe` if any query is, else `undecided` if any is, else `no`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected: Option<&'static str>,
    /// The reason code of each undecided query.
    #[serde(skip_serializing_if = "Option::is_none", rename = "queryReasons")]
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<BTreeMap<String, String>>")
    )]
    pub query_reasons: Option<RowReasons>,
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
    fn add(&mut self, verdict: Verdict, reason: Option<&str>, count: u64) {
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

impl ScreenSession {
    /// Answers `words` in order, handing each row to `emit`; an `Err` from `emit` stops the run. `stop` is asked before each word with the screen steps this run has used, and a `true` ends the run there; the parallel path does not ask it.
    pub fn run(
        &self,
        words: &[Word],
        specs: &[QuerySpec],
        mut stop: impl FnMut(u64) -> bool,
        mut emit: impl FnMut(ScreenRow) -> Result<(), String>,
    ) -> Result<ScreenRun, String> {
        let phonology = self
            .analyzer
            .as_ref()
            .map_or(&[][..], |a| a.phonology.as_slice());
        let resolved: Vec<ResolvedQuery> = specs
            .iter()
            .map(|spec| resolve(&self.grammar, phonology, spec))
            .collect();
        let mut interned = Reasons::default();
        let query_runs = run_queries(self, specs, resolved, words, &mut interned, MAX_CELL_BYTES);
        let mut screen = match &self.answerer {
            Answerer::Screen(screen) => Some(screen.lock().unwrap_or_else(PoisonError::into_inner)),
            Answerer::Refused(_) => None,
        };
        if let Some(screen) = screen.as_mut() {
            screen.reset_run_stats();
        }
        let mut tally = Tally::default();
        let mut distinct = HashSet::new();
        let mut stopped = false;
        for (row_index, word) in words.iter().enumerate() {
            let steps = screen.as_ref().map_or(0, |screen| screen.stats().steps);
            if stop(steps) {
                stopped = true;
                break;
            }
            let (verdict, reason) = self.answer(screen.as_deref_mut(), &word.wordform);
            tally.add(verdict, reason.as_deref(), word.count);
            distinct.insert(pg_grammar::nfd::nfd(&word.wordform));
            emit(row_of(
                word,
                verdict,
                reason,
                &query_runs,
                &interned,
                row_index,
            ))?;
        }
        let stats = screen.as_ref().map(|screen| screen.stats());
        drop(screen);
        let counts: Vec<u64> = words.iter().map(|w| w.count).collect();
        let queries =
            (!query_runs.is_empty()).then(|| summary_json(&query_runs, &interned, &counts));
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

fn row_of(
    word: &Word,
    verdict: Verdict,
    reason: Option<String>,
    query_runs: &[QueryRun],
    interned: &Reasons,
    row_index: usize,
) -> ScreenRow {
    let queries = (!query_runs.is_empty()).then(|| {
        RowQueries(
            query_runs
                .iter()
                .map(|run| (run.name.clone(), run.cell(row_index).0.label()))
                .collect(),
        )
    });
    let query_reasons = (!query_runs.is_empty())
        .then(|| {
            query_runs
                .iter()
                .filter_map(|run| {
                    run.cell(row_index)
                        .1
                        .map(|r| (run.name.clone(), interned.code(r).to_string()))
                })
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .map(RowReasons);
    let uses: Vec<String> = query_runs
        .iter()
        .filter(|run| run.cell(row_index).0 == Cell::Maybe)
        .map(|run| run.name.clone())
        .collect();
    let row_affected = (!query_runs.is_empty()).then(|| {
        affected(
            query_runs.iter().map(|run| run.cell(row_index).0),
            verdict == Verdict::No,
        )
    });
    ScreenRow {
        kind: "screen-row",
        index: word.index,
        wordform: word.wordform.clone(),
        outcome: verdict,
        reason,
        queries,
        uses,
        affected: row_affected,
        query_reasons,
    }
}
