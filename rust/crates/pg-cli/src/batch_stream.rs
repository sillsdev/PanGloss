//! The multi-thread `batch` row writer: the worker that parsed a word formats its TSV row and `--analyses` line, and both are written as soon as every earlier word's are, so each file is an in-order prefix of its final form (the last line may be cut short). A word's analysis line is flushed before its row is handed to the TSV, so a killed run has the line of every row it left.

use std::collections::BTreeMap;
use std::io::BufWriter;
use std::io::Write;
use std::sync::{Condvar, Mutex};

use pg_parse::BatchWordOutcome;
use pg_service::ops::parse::ParseStatus;

use crate::batch_row::{BatchRow, BatchRowFlags, BatchRowTail, SCREENED};

/// Maximum bytes of out-of-order formatted rows and analysis lines held behind a slow word.
pub(super) const DEFAULT_PENDING_BYTE_CAP: usize = 64 * 1024 * 1024;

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

/// One word's formatted output; `analysis` is empty without `--analyses`.
pub(super) struct Row {
    pub(super) row: Vec<u8>,
    pub(super) analysis: Vec<u8>,
}

impl Row {
    fn len(&self) -> usize {
        self.row.len() + self.analysis.len()
    }
}

impl From<Vec<u8>> for Row {
    fn from(row: Vec<u8>) -> Self {
        Self {
            row,
            analysis: Vec::new(),
        }
    }
}

type Sink = BufWriter<Box<dyn Write + Send>>;

/// An output file and the name a write error reports.
struct Output<'a> {
    w: &'a mut Sink,
    name: Option<&'a str>,
}

impl Output<'_> {
    fn failure(&self, error: std::io::Error) -> String {
        match self.name {
            Some(name) => format!("write {name}: {error}"),
            None => error.to_string(),
        }
    }
}

/// The TSV and the `--analyses` sidecar, written in the order a killed run needs.
pub(super) struct Outputs<'a> {
    rows: Output<'a>,
    analyses: Option<Output<'a>>,
}

impl<'a> Outputs<'a> {
    pub(super) fn new(
        rows: &'a mut Sink,
        rows_name: &'a str,
        analyses: Option<(&'a mut Sink, &'a str)>,
    ) -> Self {
        Self {
            rows: Output {
                w: rows,
                name: Some(rows_name),
            },
            analyses: analyses.map(|(w, name)| Output {
                w,
                name: Some(name),
            }),
        }
    }

    /// Writes and flushes every analysis line of `ready` before any of its rows, which the row buffer may spill to the file on its own.
    pub(super) fn write(&mut self, ready: &[Row], flush_rows: bool) -> Result<(), String> {
        if let Some(analyses) = &mut self.analyses {
            ready
                .iter()
                .try_for_each(|r| analyses.w.write_all(&r.analysis))
                .and_then(|()| analyses.w.flush())
                .map_err(|e| analyses.failure(e))?;
        }
        ready
            .iter()
            .try_for_each(|r| self.rows.w.write_all(&r.row))
            .and_then(|()| {
                if flush_rows {
                    self.rows.w.flush()
                } else {
                    Ok(())
                }
            })
            .map_err(|e| self.rows.failure(e))
    }
}

/// Rows finished out of order wait here until the next row in input order arrives, up to `max_pending_bytes`. The next row in order never waits when no writer is active, so a slow word cannot deadlock the batch.
pub(super) struct OrderedRows<'a> {
    state: Mutex<State>,
    space: Condvar,
    #[cfg(test)]
    waiter_changed: Condvar,
    max_pending_bytes: usize,
    outputs: Mutex<Outputs<'a>>,
    flush_each_batch: bool,
}

struct State {
    next: usize,
    pending: BTreeMap<usize, Row>,
    pending_bytes: usize,
    /// A thread is writing ready rows; others wait for space or add theirs to `pending`.
    writing: bool,
    aborted: bool,
    #[cfg(test)]
    waiting: usize,
    peak_pending: usize,
    peak_pending_bytes: usize,
    error: Option<String>,
    counts: BatchCounts,
}

/// Calls `abort` if a worker unwinds before finishing, unblocking peers waiting on the byte cap.
pub(super) struct AbortGuard<'a, 'b>(&'a OrderedRows<'b>);

impl Drop for AbortGuard<'_, '_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.abort();
        }
    }
}

/// Clears `writing` and wakes waiters if the active writer unwinds during I/O.
struct WriterGuard<'a, 'b> {
    rows: &'a OrderedRows<'b>,
    armed: bool,
}

