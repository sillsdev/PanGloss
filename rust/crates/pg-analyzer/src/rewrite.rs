//! Reversible single-pass equivalence rewriting, canonical normalization, and locale-aware case folding.

use std::borrow::Cow;
use unicode_normalization::char::{canonical_combining_class, compose};

use serde::{Deserialize, Serialize};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::script::EncodingDefect;

/// Unicode normalization applied to tokens before equivalence rewriting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum UnicodeNormalizationPolicy {
    #[default]
    Nfc,
    None,
}

/// Case handling policy declared in `[normalization]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum PolicyCasePolicy {
    #[default]
    Preserve,
    CaseInsensitive,
    TitleCase,
}

/// One ordered equivalence rewrite rule in `[normalization].equivalences`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EquivalenceRule {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One applied equivalence replacement recorded for coordinate mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquivalenceReplacement {
    pub rule_id: String,
    pub orig_char_index: usize,
    pub orig_offset: usize,
    pub orig_char_len: usize,
    pub orig_byte_len: usize,
    pub new_char_index: usize,
    pub new_offset: usize,
    pub new_char_len: usize,
    pub new_byte_len: usize,
}

/// Result of a single left-to-right equivalence pass with reversible offset mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquivalenceRewrite {
    pub rewritten: String,
    pub replacements: Vec<EquivalenceReplacement>,
}

/// Returns `word` borrowed when already NFD, or allocated as NFD otherwise.
pub fn normalize_nfd(word: &str) -> Cow<'_, str> {
    if unicode_normalization::is_nfd(word) {
        Cow::Borrowed(word)
    } else {
        Cow::Owned(word.nfd().collect())
    }
}

/// Applies `rules` in a single left-to-right, non-recursive pass.
///
/// Rules are sorted by `from.len()` descending (UTF-8 bytes, tie-breaking by declaration order)
/// so longer patterns win and replacements never re-trigger on newly emitted characters.
pub fn apply_equivalences(text: &str, rules: &[EquivalenceRule]) -> EquivalenceRewrite {
    if rules.is_empty() || text.is_empty() {
        return EquivalenceRewrite {
            rewritten: text.to_string(),
            replacements: Vec::new(),
        };
    }

    let mut rewritten = String::with_capacity(text.len());
    let mut replacements = Vec::new();
    let mut orig_byte = 0usize;
    let mut orig_char = 0usize;
    let mut new_byte = 0usize;
    let mut new_char = 0usize;

    while orig_byte < text.len() {
        let rest = &text[orig_byte..];
        let mut best: Option<&EquivalenceRule> = None;
        for rule in rules {
            if rest.starts_with(rule.from.as_str())
                && best.is_none_or(|b| rule.from.len() > b.from.len())
            {
                best = Some(rule);
            }
        }
        if let Some(rule) = best {
            let orig_byte_len = rule.from.len();
            let orig_char_len = rule.from.chars().count();
            let new_byte_len = rule.to.len();
            let new_char_len = rule.to.chars().count();
            replacements.push(EquivalenceReplacement {
                rule_id: rule.id.clone(),
                orig_char_index: orig_char,
                orig_offset: orig_byte,
                orig_char_len,
                orig_byte_len,
                new_char_index: new_char,
                new_offset: new_byte,
                new_char_len,
                new_byte_len,
            });
            rewritten.push_str(&rule.to);
            orig_byte += orig_byte_len;
            orig_char += orig_char_len;
            new_byte += new_byte_len;
            new_char += new_char_len;
        } else if let Some(ch) = rest.chars().next() {
            rewritten.push(ch);
            orig_byte += ch.len_utf8();
            orig_char += 1;
            new_byte += ch.len_utf8();
            new_char += 1;
        }
    }

    EquivalenceRewrite {
        rewritten,
        replacements,
    }
}

