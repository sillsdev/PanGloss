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

/// Rows finished out of order wait here until the next row in input order arrives; the buffer holds one formatted row per finished word behind the first unfinished one.
pub(super) struct OrderedRows<'a> {
    w: &'a mut BufWriter<Box<dyn Write + Send>>,
    next: usize,
    pending: BTreeMap<usize, Vec<u8>>,
    flush_each_row: bool,
    error: Option<String>,
    counts: BatchCounts,
}

impl<'a> OrderedRows<'a> {
    /// `first` is the index of the first row this run writes.
    pub(super) fn new(
        w: &'a mut BufWriter<Box<dyn Write + Send>>,
        first: usize,
        flush_each_row: bool,
    ) -> Mutex<Self> {
        Mutex::new(Self {
            w,
            next: first,
            pending: BTreeMap::new(),
            flush_each_row,
            error: None,
            counts: BatchCounts::default(),
        })
    }

    fn insert(&mut self, index: usize, row: Vec<u8>) {
        self.pending.insert(index, row);
        while self.error.is_none() {
            let Some(row) = self.pending.remove(&self.next) else {
                break;
            };
            self.next += 1;
            let wrote = self.w.write_all(&row).and_then(|()| {
                if self.flush_each_row && !self.pending.contains_key(&self.next) {
                    self.w.flush()
                } else {
                    Ok(())
                }
            });
            if let Err(e) = wrote {
                self.error = Some(e.to_string());
            }
        }
    }

    /// The counts, or the first write error.
    pub(super) fn finish(this: Mutex<Self>) -> Result<BatchCounts, String> {
        let this = this
            .into_inner()
            .unwrap_or_else(|poison| poison.into_inner());
        match this.error {
            Some(e) => Err(e),
            None => Ok(this.counts),
        }
    }
}

/// Formats word `index`'s row and hands it to the writer; returns the stderr line a timeout or cap earns, for the caller to print.
pub(super) fn record(
    rows: &Mutex<OrderedRows<'_>>,
    index: usize,
    word: &str,
    r: &BatchWordOutcome,
    flags: BatchRowFlags,
) -> Option<String> {
    let mut tally = BatchCounts::default();
    let (status, signature, note) = classify(&r.outcome, index, word, &mut tally);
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
    let mut rows = rows.lock().unwrap_or_else(|poison| poison.into_inner());
    rows.counts.add(&tally);
    rows.insert(index, row);
    note
}

/// The row's status and signature columns, and the stderr line a timeout or cap earns; counts the word in `tally`.
pub(super) fn classify(
    outcome: &pg_parse::ParseOutcome,
    index: usize,
    word: &str,
    tally: &mut BatchCounts,
) -> (&'static str, String, Option<String>) {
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
