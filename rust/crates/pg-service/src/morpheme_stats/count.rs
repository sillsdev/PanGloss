//! Parsing each distinct word once and adding its counts.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use pg_parse::{ParseOptions, ParseOutcome};
use unicode_normalization::UnicodeNormalization;

use super::document::{Counts, GroupRow, MorphemeRow, MorphemeStats, Totals, SPLIT_SCALE};
use super::inventory::Inventory;
use crate::Session;

/// A word of the texts: how often it occurs in each text it is in, by text index.
pub(super) type Occurrences = Vec<(usize, u64)>;

/// One distinct reading of a word: its morphemes in order and its part of speech ordinal.
type Reading = (Vec<u32>, Option<u32>);

/// What a word's parse is worth to the counts.
enum Parsed {
    Readings(Vec<Reading>),
    Unparsed,
    /// A work or memory bound stopped the search, so it says nothing either way.
    Incomplete,
}

/// A thread's counts: one slot per morpheme and per group, so its size is the inventory's, not the text's.
struct Tally {
    morphemes: Vec<Counts>,
    groups: Vec<Counts>,
    totals: Totals,
}

impl Tally {
    fn new(inventory: &Inventory) -> Self {
        Self {
            morphemes: vec![Counts::default(); inventory.morphemes.len()],
            groups: vec![Counts::default(); inventory.groups.len()],
            totals: Totals::default(),
        }
    }

    fn add(&mut self, other: &Tally) {
        for (mine, theirs) in self.morphemes.iter_mut().zip(&other.morphemes) {
            mine.add(theirs);
        }
        for (mine, theirs) in self.groups.iter_mut().zip(&other.groups) {
            mine.add(theirs);
        }
        self.totals.add(&other.totals);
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
        let mut readings: Vec<Reading> = outcome
            .structured
            .iter()
            .filter(|a| !a.guessed && !a.morpheme_ids.contains(&u32::MAX))
            .map(|a| (a.morpheme_ids.clone(), a.pos_id))
            .collect();
        readings.sort();
        readings.dedup();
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
            tally.totals.incomplete_tokens += tokens;
            tally.totals.incomplete_types += types;
            return;
        }
        Parsed::Unparsed => {
            tally.totals.unparsed_tokens += tokens;
            tally.totals.unparsed_types += types;
            return;
        }
        Parsed::Readings(readings) => readings,
    };
    tally.totals.parsed_tokens += tokens;
    tally.totals.parsed_types += types;
    let one = readings.len() == 1;
    if !one {
        tally.totals.ambiguous_tokens += tokens;
        tally.totals.ambiguous_types += types;
    }
    let credit = |counts: &mut Counts, share: u64| {
        counts.tokens_split += tokens * share;
        counts.types_split += types * share;
        if one {
            counts.tokens_unambiguous += tokens;
            counts.types_unambiguous += types;
        }
    };
    for ((ids, pos), share) in readings.iter().zip(shares(readings.len())) {
        let mut groups: Vec<usize> = pos
            .and_then(|p| inventory.pos_group(p))
            .into_iter()
            .collect();
        for &id in ids {
            let Some(def) = inventory.morphemes.get(id as usize) else {
                continue;
            };
            credit(&mut tally.morphemes[id as usize], share);
            groups.extend(&def.groups);
        }
        groups.sort_unstable();
        groups.dedup();
        for group in groups {
            credit(&mut tally.groups[group], share);
        }
    }
}

/// Counts every word, on `threads` threads that each take the next word in sorted order; the sums do not depend on which.
pub(super) fn count_words(
    session: &Session,
    inventory: &Inventory,
    words: &BTreeMap<String, Occurrences>,
    texts: u64,
    threads: usize,
) -> MorphemeStats {
    let list: Vec<(&String, &Occurrences)> = words.iter().collect();
    let next = AtomicUsize::new(0);
    let work = || {
        let mut tally = Tally::new(inventory);
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some((word, occurrences)) = list.get(at) else {
                return tally;
            };
            count_word(session, inventory, &mut tally, word, occurrences);
        }
    };
    let mut total = Tally::new(inventory);
    std::thread::scope(|scope| {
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
                Ok(tally) => total.add(&tally),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
    });
    document(inventory, &total, texts)
}

fn document(inventory: &Inventory, tally: &Tally, texts: u64) -> MorphemeStats {
    let mut stats = MorphemeStats::empty(inventory.digest.clone());
    stats.texts = texts;
    stats.totals = tally.totals;
    let mut morphemes: BTreeMap<&str, MorphemeRow> = BTreeMap::new();
    for (def, counts) in inventory.morphemes.iter().zip(&tally.morphemes) {
        if *counts == Counts::default() {
            continue;
        }
        morphemes
            .entry(&def.key)
            .and_modify(|row| row.counts.add(counts))
            .or_insert_with(|| MorphemeRow {
                key: def.key.clone(),
                kind: def.kind.to_string(),
                label: def.label.clone(),
                counts: *counts,
            });
    }
    stats.morphemes = morphemes.into_values().collect();
    let mut groups: BTreeMap<(&str, &str), GroupRow> = BTreeMap::new();
    for (def, counts) in inventory.groups.iter().zip(&tally.groups) {
        if *counts == Counts::default() {
            continue;
        }
        groups.insert(
            (def.kind, &def.key),
            GroupRow {
                kind: def.kind.to_string(),
                key: def.key.clone(),
                label: def.label.clone(),
                counts: *counts,
            },
        );
    }
    stats.groups = groups.into_values().collect();
    stats
}
