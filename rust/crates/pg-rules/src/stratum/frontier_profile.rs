//! `HC_FRONTIER_STATS=1` counters: the peak size of the *live search frontier* the per-arrival
//! cascade builds — the raw cascade's output, its dedup accumulator, the template battery's
//! output, and the interleaved `apply_mrules`/`apply_templates` recursion depth. This is the
//! bound that survived the memo's removal: it measures the in-flight set one call builds, which
//! no retention policy ever bounded
//! (see `docs/research/live-frontier-memory-bound.md`). Off by default; every field is a plain
//! thread-local max, so disabled cost is one cached env read, no allocation.

use std::cell::Cell;

thread_local! {
    static ENABLED: Cell<Option<bool>> = const { Cell::new(None) };
    static CUR_DEPTH: Cell<u64> = const { Cell::new(0) };
    static MAX_DEPTH: Cell<u64> = const { Cell::new(0) };
    static MAX_LOCAL_LEN: Cell<u64> = const { Cell::new(0) };
    static MAX_LOCAL_BYTES: Cell<u64> = const { Cell::new(0) };
    static MAX_DEDUP_LEN: Cell<u64> = const { Cell::new(0) };
    static MAX_DEDUP_BYTES: Cell<u64> = const { Cell::new(0) };
    static MAX_RAW_CASCADE_LEN: Cell<u64> = const { Cell::new(0) };
    static MAX_RAW_CASCADE_BYTES: Cell<u64> = const { Cell::new(0) };
    static MAX_TEMPLATE_LEN: Cell<u64> = const { Cell::new(0) };
    static MAX_TEMPLATE_BYTES: Cell<u64> = const { Cell::new(0) };
    static MAX_APPLY_MRULES_LEN: Cell<u64> = const { Cell::new(0) };
    static MAX_APPLY_MRULES_BYTES: Cell<u64> = const { Cell::new(0) };
    static MAX_APPLY_TEMPLATES_LEN: Cell<u64> = const { Cell::new(0) };
    static MAX_APPLY_TEMPLATES_BYTES: Cell<u64> = const { Cell::new(0) };
    static MAX_LIVE_WORDS: Cell<u64> = const { Cell::new(0) };
    static MAX_LIVE_BYTES: Cell<u64> = const { Cell::new(0) };
}

/// Cached `HC_FRONTIER_STATS` read (one env lookup per thread).
pub fn enabled() -> bool {
    ENABLED.with(|c| {
        if let Some(v) = c.get() {
            return v;
        }
        let v = std::env::var("HC_FRONTIER_STATS").is_ok();
        c.set(Some(v));
        v
    })
}