impl Drop for WriterGuard<'_, '_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self.rows.state();
            state.aborted = true;
            state.writing = false;
            state.pending.clear();
            state.pending_bytes = 0;
            self.rows.space.notify_all();
        }
    }
}

impl<'a> OrderedRows<'a> {
    /// `first` is the index of the first row this run writes.
    pub(super) fn new(
        w: &'a mut BufWriter<Box<dyn Write + Send>>,
        first: usize,
        flush_each_batch: bool,
    ) -> Self {
        Self::with_byte_cap(w, first, flush_each_batch, DEFAULT_PENDING_BYTE_CAP)
    }

    pub(super) fn with_byte_cap(
        w: &'a mut BufWriter<Box<dyn Write + Send>>,
        first: usize,
        flush_each_batch: bool,
        max_pending_bytes: usize,
    ) -> Self {
        Self {
            state: Mutex::new(State {
                next: first,
                pending: BTreeMap::new(),
                pending_bytes: 0,
                writing: false,
                aborted: false,
                #[cfg(test)]
                waiting: 0,
                peak_pending: 0,
                peak_pending_bytes: 0,
                error: None,
                counts: BatchCounts::default(),
            }),
            space: Condvar::new(),
            #[cfg(test)]
            waiter_changed: Condvar::new(),
            max_pending_bytes,
            outputs: Mutex::new(Outputs {
                rows: Output { w, name: None },
                analyses: None,
            }),
            flush_each_batch,
        }
    }

    /// Names the TSV in write errors and, with `analyses`, writes each row's line to it.
    pub(super) fn with_outputs(
        mut self,
        rows_name: &'a str,
        analyses: Option<(&'a mut Sink, &'a str)>,
    ) -> Self {
        let outputs = self
            .outputs
            .get_mut()
            .unwrap_or_else(|poison| poison.into_inner());
        outputs.rows.name = Some(rows_name);
        outputs.analyses = analyses.map(|(w, name)| Output {
            w,
            name: Some(name),
        });
        self
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Returns a guard that aborts waiting workers if the current thread panics.
    pub(super) fn abort_on_panic(&self) -> AbortGuard<'_, 'a> {
        AbortGuard(self)
    }

    /// Unblocks all waiting workers and drops buffered rows after a panic or early stop.
    pub(super) fn abort(&self) {
        let mut state = self.state();
        state.aborted = true;
        state.pending.clear();
        state.pending_bytes = 0;
        self.space.notify_all();
    }

    /// Fails the run with `error` and unblocks all waiting workers.
    pub(super) fn fail(&self, error: String) {
        let mut state = self.state();
        state.error.get_or_insert(error);
        state.pending.clear();
        state.pending_bytes = 0;
        self.space.notify_all();
    }

    /// Adds row `index`. Out-of-order rows wait while adding them would exceed `max_pending_bytes`; the next row in order proceeds as soon as no writer is active. The thread that finds no writer takes over: it writes every ready row, one flush per batch, with the state lock released, and stops when nothing is ready.
    fn insert(&self, index: usize, row: impl Into<Row>) {
        let row = row.into();
        let row_len = row.len();
        let mut state = self.state();
        while state.error.is_none()
            && !state.aborted
            && state.pending_bytes.saturating_add(row_len) > self.max_pending_bytes
            && (index != state.next || state.writing)
        {
            #[cfg(test)]
            {
                state.waiting += 1;
                self.waiter_changed.notify_all();
            }
            state = self
                .space
                .wait(state)
                .unwrap_or_else(|poison| poison.into_inner());
            #[cfg(test)]
            {
                state.waiting -= 1;
            }
        }
        if state.error.is_some() || state.aborted {
            return;
        }
        let mut direct = None;
        if !state.writing && index == state.next {
            state.next += 1;
            direct = Some(row);
        } else {
            state.pending_bytes = state.pending_bytes.saturating_add(row_len);
            state.pending.insert(index, row);
            state.peak_pending = state.peak_pending.max(state.pending.len());
            state.peak_pending_bytes = state.peak_pending_bytes.max(state.pending_bytes);
        }
        if state.writing {
            return;
        }
        state.writing = true;
        loop {
            let mut ready = Vec::new();
            if let Some(row) = direct.take() {
                ready.push(row);
            }
            loop {
                let next = state.next;
                let Some(row) = state.pending.remove(&next) else {
                    break;
                };
                state.pending_bytes = state.pending_bytes.saturating_sub(row.len());
                state.next += 1;
                ready.push(row);
            }
            if ready.is_empty() {
                state.writing = false;
                self.space.notify_all();
                return;
            }
            self.space.notify_all();
            drop(state);
            let wrote = {
                let mut guard = WriterGuard {
                    rows: self,
                    armed: true,
                };
                let result = self
                    .outputs
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .write(&ready, self.flush_each_batch);
                guard.armed = false;
                result
            };
            state = self.state();
            if let Err(e) = wrote {
                state.error.get_or_insert(e);
                state.pending.clear();
                state.pending_bytes = 0;
                state.writing = false;
                self.space.notify_all();
                return;
            }
            if state.aborted {
                state.writing = false;
                self.space.notify_all();
                return;
            }
        }
    }

    /// The most rows the buffer held at once.
    #[cfg(test)]
    fn peak_pending(&self) -> usize {
        self.state().peak_pending
    }

    /// The most bytes the buffer held at once.
    #[cfg(test)]
    fn peak_pending_bytes(&self) -> usize {
        self.state().peak_pending_bytes
    }

    /// The counts, or the first write error.
    pub(super) fn finish(self) -> Result<BatchCounts, String> {
        let state = self
            .state
            .into_inner()
            .unwrap_or_else(|poison| poison.into_inner());
        debug_assert!(
            state.pending.is_empty() || state.error.is_some() || state.aborted,
            "a row never arrived"
        );
        if let Some(e) = state.error {
            Err(e)
        } else if state.aborted {
            Err("batch output aborted".into())
        } else {
            Ok(state.counts)
        }
    }
}

/// Formats word `index`'s row and hands it, with its `analysis` line, to the writer; returns the stderr line a timeout or cap earns, for the caller to print.
pub(super) fn record(
    rows: &OrderedRows<'_>,
    index: usize,
    word: &str,
    r: &BatchWordOutcome,
    flags: BatchRowFlags,
    screened: bool,
    analysis: Vec<u8>,
) -> Option<String> {
    let mut tally = BatchCounts::default();
    let (status, signature, note) = classify(&r.outcome, screened, index, word, &mut tally);
    let mut row = Vec::new();
    BatchRow {
        idx: index as u128,
        word,
        elapsed_ms: r.elapsed.as_millis(),
        status,
        signature: &signature,
        tail: BatchRowTail::new(flags, &r.outcome),
    }
    .write(&mut row)
    .expect("a row formats into memory");
    rows.state().counts.add(&tally);
    rows.insert(index, Row { row, analysis });
    note
}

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
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    struct CaptureWrite(Arc<Mutex<Vec<u8>>>);

