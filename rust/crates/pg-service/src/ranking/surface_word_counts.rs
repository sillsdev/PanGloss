//! Compact NFC-keyed surface-word count lookup with sparse lowercase fallback (`#1757`).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

use unicode_normalization::UnicodeNormalization;

use crate::morpheme_stats::MAX_TYPES_PER_TEXT;

fn is_nfc_str(text: &str) -> bool {
    text.chars().eq(text.nfc())
}

fn normalize_nfc(text: &str) -> Cow<'_, str> {
    if is_nfc_str(text) {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.nfc().collect())
    }
}

pub(crate) fn lower_nfc(nfc_text: &str) -> String {
    let lower = nfc_text.to_lowercase();
    if is_nfc_str(&lower) {
        lower
    } else {
        lower.nfc().collect()
    }
}

/// True when the active request or grammar language tag selects Turkish `İ -> i` / `I -> ı` folding.
pub(crate) fn is_turkish_locale(request_lang: Option<&str>, session_lang: Option<&str>) -> bool {
    for tag in [request_lang, session_lang].into_iter().flatten() {
        let lower = tag.trim().to_ascii_lowercase();
        let primary = lower.split(['-', '_']).next().unwrap_or("");
        if primary == "tr" || primary == "tur" {
            return true;
        }
    }
    false
}