fn is_nfc_cluster_boundary(c: char) -> bool {
    !is_combining_mark(c)
        && !('\u{1160}'..='\u{11FF}').contains(&c)
        && !('\u{16D67}'..='\u{16D6A}').contains(&c)
}

/// Normalizes `text` to NFC while recording a reversible scalar/byte replacement table.
#[inline(never)]
pub fn normalize_nfc_with_map(text: &str) -> EquivalenceRewrite {
    if text.is_empty() || unicode_normalization::is_nfc(text) {
        return EquivalenceRewrite {
            rewritten: text.to_string(),
            replacements: Vec::new(),
        };
    }

    let mut rewritten = String::with_capacity(text.len());
    let mut replacements = Vec::new();
    let mut orig_byte_start = 0usize;
    let mut orig_char_start = 0usize;
    let mut new_byte = 0usize;
    let mut new_char = 0usize;

    let mut iter = text.char_indices().peekable();
    while let Some(&(byte_pos, _)) = iter.peek() {
        let mut cluster_chars = 0usize;
        let mut cluster_end = byte_pos;
        while let Some(&(pos, ch)) = iter.peek() {
            if cluster_chars > 0 && is_nfc_cluster_boundary(ch) {
                break;
            }
            cluster_chars += 1;
            cluster_end = pos + ch.len_utf8();
            iter.next();
        }
        let orig_slice = &text[orig_byte_start..cluster_end];
        let norm_slice: String = orig_slice.nfc().collect();
        let norm_total_chars = norm_slice.chars().count();
        if norm_slice != orig_slice {
            let ob = orig_slice.as_bytes();
            let nb = norm_slice.as_bytes();
            let mut pbytes = 0usize;
            while pbytes < ob.len() && pbytes < nb.len() && ob[pbytes] == nb[pbytes] {
                pbytes += 1;
            }
            while pbytes > 0
                && (!orig_slice.is_char_boundary(pbytes) || !norm_slice.is_char_boundary(pbytes))
            {
                pbytes -= 1;
            }
            let mut sbytes = 0usize;
            while pbytes + sbytes < ob.len()
                && pbytes + sbytes < nb.len()
                && ob[ob.len() - 1 - sbytes] == nb[nb.len() - 1 - sbytes]
            {
                sbytes += 1;
            }
            while sbytes > 0
                && (!orig_slice.is_char_boundary(ob.len() - sbytes)
                    || !norm_slice.is_char_boundary(nb.len() - sbytes))
            {
                sbytes -= 1;
            }
            let prefix_chars = orig_slice[..pbytes].chars().count();
            let suffix_chars = orig_slice[ob.len() - sbytes..].chars().count();
            replacements.push(EquivalenceReplacement {
                rule_id: String::new(),
                orig_char_index: orig_char_start + prefix_chars,
                orig_offset: orig_byte_start + pbytes,
                orig_char_len: cluster_chars - prefix_chars - suffix_chars,
                orig_byte_len: ob.len() - pbytes - sbytes,
                new_char_index: new_char + prefix_chars,
                new_offset: new_byte + pbytes,
                new_char_len: norm_total_chars - prefix_chars - suffix_chars,
                new_byte_len: nb.len() - pbytes - sbytes,
            });
        }
        rewritten.push_str(&norm_slice);
        new_char += norm_total_chars;
        new_byte += norm_slice.len();
        orig_byte_start = cluster_end;
        orig_char_start += cluster_chars;
    }

    EquivalenceRewrite {
        rewritten,
        replacements,
    }
}

impl EquivalenceRewrite {
    /// Maps a `(char_index, offset)` coordinate in `rewritten` back to `(charIndex, offset)` in the original string.
    pub fn map_rewritten_to_original(&self, char_index: usize, offset: usize) -> (usize, usize) {
        let mapped_char = map_axis(
            char_index,
            self.replacements.iter().map(|r| {
                (
                    r.new_char_index,
                    r.new_char_len,
                    r.orig_char_index,
                    r.orig_char_len,
                )
            }),
        );
        let mapped_offset = map_axis(
            offset,
            self.replacements
                .iter()
                .map(|r| (r.new_offset, r.new_byte_len, r.orig_offset, r.orig_byte_len)),
        );
        (mapped_char, mapped_offset)
    }
}

