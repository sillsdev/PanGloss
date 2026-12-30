//! A shared deterministic work allowance for one search, with a scoped adapter for nested matchers.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use web_time::{Duration, Instant};

pub mod external_cancel;
pub mod memo;
pub use external_cancel::{external_cancel_tripped, with_external_cancel};
pub use memo::{
    buckets_of, chunk, grown_buckets, memo_table_cap, table_bytes, Equivalent, MemoOverflow,
    MemoTable, OptionalGenCache, DEFAULT_MEMO_CAP_BYTES, MEMO_POOL_TABLE_COUNT,
};

/// Shared cap state; clones spend the same allowance and observe the same stop reason.
#[derive(Clone)]
pub struct WorkBudget(Rc<State>);

struct State {
    cap: usize,
    /// The used count the search stops at: the cap, lowered after free work so that spent and free work together stay under twice the cap.
    stop_at: Cell<usize>,
    used: Cell<usize>,
    capped: Cell<bool>,
    deadline: Cell<Option<Instant>>,
    timed_out: Cell<bool>,
    /// A bounded sub-search (a compound rule's affixed non-head, PanGloss #905) reached its fixed depth and left readings unexplored. The search goes on; the word reports itself capped.
    depth_capped: Cell<bool>,
    /// Ceiling on capture state one search may hold at once, in estimated bytes (`None` = unbounded).
    retained_cap: Cell<Option<usize>>,
    retained: Cell<usize>,
    retained_peak: Cell<usize>,
    retained_capped: Cell<bool>,
    word_cap: Cell<Option<usize>>,
    word_retained: Cell<usize>,
    word_capped: Cell<bool>,
    /// Bytes optional state holds that the search's own charges may overrun.
    word_optional: Cell<usize>,
    /// Peak bytes held by optional state during this budget's lifetime.
    word_optional_peak: Cell<usize>,
    /// Aggregate byte cap for optional two-generation memo caches (`None` = use default 1 MiB).
    memo_cap: Cell<Option<usize>>,
    /// Bytes currently held by optional memo pool tables (a subset of `word_optional`).
    memo_optional: Cell<usize>,
    /// Bytes currently held by each optional memo pool table slot.
    memo_table_bytes: [Cell<usize>; MEMO_POOL_TABLE_COUNT],
    /// Peak bytes held by optional memo pool tables during this budget's lifetime.
    memo_optional_peak: Cell<usize>,
    /// Bitmask of optional memo tables that rolled over or refused a charge.
    memo_overflow_tables: Cell<u8>,
    /// Units a reservation adds to `used`: one, or zero while work is suspended.
    step: Cell<usize>,
    /// Reservations made while work was suspended: they spend nothing, and they poll the deadline and cancel flag on this count, which keeps moving where `used` does not.
    suspended_units: Cell<usize>,
    /// Whether the innermost suspension is a `suspend_counted` one: only then are free reservations counted against the word's bound, so free work an ordinary `suspend` covers inside a repeated search stays as uncounted as it is anywhere else.
    counting: Cell<bool>,
    /// Free reservations made inside a `suspend_counted` guard.
    counted_units: Cell<usize>,
    /// A flag another thread (or the host) sets to stop this search; read where the deadline is.
    cancel: RefCell<Option<CancelFlag>>,
    cancelled: Cell<bool>,
}

/// The flag a host trips to say a search is no longer wanted; clones share it.
pub type CancelFlag = Arc<AtomicBool>;

// The parser-work meter excludes the size of its own per-word memory instrumentation.
#[allow(dead_code)]
struct WorkStateBeforeWordMeter {
    cap: usize,
    used: Cell<usize>,
    capped: Cell<bool>,
    deadline: Cell<Option<Instant>>,
    timed_out: Cell<bool>,
    retained_cap: Cell<Option<usize>>,
    retained: Cell<usize>,
    retained_peak: Cell<usize>,
    retained_capped: Cell<bool>,
}

