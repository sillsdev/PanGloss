//! Spelling marks as a source document: the words a person decided are correct or incorrect, in a file a host hands over, read once and held for a service. `check` and `suggest` apply them after the language's source has spoken, so they are no part of `grammarId` or `configHash`. Format and rules: `docs/formats/spelling-marks.md`.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::envelope::{ErrorBody, ErrorCode};
use crate::session::SpellingSource;
use crate::spelling_overlay::{SpellingMark, SpellingOverlay};
use crate::Session;

/// The `format` of a marks document; a reader accepts no other value.
pub const MARKS_FORMAT: &str = "pangloss-spelling-marks/v1";

/// A `pangloss-spelling-marks/v1` document: the forms one language's people marked correct or incorrect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarksDocument {
    pub format: String,
    /// The language tag the marks bind to, compared whole and ASCII case-insensitively like a dictionary pack's.
    pub language: String,
    /// Where the marks came from; shown, never read for behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<MarksProvenance>,
    /// Forms marked correct, NFD, sorted, no duplicates.
    pub correct: Vec<String>,
    /// Forms marked incorrect, NFD, sorted, no duplicates.
    pub incorrect: Vec<String>,
}

/// Where a document's marks came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarksProvenance {
    /// What produced the marks: `fieldworks`.
    pub kind: String,
    /// The FieldWorks project's `LangProject` guid, when the producer had it. Never the project's name, which may be private.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_guid: Option<String>,
}

fn refuse(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message)
}

fn nfd(form: &str) -> String {
    form.nfd().collect()
}

impl MarksDocument {
    /// The document for `marks`, canonical: NFD keys, sorted, deduplicated. A form marked both ways is incorrect, the stricter decision.
    pub fn from_marks<'a>(
        language: &str,
        provenance: Option<MarksProvenance>,
        marks: impl IntoIterator<Item = (&'a str, SpellingMark)>,
    ) -> Self {
        let mut correct = BTreeSet::new();
        let mut incorrect = BTreeSet::new();
        for (form, mark) in marks {
            match mark {
                SpellingMark::Approved => correct.insert(nfd(form)),
                SpellingMark::Rejected => incorrect.insert(nfd(form)),
            };
        }
        correct.retain(|form| !incorrect.contains(form));
        Self {
            format: MARKS_FORMAT.to_string(),
            language: language.to_string(),
            provenance,
            correct: correct.into_iter().collect(),
            incorrect: incorrect.into_iter().collect(),
        }
    }

    /// Reads a document strictly: an unknown field, an unknown `format`, an empty `language`, or a form in both lists is a `bad_request` that names it. Forms are normalized to NFD, sorted and deduplicated.
    pub fn from_json(text: &str) -> Result<Self, ErrorBody> {
        let value: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| refuse(format!("spelling marks: not JSON: {e}")))?;
        Self::from_value(value)
    }

    /// [`Self::from_json`] for a document already parsed.
    pub fn from_value(value: serde_json::Value) -> Result<Self, ErrorBody> {
        let mut document: Self = serde_path_to_error::deserialize(value)
            .map_err(|e| refuse(format!("spelling marks: {e}")))?;
        if document.format != MARKS_FORMAT {
            return Err(refuse(format!(
                "spelling marks: format {:?} is not {MARKS_FORMAT:?}",
                document.format
            )));
        }
        if document.language.trim().is_empty() {
            return Err(refuse("spelling marks: \"language\" is empty").with_field("language", ""));
        }
        let normalize =
            |forms: &[String]| -> BTreeSet<String> { forms.iter().map(|f| nfd(f)).collect() };
        let correct = normalize(&document.correct);
        let incorrect = normalize(&document.incorrect);
        if let Some(both) = correct.intersection(&incorrect).next() {
            return Err(refuse(format!(
                "spelling marks for {:?}: the form {both:?} is in both \"correct\" and \"incorrect\"",
                document.language
            ))
            .with_field("language", document.language.as_str()));
        }
        document.correct = correct.into_iter().collect();
        document.incorrect = incorrect.into_iter().collect();
        Ok(document)
    }

    /// The canonical bytes: compact JSON of the normalized document. [`Self::sha256`] hashes them, so one document has one identity whether it came from a file, the C ABI or a project.
    pub fn canonical_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a marks document serializes")
    }

    /// SHA-256 hex of [`Self::canonical_bytes`]: the part of a host's cache key that changes when the marks do.
    pub fn sha256(&self) -> String {
        Sha256::digest(self.canonical_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// The document as the file `export-spelling-marks` writes: pretty JSON and a newline, a pure function of the document.
    pub fn to_file_text(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("a marks document serializes");
        text.push('\n');
        text
    }
}

/// The sources a host hands a service at open, as one JSON object: `{"spellingMarks":[<marks document>, ...]}`. A member left out means none. A later source kind is a new member, not a new call.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sources {
    #[serde(default)]
    spelling_marks: Vec<serde_json::Value>,
}

