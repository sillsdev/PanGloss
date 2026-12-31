//! `lexicon`: replace the session's added stems with one LexiconDocument. Wire shape and rules:
//! `docs/formats/serve-protocol.md`, "Op `lexicon`". The document goes through
//! [`pg_lexicon::SuppliedLexiconRuntime::import_document_expecting`], so every transport replaces the one overlay of
//! the session and a verdict cached under an older revision is ignored.

use pg_lexicon::{
    lexicon_grammar_name, EntryId, LexiconDocument, ReconciliationReport, Revision,
    StructuredError, SuppliedLexiconRuntime, ValidationState, LEXICON_SCHEMA_VERSION,
};
use std::io::Read;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;

const VERSION: u32 = 1;

impl ServiceOp for LexiconRequest {
    const NAME: &'static str = "lexicon";
    const PANIC_MESSAGE: &'static str = "lexicon replacement panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "document",
        "path",
        "expectedRevision",
        "language",
        "grammarId",
    ];
    const ERROR_CODES: &'static [&'static str] = &[
        "bad_request",
        "lexicon_unavailable",
        "lexicon_unreadable",
        "lexicon_schema_unsupported",
        "lexicon_invalid",
        "lexicon_grammar_mismatch",
        "revision_conflict",
        "internal",
    ];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Lexicon(body)))
    }
}

/// Largest document file read from `path`, in bytes. An inline document is bounded by the request line.
pub const MAX_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;
/// Most inactive entries an answer lists in detail; `inactiveEntries` always has every id.
pub const MAX_INACTIVE_LISTED: usize = 100;