/// Locale-aware NFC lowercase folding (`turkish`: `İ` -> `i`, `I` -> `ı`, standard Unicode otherwise).
pub(crate) fn fold_nfc(text: &str, turkish: bool) -> String {
    let nfc = normalize_nfc(text);
    if !turkish {
        return lower_nfc(nfc.as_ref());
    }
    let mut out = String::with_capacity(nfc.len());
    for ch in nfc.chars() {
        match ch {
            '\u{0130}' => out.push('i'),
            'I' => out.push('\u{0131}'),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    if is_nfc_str(&out) {
        out
    } else {
        out.nfc().collect()
    }
}

/// Returns `Some(0)` for an exact prefix, `Some(1)` for one Damerau-Levenshtein prefix edit (sub/del/ins/trans), or `None`.
pub(crate) fn prefix_edit_distance_le1_units(p: &[&str], w: &[&str]) -> Option<u8> {
    if w.len() + 1 < p.len() {
        return None;
    }
    let mut i = 0;
    while i < p.len() && i < w.len() && p[i] == w[i] {
        i += 1;
    }
    if i == p.len() {
        return Some(0);
    }
    if i == w.len() {
        return (i + 1 == p.len()).then_some(1);
    }
    if w[i + 1..].starts_with(&p[i + 1..])
        || w[i..].starts_with(&p[i + 1..])
        || w[i + 1..].starts_with(&p[i..])
    {
        return Some(1);
    }
    if i + 1 < p.len()
        && i + 1 < w.len()
        && p[i] == w[i + 1]
        && p[i + 1] == w[i]
        && w[i + 2..].starts_with(&p[i + 2..])
    {
        return Some(1);
    }
    None
}

fn prefix_edit_distance_le1_bytes(p: &[u8], w: &[u8]) -> Option<u8> {
    if w.len() + 1 < p.len() {
        return None;
    }
    let mut i = 0;
    while i < p.len() && i < w.len() && p[i] == w[i] {
        i += 1;
    }
    if i == p.len() {
        return Some(0);
    }
    if i == w.len() {
        return (i + 1 == p.len()).then_some(1);
    }
    if w[i + 1..].starts_with(&p[i + 1..])
        || w[i..].starts_with(&p[i + 1..])
        || w[i + 1..].starts_with(&p[i..])
    {
        return Some(1);
    }
    if i + 1 < p.len()
        && i + 1 < w.len()
        && p[i] == w[i + 1]
        && p[i + 1] == w[i]
        && w[i + 2..].starts_with(&p[i + 2..])
    {
        return Some(1);
    }
    None
}

/// Compact NFC word-count table with sparse lowercase fallback and sorted NFC vector for `O(log N + K)` prefix lookup (`exact` first; bounded by `max_count`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceWordCounts {
    exact: HashMap<Box<str>, u32>,
    folded: HashMap<Box<str>, u32>,
    /// Sparse Turkish-folded lookup (`İ -> i`, `I -> ı`), populated only when `tr_folded != lower` or `tr_folded` contains `i`/`ı`.
    folded_turkish: HashMap<Box<str>, u32>,
    sorted: Vec<(Box<str>, u32)>,
    /// Indices into `sorted` for keys that contain uppercase/mixed-case characters (sparse in lowercase corpora).
    mixed_case_indices: Vec<usize>,
    max_count: u32,
    total_count: u64,
}

impl Default for SurfaceWordCounts {
    fn default() -> Self {
        Self::empty()
    }
}

impl SurfaceWordCounts {
    /// Constructs an empty count table.
    pub fn empty() -> Self {
        Self {
            exact: HashMap::new(),
            folded: HashMap::new(),
            folded_turkish: HashMap::new(),
            sorted: Vec::new(),
            mixed_case_indices: Vec::new(),
            max_count: 0,
            total_count: 0,
        }
    }

    /// Validates strictly ascending, unique, non-empty NFC `(word, count)` pairs (`count >= 1`, `<= MAX_TYPES_PER_TEXT`).
    pub fn from_sorted_pairs(pairs: &[(String, u32)]) -> Result<Self, String> {
        if pairs.is_empty() {
            return Err("wordCounts must not be empty".to_string());
        }
        if pairs.len() > MAX_TYPES_PER_TEXT {
            return Err(format!(
                "wordCounts has {} entries, exceeding limit of {MAX_TYPES_PER_TEXT}",
                pairs.len()
            ));
        }
        let mut exact: HashMap<Box<str>, u32> = HashMap::with_capacity(pairs.len());
        let mut folded: HashMap<Box<str>, u32> = HashMap::new();
        let mut folded_turkish: HashMap<Box<str>, u32> = HashMap::new();
        let mut sorted: Vec<(Box<str>, u32)> = Vec::with_capacity(pairs.len());
        let mut mixed_case_indices: Vec<usize> = Vec::new();
        let mut max_count = 0u32;
        let mut total_count = 0u64;
        let mut prev: Option<&str> = None;
        for (word, count) in pairs {
            if word.is_empty() {
                return Err("wordCounts contains an empty word".to_string());
            }
            if *count == 0 {
                return Err(format!("wordCounts entry {word:?} has count 0"));
            }
            if !is_nfc_str(word) {
                return Err(format!("wordCounts entry {word:?} is not NFC-normalized"));
            }
            if let Some(p) = prev {
                if word.as_str() <= p {
                    return Err(format!(
                        "wordCounts entries must be strictly sorted and unique ({word:?} after {p:?})"
                    ));
                }
            }
            prev = Some(word.as_str());
            let key: Box<str> = word.as_str().into();
            exact.insert(key.clone(), *count);
            let idx = sorted.len();
            sorted.push((key, *count));
            let lower = lower_nfc(word);
            if lower != *word {
                mixed_case_indices.push(idx);
                let tr_folded = fold_nfc(word, true);
                if tr_folded != lower || tr_folded.contains(['i', '\u{0131}']) {
                    let tr_entry = folded_turkish
                        .entry(tr_folded.into_boxed_str())
                        .or_insert(0);
                    *tr_entry = (*tr_entry).max(*count);
                }
                let entry = folded.entry(lower.into_boxed_str()).or_insert(0);
                *entry = (*entry).max(*count);
            }
            max_count = max_count.max(*count);
            total_count = total_count.saturating_add(u64::from(*count));
        }
        Ok(Self {
            exact,
            folded,
            folded_turkish,
            sorted,
            mixed_case_indices,
            max_count,
            total_count,
        })
    }

    /// Builds a table from arbitrary `(word, count)` pairs, NFC-normalizing, summing duplicates, and skipping empty or zero entries.
    pub fn from_entries<K: AsRef<str>>(entries: impl IntoIterator<Item = (K, u32)>) -> Self {
        let mut merged: BTreeMap<String, u32> = BTreeMap::new();
        for (raw, count) in entries {
            let word = raw.as_ref();
            if word.is_empty() || count == 0 {
                continue;
            }
            let nfc = normalize_nfc(word).into_owned();
            let slot = merged.entry(nfc).or_insert(0);
            *slot = slot.saturating_add(count);
        }
        Self::from_merged(merged)
    }

    /// Builds a table from a `HashMap<String, u32>`, NFC-normalizing and summing duplicates.
    pub fn from_hash_map(map: &HashMap<String, u32>) -> Self {
        Self::from_entries(map.iter().map(|(k, v)| (k.as_str(), *v)))
    }

    fn from_merged(merged: BTreeMap<String, u32>) -> Self {
        let mut exact: HashMap<Box<str>, u32> = HashMap::with_capacity(merged.len());
        let mut folded: HashMap<Box<str>, u32> = HashMap::new();
        let mut folded_turkish: HashMap<Box<str>, u32> = HashMap::new();
        let mut sorted: Vec<(Box<str>, u32)> = Vec::with_capacity(merged.len());
        let mut mixed_case_indices: Vec<usize> = Vec::new();
        let mut max_count = 0u32;
        let mut total_count = 0u64;
        for (word, count) in merged {
            let key: Box<str> = word.as_str().into();
            let idx = sorted.len();
            sorted.push((key.clone(), count));
            let lower = lower_nfc(&word);
            if lower != word {
                mixed_case_indices.push(idx);
                let tr_folded = fold_nfc(&word, true);
                if tr_folded != lower || tr_folded.contains(['i', '\u{0131}']) {
                    let tr_entry = folded_turkish
                        .entry(tr_folded.into_boxed_str())
                        .or_insert(0);
                    *tr_entry = (*tr_entry).max(count);
                }
                let entry = folded.entry(lower.into_boxed_str()).or_insert(0);
                *entry = (*entry).max(count);
            }
            max_count = max_count.max(count);
            total_count = total_count.saturating_add(u64::from(count));
            exact.insert(key, count);
        }
        Self {
            exact,
            folded,
            folded_turkish,
            sorted,
            mixed_case_indices,
            max_count,
            total_count,
        }
    }

    /// Up to `limit` `(nfc_word, count)` prefix matches (exact + case-folded, Turkish `İ -> i` / `I -> ı` when `turkish`), sorted by count desc then key asc.
    pub fn prefix_matches(&self, prefix: &str, turkish: bool, limit: usize) -> Vec<(String, u32)> {
        if self.sorted.is_empty() || limit == 0 {
            return Vec::new();
        }
        let nfc_prefix = normalize_nfc(prefix);
        let folded_prefix = fold_nfc(nfc_prefix.as_ref(), turkish);
        let mut best: BTreeMap<&str, u32> = BTreeMap::new();
        self.collect_exact_prefix(nfc_prefix.as_ref(), &mut best);
        if folded_prefix != nfc_prefix.as_ref() {
            self.collect_exact_prefix(&folded_prefix, &mut best);
        }
        for &idx in &self.mixed_case_indices {
            let (word, count) = &self.sorted[idx];
            if fold_nfc(word, turkish).starts_with(&folded_prefix) {
                best.entry(word.as_ref())
                    .and_modify(|c| *c = (*c).max(*count))
                    .or_insert(*count);
            }
        }
        let mut out: Vec<(String, u32)> =
            best.into_iter().map(|(w, c)| (w.to_string(), c)).collect();
        out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        out.truncate(limit);
        out
    }

    /// Up to `limit` `(nfc_word, count, edits)` prefix matches allowing `<= 1` edit (exact first, then `count desc, word asc`).
    pub fn prefix_matches_edit1(
        &self,
        prefix: &str,
        turkish: bool,
        limit: usize,
    ) -> Vec<(String, u32, u8)> {
        const MAX_EDIT1_SCAN: usize = 100_000;
        if self.sorted.is_empty() || limit == 0 {
            return Vec::new();
        }
        let exact = self.prefix_matches(prefix, turkish, limit);
        let mut out: Vec<(String, u32, u8)> =
            exact.iter().map(|(w, c)| (w.clone(), *c, 0u8)).collect();
        if out.len() >= limit {
            return out;
        }
        let exact_set: std::collections::HashSet<&str> =
            exact.iter().map(|(w, _)| w.as_str()).collect();
        let nfc_prefix = normalize_nfc(prefix);
        let folded_prefix = fold_nfc(nfc_prefix.as_ref(), turkish);
        let prefix_nfd: String = folded_prefix.nfd().collect();
        let prefix_units = crate::candidates::units(&prefix_nfd);
        let prefix_ascii =
            folded_prefix.is_ascii() && !folded_prefix.bytes().any(|b| b.is_ascii_uppercase());

        let mut edit1: BTreeMap<&str, u32> = BTreeMap::new();
        let mut mixed_set: Option<std::collections::HashSet<usize>> = None;
        if !self.mixed_case_indices.is_empty() {
            mixed_set = Some(self.mixed_case_indices.iter().copied().collect());
        }
        for (idx, (word, count)) in self.sorted.iter().enumerate() {
            if idx >= MAX_EDIT1_SCAN {
                break;
            }
            if exact_set.contains(word.as_ref()) {
                continue;
            }
            let is_mixed = mixed_set.as_ref().is_some_and(|s| s.contains(&idx));
            let matched = if !is_mixed && prefix_ascii && word.is_ascii() {
                prefix_edit_distance_le1_bytes(folded_prefix.as_bytes(), word.as_bytes()) == Some(1)
            } else {
                // Zero-alloc length lower bound: `word.chars().count() >= word_units.len()` always holds.
                if word.chars().count() + 1 < prefix_units.len() {
                    continue;
                }
                let word_folded = if !is_mixed {
                    // Entries outside `mixed_case_indices` contain no `I` or `İ`, so Turkish folding is identity.
                    Cow::Borrowed(word.as_ref())
                } else {
                    Cow::Owned(fold_nfc(word.as_ref(), turkish))
                };
                let word_nfd: Cow<'_, str> = if word_folded.is_ascii() {
                    Cow::Borrowed(word_folded.as_ref())
                } else {
                    Cow::Owned(word_folded.nfd().collect())
                };
                let word_units = crate::candidates::units(word_nfd.as_ref());
                prefix_edit_distance_le1_units(&prefix_units, &word_units) == Some(1)
            };
            if matched {
                edit1
                    .entry(word.as_ref())
                    .and_modify(|c| *c = (*c).max(*count))
                    .or_insert(*count);
            }
        }
        let mut edit1_vec: Vec<(String, u32, u8)> = edit1
            .into_iter()
            .map(|(w, c)| (w.to_string(), c, 1u8))
            .collect();
        edit1_vec.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let remaining = limit.saturating_sub(out.len());
        edit1_vec.truncate(remaining);
        out.extend(edit1_vec);
        out
    }

    fn collect_exact_prefix<'a>(&'a self, prefix: &str, out: &mut BTreeMap<&'a str, u32>) {
        if prefix.is_empty() {
            for (word, count) in &self.sorted {
                out.entry(word.as_ref())
                    .and_modify(|c| *c = (*c).max(*count))
                    .or_insert(*count);
            }
            return;
        }
        let start = self.sorted.partition_point(|(w, _)| w.as_ref() < prefix);
        for (word, count) in &self.sorted[start..] {
            if !word.starts_with(prefix) {
                break;
            }
            out.entry(word.as_ref())
                .and_modify(|c| *c = (*c).max(*count))
                .or_insert(*count);
        }
    }

    /// Exact-or-case-folded NFC lookup (`0` when absent), honoring Turkish `İ -> i` / `I -> ı` when `turkish` is `true`.
    pub fn get_folded(&self, word: &str, turkish: bool) -> u32 {
        if !turkish {
            return self.get(word);
        }
        if self.exact.is_empty() {
            return 0;
        }
        let nfc = normalize_nfc(word);
        let mut best = self
            .exact
            .get(word)
            .copied()
            .or_else(|| {
                matches!(nfc, Cow::Owned(_))
                    .then(|| self.exact.get(nfc.as_ref()).copied())
                    .flatten()
            })
            .unwrap_or(0);
        let folded = fold_nfc(nfc.as_ref(), true);
        if folded != nfc.as_ref() {
            best = best.max(self.exact.get(folded.as_str()).copied().unwrap_or(0));
        }
        best = best.max(
            self.folded_turkish
                .get(folded.as_str())
                .copied()
                .unwrap_or(0),
        );
        // Only fall back to `folded` when no `i`/`ı` is present so dotless `I` never leaks into dotted `i`.
        if !folded.contains(['i', '\u{0131}']) {
            best = best.max(self.folded.get(folded.as_str()).copied().unwrap_or(0));
        }
        best
    }

    /// Returns the number of exact NFC word types stored.
    pub fn len(&self) -> usize {
        self.exact.len()
    }

    /// Returns `true` when no word counts are stored.
    pub fn is_empty(&self) -> bool {
        self.exact.is_empty()
    }

    /// Returns the number of sparse lowercase fallback entries stored (mixed-case keys only).
    #[cfg(test)]
    pub(crate) fn folded_len(&self) -> usize {
        self.folded.len()
    }

    /// Returns the number of sparse Turkish-folded fallback entries stored.
    #[cfg(test)]
    pub(crate) fn folded_turkish_len(&self) -> usize {
        self.folded_turkish.len()
    }

    /// Maximum count held in the table (`0` when empty). Guaranteed `>= self.get(word)` for all `word`.
    pub fn max_count(&self) -> u32 {
        self.max_count
    }

    /// Sum of exact token counts held in the table (`0` when empty, saturating).
    pub fn total_count(&self) -> u64 {
        self.total_count
    }

    /// Exact-first NFC lookup with lowercase NFC fallback (`0` when absent).
    pub fn get(&self, word: &str) -> u32 {
        if self.exact.is_empty() {
            return 0;
        }
        if let Some(&count) = self.exact.get(word) {
            return count;
        }
        let nfc = normalize_nfc(word);
        if matches!(nfc, Cow::Owned(_)) {
            if let Some(&count) = self.exact.get(nfc.as_ref()) {
                return count;
            }
        }
        let lower = lower_nfc(nfc.as_ref());
        let from_exact = if lower != nfc.as_ref() {
            self.exact.get(lower.as_str()).copied().unwrap_or(0)
        } else {
            0
        };
        let from_folded = self.folded.get(lower.as_str()).copied().unwrap_or(0);
        from_exact.max(from_folded)
    }

    /// Exports exact entries sorted ascending by NFC key.
    pub fn to_sorted_pairs(&self) -> Vec<(String, u32)> {
        let mut pairs: Vec<(String, u32)> = self
            .exact
            .iter()
            .map(|(k, v)| (k.as_ref().to_string(), *v))
            .collect();
        pairs.sort_by(|a, b| a.0.cmp(&b.0));
        pairs
    }

    /// Order-independent deterministic hash over the stored exact entries.
    pub(crate) fn content_hash(&self) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        for (word, count) in self.to_sorted_pairs() {
            word.hash(&mut hasher);
            count.hash(&mut hasher);
        }
        hasher.finish()
    }
}
