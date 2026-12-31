//! `intake`: read-only ADR 0024 per-token written form, folded key, and case verdict without parsing.

use pg_analyzer::intake::prepare_token_intake;
use pg_analyzer::rewrite::is_turkic_locale;
use pg_analyzer::{CaseForm, CasePolicy};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::non_word_rules::NonWordRuleId;
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::verdict::effective_case_eval_for_override;
use crate::{EncodingDefect, StopReason};

const VERSION: u32 = 1;
/// Most tokens one `intake` request may carry.
pub const MAX_WORDS: usize = 65_536;

impl ServiceOp for IntakeRequest {
    const NAME: &'static str = "intake";
    const PANIC_MESSAGE: &'static str = "text intake panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] =
        &["words", "casePolicy", "language", "grammarId"];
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
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Intake(body)))
    }
}

/// One token sent to `intake`: a bare word string or a word carrying optional caller offsets.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(untagged)]
pub enum IntakeWord {
    Word(String),
    Token(IntakeTokenInput),
}

impl IntakeWord {
    fn parts(&self) -> (&str, Option<usize>, Option<usize>) {
        match self {
            Self::Word(word) => (word.as_str(), None, None),
            Self::Token(token) => (token.word.as_str(), token.start, token.end),
        }
    }
}

/// One word with optional caller-supplied offsets preserved verbatim in the response.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IntakeTokenInput {
    /// Raw token as sent by the caller; must not be empty.
    pub word: String,
    /// Optional caller-supplied start offset, echoed back verbatim.
    #[serde(default)]
    pub start: Option<usize>,
    /// Optional caller-supplied end offset, echoed back verbatim.
    #[serde(default)]
    pub end: Option<usize>,
}

/// A read-only `intake` request over a batch of tokens.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IntakeRequest {
    /// Non-empty tokens (bare strings or `{word, start?, end?}` objects), at most 65,536.
    pub words: Vec<IntakeWord>,
    /// Optional case policy override; defaults to the effective text policy or session default.
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// Target grammar by language tag (ASCII case-insensitive). Exclusive with `grammarId`.
    #[serde(default)]
    pub language: Option<String>,
    /// Target grammar by `ready.grammars[].grammarId` (exact). Exclusive with `language`.
    #[serde(default)]
    pub grammar_id: Option<String>,
}

