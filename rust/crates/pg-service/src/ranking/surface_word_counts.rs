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

fn lower_nfc(nfc_text: &str) -> String {
    let lower = nfc_text.to_lowercase();
    if is_nfc_str(&lower) {
        lower
    } else {
        lower.nfc().collect()
    }
}

/// Compact NFC-keyed word-count table with a sparse lowercase fallback for mixed-case keys (exact lookups first; `max_count` bounds [`Self::get`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SurfaceWordCounts {
    exact: HashMap<Box<str>, u32>,
    folded: HashMap<Box<str>, u32>,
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
            exact.insert(key, *count);
            let lower = lower_nfc(word);
            if lower != *word {
                let entry = folded.entry(lower.into_boxed_str()).or_insert(0);
                *entry = (*entry).max(*count);
            }
            max_count = max_count.max(*count);
        }
        Ok(Self {
            exact,
            folded,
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
        let mut max_count = 0u32;
        for (word, count) in merged {
            let lower = lower_nfc(&word);
            if lower != word {
                let entry = folded.entry(lower.into_boxed_str()).or_insert(0);
                *entry = (*entry).max(count);
            }
            max_count = max_count.max(count);
            exact.insert(word.into_boxed_str(), count);
        }
        Self {
            exact,
            folded,
            max_count,
        }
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