/// Default ceiling on the capture state one word's search holds at once, as estimated by `WorkBudget::charge_retained`.
/// This bounds the matcher's accounted register blocks and visited entries, not total process RSS or grammar storage.
pub const DEFAULT_RETAINED_CAP_BYTES: usize = 256 * 1024 * 1024;

/// Reservations between clock reads: a read costs about 90 instructions, and a timeout overshoots by at most this many units.
const DEADLINE_POLL_INTERVAL: usize = 64;

/// Work spent plus free work of `suspend_counted` guards may reach this multiple of the cap. Ordinary `suspend` (tree trace, stats, partials, synthesis skip, `site_filter::suspend_if_skipped`) is not counted, so it is bounded by deadline and cancel alone; `Recorder` replays and twin reruns use `suspend_counted`.
const SUSPENDED_CAP_FACTOR: usize = 2;

thread_local! {
    static ACTIVE: RefCell<Option<WorkBudget>> = const { RefCell::new(None) };
    static ACTIVE_KEY: Cell<usize> = const { Cell::new(0) };
}

impl WorkBudget {
    pub fn new(cap: usize) -> Self {
        let budget = Self(Rc::new(State {
            cap,
            stop_at: Cell::new(cap),
            used: Cell::new(0),
            capped: Cell::new(false),
            deadline: Cell::new(None),
            timed_out: Cell::new(false),
            depth_capped: Cell::new(false),
            retained_cap: Cell::new(Some(DEFAULT_RETAINED_CAP_BYTES)),
            retained: Cell::new(0),
            retained_peak: Cell::new(0),
            retained_capped: Cell::new(false),
            word_cap: Cell::new(None),
            word_retained: Cell::new(0),
            word_capped: Cell::new(false),
            word_optional: Cell::new(0),
            word_optional_peak: Cell::new(0),
            memo_cap: Cell::new(Some(DEFAULT_MEMO_CAP_BYTES)),
            memo_optional: Cell::new(0),
            memo_table_bytes: [const { Cell::new(0) }; MEMO_POOL_TABLE_COUNT],
            memo_optional_peak: Cell::new(0),
            memo_overflow_tables: Cell::new(0),
            step: Cell::new(1),
            suspended_units: Cell::new(0),
            counting: Cell::new(false),
            counted_units: Cell::new(0),
            cancel: RefCell::new(None),
            cancelled: Cell::new(false),
        }));
        pg_cost::discount_bytes(
            std::mem::size_of::<State>() - std::mem::size_of::<WorkStateBeforeWordMeter>(),
        );
        budget
    }

    /// Set the separate ceiling for retained per-word parser state (`None` means unbounded).
    pub fn with_word_cap(self, cap: Option<usize>) -> Self {
        self.0.word_cap.set(cap);
        self
    }

    /// The per-word parser-state ceiling, if one is set.
    pub fn word_cap(&self) -> Option<usize> {
        self.0.word_cap.get()
    }

    /// Reserve counted bytes before retaining parser state.
    pub fn charge_word(&self, bytes: usize) -> bool {
        if self.0.word_capped.get() {
            return false;
        }
        let total = self.0.word_retained.get().saturating_add(bytes);
        if self.0.word_cap.get().is_some_and(|cap| total > cap) {
            self.0.word_capped.set(true);
            self.0.capped.set(true);
            return false;
        }
        self.0.word_retained.set(total);
        true
    }

    /// Reserve bytes for optional state that yields to the search: `charge_word` ignores them, so they never change whether a word hits the ceiling. A refusal leaves the search running.
    pub fn try_charge_optional(&self, bytes: usize) -> bool {
        let total = self
            .0
            .word_retained
            .get()
            .saturating_add(self.0.word_optional.get())
            .saturating_add(bytes);
        if self.0.word_capped.get() || self.0.word_cap.get().is_some_and(|cap| total > cap) {
            return false;
        }
        let next_optional = self.0.word_optional.get().saturating_add(bytes);
        self.0.word_optional.set(next_optional);
        if next_optional > self.0.word_optional_peak.get() {
            self.0.word_optional_peak.set(next_optional);
        }
        true
    }

