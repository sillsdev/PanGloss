//! `constrainBatch`: batched `constrain` queries borrowing one grammar slot for the entire batch.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::ops::constrain::types::{ConstrainAnswer, ConstrainRequest};
use crate::ops::constrain::{bad_request, run_slot_with_work};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

/// Hard upper bound on requests per `constrainBatch` call.
pub const MAX_CONSTRAIN_BATCH_REQUESTS: usize = 1000;

const VERSION: u32 = 1;

const REQUEST_FIELDS: &[&str] = &[
    "requests",
    "language",
    "grammarId",
    "maxWork",
    "wordTimeoutMs",
    "maxMemMib",
];

const ERROR_CODES: &[&str] = &["bad_request", "internal"];

const REASONS: &[&str] = &[
    "too_many_requests",
    "conflicting_selector",
    "missing_selector",
    "unknown_entry",
    "unknown_msa",
    "unknown_supplied_root",
    "unknown_stem_class",
    "unknown_morpheme",
    "invalid_sequence",
];

/// A `constrainBatch` request: evaluate up to 1,000 `constrain` queries against one grammar slot.
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ConstrainBatchRequest {
    /// Queries to evaluate in order (at most 1,000).
    pub requests: Vec<ConstrainRequest>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for ConstrainBatchRequest {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

/// The answer to `constrainBatch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ConstrainBatchAnswer {
    pub results: Vec<ConstrainAnswer>,
    pub complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

impl ServiceOp for ConstrainBatchRequest {
    const NAME: &'static str = "constrainBatch";
    const PANIC_MESSAGE: &'static str = "constrainBatch panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = REQUEST_FIELDS;
    const ERROR_CODES: &'static [&'static str] = ERROR_CODES;

    fn describe() -> Option<Value> {
        Some(describe_batch())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        if self.requests.len() > MAX_CONSTRAIN_BATCH_REQUESTS {
            return Err(bad_request(
                "too_many_requests",
                format!(
                    "constrainBatch accepts at most {MAX_CONSTRAIN_BATCH_REQUESTS} requests (got {})",
                    self.requests.len()
                ),
            ));
        }

        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        let grammar_slot = &session.grammars[slot];
        let cache = grammar_slot.constrain_cache();

        let mut results = Vec::with_capacity(self.requests.len());
        let mut stop_reason = None;
        let mut work = 0usize;
        for (i, req) in self.requests.iter().enumerate() {
            if let Some(reason) = bounds.stop_now(work) {
                stop_reason = Some(reason);
                break;
            }
            if req.language.is_some() || req.grammar_id.is_some() {
                let item_slot =
                    session.resolve_grammar(req.language.as_deref(), req.grammar_id.as_deref())?;
                if item_slot != slot {
                    return Err(bad_request(
                        "conflicting_selector",
                        format!("requests[{i}] targets a different grammar than the batch"),
                    ));
                }
            }
            let answer = run_slot_with_work(session, slot, cache, req, bounds, &mut work)?;
            if let Some(reason) = answer.stop_reason {
                stop_reason = Some(reason);
                results.push(answer);
                break;
            }
            results.push(answer);
        }

        let complete = stop_reason.is_none();
        Ok((
            slot,
            AnswerBody::ConstrainBatch(ConstrainBatchAnswer {
                results,
                complete,
                stop_reason,
            }),
        ))
    }
}

/// The `interfaces.serveOps.constrainBatch` capability object.
pub fn describe_batch() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "maxRequests": MAX_CONSTRAIN_BATCH_REQUESTS,
        "request": REQUEST_FIELDS,
        "errors": ERROR_CODES,
        "reasons": REASONS,
        "answer": ["results", "complete", "stopReason"],
        "stopReasons": StopReason::codes(&[StopReason::WorkLimit, StopReason::Deadline, StopReason::Cancelled]),
    })
}
