//! One request's bounds on a parse: a work cap, a deadline, a word-memory cap and a cancel flag, each replacing the parser's own.

use std::time::Duration;

use pg_rules::stratum::WordBudget;

use crate::morpher::Morpher;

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
            .with_memo_cap(self.memo_cap_bytes)
            .with_cancel(bounds.cancel.clone())
    }
}