    /// Set the aggregate byte cap for optional two-generation memo caches.
    pub fn with_memo_cap(self, cap: Option<usize>) -> Self {
        self.0.memo_cap.set(cap);
        self
    }

    /// The configured aggregate byte cap for optional memo caches, if set.
    pub fn memo_cap(&self) -> Option<usize> {
        self.0.memo_cap.get()
    }

    /// The per-table fair-share byte cap derived from the aggregate memo pool cap.
    pub fn memo_table_cap(&self) -> usize {
        memo_table_cap(self.0.memo_cap.get().unwrap_or(DEFAULT_MEMO_CAP_BYTES))
    }

    /// Reserve bytes for `table` against its fair share, the shared memo pool cap, and `word_cap` headroom.
    pub fn try_charge_memo_table(&self, table: MemoTable, bytes: usize) -> bool {
        let pool_cap = self.0.memo_cap.get().unwrap_or(DEFAULT_MEMO_CAP_BYTES);
        let slot = table.pool_index();
        if let Some(idx) = slot {
            let next_table = self.0.memo_table_bytes[idx].get().saturating_add(bytes);
            if next_table > memo_table_cap(pool_cap) {
                return false;
            }
        }
        if !self.try_charge_memo_optional(bytes) {
            return false;
        }
        if let Some(idx) = slot {
            self.0.memo_table_bytes[idx]
                .set(self.0.memo_table_bytes[idx].get().saturating_add(bytes));
        }
        true
    }

    /// Return bytes reserved for `table` with `try_charge_memo_table`.
    pub fn release_memo_table(&self, table: MemoTable, bytes: usize) {
        if let Some(idx) = table.pool_index() {
            self.0.memo_table_bytes[idx].set(
                self.0.memo_table_bytes[idx]
                    .get()
                    .checked_sub(bytes)
                    .expect("optional memo table released more bytes than were reserved"),
            );
        }
        self.release_memo_optional(bytes);
    }

    /// Whether `bytes` fits within `table`'s fair share, the memo pool cap, and `word_cap` after releasing `reclaimable` bytes.
    pub(crate) fn can_charge_memo_table(
        &self,
        table: MemoTable,
        bytes: usize,
        reclaimable: usize,
    ) -> bool {
        let pool_cap = self.0.memo_cap.get().unwrap_or(DEFAULT_MEMO_CAP_BYTES);
        if let Some(idx) = table.pool_index() {
            let held_table = self.0.memo_table_bytes[idx]
                .get()
                .saturating_sub(reclaimable);
            if held_table.saturating_add(bytes) > memo_table_cap(pool_cap) {
                return false;
            }
        }
        self.can_charge_memo_optional(bytes, reclaimable)
    }

    /// Bytes currently charged for `table` on this budget.
    pub fn memo_table_bytes(&self, table: MemoTable) -> usize {
        table
            .pool_index()
            .map_or(0, |idx| self.0.memo_table_bytes[idx].get())
    }

    /// Reserve bytes against both the shared optional-memo pool cap and `word_cap` headroom.
    pub fn try_charge_memo_optional(&self, bytes: usize) -> bool {
        let pool_cap = self.0.memo_cap.get().unwrap_or(DEFAULT_MEMO_CAP_BYTES);
        let next_pool = self.0.memo_optional.get().saturating_add(bytes);
        if next_pool > pool_cap || !self.try_charge_optional(bytes) {
            return false;
        }
        self.0.memo_optional.set(next_pool);
        if next_pool > self.0.memo_optional_peak.get() {
            self.0.memo_optional_peak.set(next_pool);
        }
        true
    }

    /// Return bytes reserved with `try_charge_memo_optional`.
    pub fn release_memo_optional(&self, bytes: usize) {
        self.0.memo_optional.set(
            self.0
                .memo_optional
                .get()
                .checked_sub(bytes)
                .expect("optional memo memory released more bytes than were reserved"),
        );
        self.release_optional(bytes);
    }