/// Maps a `(char_index, offset)` coordinate in the NFC + equivalence rewritten string back to caller-sent coordinates.
#[inline(never)]
pub fn map_sent_to_raw(
    char_index: usize,
    offset: usize,
    nfc_rw: Option<&EquivalenceRewrite>,
    eq_rw: Option<&EquivalenceRewrite>,
) -> (usize, usize) {
    let (nc, nb) = eq_rw.map_or((char_index, offset), |rw| {
        rw.map_rewritten_to_original(char_index, offset)
    });
    nfc_rw.map_or((nc, nb), |rw| rw.map_rewritten_to_original(nc, nb))
}

/// Whether `sent_at` (a scalar index in the rewritten token) came from NFC decomposition of a raw [`EncodingDefect`].
pub fn nfc_decomposed_defect_at(
    sent_at: usize,
    raw_defects: &[EncodingDefect],
    nfc_rw: &EquivalenceRewrite,
    eq_rw: Option<&EquivalenceRewrite>,
) -> bool {
    if eq_rw.is_some_and(|rw| {
        rw.replacements
            .iter()
            .any(|r| sent_at >= r.new_char_index && sent_at < r.new_char_index + r.new_char_len)
    }) {
        return false;
    }
    let norm_at = eq_rw.map_or(sent_at, |rw| rw.map_rewritten_to_original(sent_at, 0).0);
    let in_nfc_change = nfc_rw
        .replacements
        .iter()
        .any(|r| norm_at >= r.new_char_index && norm_at < r.new_char_index + r.new_char_len);
    if !in_nfc_change {
        return false;
    }
    let orig_at = nfc_rw.map_rewritten_to_original(norm_at, 0).0;
    raw_defects.iter().any(|d| d.at == orig_at)
}

fn map_axis(pos: usize, spans: impl Iterator<Item = (usize, usize, usize, usize)>) -> usize {
    let mut orig_base = 0usize;
    let mut new_base = 0usize;
    for (new_start, new_len, orig_start, orig_len) in spans {
        if pos < new_start {
            break;
        }
        if new_len > 0 && pos < new_start + new_len {
            return orig_start;
        }
        orig_base = orig_start + orig_len;
        new_base = new_start + new_len;
    }
    orig_base + pos.saturating_sub(new_base)
}

/// Whether the locale's primary subtag is `tr` or `az`, which case the dotted and dotless I their own way.
pub fn is_turkic_locale(locale: Option<&str>) -> bool {
    let Some(loc) = locale else {
        return false;
    };
    let primary = loc.split(['-', '_']).next().unwrap_or(loc);
    primary.eq_ignore_ascii_case("tr") || primary.eq_ignore_ascii_case("az")
}

/// Lowercases `text` with targeted Turkic (`tr`, `az` primary subtag) dotted/dotless-I handling, the same letters whether `text` comes composed or decomposed.
pub fn lowercase_for_locale(text: &str, locale: Option<&str>) -> String {
    if !is_turkic_locale(locale) {
        return text.to_lowercase();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.nfd().next() != Some('I') {
            out.extend(ch.to_lowercase());
            continue;
        }
        let mut cluster = String::from(ch);
        cluster.extend(std::iter::from_fn(|| chars.next_if(|&c| is_attached(c))));
        let mut marks: Vec<char> = cluster.nfd().skip(1).collect();
        // The dot of `İ` is the writing's own; any other mark that makes one letter with `I` makes a dotted letter too.
        let dot = composing_mark(&marks, |m| m == '\u{307}');
        let dotted = dot.is_some() || composing_mark(&marks, |_| true).is_some();
        if let Some(at) = dot {
            marks.remove(at);
        }
        let letter = if dotted { 'i' } else { '\u{0131}' };
        let lowered = std::iter::once(letter).chain(marks.into_iter().flat_map(char::to_lowercase));
        if ch == 'I' {
            out.extend(lowered);
        } else {
            out.extend(lowered.nfc());
        }
    }
    out
}