impl Sources {
    /// Reads the sources object strictly: an unknown member, or a document that is not a v1 marks document, is a `bad_request` naming it. Empty text means no sources.
    pub fn from_json(text: &str) -> Result<Self, ErrorBody> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| refuse(format!("sources: not JSON: {e}")))?;
        serde_path_to_error::deserialize(value).map_err(|e| refuse(format!("sources: {e}")))
    }

    /// The marks the sources carry, bound to the session's spelling sources.
    pub fn bind_marks(self, session: &Session) -> Result<SpellingMarks, ErrorBody> {
        let documents = self
            .spelling_marks
            .into_iter()
            .map(MarksDocument::from_value)
            .collect::<Result<Vec<_>, _>>()?;
        SpellingMarks::bind(session, documents)
    }
}

/// One document a service holds, bound to the language's one spelling source.
#[derive(Debug)]
struct Held {
    /// The language as the session writes it.
    language: String,
    /// The grammar is this language's source, as against a dictionary.
    grammar: bool,
    overlay: SpellingOverlay,
    entry: SpellingMarksEntry,
}

/// What `ready.spellingMarks` shows for one document.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SpellingMarksEntry {
    /// The language the marks bind to, as the session writes it.
    pub language: String,
    /// SHA-256 hex of the document's canonical bytes. A host that caches final `check` answers keys on it, since the marks are no part of `grammarId` or `configHash`.
    pub source_sha256: String,
    /// How many forms are marked correct.
    pub correct: usize,
    /// How many forms are marked incorrect.
    pub incorrect: usize,
    /// The FieldWorks project's guid, when the document names it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_guid: Option<String>,
}

/// The marks documents one service holds, each bound to its language's source. Cheap to clone; it travels with every call (`CallCtx::marks`), never in the session, so services that share one grammar can hold different marks.
#[derive(Debug, Clone, Default)]
pub struct SpellingMarks(Arc<Vec<Held>>);