    /// Optional memo pool bytes currently charged on this budget.
    pub fn memo_optional_bytes(&self) -> usize {
        self.0.memo_optional.get()
    }

    /// Peak optional memo pool bytes charged on this budget.
    pub fn memo_optional_peak(&self) -> usize {
        self.0.memo_optional_peak.get()
    }

    /// Whether `bytes` fits within both the optional-memo pool cap and `word_cap` after releasing up to `reclaimable` bytes.
    pub(crate) fn can_charge_memo_optional(&self, bytes: usize, reclaimable: usize) -> bool {
        let pool_cap = self.0.memo_cap.get().unwrap_or(DEFAULT_MEMO_CAP_BYTES);
        let pool_held = self.0.memo_optional.get().saturating_sub(reclaimable);
        if pool_held.saturating_add(bytes) > pool_cap {
            return false;
        }
        self.can_charge_optional(bytes, reclaimable)
    }

    /// Records that `table` rolled over or had an optional charge refused.
    pub fn record_memo_overflow(&self, table: MemoTable) {
        self.0
            .memo_overflow_tables
            .set(self.0.memo_overflow_tables.get() | table.bit());
    }

    /// Overflow telemetry across all optional memo tables on this budget.
    pub fn memo_overflow(&self) -> MemoOverflow {
        MemoOverflow {
            tables: self.0.memo_overflow_tables.get(),
            peak_optional_bytes: self.0.memo_optional_peak.get(),
        }
    }

    /// Whether any optional memo table rolled over or had a charge refused.
    pub fn memo_capped(&self) -> bool {
        self.0.memo_overflow_tables.get() != 0
    }

    /// Optional bytes currently charged on this budget.
    pub fn optional_bytes(&self) -> usize {
        self.0.word_optional.get()
    }

    /// Peak optional bytes charged on this budget.
    pub fn optional_peak(&self) -> usize {
        self.0.word_optional_peak.get()
    }

    /// Return bytes reserved with `try_charge_optional`.
    pub fn release_optional(&self, bytes: usize) {
        self.0.word_optional.set(
            self.0
                .word_optional
                .get()
                .checked_sub(bytes)
                .expect("optional memory released more bytes than were reserved"),
        );
    }

    /// Whether `bytes` fits within `word_cap` after releasing up to `reclaimable` optional bytes.
    pub(crate) fn can_charge_optional(&self, bytes: usize, reclaimable: usize) -> bool {
        if self.0.word_capped.get() {
            return false;
        }
        let Some(cap) = self.0.word_cap.get() else {
            return true;
        };
        let held = self.0.word_optional.get().saturating_sub(reclaimable);
        self.0
            .word_retained
            .get()
            .saturating_add(held)
            .saturating_add(bytes)
            <= cap
    }

    /// Ceiling bytes the search's own retained state leaves free (`None` when unmetered).
    pub fn word_headroom(&self) -> Option<usize> {
        self.0
            .word_cap
            .get()
            .map(|cap| cap.saturating_sub(self.0.word_retained.get()))
    }

    /// Return counted bytes when the corresponding parser state is dropped.
    pub fn release_word(&self, bytes: usize) {
        self.0.word_retained.set(
            self.0
                .word_retained
                .get()
                .checked_sub(bytes)
                .expect("word memory released more bytes than were charged"),
        );
    }

    /// Whether the per-word parser-state ceiling stopped the search.
    pub fn word_capped(&self) -> bool {
        self.0.word_capped.get()
    }

    fn word_metered(&self) -> bool {
        self.0.word_cap.get().is_some()
    }

    /// Replace the retained-capture ceiling (`None` = unbounded).
    pub fn with_retained_cap(self, cap: Option<usize>) -> Self {
        self.0.retained_cap.set(cap);
        self
    }