    impl Write for CaptureWrite {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct FailingWrite;

    impl Write for FailingWrite {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Gate {
        open: Mutex<bool>,
        cv: Condvar,
    }

    impl Gate {
        fn new() -> Self {
            Self {
                open: Mutex::new(false),
                cv: Condvar::new(),
            }
        }

        fn wait(&self) {
            let mut open = self.open.lock().unwrap();
            while !*open {
                open = self.cv.wait(open).unwrap();
            }
        }

        fn open(&self) {
            let mut open = self.open.lock().unwrap();
            *open = true;
            self.cv.notify_all();
        }
    }

    fn wait_for_waiters(rows: &OrderedRows<'_>, expected: usize) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut state = rows.state();
        while state.waiting < expected {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .expect("timed out waiting for worker to block at byte cap");
            let (next, _) = rows.waiter_changed.wait_timeout(state, remaining).unwrap();
            state = next;
        }
    }

    fn fixed_row(index: usize) -> Vec<u8> {
        format!("{index:015}\n").into_bytes()
    }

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

    #[test]
    fn reorder_buffer_blocks_at_byte_cap_and_releases_slow_word_in_order() {
        let row_len = fixed_row(0).len();
        let cap = 3 * row_len;
        let captured = Arc::new(Mutex::new(Vec::new()));
        let mut sink: BufWriter<Box<dyn Write + Send>> =
            BufWriter::new(Box::new(CaptureWrite(Arc::clone(&captured))));
        let rows = OrderedRows::with_byte_cap(&mut sink, 0, true, cap);
        let gate = Gate::new();
        let (filled_tx, filled_rx) = mpsc::channel();
        let (done4_tx, done4_rx) = mpsc::channel();

        let rows_ref = &rows;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                gate.wait();
                rows_ref.insert(0, fixed_row(0));
            });
            for index in 1..=3 {
                let tx = filled_tx.clone();
                scope.spawn(move || {
                    rows_ref.insert(index, fixed_row(index));
                    tx.send(index).unwrap();
                });
            }
            for _ in 0..3 {
                filled_rx.recv().unwrap();
            }
            assert_eq!(rows_ref.state().pending_bytes, cap);

