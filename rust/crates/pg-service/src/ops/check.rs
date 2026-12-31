//! `check`: does the loaded grammar accept each of many words, one status per check. Wire shape and the status
//! rules: `docs/formats/serve-protocol.md`, "Op `check`". The verdict on a word is [`Session::check_word_bounded`];
//! this module owns the request's shape, the dedupe, the language order and the case policy.

use std::collections::{BTreeMap, HashMap, HashSet};

use pg_analyzer::intake::{CaseEval, PreparedToken};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use super::check_lid::{self, CheckSpan, DocumentLanguageSummary, SentenceResult};
pub use super::check_lid::{
    CheckSpan as CheckSpanType, DocumentLanguageSummary as CheckDocumentLanguageSummary,
    LanguageShare, LanguageVote, SentenceResult as CheckSentenceResult, TieBreaker,
};
use super::segment::{HyphenMode, MAX_SPANS, MAX_TEXT_BYTES};
use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, OpRequest};
use crate::non_word_rules::{match_non_word, NonWordRuleId};
use crate::ops::ServiceOp;
use crate::session::{Session, SpellingSource};
pub(crate) use crate::verdict::{
    effective_case_eval, judge_marked_with_case_eval, judge_with_marks, never_offered,
    remap_script_evidence, Status, Verdicts,
};
use crate::Source;
use crate::StopReason;
use crate::UnsegmentableAt;
use crate::{EncodingDefect, ForeignLetter, ScriptFix};

const VERSION: u32 = 1;
const CHECK_FIELDS: [&str; 6] = [
    "word",
    "runs",
    "languages",
    "detectedLanguage",
    "sentence",
    "explicit",
];

impl ServiceOp for CheckRequest {
    const NAME: &'static str = "check";
    const PANIC_MESSAGE: &'static str = "checker panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = &[
        "checks",
        "text",
        "spans",
        "hyphens",
        "languages",
        "casePolicy",
        "detectLanguages",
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
        run(session, &self, bounds).map(|body| (0, AnswerBody::Check(body)))
    }
}

/// Checks one request may carry.
pub const MAX_CHECKS: usize = 65_536;

pub use pg_analyzer::{CaseForm, CasePolicy};

/// A `check` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckRequest {
    /// What to check, at most 65,536. Exclusive with `text` when `text` is present; defaults to `[]`.
    #[serde(default)]
    pub checks: Vec<CheckItem>,
    /// Optional decoded text (max 1 MiB) for PanGloss-owned UAX #29 sentence splitting and word segmentation.
    #[serde(default)]
    pub text: Option<String>,
    /// Decoded UTF-16 spans over `text`. Absent means one non-explicit span over all `text`. Refused without `text`.
    #[serde(default)]
    pub spans: Option<Vec<CheckSpan>>,
    /// Hyphen rule when `text` is segmented (`end` default or `join`). Refused without `text`.
    #[serde(default)]
    pub hyphens: Option<HyphenMode>,
    /// The ordered language set of every check/span that names none. Absent means the session's own language.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// How case is treated; absent inherits the active text policy (or `written-then-lower` by default).
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
    /// Opt into #916 sentence-level LID, `sentences[]`, and `documentLanguage`. Default `false`.
    #[serde(default)]
    pub detect_languages: bool,
}

/// One check: a word, or the runs of one word that are in different languages.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckItem {
    /// The word as written, not normalised; not empty. Exactly one of `word` and `runs`.
    #[serde(default)]
    pub word: Option<String>,
    /// The pieces of one word and the language each is in. All tagged = explicit markup (`>1` tags -> `mixed`); all untagged = votes like `word`.
    #[serde(default)]
    pub runs: Option<Vec<CheckRun>>,
    /// The ordered language set of this check, first is preferred; replaces the request's. Not with tagged `runs`.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// The language the sentence was detected to be in; it is tried first and must be one of the check's languages.
    #[serde(default)]
    pub detected_language: Option<String>,
    /// Optional 0-based sentence index for sentence-level LID (`detectLanguages: true`).
    #[serde(default)]
    pub sentence: Option<usize>,
    /// True when the word's language came from explicit markup; never overridden by sentence detection.
    #[serde(default)]
    pub explicit: Option<bool>,
}