    /// Reserve estimated live capture bytes. A failed reservation latches a memory stop as well as an incomplete search.
    pub fn charge_retained(&self, bytes: usize) -> bool {
        let total = self.0.retained.get().saturating_add(bytes);
        if self.0.retained_cap.get().is_some_and(|cap| total > cap) {
            self.0.retained_capped.set(true);
            self.0.capped.set(true);
            return false;
        }
        self.0.retained.set(total);
        self.0
            .retained_peak
            .set(self.0.retained_peak.get().max(total));
        true
    }

    /// Return `bytes` previously charged once the matcher drops that state.
    pub fn release_retained(&self, bytes: usize) {
        self.0
            .retained
            .set(self.0.retained.get().saturating_sub(bytes));
    }

    /// Capture bytes charged right now.
    pub fn retained(&self) -> usize {
        self.0.retained.get()
    }

    /// The most capture bytes this budget ever had charged at once.
    pub fn retained_peak(&self) -> usize {
        self.0.retained_peak.get()
    }

    /// Whether the retained-capture ceiling (not the step cap) stopped the search.
    pub fn retained_capped(&self) -> bool {
        self.0.retained_capped.get()
    }

    pub fn with_timeout(self, timeout: Option<Duration>) -> Self {
        self.0.deadline.set(timeout.map(|d| Instant::now() + d));
        self
    }

    /// Stop the search when `flag` is set. The flag is read where the deadline is, so a cancel is seen within one poll interval of reservations; a stop it causes latches `capped` as well, so every caller that ends on a cap ends on it.
    pub fn with_cancel(self, flag: Option<CancelFlag>) -> Self {
        *self.0.cancel.borrow_mut() = flag;
        self
    }

    /// Whether the cancel flag, rather than a cap or the deadline, stopped the search.
    pub fn cancelled(&self) -> bool {
        self.0.cancelled.get()
    }

    /// The instant after which this budget stops, if it has a timeout.
    pub fn deadline(&self) -> Option<Instant> {
        self.0.deadline.get()
    }

    /// The time left before the deadline, if this budget has a timeout.
    pub fn remaining(&self) -> Option<Duration> {
        self.deadline()
            .map(|at| at.saturating_duration_since(Instant::now()))
    }

    /// Replace the stop instant, so a second budget can share another's timeout.
    pub fn with_deadline(self, deadline: Option<Instant>) -> Self {
        self.0.deadline.set(deadline);
        self
    }

    /// Reserve one work unit before exploring a branch or materializing a candidate.
    /// Failed reservations latch the reason and never advance the counter beyond the cap.
    pub fn consume(&self) -> bool {
        if self.0.step.get() == 0 {
            return self.consume_suspended();
        }
        let stopped = if self.0.used.get().is_multiple_of(DEADLINE_POLL_INTERVAL) {
            self.stopped()
        } else {
            self.exhausted()
        };
        if stopped {
            return false;
        }
        self.0
            .used
            .set(self.0.used.get().saturating_add(self.0.step.get()));
        true
    }

    /// A reservation while work is suspended: nothing is spent, but the unit is counted, and the word stops as capped, exactly as at the cap, once the work spent and the work done for free together reach twice the cap. The deadline and cancel flag are polled on the suspended count, which keeps moving where `used` does not.
    fn consume_suspended(&self) -> bool {
        if self.0.counting.get() {
            let counted = self.0.counted_units.get();
            if self.0.used.get().saturating_add(counted)
                >= self.0.cap.saturating_mul(SUSPENDED_CAP_FACTOR)
            {
                self.0.capped.set(true);
                return false;
            }
            self.0.counted_units.set(counted.saturating_add(1));
        }
        let units = self.0.suspended_units.get();
        self.0.suspended_units.set(units.saturating_add(1));
        if units.is_multiple_of(DEADLINE_POLL_INTERVAL) {
            !self.stopped()
        } else {
            !self.exhausted()
        }
    }

