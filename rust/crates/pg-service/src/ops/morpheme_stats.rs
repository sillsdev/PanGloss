//! `morphemeStats`: hand the session one `pangloss.morpheme-stats/2` document of training counts, which `suggest` then folds into its costs (#1341). Wire shape and rules: `docs/formats/serve-protocol.md`, "Op `morphemeStats`". The op replaces the whole document; the session keeps one cost per morpheme of its grammar, not the document.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::morpheme_stats::{
    LoadError, MorphemeStats, Training, MAX_INVENTORY, SCHEMA, SCHEMA_VERSION,
};
use crate::ops::ServiceOp;
use crate::session::Session;

const VERSION: u32 = 2;

impl ServiceOp for MorphemeStatsRequest {
    const NAME: &'static str = "morphemeStats";
    const PANIC_MESSAGE: &'static str = "morpheme stats loading panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] =
        &["document", "path", "clear", "language", "grammarId"];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::MorphemeStats(body)))
    }
}

/// Largest document file read from `path`, in bytes, as for `wordLists`.
pub const MAX_DOCUMENT_BYTES: u64 = super::word_lists::MAX_DOCUMENT_BYTES;

/// A `morphemeStats` request: exactly one of `document`, `path` and `clear`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MorphemeStatsRequest {
    /// The whole `pangloss.morpheme-stats/2` document, inline (`docs/formats/morpheme-stats.md`). Its `inventoryDigest` must be this grammar's, or the request is refused with `reason` `inventory_digest` and nothing changes.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "Option<MorphemeStats>"))]
    pub document: Option<Value>,
    /// A file holding the same document as UTF-8 JSON: a regular file of at most 16 MiB, read when the request runs.
    #[serde(default)]
    pub path: Option<String>,
    /// `true` drops the training counts, so `suggest` orders by edit cost alone again.
    #[serde(default)]
    pub clear: Option<bool>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for MorphemeStatsRequest {
    fn validate(&self) -> Result<(), String> {
        let given = usize::from(self.document.is_some())
            + usize::from(self.path.is_some())
            + usize::from(self.clear.is_some());
        if given != 1 {
            return Err("send exactly one of \"document\" (the counts inline), \"path\" (a file holding them) and \"clear\"".to_string());
        }
        match (&self.document, &self.path, self.clear) {
            (Some(document), ..) if !document.is_object() => Err(
                "\"document\" must be a JSON object: a pangloss.morpheme-stats/2 document"
                    .to_string(),
            ),
            (_, Some(path), _) if path.is_empty() => Err("\"path\" must not be empty".to_string()),
            (.., Some(false)) => Err("\"clear\" is only ever true".to_string()),
            _ => Ok(()),
        }
    }
}

/// The answer to `morphemeStats`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MorphemeStatsAnswer {
    /// Whether training counts are held now.
    pub loaded: bool,
    /// The hash of the document read; absent after `clear`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_sha256: Option<String>,
    /// Class and root rows the document held, and the parsed types it was counted from.
    pub class_rows: usize,
    pub root_rows: usize,
    pub parsed_types: u64,
    /// False when the session already held exactly these counts (or none, for `clear`).
    pub changed: bool,
}

/// The `interfaces.serveOps.morphemeStats` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": false,
        "request": MorphemeStatsRequest::REQUEST_FIELDS,
        "documentSchema": SCHEMA,
        "documentSchemaVersion": SCHEMA_VERSION,
        "answer": ["loaded", "sourceSha256", "classRows", "rootRows", "parsedTypes", "changed"],
        "errors": MorphemeStatsRequest::ERROR_CODES,
        "reasons": ["unreadable", "document", "inventory_digest", "row", "too_large"],
        "limits": {"documentBytes": MAX_DOCUMENT_BYTES, "inventory": MAX_INVENTORY},
    })
}

fn refused(error: &LoadError) -> ErrorBody {
    let reason = match error {
        LoadError::Format(_) => "document",
        LoadError::Inventory { .. } => "inventory_digest",
        LoadError::Row(_) => "row",
        LoadError::TooLarge { .. } => "too_large",
    };
    ErrorBody::new(ErrorCode::BadRequest, format!("morphemeStats: {error}"))
        .with_field("reason", reason)
}

fn unreadable(why: impl std::fmt::Display) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::BadRequest,
        format!("morphemeStats: the document is not valid: {why}"),
    )
    .with_field("reason", "document")
}

/// Answers one `morphemeStats` request.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &MorphemeStatsRequest,
    _bounds: &Bounds,
) -> Result<MorphemeStatsAnswer, ErrorBody> {
    let text = match (&request.document, &request.path) {
        (Some(value), _) => value.to_string(),
        (None, Some(path)) => super::word_lists::read_text("morpheme stats", path)?,
        (None, None) => {
            let changed = session.replace_training_of(slot_idx, None);
            session.set_training_report_of(slot_idx, None);
            return Ok(MorphemeStatsAnswer {
                loaded: false,
                source_sha256: None,
                class_rows: 0,
                root_rows: 0,
                parsed_types: 0,
                changed,
            });
        }
    };
    let stats: MorphemeStats = serde_json::from_str(&text).map_err(unreadable)?;
    let training = Training::load_for(session, slot_idx, &stats).map_err(|e| refused(&e))?;
    let loaded = training.loaded();
    let changed = session.replace_training_of(slot_idx, Some(training));
    let source_sha256 = format!("{:x}", Sha256::digest(text.as_bytes()));
    let parse_rate = if stats.totals.types == 0 {
        0.0
    } else {
        stats.totals.parsed_types as f64 / stats.totals.types as f64
    };
    session.set_training_report_of(
        slot_idx,
        Some(crate::morpheme_stats::TrainingCountsReport {
            status: crate::morpheme_stats::TrainingCountsStatus::Loaded,
            origin: crate::morpheme_stats::TrainingCountsOrigin::Op,
            source: Some(crate::morpheme_stats::TrainingCountsSource {
                corpus_name: None,
                word_total: Some(stats.totals.tokens),
                parse_rate: Some(parse_rate),
                rights: None,
                sha256: source_sha256.clone(),
            }),
            mismatch: None,
        }),
    );
    Ok(MorphemeStatsAnswer {
        loaded: true,
        source_sha256: Some(source_sha256),
        class_rows: loaded.class_rows,
        root_rows: loaded.root_rows,
        parsed_types: loaded.parsed_types,
        changed,
    })
}
