//! `textPolicy`: inspect, set, clear, validate, or losslessly patch Layer 3 (`workspace`) of the session's `pangloss-text-policy/v1` policy.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::word_lists::{read_text_or_oversized, read_text_with_limit};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::text_policy::parse::{error_body_to_validation, validate_text_policy};
pub use crate::text_policy::patch::{NonWordRuleKey, PolicyListField, TextPolicyEdit};
use crate::text_policy::{
    EffectiveTextPolicy, TextPolicyDelta, TextPolicyProvenance, TextPolicyValidationError,
    MAX_TEXT_POLICY_BYTES, TEXT_POLICY_FORMAT,
};

const VERSION: u32 = 1;

impl ServiceOp for TextPolicyRequest {
    const NAME: &'static str = "textPolicy";
    const PANIC_MESSAGE: &'static str = "text policy evaluation panicked; see stderr";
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
    Validate,
    /// Read-only lossless comment-preserving patch returning `patchedDocument` (or `removed: true`) without mutating session state.
    Patch,
}

/// A `textPolicy` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TextPolicyRequest {
    /// `"get"`, `"set"`, `"clear"`, `"validate"`, or `"patch"`; defaults to `"set"` when `document` or `path` is sent, else `"get"`.
    #[serde(default)]
    pub mode: Option<TextPolicyMode>,
    /// Inline `pangloss-text-policy/v1` TOML document (at most 256 KiB).
    #[serde(default)]
    pub document: Option<String>,
    /// Path to a UTF-8 `pangloss-text-policy/v1` TOML file (at most 256 KiB).
    #[serde(default)]
    pub path: Option<String>,
    /// Language tag used only in `mode: "patch"`: required when `document`/`path` is omitted or blank; must match document `language` when both are sent.
    #[serde(default)]
    pub language: Option<String>,
    /// Atomic edits applied in order in `mode: "patch"`; rejected on other modes.
    #[serde(default)]
    pub edits: Option<Vec<TextPolicyEdit>>,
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
            TextPolicyMode::Get
                if self.document.is_some()
                    || self.path.is_some()
                    || self.language.is_some()
                    || self.edits.is_some() =>
            {
                Err(
                    "mode \"get\" does not accept \"document\", \"path\", \"language\", or \"edits\""
                        .to_string(),
                )
            }
            TextPolicyMode::Clear
                if self.document.is_some()
                    || self.path.is_some()
                    || self.language.is_some()
                    || self.edits.is_some() =>
            {
                Err(
                    "mode \"clear\" does not accept \"document\", \"path\", \"language\", or \"edits\""
                        .to_string(),
                )
            }
            TextPolicyMode::Set => {
                if self.language.is_some() || self.edits.is_some() {
                    return Err(
                        "mode \"set\" does not accept \"language\" or \"edits\"".to_string()
                    );
                }
                if self.document.is_none() && self.path.is_none() {
                    return Err("mode \"set\" requires \"document\" or \"path\"".to_string());
                }
                Ok(())
            }
            TextPolicyMode::Validate => {
                if self.language.is_some() || self.edits.is_some() {
                    return Err(
                        "mode \"validate\" does not accept \"language\" or \"edits\"".to_string(),
                    );
                }
                if self.document.is_none() && self.path.is_none() {
                    return Err("mode \"validate\" requires \"document\" or \"path\"".to_string());
                }
                Ok(())
            }
            TextPolicyMode::Patch => {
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
    /// Present only for `mode: "validate"`: `true` when the document is valid and merges cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    /// Present only for `mode: "validate"`: validation errors (empty when `ok` is `true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<Vec<TextPolicyValidationError>>,
    /// Present only for `mode: "validate"` when `ok` is `true`: the effective merged policy `set` would produce.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_policy: Option<EffectiveTextPolicy>,
    /// Present only for `mode: "patch"` when `removed` is not `true`: the updated `pangloss-text-policy/v1` TOML text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patched_document: Option<String>,
    /// Present only for `mode: "patch"`: `true` when the document became bare (only `format`, optional `language`, empty tables, and no comments).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<bool>,
    /// Present only for `mode: "patch"`: `true` when the patched text differs from the input (or a fresh doc was created / non-bare doc removed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_changed: Option<bool>,
}

/// The `interfaces.serveOps.textPolicy` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": false,
        "serveOnly": false,
        "request": TextPolicyRequest::REQUEST_FIELDS,
        "modes": ["get", "set", "clear", "validate", "patch"],
        "documentFormat": TEXT_POLICY_FORMAT,
        "answer": [
            "policy",
            "provenance",
            "sourceSha256",
            "hasPgpackBaseline",
            "hasWorkspaceOverride",
            "changed",
            "inputsStamp",
            "ok",
            "errors",
            "effectivePolicy",
            "patchedDocument",
            "removed",
            "documentChanged",
        ],
        "errors": TextPolicyRequest::ERROR_CODES,
        "limits": {"documentBytes": MAX_TEXT_POLICY_BYTES},
    })
}

