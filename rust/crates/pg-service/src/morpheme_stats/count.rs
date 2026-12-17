//! Parsing each distinct word once and adding its counts.

use crate::morpheme_stats::CountError;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use pg_parse::ParseOptions;
use unicode_normalization::UnicodeNormalization;

use super::document::{MorphemeStats, Totals, SPLIT_SCALE};
use super::inventory::{Inventory, Role};
use super::shape::ShapeCounts;
use crate::Session;

/// A word of the texts: how often it occurs in each text it is in, by text index.
pub(super) type Occurrences = Vec<(usize, u64)>;

/// One distinct reading of a word: its morphemes in order and its part of speech ordinal.
pub(super) type Reading = (Vec<u32>, Option<u32>);

/// What a word's parse is worth to the counts.
pub(super) enum Parsed {
    Readings(Vec<Reading>),
    Unparsed,
    /// A work or memory bound stopped the search, so it says nothing either way.
    Incomplete,
}

/// Filters, sorts, and deduplicates structured analyses into the distinct readings counted by morpheme stats.
pub(super) fn extract_readings(structured: &[pg_parse::WordAnalysis]) -> Vec<Reading> {
    let mut readings: Vec<Reading> = structured
        .iter()
        .filter(|a| !a.guessed && !a.morpheme_ids.contains(&u32::MAX))
        .map(|a| (a.morpheme_ids.clone(), a.pos_id))
        .collect();
    readings.sort();
    readings.dedup();
    readings
}

/// Classified shape of one reading against the grammar's inventory.
pub(super) enum ReadingShape {
    Empty,
    Single {
        class: u32,
        root: Option<u32>,
        affixes: Vec<u32>,
    },
    Compound,
}

/// Resolves one reading's morpheme ids into a single-root shape, compound reading, or empty reading.
pub(super) fn classify_reading(inventory: &Inventory, ids: &[u32]) -> ReadingShape {
    let mut roots = Vec::new();
    let mut affixes = Vec::new();
    for &id in ids {
        match inventory.shape.roles.get(id as usize) {
            Some(Role::Root { id, class }) => roots.push((*id, *class)),
            Some(Role::Affix(id)) => affixes.push(*id),
            None => {}
        }
    }
    match roots.as_slice() {
        [] => ReadingShape::Empty,
        [(root, class)] => ReadingShape::Single {
            class: *class,
            root: Some(*root),
            affixes,
        },
        _ => ReadingShape::Compound,
    }
}

/// Credits one classified reading's units to `shape`.
pub(super) fn credit_reading(shape: &mut ShapeCounts, reading: &ReadingShape, units: u64) {
    match reading {
        ReadingShape::Empty => {}
        ReadingShape::Single {
            class,
            root,
            affixes,
        } => shape.add_single(*class, *root, affixes, units),
        ReadingShape::Compound => shape.add_compound(units),
    }
}

/// A thread's counts: the shape tables and the totals.
struct Tally {
    shape: ShapeCounts,
    totals: Totals,
}

impl Tally {
    fn new() -> Self {
        Self {
            shape: ShapeCounts::new(),
            totals: Totals::default(),
        }
    }

    fn add(&mut self, other: &Tally) -> Result<(), CountError> {
        self.shape
            .add(&other.shape)
            .map_err(|e| CountError::Overflow(e.to_string()))?;
        self.totals.add(&other.totals);
        Ok(())
    }
}

fn parse(session: &Session, word: &str) -> Parsed {
    let morpher = session.parse_morpher();
    let options = ParseOptions::default();
    let attempt = |text: &str| {
        let nfd: String = text.nfd().collect();
        let outcome = morpher.parse_word_opts(&nfd, &options);
        let stopped = outcome.capped
            || outcome.capture_capped
            || outcome.word_mem_capped
            || outcome.timed_out;
        let readings = extract_readings(&outcome.structured);
        (readings, stopped)
    };
    // As `check` does: the lowercase form is tried when the written one has no reading, stopped or not.
    let (mut readings, mut stopped) = attempt(word);
    let lower = word.to_lowercase();
    if readings.is_empty() && lower != word {
        let (again, again_stopped) = attempt(&lower);
        stopped |= again_stopped;
        readings = again;
    }
    if stopped {
        Parsed::Incomplete
    } else if readings.is_empty() {
        Parsed::Unparsed
    } else {
        Parsed::Readings(readings)
    }
}

/// The units each of `n` readings gets of one token: `SPLIT_SCALE / n`, and the remainder one unit each to the first readings in order.
pub(super) fn shares(n: usize) -> impl Iterator<Item = u64> {
    let n = n as u64;
    let (share, rest) = (SPLIT_SCALE / n, SPLIT_SCALE % n);
    (0..n).map(move |i| share + u64::from(i < rest))
}

/// Adds one word: `tokens` occurrences in `types` texts.
fn count_word(
    session: &Session,
    inventory: &Inventory,
    tally: &mut Tally,
    word: &str,
    o: &Occurrences,
) {
    let tokens: u64 = o.iter().map(|(_, n)| n).sum();
    let types = o.len() as u64;
    tally.totals.tokens += tokens;
    tally.totals.types += types;
    let readings = match parse(session, word) {
        Parsed::Incomplete => {
            tally.totals.incomplete_types += types;
            return;
        }
        Parsed::Unparsed => {
            tally.totals.unparsed_types += types;
            return;
        }
        Parsed::Readings(readings) => readings,
    };
    tally.totals.parsed_types += types;
    for ((ids, _), share) in readings.iter().zip(shares(readings.len())) {
        credit(&mut tally.shape, inventory, ids, types * share);
    }
}

/// Adds one reading's morphemes in order: one root is a single reading, more are a compound.
fn credit(shape: &mut ShapeCounts, inventory: &Inventory, ids: &[u32], units: u64) {
    credit_reading(shape, &classify_reading(inventory, ids), units);
}

/// Counts every word, on `threads` threads that each take the next word in sorted order; the sums do not depend on which.
pub(super) fn count_words(
    session: &Session,
    inventory: &Inventory,
    words: &BTreeMap<String, Occurrences>,
    texts: u64,
    threads: usize,
) -> Result<MorphemeStats, CountError> {
    let list: Vec<(&String, &Occurrences)> = words.iter().collect();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut tally = Tally::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((word, occurrences)) = list.get(at) else {
                return tally;
            };
            count_word(session, inventory, &mut tally, word, occurrences);
        }
    };
    let mut total = Tally::new();
    std::thread::scope(|scope| -> Result<(), CountError> {
        let handles: Vec<_> = (0..threads.max(1))
            .map(|_| {
                std::thread::Builder::new()
                    .stack_size(crate::WORKER_STACK_BYTES)
                    .spawn_scoped(scope, work)
                    .expect("a counting thread starts")
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(tally) => total.add(&tally)?,
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        Ok(())
    })?;
    Ok(document(inventory, &total, texts))
}

fn document(inventory: &Inventory, tally: &Tally, texts: u64) -> MorphemeStats {
    let shape = &inventory.shape;
    MorphemeStats::from_counts(
        inventory.digest.clone(),
        texts,
        tally.totals,
        &tally.shape,
        (&shape.classes, &shape.affixes, &shape.roots),
    )
}
