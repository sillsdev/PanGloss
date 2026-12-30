//! Spelling candidates for `suggest`: case, diacritic and edit-1 and edit-2 variants over NFD units; pure string work.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

use pg_analyzer::rewrite::{is_turkic_locale, lowercase_for_locale, titlecase_for_locale};
pub(crate) use pg_grammar::letter_edit::{is_mark, is_virama, units};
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
    /// Total cost in [`crate::cost_table::UNIT`]s: 0 for case and diacritic variants, `edits` whole units without a table.
    pub cost: u64,
}

impl Candidate {
    /// The tier a candidate belongs to; the table orders candidates only inside one. Case, diacritic and script variants are 0, edit-1 is 10, edit-2 is 20; tiers 5 and 15 stay reserved until phonetic generation is opted in without regressing edit-2 cost or wire order.
    #[cfg(test)]
    pub(crate) fn tier(&self) -> u8 {
        match self.kind {
            Kind::Edit => 10 * self.edits,
            _ => 0,
        }
    }
}

/// `s` in lowercase NFD by the casing of `locale`; `None` is the Unicode rule.
pub(crate) fn lower_nfd(s: &str, locale: Option<&str>) -> String {
    lowercase_for_locale(s, locale).nfd().collect()
}

/// What the typed `word` may stand for in lowercase NFD: the language's own reading first, then for `tr` and `az`, when they differ, the one where each `I` is an `İ` typed on a keyboard that has no dot for it.
pub(crate) fn readings(word: &str, locale: Option<&str>) -> Vec<String> {
    let mut out = vec![lower_nfd(word, locale)];
    if is_turkic_locale(locale) {
        let nfd: String = word.nfd().collect();
        let mut chars = nfd.chars().peekable();
        let mut dotted = String::with_capacity(nfd.len());
        while let Some(c) = chars.next() {
            let plain_capital = c == 'I' && chars.peek() != Some(&'\u{0307}');
            dotted.push(if plain_capital { 'i' } else { c });
        }
        let other = lower_nfd(&dotted, locale);
        if other != out[0] {
            out.push(other);
        }
    }
    out
}

fn base_of(unit: &str) -> char {
    unit.chars().next().expect("a unit is not empty")
}

/// The unit without its non-Indic combining marks; decomposition pieces and Indic vowel signs/viramas stay.
pub(crate) fn strip(unit: &str) -> String {
    bare_chars(unit).collect()
}

/// True when two units share the same base letters and Indic marks, without allocating.
pub(crate) fn same_bare(a: &str, b: &str) -> bool {
    bare_chars(a).eq(bare_chars(b))
}

fn bare_chars(unit: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = unit.chars();
    let first = chars.next().expect("a unit is not empty");
    std::iter::once(first).chain(chars.filter(|c| !is_mark(*c) || crate::script::is_indic_mark(*c)))
}

/// The most attested-only units an alphabet keeps. Tamil's lexicon attests 21; a script with a virama (Devanagari) needs about 40 consonant-plus-mark units, so 64 keeps every unit of those scripts. Each unit adds about two candidates per letter position to every edit-1 pass, so 64 units cost a ten-letter word about 1,300 candidates, the size of the listed alphabet's own pass; a lexicon of thousands of distinct letters (CJK) is cut to the 64 most frequent.
pub(crate) const ATTESTED_CAP: usize = 64;

/// `tr` or `az` when `locale` cases I that way.
fn casing_of(locale: Option<&str>) -> Option<&'static str> {
    is_turkic_locale(locale).then_some("tr")
}

/// The letters edits may use: lowercase NFD units, in a fixed order.
#[derive(Debug, Clone, Default)]
pub(crate) struct Alphabet {
    /// The units from the grammar's segments and exemplars, then the ones only its forms attest; each part sorted.
    units: Vec<String>,
    /// Where the attested-only units start in `units`.
    attested_from: usize,
    by_base: HashMap<String, Vec<String>>,
    /// The `tr` or `az` casing the words of this search take; `None` is the Unicode rule.
    casing: Option<&'static str>,
}

