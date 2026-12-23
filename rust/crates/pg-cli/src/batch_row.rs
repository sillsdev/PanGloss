//! The `batch` TSV result row (`docs/formats/batch-tsv.md`): the columns in file order, the statuses, the writer, and the reader `cost-compare` and `readings-histogram` share.

use std::fmt::Display;
use std::io::Write;

use crate::engine;

/// The status of a word `--screen-first skip` did not parse.
pub(crate) const SCREENED: &str = "SCREENED";

/// The status of a word past the `--max-words` limit.
pub(crate) const NOT_PARSED: &str = "NOTPARSED";

/// Every value of the `status` column: the parse statuses, then the two for words that were not parsed.
pub(crate) const STATUSES: [&str; 7] = [
    "ok", "CAP", "MEMCAP", "TIMEOUT", "SKIPPED", SCREENED, NOT_PARSED,
];

/// The statuses of a `--cost-column` run, which refuses both flags that leave a word unparsed.
pub(crate) const COST_STATUSES: &[&str] = STATUSES.split_at(5).0;

/// `idx word elapsed_ms status signature`, then `tail`: `[guessed] [partials] [completion] [work_steps] [cost]`.
pub(crate) struct BatchRow<'a, N, Tail> {
    pub(crate) idx: N,
    pub(crate) word: &'a str,
    pub(crate) elapsed_ms: N,
    pub(crate) status: &'a str,
    pub(crate) signature: &'a str,
    pub(crate) tail: Tail,
}

/// A row as read from a file: every field still text.
pub(crate) type ReadRow<'a> = BatchRow<'a, &'a str, Vec<&'a str>>;

impl<'a> ReadRow<'a> {
    /// `None` for a line shorter than a row, such as a `STARTED` sentinel; a status outside `statuses` is an error, which is also how a tab inside a word shows.
    pub(crate) fn read(line: &'a str, statuses: &[&str]) -> Result<Option<Self>, String> {
        let mut fields = line.split('\t');
        let (Some(idx), Some(word), Some(elapsed_ms), Some(status), Some(signature)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Ok(None);
        };
        if !statuses.contains(&status) {
            return Err("a row has an unexpected shape".into());
        }
        Ok(Some(Self {
            idx,
            word,
            elapsed_ms,
            status,
            signature,
            tail: fields.collect(),
        }))
    }
}

impl<N: Display> BatchRow<'_, N, BatchRowTail> {
    pub(crate) fn write<W: Write>(self, w: &mut W) -> std::io::Result<()> {
        let Self {
            idx,
            word,
            elapsed_ms,
            status,
            signature,
            tail,
        } = self;
        write!(w, "{idx}\t{word}\t{elapsed_ms}\t{status}\t{signature}")?;
        if let Some(guessed) = tail.guessed {
            write!(w, "\t{guessed}")?;
        }
        if let Some(partials) = tail.partials {
            write!(w, "\t{partials}")?;
        }
        if let Some(completion) = tail.completion {
            write!(w, "\t{}", serde_json::to_string(&completion)?)?;
        }
        if let Some(work_steps) = tail.work_steps {
            write!(w, "\t{work_steps}")?;
        }
        match tail.cost {
            Some(BatchCost::Measured(cost)) => write!(w, "\t{cost}")?,
            Some(BatchCost::TraceInstrumented) => write!(w, "\t-")?,
            None => {}
        }
        writeln!(w)
    }
}

/// The columns a `batch` result row carries after `signature`.
pub(crate) struct BatchRowTail {
    completion: Option<engine::Completion>,
    partials: Option<String>,
    /// `Some(guessed)` only when `--guess` or `--guess=true` was passed, never for a project's own `GuessRoots`.
    guessed: Option<bool>,
    /// `Some(work_steps)` only when `--work-columns` was passed.
    work_steps: Option<usize>,
    cost: Option<BatchCost>,
}

enum BatchCost {
    Measured(u64),
    TraceInstrumented,
}

impl BatchRowTail {
    pub(crate) fn new(flags: BatchRowFlags, outcome: &pg_parse::ParseOutcome) -> Self {
        Self {
            completion: flags
                .engine
                .map(|engine| engine::Completion::new(engine, outcome)),
            partials: flags
                .partials
                .then(|| serde_json::to_string(&outcome.partials).expect("partial serialization")),
            guessed: flags.guess.then_some(outcome.guessed),
            work_steps: (flags.work_columns || flags.cost_column).then_some(outcome.work_steps),
            cost: flags.cost_column.then(|| {
                if flags.trace_rejections {
                    BatchCost::TraceInstrumented
                } else {
                    BatchCost::Measured(
                        outcome
                            .cost
                            .expect("--cost-column turned cost measurement on before parsing")
                            .cost(),
                    )
                }
            }),
        }
    }
}

/// The batch flags that add optional TSV columns.
#[derive(Clone, Copy)]
pub(crate) struct BatchRowFlags {
    pub(crate) engine: Option<engine::Engine>,
    pub(crate) partials: bool,
    pub(crate) guess: bool,
    pub(crate) work_columns: bool,
    pub(crate) cost_column: bool,
    pub(crate) trace_rejections: bool,
}
