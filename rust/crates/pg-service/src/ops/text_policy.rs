//! `textPolicy`: inspect, set, or clear Layer 3 (`workspace`) of the session's `pangloss-text-policy/v1` policy.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::word_lists::read_text_with_limit;
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::text_policy::{
    EffectiveTextPolicy, TextPolicyDelta, TextPolicyProvenance, MAX_TEXT_POLICY_BYTES,
    TEXT_POLICY_FORMAT,
};

const VERSION: u32 = 1;

impl ServiceOp for TextPolicyRequest {
    const NAME: &'static str = "textPolicy";
    const PANIC_MESSAGE: &'static str = "text policy evaluation panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &["mode", "document", "path"];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        run(session, &self, bounds).map(|answer| (0, AnswerBody::TextPolicy(Box::new(answer))))
    }
}

/// Operation mode for `textPolicy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum TextPolicyMode {
    Get,
    Set,
    Clear,
}

/// A `textPolicy` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextPolicyRequest {
    /// `"get"`, `"set"`, or `"clear"`; defaults to `"set"` when `document` or `path` is sent, else `"get"`.
    #[serde(default)]
    pub mode: Option<TextPolicyMode>,
    /// Inline `pangloss-text-policy/v1` TOML document (at most 256 KiB).
    #[serde(default)]
    pub document: Option<String>,
    /// Path to a UTF-8 `pangloss-text-policy/v1` TOML file (at most 256 KiB).
    #[serde(default)]
    pub path: Option<String>,
}

impl TextPolicyRequest {
    fn resolved_mode(&self) -> TextPolicyMode {
        self.mode.unwrap_or_else(|| {
            if self.document.is_some() || self.path.is_some() {
                TextPolicyMode::Set
            } else {
                TextPolicyMode::Get
            }
        })
    }
}

impl OpRequest for TextPolicyRequest {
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
            TextPolicyMode::Get if self.document.is_some() || self.path.is_some() => {
                Err("mode \"get\" does not accept \"document\" or \"path\"".to_string())
            }
            TextPolicyMode::Clear if self.document.is_some() || self.path.is_some() => {
                Err("mode \"clear\" does not accept \"document\" or \"path\"".to_string())
            }
            TextPolicyMode::Set if self.document.is_none() && self.path.is_none() => {
                Err("mode \"set\" requires \"document\" or \"path\"".to_string())
            }
            _ => Ok(()),
        }
    }
}

/// The answer to `textPolicy`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TextPolicyAnswer {
    pub policy: EffectiveTextPolicy,
    pub provenance: TextPolicyProvenance,
    pub source_sha256: String,
    pub has_pgpack_baseline: bool,
    pub has_workspace_override: bool,
    pub changed: bool,
    pub inputs_stamp: String,
}

/// The `interfaces.serveOps.textPolicy` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": false,
        "request": TextPolicyRequest::REQUEST_FIELDS,
        "modes": ["get", "set", "clear"],
        "documentFormat": TEXT_POLICY_FORMAT,
        "answer": [
            "policy",
            "provenance",
            "sourceSha256",
            "hasPgpackBaseline",
            "hasWorkspaceOverride",
            "changed",
            "inputsStamp",
        ],
        "errors": TextPolicyRequest::ERROR_CODES,
        "limits": {"documentBytes": MAX_TEXT_POLICY_BYTES},
    })
}

/// Answers one `textPolicy` request.
pub(crate) fn run(
    session: &Session,
    request: &TextPolicyRequest,
    bounds: &Bounds,
) -> Result<TextPolicyAnswer, ErrorBody> {
    let (snapshot, changed) = match request.resolved_mode() {
        TextPolicyMode::Get => (session.text_policy(), false),
        TextPolicyMode::Set => {
            let text = match (&request.document, &request.path) {
                (Some(doc), None) => doc.clone(),
                (None, Some(path)) => {
                    read_text_with_limit("text policy", path, MAX_TEXT_POLICY_BYTES as u64)?
                }
                _ => unreachable!("validate ensures exactly one of document or path"),
            };
            let delta = TextPolicyDelta::from_text(&text)?;
            let (before, after) = session.set_workspace_text_policy(delta)?;
            let changed = before.source_sha256 != after.source_sha256
                || before.provenance != after.provenance
                || before.has_workspace_override != after.has_workspace_override;
            (after, changed)
        }
        TextPolicyMode::Clear => {
            let (before, after) = session.clear_workspace_text_policy()?;
            let changed = before.source_sha256 != after.source_sha256
                || before.provenance != after.provenance
                || before.has_workspace_override != after.has_workspace_override;
            (after, changed)
        }
    };

    let inputs_stamp = session.inputs_stamp(
        bounds.marks(),
        bounds.lists(),
        &session.lexicon_content_hash(),
        snapshot.stamp_sha256.as_deref(),
    );

    Ok(TextPolicyAnswer {
        policy: snapshot.effective.clone(),
        provenance: snapshot.provenance.clone(),
        source_sha256: snapshot.source_sha256.clone(),
        has_pgpack_baseline: snapshot.has_pgpack_baseline,
        has_workspace_override: snapshot.has_workspace_override,
        changed,
        inputs_stamp,
    })
}
