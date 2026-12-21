//! Regex-free classification of non-word tokens (punctuation, URLs, emails, identifiers, mixed scripts/digits/emoji).
//!
//! Used by both interactive checking and batch classification so both paths apply identical rule
//! semantics, priority order, and UTF-8/scalar evidence offsets.

use serde::{Deserialize, Serialize};
use unicode_normalization::char::is_combining_mark;

/// Maximum UTF-8 bytes stored in [`NonWordEvidence::matched`].
const MAX_EVIDENCE_BYTES: usize = 64;

/// Configuration toggles for [`match_non_word`].
///
/// [`Default`] enables no rules; the shipped Layer 1 text policy turns on `no_letter` (#1528), which runs before
/// grammar and dictionary evaluation. [`NonWordRules::built_in_defaults`] provides the starter non-word preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct NonWordRules {
    /// Matches tokens with zero Unicode letters (`is_alphabetic() && !is_combining_mark() && !is_numeric()`).
    ///
    /// Combining marks (general category Mn, Mc, Me, including Indic spacing vowel signs) and letter
    /// numerals (Nl) do not count as letters; the only residual non-letter characters matched as
    /// letters are Other_Alphabetic symbols such as U+24B6..U+24E9.
    pub no_letter: bool,
    pub urls: bool,
    pub emails: bool,
    pub mentions: bool,
    pub hashtags: bool,
    pub paths_and_dates: bool,
    pub all_caps: bool,
    pub camel_case: bool,
    pub snake_case: bool,
    pub digit_mixed: bool,
    pub emoji_mixed: bool,
    pub all_caps_min_len: usize,
}

impl Default for NonWordRules {
    fn default() -> Self {
        Self {
            no_letter: false,
            urls: false,
            emails: false,
            mentions: false,
            hashtags: false,
            paths_and_dates: false,
            all_caps: false,
            camel_case: false,
            snake_case: false,
            digit_mixed: false,
            emoji_mixed: false,
            all_caps_min_len: 2,
        }
    }
}

impl NonWordRules {
    /// Layer-1 text-policy base: only `no_letter` is on (#1528), so tokens such as `123` or `--` are never words.
    pub fn text_policy_default() -> Self {
        Self {
            no_letter: true,
            ..Self::default()
        }
    }

    /// Starter preset enabling `no_letter`, `urls`, `emails`, and `emoji_mixed`.
    pub fn built_in_defaults() -> Self {
        Self {
            no_letter: true,
            urls: true,
            emails: true,
            emoji_mixed: true,
            ..Self::default()
        }
    }

    /// Whether at least one rule is enabled.
    pub fn any_enabled(&self) -> bool {
        self.no_letter
            || self.urls
            || self.emails
            || self.mentions
            || self.hashtags
            || self.paths_and_dates
            || self.all_caps
            || self.camel_case
            || self.snake_case
            || self.digit_mixed
            || self.emoji_mixed
    }

    /// Validates rule parameters; refuses `all_caps_min_len == 0`.
    pub fn validate(&self) -> Result<(), String> {
        if self.all_caps_min_len == 0 {
            return Err("all_caps_min_len must be at least 1".to_string());
        }
        Ok(())
    }
}

/// Stable wire identifier for a matched non-word rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum NonWordRuleId {
    #[serde(rename = "policy.no-letter")]
    NoLetter,
    #[serde(rename = "policy.urls")]
    Urls,
    #[serde(rename = "policy.emails")]
    Emails,
    #[serde(rename = "policy.mentions")]
    Mentions,
    #[serde(rename = "policy.hashtags")]
    Hashtags,
    #[serde(rename = "policy.paths-and-dates")]
    PathsAndDates,
    #[serde(rename = "policy.all-caps")]
    AllCaps,
    #[serde(rename = "policy.camel-case")]
    CamelCase,
    #[serde(rename = "policy.snake-case")]
    SnakeCase,
    #[serde(rename = "policy.digit-mixed")]
    DigitMixed,
    #[serde(rename = "policy.emoji-mixed")]
    EmojiMixed,
}

