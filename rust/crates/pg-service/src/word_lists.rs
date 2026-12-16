//! A person's word lists as a source document: the words they accepted as correct and the words they asked not to be flagged, per language. Format and rules: `docs/formats/word-lists.md`. Nothing here asks a session; the document is a pure value that a later op loads.

use std::collections::BTreeSet;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::envelope::{ErrorBody, ErrorCode};

/// The `format` of a word-lists document; a reader accepts no other value.
pub const WORD_LISTS_FORMAT: &str = "pangloss-word-lists/v2";

/// A `pangloss-word-lists/v2` document: one language's accepted and ignored words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordListsDocument {
    pub format: String,
    /// The language tag the lists bind to, compared whole and ASCII case-insensitively like a dictionary pack's.
    pub language: String,
    /// Words the person accepted as correct, NFD, sorted, no duplicates.
    pub accepted: Vec<String>,
    /// Words the person asked not to be flagged, NFD, sorted, no duplicates.
    pub ignored: Vec<String>,
}

/// The members of a document as written, before normalization; a missing one is refused by name in [`WordListsDocument::from_text`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: Option<String>,
    language: Option<String>,
    accepted: Option<Vec<String>>,
    ignored: Option<Vec<String>>,
}

fn refuse(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

fn nfd(form: &str) -> String {
    form.nfd().collect()
}

/// Reads the one list `name`: every entry is a single word (not empty, no whitespace), normalized to NFD, sorted and deduplicated.
fn normalize_list(
    language: &str,
    name: &str,
    forms: &[String],
) -> Result<BTreeSet<String>, ErrorBody> {
    let mut out = BTreeSet::new();
    for form in forms {
        if form.is_empty() || form.chars().any(char::is_whitespace) {
            return Err(refuse(format!(
                "word lists for {language:?}: {form:?} in {name:?} is not a single word (an entry is not empty and holds no whitespace)"
            ))
            .with_field("language", language));
        }
        out.insert(nfd(form));
    }
    Ok(out)
}

impl WordListsDocument {
    /// The canonical document for these lists, in any normalization or order. A word in both lists, an empty entry or one holding whitespace is refused, naming it.
    pub fn from_lists<'a>(
        language: &str,
        accepted: impl IntoIterator<Item = &'a str>,
        ignored: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, ErrorBody> {
        Self::from_raw(
            language.to_string(),
            accepted.into_iter().map(str::to_string).collect(),
            ignored.into_iter().map(str::to_string).collect(),
        )
    }

    /// The one reader of document text: TOML, with comments allowed. Every host path (a file, an inline document, an import) comes through here. Strict: an unknown key or format, a missing member, an empty `language`, a bad entry or a word in both lists is a `bad_request` naming it.
    pub fn from_text(text: &str) -> Result<Self, ErrorBody> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let raw: Raw =
            basic_toml::from_str(text).map_err(|e| refuse(format!("word lists: {e}")))?;
        match raw.format.as_deref() {
            Some(WORD_LISTS_FORMAT) => {}
            Some(other) => {
                return Err(refuse(format!(
                    "word lists: format {other:?} is not the supported {WORD_LISTS_FORMAT:?}"
                )))
            }
            None => {
                return Err(refuse(format!(
                    "word lists: \"format\" is missing; expected {WORD_LISTS_FORMAT:?}"
                )))
            }
        }
        let missing = |name: &str| refuse(format!("word lists: missing key \"{name}\""));
        Self::from_raw(
            raw.language.ok_or_else(|| missing("language"))?,
            raw.accepted.ok_or_else(|| missing("accepted"))?,
            raw.ignored.ok_or_else(|| missing("ignored"))?,
        )
    }

    fn from_raw(
        language: String,
        accepted: Vec<String>,
        ignored: Vec<String>,
    ) -> Result<Self, ErrorBody> {
        let mut document = Self {
            format: WORD_LISTS_FORMAT.to_string(),
            language,
            accepted,
            ignored,
        };
        if document.language.trim().is_empty() {
            return Err(refuse("word lists: \"language\" is empty").with_field("language", ""));
        }
        if document.language != document.language.trim() {
            return Err(refuse(format!(
                "word lists: \"language\" {:?} has leading or trailing white space",
                document.language
            ))
            .with_field("language", document.language.as_str()));
        }
        let language = document.language.clone();
        let accepted = normalize_list(&language, "accepted", &document.accepted)?;
        let ignored = normalize_list(&language, "ignored", &document.ignored)?;
        if let Some(both) = accepted.intersection(&ignored).next() {
            return Err(refuse(format!(
                "word lists for {language:?}: the word {both:?} is in both \"accepted\" and \"ignored\""
            ))
            .with_field("language", language));
        }
        document.accepted = accepted.into_iter().collect();
        document.ignored = ignored.into_iter().collect();
        Ok(document)
    }

    /// The canonical bytes: the canonical file text of the normalized document ([`Self::to_file_text`], no comments). [`Self::sha256`] hashes them, so one document has one identity whatever its comments, order or layout.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        self.to_file_text().into_bytes()
    }

    /// SHA-256 hex of [`Self::canonical_bytes`]: the part of a cache key that changes when the lists do.
    pub fn sha256(&self) -> String {
        Sha256::digest(self.canonical_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The canonical TOML: `format`, `language`, then each non-empty list as an array with one word per line, a trailing comma and a newline at the end; an empty list is `[]`. A pure function of the document, so a diff shows only the words that changed.
    pub fn to_file_text(&self) -> String {
        let mut text = format!(
            "format = {}\nlanguage = {}\n",
            toml_string(&self.format),
            toml_string(&self.language)
        );
        for (name, words) in [("accepted", &self.accepted), ("ignored", &self.ignored)] {
            if words.is_empty() {
                text.push_str(&format!("{name} = []\n"));
                continue;
            }
            text.push_str(&format!("{name} = [\n"));
            for word in words {
                text.push_str(&format!("  {},\n", toml_string(word)));
            }
            text.push_str("]\n");
        }
        text
    }
}

/// A TOML basic string: quote, backslash and control characters escaped, everything else literal.
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[path = "word_lists_tests.rs"]
mod tests;
