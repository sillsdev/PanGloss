//! Spelling candidates for `suggest`: case, diacritic and edit-1 and edit-2 variants over NFD units; pure string work.

use std::collections::{HashMap, HashSet, VecDeque};

use unicode_normalization::char::{canonical_combining_class, compose};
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
    /// Total cost in [`crate::cost_table::UNIT`]s: 0 for case and diacritic variants, `edits` whole units without a table.
    pub cost: u64,
}

impl Candidate {
    /// The tier a candidate belongs to; the table orders candidates only inside one. Case, diacritic and script variants are 0, edit-1 is 10, edit-2 is 20; the gaps leave room for later phonetic tiers (5 and 15).
    pub(crate) fn tier(&self) -> u8 {
        match self.kind {
            Kind::Edit => 10 * self.edits,
            _ => 0,
        }
    }
}

fn is_mark(c: char) -> bool {
    canonical_combining_class(c) != 0
        || matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Whether `c` belongs to the unit that `prev` ends. A combining mark does. So does the second piece of a precomposed letter's canonical decomposition, even when its combining class is 0 (Tamil U+0BD7 in U+0B94, the vowel sign U+0BBE in U+0BCA), because NFC would write the two as one letter. Hangul jamo are the exception: they compose into syllables by algorithm, and each jamo stays a letter.
fn continues(prev: char, c: char) -> bool {
    is_mark(c) || (!matches!(c as u32, 0x1100..=0x11FF) && compose(prev, c).is_some())
}

/// The units of an NFD string: a letter with the marks and decomposition pieces that continue it.
pub(crate) fn units(nfd: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut prev = None;
    for (i, c) in nfd.char_indices() {
        if let Some(p) = prev {
            if !continues(p, c) {
                out.push(&nfd[start..i]);
                start = i;
            }
        }
        prev = Some(c);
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

/// The unit without its combining marks. A decomposition piece that is no mark stays, so a vowel sign such as U+0BCA is not cut down to U+0BC6.
pub(crate) fn strip(unit: &str) -> String {
    bare_chars(unit).collect()
}

fn bare_chars(unit: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = unit.chars();
    let first = chars.next().expect("a unit is not empty");
    std::iter::once(first).chain(chars.filter(|c| !is_mark(*c)))
}

/// The most attested-only units an alphabet keeps. Tamil's lexicon attests 21; a script with a virama (Devanagari) needs about 40 consonant-plus-mark units, so 64 keeps every unit of those scripts. Each unit adds about two candidates per letter position to every edit-1 pass, so 64 units cost a ten-letter word about 1,300 candidates, the size of the listed alphabet's own pass; a lexicon of thousands of distinct letters (CJK) is cut to the 64 most frequent.
pub(crate) const ATTESTED_CAP: usize = 64;

/// The letters edits may use: lowercase NFD units, in a fixed order.
#[derive(Debug, Clone, Default)]
pub(crate) struct Alphabet {
    /// The units from the grammar's segments and exemplars, then the ones only its forms attest; each part sorted.
    units: Vec<String>,
    /// Where the attested-only units start in `units`.
    attested_from: usize,
    by_base: HashMap<String, Vec<String>>,
}

impl Alphabet {
    /// The units in their fixed order.
    #[cfg(feature = "screen")]
    pub(crate) fn unit_list(&self) -> &[String] {
        &self.units
    }

    /// The units only the grammar's forms attest; they may replace a letter of the same base.
    #[cfg(feature = "screen")]
    pub(crate) fn attested_list(&self) -> &[String] {
        &self.units[self.attested_from..]
    }

    #[cfg(test)]
    pub(crate) fn unit_count(&self) -> usize {
        self.units.len()
    }

    /// Builds the alphabet from text elements, lowercased and split into units.
    #[cfg(test)]
    pub(crate) fn new<'a>(entries: impl IntoIterator<Item = &'a str>) -> Self {
        Self::with_attested(entries, std::iter::empty())
    }

    /// The alphabet of `entries` plus the units the grammar's own forms use. A mark the grammar lists on its own (a pulli, a virama) is no letter, so a letter-plus-mark unit enters only when a lexicon or affix form shows it.
    pub(crate) fn with_attested<'a>(
        entries: impl IntoIterator<Item = &'a str>,
        forms: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut seen = HashSet::new();
        let (mut listed, mut attested_only): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let mut counts: HashMap<String, usize> = HashMap::new();
        for (entry, attested) in entries
            .into_iter()
            .map(|e| (e, false))
            .chain(forms.into_iter().map(|f| (f, true)))
        {
            let lowered = lower_nfd(entry);
            for unit in units(&lowered) {
                let base = base_of(unit);
                if is_mark(base)
                    || base.is_whitespace()
                    || base.is_control()
                    || (attested && !base.is_alphabetic())
                {
                    continue;
                }
                if seen.insert(unit.to_string()) {
                    if attested {
                        counts.insert(unit.to_string(), 1);
                        attested_only.push(unit.to_string());
                    } else {
                        listed.push(unit.to_string());
                    }
                } else if attested {
                    if let Some(n) = counts.get_mut(unit) {
                        *n += 1;
                    }
                }
            }
        }
        listed.sort();
        attested_only.sort_by(|a, b| counts[b].cmp(&counts[a]).then_with(|| a.cmp(b)));
        attested_only.truncate(ATTESTED_CAP);
        attested_only.sort();
        let attested_from = listed.len();
        let all: Vec<String> = listed.into_iter().chain(attested_only).collect();
        // Case and diacritic variants swap only the listed units, so a grammar's attested pulli never multiplies them.
        let mut by_base: HashMap<String, Vec<String>> = HashMap::new();
        for unit in &all[..attested_from] {
            by_base.entry(strip(unit)).or_default().push(unit.clone());
        }
        Self {
            units: all,
            attested_from,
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
    let bares: Vec<String> = row.iter().map(|u| strip(u)).collect();
    add(&mut out, bares.concat(), Kind::Diacritic);
    let variants: Vec<Vec<&str>> = row
        .iter()
        .zip(&bares)
        .map(|(unit, bare)| {
            let mut v: Vec<&str> = Vec::new();
            if bare != unit {
                v.push(bare);
            }
            for other in alphabet.by_base.get(bare).into_iter().flatten() {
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
    // The letters the grammar lists come first, so a longer alphabet never delays a candidate the shorter one made; the attested-only units follow.
    let (listed, attested) = alphabet.units.split_at(alphabet.attested_from);
    substitute_and_insert(row, listed.iter().map(|u| (u, false)), emit);
    substitute_and_insert(row, attested.iter().map(|u| (u, true)), emit);
}

/// Substitutions then insertions of `pass`'s units. A unit that carries its own mark may replace a letter with the same base (an added pulli is one edit); a listed unit may not, because the diacritic tier already restores a listed mark.
fn substitute_and_insert<'a, I: Iterator<Item = (&'a String, bool)> + Clone>(
    row: &[&'a str],
    pass: I,
    emit: &mut dyn FnMut(String, EditOp<'a>),
) {
    let join = |parts: &[&str]| parts.concat();
    for i in 0..row.len() {
        let was = row[i];
        for (unit, attested) in pass.clone() {
            if pg_grammar::letter_edit::may_replace(
                unit == row[i],
                attested,
                bare_chars(unit).eq(bare_chars(was)),
            ) {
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
        for (unit, _) in pass.clone() {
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
    /// Most edits generated (and so cost lookups made) before edit-2 generation stops; `None` is no bound but `stop`.
    pub(crate) work: Option<u64>,
}

/// A costed pool, edit-1 then edit-2 and cheapest first inside each, and why it may be short of every candidate.
#[derive(Debug)]
pub(crate) struct CostedPool {
    pub(crate) candidates: Vec<Candidate>,
    /// The edit-2 list was cut to the cheapest `cap`.
    pub(crate) capped: bool,
    /// `stop` ended edit-2 generation early; edit-1 is complete.
    pub(crate) stopped: bool,
    /// The `work` bound, not `stop`, ended edit-2 generation early.
    pub(crate) work_stopped: bool,
    /// Edits generated, each priced with one table lookup: edit-1 words, then edit-2 words.
    pub(crate) generated: u64,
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

/// Edit-1 and edit-2 candidates with costs, sorted by (tier, cost, form): edit-1 first, then edit-2. Edit-1 is always whole; edit-2 parents are expanded cheapest first until `stop` says so, and only the cheapest `cap` children are kept.
pub(crate) fn costed(
    word: &str,
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: &crate::cost_table::CostTable,
    limits: CostLimits,
    stop: &mut dyn FnMut() -> bool,
) -> CostedPool {
    let CostLimits {
        max_cost,
        max_edits,
        cap,
        work,
    } = limits;
    let over = |cost: u64| max_cost.is_some_and(|m| cost > m);
    let lower = lower_nfd(word);
    let row = units(&lower);
    let mut one: HashMap<String, u64> = HashMap::new();
    let mut generated = 0u64;
    edit1_with(&row, alphabet, &mut |w, op| {
        generated += 1;
        if !seen.contains(&w) {
            let cost = table.cost(op);
            let best = one.entry(w).or_insert(cost);
            *best = (*best).min(cost);
        }
    });
    let mut two = Cheapest::new(cap);
    let mut stopped = false;
    let mut work_stopped = false;
    if max_edits >= 2 {
        let mut parents: Vec<(String, u64)> = one
            .iter()
            .filter(|(_, c)| !over(**c))
            .map(|(w, c)| (w.clone(), *c))
            .collect();
        parents.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let mut raised: Vec<(String, u64)> = Vec::new();
        for (parent, base) in parents {
            if work.is_some_and(|w| generated >= w) {
                stopped = true;
                work_stopped = true;
                break;
            }
            if stop() {
                stopped = true;
                break;
            }
            let parent_row = units(&parent);
            edit1_with(&parent_row, alphabet, &mut |w, op| {
                generated += 1;
                let cost = base + table.cost(op);
                if over(cost) || seen.contains(&w) {
                    return;
                }
                if one.contains_key(&w) {
                    raised.push((w, cost));
                } else {
                    two.offer(w, cost);
                }
            });
        }
        for (w, cost) in raised {
            if let Some(best) = one.get_mut(&w) {
                *best = (*best).min(cost);
            }
        }
    }
    let Cheapest {
        cost: two_cost,
        worst,
        cut,
        ..
    } = two;
    drop(worst);
    let mut candidates: Vec<Candidate> = Vec::with_capacity(one.len() + two_cost.len());
    let mut push = |word: String, cost: u64, edits: u8| {
        if !over(cost) {
            candidates.push(Candidate {
                word,
                kind: Kind::Edit,
                edits,
                cost,
            });
        }
    };
    for (word, cost) in one {
        push(word, cost, 1);
    }
    for (word, cost) in two_cost {
        push(word, cost, 2);
    }
    // Strict tiers: every edit-1 candidate precedes every edit-2 one, and the table orders only inside a tier.
    candidates.sort_by(|a, b| (a.tier(), a.cost, &a.word).cmp(&(b.tier(), b.cost, &b.word)));
    CostedPool {
        candidates,
        capped: cut,
        stopped,
        work_stopped,
        generated,
    }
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
