//! `wordLists`: replace or losslessly patch one language's `pangloss-word-lists/v2` document. Wire shape and rules: `docs/formats/serve-protocol.md`, "Op `wordLists`". The lists are read after the verdict cache, so a replacement needs no cache flush.

use std::io::Read;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::{Session, SpellingSource};
use crate::word_lists::{WordListsDocument, WORD_LISTS_FORMAT};
pub use crate::word_lists_patch::{WordListConflict, WordListEdit, WordListName};

const VERSION: u32 = 1;

impl ServiceOp for WordListsRequest {
    const NAME: &'static str = "wordLists";
    const PANIC_MESSAGE: &'static str = "word lists replacement panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] =
        &["mode", "document", "path", "language", "edits"];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        run(session, &self, bounds).map(|body| (0, AnswerBody::WordLists(body)))
    }
}

/// Largest document file read from `path`, in bytes, as for `lexicon`.
pub const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;

/// Operation mode for `wordLists`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum WordListsMode {
    /// Replace the session's held lists for the document's language (default when omitted).
    #[default]
    Replace,
    /// Read-only lossless comment-preserving patch returning `patchedDocument` without mutating session state.
    Patch,
}

/// A `wordLists` request: in `"replace"` mode (default), send one of `document` or `path`;
/// in `"patch"` mode, send `edits` and at most one of `document`/`path` (or omit/blank both with `language`).
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordListsRequest {
    /// `"replace"` (default when omitted) or `"patch"`.
    #[serde(default)]
    pub mode: Option<WordListsMode>,
    /// The whole `pangloss-word-lists/v2` document inline, as one string of TOML text: the text a file would hold. A language with empty lists clears them.
    #[serde(default)]
    pub document: Option<String>,
    /// A file holding the same document as UTF-8 TOML: a regular file of at most 16 MiB, read when the request runs.
    #[serde(default)]
    pub path: Option<String>,
    /// Language tag used only in `mode: "patch"`: required when `document`/`path` is omitted or blank; must match the document's `language` when both are sent.
    #[serde(default)]
    pub language: Option<String>,
    /// Atomic list edits applied in order in `mode: "patch"`; rejected on `"replace"`.
    #[serde(default)]
    pub edits: Option<Vec<WordListEdit>>,
}

impl WordListsRequest {
    fn resolved_mode(&self) -> WordListsMode {
        self.mode.unwrap_or_default()
    }
}

impl OpRequest for WordListsRequest {
    fn validate(&self) -> Result<(), String> {
        if self.document.is_some() && self.path.is_some() {
            return Err("send at most one of \"document\" and \"path\", not both".to_string());
        }
        if let Some(path) = &self.path {
            if path.is_empty() {
                return Err("\"path\" must not be empty".to_string());
            }
        }
        match self.resolved_mode() {
            WordListsMode::Replace => {
                if self.language.is_some() || self.edits.is_some() {
                    return Err(
                        "mode \"replace\" does not accept \"language\" or \"edits\"".to_string()
                    );
                }
                if self.document.is_none() && self.path.is_none() {
                    return Err(
                        "send exactly one of \"document\" (the word lists inline) and \"path\" (a file holding them)"
                            .to_string(),
                    );
                }
                Ok(())
            }
            WordListsMode::Patch => {
                let Some(edits) = &self.edits else {
                    return Err("mode \"patch\" requires \"edits\"".to_string());
                };
                if edits.is_empty() {
                    return Err("mode \"patch\" requires a non-empty \"edits\" array".to_string());
                }
                if self.document.is_none() && self.path.is_none() && self.language.is_none() {
                    return Err(
                        "mode \"patch\" without \"document\" or \"path\" requires \"language\" to create a new document"
                            .to_string(),
                    );
                }
                Ok(())
            }
        }
    }
}

/// The answer to `wordLists`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordListsAnswer {
    /// The language the lists bind to, as the session writes it (or the patched document's language in `mode: "patch"`).
    pub language: String,
    /// The hash of the document read (or of the patched document in `mode: "patch"`), the canonical form of its lists.
    pub source_sha256: String,
    pub accepted: usize,
    pub ignored: usize,
    /// Number of words accepted by `check` but excluded from `suggest` (omitted when 0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub accept_without_suggest: usize,
    /// Number of `misspelled -> intended` override entries (omitted when 0).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub overrides: usize,
    /// False when session state did not change (always `false` in `mode: "patch"`).
    pub changed: bool,
    /// Content stamp of every session input (`ready.inputsStamp`) after this request.
    pub inputs_stamp: String,
    /// Per-grammar `inputsStamp` when the session holds multiple grammars and the lists bind to a grammar slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_stamp: Option<String>,
    /// Present only in `mode: "patch"`: the updated `pangloss-word-lists/v2` TOML text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patched_document: Option<String>,
    /// Present only in `mode: "patch"`: `true` when the patched text differs from the input (or a fresh document was created).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_changed: Option<bool>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The `interfaces.serveOps.wordLists` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": false,
        "request": WordListsRequest::REQUEST_FIELDS,
        "modes": ["replace", "patch"],
        "documentFormat": WORD_LISTS_FORMAT,
        "answer": [
            "language",
            "sourceSha256",
            "accepted",
            "ignored",
            "acceptWithoutSuggest",
            "overrides",
            "changed",
            "inputsStamp",
            "grammarStamp",
            "patchedDocument",
            "documentChanged",
        ],
        "errors": WordListsRequest::ERROR_CODES,
        "limits": {"documentBytes": MAX_DOCUMENT_BYTES},
    })
}