impl NonWordRuleId {
    /// Wire identifier string for this rule.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::NoLetter => "policy.no-letter",
            Self::Urls => "policy.urls",
            Self::Emails => "policy.emails",
            Self::Mentions => "policy.mentions",
            Self::Hashtags => "policy.hashtags",
            Self::PathsAndDates => "policy.paths-and-dates",
            Self::AllCaps => "policy.all-caps",
            Self::CamelCase => "policy.camel-case",
            Self::SnakeCase => "policy.snake-case",
            Self::DigitMixed => "policy.digit-mixed",
            Self::EmojiMixed => "policy.emoji-mixed",
        }
    }
}

/// Span inside the checked token that triggered a rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NonWordEvidence {
    /// Unicode scalar index from 0 within the token.
    pub char_index: usize,
    /// UTF-8 byte offset from 0 within the token.
    pub offset: usize,
    /// Triggering token, character, or substring, bounded to at most 64 UTF-8 bytes.
    pub matched: String,
}

/// Result returned when a token matches an enabled non-word rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct NonWordMatch {
    pub rule_id: NonWordRuleId,
    pub evidence: NonWordEvidence,
}

/// Returns the first enabled rule matched by `token`, in deterministic priority order.
///
/// Empty tokens and inputs when `!rules.any_enabled()` return `None`.
pub fn match_non_word(token: &str, rules: &NonWordRules) -> Option<NonWordMatch> {
    if token.is_empty() || !rules.any_enabled() {
        return None;
    }
    if rules.urls && matches_url(token) {
        return Some(whole_token_match(NonWordRuleId::Urls, token));
    }
    if rules.emails && matches_email(token) {
        return Some(whole_token_match(NonWordRuleId::Emails, token));
    }
    if rules.mentions && matches_mention(token) {
        return Some(whole_token_match(NonWordRuleId::Mentions, token));
    }
    if rules.hashtags && matches_hashtag(token) {
        return Some(whole_token_match(NonWordRuleId::Hashtags, token));
    }
    if rules.paths_and_dates && matches_path_or_date(token) {
        return Some(whole_token_match(NonWordRuleId::PathsAndDates, token));
    }
    if rules.no_letter && !token.chars().any(is_unicode_letter) {
        return Some(whole_token_match(NonWordRuleId::NoLetter, token));
    }
    if rules.emoji_mixed {
        if let Some((char_index, offset, ch)) = find_emoji_mixed(token) {
            return Some(NonWordMatch {
                rule_id: NonWordRuleId::EmojiMixed,
                evidence: NonWordEvidence {
                    char_index,
                    offset,
                    matched: ch.to_string(),
                },
            });
        }
    }
    if rules.digit_mixed {
        if let Some((char_index, offset, ch)) = find_digit_mixed(token) {
            return Some(NonWordMatch {
                rule_id: NonWordRuleId::DigitMixed,
                evidence: NonWordEvidence {
                    char_index,
                    offset,
                    matched: ch.to_string(),
                },
            });
        }
    }
    if rules.snake_case {
        if let Some((char_index, offset)) = find_snake_case(token) {
            return Some(NonWordMatch {
                rule_id: NonWordRuleId::SnakeCase,
                evidence: NonWordEvidence {
                    char_index,
                    offset,
                    matched: "_".to_string(),
                },
            });
        }
    }
    if rules.camel_case {
        if let Some((char_index, offset, span)) = find_camel_case(token) {
            return Some(NonWordMatch {
                rule_id: NonWordRuleId::CamelCase,
                evidence: NonWordEvidence {
                    char_index,
                    offset,
                    matched: bounded_slice(span),
                },
            });
        }
    }
    if rules.all_caps && matches_all_caps(token, rules.all_caps_min_len) {
        return Some(whole_token_match(NonWordRuleId::AllCaps, token));
    }
    None
}

