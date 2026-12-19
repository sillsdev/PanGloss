//! The request and response envelope: ids, the `op` tag, refusals, limits and the cancel token.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bounds::CancelState;
use crate::ops::check::{CheckAnswer, CheckRequest};
use crate::ops::classify::{ClassifyAnswer, ClassifyRequest};
use crate::ops::document_stats::{DocumentStatsAnswer, DocumentStatsRequest};
use crate::ops::effects::{EffectsAnswer, EffectsRequest};
use crate::ops::generate::{GenerateAnswer, GenerateRequest};
use crate::ops::inventory::{InventoryAnswer, InventoryRequest};
#[cfg(feature = "keyboard")]
use crate::ops::keyboard::{KeyboardCostTableAnswer, KeyboardCostTableRequest};
use crate::ops::lexicon::{LexiconAnswer, LexiconRequest};
use crate::ops::lexicon_search::{LexiconSearchAnswer, LexiconSearchRequest};
use crate::ops::match_::{MatchAnswer, MatchRequest};
use crate::ops::morpheme_stats::{MorphemeStatsAnswer, MorphemeStatsRequest};
use crate::ops::parse::{ParseAnswer, ParseRequest};
#[cfg(feature = "screen")]
use crate::ops::screen::{ScreenAnswer, ScreenRequest};
use crate::ops::segment::{SegmentAnswer, SegmentRequest};
use crate::ops::stems::{StemsBody, StemsRequest};
use crate::ops::suggest::{SuggestAnswer, SuggestRequest};
use crate::ops::templates::{TemplatesAnswer, TemplatesRequest};
use crate::ops::text_policy::{TextPolicyAnswer, TextPolicyRequest};
use crate::ops::word_lists::{WordListsAnswer, WordListsRequest};

/// The contract's `schema` id.
pub const SCHEMA: &str = "pangloss.serve";
/// The contract's one `schemaVersion`. A new op, optional field, enum value or error code does not bump it; a removed,
/// renamed, retyped or re-meant field does.
pub const SCHEMA_VERSION: u32 = 4;

/// One request: an `id` the answer echoes, then exactly one op with its own fields. An unknown field is a `bad_request`.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", serde(rename_all = "camelCase"))]
pub struct Request {
    /// Echoed on the answer; the handle for any later cancel. Not empty.
    pub id: String,
    /// The contract version the caller was written against. Absent means current; greater than the server's is
    /// `unsupported_version`.
    pub schema_version: Option<u32>,
    /// Most work steps this request may use; at most the op's ceiling (the session's `ready.limits.workSteps`, for `generate` its own cap).
    pub max_work: Option<u64>,
    /// Longest wall clock in milliseconds this request may take, at most 600000; 0 means the server's default.
    pub word_timeout_ms: Option<u64>,
    /// Most retained memory in MiB this request may use, at most the session's `ready.limits.memMib`.
    pub max_mem_mib: Option<u64>,
    #[cfg_attr(feature = "schema", serde(flatten))]
    pub op: Op,
}

/// The ops, tagged by `op`.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", serde(tag = "op", rename_all = "camelCase"))]
pub enum Op {
    Parse(ParseRequest),
    Generate(GenerateRequest),
    Inventory(InventoryRequest),
    Match(MatchRequest),
    Effects(EffectsRequest),
    Segment(SegmentRequest),
    Check(CheckRequest),
    Classify(ClassifyRequest),
    Suggest(SuggestRequest),
    Templates(TemplatesRequest),
    Stems(StemsRequest),
    Lexicon(LexiconRequest),
    LexiconSearch(LexiconSearchRequest),
    WordLists(WordListsRequest),
    TextPolicy(TextPolicyRequest),
    MorphemeStats(MorphemeStatsRequest),
    DocumentStats(DocumentStatsRequest),
    Cancel(CancelRequest),
    #[cfg(feature = "screen")]
    Screen(ScreenRequest),
    #[cfg(feature = "keyboard")]
    KeyboardCostTable(KeyboardCostTableRequest),
}

/// `cancel`: stop the request named `target`. A cancel is answered at once and the stop is the target's own answer.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CancelRequest {
    /// The `id` of the request to stop. A request that has not started yet is stopped as it starts.
    pub target: String,
}

impl OpRequest for CancelRequest {
    fn validate(&self) -> Result<(), String> {
        if self.target.is_empty() {
            return Err("\"target\" must not be empty".to_string());
        }
        Ok(())
    }
}

/// The answer to `cancel`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CancelAnswer {
    pub target: String,
    /// Whether the target was running, not started or already answered.
    pub state: CancelState,
}

