//! How a parse pays for work it has already done once: a stored row is charged again, and a search an observer must still see runs with its reservations suspended.

use pg_fst::work::SuspendedWork;

/// Whether work carried out again still counts against the word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayPolicy {
    /// Free: only the stops are polled.
    Free,
    /// Free to the total, but sharing the word's `2 * work_cap` bound (`WorkBudget::suspend_counted`).
    Counted,
}

impl ReplayPolicy {
    /// [`Counted`](Self::Counted) when `counted`, else [`Free`](Self::Free).
    pub fn counted_if(counted: bool) -> Self {
        if counted {
            Self::Counted
        } else {
            Self::Free
        }
    }

    /// Suspends the active budget until the guard drops; `None` when the thread has no budget.
    #[must_use]
    pub fn suspend(self) -> Option<SuspendedWork> {
        pg_fst::work::active_budget().map(|budget| match self {
            Self::Free => budget.suspend(),
            Self::Counted => budget.suspend_counted(),
        })
    }
}

/// Reserves a stored row's `units`; `Err` holds how many were reserved before the budget stopped.
pub(crate) fn charge_stored(units: usize) -> Result<(), u64> {
    for charged in 0..units {
        if !pg_fst::work::consume() {
            return Err(charged as u64);
        }
    }
    Ok(())
}

/// [`charge_stored`] for a twin replay, which the branch census counts; `false` when the budget stopped.
pub(crate) fn charge_twin(units: usize) -> bool {
    let charged = charge_stored(units);
    if crate::branch_census::enabled() {
        crate::branch_census::record_twin_replay(charged.err().unwrap_or(units as u64));
    }
    charged.is_ok()
}