/// Whether `c` is a mark that belongs to the letter before it.
fn is_attached(c: char) -> bool {
    canonical_combining_class(c) != 0
}

/// Where in `marks`, in canonical order, is the first that `wanted` takes and that composes with `I`, no mark before it blocking.
fn composing_mark(marks: &[char], wanted: impl Fn(char) -> bool) -> Option<usize> {
    (0..marks.len()).find(|&at| {
        let mark = marks[at];
        let class = canonical_combining_class(mark);
        wanted(mark)
            && compose('I', mark).is_some()
            && marks[..at]
                .iter()
                .all(|&before| canonical_combining_class(before) < class)
    })
}

/// Uppercases `text`; for `tr` and `az`, a bare `i` becomes `İ` and one under a mark that composes with `I` does not gain a dot.
pub fn uppercase_for_locale(text: &str, locale: Option<&str>) -> String {
    if !is_turkic_locale(locale) {
        return text.to_uppercase();
    }
    let mut dotted = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != 'i' {
            dotted.push(ch);
            continue;
        }
        let mut marks: Vec<char> =
            std::iter::from_fn(|| chars.next_if(|&c| is_attached(c))).collect();
        marks.sort_by_key(|&m| canonical_combining_class(m));
        let marked = composing_mark(&marks, |_| true).is_some();
        dotted.push(if marked { 'i' } else { '\u{0130}' });
        dotted.extend(marks);
    }
    dotted.to_uppercase()
}

/// `text` with its first letter, marks and all (except combining iota subscript U+0345, which would uppercase to capital iota), uppercased.
pub fn titlecase_for_locale(text: &str, locale: Option<&str>) -> String {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let after_first = first.len_utf8();
    let end = text[after_first..]
        .find(|c| !is_attached(c) || c == '\u{0345}')
        .map_or(text.len(), |at| after_first + at);
    // Decompose a leading char carrying U+0345 (e.g. U+1FB3) so to_uppercase keeps the combining iota subscript.
    let decomp: String = first.nfd().collect();
    if let Some(iota_at) = decomp.find('\u{0345}') {
        let mut head = String::with_capacity(iota_at + (end - after_first));
        head.push_str(&decomp[..iota_at]);
        head.push_str(&text[after_first..end]);
        let mut out = uppercase_for_locale(&head, locale);
        out.push_str(&decomp[iota_at..]);
        out.push_str(&text[end..]);
        return out;
    }
    uppercase_for_locale(&text[..end], locale) + &text[end..]
}

/// Whether `text` is title-cased: first letter is uppercase and no subsequent scalar is uppercase.
pub fn is_title_case(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    !chars.any(char::is_uppercase)
}

#[cfg(test)]
mod casing_tests {
    use super::{lowercase_for_locale, titlecase_for_locale, uppercase_for_locale};
    use unicode_normalization::UnicodeNormalization;

    fn nfd(s: &str) -> String {
        s.nfd().collect()
    }

    /// Every word of an I letter, or the two that lowercase to it, under one or two combining marks.
    fn words() -> impl Iterator<Item = String> {
        let marks: Vec<char> = ('\u{300}'..='\u{36f}').collect();
        let two = marks.clone();
        ['I', '\u{130}', '\u{131}', 'i']
            .into_iter()
            .flat_map(move |base| {
                let seconds = two.clone();
                marks.clone().into_iter().flat_map(move |first| {
                    let pairs = seconds
                        .clone()
                        .into_iter()
                        .map(move |second| format!("a{base}{first}{second}b"));
                    std::iter::once(format!("a{base}{first}b")).chain(pairs)
                })
            })
    }

