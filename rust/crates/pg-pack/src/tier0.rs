//! Compact `T0AC` tier-0 accepted word list (`#918`): sorted, deduplicated UTF-8 lines.

use thiserror::Error;

/// Default maximum number of accepted surface forms stored in `T0AC`.
pub const MAX_TIER0_WORDS: usize = 10_000;

/// Typed errors returned when encoding or decoding a `T0AC` section payload.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Tier0Error {
    #[error("T0AC payload is not valid UTF-8: {0}")]
    InvalidUtf8(String),
    #[error("T0AC payload length {declared} exceeds limit of {limit} byte(s)")]
    ExceedsLimit { declared: usize, limit: usize },
    #[error("T0AC word list contains {count} words, exceeding max {max}")]
    TooManyWords { count: usize, max: usize },
    #[error("T0AC word list contains an empty or multiline entry")]
    InvalidEntry,
    #[error("T0AC word list is not strictly sorted and deduplicated")]
    NotSortedUnique,
}

/// Canonical, sorted, deduplicated UTF-8 word list stored in the v2 `T0AC` section.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tier0AcceptedList {
    words: Vec<String>,
}

impl Tier0AcceptedList {
    /// Builds a canonical sorted, deduplicated list (rejecting empty entries or embedded newlines).
    pub fn from_words<I, S>(words: I, max_words: usize) -> Result<Self, Tier0Error>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut out: Vec<String> = Vec::new();
        for w in words {
            let word = w.into();
            if word.is_empty() || word.contains(['\n', '\r']) {
                return Err(Tier0Error::InvalidEntry);
            }
            out.push(word);
        }
        out.sort();
        out.dedup();
        if out.len() > max_words {
            return Err(Tier0Error::TooManyWords {
                count: out.len(),
                max: max_words,
            });
        }
        Ok(Self { words: out })
    }

    /// Encodes as canonical LF-terminated UTF-8 lines (empty list encodes to 0 bytes).
    pub fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        for word in &self.words {
            bytes.extend_from_slice(word.as_bytes());
            bytes.push(b'\n');
        }
        bytes
    }

    /// Decodes and validates a `T0AC` payload against `max_bytes` and `MAX_TIER0_WORDS`.
    pub fn decode(bytes: &[u8], max_bytes: usize) -> Result<Self, Tier0Error> {
        if bytes.len() > max_bytes {
            return Err(Tier0Error::ExceedsLimit {
                declared: bytes.len(),
                limit: max_bytes,
            });
        }
        if bytes.is_empty() {
            return Ok(Self { words: Vec::new() });
        }
        let text =
            std::str::from_utf8(bytes).map_err(|e| Tier0Error::InvalidUtf8(e.to_string()))?;
        let trimmed = text.strip_suffix('\n').unwrap_or(text);
        let mut words: Vec<String> = Vec::new();
        for line in trimmed.split('\n') {
            if line.is_empty() || line.contains('\r') {
                return Err(Tier0Error::InvalidEntry);
            }
            if let Some(prev) = words.last() {
                if line <= prev.as_str() {
                    return Err(Tier0Error::NotSortedUnique);
                }
            }
            words.push(line.to_string());
            if words.len() > MAX_TIER0_WORDS {
                return Err(Tier0Error::TooManyWords {
                    count: words.len(),
                    max: MAX_TIER0_WORDS,
                });
            }
        }
        Ok(Self { words })
    }

    /// Returns whether `word` is present via binary search.
    #[inline]
    pub fn contains(&self, word: &str) -> bool {
        self.words
            .binary_search_by(|w| w.as_str().cmp(word))
            .is_ok()
    }

    /// Returns the sorted accepted words.
    #[inline]
    pub fn words(&self) -> &[String] {
        &self.words
    }

    /// Returns the number of words in the list.
    #[inline]
    pub fn len(&self) -> usize {
        self.words.len()
    }

    /// Returns whether the list is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }
}
