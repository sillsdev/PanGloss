//! `wordLists`: replace one language's accepted and ignored words with one `pangloss-word-lists/v2` document. Wire shape and rules: `docs/formats/serve-protocol.md`, "Op `wordLists`". The lists are read after the verdict cache, so a replacement needs no cache flush.

use std::io::Read;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::{Session, SpellingSource};
use crate::word_lists::{WordListsDocument, WORD_LISTS_FORMAT};

const VERSION: u32 = 1;

impl ServiceOp for WordListsRequest {
    const NAME: &'static str = "wordLists";
    const PANIC_MESSAGE: &'static str = "word lists replacement panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &["document", "path"];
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

/// A `wordLists` request: exactly one of `document` and `path`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WordListsRequest {
    /// The whole `pangloss-word-lists/v2` document inline, as one string of TOML text: the text a file would hold. A language with empty lists clears them.
    #[serde(default)]
    pub document: Option<String>,
    /// A file holding the same document as UTF-8 TOML: a regular file of at most 16 MiB, read when the request runs.
    #[serde(default)]
    pub path: Option<String>,
}

impl OpRequest for WordListsRequest {
    fn validate(&self) -> Result<(), String> {
        match (&self.document, &self.path) {
            (Some(_), Some(_)) => Err("send exactly one of \"document\" and \"path\", not both".to_string()),
            (None, None) => Err(
                "send exactly one of \"document\" (the word lists inline) and \"path\" (a file holding them)"
                    .to_string(),
            ),
            (None, Some(path)) if path.is_empty() => Err("\"path\" must not be empty".to_string()),
            _ => Ok(()),
        }
    }
}

/// The answer to `wordLists`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct WordListsAnswer {
    /// The language the lists bind to, as the session writes it.
    pub language: String,
    /// The hash of the document read, the canonical form of its lists.
    pub source_sha256: String,
    pub accepted: usize,
    pub ignored: usize,
    /// False when the language already held exactly these lists (or none, for an empty document).
    pub changed: bool,
    /// Content stamp of every session input (`ready.inputsStamp`) after this replacement.
    pub inputs_stamp: String,
    /// Per-grammar `inputsStamp` when the session holds multiple grammars and the lists bind to a grammar slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_stamp: Option<String>,
}

/// The `interfaces.serveOps.wordLists` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": false,
        "request": WordListsRequest::REQUEST_FIELDS,
        "documentFormat": WORD_LISTS_FORMAT,
        "answer": ["language", "sourceSha256", "accepted", "ignored", "changed", "inputsStamp", "grammarStamp"],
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
    let policy_sha = bounds.text_policy().stamp_sha256.as_deref();
    let inputs_stamp = session.inputs_stamp(
        bounds.marks(),
        &held_lists,
        &session.lexicon_content_hash(),
        policy_sha,
    );
    let grammar_stamp = if session.is_multi_grammar() {
        grammar_slot.map(|slot_idx| {
            session.grammar_stamp(
                slot_idx,
                bounds.marks(),
                &held_lists,
                &session.lexicon_content_hash_of(slot_idx),
                policy_sha,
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
        changed: before != after,
        inputs_stamp,
        grammar_stamp,
    })
}
