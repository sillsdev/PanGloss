//! `documentStats`: maintain live per-document word-shape counts in the session (#1339).
//! Wire shape and rules: `docs/formats/serve-protocol.md`, "Op `documentStats`".
//! Live document counts never affect `check` answers, `configHash` or `inputsStamp`, and stay in session memory only.

use std::sync::PoisonError;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::morpheme_stats::{
    Coverage, DocumentCounts, DocumentStatsLimits, LiveError, MorphemeStats, TextEdit, Totals,
    SCHEMA, SCHEMA_VERSION,
};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

const VERSION: u32 = 1;

impl ServiceOp for DocumentStatsRequest {
    const NAME: &'static str = "documentStats";
    const PANIC_MESSAGE: &'static str = "document stats update panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "documentId",
        "edits",
        "replace",
        "close",
        "include",
        "maxChecks",
        "language",
        "grammarId",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_document_grammar(
            &self.document_id,
            self.language.as_deref(),
            self.grammar_id.as_deref(),
        )?;
        run_slot(session, slot, &self, bounds)
            .map(|answer| (slot, AnswerBody::DocumentStats(Box::new(answer))))
    }
}

/// Longest `documentId`, in UTF-8 bytes.
pub const MAX_DOCUMENT_ID_BYTES: usize = 256;
/// Longest combined text payload (`replace` or sum of `edits`) accepted in one request, in UTF-8 bytes.
pub const MAX_TEXT_BYTES: usize = 1 << 20;
/// Most new or pending distinct words checked in one `documentStats` call when `maxChecks` is omitted.
pub const MAX_CHECKS_PER_CALL: usize = 4096;

/// One text replacement in a `documentStats` edit batch.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextEditRequest {
    /// Text removed by the edit, segmented and NFC-normalized with the session's profile.
    pub removed: String,
    /// Text inserted by the edit, segmented and NFC-normalized with the session's profile.
    pub added: String,
}

/// Optional extra payload to return from `documentStats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum DocumentStatsInclude {
    /// Return the full `pangloss.morpheme-stats/2` snapshot of counted words in `stats`.
    Stats,
}

/// A `documentStats` request: incremental edits, whole-document replace, close, or step/query for one `documentId`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DocumentStatsRequest {
    /// Host document identifier, non-empty and at most 256 UTF-8 bytes. First `edits` or `replace` opens it.
    pub document_id: String,
    /// Incremental text edits in order; exclusive with `replace` and `close`. An empty array steps pending words (or opens an empty document).
    #[serde(default)]
    pub edits: Option<Vec<TextEditRequest>>,
    /// Whole document text to resync from scratch (empty clears the document); exclusive with `edits` and `close`.
    #[serde(default)]
    pub replace: Option<String>,
    /// `true` closes `documentId` and frees its tracked bytes; exclusive with `edits`, `replace`, `include` and `maxChecks`.
    #[serde(default)]
    pub close: Option<bool>,
    /// Optional extra payload: `"stats"` returns the `pangloss.morpheme-stats/2` document in `stats`.
    #[serde(default)]
    pub include: Option<DocumentStatsInclude>,
    /// Most new or pending distinct words to check in this call, 0 to 4096 (absent is 4096). `0` records additions as pending without parsing.
    #[serde(default)]
    pub max_checks: Option<usize>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when opening a document in a multi-grammar session.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when opening a document in a multi-grammar session.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

/// Validates a `documentId` string against empty and byte-length limits.
pub(crate) fn validate_document_id(document_id: &str) -> Result<(), String> {
    if document_id.is_empty() {
        return Err("\"documentId\" must not be empty".to_string());
    }
    if document_id.len() > MAX_DOCUMENT_ID_BYTES {
        return Err(format!(
            "\"documentId\" is {} bytes; the most is {MAX_DOCUMENT_ID_BYTES}",
            document_id.len()
        ));
    }
    Ok(())
}

/// Maps a live-document lookup error on ranking ops (`suggest`, `stems`) to a `bad_request`.
pub(crate) fn rank_document_error(op: &str, error: LiveError) -> ErrorBody {
    match error {
        LiveError::UnknownDocument { doc_id } => ErrorBody::new(
            ErrorCode::BadRequest,
            format!("{op}: unknown document {doc_id:?}; open it with \"documentStats\" first"),
        )
        .with_field("reason", "document_unknown")
        .with_field("documentId", doc_id),
        LiveError::WrongGrammar { doc_id, owner_slot } => ErrorBody::new(
            ErrorCode::BadRequest,
            format!("{op}: document {doc_id:?} belongs to grammar slot {owner_slot}"),
        )
        .with_field("reason", "document_wrong_grammar")
        .with_field("documentId", doc_id),
        other => ErrorBody::new(ErrorCode::BadRequest, format!("{op}: {other}")),
    }
}