/// A request struct: serde reads it, then `validate` runs.
pub trait OpRequest: serde::de::DeserializeOwned {
    fn validate(&self) -> Result<(), String>;
}

fn read<T: OpRequest>(fields: Value) -> Result<T, String> {
    let request: T = serde_path_to_error::deserialize(fields).map_err(|e| field_message(&e))?;
    request.validate()?;
    Ok(request)
}

impl Op {
    /// The `op` tag of every variant this build has, which is `ready.capabilities` from this crate. A test checks it against the schema.
    pub const NAMES: &'static [&'static str] = &[
        "parse",
        "generate",
        "inventory",
        "match",
        "effects",
        "segment",
        "check",
        "classify",
        "suggest",
        "templates",
        "stems",
        "lexicon",
        "lexiconSearch",
        "wordLists",
        "textPolicy",
        "morphemeStats",
        "documentStats",
        "cancel",
        #[cfg(feature = "screen")]
        "screen",
        #[cfg(feature = "keyboard")]
        "keyboardCostTable",
    ];

    /// What an `internal` error says when this op panics.
    pub(crate) fn panic_message(&self) -> &'static str {
        match self {
            Self::Parse(_) => crate::ops::parse::PANICKED,
            Self::Generate(_) => "generator panicked; see stderr",
            Self::Inventory(_) => "inventory panicked; see stderr",
            Self::Match(_) => "matcher panicked; see stderr",
            Self::Effects(_) => "effects scan panicked; see stderr",
            Self::Segment(_) => "segmenter panicked; see stderr",
            Self::Check(_) => "checker panicked; see stderr",
            Self::Classify(_) => "classifier panicked; see stderr",
            Self::Suggest(_) => "suggester panicked; see stderr",
            Self::Templates(_) => "templates panicked; see stderr",
            Self::Stems(_) => "stem proposer panicked; see stderr",
            Self::Lexicon(_) => "lexicon replacement panicked; see stderr",
            Self::LexiconSearch(_) => "lexicon search panicked; see stderr",
            Self::WordLists(_) => "word lists replacement panicked; see stderr",
            Self::TextPolicy(_) => "text policy evaluation panicked; see stderr",
            Self::MorphemeStats(_) => "morpheme stats loading panicked; see stderr",
            Self::DocumentStats(_) => "document stats update panicked; see stderr",
            Self::Cancel(_) => "cancel panicked; see stderr",
            #[cfg(feature = "screen")]
            Self::Screen(_) => "screen panicked; see stderr",
            #[cfg(feature = "keyboard")]
            Self::KeyboardCostTable(_) => "keyboard cost table builder panicked; see stderr",
        }
    }

    /// The most work steps a request's `limits.workSteps` may name for this op; `None` is no ceiling beyond the session's.
    pub(crate) fn work_ceiling(&self) -> Option<u64> {
        match self {
            Self::Generate(_) => Some(crate::ops::generate::DEFAULT_GENERATION_WORK_CAP as u64),
            _ => None,
        }
    }

    /// Reads one op's fields; `Err` is the `bad_request` message.
    fn from_fields(name: &str, fields: Value) -> Result<Self, String> {
        Ok(match name {
            "parse" => Self::Parse(read(fields)?),
            "generate" => Self::Generate(read(fields)?),
            "inventory" => Self::Inventory(read(fields)?),
            "match" => Self::Match(read(fields)?),
            "effects" => Self::Effects(read(fields)?),
            "segment" => Self::Segment(read(fields)?),
            "check" => Self::Check(read(fields)?),
            "classify" => Self::Classify(read(fields)?),
            "suggest" => Self::Suggest(read(fields)?),
            "templates" => Self::Templates(read(fields)?),
            "stems" => Self::Stems(read(fields)?),
            "lexicon" => Self::Lexicon(read(fields)?),
            "lexiconSearch" => Self::LexiconSearch(read(fields)?),
            "wordLists" => Self::WordLists(read(fields)?),
            "textPolicy" => Self::TextPolicy(read(fields)?),
            "morphemeStats" => Self::MorphemeStats(read(fields)?),
            "documentStats" => Self::DocumentStats(read(fields)?),
            "cancel" => Self::Cancel(read(fields)?),
            #[cfg(feature = "screen")]
            "screen" => Self::Screen(read(fields)?),
            #[cfg(feature = "keyboard")]
            "keyboardCostTable" => Self::KeyboardCostTable(read(fields)?),
            other => unreachable!("{other} is not in Op::NAMES"),
        })
    }
}

