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

/// Compact NFC word-count table with sparse lowercase fallback and sorted NFC vector for `O(log N + K)` prefix lookup (`exact` first; bounded by `max_count`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceWordCounts {
    exact: HashMap<Box<str>, u32>,
    folded: HashMap<Box<str>, u32>,
    sorted: Vec<(Box<str>, u32)>,
    /// Indices into `sorted` for keys that contain uppercase/mixed-case characters (sparse in lowercase corpora).
    mixed_case_indices: Vec<usize>,
    max_count: u32,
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
            sorted: Vec::new(),
            mixed_case_indices: Vec::new(),
            max_count: 0,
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
        let mut sorted: Vec<(Box<str>, u32)> = Vec::with_capacity(pairs.len());
        let mut mixed_case_indices: Vec<usize> = Vec::new();
        let mut max_count = 0u32;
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
                let entry = folded.entry(lower.into_boxed_str()).or_insert(0);
                *entry = (*entry).max(*count);
            }
            max_count = max_count.max(*count);
        }
        Ok(Self {
            exact,
            folded,
            sorted,
            mixed_case_indices,
            max_count,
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
        let mut sorted: Vec<(Box<str>, u32)> = Vec::with_capacity(merged.len());
        let mut mixed_case_indices: Vec<usize> = Vec::new();
        let mut max_count = 0u32;
        for (word, count) in merged {
            let key: Box<str> = word.as_str().into();
            let idx = sorted.len();
            sorted.push((key.clone(), count));
            let lower = lower_nfc(&word);
            if lower != word {
                mixed_case_indices.push(idx);
                let entry = folded.entry(lower.into_boxed_str()).or_insert(0);
                *entry = (*entry).max(count);
            }
            max_count = max_count.max(count);
            exact.insert(key, count);
        }
        Self {
            exact,
            folded,
            sorted,
            mixed_case_indices,
            max_count,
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
        // Scan only mixed-case entries with Turkish folding so dotless `I` never leaks into dotted `i`.
        for &idx in &self.mixed_case_indices {
            let (entry_word, count) = &self.sorted[idx];
            if fold_nfc(entry_word, true) == folded {
                best = best.max(*count);
            }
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

    /// Maximum count held in the table (`0` when empty). Guaranteed `>= self.get(word)` for all `word`.
    pub fn max_count(&self) -> u32 {
        self.max_count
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