fn infer_merge_error_key(message: &str) -> Option<String> {
    if message.contains("duplicate equivalence") {
        return Some("normalization.equivalences".to_string());
    }
    let start = message.find('"')? + 1;
    let end = start + message[start..].find('"')?;
    Some(message[start..end].to_string())
}

fn validate_candidate(
    session: &Session,
    request: &TextPolicyRequest,
) -> Result<
    (
        bool,
        Vec<TextPolicyValidationError>,
        Option<EffectiveTextPolicy>,
    ),
    ErrorBody,
> {
    let text = match (&request.document, &request.path) {
        (Some(doc), None) => doc.clone(),
        (None, Some(path)) => {
            let Some(text) =
                read_text_or_oversized("text policy", path, MAX_TEXT_POLICY_BYTES as u64)?
            else {
                return Ok((
                    false,
                    vec![TextPolicyValidationError {
                        message: "text policy exceeds the maximum allowed byte limit".to_string(),
                        line: None,
                        column: None,
                        key: None,
                    }],
                    None,
                ));
            };
            text
        }
        _ => unreachable!("validate ensures exactly one of document or path"),
    };

    let parsed = validate_text_policy(&text);
    let mut errors = parsed.errors;

    if let Err(err) = session.validate_text_policy_language(&parsed.delta) {
        let mut item = error_body_to_validation(err, Some("language".to_string()));
        if let Some((line, column)) = parsed.language_pos {
            item.line = Some(line);
            item.column = Some(column);
        }
        errors.push(item);
    }

    let effective_policy = match session.overlay.preview_workspace_text_policy(&parsed.delta) {
        Ok(snapshot) => Some(snapshot.effective),
        Err(err) => {
            let key = infer_merge_error_key(&err.message);
            errors.push(error_body_to_validation(err, key));
            None
        }
    };

    if errors.is_empty() {
        Ok((true, errors, effective_policy))
    } else {
        Ok((false, errors, None))
    }
}

/// Answers one `textPolicy` request.
pub(crate) fn run(
    session: &Session,
    request: &TextPolicyRequest,
    bounds: &Bounds,
) -> Result<TextPolicyAnswer, ErrorBody> {
    if request.resolved_mode() == TextPolicyMode::Patch {
        let loaded = match (&request.document, &request.path) {
            (Some(doc), None) => Some(doc.clone()),
            (None, Some(path)) => Some(read_text_with_limit(
                "text policy",
                path,
                MAX_TEXT_POLICY_BYTES as u64,
            )?),
            (None, None) => None,
            (Some(_), Some(_)) => unreachable!("validate ensures at most one of document or path"),
        };
        let edits = request.edits.as_deref().unwrap_or(&[]);
        let patched = crate::text_policy::patch::patch_text_policy(
            loaded.as_deref(),
            request.language.as_deref(),
            edits,
        )?;
        let snapshot = session.text_policy();
        let inputs_stamp = session.inputs_stamp(
            bounds.marks(),
            bounds.lists(),
            &session.lexicon_content_hash(),
            snapshot.stamp_sha256.as_deref(),
        );
        return Ok(TextPolicyAnswer {
            policy: snapshot.effective.clone(),
            provenance: snapshot.provenance.clone(),
            source_sha256: snapshot.source_sha256.clone(),
            has_pgpack_baseline: snapshot.has_pgpack_baseline,
            has_workspace_override: snapshot.has_workspace_override,
            changed: false,
            inputs_stamp,
            ok: None,
            errors: None,
            effective_policy: None,
            patched_document: patched.text,
            removed: Some(patched.removed),
            document_changed: Some(patched.document_changed),
        });
    }

    let (snapshot, changed, ok, errors, effective_policy) = match request.resolved_mode() {
        TextPolicyMode::Get => (session.text_policy(), false, None, None, None),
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
            (after, changed, None, None, None)
        }
        TextPolicyMode::Clear => {
            let (before, after) = session.clear_workspace_text_policy()?;
            let changed = before.source_sha256 != after.source_sha256
                || before.provenance != after.provenance
                || before.has_workspace_override != after.has_workspace_override;
            (after, changed, None, None, None)
        }
        TextPolicyMode::Validate => {
            let (ok, errors, effective_policy) = validate_candidate(session, request)?;
            (
                session.text_policy(),
                false,
                Some(ok),
                Some(errors),
                effective_policy,
            )
        }
        TextPolicyMode::Patch => unreachable!("handled above"),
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
        ok,
        errors,
        effective_policy,
        patched_document: None,
        removed: None,
        document_changed: None,
    })
}