impl Request {
    /// Reads one request line. `Err` is the answer to send: a line that is not JSON, not an object, names an op this
    /// crate does not own, claims a newer contract, has no usable string `id`, or carries a field the op does not take.
    /// When one request has several faults the answer is the first of: `unsupported_version`, `unknown_op`,
    /// `bad_request`.
    pub fn from_line(line: &str) -> Result<Self, Box<Response>> {
        let value: Value = serde_json::from_str(line)
            .map_err(|e| refusal(None, ErrorCode::MalformedJson, e.to_string()))?;
        Self::from_value(value)
    }

    /// The `id` of a request line, for a transport command the core does not own (`shutdown`). `Err` is the answer to
    /// send when the line is not JSON, not an object or has no usable `id`.
    pub fn id_of_line(line: &str) -> Result<String, Box<Response>> {
        let value: Value = serde_json::from_str(line)
            .map_err(|e| refusal(None, ErrorCode::MalformedJson, e.to_string()))?;
        let Value::Object(object) = &value else {
            return Err(refusal(
                None,
                ErrorCode::BadRequest,
                "request must be a JSON object",
            ));
        };
        id_of(object).map_err(|message| refusal(None, ErrorCode::BadRequest, message))
    }

    /// [`Request::from_line`] for a line already read as JSON.
    pub fn from_value(value: Value) -> Result<Self, Box<Response>> {
        let Value::Object(mut object) = value else {
            return Err(refusal(
                None,
                ErrorCode::BadRequest,
                "request must be a JSON object",
            ));
        };
        let echo = id_of(&object).ok();
        if let Some(v) = object.get("schemaVersion").and_then(Value::as_u64) {
            if v > u64::from(SCHEMA_VERSION) {
                return Err(refusal(
                    echo,
                    ErrorCode::UnsupportedVersion,
                    format!("schemaVersion {v} is newer than this server's {SCHEMA_VERSION}"),
                ));
            }
        }
        let Some(id) = echo else {
            let message = id_of(&object).expect_err("an unusable id has a message");
            return Err(refusal(None, ErrorCode::BadRequest, message));
        };
        let with_id = |code, message: String| refusal(Some(id.clone()), code, message);
        let name = match object.get("op") {
            Some(Value::String(op)) if Op::NAMES.contains(&op.as_str()) => op.clone(),
            Some(Value::String(op)) => {
                return Err(with_id(ErrorCode::UnknownOp, format!("unknown op: {op}")))
            }
            _ => {
                return Err(with_id(
                    ErrorCode::BadRequest,
                    "\"op\" must be a string".to_string(),
                ))
            }
        };
        let schema_version = match object.get("schemaVersion") {
            None => None,
            Some(version) => match version.as_u64().and_then(|v| u32::try_from(v).ok()) {
                Some(v) => Some(v),
                None => {
                    return Err(with_id(
                        ErrorCode::BadRequest,
                        "\"schemaVersion\" must be a non-negative integer".to_string(),
                    ))
                }
            },
        };
        for key in ["id", "schemaVersion", "op"] {
            object.remove(key);
        }
        let bounds = bound_fields(&mut object).map_err(|m| with_id(ErrorCode::BadRequest, m))?;
        let op = Op::from_fields(&name, Value::Object(object))
            .map_err(|message| with_id(ErrorCode::BadRequest, message))?;
        Ok(Request {
            id,
            schema_version,
            max_work: bounds.work_steps,
            word_timeout_ms: bounds.time_ms,
            max_mem_mib: bounds.mem_mib,
            op,
        })
    }
}

/// The request's `id`: a string, not empty.
fn id_of(object: &serde_json::Map<String, Value>) -> Result<String, &'static str> {
    match object.get("id") {
        Some(Value::String(id)) if !id.is_empty() => Ok(id.clone()),
        Some(Value::String(_)) => Err("\"id\" must not be empty"),
        Some(_) => Err("\"id\" must be a string"),
        None => Err("\"id\" is required"),
    }
}

/// An op's own request fields followed by the envelope's three bounds, as `describe` lists them.
pub fn with_bounds<'a>(own: &[&'a str]) -> Vec<&'a str> {
    own.iter()
        .copied()
        .chain(["maxWork", "wordTimeoutMs", "maxMemMib"])
        .collect()
}

