//! Shared word-boundary and text-policy splitting for `segment`, `check` text mode, and morpheme/document stats.

use pg_analyzer::non_word_rules::{match_non_word, NonWordRules};
use pg_analyzer::{
    is_word_forming, scan_runs, segment_words, Joining, Occurrence, SegmentationProfile,
};

use super::{EffectiveTextPolicy, SegmentationPolicy};

struct RelativeSpan {
    code_points: [usize; 2],
    utf8: [usize; 2],
    utf16: [usize; 2],
}

fn chunk_non_word_rules(rules: &NonWordRules) -> NonWordRules {
    NonWordRules {
        urls: rules.urls,
        emails: rules.emails,
        paths_and_dates: rules.paths_and_dates,
        ..NonWordRules::default()
    }
}

fn is_leading_chunk_trim(ch: char, seg: &SegmentationPolicy) -> bool {
    seg.has_strippable_edge_char(ch)
        || matches!(
            ch,
            '(' | '['
                | '{'
                | '<'
                | '"'
                | '\''
                | '`'
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '\u{00A1}'
                | '\u{00BF}'
                | '\u{00AB}'
                | '\u{00BB}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2018}'
                | '\u{2019}'
                | '\u{201A}'
                | '\u{201C}'
                | '\u{201D}'
                | '\u{201E}'
                | '\u{2026}'
                | '\u{2039}'
                | '\u{203A}'
        )
}

fn is_trailing_chunk_trim(ch: char, seg: &SegmentationPolicy) -> bool {
    seg.has_strippable_edge_char(ch)
        || matches!(
            ch,
            ')' | ']'
                | '}'
                | '>'
                | '"'
                | '\''
                | '`'
                | '.'
                | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '\u{00AB}'
                | '\u{00BB}'
                | '\u{2013}'
                | '\u{2014}'
                | '\u{2018}'
                | '\u{2019}'
                | '\u{201C}'
                | '\u{201D}'
                | '\u{2026}'
                | '\u{2039}'
                | '\u{203A}'
                | '\u{3002}'
                | '\u{FF01}'
                | '\u{FF0C}'
                | '\u{FF0E}'
                | '\u{FF1A}'
                | '\u{FF1B}'
                | '\u{FF1F}'
        )
}

fn trim_span(
    text: &str,
    trim_leading: impl Fn(char) -> bool,
    trim_trailing: impl Fn(char) -> bool,
) -> Option<RelativeSpan> {
    let mut start_cp = 0usize;
    let mut start_byte = 0usize;
    let mut start_u16 = 0usize;
    for (b, ch) in text.char_indices() {
        if !trim_leading(ch) {
            break;
        }
        start_cp += 1;
        start_byte = b + ch.len_utf8();
        start_u16 += ch.len_utf16();
    }
    if start_byte == text.len() {
        return None;
    }
    let rest = &text[start_byte..];
    let mut end_byte = rest.len();
    for (b, ch) in rest.char_indices().rev() {
        if !trim_trailing(ch) {
            break;
        }
        end_byte = b;
    }
    if end_byte == 0 {
        return None;
    }
    let kept = &rest[..end_byte];
    let kept_cp = kept.chars().count();
    let kept_u16 = kept.encode_utf16().count();
    Some(RelativeSpan {
        code_points: [start_cp, start_cp + kept_cp],
        utf8: [start_byte, start_byte + end_byte],
        utf16: [start_u16, start_u16 + kept_u16],
    })
}

fn segment_with_joiners(
    text: &str,
    profile: &SegmentationProfile,
    joining: Joining,
    policy: &SegmentationPolicy,
) -> Vec<Occurrence> {
    if policy.joiners.is_empty() {
        return segment_words(text, profile, joining);
    }
    let chars: Vec<char> = text.chars().collect();
    let base: Vec<bool> = chars.iter().map(|&c| is_word_forming(profile, c)).collect();
    let mut forming = base.clone();
    if joining != Joining::None {
        for i in 1..chars.len().saturating_sub(1) {
            if !forming[i] && base[i - 1] && base[i + 1] && policy.has_joiner(chars[i]) {
                forming[i] = true;
            }
        }
    }
    scan_runs(text, &forming, joining)
}

