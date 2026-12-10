//! Spelling candidates for `suggest`: case, diacritic and edit-1 and edit-2 variants over NFD units; pure string work.

use std::collections::{HashMap, HashSet, VecDeque};

use unicode_normalization::char::canonical_combining_class;
use unicode_normalization::UnicodeNormalization;

/// The most case and diacritic candidates one word gets.
pub(crate) const DIACRITIC_CAP: usize = 512;

/// What kind of change a candidate is. The wire order of an answer is this order, then the edit count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Case,
    Diacritic,
    Edit,
}

/// One candidate spelling, in NFD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub word: String,
    pub kind: Kind,
    /// Edit distance over base letters; 0 for case and diacritic variants.
    pub edits: u8,
}

fn is_mark(c: char) -> bool {
    canonical_combining_class(c) != 0
        || matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// The units of an NFD string: each starts at a character that is not a combining mark.
pub(crate) fn units(nfd: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in nfd.char_indices() {
        if i > 0 && !is_mark(c) {
            out.push(&nfd[start..i]);
            start = i;
        }
    }
    if !nfd.is_empty() {
        out.push(&nfd[start..]);
    }
    out
}

pub(crate) fn lower_nfd(s: &str) -> String {
    s.to_lowercase().nfd().collect()
}

fn base_of(unit: &str) -> char {
    unit.chars().next().expect("a unit is not empty")
}

fn strip(unit: &str) -> &str {
    let first = base_of(unit).len_utf8();
    &unit[..first]
}

/// The letters edits may use: lowercase NFD units, in a fixed order.
#[derive(Debug, Clone, Default)]
pub(crate) struct Alphabet {
    units: Vec<String>,
    by_base: HashMap<char, Vec<String>>,
}

impl Alphabet {
    /// The units in their fixed order.
    #[allow(dead_code)] // only the ball seam reads it, and `suggest` has not switched to it yet
    pub(crate) fn unit_list(&self) -> &[String] {
        &self.units
    }

    /// Builds the alphabet from text elements, lowercased and split into units.
    pub(crate) fn new<'a>(entries: impl IntoIterator<Item = &'a str>) -> Self {
        let mut seen = HashSet::new();
        let mut all: Vec<String> = Vec::new();
        for entry in entries {
            let lowered = lower_nfd(entry);
            for unit in units(&lowered) {
                let base = base_of(unit);
                if is_mark(base) || base.is_whitespace() || base.is_control() {
                    continue;
                }
                if seen.insert(unit.to_string()) {
                    all.push(unit.to_string());
                }
            }
        }
        all.sort();
        let mut by_base: HashMap<char, Vec<String>> = HashMap::new();
        for unit in &all {
            by_base.entry(base_of(unit)).or_default().push(unit.clone());
        }
        Self {
            units: all,
            by_base,
        }
    }
}

/// The case and diacritic candidates of `word`, cheapest first, and whether the cap cut the list.
pub(crate) fn tier0(word: &str, alphabet: &Alphabet) -> (Vec<Candidate>, bool) {
    let nfd: String = word.nfd().collect();
    let lower = lower_nfd(&nfd);
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(nfd.clone());
    let mut out: Vec<Candidate> = Vec::new();
    let mut add = |out: &mut Vec<Candidate>, w: String, kind: Kind| {
        if seen.insert(w.clone()) {
            out.push(Candidate {
                word: w,
                kind,
                edits: 0,
            });
        }
    };
    add(&mut out, lower.clone(), Kind::Case);
    if lower == nfd {
        let mut chars = nfd.chars();
        if let Some(first) = chars.next() {
            let capital: String = first.to_uppercase().chain(chars).collect();
            add(&mut out, capital.nfd().collect(), Kind::Case);
        }
    }
    let row = units(&lower);
    let stripped: String = row.iter().map(|u| strip(u)).collect();
    add(&mut out, stripped, Kind::Diacritic);
    let variants: Vec<Vec<&str>> = row
        .iter()
        .map(|unit| {
            let mut v: Vec<&str> = Vec::new();
            let bare = strip(unit);
            if bare != *unit {
                v.push(bare);
            }
            for other in alphabet.by_base.get(&base_of(unit)).into_iter().flatten() {
                if other != unit && !v.contains(&other.as_str()) {
                    v.push(other);
                }
            }
            v
        })
        .collect();
    let mut capped = false;
    'sizes: for changed in 1..=row.len() {
        let mut chosen: Vec<(usize, &str)> = Vec::new();
        if !combine(&row, &variants, 0, changed, &mut chosen, &mut |picked| {
            let mut w = String::new();
            for (i, unit) in row.iter().enumerate() {
                match picked.iter().find(|(at, _)| *at == i) {
                    Some((_, v)) => w.push_str(v),
                    None => w.push_str(unit),
                }
            }
            if out.len() >= DIACRITIC_CAP {
                return false;
            }
            add(&mut out, w, Kind::Diacritic);
            true
        }) {
            capped = true;
            break 'sizes;
        }
    }
    (out, capped)
}

