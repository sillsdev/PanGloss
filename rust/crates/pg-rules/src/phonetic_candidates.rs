//! Sound-alike candidate words for one misspelling, generated over the grammar's grapheme codes (PanGloss #1187, epic #1168).
//!
//! [`PhoneticGenerator`] applies the [`PhoneticPairs`] a grammar states (#1186) to a word. The word is cut into units by the engine's own segmentation, [`segment_units`] (NFD, case-sensitive greedy longest match on the character table, as the parser reads it), so a multigraph such as `ch` is one unit and a change of it is one step, and a word the parser reads as `N`,`G` is not read as the code `ng`. Greedy longest match is the engine's reading, not the only possible one: with codes `s`, `h`, `sh`, a word whose `s` and `h` belong to different morphemes is read as `sh`, so no pair on a lone `s` applies there (a missing candidate, never a wrong one). Units are lowercased only after the cut. A pair side matches exactly one unit; a geminate side also matches two consecutive units. Unknown characters: the engine refuses the word, but this generator keeps going and reads the character as a one-character unit no pair touches, on purpose, because the misspelling may be that character. Provisional letters are table segments, so they are known units, and no pair names them.
//!
//! Three lists, none cached: [`PhoneticGenerator::one_change`] (tier 0.5: one pair at one place, at most [`ONE_CHANGE_CAP`] words), [`PhoneticGenerator::two_changes`] (two pairs at two non-overlapping places, at most [`TWO_CHANGE_CAP`]; a cut is reported on either result) and [`mixed`] (a one-change word expanded lazily by one ordinary edit, which the caller supplies). Rule-deleted letters come from `ruleDeletion` pairs, which are deletions only, so such a letter is never inserted.
//!
//! Order is fixed: source rank, then a change away from the word start before one at the start, then the word. A two-change word ranks by its worse source, then its better source, then how many of its changes are at the start, then the word. Each word appears once, under its best key; the input word and the empty word never appear. Output is lowercase NFD whatever the case of the input; the caller restores case.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::Grammar;
use pg_grammar_model::nfd::nfd;
use pg_grammar_model::segment::segment_units;

use crate::phonetic_pairs::{PairSource, PhoneticPairs};

/// The most one-change words a word gets; one screen chunk.
pub const ONE_CHANGE_CAP: usize = 64;

/// The most two-change words a word gets, the best by the same order.
pub const TWO_CHANGE_CAP: usize = 256;

/// One candidate word and why it ranks where it does.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PhoneticCandidate {
    /// NFD, lowercase.
    pub word: String,
    /// The source of the change; for a two-change word, the worse-ranked of its two.
    pub source: PairSource,
    /// How many of the changes start at the first unit of the word.
    pub at_start: u8,
    /// 1 for one-change words, 2 for two-change words.
    pub changes: u8,
    better: PairSource,
}

impl PhoneticCandidate {
    fn key(&self) -> (PairSource, PairSource, u8, &str) {
        (self.source, self.better, self.at_start, &self.word)
    }
}

/// A ranked list cut at its cap when there are more words than the cap.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Candidates {
    /// The best words in order, at most the cap.
    pub candidates: Vec<PhoneticCandidate>,
    /// How many distinct words there are before the cut.
    pub found: usize,
}

impl Candidates {
    /// Whether the cap dropped candidates; the caller must report it.
    pub fn capped(&self) -> bool {
        self.found > self.candidates.len()
    }
}

#[derive(Clone, Debug)]
struct Step {
    to: String,
    source: PairSource,
}

/// One character table's codes and the steps out of each pair side.
#[derive(Debug)]
struct TableIndex<'g> {
    table: &'g CharDefTable,
    steps: HashMap<String, Vec<Step>>,
    max_side_chars: usize,
}

/// A change at units `start..end` of the word's segmentation.
struct Change {
    start: usize,
    end: usize,
    to: String,
    source: PairSource,
}

/// Generates sound-alike words from a grammar's pairs. Holds only what the grammar and pairs fix; nothing grows with use.
#[derive(Debug)]
pub struct PhoneticGenerator<'g> {
    tables: Vec<TableIndex<'g>>,
}

impl<'g> PhoneticGenerator<'g> {
    /// Indexes the tables the pairs name. A grammar with no pairs gives a generator with no candidates.
    pub fn new(grammar: &'g Grammar, pairs: &PhoneticPairs) -> Self {
        let mut by_table: BTreeMap<usize, TableIndex> = BTreeMap::new();
        for pair in &pairs.pairs {
            let index = by_table.entry(pair.table).or_insert_with(|| TableIndex {
                table: &grammar.char_tables[pair.table],
                steps: HashMap::new(),
                max_side_chars: 1,
            });
            let mut add = |from: &str, to: &str| {
                index.max_side_chars = index.max_side_chars.max(from.chars().count());
                index.steps.entry(from.to_string()).or_default().push(Step {
                    to: to.to_string(),
                    source: pair.source,
                });
            };
            add(&pair.from, &pair.to);
            if pair.bidirectional {
                add(&pair.to, &pair.from);
            }
        }
        Self {
            tables: by_table.into_values().collect(),
        }
    }