/// One stretch of a word, optionally tagged with a language.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckRun {
    pub text: String,
    /// Explicit language tag for this run; absent means untagged (must be all-present or all-absent within one word).
    #[serde(default)]
    pub language: Option<String>,
}

pub(crate) fn validate_languages(field: &str, languages: &[String]) -> Result<(), String> {
    if languages.is_empty() {
        return Err(format!(
            "{field} must not be empty; leave it out for the session's own language"
        ));
    }
    for (i, tag) in languages.iter().enumerate() {
        if tag.is_empty() {
            return Err(format!("{field}[{i}] must not be empty"));
        }
        if languages[..i].iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            return Err(format!("{field}[{i}] repeats {tag:?}"));
        }
    }
    Ok(())
}

impl OpRequest for CheckRequest {
    fn validate(&self) -> Result<(), String> {
        if self.text.is_some() && !self.checks.is_empty() {
            return Err("\"text\" and \"checks\" are exclusive".to_string());
        }
        if self.spans.is_some() && self.text.is_none() {
            return Err("\"spans\" requires \"text\"".to_string());
        }
        if self.hyphens.is_some() && self.text.is_none() {
            return Err("\"hyphens\" requires \"text\"".to_string());
        }
        if let Some(text) = &self.text {
            if text.len() > MAX_TEXT_BYTES {
                return Err(format!(
                    "\"text\" is {} bytes; the most is {MAX_TEXT_BYTES}",
                    text.len()
                ));
            }
        }
        if let Some(spans) = &self.spans {
            if spans.len() > MAX_SPANS {
                return Err(format!("\"spans\" has more than {MAX_SPANS} entries"));
            }
            for (i, span) in spans.iter().enumerate() {
                if let Some(languages) = &span.languages {
                    validate_languages(&format!("\"spans\"[{i}]: \"languages\""), languages)?;
                }
            }
        }
        if self.checks.len() > MAX_CHECKS {
            return Err(format!(
                "\"checks\" has {} entries; the most is {MAX_CHECKS}",
                self.checks.len()
            ));
        }
        if let Some(languages) = &self.languages {
            validate_languages("\"languages\"", languages)?;
        }
        for (i, check) in self.checks.iter().enumerate() {
            let at = format!("\"checks\"[{i}]");
            match (&check.word, &check.runs) {
                (Some(_), Some(_)) => {
                    return Err(format!("{at}: \"word\" and \"runs\" are exclusive"))
                }
                (None, None) => return Err(format!("{at}: needs \"word\" or \"runs\"")),
                (Some(word), None) if word.is_empty() => {
                    return Err(format!("{at}: \"word\" must not be empty"))
                }
                (None, Some(runs)) => {
                    if runs.is_empty() {
                        return Err(format!("{at}: \"runs\" must not be empty"));
                    }
                    for (r, run) in runs.iter().enumerate() {
                        if run.text.is_empty() {
                            return Err(format!("{at}: \"runs\"[{r}] needs a non-empty \"text\""));
                        }
                        if matches!(&run.language, Some(lang) if lang.trim().is_empty()) {
                            return Err(format!(
                                "{at}: \"runs\"[{r}] \"language\" must not be empty or whitespace"
                            ));
                        }
                    }
                    let all_some = runs.iter().all(|r| r.language.is_some());
                    if all_some {
                        if check.languages.is_some() {
                            return Err(format!(
                                "{at}: \"languages\" does not go with \"runs\", whose runs name theirs"
                            ));
                        }
                        if check.detected_language.is_some() {
                            return Err(format!(
                                "{at}: \"detectedLanguage\" does not go with \"runs\""
                            ));
                        }
                    }
                }
                _ => {}
            }
            if let Some(languages) = &check.languages {
                validate_languages(&format!("{at}: \"languages\""), languages)?;
            }
            if let Some(detected) = &check.detected_language {
                let set = check.languages.as_ref().or(self.languages.as_ref());
                let known =
                    set.is_some_and(|set| set.iter().any(|t| t.eq_ignore_ascii_case(detected)));
                if !known {
                    return Err(format!(
                        "{at}: \"detectedLanguage\" {detected:?} is not one of the check's \"languages\"; name the set it was detected among"
                    ));
                }
            }
        }
        Ok(())
    }
}

