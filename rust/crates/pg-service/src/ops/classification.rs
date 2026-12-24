//! `classificationMatrix` and `classificationGuide`: which grammatical class an unknown stem belongs to. Neither keeps state.

use pg_lexicon::{
    ClassificationBudgets, ClassificationGuide, ClassificationMatrix, ClassificationRequest,
    DiagnosticForm, Judgment, KnownFacts, SignatureId,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode, OpRequest};
use crate::ops::ServiceOp;
use crate::session::Session;

impl ServiceOp for ClassificationMatrixRequest {
    const NAME: &'static str = "classificationMatrix";
    const PANIC_MESSAGE: &'static str = "classificationMatrix panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "stem",
        "known",
        "budgets",
        "language",
        "grammarId",
        "maxWork",
        "wordTimeoutMs",
        "maxMemMib",
    ];
    const ERROR_CODES: &'static [&'static str] =
        &["bad_request", "lexicon_unavailable", "internal"];

    fn describe() -> Option<Value> {
        Some(json!({
            "request": ["id", "op", "stem", "known", "budgets", "language", "grammarId"],
            "requestFields": {
                "stem": "the unknown stem",
                "known": "{posId, features: [{featureId, valueIds}], mprIds}: facts that rule classes out; omit for none",
                "budgets": "{maxForms, maxDerivations, maxCandidates, maxSteps, maxTimeMs}, all five or none; maxForms is at most 128"
            },
            "resultFields": ["matrix"],
            "refusals": ["invalid_shape", "invalid_classification_budget"],
            "errorCodes": Self::ERROR_CODES,
        }))
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        refuse_bounds(bounds)?;
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        let lexicon = session
            .lexicon_of(slot)
            .map_err(|e| ErrorBody::new(ErrorCode::LexiconUnavailable, e.message))?;
        let request = ClassificationRequest {
            stem: self.stem,
            known: self.known.unwrap_or_default(),
            budgets: self.budgets.unwrap_or_default(),
        };
        let matrix = pg_lexicon::classify(session.grammar_arc_of(slot), lexicon.catalog(), request)
            .map_err(refused)?;
        Ok((
            slot,
            AnswerBody::ClassificationMatrix(Box::new(ClassificationMatrixAnswer { matrix })),
        ))
    }
}

impl ServiceOp for ClassificationGuideRequest {
    const NAME: &'static str = "classificationGuide";
    const PANIC_MESSAGE: &'static str = "classificationGuide panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "matrix",
        "answers",
        "language",
        "grammarId",
        "maxWork",
        "wordTimeoutMs",
        "maxMemMib",
    ];
    const ERROR_CODES: &'static [&'static str] = &["bad_request", "internal"];

    fn describe() -> Option<Value> {
        Some(json!({
            "request": ["id", "op", "matrix", "answers", "language", "grammarId"],
            "requestFields": {
                "matrix": "the matrix member of a classificationMatrix answer, unchanged",
                "answers": "[{formId, judgment}] in the order given, judgment yes, no or unknown; a later answer on a form replaces the earlier one; drop the last to undo"
            },
            "resultFields": ["remaining", "next", "useful", "exhaustive"],
            "refusals": ["unknown_form"],
            "errorCodes": Self::ERROR_CODES,
        }))
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        refuse_bounds(bounds)?;
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        let exhaustive = self.matrix.exhaustive;
        let mut guide = ClassificationGuide::new(self.matrix);
        for answer in &self.answers {
            guide
                .answer(&answer.form_id, answer.judgment)
                .map_err(refused)?;
        }
        Ok((
            slot,
            AnswerBody::ClassificationGuide(Box::new(ClassificationGuideAnswer {
                remaining: guide.remaining_signatures(),
                next: guide.next_form(),
                useful: guide.all_useful_forms(),
                exhaustive,
            })),
        ))
    }
}

/// Both ops are bounded by the matrix's own `budgets`, so a request bound would not act.
fn refuse_bounds(bounds: &Bounds) -> Result<(), ErrorBody> {
    if bounds.names_a_bound() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "classification takes no \"maxWork\", \"wordTimeoutMs\" or \"maxMemMib\"",
        ));
    }
    Ok(())
}

/// A classification refusal as `bad_request`, with its own code as `reason` and its details beside it.
fn refused(error: pg_lexicon::StructuredError) -> ErrorBody {
    let mut body =
        ErrorBody::new(ErrorCode::BadRequest, error.message).with_field("reason", error.code);
    if let Value::Object(details) = error.details {
        for (name, value) in details {
            body = body.with_field(&name, value);
        }
    }
    body
}

/// A `classificationMatrix` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassificationMatrixRequest {
    pub stem: String,
    /// Facts that rule classes out.
    #[serde(default)]
    pub known: Option<KnownFacts>,
    #[serde(default)]
    pub budgets: Option<ClassificationBudgets>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId`. Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for ClassificationMatrixRequest {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

/// A `classificationGuide` request: the matrix and every answer so far.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClassificationGuideRequest {
    pub matrix: ClassificationMatrix,
    #[serde(default)]
    pub answers: Vec<GuideAnswer>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId`. Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for ClassificationGuideRequest {
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

/// One judgment on one diagnostic form.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct GuideAnswer {
    pub form_id: String,
    pub judgment: Judgment,
}

/// The classes a stem can belong to and the forms that tell them apart.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassificationMatrixAnswer {
    pub matrix: ClassificationMatrix,
}

/// Where the guide stands after the answers given.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ClassificationGuideAnswer {
    /// The classes the answers leave.
    pub remaining: Vec<SignatureId>,
    /// The form to ask about next, or `null` when none would tell the remaining classes apart.
    pub next: Option<DiagnosticForm>,
    /// Every unanswered form that would.
    pub useful: Vec<DiagnosticForm>,
    /// The matrix's `exhaustive`: false means a budget stopped it, so `remaining` may miss a class.
    pub exhaustive: bool,
}