impl SpellingMarks {
    /// Binds `documents` to the session's spelling sources. Each language has one source, a grammar or a dictionary, so a document for a language no source holds, or two for one language, is a `bad_request` with the `language` member; nothing loads partially.
    pub fn bind(session: &Session, documents: Vec<MarksDocument>) -> Result<Self, ErrorBody> {
        let mut held: Vec<Held> = Vec::new();
        for document in documents {
            let Some((own, source)) = session.spelling_source(&document.language) else {
                return Err(refuse(format!(
                    "spelling marks for {:?}: no spelling source holds that language ({}); marks bind to a language's one source",
                    document.language,
                    session.spelling_sources_description()
                ))
                .with_field("language", document.language.as_str()));
            };
            if held.iter().any(|h| h.language.eq_ignore_ascii_case(own)) {
                return Err(refuse(format!(
                    "spelling marks for {own:?} are given twice; a language has one document"
                ))
                .with_field("language", own));
            }
            let overlay = SpellingOverlay::new(
                document
                    .correct
                    .iter()
                    .map(|f| (f.as_str(), SpellingMark::Approved))
                    .chain(
                        document
                            .incorrect
                            .iter()
                            .map(|f| (f.as_str(), SpellingMark::Rejected)),
                    ),
            );
            held.push(Held {
                language: own.to_string(),
                grammar: matches!(source, SpellingSource::Grammar(_)),
                overlay,
                entry: SpellingMarksEntry {
                    language: own.to_string(),
                    source_sha256: document.sha256(),
                    correct: document.correct.len(),
                    incorrect: document.incorrect.len(),
                    project_guid: document.provenance.and_then(|p| p.project_guid),
                },
            });
        }
        Ok(Self(Arc::new(held)))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What `ready.spellingMarks` lists, in the order the documents were given.
    pub fn entries(&self) -> Vec<SpellingMarksEntry> {
        self.0.iter().map(|h| h.entry.clone()).collect()
    }

    /// The marks of `language`, as the session writes it. A grammar that checks no language stands for whichever tag it is asked under, so `None` finds the marks bound to the grammar.
    fn overlay_of(&self, language: Option<&str>) -> Option<&SpellingOverlay> {
        match language {
            Some(tag) => self
                .0
                .iter()
                .find(|h| h.language.eq_ignore_ascii_case(tag))
                .map(|h| &h.overlay),
            None => self.0.iter().find(|h| h.grammar).map(|h| &h.overlay),
        }
    }

    /// The NFD forms marked correct for `language`.
    pub(crate) fn approved(&self, language: Option<&str>) -> impl Iterator<Item = &str> {
        self.overlay_of(language)
            .into_iter()
            .flat_map(SpellingOverlay::approved)
    }

    /// The decision on an NFD `word` in `language`, if a person made one: the written form's mark first, then the lowercase form's when `lower_too`.
    pub(crate) fn mark_of(
        &self,
        language: Option<&str>,
        word: &str,
        lower_too: bool,
        case_locale: Option<&str>,
    ) -> Option<(SpellingMark, bool)> {
        let overlay = self.overlay_of(language)?;
        if let Some(mark) = overlay.mark_of(word) {
            return Some((mark, false));
        }
        let lower = crate::text_policy::rewrite::lowercase_for_locale(word, case_locale);
        if lower_too && lower != word {
            return overlay.mark_of(&lower).map(|mark| (mark, true));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"{"format":"pangloss-spelling-marks/v1","language":"swh","correct":["café","a"],"incorrect":["bad"]}"#;

    #[test]
    fn nfc_and_nfd_input_is_one_document_with_one_identity() {
        let composed = MarksDocument::from_json(DOC).unwrap();
        let decomposed =
            MarksDocument::from_json(&DOC.replace("caf\\u00e9", "cafe\\u0301")).unwrap();
        assert_eq!(composed, decomposed);
        assert_eq!(composed.sha256(), decomposed.sha256());
        assert_eq!(composed.correct, ["a", "cafe\u{301}"]);
    }

    #[test]
    fn a_document_round_trips_through_its_file_text() {
        let document = MarksDocument::from_json(DOC).unwrap();
        let again = MarksDocument::from_json(&document.to_file_text()).unwrap();
        assert_eq!(document, again);
        assert_eq!(document.sha256(), again.sha256());
        assert!(document.to_file_text().ends_with("}\n"));
    }

    #[test]
    fn unknown_fields_formats_and_double_marks_are_refused_by_name() {
        let refused = |text: &str| MarksDocument::from_json(text).unwrap_err().message;
        assert!(refused(&DOC.replace("\"swh\"", "\"swh\",\"extra\":1")).contains("extra"));
        assert!(refused(&DOC.replace("v1", "v2")).contains("v2"));
        assert!(refused(&DOC.replace("\"bad\"", "\"a\"")).contains("both"));
        assert!(refused(&DOC.replace("\"swh\"", "\"\"")).contains("language"));
        assert!(refused("not json").contains("not JSON"));
        // A form that differs only in normalization is still the same form.
        assert!(refused(&DOC.replace("\"bad\"", "\"cafe\\u0301\"")).contains("both"));
    }

    #[test]
    fn a_form_marked_both_ways_from_a_project_is_incorrect() {
        let document = MarksDocument::from_marks(
            "swh",
            None,
            [("x", SpellingMark::Approved), ("x", SpellingMark::Rejected)],
        );
        assert!(document.correct.is_empty());
        assert_eq!(document.incorrect, ["x"]);
    }
}