/// Takes the envelope bounds out of a request object; `null` counts as absent. `Err` is the `bad_request` message.
pub fn bound_fields(object: &mut serde_json::Map<String, Value>) -> Result<Limits, String> {
    let mut take = |name: &str| -> Result<Option<u64>, String> {
        match object.remove(name) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value.as_u64().map(Some).ok_or_else(|| {
                format!("\"{name}\": invalid type: expected a non-negative integer")
            }),
        }
    };
    Ok(Limits {
        work_steps: take("maxWork")?,
        time_ms: take("wordTimeoutMs")?,
        mem_mib: take("maxMemMib")?,
    })
}

/// `"field": what is wrong`, or just what is wrong when the path is the whole request.
fn field_message(error: &serde_path_to_error::Error<serde_json::Error>) -> String {
    let path = error.path().to_string();
    let inner = error.inner().to_string();
    // serde_json appends " at line N column M" to a message about a parsed value; the value here was already parsed.
    let inner = inner.split(" at line ").next().unwrap_or(&inner);
    if path == "." {
        inner.to_string()
    } else {
        format!("\"{path}\": {inner}")
    }
}

fn refusal(id: Option<String>, code: ErrorCode, message: impl Into<String>) -> Box<Response> {
    Box::new(Response::Error(ErrorBody {
        id,
        ..ErrorBody::new(code, message)
    }))
}

/// One line the server writes after `ready`, tagged by `type`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Response {
    /// The op ran, to a finished answer or an honest non-answer.
    Result(Answer),
    /// A first answer to a request that asked for one (`suggest` with `firstAnswerMs`); the request's final `result` or `error`, with the same `id`, follows. Never sent unless the request asked.
    Partial(Answer),
    /// The request was refused or the op failed.
    Error(ErrorBody),
    /// The answer to the transport's `shutdown`; the process exits after it.
    Bye(Bye),
}

/// A finished answer: the request's `id`, the identity it was computed under, then the op's own fields tagged by `op`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    pub id: String,
    /// The grammar that answered: `ready.grammarId`. Absent from `generate --requests` rows, which have no session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grammar_id: Option<String>,
    /// The effective options that answered: `ready.configHash`. Absent where `grammarId` is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_hash: Option<String>,
    #[serde(flatten)]
    pub body: AnswerBody,
}

/// The op's result, tagged by `op`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum AnswerBody {
    Parse(ParseAnswer),
    Generate(GenerateAnswer),
    Inventory(InventoryAnswer),
    Match(MatchAnswer),
    Effects(EffectsAnswer),
    Segment(SegmentAnswer),
    Check(CheckAnswer),
    Classify(ClassifyAnswer),
    Suggest(SuggestAnswer),
    Templates(TemplatesAnswer),
    Stems(StemsBody),
    Lexicon(LexiconAnswer),
    LexiconSearch(Box<LexiconSearchAnswer>),
    WordLists(WordListsAnswer),
    TextPolicy(Box<TextPolicyAnswer>),
    MorphemeStats(MorphemeStatsAnswer),
    DocumentStats(Box<DocumentStatsAnswer>),
    Cancel(CancelAnswer),
    #[cfg(feature = "screen")]
    Screen(ScreenAnswer),
    #[cfg(feature = "keyboard")]
    KeyboardCostTable(Box<KeyboardCostTableAnswer>),
}

/// The transport's goodbye.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Bye {
    pub id: String,
}

/// A refusal or a failure. A stopped but honest run is a `result`, never this.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ErrorBody {
    /// The request's `id`; `null` when the line carried no usable one.
    pub id: Option<String>,
    /// Branch on this, never on `message`.
    pub code: ErrorCode,
    pub message: String,
    /// What to do about it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// The members only this `code` carries (a pattern error's `offset`, a request's `words`), written beside `code`.
    /// The table in `docs/formats/serve-protocol.md` names them per code.
    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty")]
    pub fields: serde_json::Map<String, Value>,
}

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            id: None,
            code,
            message: message.into(),
            hint: None,
            fields: serde_json::Map::new(),
        }
    }

    /// Adds one code-specific member.
    pub fn with_field(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.fields.insert(key.to_string(), value.into());
        self
    }

    pub fn with_id(mut self, id: String) -> Self {
        self.id = Some(id);
        self
    }
}

impl ErrorCode {
    /// The code as it is written on the wire.
    pub fn wire(self) -> String {
        match serde_json::to_value(self) {
            Ok(Value::String(code)) => code,
            _ => unreachable!("an error code serializes to a string"),
        }
    }
}

