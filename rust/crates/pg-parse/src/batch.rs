//! Batch parsing across words (plan §7): the engine is single-threaded *per word* (the M6 memo
//! made within-word parallelism obsolete — no Rust descendant of C#'s
//! `ParallelCombinationRuleCascade`), so all parallelism here is **across** words, via a `rayon`
//! scoped thread pool sized by an explicit `max_threads` (not just rayon's global default — the
//! M9 benchmark matrix needs to run at specific thread counts deliberately).
//!
//! This lives in `pg-parse` (not `pg-cli`) because `pg-parse`'s own module doc says it is the
//! only crate `pg-ffi` and `pg-cli` call — `pg-ffi`'s `hc_parse_batch` FFI entry point (plan
//! §4.2, M8) needs the identical batch-parallelism engine, not a second copy bolted onto the CLI.
//!
//! ## Stack size
//! The analysis cascade recurses to the depth of a word's unapplication chain, deep enough to
//! overflow a default-size thread stack on heavy words (`pg-cli`'s `main()` already works around
//! this on the *main* thread with a 1 GiB worker stack). Rayon pool threads do **not** inherit
//! that; this module configures the pool itself with the same stack size, or heavy words that
//! didn't crash sequentially would crash under `hc_parse_batch`.
//!
//! ## Determinism
//! `Morpher::parse_word` takes `&self` with no interior mutability shared across calls (its only
//! `RefCell`, the M6 memo scope, is created fresh inside each call) — per-word computation shares
//! nothing mutable, so results are byte-identical regardless of `max_threads` or completion order
//! (plan §7, §8 layer 3; enforced by `pg-parse/tests/batch_determinism.rs`).
//!
//! ## Scheduling
//! Words are handed out one at a time from a shared ticket counter (`run_in_ticket_order`), longest-surface-first for `hc_parse_batch` (plan §7, Phase 8a: cut packing slack 2.9× → 1.36× in the C# work — a scheduling optimization, not a correctness requirement) or in input order for `hc_parse_batch_notify` without `longest_first`. Each result goes into its own slot, then the result vector is indexed by original position, so output order is independent of both completion order and thread count.

use std::time::{Duration, Instant};

use crate::morpher::Morpher;
use crate::ParseOutcome;

/// Stack size for each rayon pool worker thread; matches `pg-cli::main`'s main-thread worker stack, since the same recursion-depth risk applies to pool threads.
const WORKER_STACK_SIZE: usize = 1 << 30; // 1 GiB

/// A magic sentinel word that panics only when this crate is built with the `test-panic-hook` feature (off by default). Its sole consumer is `pg-ffi`'s abort-safety test, which needs a real panic raised inside a rayon worker thread on this exact production call path to prove `catch_unwind` at the FFI boundary actually catches an unwind crossing a rayon scope. Embedded NUL bytes make it un-typeable by accident and impossible to collide with any real corpus word.
#[cfg(feature = "test-panic-hook")]
pub const TEST_PANIC_WORD: &str = "\u{0}__hc_test_panic_hook__\u{0}";

/// Shared worker-path test hook; a production-build no-op.
pub fn test_panic_if_requested(word: &str) {
    #[cfg(feature = "test-panic-hook")]
    if word == TEST_PANIC_WORD {
        panic!("hc_parse_batch test-panic-hook: deliberate worker panic");
    }
    #[cfg(not(feature = "test-panic-hook"))]
    let _ = word;
}

/// One word's batch outcome: the parse result plus wall-clock time spent on it (the
/// `BatchCommand` TSV's `elapsedMs` column).
pub struct BatchWordOutcome {
    pub outcome: ParseOutcome,
    pub elapsed: Duration,
}

/// Parse every word in `words` against `morpher`, using up to `max_threads` rayon worker threads
/// (`0` = rayon's default, i.e. `std::thread::available_parallelism()`).
///
/// Returns one `BatchWordOutcome` per input word, in the **same order as `words`** —
/// independent of dispatch/completion order or `max_threads` (see module docs).
///
/// # Panics
/// Panics if the rayon pool fails to build (e.g. `max_threads` combined with OS thread limits) —
/// this mirrors `pg-cli`'s existing `.expect("spawn worker")` treatment of the equivalent
/// main-thread setup failure: an environment problem, not a recoverable parse-time error.
pub fn hc_parse_batch(
    morpher: &Morpher,
    words: &[String],
    max_threads: usize,
) -> Vec<BatchWordOutcome> {
    hc_parse_batch_notify(morpher, words, max_threads, true, &|_, _| {})
}

/// `hc_parse_batch`, with `done(index, outcome)` called on the worker thread as soon as word `index` of `words` has its outcome, in completion order. `longest_first` keeps the longest-surface-first dispatch; without it words start in input order (one ticket at a time), so early results arrive early for a caller that writes rows in order.
pub fn hc_parse_batch_notify(
    morpher: &Morpher,
    words: &[String],
    max_threads: usize,
    longest_first: bool,
    done: &(dyn Fn(usize, &BatchWordOutcome) + Sync),
) -> Vec<BatchWordOutcome> {
    let n = words.len();
    if n == 0 {
        return Vec::new();
    }

    // Longest-surface-first dispatch order; sorting indices (not the words themselves) is what lets the result carry original position independent of this order.
    let mut order: Vec<usize> = (0..n).collect();
    if longest_first {
        order.sort_by_key(|&i| std::cmp::Reverse(words[i].chars().count()));
    }

    run_in_ticket_order(&order, max_threads, |orig_idx| {
        test_panic_if_requested(&words[orig_idx]);
        let start = Instant::now();
        let outcome = morpher.parse_word(&words[orig_idx]);
        let elapsed = start.elapsed();
        let finished = BatchWordOutcome { outcome, elapsed };
        done(orig_idx, &finished);
        finished
    })
}

/// Runs `work(i)` for every `i` in `order` (a permutation of `0..order.len()`) on a pool of `max_threads` (`0` = rayon's default) and returns the results by `i`. Each worker takes the next ticket from a shared counter, so items start in `order` and at most the thread count of them are ahead of the earliest unfinished one.
pub fn run_in_ticket_order<T: Send>(
    order: &[usize],
    max_threads: usize,
    work: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    let n = order.len();
    if n == 0 {
        return Vec::new();
    }
    let mut pool_builder = rayon::ThreadPoolBuilder::new().stack_size(WORKER_STACK_SIZE);
    if max_threads > 0 {
        pool_builder = pool_builder.num_threads(max_threads);
    }
    let pool = pool_builder
        .build()
        .expect("build rayon pool for ordered batch dispatch");
    let slots: Vec<Mutex<Option<T>>> = (0..n).map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    pool.scope(|scope| {
        for _ in 0..pool.current_num_threads() {
            scope.spawn(|_| loop {
                let ticket = next.fetch_add(1, Ordering::Relaxed);
                let Some(&index) = order.get(ticket) else {
                    break;
                };
                let result = work(index);
                *slots[index].lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
            });
        }
    });
    slots
        .into_iter()
        .enumerate()
        .map(|(i, slot)| {
            slot.into_inner()
                .unwrap_or_else(|p| p.into_inner())
                .unwrap_or_else(|| panic!("run_in_ticket_order: index {i} produced no result"))
        })
        .collect()
}
