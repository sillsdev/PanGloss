//! The multi-thread `batch` row writer: each word's row is formatted by the worker that parsed it and written to the TSV as soon as every earlier row has been written, so the file is always an in-order prefix of the final file and a killed run loses only the rows still in flight (#1263).

use std::collections::BTreeMap;
use std::io::BufWriter;
use std::io::Write;
use std::sync::Mutex;

use pg_parse::BatchWordOutcome;
use pg_service::ops::parse::ParseStatus;

use super::{write_batch_row, BatchRowFlags, BatchRowTail};

/// The words by outcome that the closing `batch complete` line reports.
#[derive(Default)]
pub(super) struct BatchCounts {
    pub(super) parsed: u64,
    pub(super) skipped: u64,
    pub(super) capped: u64,
    pub(super) timed_out: u64,
}

impl BatchCounts {
    pub(super) fn add(&mut self, other: &Self) {
        self.parsed += other.parsed;
        self.skipped += other.skipped;
        self.capped += other.capped;
        self.timed_out += other.timed_out;
    }
}

/// Rows finished out of order wait here until the next row in input order arrives. Words start in input order, so the buffer holds about the thread count of rows plus whatever finished behind a slow word.
pub(super) struct OrderedRows<'a> {
    state: Mutex<State>,
    w: Mutex<&'a mut BufWriter<Box<dyn Write + Send>>>,
    flush_each_batch: bool,
}

struct State {
    next: usize,
    pending: BTreeMap<usize, Vec<u8>>,
    /// A thread is writing ready rows; others only add theirs to `pending`.
    writing: bool,
    peak_pending: usize,
    error: Option<String>,
    counts: BatchCounts,
}

impl<'a> OrderedRows<'a> {
    /// `first` is the index of the first row this run writes.
    pub(super) fn new(
        w: &'a mut BufWriter<Box<dyn Write + Send>>,
        first: usize,
        flush_each_batch: bool,
    ) -> Self {
        Self {
            state: Mutex::new(State {
                next: first,
                pending: BTreeMap::new(),
                writing: false,
                peak_pending: 0,
                error: None,
                counts: BatchCounts::default(),
            }),
            w: Mutex::new(w),
            flush_each_batch,
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Adds row `index`. The thread that finds no writer takes over: it writes every ready row, one flush per batch, with the state lock released, and stops when nothing is ready.
    fn insert(&self, index: usize, row: Vec<u8>) {
        let mut state = self.state();
        state.pending.insert(index, row);
        state.peak_pending = state.peak_pending.max(state.pending.len());
        if state.writing || state.error.is_some() {
            return;
        }
        state.writing = true;
        loop {
            let mut ready = Vec::new();
            loop {
                let next = state.next;
                let Some(row) = state.pending.remove(&next) else {
                    break;
                };
                state.next += 1;
                ready.push(row);
            }
            if ready.is_empty() {
                state.writing = false;
                return;
            }
            drop(state);
            let wrote = {
                let mut w = self.w.lock().unwrap_or_else(|poison| poison.into_inner());
                ready
                    .iter()
                    .try_for_each(|row| w.write_all(row))
                    .and_then(|()| {
                        if self.flush_each_batch {
                            w.flush()
                        } else {
                            Ok(())
                        }
                    })
            };
            state = self.state();
            if let Err(e) = wrote {
                state.error = Some(e.to_string());
                state.writing = false;
                return;
            }
        }
    }

    /// The most rows the buffer held at once.
    #[cfg(test)]
    fn peak_pending(&self) -> usize {
        self.state().peak_pending
    }

    /// The counts, or the first write error.
    pub(super) fn finish(self) -> Result<BatchCounts, String> {
        let state = self
            .state
            .into_inner()
            .unwrap_or_else(|poison| poison.into_inner());
        debug_assert!(state.pending.is_empty(), "a row never arrived");
        match state.error {
            Some(e) => Err(e),
            None => Ok(state.counts),
        }
    }
}

/// Formats word `index`'s row and hands it to the writer; returns the stderr line a timeout or cap earns, for the caller to print.
pub(super) fn record(
    rows: &OrderedRows<'_>,
    index: usize,
    word: &str,
    r: &BatchWordOutcome,
    flags: BatchRowFlags,
    screened: bool,
) -> Option<String> {
    let mut tally = BatchCounts::default();
    let (status, signature, note) = classify(&r.outcome, screened, index, word, &mut tally);
    let mut row = Vec::new();
    write_batch_row(
        &mut row,
        index,
        word,
        r.elapsed.as_millis(),
        status,
        &signature,
        BatchRowTail::new(flags, &r.outcome),
    )
    .expect("a row formats into memory");
    rows.state().counts.add(&tally);
    rows.insert(index, row);
    note
}

/// The status of a word `--screen-first skip` did not parse.
pub(crate) const SCREENED: &str = "SCREENED";

/// The status of a word past the `--max-words` limit.
pub(crate) const NOT_PARSED: &str = "NOTPARSED";

/// The row's status and signature columns, and the stderr line a timeout or cap earns; counts the word in `tally`, except a screened word, which was not parsed.
pub(super) fn classify(
    outcome: &pg_parse::ParseOutcome,
    screened: bool,
    index: usize,
    word: &str,
    tally: &mut BatchCounts,
) -> (&'static str, String, Option<String>) {
    if screened {
        return (SCREENED, "-".to_string(), None);
    }
    let status = ParseStatus::of(outcome).as_str();
    let mut note = None;
    let signature = match status {
        "SKIPPED" => {
            tally.skipped += 1;
            "-".to_string()
        }
        "TIMEOUT" => {
            tally.timed_out += 1;
            note = Some(format!("TIMEOUT\t{index}\t{word}"));
            "-".to_string()
        }
        "CAP" | "MEMCAP" => {
            tally.parsed += 1;
            tally.capped += 1;
            note = Some(format!("{status}\t{index}\t{word}"));
            outcome.signature()
        }
        _ => {
            tally.parsed += 1;
            outcome.signature()
        }
    };
    (status, signature, note)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With words started one ticket at a time the reorder buffer stays near the thread count; a split index range left about half the rows waiting.
    #[test]
    fn the_reorder_buffer_stays_near_the_thread_count() {
        const THREADS: usize = 4;
        let total = 1_000 * THREADS;
        let mut sink: BufWriter<Box<dyn Write + Send>> = BufWriter::new(Box::new(std::io::sink()));
        let rows = OrderedRows::new(&mut sink, 0, true);
        let order: Vec<usize> = (0..total).collect();
        // Lockstep rounds: the peak follows the order words start in, never how fast the machine runs one.
        let round = std::sync::Barrier::new(THREADS);
        pg_parse::run_in_ticket_order(&order, THREADS, |index| {
            round.wait();
            rows.insert(index, format!("{index}\n").into_bytes());
        });
        let peak = rows.peak_pending();
        OrderedRows::finish(rows).unwrap();
        assert!(peak <= THREADS, "peak {peak} of {total}");
    }
}