impl Alphabet {
    /// The casing a typed word is read with.
    pub(crate) fn casing(&self) -> Option<&'static str> {
        self.casing
    }

    /// These letters, reading typed words with the casing of `locale` when that is `tr` or `az` and the letters' own is not.
    pub(crate) fn read_with(&self, locale: Option<&str>) -> Cow<'_, Self> {
        match casing_of(locale) {
            Some(casing) if self.casing.is_none() => {
                let mut cased = self.clone();
                cased.casing = Some(casing);
                Cow::Owned(cased)
            }
            _ => Cow::Borrowed(self),
        }
    }

    /// The units in their fixed order.
    pub(crate) fn unit_list(&self) -> &[String] {
        &self.units
    }

    /// The units only the grammar's forms attest; they may replace a letter of the same base.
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

    /// [`Self::cased`] for a language that cases by the Unicode rule.
    #[cfg(test)]
    pub(crate) fn with_attested<'a>(
        entries: impl IntoIterator<Item = &'a str>,
        forms: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        Self::cased(None, entries, forms)
    }

    /// The alphabet of `entries` plus the units the grammar's own forms use, lowercased by the casing of the grammar's language `locale`. Virama/pulli marks (`ccc=9`) stay standalone edit units; other bare marks are skipped so a letter-plus-mark unit enters only when a lexicon or affix form shows it.
    pub(crate) fn cased<'a>(
        locale: Option<&str>,
        entries: impl IntoIterator<Item = &'a str>,
        forms: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let casing = casing_of(locale);
        let mut seen = HashSet::new();
        let (mut listed, mut attested_only): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let mut counts: HashMap<String, usize> = HashMap::new();
        for (entry, attested) in entries
            .into_iter()
            .map(|e| (e, false))
            .chain(forms.into_iter().map(|f| (f, true)))
        {
            let lowered = lower_nfd(entry, casing);
            for unit in units(&lowered) {
                let base = base_of(unit);
                let virama = is_virama(base);
                if (is_mark(base) && !virama)
                    || base.is_whitespace()
                    || base.is_control()
                    || (attested && !base.is_alphabetic() && !virama)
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
            casing,
        }
    }
}

