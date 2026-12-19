//! Coordinates of the character where segmentation stopped, in the word as sent.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// Where a word stops segmenting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct UnsegmentableAt {
    /// The character index of the first character no definition covers.
    pub char_index: usize,
    /// Its UTF-8 byte offset in the word as sent.
    pub offset: usize,
}

impl UnsegmentableAt {
    /// Position of `char_index` in `word` when `word` is already NFD, or `None` when out of bounds.
    fn from_word_and_char_index(word: &str, char_index: usize) -> Option<Self> {
        let (offset, _) = word.char_indices().nth(char_index)?;
        Some(Self { char_index, offset })
    }

    /// Position in `sent` corresponding to `nfd_char_index` in `nfd(sent)`, or `None` when out of bounds.
    pub fn from_sent_and_nfd_char_index(sent: &str, nfd_char_index: usize) -> Option<Self> {
        if unicode_normalization::is_nfd(sent) {
            return Self::from_word_and_char_index(sent, nfd_char_index);
        }
        let mut nfd_seen = 0usize;
        for (char_index, (offset, ch)) in sent.char_indices().enumerate() {
            nfd_seen += ch.nfd().count();
            if nfd_seen > nfd_char_index {
                return Some(Self { char_index, offset });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::UnsegmentableAt;

    #[test]
    fn ascii_start_and_mid_word() {
        assert_eq!(
            UnsegmentableAt::from_word_and_char_index("q", 0),
            Some(UnsegmentableAt {
                char_index: 0,
                offset: 0,
            })
        );
        assert_eq!(
            UnsegmentableAt::from_word_and_char_index("axa", 1),
            Some(UnsegmentableAt {
                char_index: 1,
                offset: 1,
            })
        );
    }

    #[test]
    fn multibyte_and_nfc_before_offending_char() {
        // Precomposed `é` (U+00E9, 2 UTF-8 bytes) before `x`.
        assert_eq!(
            UnsegmentableAt::from_word_and_char_index("éx", 1),
            Some(UnsegmentableAt {
                char_index: 1,
                offset: 2,
            })
        );
        assert_eq!(
            UnsegmentableAt::from_sent_and_nfd_char_index("éx", 2),
            Some(UnsegmentableAt {
                char_index: 1,
                offset: 2,
            })
        );
        // NFD `e` + U+0301 (3 UTF-8 bytes, 2 chars) before `x`.
        assert_eq!(
            UnsegmentableAt::from_sent_and_nfd_char_index("e\u{0301}x", 2),
            Some(UnsegmentableAt {
                char_index: 2,
                offset: 3,
            })
        );
        // Mixed NFC + NFD + 2-byte Greek letter before `x`.
        assert_eq!(
            UnsegmentableAt::from_sent_and_nfd_char_index("éλx", 3),
            Some(UnsegmentableAt {
                char_index: 2,
                offset: 4,
            })
        );
        // Mixed NFD+NFC prefix (`e` + U+0301 + `é` = 4 NFD chars, 3 sent chars, 5 bytes) before `x`.
        assert_eq!(
            UnsegmentableAt::from_sent_and_nfd_char_index("e\u{0301}éx", 4),
            Some(UnsegmentableAt {
                char_index: 3,
                offset: 5,
            })
        );
        // NFC-excluded precomposed scalar (U+0958 = 2 NFD chars, 1 sent char, 3 bytes) before `x`.
        assert_eq!(
            UnsegmentableAt::from_sent_and_nfd_char_index("\u{0958}x", 2),
            Some(UnsegmentableAt {
                char_index: 1,
                offset: 3,
            })
        );
    }

    #[test]
    fn empty_or_out_of_bounds_returns_none() {
        assert_eq!(UnsegmentableAt::from_word_and_char_index("", 0), None);
        assert_eq!(UnsegmentableAt::from_word_and_char_index("abc", 3), None);
        assert_eq!(UnsegmentableAt::from_sent_and_nfd_char_index("", 0), None);
        assert_eq!(UnsegmentableAt::from_sent_and_nfd_char_index("éx", 3), None);
    }
}