impl OpRequest for DocumentStatsRequest {
    fn validate(&self) -> Result<(), String> {
        validate_document_id(&self.document_id)?;
        if self.close == Some(false) {
            return Err("\"close\" is only ever true".to_string());
        }
        if let Some(max_checks) = self.max_checks {
            if max_checks > MAX_CHECKS_PER_CALL {
                return Err(format!(
                    "\"maxChecks\" must be an integer from 0 to {MAX_CHECKS_PER_CALL}"
                ));
            }
        }
        Ok(())
    }
}

/// The answer to `documentStats`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DocumentStatsAnswer {
    /// Echoed document identifier.
    pub document_id: String,
    /// Whether `documentId` is open after this request (`false` after `close: true`).
    pub open: bool,
    /// Coverage of counted words in `documentId`; absent when `open` is `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    /// Word/token totals of counted words in `documentId`; absent when `open` is `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totals: Option<Totals>,
    /// Full `pangloss.morpheme-stats/2` snapshot of counted words when `include` is `"stats"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<MorphemeStats>,
    /// Set when a request bound (`maxWork`, `wordTimeoutMs`) or `cancel` interrupted checking pending words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    /// Active session limits (`maxBytes`, `maxDocs`).
    pub limits: DocumentStatsLimits,
    /// Number of concurrently open documents in the session after this request.
    pub open_docs: usize,
    /// Total tracked bytes across all open documents in the session after this request.
    pub used_bytes: usize,
}

/// The `interfaces.serveOps.documentStats` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": true,
        "request": DocumentStatsRequest::REQUEST_FIELDS,
        "include": ["stats"],
        "statsSchema": SCHEMA,
        "statsSchemaVersion": SCHEMA_VERSION,
        "answer": ["documentId", "open", "coverage", "totals", "stats", "stopReason", "limits", "openDocs", "usedBytes"],
        "errors": DocumentStatsRequest::ERROR_CODES,
        "reasons": ["document_drift", "documents_full", "document_unknown", "document_wrong_grammar", "too_large", "bad_combination", "no_inventory", "overflow"],
        "stopReasons": StopReason::codes(&[StopReason::Cancelled, StopReason::Deadline, StopReason::WorkLimit, StopReason::MemoryLimit]),
        "limits": {
            "documentIdBytes": MAX_DOCUMENT_ID_BYTES,
            "textBytes": MAX_TEXT_BYTES,
            "checksPerCall": MAX_CHECKS_PER_CALL,
            "defaultMaxBytes": DocumentStatsLimits::DEFAULT_MAX_BYTES,
            "defaultMaxDocs": DocumentStatsLimits::DEFAULT_MAX_DOCS,
        },
    })
}

fn bad_combination(message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, message).with_field("reason", "bad_combination")
}

fn too_large(bytes: usize) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("documentStats: text payload is {bytes} bytes, over the {MAX_TEXT_BYTES}-byte request limit"),
    )
    .with_field("reason", "too_large")
    .with_field("bytes", bytes)
    .with_field("maxBytes", MAX_TEXT_BYTES)
}

fn live_error(error: LiveError) -> ErrorBody {
    match error {
        LiveError::DocumentDrift { doc_id, word } => ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "documentStats: document {doc_id:?} drifted: cannot remove word {word:?} with no remaining occurrences; resend with \"replace\""
            ),
        )
        .with_field("reason", "document_drift")
        .with_field("documentId", doc_id)
        .with_field("word", word),
        LiveError::DocumentsFull {
            max_docs,
            max_bytes,
            open_docs,
            used_bytes,
        } => ErrorBody::new(
            ErrorCode::BadRequest,
            format!(
                "documentStats: cannot open document: {open_docs}/{max_docs} documents open, {used_bytes}/{max_bytes} bytes used"
            ),
        )
        .with_field("reason", "documents_full")
        .with_field("maxDocs", max_docs)
        .with_field("maxBytes", max_bytes)
        .with_field("openDocs", open_docs)
        .with_field("usedBytes", used_bytes),
        LiveError::UnknownDocument { doc_id } => ErrorBody::new(
            ErrorCode::BadRequest,
            format!("documentStats: unknown document {doc_id:?}; open it with \"edits\" or \"replace\" first"),
        )
        .with_field("reason", "document_unknown")
        .with_field("documentId", doc_id),
        LiveError::WrongGrammar { doc_id, owner_slot } => ErrorBody::new(
            ErrorCode::BadRequest,
            format!("documentStats: document {doc_id:?} is already open in grammar slot {owner_slot}"),
        )
        .with_field("reason", "document_wrong_grammar")
        .with_field("documentId", doc_id),
        LiveError::Inventory(msg) => {
            ErrorBody::new(ErrorCode::BadRequest, format!("documentStats: {msg}"))
                .with_field("reason", "no_inventory")
        }
        LiveError::Overflow(msg) => {
            ErrorBody::new(ErrorCode::BadRequest, format!("documentStats: {msg}"))
                .with_field("reason", "overflow")
        }
        LiveError::Underflow(msg) => {
            ErrorBody::new(ErrorCode::Internal, format!("documentStats: {msg}"))
        }
    }
}

