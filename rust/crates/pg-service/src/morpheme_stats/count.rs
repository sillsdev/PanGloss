//! Parsing each distinct word once and adding its counts.

use crate::morpheme_stats::CountError;
use pg_analyzer::rewrite::lowercase_for_locale;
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

/// What a word's parse is worth to the counts.
pub(super) enum Parsed {
    Readings(Vec<ReadingShape>),
    Unparsed,
    /// A work or memory bound stopped the search, so it says nothing either way.
    Incomplete,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct ReadingKey<'a> {
    morpheme_ids: &'a [u32],
    pos_id: Option<u32>,
    supplied_ids: Vec<&'a str>,
}

/// Filters, sorts, and deduplicates structured analyses into the distinct readings counted by morpheme stats.
pub(super) fn extract_readings(
    inventory: &Inventory,
    structured: &[pg_parse::WordAnalysis],
) -> Vec<ReadingShape> {
    let mut readings: Vec<(ReadingKey<'_>, ReadingShape)> = structured
        .iter()
        .filter_map(|analysis| {
            let (supplied_ids, shape) = classify_analysis(inventory, analysis)?;
            let key = ReadingKey {
                morpheme_ids: &analysis.morpheme_ids,
                pos_id: analysis.pos_id,
                supplied_ids,
            };
            Some((key, shape))
        })
        .collect();
    readings.sort_by(|a, b| a.0.cmp(&b.0));
    readings.dedup_by(|a, b| a.0 == b.0);
    readings.into_iter().map(|(_, shape)| shape).collect()
}

/// Classified shape of one reading against the grammar's inventory.
pub(super) enum ReadingShape {
    Empty,
    Single {
        class: u32,
        root: Option<u32>,
        affixes: Vec<u32>,
    },
    Compound {
        /// Each root as `(dense id or None for a supplied root, class)`, in morpheme order.
        roots: Vec<(Option<u32>, u32)>,
        affixes: Vec<u32>,
    },
}

/// Resolves one analysis into its supplied root ids and classified shape, skipping guessed or unmappable supplied-root readings.
fn classify_analysis<'a>(
    inventory: &Inventory,
    analysis: &'a pg_parse::WordAnalysis,
) -> Option<(Vec<&'a str>, ReadingShape)> {
    if analysis.guessed {
        return None;
    }
    let mut roots: Vec<(Option<u32>, u32)> = Vec::new();
    let mut affixes = Vec::new();
    let mut supplied_ids = Vec::new();
    for (index, &id) in analysis.morpheme_ids.iter().enumerate() {
        if id == u32::MAX {
            let supplied = analysis
                .morpheme_roots
                .get(index)
                .and_then(Option::as_ref)
                .or(analysis.supplied_root.as_ref());
            let class = inventory.shape.supplied_class(supplied)?;
            let realization_id = supplied
                .expect("supplied_class requires a SuppliedRoot")
                .realization_id
                .as_str();
            supplied_ids.push(realization_id);
            roots.push((None, class));
            continue;
        }
        match inventory.shape.roles.get(id as usize) {
            Some(Role::Root { id, class }) => roots.push((Some(*id), *class)),
            Some(Role::Affix(id)) => affixes.push(*id),
            None => {}
        }
    }
    let shape = match roots.as_slice() {
        [] => ReadingShape::Empty,
        [(root, class)] => ReadingShape::Single {
            class: *class,
            root: *root,
            affixes,
        },
        _ => ReadingShape::Compound { roots, affixes },
    };
    Some((supplied_ids, shape))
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
        ReadingShape::Compound { .. } => shape.add_compound(units),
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

fn parse(session: &Session, inventory: &Inventory, word: &str) -> Parsed {
    let morpher = session.parse_morpher();
    let options = ParseOptions::default();
    let attempt = |text: &str| {
        let nfd: String = text.nfd().collect();
        let outcome = morpher.parse_word_opts(&nfd, &options);
        let stopped = outcome.capped
            || outcome.capture_capped
            || outcome.word_mem_capped
            || outcome.timed_out;
        let readings = extract_readings(inventory, &outcome.structured);
        (readings, stopped)
    };
    // As `check` does: the lowercase form is tried when the written one has no reading, stopped or not.
    let (mut readings, mut stopped) = attempt(word);
    let lower = lowercase_for_locale(word, session.check_language());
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

/// A parsed word: how many texts it is in, and its distinct readings.
pub(super) struct ParsedWord {
    pub types: u64,
    pub readings: Vec<ReadingShape>,
}

/// Parses one word and adds it to the totals; its readings when it has any.
fn parse_word(
    session: &Session,
    inventory: &Inventory,
    totals: &mut Totals,
    word: &str,
    o: &Occurrences,
) -> Option<ParsedWord> {
    let tokens: u64 = o.iter().map(|(_, n)| n).sum();
    let types = o.len() as u64;
    totals.tokens += tokens;
    totals.types += types;
    match parse(session, inventory, word) {
        Parsed::Incomplete => {
            totals.incomplete_types += types;
            None
        }
        Parsed::Unparsed => {
            totals.unparsed_types += types;
            None
        }
        Parsed::Readings(readings) => {
            totals.parsed_types += types;
            Some(ParsedWord { types, readings })
        }
    }
}

/// Gives each reading of `word` an equal share of every type.
pub(super) fn credit_uniform(shape: &mut ShapeCounts, word: &ParsedWord) {
    for (reading, share) in word.readings.iter().zip(shares(word.readings.len())) {
        credit_reading(shape, reading, word.types * share);
    }
}

/// The rounds `Weighting::Em` runs when the caller names none.
pub const DEFAULT_EM_ROUNDS: u32 = 10;

/// The most rounds a caller may ask `Weighting::Em` for.
pub const MAX_EM_ROUNDS: u32 = 100;

/// How the units of an ambiguous word are divided over its readings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weighting {
    /// Every distinct reading gets `1/n`.
    Uniform,
    /// Expectation-maximisation: each round re-divides every word by how probable the counts so far make each of its readings, at most `max_rounds` rounds.
    Em { max_rounds: u32 },
}

/// What the weighting did: how many re-division rounds ran, and whether the units stopped moving before the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeightingReport {
    pub rounds: u32,
    pub converged: bool,
}