            scope.spawn(|| {
                rows_ref.insert(4, fixed_row(4));
                done4_tx.send(()).unwrap();
            });
            wait_for_waiters(rows_ref, 1);
            assert_eq!(rows_ref.state().pending_bytes, cap);
            assert!(captured.lock().unwrap().is_empty());
            assert!(done4_rx.try_recv().is_err());

            gate.open();
            done4_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });

        let peak_bytes = rows.peak_pending_bytes();
        OrderedRows::finish(rows).unwrap();
        let expected: Vec<u8> = (0..=4).flat_map(fixed_row).collect();
        assert_eq!(*captured.lock().unwrap(), expected);
        assert_eq!(peak_bytes, cap);
    }

    #[test]
    fn a_row_larger_than_the_byte_cap_never_deadlocks() {
        let cap = 8;
        let row0 = vec![b'a'; 32];
        let row1 = vec![b'b'; 32];
        assert!(row0.len() > cap);
        let captured = Arc::new(Mutex::new(Vec::new()));
        let mut sink: BufWriter<Box<dyn Write + Send>> =
            BufWriter::new(Box::new(CaptureWrite(Arc::clone(&captured))));
        let rows = OrderedRows::with_byte_cap(&mut sink, 0, true, cap);
        let gate = Gate::new();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                gate.wait();
                rows.insert(0, row0.clone());
            });
            scope.spawn(|| {
                rows.insert(1, row1.clone());
            });
            wait_for_waiters(&rows, 1);
            assert_eq!(rows.state().pending_bytes, 0);
            gate.open();
        });

        let peak_bytes = rows.peak_pending_bytes();
        OrderedRows::finish(rows).unwrap();
        let expected: Vec<u8> = row0.into_iter().chain(row1).collect();
        assert_eq!(*captured.lock().unwrap(), expected);
        assert!(peak_bytes <= cap, "peak_bytes {peak_bytes} > cap {cap}");
    }

    #[test]
    fn write_error_wakes_workers_waiting_at_the_byte_cap() {
        let row_len = fixed_row(0).len();
        let mut sink: BufWriter<Box<dyn Write + Send>> = BufWriter::new(Box::new(FailingWrite));
        let rows = OrderedRows::with_byte_cap(&mut sink, 0, true, row_len);
        let (filled_tx, filled_rx) = mpsc::channel();
        let (done3_tx, done3_rx) = mpsc::channel();
        let oversized_row3 = vec![b'x'; row_len + 1];

        let rows_ref = &rows;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                rows_ref.insert(1, fixed_row(1));
                filled_tx.send(()).unwrap();
            });
            filled_rx.recv().unwrap();
            // Hold index 3 (> next=2 after drain) above cap so only state.error wakes it.
            scope.spawn(move || {
                rows_ref.insert(3, oversized_row3);
                done3_tx.send(()).unwrap();
            });
            wait_for_waiters(rows_ref, 1);
            rows_ref.insert(0, fixed_row(0));
            done3_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(rows_ref.state().error.as_deref(), Some("disk full"));
            assert_eq!(rows_ref.state().pending_bytes, 0);
        });

        let Err(err) = OrderedRows::finish(rows) else {
            panic!("expected write error");
        };
        assert_eq!(err, "disk full");
    }

    #[test]
    fn abort_wakes_workers_waiting_at_the_byte_cap() {
        let row_len = fixed_row(0).len();
        let mut sink: BufWriter<Box<dyn Write + Send>> = BufWriter::new(Box::new(std::io::sink()));
        let rows = OrderedRows::with_byte_cap(&mut sink, 0, true, row_len);
        let (filled_tx, filled_rx) = mpsc::channel();
        let (done2_tx, done2_rx) = mpsc::channel();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                rows.insert(1, fixed_row(1));
                filled_tx.send(()).unwrap();
            });
            filled_rx.recv().unwrap();
            scope.spawn(|| {
                rows.insert(2, fixed_row(2));
                done2_tx.send(()).unwrap();
            });
            wait_for_waiters(&rows, 1);
            rows.abort();
            done2_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });

        assert!(OrderedRows::finish(rows).is_err());
    }

    #[test]
    fn panic_guard_wakes_workers_waiting_at_the_byte_cap() {
        let row_len = fixed_row(0).len();
        let mut sink: BufWriter<Box<dyn Write + Send>> = BufWriter::new(Box::new(std::io::sink()));
        let rows = OrderedRows::with_byte_cap(&mut sink, 0, true, row_len);
        let (filled_tx, filled_rx) = mpsc::channel();
        let (done2_tx, done2_rx) = mpsc::channel();

        std::thread::scope(|scope| {
            scope.spawn(|| {
                rows.insert(1, fixed_row(1));
                filled_tx.send(()).unwrap();
            });
            filled_rx.recv().unwrap();
            scope.spawn(|| {
                rows.insert(2, fixed_row(2));
                done2_tx.send(()).unwrap();
            });
            wait_for_waiters(&rows, 1);
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _abort = rows.abort_on_panic();
                panic!("simulated worker panic on row 0");
            }));
            assert!(panicked.is_err());
            done2_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        });

        assert!(OrderedRows::finish(rows).is_err());
    }

    #[derive(Default)]
    struct Log {
        buffered: Vec<u8>,
        flushed: Vec<u8>,
        rows: Vec<u8>,
    }

    struct Analyses(Arc<Mutex<Log>>);

    impl Write for Analyses {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().buffered.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            let mut log = self.0.lock().unwrap();
            let buffered = std::mem::take(&mut log.buffered);
            log.flushed.extend(buffered);
            Ok(())
        }
    }

    /// Panics on any write that would put a row in the TSV ahead of its flushed analysis line.
    struct CheckedRows(Arc<Mutex<Log>>);

    impl Write for CheckedRows {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut log = self.0.lock().unwrap();
            log.rows.extend_from_slice(buf);
            let started = log.rows.split_inclusive(|b| *b == b'\n').count();
            let flushed = log.flushed.iter().filter(|b| **b == b'\n').count();
            assert!(flushed >= started, "{started} rows, {flushed} lines");
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn analysis_lines_are_flushed_before_their_rows_reach_the_sink() {
        for flush_rows in [true, false] {
            let log = Arc::new(Mutex::new(Log::default()));
            // Small buffers, so the row buffer spills on its own.
            let mut row_sink: BufWriter<Box<dyn Write + Send>> =
                BufWriter::with_capacity(24, Box::new(CheckedRows(Arc::clone(&log))));
            let mut line_sink: BufWriter<Box<dyn Write + Send>> =
                BufWriter::with_capacity(1 << 16, Box::new(Analyses(Arc::clone(&log))));
            let rows = OrderedRows::new(&mut row_sink, 0, flush_rows)
                .with_outputs("rows", Some((&mut line_sink, "lines")));
            for index in [2, 1, 0, 3, 5, 4] {
                rows.insert(
                    index,
                    Row {
                        row: fixed_row(index),
                        analysis: fixed_row(index),
                    },
                );
            }
            OrderedRows::finish(rows).unwrap();
            row_sink.flush().unwrap();
            let expected: Vec<u8> = (0..6).flat_map(fixed_row).collect();
            assert_eq!(log.lock().unwrap().rows, expected);
            assert_eq!(log.lock().unwrap().flushed, expected);
        }
    }

    #[test]
    fn a_write_error_names_its_file() {
        for failing_lines in [true, false] {
            let sink = |fail: bool| -> BufWriter<Box<dyn Write + Send>> {
                if fail {
                    BufWriter::new(Box::new(FailingWrite))
                } else {
                    BufWriter::new(Box::new(std::io::sink()))
                }
            };
            let (mut row_sink, mut line_sink) = (sink(!failing_lines), sink(failing_lines));
            let rows = OrderedRows::new(&mut row_sink, 0, true)
                .with_outputs("out.tsv", Some((&mut line_sink, "lines.jsonl")));
            rows.insert(
                0,
                Row {
                    row: fixed_row(0),
                    analysis: fixed_row(0),
                },
            );
            let Err(error) = OrderedRows::finish(rows) else {
                panic!("expected a write error");
            };
            let name = if failing_lines {
                "lines.jsonl"
            } else {
                "out.tsv"
            };
            assert_eq!(error, format!("write {name}: disk full"));
        }
    }
}