/// Answers one `documentStats` request.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &DocumentStatsRequest,
    bounds: &Bounds,
) -> Result<DocumentStatsAnswer, ErrorBody> {
    if request.close == Some(true) {
        if request.edits.is_some()
            || request.replace.is_some()
            || request.include.is_some()
            || request.max_checks.is_some()
        {
            return Err(bad_combination(
                "documentStats: \"close\" cannot be combined with \"edits\", \"replace\", \"include\" or \"maxChecks\"",
            ));
        }
        let mut docs = session
            .documents()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(owner) = docs.owner_of(&request.document_id) {
            if owner != slot_idx {
                return Err(live_error(LiveError::WrongGrammar {
                    doc_id: request.document_id.clone(),
                    owner_slot: owner,
                })
                .with_field("grammarId", session.grammar_id_of(owner)));
            }
        }
        let closed = docs.close(&request.document_id);
        let limits = docs.limits();
        let open_docs = docs.doc_count();
        let used_bytes = docs.bytes();
        drop(docs);
        if closed {
            session.overlay.bump_revision();
            session
                .overlay
                .predictions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .evict_document(slot_idx, &request.document_id);
        }
        return Ok(DocumentStatsAnswer {
            document_id: request.document_id.clone(),
            open: false,
            coverage: None,
            totals: None,
            stats: None,
            stop_reason: None,
            limits,
            open_docs,
            used_bytes,
        });
    }

    if request.edits.is_some() && request.replace.is_some() {
        return Err(bad_combination(
            "documentStats: send at most one of \"edits\" and \"replace\"",
        ));
    }

    if let Some(text) = &request.replace {
        if text.len() > MAX_TEXT_BYTES {
            return Err(too_large(text.len()));
        }
    }
    if let Some(edits) = &request.edits {
        let total_bytes = edits.iter().fold(0usize, |acc, e| {
            acc.saturating_add(e.removed.len())
                .saturating_add(e.added.len())
        });
        if total_bytes > MAX_TEXT_BYTES {
            return Err(too_large(total_bytes));
        }
    }

    let max_checks = request.max_checks.unwrap_or(MAX_CHECKS_PER_CALL);
    let mut docs = session
        .documents()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let map_err = |e: LiveError| match &e {
        LiveError::WrongGrammar { owner_slot, .. } => {
            let gid = session.grammar_id_of(*owner_slot).to_string();
            live_error(e).with_field("grammarId", gid)
        }
        _ => live_error(e),
    };

    let before_open = docs.get(&request.document_id).is_some();
    let before_totals = docs.get(&request.document_id).map(DocumentCounts::totals);
    let before_checked = docs
        .get(&request.document_id)
        .map(|d| d.coverage().checked_types);
    let (coverage, stop_reason) = if let Some(text) = &request.replace {
        docs.replace_text_bounded_with_stop_for(
            &request.document_id,
            session,
            slot_idx,
            text,
            max_checks,
            bounds,
        )
        .map_err(map_err)?
    } else if let Some(edits) = &request.edits {
        if edits.is_empty() && docs.get(&request.document_id).is_some() {
            docs.step_with_stop_for(&request.document_id, session, slot_idx, max_checks, bounds)
                .map_err(map_err)?
        } else {
            let text_edits: Vec<TextEdit<'_>> = edits
                .iter()
                .map(|e| TextEdit {
                    removed: &e.removed,
                    added: &e.added,
                })
                .collect();
            docs.apply_text_edits_bounded_with_stop_for(
                &request.document_id,
                session,
                slot_idx,
                &text_edits,
                max_checks,
                bounds,
            )
            .map_err(map_err)?
        }
    } else {
        docs.step_with_stop_for(&request.document_id, session, slot_idx, max_checks, bounds)
            .map_err(map_err)?
    };

    let totals = docs.get(&request.document_id).map(DocumentCounts::totals);
    if !before_open || before_totals != totals || before_checked != Some(coverage.checked_types) {
        session.overlay.bump_revision();
    }
    let stats = match request.include {
        Some(DocumentStatsInclude::Stats) => Some(
            docs.snapshot_for(&request.document_id, session, slot_idx)
                .map_err(map_err)?,
        ),
        None => None,
    };

    Ok(DocumentStatsAnswer {
        document_id: request.document_id.clone(),
        open: true,
        coverage: Some(coverage),
        totals,
        stats,
        stop_reason,
        limits: docs.limits(),
        open_docs: docs.doc_count(),
        used_bytes: docs.bytes(),
    })
}
