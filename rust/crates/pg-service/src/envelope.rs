//! The request and response envelope: ids, the `op` tag, refusals, limits and the cancel token.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ops::parse::{ParseAnswer, ParseRequest};

/// The contract's `schema` id.
pub const SCHEMA: &str = "pangloss.serve";
/// The contract's one `schemaVersion`. A new op, optional field, enum value or error code does not bump it; a removed,
/// renamed, retyped or re-meant field does.
pub const SCHEMA_VERSION: u32 = 4;

/// One request: an `id` the answer echoes, then exactly one op with its own fields. An unknown field is a `bad_request`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Request {
    /// Echoed on the answer; the handle for any later cancel.
    pub id: String,
    /// The contract version the caller was written against. Absent means current; greater than the server's is
    /// `unsupported_version`.
    #[serde(default)]
    pub schema_version: Option<u32>,
    #[serde(flatten)]
    pub op: Op,
}

/// The ops, tagged by `op`.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    Parse(ParseRequest),
}

impl Op {
    /// The `op` tag of every variant, which is `ready.capabilities` from this crate. A test checks it against the schema.
    pub const NAMES: &'static [&'static str] = &["parse"];
}

impl Request {
    /// Reads one request line. `Err` is the answer to send: a line that is not JSON, not an object, has no string `id`,
    /// names an op this crate does not own, claims a newer contract, or carries a field the op does not take.
    pub fn from_line(line: &str) -> Result<Self, Box<Response>> {
        let value: Value = serde_json::from_str(line)
            .map_err(|e| refusal(None, ErrorCode::MalformedJson, e.to_string()))?;
        Self::from_value(value)
    }

    /// [`Request::from_line`] for a line already read as JSON.
    pub fn from_value(value: Value) -> Result<Self, Box<Response>> {
        let Value::Object(object) = &value else {
            return Err(refusal(
                None,
                ErrorCode::BadRequest,
                "request must be a JSON object",
            ));
        };
        let id = match object.get("id") {
            Some(Value::String(id)) => id.clone(),
            Some(_) => {
                return Err(refusal(
                    None,
                    ErrorCode::BadRequest,
                    "\"id\" must be a string",
                ))
            }
            None => return Err(refusal(None, ErrorCode::BadRequest, "\"id\" is required")),
        };
        let with_id = |code, message: String| refusal(Some(id.clone()), code, message);
        match object.get("op") {
            Some(Value::String(op)) if Op::NAMES.contains(&op.as_str()) => {}
            Some(Value::String(op)) => {
                return Err(with_id(ErrorCode::UnknownOp, format!("unknown op: {op}")))
            }
            _ => {
                return Err(with_id(
                    ErrorCode::BadRequest,
                    "\"op\" must be a string".to_string(),
                ))
            }
        }
        if let Some(version) = object.get("schemaVersion") {
            match version.as_u64() {
                Some(v) if v > u64::from(SCHEMA_VERSION) => {
                    return Err(with_id(
                        ErrorCode::UnsupportedVersion,
                        format!("schemaVersion {v} is newer than this server's {SCHEMA_VERSION}"),
                    ))
                }
                Some(_) => {}
                None => {
                    return Err(with_id(
                        ErrorCode::BadRequest,
                        "\"schemaVersion\" must be a non-negative integer".to_string(),
                    ))
                }
            }
        }
        let request =
            serde_path_to_error::deserialize::<_, Request>(value.clone()).map_err(|e| {
                with_id(
                    ErrorCode::BadRequest,
                    op_field_message(&value).unwrap_or_else(|| field_message(&e)),
                )
            })?;
        match &request.op {
            Op::Parse(parse) => parse
                .validate()
                .map_err(|message| with_id(ErrorCode::BadRequest, message))?,
        }
        Ok(request)
    }
}

/// The op's own field error, with the field named: a flattened tagged enum loses the path, the op's struct alone keeps it.
fn op_field_message(value: &Value) -> Option<String> {
    let mut fields = value.as_object()?.clone();
    let op = fields.get("op")?.as_str()?.to_string();
    for key in ["id", "schemaVersion", "op"] {
        fields.remove(key);
    }
    let fields = Value::Object(fields);
    match op.as_str() {
        "parse" => serde_path_to_error::deserialize::<_, ParseRequest>(fields)
            .err()
            .map(|e| field_message(&e)),
        _ => None,
    }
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
    /// The request was refused or the op failed.
    Error(ErrorBody),
    /// The answer to the transport's `shutdown`; the process exits after it.
    Bye(Bye),
}

/// A finished answer: the request's `id`, then the op's own fields tagged by `op`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Answer {
    pub id: String,
    #[serde(flatten)]
    pub body: AnswerBody,
}

/// The op's result, tagged by `op`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum AnswerBody {
    Parse(ParseAnswer),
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

impl ErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            id: None,
            code,
            message: message.into(),
            hint: None,
            detail: None,
        }
    }

    pub fn with_id(mut self, id: String) -> Self {
        self.id = Some(id);
        self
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
    /// The op failed; the server keeps running.
    Internal,
}

/// Per-word bounds. On a [`Session`](crate::Session) they are the ceilings the adapter's flags set; every field is
/// optional and absent means that bound is off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    /// Parser work steps per word.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_steps: Option<u64>,
    /// Wall-clock milliseconds per word.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u64>,
    /// Retained memory per word, in MiB.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mem_mib: Option<u64>,
}

/// A flag the host trips to say the work behind a request is no longer wanted. Clones share the flag.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// What the caller supplies per call besides the request.
#[derive(Debug, Clone, Copy)]
pub struct CallCtx<'a> {
    pub cancel: &'a CancelToken,
}