#[inline(never)]
fn whole_token_match(rule_id: NonWordRuleId, token: &str) -> NonWordMatch {
    NonWordMatch {
        rule_id,
        evidence: NonWordEvidence {
            char_index: 0,
            offset: 0,
            matched: bounded_slice(token),
        },
    }
}

fn bounded_slice(s: &str) -> String {
    if s.len() <= MAX_EVIDENCE_BYTES {
        return s.to_string();
    }
    let mut end = MAX_EVIDENCE_BYTES;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// Approximates Unicode `\p{L}`; see `NonWordRules::no_letter` for the exact boundary.
fn is_unicode_letter(c: char) -> bool {
    c.is_alphabetic() && !is_combining_mark(c) && !c.is_numeric()
}

fn is_emoji_symbol(c: char) -> bool {
    matches!(
        c as u32,
        0x1F300..=0x1FAFF | 0x2600..=0x27BF | 0x2300..=0x23FF | 0x1F1E6..=0x1F1FF
    )
}

fn starts_with_ascii_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn is_ascii_host_label(label: &str) -> bool {
    !label.is_empty()
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn matches_url(token: &str) -> bool {
    if token.chars().any(char::is_whitespace) {
        return false;
    }
    for scheme in ["https://", "http://", "ftp://", "mailto:"] {
        if starts_with_ascii_ci(token, scheme) {
            return token.len() > scheme.len();
        }
    }
    if starts_with_ascii_ci(token, "www.") {
        let rest = &token[4..];
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        let mut labels = host.split('.');
        let first = labels.next();
        let second = labels.next();
        return first.is_some_and(is_ascii_host_label)
            && second.is_some_and(is_ascii_host_label)
            && labels.all(is_ascii_host_label);
    }
    false
}

fn matches_email(token: &str) -> bool {
    let Some((local, domain)) = token.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') {
        return false;
    }
    let valid_local = local
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-'));
    if !valid_local {
        return false;
    }
    let mut label_count = 0usize;
    let mut last_label = "";
    for label in domain.split('.') {
        if !is_ascii_host_label(label) {
            return false;
        }
        label_count += 1;
        last_label = label;
    }
    let valid_tld = (last_label.len() >= 2 && last_label.bytes().all(|b| b.is_ascii_alphabetic()))
        || (starts_with_ascii_ci(last_label, "xn--")
            && last_label.len() > 4
            && !last_label.ends_with('-')
            && last_label[4..].bytes().any(|b| b.is_ascii_alphanumeric()));
    label_count >= 2 && valid_tld
}

fn matches_mention(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('@') else {
        return false;
    };
    !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && rest.bytes().any(|b| b.is_ascii_alphanumeric())
}

fn matches_hashtag(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('#') else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| is_unicode_letter(c) || is_combining_mark(c) || c.is_numeric() || c == '_')
        && rest.chars().any(is_unicode_letter)
}