/// One check's answer.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub status: Status,
    /// The language that decided: the accepting one for `accepted`, else the first of the set this session holds. Absent for `mixed`, `unknown-language` and `skipped`, and for a grammar with no writing systems when the check named none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Which kind of resource decided: the language's one spelling source, a grammar or a dictionary, or `fieldworks` when a person's FieldWorks mark decided. Absent for `mixed`, `unknown-language` and `skipped`, where nothing was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Which form of the word matched: for `accepted`, the form the source accepted; for a FieldWorks decision (`source` `fieldworks`), the form the person's mark was found on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<CaseForm>,
    /// For `incomplete`: why the search could not say (`capped`, `capture_capped`, `depth_capped`, `timed_out`, `invalid_shape`); absent when a cancel stopped it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limits: Vec<String>,
    /// For `incomplete` with `invalid_shape`: where the word as sent stopped segmenting. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsegmentable_at: Option<UnsegmentableAt>,
    /// For `wrong-script`: the word with its look-alike letters replaced, which the language accepts. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<ScriptFix>,
    /// For a rejected word (`misspelled`, or `incomplete` with only `invalid_shape`): letters of the word that lie outside the language's inventory, in a script it does not use, and have no single look-alike in it (they look like none, or like several). Absent when there are none, and always absent for a language with no inventory.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_letters: Vec<ForeignLetter>,
    /// For a rejected grammar word: letters of the word that lie outside the grammar's inventory, in a script the inventory already uses. Absent when there are none, and always absent for a language with no inventory or a dictionary-only check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub out_of_inventory_letters: Vec<ForeignLetter>,
    /// For a rejected grammar word: characters in the word as sent with an encoding defect (compatibility ligature, replacement character, or control character), detected without NFKC folding. Absent when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub encoding_defects: Vec<EncodingDefect>,
    /// For `ignored` via `source: "policy"`: the non-word rule id that matched. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<NonWordRuleId>,
    /// UTF-16 half-open start offset in decoded `text` (present in `text` mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    /// UTF-16 half-open end offset in decoded `text` (present in `text` mode).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    /// 0-based index into `sentences` (present when `detectLanguages: true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentence: Option<usize>,
}

/// The answer to `check`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CheckAnswer {
    /// Content stamp of every session input (`ready.inputsStamp`) that this reply actually used.
    pub inputs_stamp: String,
    /// Per-grammar content stamps keyed by `grammarId`, matching `ready.grammars[].inputsStamp`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grammar_inputs_stamps: BTreeMap<String, String>,
    /// One per check (or segmented word in `text` mode), in order.
    pub results: Vec<CheckResult>,
    /// The distinct wordforms the grammar was asked about; a word repeated in the request is asked once.
    pub wordforms: usize,
    /// Per-sentence language detection results (present when `detectLanguages: true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sentences: Option<Vec<SentenceResult>>,
    /// Document-level primary language summary over accepted words (present when `detectLanguages: true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_language: Option<DocumentLanguageSummary>,
    /// Why the answer is partial: the checks after the stop are `skipped`. Absent when it ran to the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.check` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": CheckRequest::REQUEST_FIELDS,
        "check": CHECK_FIELDS,
        "sources": ["grammar", "dictionary", "fieldworks", "wordlist", "policy"],
        "forms": ["written", "lowercase"],
        "statuses": ["accepted", "misspelled", "unknown-language", "mixed", "incomplete", "skipped", "wrong-script", "ignored", "other-script"],
        "casePolicies": ["written-then-lower", "exact"],
        "tieBreakers": ["accepted-words", "trigram", "declared-order"],
        "errors": CheckRequest::ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::Cancelled]),
        "limits": {"checks": MAX_CHECKS, "textBytes": MAX_TEXT_BYTES, "spans": MAX_SPANS},
        "suggestions": "none; a check never asks the parser to guess and carries no suggestions",
    })
}