fn unreadable(what: &str, path: &str, why: impl std::fmt::Display) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("cannot read {what} file {path}: {why}"),
    )
    .with_field("reason", "unreadable")
}

/// Reads a regular UTF-8 file of at most `max_bytes`. Returns `Ok(None)` when it exceeds `max_bytes`.
pub(crate) fn read_text_or_oversized(
    what: &str,
    path: &str,
    max_bytes: u64,
) -> Result<Option<String>, ErrorBody> {
    let unreadable = |path: &str, why: &dyn std::fmt::Display| unreadable(what, path, why);
    // Stat first: opening a FIFO blocks until a writer appears.
    let stat = std::fs::metadata(path).map_err(|e| unreadable(path, &e))?;
    if !stat.is_file() {
        return Err(unreadable(path, &"it is not a regular file"));
    }
    let file = std::fs::File::open(path).map_err(|e| unreadable(path, &e))?;
    if !file.metadata().map_err(|e| unreadable(path, &e))?.is_file() {
        return Err(unreadable(path, &"it is not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| unreadable(path, &e))?;
    if bytes.len() as u64 > max_bytes {
        return Ok(None);
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|e| unreadable(path, &e))
}

/// A regular file of at most `max_bytes` as UTF-8; `what` names the document in a refusal.
pub(crate) fn read_text_with_limit(
    what: &str,
    path: &str,
    max_bytes: u64,
) -> Result<String, ErrorBody> {
    match read_text_or_oversized(what, path, max_bytes)? {
        Some(text) => Ok(text),
        None => Err(unreadable(
            what,
            path,
            format!("it is over {max_bytes} bytes"),
        )),
    }
}

/// A regular file of at most [`MAX_DOCUMENT_BYTES`] as UTF-8; `what` names the document in a refusal.
pub(crate) fn read_text(what: &str, path: &str) -> Result<String, ErrorBody> {
    read_text_with_limit(what, path, MAX_DOCUMENT_BYTES)
}

/// Answers one `wordLists` request.
pub(crate) fn run(
    session: &Session,
    request: &WordListsRequest,
    bounds: &Bounds,
) -> Result<WordListsAnswer, ErrorBody> {
    let policy_stamps = bounds.text_policy_stamps();
    let lexicon_hashes: Vec<String> = (0..session.grammar_count())
        .map(|i| session.lexicon_content_hash_of(i))
        .collect();
    let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
    if request.resolved_mode() == WordListsMode::Patch {
        let loaded = match (&request.document, &request.path) {
            (Some(text), _) => Some(text.clone()),
            (None, Some(path)) => Some(read_text("word lists", path)?),
            (None, None) => None,
        };
        let edits = request.edits.as_deref().unwrap_or(&[]);
        let patched = crate::word_lists_patch::patch_word_lists(
            loaded.as_deref(),
            request.language.as_deref(),
            edits,
        )?;
        let inputs_stamp = session.inputs_stamp_with_policies(
            bounds.marks(),
            bounds.lists(),
            &hash_refs,
            &policy_stamps,
        );
        return Ok(WordListsAnswer {
            language: patched.document.language.clone(),
            source_sha256: patched.document.sha256(),
            accepted: patched.document.accepted.len(),
            ignored: patched.document.ignored.len(),
            accept_without_suggest: patched.document.accept_without_suggest.len(),
            overrides: patched.document.overrides.len(),
            changed: false,
            inputs_stamp,
            grammar_stamp: None,
            patched_document: Some(patched.text),
            document_changed: Some(patched.document_changed),
        });
    }

    let document = match (&request.document, &request.path) {
        (Some(text), _) => WordListsDocument::from_text(text)?,
        (None, Some(path)) => WordListsDocument::from_text(&read_text("word lists", path)?)?,
        (None, None) => unreachable!("validate sent one of the two"),
    };
    let Some((own, source)) = session.spelling_source(&document.language) else {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "word lists for {:?}: no spelling source holds that language ({}); lists bind to a language's one source",
                document.language,
                session.spelling_sources_description()
            ),
        )
        .with_field("language", document.language.as_str())
        .with_field("reason", "language"));
    };
    let grammar_slot = match source {
        SpellingSource::Grammar(idx) => Some(idx),
        SpellingSource::Dictionary(_) => None,
    };
    let (before, after, held_lists) =
        session.replace_word_lists(own, grammar_slot.is_some(), &document);
    let inputs_stamp =
        session.inputs_stamp_with_policies(bounds.marks(), &held_lists, &hash_refs, &policy_stamps);
    let grammar_stamp = if session.is_multi_grammar() {
        grammar_slot.map(|slot_idx| {
            session.grammar_stamp(
                slot_idx,
                bounds.marks(),
                &held_lists,
                &lexicon_hashes[slot_idx],
                bounds.text_policy_of(slot_idx).stamp_sha256.as_deref(),
            )
        })
    } else {
        None
    };
    Ok(WordListsAnswer {
        language: own.to_string(),
        source_sha256: document.sha256(),
        accepted: document.accepted.len(),
        ignored: document.ignored.len(),
        accept_without_suggest: document.accept_without_suggest.len(),
        overrides: document.overrides.len(),
        changed: before != after,
        inputs_stamp,
        grammar_stamp,
        patched_document: None,
        document_changed: None,
    })
}
