//! Opt-in per-thread timing counters for the traversal, read via `pg_fst::profile::snapshot()` and gated on `HC_FST_PROFILE=1` in `pg-cli`.

use std::cell::Cell;

pub(super) fn start() -> Option<web_time::Instant> {
    ENABLED.with(|e| e.get()).then(web_time::Instant::now)
}

/// Ask for timing on the current thread (the counters below are per thread too), after `reset`. Without it no clock is read per traversal.
pub fn enable() {
    ENABLED.with(|e| e.set(true));
}

/// Whether timing is being read on the current thread.
pub fn enabled() -> bool {
    ENABLED.with(|e| e.get())
}

thread_local! {
    /// Timing is read only when a host asks for diagnostics via `enable`, so otherwise no clock is read per traversal.
    static ENABLED: Cell<bool> = const { Cell::new(false) };
    static RUN_CALLS: Cell<u64> = const { Cell::new(0) };
    static RUN_NANOS: Cell<u128> = const { Cell::new(0) };
    static RUN_MAX_NANOS: Cell<u128> = const { Cell::new(0) };
    static NONDET_CALLS: Cell<u64> = const { Cell::new(0) };
    static NONDET_NANOS: Cell<u128> = const { Cell::new(0) };
    static NONDET_MAX_TRAVERSED: Cell<usize> = const { Cell::new(0) };
    static NONDET_TOTAL_TRAVERSED: Cell<u64> = const { Cell::new(0) };
    static DET_CALLS: Cell<u64> = const { Cell::new(0) };
    static DET_NANOS: Cell<u128> = const { Cell::new(0) };
    static DISTINCT_CALLS: Cell<u64> = const { Cell::new(0) };
    static DISTINCT_NANOS: Cell<u128> = const { Cell::new(0) };
    static DISTINCT_MAX_INPUT_LEN: Cell<usize> = const { Cell::new(0) };
    static DISTINCT_TOTAL_INPUT_LEN: Cell<u64> = const { Cell::new(0) };
}

pub(super) fn record_run(elapsed_nanos: u128) {
    RUN_CALLS.with(|c| c.set(c.get() + 1));
    RUN_NANOS.with(|c| c.set(c.get() + elapsed_nanos));
    RUN_MAX_NANOS.with(|c| c.set(c.get().max(elapsed_nanos)));
}

pub(super) fn record_nondet(elapsed_nanos: u128, traversed_len: usize) {
    NONDET_CALLS.with(|c| c.set(c.get() + 1));
    NONDET_NANOS.with(|c| c.set(c.get() + elapsed_nanos));
    NONDET_MAX_TRAVERSED.with(|c| c.set(c.get().max(traversed_len)));
    NONDET_TOTAL_TRAVERSED.with(|c| c.set(c.get() + traversed_len as u64));
}

pub(super) fn record_det(elapsed_nanos: u128) {
    DET_CALLS.with(|c| c.set(c.get() + 1));
    DET_NANOS.with(|c| c.set(c.get() + elapsed_nanos));
}

pub(super) fn record_distinct(elapsed_nanos: u128, input_len: usize) {
    DISTINCT_CALLS.with(|c| c.set(c.get() + 1));
    DISTINCT_NANOS.with(|c| c.set(c.get() + elapsed_nanos));
    DISTINCT_MAX_INPUT_LEN.with(|c| c.set(c.get().max(input_len)));
    DISTINCT_TOTAL_INPUT_LEN.with(|c| c.set(c.get() + input_len as u64));
}

/// (run_calls, run_total_ns, run_max_ns, nondet_calls, nondet_total_ns, nondet_max_traversed, nondet_total_traversed, det_calls, det_total_ns, distinct_calls, distinct_total_ns, distinct_max_input_len, distinct_total_input_len) -- snapshot only, never reset.
#[allow(clippy::type_complexity)]
pub fn snapshot() -> (
    u64,
    u128,
    u128,
    u64,
    u128,
    usize,
    u64,
    u64,
    u128,
    u64,
    u128,
    usize,
    u64,
) {
    (
        RUN_CALLS.with(|c| c.get()),
        RUN_NANOS.with(|c| c.get()),
        RUN_MAX_NANOS.with(|c| c.get()),
        NONDET_CALLS.with(|c| c.get()),
        NONDET_NANOS.with(|c| c.get()),
        NONDET_MAX_TRAVERSED.with(|c| c.get()),
        NONDET_TOTAL_TRAVERSED.with(|c| c.get()),
        DET_CALLS.with(|c| c.get()),
        DET_NANOS.with(|c| c.get()),
        DISTINCT_CALLS.with(|c| c.get()),
        DISTINCT_NANOS.with(|c| c.get()),
        DISTINCT_MAX_INPUT_LEN.with(|c| c.get()),
        DISTINCT_TOTAL_INPUT_LEN.with(|c| c.get()),
    )
}

/// Clear traversal counters on the current thread and turn timing off; call `enable` after it to measure the next word.
pub fn reset() {
    ENABLED.with(|e| e.set(false));
    RUN_CALLS.with(|c| c.set(0));
    RUN_NANOS.with(|c| c.set(0));
    RUN_MAX_NANOS.with(|c| c.set(0));
    NONDET_CALLS.with(|c| c.set(0));
    NONDET_NANOS.with(|c| c.set(0));
    NONDET_MAX_TRAVERSED.with(|c| c.set(0));
    NONDET_TOTAL_TRAVERSED.with(|c| c.set(0));
    DET_CALLS.with(|c| c.set(0));
    DET_NANOS.with(|c| c.set(0));
    DISTINCT_CALLS.with(|c| c.set(0));
    DISTINCT_NANOS.with(|c| c.set(0));
    DISTINCT_MAX_INPUT_LEN.with(|c| c.set(0));
    DISTINCT_TOTAL_INPUT_LEN.with(|c| c.set(0));
}