    /// Whether the grammar gave any pair to apply.
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Tier 0.5: every pair at every place it applies, in order, cut at [`ONE_CHANGE_CAP`].
    pub fn one_change(&self, word: &str) -> Candidates {
        let word = nfd(word);
        let mut best: BTreeMap<String, PhoneticCandidate> = BTreeMap::new();
        for table in &self.tables {
            let units = table.units(&word);
            for change in table.changes(&units) {
                let candidate = PhoneticCandidate {
                    word: apply(&units, &[&change]),
                    source: change.source,
                    at_start: u8::from(change.start == 0),
                    changes: 1,
                    better: change.source,
                };
                keep_best(&mut best, &word, candidate);
            }
        }
        let mut all: Vec<PhoneticCandidate> = best.into_values().collect();
        all.sort_by(|a, b| a.key().cmp(&b.key()));
        let found = all.len();
        all.truncate(ONE_CHANGE_CAP);
        Candidates {
            candidates: all,
            found,
        }
    }

    /// Tier 1.5, first part: two pairs at two non-overlapping places, in order, cut at [`TWO_CHANGE_CAP`] (the cut is reported on the result). Words that are the input or a one-change word are left out, since tier 0.5 has them.
    pub fn two_changes(&self, word: &str) -> Candidates {
        let word = nfd(word);
        let mut one: HashSet<String> = HashSet::new();
        let mut best: BTreeMap<String, PhoneticCandidate> = BTreeMap::new();
        for table in &self.tables {
            let units = table.units(&word);
            let changes = table.changes(&units);
            for c in &changes {
                one.insert(apply(&units, &[c]));
            }
            for (i, a) in changes.iter().enumerate() {
                for b in &changes[i + 1..] {
                    let (first, second) = if (a.start, a.end) <= (b.start, b.end) {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    if first.end > second.start {
                        continue;
                    }
                    let (worse, better) = if a.source >= b.source {
                        (a.source, b.source)
                    } else {
                        (b.source, a.source)
                    };
                    let candidate = PhoneticCandidate {
                        word: apply(&units, &[first, second]),
                        source: worse,
                        at_start: u8::from(first.start == 0) + u8::from(second.start == 0),
                        changes: 2,
                        better,
                    };
                    keep_best(&mut best, &word, candidate);
                }
            }
        }
        let mut all: Vec<PhoneticCandidate> = best
            .into_values()
            .filter(|c| !one.contains(&c.word))
            .collect();
        all.sort_by(|a, b| a.key().cmp(&b.key()));
        let found = all.len();
        all.truncate(TWO_CHANGE_CAP);
        Candidates {
            candidates: all,
            found,
        }
    }
}

impl TableIndex<'_> {
    /// The engine's reading of `word`, each unit lowercased.
    fn units(&self, word: &str) -> Vec<String> {
        segment_units(self.table, word)
            .into_iter()
            .map(|u| lower_nfd(&u.text))
            .collect()
    }

    /// Every place a pair side matches whole consecutive units, with every step out of it, in word order.
    fn changes(&self, units: &[String]) -> Vec<Change> {
        let mut out = Vec::new();
        for start in 0..units.len() {
            let mut joined = String::new();
            for end in start + 1..=units.len() {
                joined.push_str(&units[end - 1]);
                if joined.chars().count() > self.max_side_chars {
                    break;
                }
                for step in self.steps.get(&joined).into_iter().flatten() {
                    if end - start > 1 && step.source != PairSource::Geminate {
                        continue;
                    }
                    out.push(Change {
                        start,
                        end,
                        to: step.to.clone(),
                        source: step.source,
                    });
                }
            }
        }
        out
    }
}

fn keep_best(
    best: &mut BTreeMap<String, PhoneticCandidate>,
    input: &str,
    candidate: PhoneticCandidate,
) {
    if candidate.word == input || candidate.word.is_empty() {
        return;
    }
    match best.get(&candidate.word) {
        Some(old) if old.key() <= candidate.key() => {}
        _ => {
            best.insert(candidate.word.clone(), candidate);
        }
    }
}

/// `units` with the given changes (in word order, not overlapping) applied, as one string.
fn apply(units: &[String], changes: &[&Change]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for c in changes {
        for unit in &units[at..c.start] {
            out.push_str(unit);
        }
        out.push_str(&c.to);
        at = c.end;
    }
    for unit in &units[at..] {
        out.push_str(unit);
    }
    out
}

fn lower_nfd(s: &str) -> String {
    nfd(&s.to_lowercase())
}

/// Tier 1.5, second part: each parent (a one-change word) expanded by one ordinary edit, lazily, one parent at a time, in parent order.
///
/// `edit` returns the words one ordinary edit from a parent, each with that edit's cost, so the caller can sort on (tier, cost, word). `seen` is the request's one seen-set, shared by handle: a yielded word joins it at once, and a word already in it is skipped, so the caller can use the set between items.
pub fn mixed<'a, E>(
    parents: &'a [String],
    mut edit: E,
    seen: &'a RefCell<HashSet<String>>,
) -> impl Iterator<Item = (String, u32)> + 'a
where
    E: FnMut(&str) -> Vec<(String, u32)> + 'a,
{
    let mut next = 0;
    let mut queue: std::collections::VecDeque<(String, u32)> = Default::default();
    std::iter::from_fn(move || loop {
        if let Some(item) = queue.pop_front() {
            if seen.borrow_mut().insert(item.0.clone()) {
                return Some(item);
            }
            continue;
        }
        let parent = parents.get(next)?;
        next += 1;
        queue.extend(edit(parent));
    })
}
