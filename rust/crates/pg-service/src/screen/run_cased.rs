//! A run over words read under a case policy, each form judged by the rule `check` uses ([`judge_case_policy`]).

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;

use pg_analyzer::intake::{judge_case_policy, CaseEval, FormOutcome};
use pg_analyzer::CaseForm;
use pg_cascade::Interrupt;
use pg_foma::cascade_intersect::query::{resolve, QuerySpec};

use super::outcome::Verdict;
use super::query_run::{run_queries, Cell, Cells, QueryRun, Reasons, MAX_CELL_BYTES};
use super::query_summary::summary_json;
use super::run::{row_of, Answer};
use super::{Answerer, ScreenRow, ScreenRun, ScreenSession, StageStatus, Tally, Word};

/// A word of a cased run: `word.wordform` is screened as written, and the case policy reads `nfd`.
pub(crate) struct CasedWord {
    pub(crate) word: Word,
    pub(crate) nfd: String,
}

/// How far an answer keeps a word: the higher one stands when two forms answer.
fn cell_rank(cell: Cell) -> u8 {
    match cell {
        Cell::Maybe => 2,
        Cell::Undecided => 1,
        Cell::No => 0,
    }
}

fn outcome_of((verdict, reason, _): &Answer) -> FormOutcome {
    match verdict {
        Verdict::Yes => FormOutcome::Accepted,
        Verdict::Undecided => FormOutcome::Stopped,
        Verdict::No if reason.is_some() => FormOutcome::Unsearchable,
        Verdict::No | Verdict::Ignored => FormOutcome::Rejected,
    }
}

/// The answer of a word from its written form's and, when it was screened, its lowercase form's, and which form gave it.
fn combine(
    nfd: &str,
    eval: CaseEval<'_>,
    written: Answer,
    lower: Option<Answer>,
) -> (CaseForm, Answer) {
    let Some(lower) = lower else {
        return (CaseForm::Written, written);
    };
    let judged = judge_case_policy(
        nfd,
        eval,
        |form| {
            if form == nfd {
                written.clone()
            } else {
                lower.clone()
            }
        },
        outcome_of,
        |_| false,
    );
    if let Some(accepted) = judged.accepted {
        return accepted;
    }
    let mut outcomes = judged.outcomes;
    let at = [FormOutcome::Stopped, FormOutcome::Rejected]
        .into_iter()
        .find_map(|wanted| outcomes.iter().position(|(_, o, _)| *o == wanted))
        .unwrap_or(0);
    let (form, _, answer) = outcomes.swap_remove(at);
    (form, answer)
}