    /// Free reservations made inside `suspend_counted` guards; with `used` they are the word's real work on a path that reruns searches for free.
    pub fn counted_free(&self) -> usize {
        self.0.counted_units.get()
    }

    /// Run synchronous work that reserves units without spending any, until the guard drops: a caller that has already paid a stored cost for work it must still carry out, so an observer sees every event of the real search while the total stays that of the stored cost. Reservations still check the stops.
    pub fn suspend(&self) -> SuspendedWork {
        SuspendedWork {
            budget: self.clone(),
            previous: self.0.step.replace(0),
            previous_counting: self.0.counting.replace(false),
            counted: false,
        }
    }

    /// `suspend` for work that really repeats a search whose cost was charged once: its reservations are counted, and the word stops as capped, exactly as at the cap, once the work spent and the work counted here together reach twice the cap. Cancel and deadline are polled as in any suspension.
    pub fn suspend_counted(&self) -> SuspendedWork {
        // Stay uncounted when nested inside an ordinary `suspend()` guard.
        let counted = !(self.0.step.get() == 0 && !self.0.counting.get());
        SuspendedWork {
            budget: self.clone(),
            previous: self.0.step.replace(0),
            previous_counting: self.0.counting.replace(counted),
            counted,
        }
    }

    /// A poll at the cap latches exhaustion even when the last reservation succeeded.
    pub fn stopped(&self) -> bool {
        if self.exhausted() {
            return true;
        }
        if self.0.deadline.get().is_some_and(|d| Instant::now() >= d) {
            self.0.timed_out.set(true);
            return true;
        }
        // A budget that carries a cancel flag also answers to the host's polled cancel (`with_external_cancel`).
        let tripped = self
            .0
            .cancel
            .borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed) || external_cancel_tripped());
        if tripped {
            self.0.cancelled.set(true);
            self.0.capped.set(true);
            return true;
        }
        false
    }

    /// The deterministic half of `stopped`: latched stops and the cap, without reading the clock.
    fn exhausted(&self) -> bool {
        if self.0.capped.get() || self.0.timed_out.get() {
            return true;
        }
        if self.0.used.get() >= self.0.stop_at.get() {
            self.0.capped.set(true);
            return true;
        }
        false
    }

    pub fn used(&self) -> usize {
        self.0.used.get()
    }

    /// Whether two handles refer to the same allowance.
    pub fn same_as(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    pub fn capped(&self) -> bool {
        self.0.capped.get()
    }

    pub fn timed_out(&self) -> bool {
        self.0.timed_out.get()
    }

    /// Whether a bounded sub-search stopped at its fixed depth; see `note_depth_capped`.
    pub fn depth_capped(&self) -> bool {
        self.0.depth_capped.get()
    }

    /// Install this explicit budget for synchronous matcher calls on the current thread.
    /// Nested scopes restore their caller on drop, including during unwinding. The guard
    /// cannot cross threads. Standalone calls outside a scope retain their uncapped behavior.
    pub fn enter(&self) -> WorkScope {
        let previous = ACTIVE.with(|active| active.replace(Some(self.clone())));
        let previous_key = ACTIVE_KEY.with(|key| key.replace(Rc::as_ptr(&self.0) as usize));
        WorkScope {
            current: self.clone(),
            previous,
            previous_key,
        }
    }
}

/// Capture the current allowance for a synchronous diagnostic scope.
pub fn active_budget() -> Option<WorkBudget> {
    ACTIVE.with(|active| active.borrow().clone())
}

/// Identity of the active budget, or zero outside a scope. A consumer retaining this key must
/// also retain the budget, so its allocation cannot be reused for a different budget.
#[inline]
pub fn active_budget_key() -> usize {
    ACTIVE_KEY.with(Cell::get)
}

/// Charges owned by one retained parser collection. Moving this value transfers the charge.
#[derive(Default)]
pub struct WordMemory {
    budget: Option<WorkBudget>,
    bytes: usize,
}

impl WordMemory {
    pub fn active() -> Self {
        Self {
            budget: active_budget().filter(WorkBudget::word_metered),
            bytes: 0,
        }
    }

