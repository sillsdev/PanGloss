//! The one word-forming decision, and the joiner rule a host applies on top of it.

use crate::{unicode, Occurrence, SegmentationProfile};

/// The characters that stay inside a word between two word-forming ones (Motif ADR 0026); hyphens end a word.
pub const JOINERS: [char; 4] = ['\u{27}', '\u{2019}', '\u{200d}', '\u{200c}'];

/// Whether `ch` forms words: listed by the profile or a Unicode letter, mark or number; never U+200B.
pub fn is_word_forming(profile: &SegmentationProfile, ch: char) -> bool {
    ch != '\u{200b}' && (profile.word_forming.contains(&ch) || unicode::word_category(ch))
}

/// Whether `ch` is a joiner, whatever the profile; a profile-listed one is a letter and never reaches the joiner rule.
pub fn joins_words(ch: char) -> bool {
    JOINERS.contains(&ch)
}

/// Maximal word-forming runs of `text`, a joiner kept between two word-forming characters; nothing is normalized.
pub fn segment_words(text: &str, profile: &SegmentationProfile) -> Vec<Occurrence> {
    let forming: Vec<bool> = text
        .chars()
        .map(|ch| is_word_forming(profile, ch))
        .collect();
    scan_runs(text, &forming, true)
}

/// The one run scanner: `forming[i]` says whether the i-th character forms words; with `joiners`, a joiner directly between two forming characters stays in the run.
pub fn scan_runs(text: &str, forming: &[bool], joiners: bool) -> Vec<Occurrence> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    debug_assert_eq!(chars.len(), forming.len());
    let in_word = |i: usize| {
        forming[i]
            || (joiners
                && joins_words(chars[i].1)
                && i > 0
                && forming[i - 1]
                && forming.get(i + 1).copied().unwrap_or(false))
    };
    let mut out = Vec::new();
    let mut utf16 = 0;
    let mut open: Option<(usize, usize, usize)> = None;
    for i in 0..=chars.len() {
        let byte = chars.get(i).map_or(text.len(), |&(b, _)| b);
        let inside = i < chars.len() && in_word(i);
        if inside && open.is_none() {
            open = Some((i, byte, utf16));
        }
        if !inside {
            if let Some((c, b, u)) = open.take() {
                out.push(Occurrence {
                    text: text[b..byte].to_owned(),
                    code_points: [c, i],
                    utf8: [b, byte],
                    utf16: [u, utf16],
                });
            }
        }
        if let Some(&(_, ch)) = chars.get(i) {
            utf16 += ch.len_utf16();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(extra: &str) -> SegmentationProfile {
        SegmentationProfile::from_word_forming("test", extra.chars())
    }

    fn words(text: &str, p: &SegmentationProfile) -> Vec<String> {
        segment_words(text, p).into_iter().map(|o| o.text).collect()
    }

    #[test]
    fn apostrophes_join_only_between_word_forming_characters() {
        let p = profile("");
        assert_eq!(
            words("don't 'tis dogs' a\u{2019}b", &p),
            ["don't", "tis", "dogs", "a\u{2019}b"]
        );
        assert_eq!(words("a''b a\u{200d}\u{200c}b", &p), ["a", "b", "a", "b"]);
    }

    #[test]
    fn hyphens_end_words_unless_the_profile_lists_them() {
        assert_eq!(words("well-known", &profile("")), ["well", "known"]);
        assert_eq!(words("well-known", &profile("-")), ["well-known"]);
    }

    #[test]
    fn a_profile_apostrophe_is_a_letter_everywhere() {
        let p = profile("'");
        assert_eq!(words("'tis dogs'", &p), ["'tis", "dogs'"]);
    }

    #[test]
    fn combining_marks_and_non_bmp_letters_stay_in_the_word_with_utf16_offsets() {
        let p = profile("");
        let found = segment_words("e\u{301}\u{1d49c}x \u{1f600}y", &p);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].utf16, [0, 5]);
        assert_eq!(found[1].utf16, [8, 9]);
        assert_eq!(found[1].text, "y");
    }

    #[test]
    fn without_joiners_an_apostrophe_ends_the_run() {
        let found = scan_runs("don't", &[true, true, true, false, true], false);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn zero_width_space_never_forms_words() {
        assert_eq!(words("a\u{200b}b", &profile("\u{200b}")), ["a", "b"]);
    }
}