fn matches_path_or_date(token: &str) -> bool {
    if token.chars().any(char::is_whitespace) {
        return false;
    }
    if is_valid_date_or_time(token) {
        return true;
    }
    for prefix in ["../", "./", "~/", "/"] {
        if let Some(rest) = token.strip_prefix(prefix) {
            return rest.chars().any(|c| c != '/' && c != '\\');
        }
    }
    let bytes = token.as_bytes();
    if bytes.len() >= 4
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return token[3..].chars().any(|c| c != '/' && c != '\\');
    }
    let mut slashes = 0usize;
    let mut parts = 0usize;
    let mut in_part = false;
    for &b in bytes {
        if b == b'/' {
            slashes += 1;
            in_part = false;
        } else if !in_part {
            in_part = true;
            parts += 1;
        }
    }
    slashes >= 2 && parts >= 2
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    bytes.iter().try_fold(0u32, |acc, &b| {
        if !b.is_ascii_digit() {
            return None;
        }
        acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))
    })
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap =
                (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
            if leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn valid_ymd(year: u32, month: u32, day: u32) -> bool {
    (1..=12).contains(&month) && (1..=days_in_month(year, month)).contains(&day)
}

fn is_valid_date_or_time(token: &str) -> bool {
    let b = token.as_bytes();
    if b.len() == 10 {
        if (b[4] == b'-' && b[7] == b'-') || (b[4] == b'/' && b[7] == b'/') {
            if let (Some(y), Some(m), Some(d)) = (
                parse_ascii_digits(&b[0..4]),
                parse_ascii_digits(&b[5..7]),
                parse_ascii_digits(&b[8..10]),
            ) {
                return valid_ymd(y, m, d);
            }
        }
        if b[2] == b'.' && b[5] == b'.' {
            if let (Some(d), Some(m), Some(y)) = (
                parse_ascii_digits(&b[0..2]),
                parse_ascii_digits(&b[3..5]),
                parse_ascii_digits(&b[6..10]),
            ) {
                return valid_ymd(y, m, d);
            }
        }
    }
    if b.len() == 8 && b[2] == b':' && b[5] == b':' {
        if let (Some(hh), Some(mm), Some(ss)) = (
            parse_ascii_digits(&b[0..2]),
            parse_ascii_digits(&b[3..5]),
            parse_ascii_digits(&b[6..8]),
        ) {
            return hh <= 23 && mm <= 59 && ss <= 59;
        }
    }
    false
}

fn find_letter_plus(token: &str, pred: fn(char) -> bool) -> Option<(usize, usize, char)> {
    let mut has_letter = false;
    let mut first_hit: Option<(usize, usize, char)> = None;
    for (char_index, (offset, ch)) in token.char_indices().enumerate() {
        if is_unicode_letter(ch) {
            has_letter = true;
        } else if first_hit.is_none() && pred(ch) {
            first_hit = Some((char_index, offset, ch));
        }
        if has_letter {
            if let Some(hit) = first_hit {
                return Some(hit);
            }
        }
    }
    None
}

fn find_emoji_mixed(token: &str) -> Option<(usize, usize, char)> {
    find_letter_plus(token, is_emoji_symbol)
}

fn find_digit_mixed(token: &str) -> Option<(usize, usize, char)> {
    find_letter_plus(token, char::is_numeric)
}

fn find_snake_case(token: &str) -> Option<(usize, usize)> {
    if !token.contains('_') {
        return None;
    }
    let mut prev_base: Option<char> = None;
    let mut iter = token.char_indices().enumerate().peekable();
    while let Some((char_index, (offset, ch))) = iter.next() {
        if ch == '_' {
            let left_ok = prev_base.is_some_and(|c| is_unicode_letter(c) || c.is_numeric());
            let right_ok = iter
                .peek()
                .is_some_and(|&(_, (_, next))| is_unicode_letter(next) || next.is_numeric());
            if left_ok && right_ok {
                return Some((char_index, offset));
            }
            prev_base = None;
        } else if !is_combining_mark(ch) {
            prev_base = Some(ch);
        }
    }
    None
}

fn find_camel_case(token: &str) -> Option<(usize, usize, &str)> {
    let mut prev_lower: Option<(usize, usize)> = None;
    for (char_index, (offset, ch)) in token.char_indices().enumerate() {
        if is_combining_mark(ch) {
            continue;
        }
        if ch.is_uppercase() {
            if let Some((start_char, start_byte)) = prev_lower {
                let end_byte = offset + ch.len_utf8();
                return Some((start_char, start_byte, &token[start_byte..end_byte]));
            }
            prev_lower = None;
        } else if ch.is_lowercase() {
            prev_lower = Some((char_index, offset));
        } else {
            prev_lower = None;
        }
    }
    None
}

fn matches_all_caps(token: &str, min_len: usize) -> bool {
    let mut upper_count = 0usize;
    for ch in token.chars() {
        if ch.is_lowercase() {
            return false;
        }
        if ch.is_uppercase() {
            upper_count += 1;
        }
    }
    upper_count >= min_len.max(1)
}

#[cfg(test)]
#[path = "non_word_rules_tests.rs"]
mod tests;
