//! One request's bounds on a parse: a work cap, a deadline, a word-memory cap and a cancel flag, each replacing the parser's own.

use std::time::Duration;

use pg_rules::stats::StatsCollector;
use pg_rules::stratum::WordBudget;
use pg_rules::trace::{NoopSink, TraceSink};

use crate::morpher::{Morpher, ParseOutcome, ReadingReports};
use crate::ParseOptions;

/// What a caller narrows for one parse. `None` keeps the parser's own bound.
#[derive(Debug, Clone, Default)]
pub struct RunBounds {
    /// Work steps for the word.
    pub work_steps: Option<usize>,
    /// Wall-clock allowance for the word.
    pub timeout: Option<Duration>,
    /// Retained per-word parser state, in bytes.
    pub word_mem_cap: Option<usize>,
    /// Set from elsewhere to stop the word.
    pub cancel: Option<pg_fst::work::CancelFlag>,
}

impl Morpher {
    /// A fresh word allowance: this parser's bounds, narrowed or replaced by `bounds`. The clock starts now.
    pub fn bounded_word_budget(&self, bounds: &RunBounds) -> WordBudget {
        WordBudget::new(bounds.work_steps.unwrap_or(self.work_cap))
            .with_timeout(bounds.timeout.or(self.word_timeout))
            .with_retained_cap(self.capture_cap)
            .with_word_cap(bounds.word_mem_cap.or(self.word_mem_cap))
            .with_cancel(bounds.cancel.clone())
    }

    /// One parse under `budget`, with an optional trace sink and stats collector. The outcome's work count is cumulative within `budget`.
    pub fn parse_word_in_budget(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: Option<&dyn TraceSink>,
        stats: Option<&StatsCollector>,
        budget: &WordBudget,
    ) -> ParseOutcome {
        self.parse_word_core_budgeted(
            word,
            opts,
            trace.unwrap_or(&NoopSink),
            (None, None),
            stats,
            Some(budget),
        )
    }

    /// [`Morpher::parse_word_reports`] under `budget`.
    pub fn parse_word_reports_in_budget(
        &self,
        word: &str,
        opts: &ParseOptions,
        budget: &WordBudget,
    ) -> (ParseOutcome, ReadingReports) {
        self.parse_word_core_spans(word, opts, &NoopSink, (None, None), None, Some(budget))
    }
}
