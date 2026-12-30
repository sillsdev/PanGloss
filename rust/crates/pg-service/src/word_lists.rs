//! A person's word lists as a source document: the words they accepted as correct and the words they asked not to be flagged, per language. Format and rules: `docs/formats/word-lists.md`. Nothing here asks a session; the document is a pure value that a later op loads.

use std::collections::{BTreeMap, BTreeSet};

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::envelope::{ErrorBody, ErrorCode};

/// The `format` of a word-lists document; a reader accepts no other value.
pub const WORD_LISTS_FORMAT: &str = "pangloss-word-lists/v2";

/// A `pangloss-word-lists/v2` document: one language's accepted, ignored, no-suggest words and correction overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordListsDocument {
    pub format: String,
    /// The language tag the lists bind to, compared whole and ASCII case-insensitively like a dictionary pack's.
    pub language: String,
    /// Words the person accepted as correct, NFD, sorted, no duplicates.
    pub accepted: Vec<String>,
    /// Words the person asked not to be flagged, NFD, sorted, no duplicates.
    pub ignored: Vec<String>,
    /// Words accepted by `check` but excluded from `suggest`, NFD, sorted, no duplicates.
    pub accept_without_suggest: Vec<String>,
    /// Optional `misspelled -> intended` Tier-0 correction overrides, NFD keys and values, sorted by key.
    pub overrides: BTreeMap<String, String>,
}

