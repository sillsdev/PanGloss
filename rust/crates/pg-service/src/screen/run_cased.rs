//! A run over words read under a case policy, each form judged by the rule `check` uses ([`judge_case_policy`]).

use std::collections::HashSet;
use std::sync::PoisonError;

use pg_analyzer::intake::{judge_case_policy, CaseEval, FormOutcome};
use pg_analyzer::CaseForm;
use pg_cascade::Interrupt;
use pg_foma::cascade_intersect::query::{
    resolve_with_supplied, MemberStatus, QuerySpec, SuppliedQueryEntry, SuppliedQueryState,
};

use super::outcome::{Verdict, SUPPLIED_ROOTS};
use super::query_run::{run_queries_with_extra, Cell, Cells, Reasons, MAX_CELL_BYTES};
use super::query_summary::summary_json;
use super::run::{row_of, Answer};
use super::supplied::{SuppliedOverlay, TopGuard};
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
    /// [`ScreenSession::run`] on one thread over each word's written form and the lowercase form `eval` allows.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_cased(
        &self,
        words: &[CasedWord],
        eval: CaseEval<'_>,
        specs: &[QuerySpec],
        added_stems: bool,
        supplied: &SuppliedOverlay,
        supplied_entries: &[SuppliedQueryEntry],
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
        let (mut guard, plain_added_stems) = TopGuard::attach(screen.as_deref_mut(), supplied);
        let effective_added = added_stems || plain_added_stems;
        #[cfg(not(target_arch = "wasm32"))]
        let nh_witness = if effective_added {
            None
        } else {
            supplied.nh_witness().map(std::sync::Arc::as_ref)
        };
        let mut forms: Vec<Word> = Vec::new();
        let mut answers: Vec<Answer> = Vec::new();
        // Each answered word's forms, as a range of `forms`: the written one, then the lowercase one if there is one.
        let mut spans = Vec::with_capacity(words.len());
        let mut stopped = false;
        'words: for (row, word) in words.iter().enumerate() {
            let start = forms.len();
            let lower = eval.lower_fallback(&word.nfd).map(|wordform| Word {
                wordform,
                ..word.word.clone()
            });
            for form in std::iter::once(word.word.clone()).chain(lower) {
                // The first word is always finished, so a client that resends the rest makes progress.
                if row > 0 && stop(guard.screen_ref().map_or(0, |s| s.stats().steps)) {
                    stopped = true;
                    forms.truncate(start);
                    answers.truncate(start);
                    break 'words;
                }
                #[cfg(not(target_arch = "wasm32"))]
                let answer = self.answer_witnessed(
                    guard.screen_mut(),
                    &form.wordform,
                    effective_added,
                    nh_witness,
                    mem_bytes,
                );
                #[cfg(target_arch = "wasm32")]
                let answer = self.answer(guard.screen_mut(), &form.wordform, effective_added);
                // Without queries a written `yes` settles the word, so its lowercase form is not screened.
                let settled = specs.is_empty() && answer.0 == Verdict::Yes;
                answers.push(answer);
                forms.push(form);
                if settled {
                    break;
                }
            }
            spans.push(start..forms.len());
        }
        drop(guard);
        let stats = screen.as_ref().map(|screen| screen.stats());
        drop(screen);

        let analyzer = if specs.is_empty() {
            None
        } else {
            match self.ensure_analyzer(interrupt) {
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
            }
        };
        let phonology = analyzer.map_or(&[][..], |a| a.phonology.as_slice());
        let staged = *self.template_stage() == StageStatus::Built;
        let mut interned = Reasons {
            added_stems: effective_added,
            ..Reasons::default()
        };
        let plain_no: Vec<bool> = answers.iter().map(|a| a.0 == Verdict::No).collect();
        let (mut query_runs, _) = run_queries_with_extra(
            self,
            specs,
            |spec| {
                let mut q = resolve_with_supplied(&self.grammar, phonology, spec, supplied_entries);
                if effective_added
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
            },
            supplied.extra_raw(),
            &forms,
            &plain_no,
            &mut interned,
            MAX_CELL_BYTES,
            1,
            &Interrupt::never(),
        );

        // One cell per word and query, the best of its forms'; a refused query is merged too, as its cells are per form.
        let mut from_lower = vec![false; spans.len()];
        for run in &mut query_runs {
            let mut cells = Vec::with_capacity(spans.len());
            for (row, span) in spans.iter().enumerate() {
                let cell_of = |at: usize| run.cell_code(at, &interned, staged && plain_no[at]);
                let mut best = cell_of(span.start);
                for at in span.start + 1..span.end {
                    let cell = cell_of(at);
                    if cell_rank(cell.0) > cell_rank(best.0) {
                        best = cell;
                        from_lower[row] = true;
                    }
                }
                let (cell, code) = (best.0, best.1.map(str::to_string));
                cells.push((cell, code.map(|code| interned.id(&code))));
            }
            run.cells = Cells::Merged(cells);
        }

        let mut tally = Tally::default();
        let mut distinct = HashSet::new();
        let mut answers = answers.into_iter();
        for (row, span) in spans.iter().enumerate() {
            let word = &forms[span.start];
            let written = answers.next().expect("each form has an answer");
            let lower = (span.len() > 1).then(|| answers.next().expect("each form has an answer"));
            let (form, (verdict, reason, at)) = combine(&words[row].nfd, eval, written, lower);
            tally.add(verdict, reason.as_deref(), word.count);
            distinct.insert(pg_grammar::nfd::nfd(&word.wordform));
            let mut out = row_of(
                word,
                verdict,
                reason,
                at,
                &query_runs,
                &interned,
                row,
                false,
            );
            let kept = match out.affected {
                Some(affected) => affected != "no",
                None => verdict != Verdict::No,
            };
            out.form = kept.then(|| match out.affected {
                Some(_) if from_lower[row] => CaseForm::Lowercase,
                Some(_) => CaseForm::Written,
                None => form,
            });
            emit(out)?;
        }
        let counts: Vec<u64> = words
            .iter()
            .take(spans.len())
            .map(|w| w.word.count)
            .collect();
        let queries =
            (!query_runs.is_empty()).then(|| summary_json(&query_runs, &interned, &counts, &[], 0));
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
