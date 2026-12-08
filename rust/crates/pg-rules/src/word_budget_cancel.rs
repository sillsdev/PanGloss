//! The cancel half of a [`WordBudget`](crate::stratum::WordBudget): a host flag that stops the search like a cap.

use crate::stratum::WordBudget;

impl WordBudget {
    /// Stops the word when `flag` is set; see [`pg_fst::work::WorkBudget::with_cancel`].
    pub fn with_cancel(mut self, flag: Option<pg_fst::work::CancelFlag>) -> Self {
        self.work = self.work.with_cancel(flag);
        self
    }

    /// Whether the cancel flag stopped this word.
    pub fn cancelled(&self) -> bool {
        self.work.cancelled()
    }
}