impl ScreenSession {
    /// [`ScreenSession::run`] on one thread, also screening the lowercase form `eval` allows where the written one is unsettled.
    pub(crate) fn run_cased(
        &self,
        words: &[CasedWord],
        eval: CaseEval<'_>,
        specs: &[QuerySpec],
        mem_bytes: Option<u64>,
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
        let phonology = self
            .analyzer
            .as_ref()
            .map_or(&[][..], |a| a.phonology.as_slice());
        let staged = *self.template_stage() == StageStatus::Built;
        let mut interned = Reasons::default();
        let interrupt = Interrupt::never();
        let written_words: Vec<Word> = words.iter().map(|w| w.word.clone()).collect();

        let mut written = Vec::with_capacity(words.len());
        let mut stopped = false;
        for word in &written_words {
            if stop(screen.as_deref().map_or(0, |s| s.stats().steps)) {
                stopped = true;
                break;
            }
            written.push(self.answer(screen.as_deref_mut(), &word.wordform));
        }
        let plain_no = |answers: &[Answer], len: usize| -> Vec<bool> {
            (0..len)
                .map(|i| answers.get(i).is_some_and(|a| a.0 == Verdict::No))
                .collect()
        };
        let queries_over =
            |words: &[Word], plain_no: &[bool], interned: &mut Reasons| -> (Vec<QueryRun>, bool) {
                let (runs, stop) = run_queries(
                    self,
                    specs,
                    |spec| resolve(&self.grammar, phonology, spec),
                    words,
                    plain_no,
                    interned,
                    MAX_CELL_BYTES,
                    1,
                    &interrupt,
                );
                (runs, stop.is_some())
            };
        let written_no = plain_no(&written, words.len());
        let (mut query_runs, queries_stopped) =
            queries_over(&written_words, &written_no, &mut interned);

        // The words whose written form leaves something the lowercase form could add.
        let mut lower_rows = Vec::new();
        let mut lower_words = Vec::new();
        if !queries_stopped && screen.is_some() {
            for (row, answer) in written.iter().enumerate() {
                let settled = answer.0 == Verdict::Yes
                    && query_runs.iter().all(|run| {
                        !matches!(run.cells, Cells::Answers(_))
                            || run.cell_code(row, &interned, false).0 == Cell::Maybe
                    });
                if settled {
                    continue;
                }
                if let Some(lower) = eval.lower_fallback(&words[row].nfd) {
                    lower_rows.push(row);
                    lower_words.push(Word {
                        wordform: lower,
                        ..words[row].word.clone()
                    });
                }
            }
        }
        let mut lower = Vec::with_capacity(lower_words.len());
        for (row, word) in lower_rows.iter().zip(&lower_words) {
            if stop(screen.as_deref().map_or(0, |s| s.stats().steps)) {
                // The rows stay a prefix, and no word is answered `no` before its other form is asked.
                stopped = true;
                written.truncate(*row);
                break;
            }
            lower.push(self.answer(screen.as_deref_mut(), &word.wordform));
        }
        lower_words.truncate(lower.len());
        lower_rows.truncate(lower.len());
        let stats = screen.as_ref().map(|screen| screen.stats());
        drop(screen);
        let (lower_runs, lower_queries_stopped) = if lower_words.is_empty() {
            (Vec::new(), false)
        } else {
            let lower_no = plain_no(&lower, lower.len());
            queries_over(&lower_words, &lower_no, &mut interned)
        };
        let queries_stopped = queries_stopped || lower_queries_stopped;
        let lower_at: HashMap<usize, usize> = lower_rows
            .iter()
            .enumerate()
            .map(|(k, row)| (*row, k))
            .collect();

        // Query cells first: they read each form's own plain answer.
        let mut from_lower = vec![false; words.len()];
        for (run, other) in query_runs.iter_mut().zip(lower_runs) {
            if run.refused() {
                continue;
            }
            if other.refused() {
                *run = other;
                continue;
            }
            let cells: Vec<(Cell, Option<u32>)> = (0..words.len())
                .map(|row| {
                    let staged_no = staged && written.get(row).is_some_and(|a| a.0 == Verdict::No);
                    let mut best = run.cell_code(row, &interned, staged_no);
                    if let Some(&k) = lower_at.get(&row) {
                        let cell =
                            other.cell_code(k, &interned, staged && lower[k].0 == Verdict::No);
                        if cell_rank(cell.0) > cell_rank(best.0) {
                            best = cell;
                            from_lower[row] = true;
                        }
                    }
                    let (cell, code) = (best.0, best.1.map(str::to_string));
                    (cell, code.map(|code| interned.id(&code)))
                })
                .collect();
            run.cells = Cells::Merged(cells);
        }

        let mut lower: Vec<Option<Answer>> = lower.into_iter().map(Some).collect();
        let mut forms = Vec::with_capacity(written.len());
        let merged: Vec<Answer> = written
            .into_iter()
            .enumerate()
            .map(|(row, answer)| {
                let other = lower_at.get(&row).and_then(|&k| lower[k].take());
                let (form, answer) = combine(&words[row].nfd, eval, answer, other);
                forms.push(form);
                answer
            })
            .collect();
        let merged_no = plain_no(&merged, words.len());

        let mut tally = Tally::default();
        let mut distinct = HashSet::new();
        let mut staged_no_limit = 0;
        if !queries_stopped {
            for (row, (verdict, reason, at)) in merged.into_iter().enumerate() {
                let word = &written_words[row];
                if staged {
                    staged_no_limit = row + 1;
                }
                tally.add(verdict, reason.as_deref(), word.count);
                distinct.insert(pg_grammar::nfd::nfd(&word.wordform));
                let staged_no = staged && verdict == Verdict::No;
                let mut out = row_of(
                    word,
                    verdict,
                    reason,
                    at,
                    &query_runs,
                    &interned,
                    row,
                    staged_no,
                );
                let kept = match out.affected {
                    Some(affected) => affected != "no",
                    None => verdict != Verdict::No,
                };
                out.form = kept.then(|| match out.affected {
                    Some(_) if from_lower[row] => CaseForm::Lowercase,
                    Some(_) => CaseForm::Written,
                    None => forms[row],
                });
                emit(out)?;
            }
        }
        let counts: Vec<u64> = written_words.iter().map(|w| w.count).collect();
        let queries = (!query_runs.is_empty())
            .then(|| summary_json(&query_runs, &interned, &counts, &merged_no, staged_no_limit));
        let queries_refused = query_runs.iter().filter(|run| run.refused()).count();
        Ok(ScreenRun {
            tally,
            distinct: distinct.len(),
            stats,
            queries,
            queries_refused,
            whole_corpus: queries_refused > 0 || self.refusal.is_some(),
            stopped: stopped || queries_stopped,
        })
    }
}