pub(super) fn result(status: Status) -> CheckResult {
    CheckResult {
        status,
        language: None,
        source: None,
        form: None,
        limits: Vec::new(),
        unsegmentable_at: None,
        fix: None,
        foreign_letters: Vec::new(),
        out_of_inventory_letters: Vec::new(),
        encoding_defects: Vec::new(),
        rule_id: None,
        start: None,
        end: None,
        sentence: None,
    }
}

pub(super) fn slot_policy_of<'a>(
    bounds: &'a Bounds,
    source: SpellingSource<'_>,
) -> &'a crate::text_policy::TextPolicySnapshot {
    match source {
        SpellingSource::Grammar(slot_idx) => bounds.text_policy_of(slot_idx),
        SpellingSource::Dictionary(_) => bounds.text_policy(),
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn check_non_word_policy(
    case_policy: Option<CasePolicy>,
    verdicts: &Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
    held: &[(Option<String>, SpellingSource<'_>)],
    default_policy: &crate::text_policy::TextPolicySnapshot,
    raw_word: &str,
    raw_nfd: &str,
    pw: &PreparedToken<'_>,
) -> Option<CheckResult> {
    for (language, spelling_source) in held {
        let policy_snap = slot_policy_of(verdicts.bounds, *spelling_source);
        let slot_pw = (policy_snap.stamp_sha256 != default_policy.stamp_sha256)
            .then(|| crate::verdict::prepare_policy_word(policy_snap, raw_word, raw_nfd));
        let word = slot_pw.as_ref().unwrap_or(pw).nfd.as_ref();
        let case_eval = effective_case_eval(
            verdicts.session,
            policy_snap,
            case_policy,
            language.as_deref(),
        );
        let mut hit = HashSet::new();
        if let Some(judged) = judge_marked_with_case_eval(
            verdicts.bounds.marks(),
            &verdicts.lists,
            language.as_deref(),
            &mut hit,
            word,
            case_eval,
        ) {
            if matches!(judged.status, Status::Accepted | Status::Ignored) {
                let slot_opt = match spelling_source {
                    SpellingSource::Grammar(slot_idx) => Some(*slot_idx),
                    SpellingSource::Dictionary(_) => None,
                };
                for w in hit {
                    marked.insert((slot_opt, w));
                }
                return Some(CheckResult {
                    status: judged.status,
                    language: language.clone(),
                    source: judged.by,
                    form: judged.form,
                    ..result(judged.status)
                });
            }
        }
    }
    let primary_policy = slot_policy_of(verdicts.bounds, held[0].1);
    let primary_pw = (primary_policy.stamp_sha256 != default_policy.stamp_sha256)
        .then(|| crate::verdict::prepare_policy_word(primary_policy, raw_word, raw_nfd));
    let sent = primary_pw.as_ref().unwrap_or(pw).sent.as_ref();
    match_non_word(sent, &primary_policy.effective.non_word_rules).map(|hit| CheckResult {
        status: Status::Ignored,
        language: held[0].0.clone(),
        source: Some(Source::Policy),
        rule_id: Some(hit.rule_id),
        ..result(Status::Ignored)
    })
}

#[inline(never)]
pub(super) fn strip_nfc_decomposed_defects(
    answer: &mut CheckResult,
    raw_defects: &[EncodingDefect],
    pw: &PreparedToken<'_>,
    pre: (
        Status,
        Option<CaseForm>,
        Vec<String>,
        Option<UnsegmentableAt>,
    ),
) {
    if pw.nfc_rewrite.is_none() {
        return;
    }
    answer
        .foreign_letters
        .retain(|l| !pw.is_nfc_decomposed_defect(l.at, raw_defects));
    answer
        .out_of_inventory_letters
        .retain(|l| !pw.is_nfc_decomposed_defect(l.at, raw_defects));
    if answer.status == Status::OtherScript && answer.foreign_letters.is_empty() {
        answer.status = pre.0;
        answer.form = pre.1;
        answer.limits = pre.2;
        answer.unsegmentable_at = pre.3;
    }
}

#[inline(never)]
pub(super) fn remap_check_offsets(answer: &mut CheckResult, pw: &PreparedToken<'_>) {
    remap_script_evidence(
        pw,
        &mut answer.unsegmentable_at,
        &mut answer.fix,
        &mut answer.foreign_letters,
        &mut answer.out_of_inventory_letters,
    );
}

/// Flags a rejected word's wrong-script letters: `wrong-script` with a fix when the grammar accepts the swapped word.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn flag_script(
    session: &Session,
    slot_idx: usize,
    case_eval: CaseEval<'_>,
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
    sent: &str,
    language: Option<String>,
    answer: &mut CheckResult,
) {
    let analysis = session.script_inventory_of(slot_idx).analyse(sent);
    if analysis.has_candidate_fix() {
        let mapped: String = analysis.mapped.nfd().collect();
        let judged = judge_with_marks(
            verdicts,
            slot_idx,
            language.as_deref(),
            marked,
            &mapped,
            case_eval,
        );
        if judged.status == Status::Accepted {
            let (start, end, sentence) = (answer.start, answer.end, answer.sentence);
            *answer = CheckResult {
                status: Status::WrongScript,
                language,
                source: Some(judged.by.unwrap_or(Source::Grammar)),
                form: judged.form,
                limits: Vec::new(),
                unsegmentable_at: None,
                fix: Some(analysis.into_fix()),
                foreign_letters: Vec::new(),
                out_of_inventory_letters: Vec::new(),
                encoding_defects: Vec::new(),
                rule_id: None,
                start,
                end,
                sentence,
            };
            return;
        }
        // A swapped word a bound stopped may still be a repair: say so rather than keep the status alone.
        if judged.status == Status::Incomplete && judged.limits.iter().any(|l| l != "invalid_shape")
        {
            answer
                .limits
                .push(crate::verdict::SCRIPT_CHECK_INCOMPLETE.to_string());
        }
    }
    if analysis.wholly_other_script() {
        // A judgement about the language's script, so the grammar's, whichever source answered first.
        answer.status = Status::OtherScript;
        answer.language = language;
        answer.source = Some(Source::Grammar);
        answer.form = None;
        answer.limits.clear();
        answer.unsegmentable_at = None;
    }
    answer.foreign_letters = analysis.unmapped;
    answer.out_of_inventory_letters = analysis.out_of_inventory;
    answer.encoding_defects = analysis.encoding_defects;
}

/// Computes the session-wide `inputsStamp` and per-grammar `grammarInputsStamps` from one snapshot.
pub(crate) fn reply_inputs_stamps(
    session: &Session,
    bounds: &Bounds,
    verdicts: &Verdicts<'_>,
) -> (String, BTreeMap<String, String>) {
    let lexicon_hashes: Vec<String> = (0..session.grammar_count())
        .map(|i| match &verdicts.views[i] {
            Some(view) => view.lexicon_hash.clone(),
            None => session.lexicon_content_hash_of(i),
        })
        .collect();
    let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
    let marks = bounds.marks();
    let policy_stamps = bounds.text_policy_stamps();
    let inputs_stamp =
        session.inputs_stamp_with_policies(marks, &verdicts.lists, &hash_refs, &policy_stamps);
    let mut grammar_inputs_stamps: BTreeMap<String, String> = BTreeMap::new();
    for (i, hash_ref) in hash_refs.iter().enumerate() {
        let id = session.grammar_id_of(i).to_string();
        let stamp = session.grammar_stamp(
            i,
            marks,
            &verdicts.lists,
            hash_ref,
            bounds.text_policy_of(i).stamp_sha256.as_deref(),
        );
        grammar_inputs_stamps
            .entry(id)
            .and_modify(|existing| {
                // Combine duplicate grammarIds in load order so edits to an earlier slot are never lost.
                *existing =
                    crate::session_slot::sha256_hex(format!("{existing}\0{stamp}").as_bytes());
            })
            .or_insert(stamp);
    }
    (inputs_stamp, grammar_inputs_stamps)
}

/// Answers one `check` request. Words are checked in request order; a cancel stops the run and the checks it did not
/// reach are `skipped`. The request's work, time and memory bounds are per word, as everywhere.
pub(crate) fn run(
    session: &Session,
    request: &CheckRequest,
    bounds: &Bounds,
) -> Result<CheckAnswer, ErrorBody> {
    let mut verdicts = Verdicts::new(session, bounds);
    let mut marked: HashSet<(Option<usize>, String)> = HashSet::new();
    let prepared = if request.text.is_some() {
        check_lid::prepare_text_words(session, request, bounds)?
    } else {
        let prepared = check_lid::prepare_check_words(&request.checks, request)?;
        if session.is_multi_grammar()
            && ((request.checks.is_empty() && request.languages.is_none())
                || request.checks.iter().any(|c| {
                    let all_some = c
                        .runs
                        .as_ref()
                        .is_some_and(|rs| rs.iter().all(|r| r.language.is_some()));
                    !all_some && c.languages.is_none() && request.languages.is_none()
                }))
        {
            return Err(ErrorBody::new(
                crate::envelope::ErrorCode::BadRequest,
                "this session holds multiple grammars; \"languages\" is required",
            )
            .with_field("reason", "languages_required"));
        }
        prepared
    };
    let (results, sentences, document_language, mut stop_reason) = if request.detect_languages {
        let (res, sents, doc, stop) = check_lid::run_with_lid(
            session,
            request,
            &prepared,
            bounds,
            &mut verdicts,
            &mut marked,
        )?;
        (res, Some(sents), Some(doc), stop)
    } else {
        let (res, stop) = check_lid::run_text_plain(
            session,
            request,
            &prepared,
            bounds,
            &mut verdicts,
            &mut marked,
        )?;
        (res, None, None, stop)
    };
    if stop_reason.is_none() && verdicts.cancelled {
        stop_reason = Some(StopReason::Cancelled);
    }
    if prepared.is_empty() && bounds.is_cancelled() {
        stop_reason = Some(StopReason::Cancelled);
    }
    let (inputs_stamp, grammar_inputs_stamps) = reply_inputs_stamps(session, bounds, &verdicts);
    let seen_count: usize = verdicts.seen.values().map(HashMap::len).sum();
    let extra_marked = marked
        .iter()
        .filter(|(slot, word)| match slot {
            Some(s) => !verdicts
                .seen
                .get(s)
                .is_some_and(|m| m.contains_key(word.as_str())),
            None => !verdicts
                .seen
                .values()
                .any(|m| m.contains_key(word.as_str())),
        })
        .count();
    Ok(CheckAnswer {
        inputs_stamp,
        grammar_inputs_stamps,
        results,
        wordforms: seen_count + extra_marked,
        sentences,
        document_language,
        stop_reason,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn describe_declares_exactly_the_forms_a_result_can_carry() {
        // The match is exhaustive: a new `CaseForm` fails to compile until it is listed here and declared.
        let emitted: Vec<String> = [super::CaseForm::Written, super::CaseForm::Lowercase]
            .into_iter()
            .map(|form| {
                match form {
                    super::CaseForm::Written | super::CaseForm::Lowercase => {}
                }
                serde_json::to_value(form)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        let declared: Vec<String> = super::describe()["forms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        assert_eq!(declared, emitted);
    }
}

#[cfg(test)]
#[path = "check_overlay_tests.rs"]
mod overlay_tests;