    #[test]
    fn composed_and_decomposed_words_are_cased_alike() {
        for word in words() {
            let composed: String = word.nfc().collect();
            let decomposed = nfd(&word);
            for locale in [Some("tr"), None] {
                assert_eq!(
                    nfd(&lowercase_for_locale(&composed, locale)),
                    nfd(&lowercase_for_locale(&decomposed, locale)),
                    "lower {word:?} {locale:?}"
                );
                assert_eq!(
                    nfd(&uppercase_for_locale(&composed, locale)),
                    nfd(&uppercase_for_locale(&decomposed, locale)),
                    "upper {word:?} {locale:?}"
                );
            }
        }
    }

    #[test]
    fn a_marked_capital_i_is_a_dotted_letter_and_a_bare_one_is_not() {
        let lower = |s: &str| nfd(&lowercase_for_locale(s, Some("tr")));
        for (from, to) in [
            ("I", "\u{131}"),
            ("\u{130}", "i"),
            ("I\u{307}", "i"),
            ("I\u{323}\u{307}", "i\u{323}"),
            ("\u{130}\u{323}", "i\u{323}"),
            ("\u{ce}", "i\u{302}"),
            ("I\u{302}", "i\u{302}"),
            ("\u{cd}", "i\u{301}"),
            ("\u{cc}", "i\u{300}"),
            ("\u{cf}", "i\u{308}"),
            ("I\u{323}\u{302}", "i\u{323}\u{302}"),
            ("I\u{331}", "\u{131}\u{331}"),
        ] {
            assert_eq!(lower(from), nfd(to), "{from:?}");
        }
        let title = |s: &str| nfd(&titlecase_for_locale(s, Some("tr")));
        assert_eq!(title("i\u{302}man"), nfd("\u{ce}man"));
        assert_eq!(title("imko"), nfd("\u{130}mko"));
        assert_eq!(
            nfd(&uppercase_for_locale("resmi\u{302}", Some("tr"))),
            nfd("RESM\u{ce}")
        );
    }

    #[test]
    fn titlecase_keeps_combining_greek_iota_subscript() {
        assert_eq!(
            titlecase_for_locale("\u{03b1}\u{0345}", None),
            "\u{0391}\u{0345}"
        );
        assert_eq!(
            titlecase_for_locale("\u{03b1}\u{0301}\u{0345}", None),
            "\u{0391}\u{0301}\u{0345}"
        );
        assert_eq!(
            titlecase_for_locale("\u{03b1}\u{0345}\u{03b4}\u{03b7}\u{03c2}", None),
            "\u{0391}\u{0345}\u{03b4}\u{03b7}\u{03c2}"
        );
        // Precomposed lowercase Greek iota-subscript chars keep combining U+0345 instead of emitting U+0399.
        assert_eq!(titlecase_for_locale("\u{1fb3}", None), "\u{0391}\u{0345}");
        assert_eq!(
            titlecase_for_locale("\u{1f80}", None),
            "\u{0391}\u{0313}\u{0345}"
        );
        assert_eq!(
            titlecase_for_locale("\u{1fb3}\u{03b4}\u{03b7}\u{03c2}", None),
            "\u{0391}\u{0345}\u{03b4}\u{03b7}\u{03c2}"
        );
        let precomposed: Vec<char> = ('\u{1f80}'..='\u{1ff7}')
            .filter(|&c| c.nfd().any(|m| m == '\u{0345}') && c.is_lowercase())
            .collect();
        assert_eq!(precomposed.len(), 36, "{precomposed:?}");
        for ch in precomposed {
            let titled = titlecase_for_locale(&ch.to_string(), None);
            assert!(
                titled.contains('\u{0345}') && !titled.contains('\u{0399}'),
                "{ch:?} titled to {titled:?}"
            );
        }
    }
}