type Picked<'a> = [(usize, &'a str)];

/// Calls `emit` for every way of changing exactly `left` positions from `from` on; `false` from `emit` stops it all.
fn combine<'a>(
    row: &[&'a str],
    variants: &[Vec<&'a str>],
    from: usize,
    left: usize,
    chosen: &mut Vec<(usize, &'a str)>,
    emit: &mut dyn FnMut(&Picked<'a>) -> bool,
) -> bool {
    if left == 0 {
        return emit(chosen);
    }
    for at in from..row.len() {
        if row.len() - at < left {
            break;
        }
        for v in &variants[at] {
            chosen.push((at, v));
            let go = combine(row, variants, at + 1, left - 1, chosen, emit);
            chosen.pop();
            if !go {
                return false;
            }
        }
    }
    true
}

/// Every word one edit from `row`: transpositions, deletions, substitutions, then insertions.
pub(crate) fn edit1(row: &[&str], alphabet: &Alphabet) -> Vec<String> {
    let mut out = Vec::new();
    let join = |parts: &[&str]| parts.concat();
    for i in 0..row.len().saturating_sub(1) {
        if row[i] != row[i + 1] {
            let mut swapped = row.to_vec();
            swapped.swap(i, i + 1);
            out.push(join(&swapped));
        }
    }
    if row.len() > 1 {
        for i in 0..row.len() {
            let kept: Vec<&str> = row
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, u)| *u)
                .collect();
            out.push(join(&kept));
        }
    }
    for i in 0..row.len() {
        let was = base_of(row[i]);
        for unit in &alphabet.units {
            if base_of(unit) != was {
                let mut changed = row.to_vec();
                changed[i] = unit;
                out.push(join(&changed));
            }
        }
    }
    for i in 0..=row.len() {
        for unit in &alphabet.units {
            let mut grown = row.to_vec();
            grown.insert(i, unit);
            out.push(join(&grown));
        }
    }
    out
}

/// The edit-1 candidates of `word`, deduplicated against `seen` (which gains them), in generation order.
pub(crate) fn tier1(word: &str, alphabet: &Alphabet, seen: &mut HashSet<String>) -> Vec<String> {
    let lower = lower_nfd(word);
    let row = units(&lower);
    edit1(&row, alphabet)
        .into_iter()
        .filter(|w| seen.insert(w.clone()))
        .collect()
}

/// Edit 1 of each edit-1 candidate, deduplicated, produced one parent at a time.
pub(crate) struct Tier2<'a> {
    parents: &'a [String],
    next: usize,
    queue: VecDeque<String>,
    seen: HashSet<String>,
    alphabet: &'a Alphabet,
}

impl<'a> Tier2<'a> {
    pub(crate) fn new(
        parents: &'a [String],
        alphabet: &'a Alphabet,
        seen: HashSet<String>,
    ) -> Self {
        Self {
            parents,
            next: 0,
            queue: VecDeque::new(),
            seen,
            alphabet,
        }
    }
}

impl Iterator for Tier2<'_> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        loop {
            if let Some(word) = self.queue.pop_front() {
                return Some(word);
            }
            let parent = self.parents.get(self.next)?;
            self.next += 1;
            let row = units(parent);
            for w in edit1(&row, self.alphabet) {
                if self.seen.insert(w.clone()) {
                    self.queue.push_back(w);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "candidates_tests.rs"]
mod tests;