fn trim_occurrences(
    source: &str,
    words: Vec<Occurrence>,
    profile: &SegmentationProfile,
    seg: &SegmentationPolicy,
) -> Vec<Occurrence> {
    let mut out = Vec::with_capacity(words.len());
    for occ in words {
        let slice = &source[occ.utf8[0]..occ.utf8[1]];
        let Some(mut span) = trim_span(
            slice,
            |c| seg.has_strippable_edge_char(c),
            |c| seg.has_strippable_edge_char(c),
        ) else {
            continue;
        };
        // Trim any non-word-forming joiner/hyphen exposed by stripping an edge char (e.g. `'+a+b+'`).
        let stripped_leading = span.utf8[0] > 0;
        let stripped_trailing = span.utf8[1] < slice.len();
        if stripped_leading || stripped_trailing {
            let trimmed = &slice[span.utf8[0]..span.utf8[1]];
            let Some(inner) = trim_span(
                trimmed,
                |c| stripped_leading && !is_word_forming(profile, c),
                |c| stripped_trailing && !is_word_forming(profile, c),
            ) else {
                continue;
            };
            span = RelativeSpan {
                code_points: [
                    span.code_points[0] + inner.code_points[0],
                    span.code_points[0] + inner.code_points[1],
                ],
                utf8: [span.utf8[0] + inner.utf8[0], span.utf8[0] + inner.utf8[1]],
                utf16: [
                    span.utf16[0] + inner.utf16[0],
                    span.utf16[0] + inner.utf16[1],
                ],
            };
        }
        out.push(Occurrence {
            text: slice[span.utf8[0]..span.utf8[1]].to_owned(),
            code_points: [
                occ.code_points[0] + span.code_points[0],
                occ.code_points[0] + span.code_points[1],
            ],
            utf8: [occ.utf8[0] + span.utf8[0], occ.utf8[0] + span.utf8[1]],
            utf16: [occ.utf16[0] + span.utf16[0], occ.utf16[0] + span.utf16[1]],
        });
    }
    out
}

/// Splits `text` into word occurrences using `profile`, `joining`, and `policy`.
///
/// With no policy joiners, no strippable edge characters, and `urls`/`emails`/`paths_and_dates`
/// all disabled, this delegates directly to [`segment_words`].
pub(crate) fn segment_words_with_policy(
    text: &str,
    profile: &SegmentationProfile,
    joining: Joining,
    policy: &EffectiveTextPolicy,
) -> Vec<Occurrence> {
    let chunk_rules = chunk_non_word_rules(&policy.non_word_rules);
    let check_chunks = chunk_rules.any_enabled();
    let has_joiners = !policy.segmentation.joiners.is_empty();
    let has_strippable = !policy.segmentation.strippable_edge_chars.is_empty();

    if !check_chunks && !has_joiners && !has_strippable {
        return segment_words(text, profile, joining);
    }

    if !check_chunks {
        let words = segment_with_joiners(text, profile, joining, &policy.segmentation);
        return if has_strippable {
            trim_occurrences(text, words, profile, &policy.segmentation)
        } else {
            words
        };
    }

    let mut out = Vec::new();
    let mut char_pos = 0usize;
    let mut utf16_pos = 0usize;

    let mut chars = text.char_indices().peekable();
    while let Some(&(_, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            char_pos += 1;
            utf16_pos += ch.len_utf16();
            continue;
        }
        let chunk_byte_start = chars.peek().expect("peeked Some").0;
        let chunk_char_start = char_pos;
        let chunk_utf16_start = utf16_pos;
        let mut chunk_chars = 0usize;
        let mut chunk_utf16 = 0usize;
        let mut chunk_byte_end = chunk_byte_start;
        while let Some(&(cb, cch)) = chars.peek() {
            if cch.is_whitespace() {
                break;
            }
            chars.next();
            chunk_byte_end = cb + cch.len_utf8();
            chunk_chars += 1;
            chunk_utf16 += cch.len_utf16();
        }
        let chunk = &text[chunk_byte_start..chunk_byte_end];
        if let Some(span) = trim_span(
            chunk,
            |c| is_leading_chunk_trim(c, &policy.segmentation),
            |c| is_trailing_chunk_trim(c, &policy.segmentation),
        ) {
            let trimmed = &chunk[span.utf8[0]..span.utf8[1]];
            if match_non_word(trimmed, &chunk_rules).is_some() {
                out.push(Occurrence {
                    text: trimmed.to_owned(),
                    code_points: [
                        chunk_char_start + span.code_points[0],
                        chunk_char_start + span.code_points[1],
                    ],
                    utf8: [
                        chunk_byte_start + span.utf8[0],
                        chunk_byte_start + span.utf8[1],
                    ],
                    utf16: [
                        chunk_utf16_start + span.utf16[0],
                        chunk_utf16_start + span.utf16[1],
                    ],
                });
                char_pos = chunk_char_start + chunk_chars;
                utf16_pos = chunk_utf16_start + chunk_utf16;
                continue;
            }
        }
        let words = segment_with_joiners(chunk, profile, joining, &policy.segmentation);
        let words = if has_strippable {
            trim_occurrences(chunk, words, profile, &policy.segmentation)
        } else {
            words
        };
        for mut occ in words {
            occ.code_points[0] += chunk_char_start;
            occ.code_points[1] += chunk_char_start;
            occ.utf8[0] += chunk_byte_start;
            occ.utf8[1] += chunk_byte_start;
            occ.utf16[0] += chunk_utf16_start;
            occ.utf16[1] += chunk_utf16_start;
            out.push(occ);
        }
        char_pos = chunk_char_start + chunk_chars;
        utf16_pos = chunk_utf16_start + chunk_utf16;
    }
    out
}

#[cfg(test)]
#[path = "segment_tests.rs"]
mod tests;