fn refuse(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

pub(crate) fn nfd(form: &str) -> String {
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

fn normalize_overrides(
    language: &str,
    pairs: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, ErrorBody> {
    let mut out = BTreeMap::new();
    for (misspelled, intended) in pairs {
        if misspelled.is_empty() || misspelled.chars().any(char::is_whitespace) {
            return Err(refuse(format!(
                "word lists for {language:?}: key {misspelled:?} in \"overrides\" is not a single word (an entry is not empty and holds no whitespace)"
            ))
            .with_field("language", language));
        }
        if intended.is_empty() || intended.chars().any(char::is_whitespace) {
            return Err(refuse(format!(
                "word lists for {language:?}: value {intended:?} for {misspelled:?} in \"overrides\" is not a single word (an entry is not empty and holds no whitespace)"
            ))
            .with_field("language", language));
        }
        let key = nfd(&misspelled);
        let value = nfd(&intended);
        if let Some(prev) = out.insert(key.clone(), value.clone()) {
            if prev != value {
                return Err(refuse(format!(
                    "word lists for {language:?}: \"overrides\" maps NFD-equivalent key {key:?} to both {prev:?} and {value:?}"
                ))
                .with_field("language", language));
            }
        }
    }
    Ok(out)
}

impl WordListsDocument {
    /// True when every list and override map is empty.
    pub fn is_empty(&self) -> bool {
        self.accepted.is_empty()
            && self.ignored.is_empty()
            && self.accept_without_suggest.is_empty()
            && self.overrides.is_empty()
    }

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
            Vec::new(),
            BTreeMap::new(),
        )
    }

    /// Replaces `accept_without_suggest` with `words`, re-validating normalization and disjointness.
    pub fn with_accept_without_suggest<'a>(
        self,
        words: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, ErrorBody> {
        Self::from_raw(
            self.language,
            self.accepted,
            self.ignored,
            words.into_iter().map(str::to_string).collect(),
            self.overrides,
        )
    }

    /// Replaces `overrides` with `(misspelled, intended)` pairs, re-validating normalization and single-word entries.
    pub fn with_overrides<'a>(
        self,
        overrides: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, ErrorBody> {
        let mut map = BTreeMap::new();
        for (k, v) in overrides {
            map.insert(k.to_string(), v.to_string());
        }
        Self::from_raw(
            self.language,
            self.accepted,
            self.ignored,
            self.accept_without_suggest,
            map,
        )
    }

    /// The one reader of document text: TOML, with comments allowed. Every host path (a file, an inline document, an import) comes through here. Strict: an unknown key or format, a missing member, an empty `language`, a bad entry or a word in both lists is a `bad_request` naming it.
    pub fn from_text(text: &str) -> Result<Self, ErrorBody> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut doc = crate::toml_doc::Doc::read("word lists", text)?;
        doc.only_tables(&["overrides"])?;
        if !doc.has("format") {
            return Err(refuse(format!(
                "word lists: \"format\" is missing; expected {WORD_LISTS_FORMAT:?}"
            )));
        }
        let format = doc.text("format")?;
        if format != WORD_LISTS_FORMAT {
            return Err(refuse(format!(
                "word lists: format {format:?} is not the supported {WORD_LISTS_FORMAT:?}"
            )));
        }
        let language = doc.text("language")?;
        let accepted = doc.list("accepted")?;
        let ignored = doc.list("ignored")?;
        let accept_without_suggest = if doc.has("accept_without_suggest") {
            doc.list("accept_without_suggest")?
        } else {
            Vec::new()
        };
        let mut overrides = BTreeMap::new();
        for (key, value, at) in doc.table_strings("overrides")? {
            if let Some(prev) = overrides.insert(nfd(&key), nfd(&value)) {
                if prev != nfd(&value) {
                    return Err(crate::toml_doc::fail(
                        "word lists",
                        text,
                        at,
                        format!("override key {key:?} is given twice"),
                    ));
                }
            }
        }
        doc.finish()?;
        Self::from_raw(
            language,
            accepted,
            ignored,
            accept_without_suggest,
            overrides,
        )
    }

    fn from_raw(
        language: String,
        accepted: Vec<String>,
        ignored: Vec<String>,
        accept_without_suggest: Vec<String>,
        overrides: BTreeMap<String, String>,
    ) -> Result<Self, ErrorBody> {
        let mut document = Self {
            format: WORD_LISTS_FORMAT.to_string(),
            language,
            accepted,
            ignored,
            accept_without_suggest,
            overrides,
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
        let accept_without_suggest = normalize_list(
            &language,
            "accept_without_suggest",
            &document.accept_without_suggest,
        )?;
        for (name_a, set_a, name_b, set_b) in [
            ("accepted", &accepted, "ignored", &ignored),
            (
                "accepted",
                &accepted,
                "accept_without_suggest",
                &accept_without_suggest,
            ),
            (
                "ignored",
                &ignored,
                "accept_without_suggest",
                &accept_without_suggest,
            ),
        ] {
            if let Some(both) = set_a.intersection(set_b).next() {
                return Err(refuse(format!(
                    "word lists for {language:?}: the word {both:?} is in both {name_a:?} and {name_b:?}"
                ))
                .with_field("language", language));
            }
        }
        let overrides = normalize_overrides(&language, document.overrides)?;
        document.accepted = accepted.into_iter().collect();
        document.ignored = ignored.into_iter().collect();
        document.accept_without_suggest = accept_without_suggest.into_iter().collect();
        document.overrides = overrides;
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

    /// The canonical TOML: `format`, `language`, `accepted`, `ignored`, and optional `accept_without_suggest` and `[overrides]` when non-empty.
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
        if !self.accept_without_suggest.is_empty() {
            text.push_str("accept_without_suggest = [\n");
            for word in &self.accept_without_suggest {
                text.push_str(&format!("  {},\n", toml_string(word)));
            }
            text.push_str("]\n");
        }
        if !self.overrides.is_empty() {
            text.push_str("\n[overrides]\n");
            for (misspelled, intended) in &self.overrides {
                text.push_str(&format!(
                    "{} = {}\n",
                    toml_string(misspelled),
                    toml_string(intended)
                ));
            }
        }
        text
    }
}

/// A TOML basic string: quote, backslash and control characters escaped, everything else literal.
pub(crate) fn toml_string(value: &str) -> String {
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