/// RAII depth tracker for the mutually-recursive `apply_mrules`/`apply_templates`
/// descent: construct on entry to a frame, drop restores the caller's
/// depth. Only ever constructed when `enabled()` (via `.then(DepthGuard::enter)`), so the
/// no-op cost when disabled is a single `bool` check, no `Cell` traffic.
pub struct DepthGuard;
impl DepthGuard {
    pub fn enter() -> Self {
        let d = CUR_DEPTH.with(|c| {
            let d = c.get() + 1;
            c.set(d);
            d
        });
        MAX_DEPTH.with(|c| c.set(c.get().max(d)));
        DepthGuard
    }
}
impl Drop for DepthGuard {
    fn drop(&mut self) {
        CUR_DEPTH.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

/// The live recursion depth right now, for callers combining it with a durable accumulator's own length into one live-word estimate.
pub fn current_depth() -> u64 {
    CUR_DEPTH.with(Cell::get)
}

macro_rules! recorder {
    ($fn_name:ident, $len_cell:ident, $bytes_cell:ident) => {
        pub fn $fn_name(len: usize, bytes: usize) {
            $len_cell.with(|c| c.set(c.get().max(len as u64)));
            $bytes_cell.with(|c| c.set(c.get().max(bytes as u64)));
        }
    };
}
recorder!(record_local, MAX_LOCAL_LEN, MAX_LOCAL_BYTES);
recorder!(record_dedup, MAX_DEDUP_LEN, MAX_DEDUP_BYTES);
recorder!(
    record_raw_cascade,
    MAX_RAW_CASCADE_LEN,
    MAX_RAW_CASCADE_BYTES
);
recorder!(record_template, MAX_TEMPLATE_LEN, MAX_TEMPLATE_BYTES);
recorder!(
    record_apply_mrules,
    MAX_APPLY_MRULES_LEN,
    MAX_APPLY_MRULES_BYTES
);
recorder!(
    record_apply_templates,
    MAX_APPLY_TEMPLATES_LEN,
    MAX_APPLY_TEMPLATES_BYTES
);

/// The size of the one durable per-stratum dedup accumulator plus the live recursion depth at
/// the moment a word reached it -- the direct replacement metric for the removed
/// `apply_mrules`/`apply_templates` `Vec<Word>` lengths above, which this accumulator's own
/// length now bounds instead of multiplying (`docs/research/live-frontier-memory-bound.md`).
pub fn record_live_words(live: u64) {
    MAX_LIVE_WORDS.with(|c| c.set(c.get().max(live)));
}

/// Bytes-denominated companion to [`record_live_words`]: the caller's own running total of
/// `crate::word::bytes::estimate_word_bytes` over every `Word` this stratum call has retained so far
/// (pushed as a new canonical or folded into one's `alternatives` — either way the payload is
/// retained, so both count), independent of the word-count metric above (a plain frontier
/// depth, not a byte quantity, so it has no byte analog to add in here).
pub fn record_live_bytes(bytes: u64) {
    MAX_LIVE_BYTES.with(|c| c.set(c.get().max(bytes)));
}

/// One word's whole cumulative frontier picture -- snapshot only, never reset.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrontierProfileSnapshot {
    pub max_depth: u64,
    pub max_local_len: u64,
    pub max_local_bytes: u64,
    pub max_dedup_len: u64,
    pub max_dedup_bytes: u64,
    pub max_raw_cascade_len: u64,
    pub max_raw_cascade_bytes: u64,
    pub max_template_len: u64,
    pub max_template_bytes: u64,
    pub max_apply_mrules_len: u64,
    pub max_apply_mrules_bytes: u64,
    pub max_apply_templates_len: u64,
    pub max_apply_templates_bytes: u64,
    pub max_live_words: u64,
    pub max_live_bytes: u64,
}

pub fn snapshot() -> FrontierProfileSnapshot {
    FrontierProfileSnapshot {
        max_depth: MAX_DEPTH.with(Cell::get),
        max_local_len: MAX_LOCAL_LEN.with(Cell::get),
        max_local_bytes: MAX_LOCAL_BYTES.with(Cell::get),
        max_dedup_len: MAX_DEDUP_LEN.with(Cell::get),
        max_dedup_bytes: MAX_DEDUP_BYTES.with(Cell::get),
        max_raw_cascade_len: MAX_RAW_CASCADE_LEN.with(Cell::get),
        max_raw_cascade_bytes: MAX_RAW_CASCADE_BYTES.with(Cell::get),
        max_template_len: MAX_TEMPLATE_LEN.with(Cell::get),
        max_template_bytes: MAX_TEMPLATE_BYTES.with(Cell::get),
        max_apply_mrules_len: MAX_APPLY_MRULES_LEN.with(Cell::get),
        max_apply_mrules_bytes: MAX_APPLY_MRULES_BYTES.with(Cell::get),
        max_apply_templates_len: MAX_APPLY_TEMPLATES_LEN.with(Cell::get),
        max_apply_templates_bytes: MAX_APPLY_TEMPLATES_BYTES.with(Cell::get),
        max_live_words: MAX_LIVE_WORDS.with(Cell::get),
        max_live_bytes: MAX_LIVE_BYTES.with(Cell::get),
    }
}

/// Clear per-word frontier maxima on this thread while preserving the cached env gate.
pub fn reset() {
    CUR_DEPTH.with(|c| c.set(0));
    MAX_DEPTH.with(|c| c.set(0));
    MAX_LOCAL_LEN.with(|c| c.set(0));
    MAX_LOCAL_BYTES.with(|c| c.set(0));
    MAX_DEDUP_LEN.with(|c| c.set(0));
    MAX_DEDUP_BYTES.with(|c| c.set(0));
    MAX_RAW_CASCADE_LEN.with(|c| c.set(0));
    MAX_RAW_CASCADE_BYTES.with(|c| c.set(0));
    MAX_TEMPLATE_LEN.with(|c| c.set(0));
    MAX_TEMPLATE_BYTES.with(|c| c.set(0));
    MAX_APPLY_MRULES_LEN.with(|c| c.set(0));
    MAX_APPLY_MRULES_BYTES.with(|c| c.set(0));
    MAX_APPLY_TEMPLATES_LEN.with(|c| c.set(0));
    MAX_APPLY_TEMPLATES_BYTES.with(|c| c.set(0));
    MAX_LIVE_WORDS.with(|c| c.set(0));
    MAX_LIVE_BYTES.with(|c| c.set(0));
}

/// Test-only control the real `HC_FRONTIER_STATS=1` env gate can't give unit tests: force this
/// thread's counters on and zero them, independent of process environment and other threads.
#[cfg(test)]
pub fn test_reset_and_enable() {
    ENABLED.with(|c| c.set(Some(true)));
    CUR_DEPTH.with(|c| c.set(0));
    MAX_DEPTH.with(|c| c.set(0));
    MAX_LOCAL_LEN.with(|c| c.set(0));
    MAX_LOCAL_BYTES.with(|c| c.set(0));
    MAX_DEDUP_LEN.with(|c| c.set(0));
    MAX_DEDUP_BYTES.with(|c| c.set(0));
    MAX_RAW_CASCADE_LEN.with(|c| c.set(0));
    MAX_RAW_CASCADE_BYTES.with(|c| c.set(0));
    MAX_TEMPLATE_LEN.with(|c| c.set(0));
    MAX_TEMPLATE_BYTES.with(|c| c.set(0));
    MAX_APPLY_MRULES_LEN.with(|c| c.set(0));
    MAX_APPLY_MRULES_BYTES.with(|c| c.set(0));
    MAX_APPLY_TEMPLATES_LEN.with(|c| c.set(0));
    MAX_APPLY_TEMPLATES_BYTES.with(|c| c.set(0));
    MAX_LIVE_WORDS.with(|c| c.set(0));
    MAX_LIVE_BYTES.with(|c| c.set(0));
}