    pub fn charge(&mut self, bytes: usize) -> bool {
        let Some(budget) = &self.budget else {
            return true;
        };
        if !budget.charge_word(bytes) {
            return false;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        true
    }

    /// Whether charges are counted against a word ceiling at all.
    pub fn metered(&self) -> bool {
        self.budget.is_some()
    }

    /// Returns up to `bytes` of this collection's own charge, for state it dropped.
    pub fn release(&mut self, bytes: usize) {
        let Some(budget) = &self.budget else { return };
        let bytes = bytes.min(self.bytes);
        budget.release_word(bytes);
        self.bytes -= bytes;
    }

    pub fn absorb(&mut self, mut other: Self) {
        if other.bytes == 0 {
            return;
        }
        assert!(
            self.budget
                .as_ref()
                .zip(other.budget.as_ref())
                .is_some_and(|(a, b)| a.same_as(b)),
            "word memory budgets differ"
        );
        self.bytes = self.bytes.saturating_add(other.bytes);
        other.bytes = 0;
    }
}

impl Drop for WordMemory {
    fn drop(&mut self) {
        if let Some(budget) = &self.budget {
            budget.release_word(self.bytes);
        }
    }
}

/// Spending resumes when this drops; see `WorkBudget::suspend`.
#[must_use]
pub struct SuspendedWork {
    budget: WorkBudget,
    previous: usize,
    previous_counting: bool,
    counted: bool,
}

impl Drop for SuspendedWork {
    fn drop(&mut self) {
        let state = &self.budget.0;
        state.step.set(self.previous);
        state.counting.set(self.previous_counting);
        if self.counted {
            let room = state
                .cap
                .saturating_mul(SUSPENDED_CAP_FACTOR)
                .saturating_sub(state.counted_units.get());
            state.stop_at.set(state.stop_at.get().min(room));
        }
    }
}

/// Restores the preceding thread-local budget when synchronous work finishes.
#[must_use]
pub struct WorkScope {
    current: WorkBudget,
    previous: Option<WorkBudget>,
    previous_key: usize,
}

impl Drop for WorkScope {
    fn drop(&mut self) {
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            assert!(
                active
                    .as_ref()
                    .is_some_and(|b| Rc::ptr_eq(&b.0, &self.current.0)),
                "work budget scopes must be dropped in nesting order"
            );
            *active = self.previous.take();
        });
        ACTIVE_KEY.with(|key| key.set(self.previous_key));
    }
}

/// Charge the installed search budget; standalone operations have no allowance to consume.
pub fn consume() -> bool {
    ACTIVE.with(|active| active.borrow().as_ref().is_none_or(WorkBudget::consume))
}

/// Charge capture state to the installed budget; standalone operations are unbounded.
pub fn charge_retained(bytes: usize) -> bool {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .is_none_or(|b| b.charge_retained(bytes))
    })
}

/// Return capture state charged with `charge_retained`.
pub fn release_retained(bytes: usize) {
    ACTIVE.with(|active| {
        if let Some(b) = active.borrow().as_ref() {
            b.release_retained(bytes);
        }
    });
}

/// Record on the installed budget that a bounded sub-search stopped at its fixed depth with readings unexplored. It stops nothing: later work still runs, and the word reports itself capped. Standalone operations have no word to report on.
pub fn note_depth_capped() {
    ACTIVE.with(|active| {
        if let Some(b) = active.borrow().as_ref() {
            b.0.depth_capped.set(true);
        }
    });
}

/// Whether the installed budget is suspended, so work done now is not charged.
pub fn suspended() -> bool {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .is_some_and(|b| b.0.step.get() == 0)
    })
}

/// Poll the installed search budget without charging another unit.
pub fn stopped() -> bool {
    ACTIVE.with(|active| active.borrow().as_ref().is_some_and(WorkBudget::stopped))
}

#[cfg(test)]
mod tests;