impl OpRequest for IntakeRequest {
    fn validate(&self) -> Result<(), String> {
        if self.words.is_empty() {
            return Err("\"words\" must not be empty".to_string());
        }
        if self.words.len() > MAX_WORDS {
            return Err(format!(
                "\"words\" has {} entries; the most is {MAX_WORDS}",
                self.words.len()
            ));
        }
        for (i, item) in self.words.iter().enumerate() {
            let (word, start, end) = item.parts();
            if word.is_empty() {
                return Err(format!("\"words\"[{i}] must not be empty"));
            }
            if let (Some(s), Some(e)) = (start, end) {
                if e < s {
                    return Err(format!(
                        "\"words\"[{i}]: \"end\" ({e}) must not be less than \"start\" ({s})"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Case rule outcome describing how `foldedKey` relates to `written`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub enum IntakeCaseVerdict {
    /// Kept as written (already lowercase/caseless, or not title-cased under `title-case`).
    Written,
    /// Folded to lowercase under the effective locale (`written-then-lower` / `preserve` / `case-insensitive`).
    Lowercase,
    /// Folded from title case to lowercase under the effective locale (`title-case` policy).
    TitleCase,
    /// Case-exact policy (`exact`): no folding performed.
    Exact,
}

/// Per-token result of the ADR 0024 text intake pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct IntakeResult {
    /// Caller's `start` offset preserved verbatim when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    /// Caller's `end` offset preserved verbatim when supplied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    /// Written form after canonical normalization (NFC when enabled) and active equivalences.
    pub written: String,
    /// Folded lookup key under the effective `casePolicy` and locale.
    pub folded_key: String,
    /// Case rule verdict explaining how `foldedKey` relates to `written`.
    pub case_verdict: IntakeCaseVerdict,
    /// Case form tag matching `check` (`written` or `lowercase`) when lowercasing ran, else `written`.
    pub form: CaseForm,
    /// Equivalence rule IDs applied while producing `written`; omitted when none applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applied_equivalences: Vec<String>,
    /// Encoding defects found on the raw token before normalization; omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub encoding_defects: Vec<EncodingDefect>,
    /// Non-word rule ID matched on the prepared token; omitted when none matched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub non_word_rule_id: Option<NonWordRuleId>,
}

/// The answer to `intake`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct IntakeAnswer {
    /// Content stamp of every session input (`ready.inputsStamp`) used by this reply.
    pub inputs_stamp: String,
    /// Effective case policy evaluated for this request.
    pub case_policy: CasePolicy,
    /// True when the active text policy restricted lowercasing to title-cased tokens.
    pub title_case_only: bool,
    /// Effective casing locale tag when set; omitted when standard Unicode casing applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// One result per input word, in input order.
    pub results: Vec<IntakeResult>,
    /// Why the answer is partial when cancelled before finishing; omitted when complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.intake` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "serveOnly": true,
        "request": IntakeRequest::REQUEST_FIELDS,
        "casePolicies": ["written-then-lower", "exact"],
        "caseVerdicts": ["written", "lowercase", "titleCase", "exact"],
        "errors": IntakeRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::Cancelled]),
        "limits": {"words": MAX_WORDS},
    })
}

/// Runs pure ADR 0024 text intake on one grammar slot without invoking the parser.
pub(crate) fn run_slot(
    session: &Session,
    slot: usize,
    request: &IntakeRequest,
    bounds: &Bounds,
) -> Result<IntakeAnswer, ErrorBody> {
    let policy_snap = bounds.text_policy_of(slot);
    let eff = &policy_snap.effective;
    let slot_lang = session.check_language_of(slot);
    let case_eval =
        effective_case_eval_for_override(session, policy_snap, request.case_policy, slot_lang);

    let mut results = Vec::with_capacity(request.words.len());
    let mut stop_reason = None;
    for (idx, item) in request.words.iter().enumerate() {
        if idx % 1024 == 0 && bounds.is_cancelled() {
            stop_reason = Some(StopReason::Cancelled);
            break;
        }
        let (raw_word, start, end) = item.parts();
        let token_intake = prepare_token_intake(
            raw_word,
            None,
            eff.normalization.unicode,
            &eff.normalization.equivalences,
            &eff.non_word_rules,
        );
        let applied_equivalences = token_intake.prepared.applied_equivalences();
        let written = token_intake.prepared.sent.into_owned();
        let (folded_key, case_verdict, form) = if case_eval.policy == CasePolicy::Exact {
            (written.clone(), IntakeCaseVerdict::Exact, CaseForm::Written)
        } else if let Some(lower) = case_eval.lower_fallback(&written) {
            let verdict = if case_eval.title_case_only {
                IntakeCaseVerdict::TitleCase
            } else {
                IntakeCaseVerdict::Lowercase
            };
            (lower, verdict, CaseForm::Lowercase)
        } else {
            (
                written.clone(),
                IntakeCaseVerdict::Written,
                CaseForm::Written,
            )
        };
        results.push(IntakeResult {
            start,
            end,
            written,
            folded_key,
            case_verdict,
            form,
            applied_equivalences,
            encoding_defects: token_intake.encoding_defects,
            non_word_rule_id: token_intake.non_word.map(|nw| nw.rule_id),
        });
    }

    let lexicon_hashes: Vec<String> = (0..session.grammar_count())
        .map(|i| session.lexicon_content_hash_of(i))
        .collect();
    let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
    let policy_stamps = bounds.text_policy_stamps();
    let inputs_stamp = session.inputs_stamp_with_policies(
        bounds.marks(),
        bounds.lists(),
        &hash_refs,
        &policy_stamps,
    );
    let locale = case_eval
        .locale
        .filter(|tag| is_turkic_locale(Some(tag)))
        .map(str::to_string);

    Ok(IntakeAnswer {
        inputs_stamp,
        case_policy: case_eval.policy,
        title_case_only: case_eval.title_case_only,
        locale,
        results,
        stop_reason,
    })
}

#[cfg(test)]
#[path = "intake_tests.rs"]
mod tests;
