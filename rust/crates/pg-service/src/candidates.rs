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
    /// A sound-alike change the grammar states (PanGloss #1188): one change is tier 0.5, two changes or one plus an ordinary edit is tier 1.5.
    Phonetic,
    Edit,
}

/// One candidate spelling, in NFD.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub word: String,
    pub kind: Kind,
    /// Edit distance over base letters; 0 for case and diacritic variants.
    pub edits: u8,
    /// Total cost in [`crate::cost_table::UNIT`]s: 0 for case and diacritic variants, `edits` whole units without a table.
    pub cost: u64,
}

impl Candidate {
    /// The tier a candidate belongs to; the table orders candidates only inside one. Case, diacritic and script variants are 0, phonetic one-change 5, edit-1 10, phonetic two-change 15, edit-2 20.
    #[cfg(test)]
    pub(crate) fn tier(&self) -> u8 {
        match self.kind {
            Kind::Edit => 10 * self.edits,
            Kind::Phonetic => 10 * self.edits - 5,
            _ => 0,
        }
    }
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
    #[cfg(feature = "screen")]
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
                cost: 0,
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

/// One edit of a word, named for the cost table: a unit is an NFD letter with its marks.
#[derive(Debug, Clone, Copy)]
pub(crate) enum EditOp<'a> {
    /// The typed `first` and `second` stood the other way round.
    Transpose { first: &'a str, second: &'a str },
    /// The typed unit is dropped.
    Delete { unit: &'a str },
    /// The typed unit is replaced.
    Substitute { from: &'a str, to: &'a str },
    /// A unit is added.
    Insert { unit: &'a str },
}

/// Calls `emit` with every word one edit from `row` and the edit that makes it: transpositions, deletions, substitutions, then insertions.
pub(crate) fn edit1_with<'a>(
    row: &[&'a str],
    alphabet: &'a Alphabet,
    emit: &mut dyn FnMut(String, EditOp<'a>),
) {
    let join = |parts: &[&str]| parts.concat();
    for i in 0..row.len().saturating_sub(1) {
        if row[i] != row[i + 1] {
            let mut swapped = row.to_vec();
            swapped.swap(i, i + 1);
            emit(
                join(&swapped),
                EditOp::Transpose {
                    first: row[i],
                    second: row[i + 1],
                },
            );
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
            emit(join(&kept), EditOp::Delete { unit: row[i] });
        }
    }
    for i in 0..row.len() {
        let was = base_of(row[i]);
        for unit in &alphabet.units {
            if base_of(unit) != was {
                let mut changed = row.to_vec();
                changed[i] = unit;
                emit(
                    join(&changed),
                    EditOp::Substitute {
                        from: row[i],
                        to: unit,
                    },
                );
            }
        }
    }
    for i in 0..=row.len() {
        for unit in &alphabet.units {
            let mut grown = row.to_vec();
            grown.insert(i, unit);
            emit(join(&grown), EditOp::Insert { unit });
        }
    }
}

/// Every word one edit from `row`: transpositions, deletions, substitutions, then insertions.
pub(crate) fn edit1(row: &[&str], alphabet: &Alphabet) -> Vec<String> {
    let mut out = Vec::new();
    edit1_with(row, alphabet, &mut |word, _| out.push(word));
    out
}

/// What bounds a costed search: the cost ceiling, the raw edit count, and how many edit-2 candidates are kept.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CostLimits {
    pub(crate) max_cost: Option<u64>,
    pub(crate) max_edits: u8,
    pub(crate) cap: usize,
}

/// A costed edit-2 pool, cheapest first, and why it may be short of candidates.
#[derive(Debug)]
pub(crate) struct CostedPool {
    pub(crate) candidates: Vec<Candidate>,
    /// The edit-2 list was cut to the cheapest `cap`.
    pub(crate) capped: bool,
    /// `stop` ended edit-2 generation early.
    pub(crate) stopped: bool,
}

/// Keeps the `cap` cheapest edit-2 words by (cost, form), each at its lowest cost, whatever order they arrive in.
struct Cheapest {
    cap: usize,
    cost: HashMap<String, u64>,
    worst: std::collections::BinaryHeap<(u64, String)>,
    cut: bool,
}

impl Cheapest {
    fn new(cap: usize) -> Self {
        Cheapest {
            cap,
            cost: HashMap::new(),
            worst: Default::default(),
            cut: false,
        }
    }

    fn offer(&mut self, word: String, cost: u64) {
        if let Some(held) = self.cost.get_mut(&word) {
            if cost < *held {
                *held = cost;
                self.worst.push((cost, word));
                self.trim_stale();
            }
            return;
        }
        if self.cost.len() >= self.cap {
            self.cut = true;
            self.drop_stale_tops();
            match self.worst.peek() {
                Some((c, w)) if (cost, &word) < (*c, w) => {
                    let (_, gone) = self.worst.pop().expect("peeked");
                    self.cost.remove(&gone);
                }
                _ => return,
            }
        }
        self.cost.insert(word.clone(), cost);
        self.worst.push((cost, word));
    }

    fn drop_stale_tops(&mut self) {
        while let Some((c, w)) = self.worst.peek() {
            if self.cost.get(w) == Some(c) {
                break;
            }
            self.worst.pop();
        }
    }

    fn trim_stale(&mut self) {
        if self.worst.len() > 2 * self.cost.len() + 1024 {
            self.worst = self.cost.iter().map(|(w, c)| (*c, w.clone())).collect();
        }
    }
}

/// The edit-1 candidates of a costed search, and every edit-1 word's cost for the edit-2 pass that follows.
#[derive(Debug)]
pub(crate) struct CostedEdit1 {
    /// Sorted by (cost, word), those over `max_cost` left out.
    pub(crate) candidates: Vec<Candidate>,
    /// Every edit-1 word with its cheapest single-edit cost, over-cost words too: they are edit-2 parents' siblings, never edit-2 candidates.
    costs: HashMap<String, u64>,
}

/// Edit-1 candidates with costs, cheapest first. Cheap: one pass over the word's own edits, no deadline.
pub(crate) fn costed_edit1(
    word: &str,
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: &crate::cost_table::CostTable,
    max_cost: Option<u64>,
) -> CostedEdit1 {
    let lower = lower_nfd(word);
    let row = units(&lower);
    let mut costs: HashMap<String, u64> = HashMap::new();
    edit1_with(&row, alphabet, &mut |w, op| {
        if !seen.contains(&w) {
            let cost = table.cost(op);
            let best = costs.entry(w).or_insert(cost);
            *best = (*best).min(cost);
        }
    });
    let mut candidates: Vec<Candidate> = costs
        .iter()
        .filter(|(_, cost)| !max_cost.is_some_and(|m| **cost > m))
        .map(|(word, cost)| Candidate {
            word: word.clone(),
            kind: Kind::Edit,
            edits: 1,
            cost: *cost,
        })
        .collect();
    candidates.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
    CostedEdit1 { candidates, costs }
}

/// Edit-2 candidates with costs, sorted by (cost, form). Parents are the edit-1 words, expanded cheapest first until `stop` says so, and only the cheapest `cap` children are kept. A word an edit-1 word already is, or `seen` has, is not a child.
pub(crate) fn costed_edit2(
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: &crate::cost_table::CostTable,
    edit1: &CostedEdit1,
    limits: CostLimits,
    stop: &mut dyn FnMut() -> bool,
) -> CostedPool {
    let CostLimits {
        max_cost,
        max_edits,
        cap,
    } = limits;
    let over = |cost: u64| max_cost.is_some_and(|m| cost > m);
    let mut two = Cheapest::new(cap);
    let mut stopped = false;
    // `candidates` is already sorted cheapest first and holds exactly the parents not over the ceiling.
    let parents = if max_edits >= 2 {
        &edit1.candidates[..]
    } else {
        &[]
    };
    for parent in parents {
        if stop() {
            stopped = true;
            break;
        }
        let parent_row = units(&parent.word);
        edit1_with(&parent_row, alphabet, &mut |w, op| {
            let cost = parent.cost + table.cost(op);
            if over(cost) || seen.contains(&w) || edit1.costs.contains_key(&w) {
                return;
            }
            two.offer(w, cost);
        });
    }
    let Cheapest {
        cost: two_cost,
        worst,
        cut,
        ..
    } = two;
    drop(worst);
    let mut candidates: Vec<Candidate> = two_cost
        .into_iter()
        .map(|(word, cost)| Candidate {
            word,
            kind: Kind::Edit,
            edits: 2,
            cost,
        })
        .collect();
    candidates.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
    CostedPool {
        candidates,
        capped: cut,
        stopped,
    }
}

/// Both costed tiers at once, edit-1 then edit-2: the pool the tests read.
#[cfg(test)]
pub(crate) fn costed(
    word: &str,
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: &crate::cost_table::CostTable,
    limits: CostLimits,
    stop: &mut dyn FnMut() -> bool,
) -> CostedPool {
    let one = costed_edit1(word, alphabet, seen, table, limits.max_cost);
    let mut pool = costed_edit2(alphabet, seen, table, &one, limits, stop);
    let mut all = one.candidates;
    all.append(&mut pool.candidates);
    pool.candidates = all;
    pool
}

/// The most edit-2 candidates a costed search keeps (the cheapest by cost, then form); the rest are cut and the answer says so.
pub(crate) const MAX_COSTED_CANDIDATES: usize = 250_000;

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