/// The closed set of error codes; one table with `docs/formats/error.md`. Adding a code is additive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The line is not JSON.
    MalformedJson,
    /// The line is longer than the transport accepts.
    RequestTooLarge,
    /// Valid JSON that is not a valid request: a missing or mistyped field, an unknown field, conflicting fields.
    BadRequest,
    /// The `op` names nothing this server answers.
    UnknownOp,
    /// `schemaVersion` is newer than the server's.
    UnsupportedVersion,
    /// An answer could not be rendered.
    RenderFailed,
    /// `match`: the pattern text does not parse.
    PatternParse,
    /// `match`: the pattern names a natural class the grammar lacks.
    UnknownNaturalClass,
    /// `match`: the pattern names a phonological feature the grammar lacks.
    UnknownFeature,
    /// `match`: the pattern uses a construct the matcher does not serve yet.
    UnsupportedConstruct,
    /// `match`: the pattern has a `+` and the request names no boundary marker.
    BoundaryNeedsMarkedInput,
    /// `match`: a boundary marker is not a boundary character of the surface table.
    UnknownBoundaryMarker,
    /// `match`, `screen`: more words than the request's limit.
    TooManyWords,
    /// `match`: the `wordsFile` cannot be read.
    WordsFileUnreadable,
    /// `match`: the pattern parsed but cannot be compiled.
    PatternCompileFailed,
    /// `effects`: a form of the morpheme cannot be segmented against its stratum table.
    FormNotSegmentable,
    /// `effects`: no morpheme has that entry and MSA, or the allomorph is not its own.
    UnknownMorpheme,
    /// `generate`, `effects`: the entry and MSA address more than one compiled morpheme.
    AmbiguousIdentity,
    /// `generate`, `effects`: the project carries no authored FieldWorks identity.
    AuthoredIdentityUnavailable,
    /// `generate`: no compiled source entry has that GUID.
    UnknownEntry,
    /// `generate`: no MSA has that GUID.
    UnknownMsa,
    /// `generate`: the MSA belongs to another entry.
    MsaNotOwnedByEntry,
    /// `generate`: the MSA class is not one generation supports.
    UnsupportedMsaClass,
    /// `generate`: `formGuid` on an affix, which has no allomorph choice.
    UnsupportedFormSelection,
    /// `generate`: `formGuid` is not a form of the entry.
    UnknownForm,
    /// `generate`: the nested `request` document's own `schemaVersion` is not 1.
    UnsupportedSchemaVersion,
    /// `stems`, `lexicon`: the grammar cannot hold a lexicon of added stems, so it has no classes to add them in.
    LexiconUnavailable,
    /// `keyboardCostTable`: `layout` names no embedded layout, or `language` no mapped language (`field` says which).
    UnknownKeyboard,
    /// `lexicon`: the `path` cannot be read, or is larger than 16 MiB.
    LexiconUnreadable,
    /// `lexicon`: the document's `schemaVersion` is not the one this server reads (2), or is absent.
    LexiconSchemaUnsupported,
    /// `lexicon`: the document is not JSON, has a field it should not or lacks one, or the lexicon refused it (`reason` names which).
    LexiconInvalid,
    /// `lexicon`: the document's `grammarName` is not the grammar's (`reason` `grammar_name`).
    LexiconGrammarMismatch,
    /// The op failed; the server keeps running.
    Internal,
}

/// Per-word bounds. On a [`Session`](crate::Session) they are the ceilings the adapter's flags set; on a request they
/// narrow those ceilings for that request. Every field is optional; absent means that bound is off (a session) or
/// unchanged (a request).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Limits {
    /// Work steps per word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_steps: Option<u64>,
    /// Wall-clock milliseconds per word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u64>,
    /// Retained memory per word, in MiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_mib: Option<u64>,
}

impl Request {
    /// The request's bounds as one value, `None` when it names none.
    pub fn limits(&self) -> Option<Limits> {
        let named = [self.max_work, self.word_timeout_ms, self.max_mem_mib]
            .iter()
            .any(Option::is_some);
        named.then_some(Limits {
            work_steps: self.max_work,
            time_ms: self.word_timeout_ms,
            mem_mib: self.max_mem_mib,
        })
    }
}

impl Limits {
    /// The ceilings an engine configuration sets: an unbounded work cap, no timeout or no memory cap is an absent bound.
    pub fn of(config: &pg_parse::EngineConfig) -> Self {
        Self {
            work_steps: (config.work_cap != usize::MAX).then_some(config.work_cap as u64),
            time_ms: config.word_timeout.map(|t| t.as_millis() as u64),
            mem_mib: config
                .word_mem_cap
                .map(|bytes| (bytes / (1024 * 1024)) as u64),
        }
    }
}
