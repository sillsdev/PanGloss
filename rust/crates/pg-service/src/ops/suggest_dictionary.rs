//! `suggest` for a pack-backed language: the pack's own candidates, never the grammar generator (serve-protocol.md, "Dictionary languages").

use pg_analyzer::DictionaryPack;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::suggest::{Suggestion, SuggestionKind};
use crate::cost_table::UNIT;

/// What the pack's search came to, before the group is made.
pub(super) struct Found {
    pub(super) suggestions: Vec<Suggestion>,
    /// Candidates within the edit cap, before `maxSuggestions` truncates the list.
    pub(super) candidates_tried: u64,
    /// `maxSuggestions` was reached with candidates left.
    pub(super) more_after_full: bool,
}

/// The word in lowercase NFD with its combining marks removed: what `edits` counts over.
fn base_letters(word: &str) -> Vec<char> {
    word.to_lowercase()
        .nfd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}

/// Optimal-string-alignment distance (restricted Damerau-Levenshtein: an adjacent transposition counts one, no letter is edited twice) between two letter strings.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}

/// A candidate's kind and edits: `case` or `diacritic` cost 0, anything else is an `edit` over base letters.
fn classify(word: &str, candidate: &str) -> (SuggestionKind, usize) {
    let (from, to) = (base_letters(word), base_letters(candidate));
    if from == to {
        let kind = if word.to_lowercase().nfd().eq(candidate.to_lowercase().nfd()) {
            SuggestionKind::Case
        } else {
            SuggestionKind::Diacritic
        };
        return (kind, 0);
    }
    (SuggestionKind::Edit, distance(&from, &to))
}

/// Word-break candidates (whitespace) after every single word, otherwise the pack's order (helix-editor/spellbook#21).
fn demote_word_breaks<T>(mut items: Vec<T>, text: impl Fn(&T) -> &str) -> Vec<T> {
    items.sort_by_key(|item| text(item).chars().any(char::is_whitespace));
    items
}

/// The pack's corrections for `word` (NFC), within `cap` edits, word breaks last, at most `max` of them, or `None` when the pack cannot take a word of that length.
pub(super) fn search(pack: &DictionaryPack, word: &str, cap: u64, max: usize) -> Option<Found> {
    let raw = pack.suggest_words(word, super::suggest::MAX_WORD_CHARS)?;
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<Suggestion> = Vec::new();
    for candidate in raw {
        let candidate: String = candidate.nfc().collect();
        if candidate == word || !seen.insert(candidate.clone()) {
            continue;
        }
        let (kind, edits) = classify(word, &candidate);
        if edits as u64 > cap {
            continue;
        }
        kept.push(Suggestion {
            word: candidate,
            kind,
            edits: edits.min(u8::MAX as usize) as u8,
            changes: Vec::new(),
            cost_units: match kind {
                SuggestionKind::Edit => u64::from(edits.min(u8::MAX as usize) as u8) * UNIT,
                _ => 0,
            },
        });
    }
    let tried = kept.len() as u64;
    let mut ranked = demote_word_breaks(kept, |s| s.word.as_str());
    let more_after_full = ranked.len() > max;
    ranked.truncate(max);
    Some(Found {
        suggestions: ranked,
        candidates_tried: tried,
        more_after_full,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_breaks_rank_after_every_single_word_and_the_rest_keep_their_order() {
        let ranked =
            demote_word_breaks(vec!["a aabora", "abora", "ab ora", "aborda", "bora"], |s| s);
        assert_eq!(ranked, ["abora", "aborda", "bora", "a aabora", "ab ora"]);
    }

    #[test]
    fn classify_names_case_diacritic_and_edit() {
        assert_eq!(classify("paris", "Paris"), (SuggestionKind::Case, 0));
        assert_eq!(
            classify("cafe", "caf\u{e9}"),
            (SuggestionKind::Diacritic, 0)
        );
        assert_eq!(
            classify("cafe", "Caf\u{e9}"),
            (SuggestionKind::Diacritic, 0)
        );
        assert_eq!(classify("teh", "the"), (SuggestionKind::Edit, 1));
        assert_eq!(classify("cat", "cart"), (SuggestionKind::Edit, 1));
        assert_eq!(classify("abc", "xyz"), (SuggestionKind::Edit, 3));
        // A word break is an inserted space.
        assert_eq!(classify("aabora", "a abora"), (SuggestionKind::Edit, 1));
    }
}