/// The case and diacritic candidates of `word`, cheapest first, and whether the cap cut the list.
pub(crate) fn tier0(word: &str, alphabet: &Alphabet) -> (Vec<Candidate>, bool) {
    let nfd: String = word.nfd().collect();
    let readings = readings(&nfd, alphabet.casing);
    let lower = readings[0].clone();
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
    for reading in &readings {
        add(&mut out, reading.clone(), Kind::Case);
    }
    if lower == nfd {
        let capital = titlecase_for_locale(&nfd, alphabet.casing);
        add(&mut out, capital.nfd().collect(), Kind::Case);
    }
    let mut capped = false;
    for reading in &readings {
        let row = units(reading);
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

// Reorders only when an adjacent unit boundary has a lower non-zero ccc following a higher one.
pub(crate) fn join_nfd(parts: &[&str]) -> String {
    let joined = parts.concat();
    let out_of_order = parts.windows(2).any(|w| {
        let (Some(prev), Some(next)) = (w[0].chars().next_back(), w[1].chars().next()) else {
            return false;
        };
        let (pc, nc) = (
            canonical_combining_class(prev),
            canonical_combining_class(next),
        );
        pc > 0 && nc > 0 && nc < pc
    });
    if out_of_order {
        joined.nfd().collect()
    } else {
        joined
    }
}

/// Calls `emit` with every word one edit from `row` and the edit that makes it: transpositions, deletions, substitutions, then insertions.
pub(crate) fn edit1_with<'a>(
    row: &[&'a str],
    alphabet: &'a Alphabet,
    emit: &mut dyn FnMut(String, EditOp<'a>),
) {
    for i in 0..row.len().saturating_sub(1) {
        if row[i] != row[i + 1] {
            let mut swapped = row.to_vec();
            swapped.swap(i, i + 1);
            emit(
                join_nfd(&swapped),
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
            emit(join_nfd(&kept), EditOp::Delete { unit: row[i] });
        }
    }
    // The letters the grammar lists come first, so a longer alphabet never delays a candidate the shorter one made; the attested-only units follow.
    let (listed, attested) = alphabet.units.split_at(alphabet.attested_from);
    substitute_and_insert(row, listed.iter().map(|u| (u, false)), emit);
    substitute_and_insert(row, attested.iter().map(|u| (u, true)), emit);
}

/// Substitutions then insertions of `pass`'s units. A unit that carries its own non-Indic mark may replace a letter with the same base; an Indic virama/pulli stays in `bare_chars`, so replacing a bare consonant with a marked one is always a real edit.
fn substitute_and_insert<'a, I: Iterator<Item = (&'a String, bool)> + Clone>(
    row: &[&'a str],
    pass: I,
    emit: &mut dyn FnMut(String, EditOp<'a>),
) {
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
                    join_nfd(&changed),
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
            emit(join_nfd(&grown), EditOp::Insert { unit });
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
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct CostLimits {
    pub(crate) max_cost: Option<u64>,
    pub(crate) max_edits: u8,
    pub(crate) cap: usize,
    /// Most unique edit candidates before edit-2 generation stops; `None` is no bound but `stop`.
    pub(crate) work: Option<u64>,
}

/// A costed pool, edit-1 then edit-2 and cheapest first inside each, and why it may be short of every candidate.
#[cfg(test)]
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

/// The edit-1 candidates of a word with costs, plus the full edit-1 map for edit-2.
pub(crate) struct CostedEdit1 {
    /// Edit-1 candidates within `max_cost`, sorted by `(cost, word)`.
    pub(crate) candidates: Vec<Candidate>,
    /// All unique edit-1 words in NFD mapped to their lowest 1-edit cost (including any over `max_cost`).
    pub(crate) one: HashMap<String, u64>,
    /// Edit-1 parents within `max_cost`, sorted by `(cost, word)`.
    pub(crate) parents: Vec<(String, u64)>,
    /// Largest 1-edit cost in `one` (0 if `one` is empty).
    pub(crate) max_one_cost: u64,
    /// Raw `edit1_with` calls made while generating edit-1.
    pub(crate) generated: u64,
}

/// Generates and prices every edit-1 candidate of `word`, keeping those within `max_cost` sorted by `(cost, word)`.
pub(crate) fn costed_edit1(
    word: &str,
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: &crate::cost_table::CostTable,
    max_cost: Option<u64>,
) -> CostedEdit1 {
    let over = |cost: u64| max_cost.is_some_and(|m| cost > m);
    let mut one: HashMap<String, u64> = HashMap::new();
    let mut generated = 0u64;
    for reading in readings(word, alphabet.casing) {
        edit1_with(&units(&reading), alphabet, &mut |w, op| {
            generated += 1;
            if !seen.contains(&w) {
                let cost = table.cost(op);
                let best = one.entry(w).or_insert(cost);
                *best = (*best).min(cost);
            }
        });
    }
    let max_one_cost = one.values().copied().max().unwrap_or(0);
    let mut parents: Vec<(String, u64)> = one
        .iter()
        .filter(|(_, c)| !over(**c))
        .map(|(w, c)| (w.clone(), *c))
        .collect();
    parents.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    let candidates = parents
        .iter()
        .map(|(w, c)| Candidate {
            word: w.clone(),
            kind: Kind::Edit,
            edits: 1,
            cost: *c,
        })
        .collect();
    CostedEdit1 {
        candidates,
        one,
        parents,
        max_one_cost,
        generated,
    }
}

/// Confusable rewrite candidates produced by applying each pair in `table.confusables()` on unit boundaries.
pub(crate) struct ConfusableCandidates {
    /// Unique NFD rewrite words mapped to their lowest pair cost within `max_cost`.
    pub(crate) costs: HashMap<String, u64>,
    /// Rewrite applications performed before deduplication.
    pub(crate) generated: u64,
    /// True when `stop` or `max_unique` ended generation early.
    pub(crate) stopped: bool,
    /// True when `max_unique` (not `stop`) ended generation early.
    pub(crate) work_stopped: bool,
}

/// Applies every `table.confusables()` rewrite at each matching unit boundary of `word`, keeping the cheapest cost per unique word.
pub(crate) fn confusable_candidates(
    word: &str,
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: &crate::cost_table::CostTable,
    max_cost: Option<u64>,
    max_unique: Option<usize>,
    stop: &mut dyn FnMut() -> bool,
) -> ConfusableCandidates {
    let mut costs: HashMap<String, u64> = HashMap::new();
    let mut generated = 0u64;
    let mut checks = 0u64;
    let rules = table.confusables();
    if rules.is_empty() {
        return ConfusableCandidates {
            costs,
            generated,
            stopped: false,
            work_stopped: false,
        };
    }
    let over = |cost: u64| max_cost.is_some_and(|m| cost > m);
    for reading in readings(word, alphabet.casing) {
        let row = units(&reading);
        for rule in rules {
            let from_len = rule.from.len();
            if from_len == 0 || from_len > row.len() || over(rule.cost) {
                continue;
            }
            for i in 0..=row.len() - from_len {
                checks += 1;
                if checks.is_multiple_of(64) && stop() {
                    return ConfusableCandidates {
                        costs,
                        generated,
                        stopped: true,
                        work_stopped: false,
                    };
                }
                if row[i..i + from_len]
                    .iter()
                    .zip(&rule.from)
                    .all(|(a, b)| *a == b.as_str())
                {
                    let mut out: Vec<&str> =
                        Vec::with_capacity(row.len() - from_len + rule.to.len());
                    out.extend_from_slice(&row[..i]);
                    out.extend(rule.to.iter().map(String::as_str));
                    out.extend_from_slice(&row[i + from_len..]);
                    let candidate = join_nfd(&out);
                    generated += 1;
                    if !seen.contains(&candidate) {
                        if let Some(best) = costs.get_mut(&candidate) {
                            *best = (*best).min(rule.cost);
                        } else {
                            if max_unique.is_some_and(|cap| costs.len() >= cap) {
                                return ConfusableCandidates {
                                    costs,
                                    generated,
                                    stopped: true,
                                    work_stopped: true,
                                };
                            }
                            costs.insert(candidate, rule.cost);
                        }
                    }
                }
            }
        }
    }
    ConfusableCandidates {
        costs,
        generated,
        stopped: false,
        work_stopped: false,
    }
}

/// Generates O(L) structured d=2 candidates (`longswapchar`, `movechar`, `doubletwochars`), deduplicated against `seen` and sorted by `(cost, word)`.
pub(crate) fn structured_d2(
    word: &str,
    alphabet: &Alphabet,
    seen: &HashSet<String>,
    table: Option<&crate::cost_table::CostTable>,
    max_cost: Option<u64>,
) -> Vec<Candidate> {
    let unit_cost = 2 * crate::cost_table::UNIT;
    let over = |cost: u64| max_cost.is_some_and(|m| cost > m);
    let mut best: HashMap<String, u64> = HashMap::new();
    let mut offer = |cand: String, cost: u64| {
        if !over(cost) && !seen.contains(&cand) {
            let entry = best.entry(cand).or_insert(cost);
            *entry = (*entry).min(cost);
        }
    };
    for reading in readings(word, alphabet.casing) {
        let row = units(&reading);
        let len = row.len();
        // longswapchar: swap two units separated by 1 or 2 positions.
        for i in 0..len {
            for gap in 2..=3usize {
                let Some(j) = i.checked_add(gap).filter(|&j| j < len) else {
                    continue;
                };
                if row[i] == row[j] {
                    continue;
                }
                let cost = table.map_or(unit_cost, |t| {
                    t.cost(EditOp::Substitute {
                        from: row[i],
                        to: row[j],
                    })
                    .saturating_add(t.cost(EditOp::Substitute {
                        from: row[j],
                        to: row[i],
                    }))
                });
                let mut swapped = row.clone();
                swapped.swap(i, j);
                offer(join_nfd(&swapped), cost);
            }
        }
        // movechar: move a unit 2 or 3 positions left or right.
        if len >= 3 {
            for i in 0..len {
                let cost = table.map_or(unit_cost, |t| {
                    t.cost(EditOp::Delete { unit: row[i] })
                        .saturating_add(t.cost(EditOp::Insert { unit: row[i] }))
                });
                for d in 2..=3usize {
                    if let Some(left) = i.checked_sub(d) {
                        let mut moved = row.clone();
                        let unit = moved.remove(i);
                        moved.insert(left, unit);
                        offer(join_nfd(&moved), cost);
                    }
                    if i + d < len {
                        let mut moved = row.clone();
                        let unit = moved.remove(i);
                        moved.insert(i + d, unit);
                        offer(join_nfd(&moved), cost);
                    }
                }
            }
        }
        // doubletwochars: collapse a repeated 2-unit sequence (`abab` -> `ab`).
        for i in 0..len.saturating_sub(3) {
            if row[i] == row[i + 2] && row[i + 1] == row[i + 3] {
                let cost = table.map_or(unit_cost, |t| {
                    t.cost(EditOp::Delete { unit: row[i] })
                        .saturating_add(t.cost(EditOp::Delete { unit: row[i + 1] }))
                });
                let mut collapsed = Vec::with_capacity(len - 2);
                collapsed.extend_from_slice(&row[..i + 2]);
                collapsed.extend_from_slice(&row[i + 4..]);
                offer(join_nfd(&collapsed), cost);
            }
        }
        // doubletwochars: double a 2-unit sequence (`ab` -> `abab`).
        for i in 0..len.saturating_sub(1) {
            let cost = table.map_or(unit_cost, |t| {
                t.cost(EditOp::Insert { unit: row[i] })
                    .saturating_add(t.cost(EditOp::Insert { unit: row[i + 1] }))
            });
            let mut doubled = Vec::with_capacity(len + 2);
            doubled.extend_from_slice(&row[..i + 2]);
            doubled.extend_from_slice(&row[i..i + 2]);
            doubled.extend_from_slice(&row[i + 2..]);
            offer(join_nfd(&doubled), cost);
        }
    }
    let mut out: Vec<Candidate> = best
        .into_iter()
        .map(|(word, cost)| Candidate {
            word,
            kind: Kind::Edit,
            edits: 2,
            cost,
        })
        .collect();
    out.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
    out
}

/// Lazy best-first edit-2 candidates with costs, emitted in exact `(cost, word)` order.
pub(crate) struct CostedTier2<'a> {
    alphabet: &'a Alphabet,
    table: &'a crate::cost_table::CostTable,
    cheapest_edit: u64,
    seen: &'a HashSet<String>,
    /// All unique edit-1 words mapped to their lowest cost so far (never emitted as edit-2).
    one: HashMap<String, u64>,
    /// Edit-1 words whose cost was lowered by a 2-edit path during parent expansion.
    pub(crate) lowered: HashMap<String, u64>,
    /// Edit-1 words initially over `max_cost` whose 2-edit path lowered them into `<= max_cost`.
    promoted: HashMap<String, u64>,
    unverified_one: HashSet<String>,
    parents: Vec<(String, u64)>,
    next_parent: usize,
    max_cost: Option<u64>,
    cap: usize,
    work: Option<u64>,
    /// Unique edit candidates discovered (`one.len() + unique_edit2`; if `cap` evicts a word and it is later re-added, it counts again).
    unique_made: u64,
    /// Raw `edit1_with` calls made while expanding edit-2 parents.
    pub(crate) generated: u64,
    /// Unique edit-2 words kept so far (`(cost, yielded)`). Yielded entries stay so later parents never re-emit them.
    best: HashMap<String, (u64, bool)>,
    /// Min-heap of `(cost, word)` for unyielded edit-2 candidates (may hold stale entries).
    frontier: BinaryHeap<Reverse<(u64, String)>>,
    /// Max-heap of `(cost, word)` for evicting the costliest unyielded candidate when `best.len() >= cap`.
    worst: BinaryHeap<(u64, String)>,
    yielded_count: usize,
    pub(crate) capped: bool,
    pub(crate) stopped: bool,
    pub(crate) work_stopped: bool,
    stop: &'a mut dyn FnMut() -> bool,
}

impl<'a> CostedTier2<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        alphabet: &'a Alphabet,
        table: &'a crate::cost_table::CostTable,
        seen: &'a HashSet<String>,
        one: HashMap<String, u64>,
        parents: Vec<(String, u64)>,
        max_cost: Option<u64>,
        cap: usize,
        work: Option<u64>,
        stop: &'a mut dyn FnMut() -> bool,
    ) -> Self {
        let unverified_one = match max_cost {
            Some(m) => one
                .iter()
                .filter(|(_, c)| **c > m)
                .map(|(w, _)| w.clone())
                .collect(),
            None => HashSet::new(),
        };
        let unique_made = one.len() as u64;
        Self {
            alphabet,
            table,
            cheapest_edit: table.cheapest_edit(),
            seen,
            one,
            lowered: HashMap::new(),
            promoted: HashMap::new(),
            unverified_one,
            parents,
            next_parent: 0,
            max_cost,
            cap,
            work,
            unique_made,
            generated: 0,
            best: HashMap::new(),
            frontier: BinaryHeap::new(),
            worst: BinaryHeap::new(),
            yielded_count: 0,
            capped: false,
            stopped: false,
            work_stopped: false,
            stop,
        }
    }

    pub(crate) fn has_unverified_one(&self) -> bool {
        !self.unverified_one.is_empty()
    }

    pub(crate) fn one_cost(&self, word: &str) -> Option<u64> {
        self.one.get(word).copied()
    }

    /// Expands parents while `base + cheapest_edit < bound` so all edit-1 lowerings below `bound` are known.
    pub(crate) fn settle_below(&mut self, bound: u64) {
        while !self.stopped
            && self.next_parent < self.parents.len()
            && self.parents[self.next_parent]
                .1
                .saturating_add(self.cheapest_edit)
                < bound
        {
            if !self.expand_next_parent() {
                break;
            }
        }
    }

    /// Drains and sorts any edit-1 words that started over `max_cost` and were lowered into `<= max_cost`.
    pub(crate) fn take_promoted(&mut self) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = self
            .promoted
            .drain()
            .map(|(word, cost)| Candidate {
                word,
                kind: Kind::Edit,
                edits: 1,
                cost,
            })
            .collect();
        out.sort_by(|a, b| (a.cost, &a.word).cmp(&(b.cost, &b.word)));
        out
    }

    /// True if at least one edit-2 candidate remains to be emitted, expanding at most until one is ready.
    pub(crate) fn peek_has_next(&mut self) -> bool {
        self.ensure_next()
    }

    /// All edit-1 words within `max_cost` in their settled `(cost, word)` order.
    pub(crate) fn settled_edit1_order(&self) -> Vec<(u64, &str)> {
        let mut out: Vec<(u64, &str)> = self
            .one
            .iter()
            .filter(|(_, c)| !self.max_cost.is_some_and(|m| **c > m))
            .map(|(w, c)| (*c, w.as_str()))
            .collect();
        out.sort_unstable();
        out
    }

    fn expand_next_parent(&mut self) -> bool {
        if self.stopped || self.next_parent >= self.parents.len() {
            return false;
        }
        if self.work.is_some_and(|w| self.unique_made >= w) {
            self.stopped = true;
            self.work_stopped = true;
            return false;
        }
        if (self.stop)() {
            self.stopped = true;
            return false;
        }
        let (parent, base) = self.parents[self.next_parent].clone();
        self.next_parent += 1;
        let parent_row = units(&parent);
        let alphabet = self.alphabet;
        let table = self.table;
        let max_cost = self.max_cost;
        let seen = self.seen;
        let mut generated = 0u64;
        // Collect accepted children of this parent so `edit1_with` does not borrow `self`.
        let mut batch: Vec<(String, u64)> = Vec::new();
        edit1_with(&parent_row, alphabet, &mut |w, op| {
            generated += 1;
            let cost = base + table.cost(op);
            if max_cost.is_some_and(|m| cost > m) || seen.contains(&w) {
                return;
            }
            batch.push((w, cost));
        });
        self.generated += generated;
        for (w, cost) in batch {
            if let Some(best_one) = self.one.get_mut(&w) {
                if cost < *best_one {
                    *best_one = cost;
                    self.lowered.insert(w.clone(), cost);
                    if self.unverified_one.contains(&w) {
                        let entry = self.promoted.entry(w).or_insert(cost);
                        *entry = (*entry).min(cost);
                    }
                }
            } else {
                self.offer_edit2(w, cost);
            }
        }
        true
    }

    fn offer_edit2(&mut self, word: String, cost: u64) {
        if let Some((held, yielded)) = self.best.get_mut(&word) {
            if cost < *held {
                debug_assert!(!*yielded, "yielded candidate cannot be undercut");
                *held = cost;
                self.frontier.push(Reverse((cost, word.clone())));
                self.worst.push((cost, word));
                self.trim_stale();
            }
            return;
        }
        if self.best.len() >= self.cap {
            self.capped = true;
            if self.yielded_count >= self.cap {
                return;
            }
            self.drop_stale_worst();
            match self.worst.peek() {
                Some((c, w)) if (cost, &word) < (*c, w) => {
                    let (_, gone) = self.worst.pop().expect("peeked");
                    self.best.remove(&gone);
                    self.trim_stale();
                }
                _ => return,
            }
        }
        self.unique_made += 1;
        self.best.insert(word.clone(), (cost, false));
        self.frontier.push(Reverse((cost, word.clone())));
        self.worst.push((cost, word));
    }

    fn drop_stale_worst(&mut self) {
        while let Some((c, w)) = self.worst.peek() {
            if self.best.get(w) == Some(&(*c, false)) {
                break;
            }
            self.worst.pop();
        }
    }

    fn trim_stale(&mut self) {
        if self.worst.len() > 2 * self.best.len() + 1024 {
            self.worst = self
                .best
                .iter()
                .filter(|(_, (_, yielded))| !*yielded)
                .map(|(w, (c, _))| (*c, w.clone()))
                .collect();
        }
        if self.frontier.len() > 2 * self.best.len() + 1024 {
            self.frontier = self
                .best
                .iter()
                .filter(|(_, (_, yielded))| !*yielded)
                .map(|(w, (c, _))| Reverse((*c, w.clone())))
                .collect();
        }
    }

    fn ensure_next(&mut self) -> bool {
        loop {
            while let Some(Reverse((cost, word))) = self.frontier.peek() {
                if self.best.get(word) == Some(&(*cost, false)) {
                    break;
                }
                self.frontier.pop();
            }
            if self.yielded_count >= self.cap && self.capped {
                return false;
            }
            let need_more = match self.frontier.peek() {
                None => true,
                Some(Reverse((top_cost, _))) => {
                    self.next_parent < self.parents.len()
                        && self.parents[self.next_parent]
                            .1
                            .saturating_add(self.cheapest_edit)
                            <= *top_cost
                }
            };
            if need_more
                && !self.stopped
                && self.next_parent < self.parents.len()
                && self.expand_next_parent()
            {
                continue;
            }
            return self.frontier.peek().is_some();
        }
    }
}

impl Iterator for CostedTier2<'_> {
    type Item = Candidate;

    fn next(&mut self) -> Option<Candidate> {
        if !self.ensure_next() {
            return None;
        }
        let Reverse((cost, word)) = self.frontier.pop()?;
        let entry = self.best.get_mut(&word).expect("ensure_next checked best");
        if self.yielded_count >= self.cap {
            self.capped = true;
            return None;
        }
        entry.1 = true;
        self.yielded_count += 1;
        Some(Candidate {
            word,
            kind: Kind::Edit,
            edits: 2,
            cost,
        })
    }
}

/// Edit-1 and edit-2 candidates with costs, sorted by (tier, cost, form): edit-1 first, then edit-2. Edit-1 is always whole; edit-2 parents are expanded cheapest first until `stop` says so, and only the cheapest `cap` children are kept.
#[cfg(test)]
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
    let edit1 = costed_edit1(word, alphabet, seen, table, max_cost);
    let mut generated = edit1.generated;
    let mut candidates = edit1.candidates;
    let mut capped = false;
    let mut stopped = false;
    let mut work_stopped = false;
    if max_edits >= 2 && !edit1.parents.is_empty() {
        let mut tier2 = CostedTier2::new(
            alphabet,
            table,
            seen,
            edit1.one,
            edit1.parents,
            max_cost,
            cap,
            work,
            stop,
        );
        let edit2: Vec<Candidate> = tier2.by_ref().collect();
        let promoted = tier2.take_promoted();
        generated += tier2.generated;
        capped = tier2.capped;
        stopped = tier2.stopped;
        work_stopped = tier2.work_stopped;
        if !tier2.lowered.is_empty() {
            for c in &mut candidates {
                if let Some(&lowered) = tier2.lowered.get(&c.word) {
                    c.cost = lowered;
                }
            }
            candidates.extend(promoted);
            candidates
                .sort_by(|a, b| (a.tier(), a.cost, &a.word).cmp(&(b.tier(), b.cost, &b.word)));
        }
        candidates.extend(edit2);
    }
    CostedPool {
        candidates,
        capped,
        stopped,
        work_stopped,
        generated,
    }
}

/// The most edit-2 candidates a costed search keeps (the cheapest by cost, then form); the rest are cut and the answer says so.
pub(crate) const MAX_COSTED_CANDIDATES: usize = 250_000;

/// The edit-1 candidates of `word`, deduplicated against `seen` (which gains them), in generation order.
pub(crate) fn tier1(word: &str, alphabet: &Alphabet, seen: &mut HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    for reading in readings(word, alphabet.casing) {
        let words = edit1(&units(&reading), alphabet);
        out.extend(words.into_iter().filter(|w| seen.insert(w.clone())));
    }
    out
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

    #[cfg(test)]
    pub(crate) fn parents_expanded(&self) -> usize {
        self.next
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