/// Counts every word, on `threads` threads that each take the next word in sorted order; the sums do not depend on which.
pub(super) fn count_words(
    session: &Session,
    inventory: &Inventory,
    words: &BTreeMap<String, Occurrences>,
    texts: u64,
    threads: usize,
    weighting: Weighting,
) -> Result<(MorphemeStats, Option<WeightingReport>), CountError> {
    let list: Vec<(&String, &Occurrences)> = words.iter().collect();
    let next = AtomicUsize::new(0);
    let retain = matches!(weighting, Weighting::Em { .. });
    let work = || {
        let mut tally = Tally::new();
        let mut kept = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((word, occurrences)) = list.get(at) else {
                return (tally, kept);
            };
            let Some(parsed) = parse_word(session, inventory, &mut tally.totals, word, occurrences)
            else {
                continue;
            };
            if retain {
                kept.push(parsed);
            } else {
                credit_uniform(&mut tally.shape, &parsed);
            }
        }
    };
    let mut total = Tally::new();
    let mut kept: Vec<ParsedWord> = Vec::new();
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
                Ok((tally, parsed)) => {
                    total.add(&tally)?;
                    kept.extend(parsed);
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        Ok(())
    })?;
    let report = match weighting {
        Weighting::Uniform => None,
        Weighting::Em { max_rounds } => {
            let (shape, report) = super::em::reweight(&inventory.shape.lexicon, &kept, max_rounds)?;
            total.shape = shape;
            Some(report)
        }
    };
    Ok((document(inventory, &total, texts), report))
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