/// A `lexicon` request: exactly one of `document` and `path`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LexiconRequest {
    /// The whole LexiconDocument (`schemaVersion` 2), inline. Its fields are read by the op, not by the request, so a
    /// document of another schema version is `lexicon_schema_unsupported` and not a `bad_request`.
    #[serde(default)]
    #[cfg_attr(feature = "schema", schemars(with = "Option<LexiconDocument>"))]
    pub document: Option<Value>,
    /// A file holding the same document as UTF-8 JSON: a regular file of at most 16 MiB, read when the request runs. A relative path resolves against the server's working directory.
    #[serde(default)]
    pub path: Option<String>,
    /// The `revision` of the last answer the host saw. When sent and the lexicon has moved on, the document is refused with `revision_conflict` and nothing changes; absent, the document replaces whatever is there.
    #[serde(default)]
    pub expected_revision: Option<Revision>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`. Required when the session holds more than one grammar.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for LexiconRequest {
    fn validate(&self) -> Result<(), String> {
        match (&self.document, &self.path) {
            (Some(_), Some(_)) => Err(
                "send exactly one of \"document\" and \"path\", not both".to_string(),
            ),
            (None, None) => Err(
                "send exactly one of \"document\" (the LexiconDocument inline) and \"path\" (a file holding it)"
                    .to_string(),
            ),
            (Some(document), None) if !document.is_object() => {
                Err("\"document\" must be a JSON object: a LexiconDocument".to_string())
            }
            (None, Some(path)) if path.is_empty() => Err("\"path\" must not be empty".to_string()),
            _ => Ok(()),
        }
    }
}

/// An entry the document carries that the grammar cannot use: it stays in the lexicon and adds no root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct InactiveEntry {
    pub id: EntryId,
    pub stem: String,
    /// Why, as the loader reports it: `invalidShape` or `missingSignature:<sig id>`.
    pub diagnostics: Vec<String>,
}

/// The answer to `lexicon`: the lexicon's own import report, then what a client needs to show the result.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LexiconAnswer {
    /// `revision`, `changed`, `exactMatch`, `compatibleMigration`, `inactiveEntries`, `supersededEntries`, `reboundStems`, `unresolvedSignatures` and `likelyDuplicates`, exactly as `import_document` reports them.
    #[serde(flatten)]
    pub report: ReconciliationReport,
    /// The `sourceGrammarFingerprint` a LexiconDocument for this session's grammar carries; a document saved with it loads back with `exactMatch` true.
    pub grammar_fingerprint: String,
    /// Entries in the document, whatever their state.
    pub entry_count: usize,
    /// The entries of `inactiveEntries` with their stem and why, at most 100, in entry-id order.
    pub inactive: Vec<InactiveEntry>,
    /// True when `inactive` lists fewer entries than `inactiveEntries` has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Content stamp of every session input (`ready.inputsStamp`) after this replacement.
    pub inputs_stamp: String,
    /// Per-grammar `inputsStamp` when the session holds multiple grammars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar_stamp: Option<String>,
}

/// The `interfaces.serveOps.lexicon` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": true,
        "request": LexiconRequest::REQUEST_FIELDS,
        "documentSchemaVersion": LEXICON_SCHEMA_VERSION,
        "answer": ["revision", "changed", "exactMatch", "compatibleMigration", "inactiveEntries", "supersededEntries", "reboundStems", "unresolvedSignatures", "likelyDuplicates", "grammarFingerprint", "entryCount", "inactive", "truncated", "inputsStamp", "grammarStamp"],
        "inactive": ["id", "stem", "diagnostics"],
        "errors": LexiconRequest::ERROR_CODES,
        "limits": {"documentBytes": MAX_DOCUMENT_BYTES, "inactiveListed": MAX_INACTIVE_LISTED},
    })
}

fn unavailable(error: StructuredError) -> ErrorBody {
    ErrorBody::new(
        ErrorCode::LexiconUnavailable,
        format!(
            "this grammar cannot hold added stems ({}: {})",
            error.code, error.message
        ),
    )
}

fn invalid(reason: &str, message: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::LexiconInvalid, message).with_field("reason", reason)
}

/// The refusal for what the runtime's import refused: its own rule, with its own code as `reason`.
fn import_error(error: StructuredError, sent: &str, expected: &str) -> ErrorBody {
    match error.code.as_str() {
        "unsupported_schema" => unsupported_schema(None),
        "grammar_name_mismatch" => ErrorBody::new(
            ErrorCode::LexiconGrammarMismatch,
            format!(
                "the document's grammarName is {sent:?} and this grammar's is {expected:?}; send the lexicon written for this project"
            ),
        )
        .with_field("reason", "grammar_name")
        .with_field("grammarName", expected),
        "revision_conflict" => ErrorBody::new(ErrorCode::RevisionConflict, error.message)
            .with_field("revision", error.details["current"].clone()),
        code => invalid(code, error.message),
    }
}

fn unsupported_schema(found: Option<&Value>) -> ErrorBody {
    let seen = found.map_or_else(|| "none".to_string(), Value::to_string);
    ErrorBody::new(
        ErrorCode::LexiconSchemaUnsupported,
        format!(
            "the document's schemaVersion is {seen}; this server reads {LEXICON_SCHEMA_VERSION} only. Write the lexicon again as schema {LEXICON_SCHEMA_VERSION}"
        ),
    )
    .with_field("supported", LEXICON_SCHEMA_VERSION)
}

fn read_document(request: &LexiconRequest) -> Result<Value, ErrorBody> {
    if let Some(document) = &request.document {
        return Ok(document.clone());
    }
    let path = request
        .path
        .as_deref()
        .expect("validate sent one of the two");
    read_file(path)
}

/// Reads the LexiconDocument JSON at `path`: a regular file of at most [`MAX_DOCUMENT_BYTES`].
fn read_file(path: &str) -> Result<Value, ErrorBody> {
    let unreadable = |why: String| {
        ErrorBody::new(
            ErrorCode::LexiconUnreadable,
            format!("cannot read lexicon file {path}: {why}"),
        )
    };
    // Stat first: opening a FIFO blocks until a writer appears.
    let stat = std::fs::metadata(path).map_err(|e| unreadable(e.to_string()))?;
    if !stat.is_file() {
        return Err(unreadable("it is not a regular file".to_string()));
    }
    let file = std::fs::File::open(path).map_err(|e| unreadable(e.to_string()))?;
    let regular = file
        .metadata()
        .map_err(|e| unreadable(e.to_string()))?
        .is_file();
    if !regular {
        return Err(unreadable("it is not a regular file".to_string()));
    }
    // The read itself is bounded, so a file that grows after the check cannot be read whole.
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| unreadable(e.to_string()))?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(unreadable(format!("it is over {MAX_DOCUMENT_BYTES} bytes")));
    }
    let text = String::from_utf8(bytes).map_err(|e| unreadable(e.to_string()))?;
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .map_err(|e| invalid("invalid_json", format!("{path} is not JSON: {e}")))
}

fn parse_document(value: Value) -> Result<LexiconDocument, ErrorBody> {
    let version = value.get("schemaVersion");
    if version.and_then(Value::as_u64) != Some(u64::from(LEXICON_SCHEMA_VERSION)) {
        return Err(unsupported_schema(version));
    }
    serde_path_to_error::deserialize(value).map_err(|e| {
        let path = e.path().to_string();
        let inner = e.inner().to_string();
        let inner = inner.split(" at line ").next().unwrap_or(&inner);
        let message = if path == "." {
            format!("the document is not a LexiconDocument: {inner}")
        } else {
            format!("the document is not a LexiconDocument: \"{path}\": {inner}")
        };
        invalid("malformed_document", message)
    })
}

/// Replaces the lexicon of `lexicon` with `document` by the rules of the runtime's import.
fn replace(
    session: &Session,
    slot_idx: usize,
    lexicon: &SuppliedLexiconRuntime,
    document: LexiconDocument,
    expected: Option<Revision>,
    bounds: &Bounds,
) -> Result<LexiconAnswer, ErrorBody> {
    let name = document.grammar_name.clone();
    let mut published = None;
    let report = lexicon
        .import_document_expecting_with_hook(document, expected, |old, new, report| {
            crate::verdict_invalidation::apply_lexicon_diff(session, slot_idx, old, new, report);
            published = Some(std::sync::Arc::clone(new));
        })
        .map_err(|e| {
            let grammar = session.grammar_of(slot_idx);
            let grammar_name = lexicon_grammar_name(grammar).unwrap_or_default();
            import_error(e, &name, &grammar_name)
        })?;
    let snapshot = published.unwrap_or_else(|| lexicon.snapshot());
    let inactive: Vec<InactiveEntry> = snapshot
        .entries()
        .iter()
        .filter_map(|entry| match &entry.state {
            ValidationState::Inactive { diagnostics } => Some(InactiveEntry {
                id: entry.id.clone(),
                stem: entry.stem.clone(),
                diagnostics: diagnostics.clone(),
            }),
            _ => None,
        })
        .collect();
    let hashes: Vec<String> = (0..session.grammar_count())
        .map(|i| {
            if i == slot_idx {
                snapshot.active_content_hash().to_string()
            } else {
                session.lexicon_content_hash_of(i)
            }
        })
        .collect();
    let hash_refs: Vec<&str> = hashes.iter().map(String::as_str).collect();
    let policy_stamps = bounds.text_policy_stamps();
    let inputs_stamp = session.inputs_stamp_with_policies(
        bounds.marks(),
        bounds.lists(),
        &hash_refs,
        &policy_stamps,
    );
    let grammar_stamp = session.is_multi_grammar().then(|| {
        session.grammar_stamp(
            slot_idx,
            bounds.marks(),
            bounds.lists(),
            snapshot.active_content_hash(),
            bounds.text_policy_of(slot_idx).stamp_sha256.as_deref(),
        )
    });
    Ok(LexiconAnswer {
        report,
        grammar_fingerprint: lexicon.source_fingerprint().to_string(),
        entry_count: snapshot.entries().len(),
        truncated: inactive.len() > MAX_INACTIVE_LISTED,
        inactive: inactive.into_iter().take(MAX_INACTIVE_LISTED).collect(),
        inputs_stamp,
        grammar_stamp,
    })
}

/// Answers one `lexicon` request for grammar slot `slot_idx`.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &LexiconRequest,
    bounds: &Bounds,
) -> Result<LexiconAnswer, ErrorBody> {
    let lexicon = session.lexicon_of(slot_idx).map_err(unavailable)?;
    let document = parse_document(read_document(request)?)?;
    replace(
        session,
        slot_idx,
        lexicon,
        document,
        request.expected_revision.clone(),
        bounds,
    )
}

/// The parser, snapshot, and reconciliation report produced by [`supplied_morpher`].
pub struct SuppliedMorpher {
    pub morpher: std::sync::Arc<pg_parse::Morpher>,
    pub snapshot: std::sync::Arc<pg_lexicon::LexiconSnapshot>,
    pub report: ReconciliationReport,
}

/// Loads a `LexiconDocument` JSON file for a one-shot caller (`batch --lexicon`, `generate --requests --lexicon`), reusing the exact reader, schema checks, and [`SuppliedLexiconRuntime::import_document`] path as the `lexicon` serve op. `grammar_hash` is the grammar's semantic hash (`GrammarSource::semantic_hash`), which decides `exactMatch`; `config` must match `base`. A document with no active root returns `base` unchanged.
pub fn supplied_morpher(
    path: &str,
    grammar: std::sync::Arc<pg_grammar::model::Grammar>,
    grammar_hash: &str,
    config: pg_parse::EngineConfig,
    base: &std::sync::Arc<pg_parse::Morpher>,
) -> Result<SuppliedMorpher, ErrorBody> {
    let document = parse_document(read_file(path)?)?;
    let name = document.grammar_name.clone();
    let expected = lexicon_grammar_name(&grammar).unwrap_or_default();
    let lexicon = SuppliedLexiconRuntime::with_policy(grammar, grammar_hash, config)
        .map_err(unavailable)?
        .sharing_rule_cache_with(std::sync::Arc::clone(base));
    let report = lexicon
        .import_document(document)
        .map_err(|e| import_error(e, &name, &expected))?;
    let snapshot = lexicon.snapshot();
    let morpher = if snapshot.has_roots() {
        lexicon.morpher(&snapshot)
    } else {
        std::sync::Arc::clone(base)
    };
    Ok(SuppliedMorpher {
        morpher,
        snapshot,
        report,
    })
}
