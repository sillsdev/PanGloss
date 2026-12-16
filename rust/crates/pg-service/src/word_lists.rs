//! A person's word lists as a source document: the words they accepted as correct and the words they asked not to be flagged, per language. Format and rules: `docs/formats/word-lists.md`. Nothing here asks a session; the document is a pure value that a later op loads.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::envelope::{ErrorBody, ErrorCode};

/// The `format` of a word-lists document; a reader accepts no other value.
pub const WORD_LISTS_FORMAT: &str = "pangloss-word-lists/v1";

/// A `pangloss-word-lists/v1` document: one language's accepted and ignored words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WordListsDocument {
    pub format: String,
    /// The language tag the lists bind to, compared whole and ASCII case-insensitively like a dictionary pack's.
    pub language: String,
    /// Words the person accepted as correct, NFD, sorted, no duplicates.
    pub accepted: Vec<String>,
    /// Words the person asked not to be flagged, NFD, sorted, no duplicates.
    pub ignored: Vec<String>,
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
        let accepted: Vec<String> = accepted.into_iter().map(str::to_string).collect();
        let ignored: Vec<String> = ignored.into_iter().map(str::to_string).collect();
        Self::from_value(serde_json::json!({
            "format": WORD_LISTS_FORMAT,
            "language": language,
            "accepted": accepted,
            "ignored": ignored,
        }))
    }

    /// The one reader of document text. Every host path (a file, an inline document, an import) comes through here, so a second text form is added in this function and nowhere else.
    pub fn from_text(text: &str) -> Result<Self, ErrorBody> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| refuse(format!("word lists: not JSON: {e}")))?;
        Self::from_value(value)
    }

    /// [`Self::from_text`] for a document already parsed. Strict: an unknown member or format, an empty `language`, a bad entry or a word in both lists is a `bad_request` naming it.
    pub fn from_value(value: serde_json::Value) -> Result<Self, ErrorBody> {
        match value.get("format").and_then(serde_json::Value::as_str) {
            Some(WORD_LISTS_FORMAT) => {}
            Some(other) => {
                return Err(refuse(format!(
                    "word lists: format {other:?} is not the supported {WORD_LISTS_FORMAT:?}"
                )))
            }
            None => {
                return Err(refuse(format!(
                "word lists: \"format\" is missing or not a string; expected {WORD_LISTS_FORMAT:?}"
            )))
            }
        }
        let mut document: Self = serde_path_to_error::deserialize(value)
            .map_err(|e| refuse(format!("word lists: {e}")))?;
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

    /// The canonical bytes: compact JSON of the normalized document. [`Self::sha256`] hashes them, so one document has one identity whether it came from a file or the wire.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a word-lists document serializes")
    }

    /// SHA-256 hex of [`Self::canonical_bytes`]: the part of a cache key that changes when the lists do.
    pub fn sha256(&self) -> String {
        Sha256::digest(self.canonical_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The document as the file `import-fieldworks-words` writes: pretty JSON and a newline, a pure function of the document.
    pub fn to_file_text(&self) -> String {
        let mut text =
            serde_json::to_string_pretty(self).expect("a word-lists document serializes");
        text.push('\n');
        text
    }
}

#[cfg(test)]
#[path = "word_lists_tests.rs"]
mod tests;
