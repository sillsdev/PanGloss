//! Shared single-letter edit rules: unit boundaries and replacement eligibility. Both `pg-service`'s
//! candidate search, `pg-cascade`'s ball screen, and `pg-keyboard`'s cost-table builder call these so
//! they cannot disagree on what counts as one letter or which unit may replace which.

use unicode_normalization::char::{canonical_combining_class, compose};

/// Whether a unit `to` may replace a unit `from` as one substitution. `same_unit` is true when they are the same unit. `same_letter` is true when they have the same bare letter (equal once combining marks are removed). A unit that carries its own mark (`to_carries_mark`: one the grammar's forms attest) may replace a letter of its own bare letter; any other unit must change the bare letter, because the diacritic tier already restores a listed mark.
pub fn may_replace(same_unit: bool, to_carries_mark: bool, same_letter: bool) -> bool {
    !same_unit && (to_carries_mark || !same_letter)
}

/// Whether `c` is a virama or pulli combining mark (Unicode Canonical Combining Class 9).
pub fn is_virama(c: char) -> bool {
    canonical_combining_class(c) == 9
}

/// Whether `c` is a combining mark for edit-unit cutting.
pub fn is_mark(c: char) -> bool {
    canonical_combining_class(c) != 0
        || matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

// Tracks running canonical composition so 3-piece decompositions stay one unit while virama marks (ccc=9) split.
fn step(composed: char, c: char) -> (bool, char) {
    let joined = (!matches!(c as u32, 0x1100..=0x11FF))
        .then(|| compose(composed, c))
        .flatten();
    if let Some(next) = joined {
        (true, next)
    } else if is_mark(c) && !is_virama(c) {
        (true, c)
    } else {
        (false, c)
    }
}

/// The edit units of an NFD string: a letter with the non-virama marks and decomposition pieces that continue it.
///
/// A non-virama combining mark continues a unit, and so does the next piece of a precomposed letter's canonical
/// decomposition (even when its combining class is 0, as in Tamil U+0B94 or Kannada U+0CCB whose NFD
/// has three pieces), because NFC writes the pieces as one letter. Virama/pulli marks (ccc=9) and Hangul jamo
/// stay their own edit units so edits match individual keystrokes.
pub fn units(nfd: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut composed = None;
    for (i, c) in nfd.char_indices() {
        if let Some(prev) = composed {
            let (cont, next) = step(prev, c);
            if !cont {
                out.push(&nfd[start..i]);
                start = i;
            }
            composed = Some(next);
        } else {
            composed = Some(c);
        }
    }
    if !nfd.is_empty() {
        out.push(&nfd[start..]);
    }
    out
}

/// Whether an NFD string is a single edit unit, using the exact same boundary rule as [`units`].
pub fn is_one_unit(nfd: &str) -> bool {
    let mut chars = nfd.chars();
    let Some(mut composed) = chars.next() else {
        return false;
    };
    chars.all(|c| {
        let (cont, next) = step(composed, c);
        composed = next;
        cont
    })
}

#[cfg(test)]
mod tests {
    use unicode_normalization::UnicodeNormalization;

    use super::*;

    #[test]
    fn units_and_is_one_unit_keep_three_piece_kannada_oo_as_one_unit() {
        let oo: String = "\u{ccb}".nfd().collect();
        assert_eq!(oo, "\u{cc6}\u{cc2}\u{cd5}");
        assert_eq!(units(&oo), [oo.as_str()]);
        assert!(is_one_unit(&oo));

        let word: String = "\u{c95}\u{ccb}".nfd().collect();
        assert_eq!(units(&word), ["\u{c95}", oo.as_str()]);
        assert!(!is_one_unit(&word));
    }

    #[test]
    fn virama_marks_are_separate_units_while_latin_marks_attach() {
        assert!(is_virama('\u{bcd}'));
        assert!(is_virama('\u{94d}'));
        assert!(!is_virama('\u{301}'));
        assert_eq!(units("\u{b95}\u{bcd}"), ["\u{b95}", "\u{bcd}"]);
        assert!(!is_one_unit("\u{b95}\u{bcd}"));
        assert!(is_one_unit("\u{bcd}"));
        assert_eq!(
            units("\u{b95}\u{bcd}\u{b95}\u{bbf}"),
            ["\u{b95}", "\u{bcd}", "\u{b95}", "\u{bbf}"]
        );
        assert_eq!(
            units("\u{915}\u{937}\u{94d}\u{924}\u{93e}"),
            ["\u{915}", "\u{937}", "\u{94d}", "\u{924}", "\u{93e}"]
        );
        assert_eq!(units("e\u{301}"), ["e\u{301}"]);
        assert!(is_one_unit("e\u{301}"));
        assert_eq!(units("e\u{323}\u{302}"), ["e\u{323}\u{302}"]);
        assert!(is_one_unit("e\u{323}\u{302}"));
    }

    #[test]
    fn units_and_is_one_unit_agree_on_edge_cases() {
        for sample in [
            "",
            "a",
            "ab",
            "e\u{301}",
            "e\u{323}\u{302}",
            "\u{b94}",
            "\u{bca}",
            "\u{9cb}",
            "\u{cca}",
            "\u{ccb}",
            "\u{b95}\u{bcd}",
            "\u{b95}\u{bcd}\u{b95}",
            "\u{1100}\u{1161}",
            "\u{cc6}\u{301}\u{cc2}",
        ] {
            let nfd: String = sample.nfd().collect();
            assert_eq!(
                is_one_unit(&nfd),
                units(&nfd).len() == 1,
                "disagreement on {sample:?}"
            );
        }
    }
}
