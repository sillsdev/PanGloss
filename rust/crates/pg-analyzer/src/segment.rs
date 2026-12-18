//! The one word-forming decision, and the joiner rule a host applies on top of it.

use crate::{unicode, Occurrence, SegmentationProfile};

/// The characters that stay inside a word between two word-forming ones (Motif ADR 0026); hyphens end a word.
pub const JOINERS: [char; 4] = ['\u{27}', '\u{2019}', '\u{200d}', '\u{200c}'];

/// The hyphens `segment` can join with `hyphens: "join"`: hyphen-minus, hyphen and non-breaking hyphen. En and em dashes never join.
pub const HYPHENS: [char; 3] = ['\u{2d}', '\u{2010}', '\u{2011}'];

/// Which characters, other than word-forming ones, may stay inside a word when word-forming characters are on both sides.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Joining {
    /// None: only profile-listed characters join (FieldWorks parity, ADR 0011).
    #[default]
    None,
    /// The [`JOINERS`] (Motif ADR 0026).
    Joiners,
    /// The [`JOINERS`] and the [`HYPHENS`].
    JoinersAndHyphens,
}

/// Whether `ch` forms words: listed by the profile or a Unicode letter, mark or number; never U+200B.
pub fn is_word_forming(profile: &SegmentationProfile, ch: char) -> bool {
    ch != '\u{200b}' && (profile.word_forming.contains(&ch) || unicode::word_category(ch))
}

/// Whether `ch` is a joiner, whatever the profile; a profile-listed one is a letter and never reaches the joiner rule.
pub fn joins_words(ch: char) -> bool {
    JOINERS.contains(&ch)
}

/// Maximal word-forming runs of `text`, a joiner kept between two word-forming characters; nothing is normalized.
pub fn segment_words(
    text: &str,
    profile: &SegmentationProfile,
    joining: Joining,
) -> Vec<Occurrence> {
    let forming: Vec<bool> = text
        .chars()
        .map(|ch| is_word_forming(profile, ch))
        .collect();
    scan_runs(text, &forming, joining)
}

/// The one run scanner: `forming[i]` says whether the i-th character forms words; with `joining`, a joiner (or hyphen) directly between two forming characters stays in the run.
pub fn scan_runs(text: &str, forming: &[bool], joining: Joining) -> Vec<Occurrence> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    debug_assert_eq!(chars.len(), forming.len());
    let in_word = |i: usize| {
        forming[i]
            || (match joining {
                Joining::None => false,
                Joining::Joiners => joins_words(chars[i].1),
                Joining::JoinersAndHyphens => {
                    joins_words(chars[i].1) || HYPHENS.contains(&chars[i].1)
                }
            } && i > 0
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
        segment_words(text, p, Joining::Joiners)
            .into_iter()
            .map(|o| o.text)
            .collect()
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
    fn hyphens_join_between_word_forming_characters_only_when_asked() {
        let p = profile("");
        let join = |t: &str| -> Vec<String> {
            segment_words(t, &p, Joining::JoinersAndHyphens)
                .into_iter()
                .map(|o| o.text)
                .collect()
        };
        assert_eq!(join("rata-rata a-b-c 7-8"), ["rata-rata", "a-b-c", "7-8"]);
        assert_eq!(join("a\u{2010}b a\u{2011}b"), ["a\u{2010}b", "a\u{2011}b"]);
        assert_eq!(join("a--b -a b- - a-"), ["a", "b", "a", "b", "a"]);
        assert_eq!(join("a\u{2013}b a\u{2014}b"), ["a", "b", "a", "b"]);
        assert_eq!(join("a-\nb a-'b"), ["a", "b", "a", "b"]);
        assert_eq!(join("don't-do"), ["don't-do"]);
    }

    #[test]
    fn hyphen_join_keeps_utf16_offsets_with_astral_letters() {
        let found = segment_words(
            "\u{1d49c}-\u{1d49c} x",
            &profile(""),
            Joining::JoinersAndHyphens,
        );
        assert_eq!(found[0].utf16, [0, 5]);
        assert_eq!(found[1].utf16, [6, 7]);
    }

    #[test]
    fn a_profile_apostrophe_is_a_letter_everywhere() {
        let p = profile("'");
        assert_eq!(words("'tis dogs'", &p), ["'tis", "dogs'"]);
    }

    #[test]
    fn combining_marks_and_non_bmp_letters_stay_in_the_word_with_utf16_offsets() {
        let p = profile("");
        let found = segment_words("e\u{301}\u{1d49c}x \u{1f600}y", &p, Joining::Joiners);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].utf16, [0, 5]);
        assert_eq!(found[1].utf16, [8, 9]);
        assert_eq!(found[1].text, "y");
    }

    #[test]
    fn without_joiners_an_apostrophe_ends_the_run() {
        let found = scan_runs("don't", &[true, true, true, false, true], Joining::None);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn zero_width_space_never_forms_words() {
        assert_eq!(words("a\u{200b}b", &profile("\u{200b}")), ["a", "b"]);
    }
}
