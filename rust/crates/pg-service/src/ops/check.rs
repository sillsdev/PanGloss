//! `check`: does the loaded grammar accept each of many words, one status per check. Wire shape and the status
//! rules: `docs/formats/serve-protocol.md`, "Op `check`". The verdict on a word is [`Session::check_word_bounded`];
//! this module owns the request's shape, the dedupe, the language order and the case policy.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::bounds::Bounds;
use crate::envelope::{ErrorBody, OpRequest};
use crate::held_word_lists::Listed;
use crate::non_word_rules::{match_non_word, NonWordRuleId};
use crate::session::{Session, SpellingSource};
use crate::text_policy::rewrite::{
    apply_equivalences, is_title_case, lowercase_for_locale, normalize_nfc_with_map,
    EquivalenceRewrite,
};
use crate::text_policy::{PolicyCasePolicy, UnicodeNormalizationPolicy};
use crate::verdict::{Status, WordVerdict};
use crate::Source;
use crate::SpellingMark;
use crate::StopReason;
use crate::UnsegmentableAt;
use crate::{EncodingDefect, ForeignLetter, ScriptFix};

const VERSION: u32 = 1;
const REQUEST_FIELDS: [&str; 3] = ["checks", "languages", "casePolicy"];
const CHECK_FIELDS: [&str; 4] = ["word", "runs", "languages", "detectedLanguage"];
const ERROR_CODES: [&str; 2] = ["bad_request", "internal"];
/// Checks one request may carry.
pub const MAX_CHECKS: usize = 65_536;

pub use pg_analyzer::{CaseForm, CasePolicy};

/// A `check` request.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckRequest {
    /// What to check, at most 65,536. The answer has one result per check, in order.
    pub checks: Vec<CheckItem>,
    /// The ordered language set of every check that names none. Absent means the session's own language.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// How case is treated; absent inherits the active text policy (or `written-then-lower` by default).
    #[serde(default)]
    pub case_policy: Option<CasePolicy>,
}

/// One check: a word, or the runs of one word that are in different languages.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckItem {
    /// The word as written, not normalised; not empty. Exactly one of `word` and `runs`.
    #[serde(default)]
    pub word: Option<String>,
    /// The pieces of one word and the language each is in. Two languages make the check `mixed` and nothing is parsed.
    #[serde(default)]
    pub runs: Option<Vec<CheckRun>>,
    /// The ordered language set of this check, first is preferred; replaces the request's. Not with `runs`.
    #[serde(default)]
    pub languages: Option<Vec<String>>,
    /// The language the sentence was detected to be in; it is tried first and must be one of the check's languages.
    #[serde(default)]
    pub detected_language: Option<String>,
}

/// One stretch of a word in one language.
#[derive(Debug, Clone, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CheckRun {
    pub text: String,
    pub language: String,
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
                        if run.text.is_empty() || run.language.is_empty() {
                            return Err(format!(
                                "{at}: \"runs\"[{r}] needs a non-empty \"text\" and \"language\""
                            ));
                        }
                    }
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
    /// For `incomplete`: why the search could not say (`capped`, `capture_capped`, `timed_out`, `invalid_shape`); absent when a cancel stopped it.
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
}

/// The answer to `check`.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct CheckAnswer {
    /// Content stamp of every session input (`ready.inputsStamp`) that this reply actually used.
    pub inputs_stamp: String,
    /// One per check, in request order.
    pub results: Vec<CheckResult>,
    /// The distinct wordforms the grammar was asked about; a word repeated in the request is asked once.
    pub wordforms: usize,
    /// Why the answer is partial: the checks after the stop are `skipped`. Absent when it ran to the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
}

/// The `interfaces.serveOps.check` capability object.
pub fn describe() -> Value {
    json!({
        "version": VERSION,
        "readOnly": true,
        "request": REQUEST_FIELDS,
        "check": CHECK_FIELDS,
        "sources": ["grammar", "dictionary", "fieldworks", "wordlist", "policy"],
        "forms": ["written", "lowercase"],
        "statuses": ["accepted", "misspelled", "unknown-language", "mixed", "incomplete", "skipped", "wrong-script", "ignored", "other-script"],
        "casePolicies": ["written-then-lower", "exact"],
        "errors": ERROR_CODES,
        "stopReasons": StopReason::codes(&[StopReason::Cancelled]),
        "limits": {"checks": MAX_CHECKS},
        "suggestions": "none; a check never asks the parser to guess and carries no suggestions",
    })
}

/// What one form of a word came to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Accepted,
    /// The search was cut short.
    Stopped,
    /// The search finished and found nothing.
    Rejected,
    /// The orthography cannot hold the word, so it was never searched.
    Unsearchable,
}

fn outcome_of(verdict: &WordVerdict) -> Outcome {
    if verdict.status == Status::Accepted {
        Outcome::Accepted
    } else if verdict.stopped() {
        Outcome::Stopped
    } else if verdict.invalid_shape {
        Outcome::Unsearchable
    } else {
        Outcome::Rejected
    }
}

/// The verdicts of one request, keyed by `(grammar_slot, nfd_word)`, computed against lazily snapshotted per-slot lexicon views and one word-list snapshot.
pub(crate) struct Verdicts<'a> {
    pub(crate) session: &'a Session,
    pub(crate) bounds: &'a Bounds,
    /// Per-slot lexicon snapshot, populated lazily on first query against that slot.
    pub(crate) views: Vec<Option<crate::session::ParseView>>,
    /// The word lists as they were when the request began.
    pub(crate) lists: crate::HeldWordLists,
    pub(crate) seen: HashMap<usize, HashMap<String, Arc<WordVerdict>>>,
    pub(crate) cancelled: bool,
}

impl Verdicts<'_> {
    pub(crate) fn new<'a>(session: &'a Session, bounds: &'a Bounds) -> Verdicts<'a> {
        let count = session.grammar_count();
        Verdicts {
            session,
            bounds,
            views: (0..count).map(|_| None).collect(),
            lists: bounds.lists().clone(),
            seen: HashMap::new(),
            cancelled: false,
        }
    }

    pub(super) fn of_bounded(
        &mut self,
        slot_idx: usize,
        form: &str,
        bounds: &Bounds,
    ) -> Arc<WordVerdict> {
        if let Some(seen) = self.seen.get(&slot_idx).and_then(|m| m.get(form)) {
            return Arc::clone(seen);
        }
        let view = self.views[slot_idx].get_or_insert_with(|| self.session.parse_view_of(slot_idx));
        let verdict = self
            .session
            .check_word_in_view_of(slot_idx, form, bounds, view);
        self.cancelled |= verdict.cancelled;
        if !verdict.cancelled && !verdict.timed_out {
            self.seen
                .entry(slot_idx)
                .or_default()
                .insert(form.to_string(), Arc::clone(&verdict));
        }
        verdict
    }
}

/// One language's verdict on a word under the case policy: the combined status, the form accepted and the verdicts' limits.
pub(crate) struct Judged {
    pub(crate) status: Status,
    pub(super) form: Option<CaseForm>,
    pub(crate) limits: Vec<String>,
    pub(crate) invalid_shape_position: Option<usize>,
    /// Set when a person's decision decided the word and not the source: a FieldWorks mark or a word list.
    pub(crate) by: Option<Source>,
}

#[derive(Clone, Copy)]
pub(crate) struct CaseEval<'a> {
    pub(crate) policy: CasePolicy,
    pub(crate) title_case_only: bool,
    pub(crate) locale: Option<&'a str>,
}

impl<'a> CaseEval<'a> {
    fn from_policy(
        request_policy: Option<CasePolicy>,
        policy_case: PolicyCasePolicy,
        locale: Option<&'a str>,
    ) -> Self {
        match request_policy {
            Some(CasePolicy::Exact) => Self {
                policy: CasePolicy::Exact,
                title_case_only: false,
                locale: None,
            },
            Some(CasePolicy::WrittenThenLower) => Self {
                policy: CasePolicy::WrittenThenLower,
                title_case_only: false,
                locale,
            },
            None => match policy_case {
                PolicyCasePolicy::Preserve | PolicyCasePolicy::CaseInsensitive => Self {
                    policy: CasePolicy::WrittenThenLower,
                    title_case_only: false,
                    locale,
                },
                PolicyCasePolicy::TitleCase => Self {
                    policy: CasePolicy::WrittenThenLower,
                    title_case_only: true,
                    locale,
                },
            },
        }
    }

    fn should_try_lower(self, word: &str) -> bool {
        self.policy == CasePolicy::WrittenThenLower
            && (!self.title_case_only || is_title_case(word))
    }
}

pub(crate) fn judge(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    word: &str,
    policy: CasePolicy,
) -> Judged {
    judge_with_case_eval(
        verdicts,
        slot_idx,
        word,
        CaseEval {
            policy,
            title_case_only: false,
            locale: None,
        },
    )
}

fn judge_with_case_eval(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    word: &str,
    case_eval: CaseEval<'_>,
) -> Judged {
    judge_with_case_eval_bounded(verdicts, slot_idx, word, case_eval, verdicts.bounds)
}

fn judge_with_case_eval_bounded(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    word: &str,
    case_eval: CaseEval<'_>,
    call_bounds: &Bounds,
) -> Judged {
    let written = verdicts.of_bounded(slot_idx, word, call_bounds);
    let mut outcomes = vec![(CaseForm::Written, outcome_of(&written), written)];
    let lower = lowercase_for_locale(word, case_eval.locale);
    if case_eval.should_try_lower(word)
        && lower != word
        && outcomes[0].1 != Outcome::Accepted
        && !verdicts.cancelled
    {
        let verdict = verdicts.of_bounded(slot_idx, &lower, call_bounds);
        outcomes.push((CaseForm::Lowercase, outcome_of(&verdict), verdict));
    }
    if let Some((form, ..)) = outcomes.iter().find(|(_, o, _)| *o == Outcome::Accepted) {
        return Judged {
            status: Status::Accepted,
            form: Some(*form),
            limits: Vec::new(),
            invalid_shape_position: None,
            by: None,
        };
    }
    let any = |wanted: Outcome| outcomes.iter().any(|(_, o, _)| *o == wanted);
    // A stop on either form leaves the word undecided; a form the orthography cannot hold defers to the other.
    let status = if any(Outcome::Stopped) || !any(Outcome::Rejected) {
        Status::Incomplete
    } else {
        Status::Misspelled
    };
    let limits = if status == Status::Incomplete {
        let mut reasons: Vec<String> = Vec::new();
        for (_, _, verdict) in &outcomes {
            for reason in verdict.limits() {
                let code = serde_json::to_value(reason)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .expect("a limit reason serializes to a string");
                if !reasons.contains(&code) {
                    reasons.push(code);
                }
            }
        }
        reasons
    } else {
        Vec::new()
    };
    let invalid_shape_position = (status == Status::Incomplete)
        .then(|| {
            outcomes
                .first()
                .filter(|(_, _, v)| v.invalid_shape)
                .and_then(|(_, _, v)| v.invalid_shape_position)
        })
        .flatten();
    Judged {
        status,
        form: None,
        limits,
        invalid_shape_position,
        by: None,
    }
}

fn result(status: Status) -> CheckResult {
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
    }
}

/// The person's decision on the word in `language` and the form it was found on: the written form's mark first, then the lowercase form's when the policy asks it. `word` is NFD.
pub(crate) fn spelling_mark(
    marks: &crate::SpellingMarks,
    language: Option<&str>,
    word: &str,
    policy: CasePolicy,
) -> Option<(SpellingMark, CaseForm)> {
    spelling_mark_with_locale(
        marks,
        language,
        word,
        policy == CasePolicy::WrittenThenLower,
        None,
    )
}

fn spelling_mark_with_locale(
    marks: &crate::SpellingMarks,
    language: Option<&str>,
    word: &str,
    lower_too: bool,
    locale: Option<&str>,
) -> Option<(SpellingMark, CaseForm)> {
    if marks.is_empty() {
        return None;
    }
    marks
        .mark_of(language, word, lower_too, locale)
        .map(|(mark, lower)| {
            (
                mark,
                if lower {
                    CaseForm::Lowercase
                } else {
                    CaseForm::Written
                },
            )
        })
}

/// Whether a person's decision keeps `word` from ever being offered as a correction: a FieldWorks `incorrect` mark or an entry of the user's `ignored` list.
pub(crate) fn never_offered(bounds: &Bounds, language: Option<&str>, word: &str) -> bool {
    let nfd: String = word.nfd().collect();
    let policy = CasePolicy::WrittenThenLower;
    matches!(
        spelling_mark(bounds.marks(), language, &nfd, policy),
        Some((SpellingMark::Rejected, _))
    ) || matches!(
        bounds.lists().lookup(language, &nfd, true),
        Some((Listed::Ignored, _))
    )
}

/// What a person's decisions make of a word: a decided word is answered by them alone, whatever source the language has, so they are looked up first and the source is never asked. An ignored word is silenced; else a FieldWorks `incorrect` mark; else an accepted word (a `correct` mark or the user's list). `marked` collects the NFD words decided this way, which `wordforms` still counts.
pub(crate) fn judge_marked(
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    language: Option<&str>,
    marked: &mut HashSet<String>,
    word: &str,
    policy: CasePolicy,
) -> Option<Judged> {
    judge_marked_with_case_eval(
        marks,
        lists,
        language,
        marked,
        word,
        CaseEval {
            policy,
            title_case_only: false,
            locale: None,
        },
    )
}

pub(super) fn judge_marked_with_case_eval(
    marks: &crate::SpellingMarks,
    lists: &crate::HeldWordLists,
    language: Option<&str>,
    marked: &mut HashSet<String>,
    word: &str,
    case_eval: CaseEval<'_>,
) -> Option<Judged> {
    let lower_too = case_eval.should_try_lower(word);
    let form_of = |lower: bool| {
        if lower {
            CaseForm::Lowercase
        } else {
            CaseForm::Written
        }
    };
    let listed = if lists.is_empty() {
        None
    } else {
        lists.lookup_with_locale(language, word, lower_too, case_eval.locale)
    };
    let mark = spelling_mark_with_locale(marks, language, word, lower_too, case_eval.locale);
    let (status, form, by) = match (listed, mark) {
        (Some((Listed::Ignored, lower)), _) => (Status::Ignored, form_of(lower), Source::Wordlist),
        (_, Some((SpellingMark::Rejected, form))) => (Status::Misspelled, form, Source::Fieldworks),
        (_, Some((SpellingMark::Approved, form))) => (Status::Accepted, form, Source::Fieldworks),
        (Some((Listed::Accepted, lower)), None) => {
            (Status::Accepted, form_of(lower), Source::Wordlist)
        }
        (None, None) => return None,
    };
    marked.insert(word.to_string());
    Some(Judged {
        status,
        form: Some(form),
        limits: Vec::new(),
        invalid_shape_position: None,
        by: Some(by),
    })
}

/// The grammar's verdict on a word with a person's mark over it; the verdict cache holds no mark, so changed marks are read on the next request.
pub(super) fn judge_with_marks(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    language: Option<&str>,
    marked: &mut HashSet<(Option<usize>, String)>,
    word: &str,
    case_eval: CaseEval<'_>,
) -> Judged {
    judge_with_marks_bounded(
        verdicts,
        slot_idx,
        language,
        marked,
        word,
        case_eval,
        verdicts.bounds,
    )
}

pub(super) fn judge_with_marks_bounded(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    language: Option<&str>,
    marked: &mut HashSet<(Option<usize>, String)>,
    word: &str,
    case_eval: CaseEval<'_>,
    call_bounds: &Bounds,
) -> Judged {
    let mut hit = HashSet::new();
    let judged = judge_marked_with_case_eval(
        call_bounds.marks(),
        &verdicts.lists,
        language,
        &mut hit,
        word,
        case_eval,
    );
    if !hit.is_empty() {
        for w in hit {
            marked.insert((Some(slot_idx), w));
        }
    }
    judged.unwrap_or_else(|| {
        judge_with_case_eval_bounded(verdicts, slot_idx, word, case_eval, call_bounds)
    })
}

/// One dictionary's verdict on a word under the case policy; a dictionary never stops short.
pub(super) fn judge_dictionary(
    pack: &pg_analyzer::DictionaryPack,
    word: &str,
    policy: CasePolicy,
) -> Judged {
    judge_dictionary_with_case_eval(
        pack,
        word,
        CaseEval {
            policy,
            title_case_only: false,
            locale: None,
        },
    )
}

pub(super) fn judge_dictionary_with_case_eval(
    pack: &pg_analyzer::DictionaryPack,
    word: &str,
    case_eval: CaseEval<'_>,
) -> Judged {
    let form = if case_eval.title_case_only || case_eval.locale.is_some() {
        pack.accepts_with_policy(word, CasePolicy::Exact)
            .or_else(|| {
                if case_eval.should_try_lower(word) {
                    let lower = lowercase_for_locale(word, case_eval.locale);
                    (lower != word)
                        .then(|| pack.accepts_with_policy(&lower, CasePolicy::Exact))
                        .flatten()
                        .map(|_| CaseForm::Lowercase)
                } else {
                    None
                }
            })
    } else {
        pack.accepts_with_policy(word, case_eval.policy)
    };
    Judged {
        status: if form.is_some() {
            Status::Accepted
        } else {
            Status::Misspelled
        },
        form,
        limits: Vec::new(),
        invalid_shape_position: None,
        by: None,
    }
}

/// The languages a check is asked in, preferred first: the detected one, then the rest of the set in its order. `None` is the session's own language.
fn language_order<'a>(request: &'a CheckRequest, check: &'a CheckItem) -> Vec<Option<&'a str>> {
    let Some(set) = check.languages.as_ref().or(request.languages.as_ref()) else {
        return vec![None];
    };
    let detected = check.detected_language.as_deref();
    detected
        .into_iter()
        .chain(
            set.iter()
                .map(String::as_str)
                .filter(|tag| detected.is_none_or(|d| !d.eq_ignore_ascii_case(tag))),
        )
        .map(Some)
        .collect()
}

pub(super) fn effective_case_eval<'a>(
    session: &'a Session,
    policy_snap: &'a crate::text_policy::TextPolicySnapshot,
    request_policy: Option<CasePolicy>,
    held_language: Option<&'a str>,
) -> CaseEval<'a> {
    if policy_snap.is_default() {
        return CaseEval {
            policy: request_policy.unwrap_or(CasePolicy::WrittenThenLower),
            title_case_only: false,
            locale: None,
        };
    }
    let eff = &policy_snap.effective;
    let locale = eff
        .normalization
        .case_locale
        .as_deref()
        .or(eff.language.as_deref())
        .or(held_language)
        .or_else(|| session.check_language());
    CaseEval::from_policy(request_policy, eff.normalization.case_policy, locale)
}

pub(super) fn effective_case_eval_for_override<'a>(
    session: &'a Session,
    policy_snap: &'a crate::text_policy::TextPolicySnapshot,
    override_policy: Option<CasePolicy>,
    held_language: Option<&'a str>,
) -> CaseEval<'a> {
    match override_policy {
        Some(policy) => {
            let locale = if policy_snap.is_default() {
                None
            } else {
                let eff = &policy_snap.effective;
                eff.normalization
                    .case_locale
                    .as_deref()
                    .or(eff.language.as_deref())
                    .or(held_language)
                    .or_else(|| session.check_language())
            };
            CaseEval {
                policy,
                title_case_only: false,
                locale,
            }
        }
        None => effective_case_eval(session, policy_snap, None, held_language),
    }
}

#[inline(never)]
fn check_one(
    session: &Session,
    request: &CheckRequest,
    check: &CheckItem,
    verdicts: &mut Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
) -> Result<CheckResult, ErrorBody> {
    let mut run_language: Option<&str> = None;
    let joined;
    let raw_word: &str = match (&check.word, &check.runs) {
        (Some(word), _) => word,
        (None, Some(runs)) => {
            let first = runs[0].language.as_str();
            if runs.iter().any(|r| !r.language.eq_ignore_ascii_case(first)) {
                return Ok(result(Status::Mixed));
            }
            run_language = Some(first);
            joined = runs.iter().map(|r| r.text.as_str()).collect::<String>();
            &joined
        }
        (None, None) => unreachable!("validated to carry a word or runs"),
    };
    let order: Vec<Option<&str>> = match run_language {
        Some(tag) => vec![Some(tag)],
        None => language_order(request, check),
    };
    // Each language goes to its one spelling source; the order and the any-accept rule hold across different languages.
    let mut held: Vec<(Option<String>, SpellingSource<'_>)> = Vec::new();
    for tag in order {
        match tag {
            None => {
                if session.is_multi_grammar() {
                    return Err(ErrorBody::new(
                        crate::envelope::ErrorCode::BadRequest,
                        "this session holds multiple grammars; \"languages\" is required",
                    )
                    .with_field("reason", "languages_required"));
                }
                held.push((
                    session.check_language().map(str::to_string),
                    SpellingSource::Grammar(0),
                ));
            }
            Some(tag) => {
                if let Some((own, source)) = session.spelling_source(tag) {
                    held.push((Some(own.to_string()), source));
                }
            }
        }
    }
    if held.is_empty() {
        return Ok(result(Status::UnknownLanguage));
    }
    let policy_snap = verdicts.bounds.text_policy();
    let policy_active = !policy_snap.is_default();
    let nfc_rewrite = if policy_active
        && policy_snap.effective.normalization.unicode == UnicodeNormalizationPolicy::Nfc
        && !unicode_normalization::is_nfc(raw_word)
    {
        Some(normalize_nfc_with_map(raw_word))
    } else {
        None
    };
    let normalized: &str = nfc_rewrite
        .as_ref()
        .map_or(raw_word, |rw| rw.rewritten.as_str());
    let eq_rewrite =
        if policy_active && !policy_snap.effective.normalization.equivalences.is_empty() {
            Some(apply_equivalences(
                normalized,
                &policy_snap.effective.normalization.equivalences,
            ))
        } else {
            None
        };
    // `sent` preserves the token before NFD folding so wrong-script diagnostics track offsets back to `raw_word`.
    let sent: &str = eq_rewrite
        .as_ref()
        .map_or(normalized, |rw| rw.rewritten.as_str());
    // The one normalization point: the verdict cache, the dedupe and the overlay all key on NFD.
    let word_nfd: String = sent.nfd().collect();
    let word: &str = &word_nfd;
    if policy_active && policy_snap.effective.non_word_rules.any_enabled() {
        if let Some(early) = check_non_word_policy(request, verdicts, marked, &held, sent, word) {
            return Ok(early);
        }
    }
    let mut undecided: Option<(Option<String>, Source, Judged)> = None;
    // The first grammar slot that rejected the word, and its language.
    let mut grammar_rejected: Option<(usize, Option<String>)> = None;
    let mut saw_grammar = false;
    let mut dict_scripts: Option<HashSet<unicode_script::Script>> = Some(HashSet::new());
    for (language, spelling_source) in held {
        let case_eval = effective_case_eval(
            session,
            policy_snap,
            request.case_policy,
            language.as_deref(),
        );
        let (source, judged) = match spelling_source {
            SpellingSource::Grammar(slot_idx) => {
                saw_grammar = true;
                let judged = judge_with_marks(
                    verdicts,
                    slot_idx,
                    language.as_deref(),
                    marked,
                    word,
                    case_eval,
                );
                let source = judged.by.unwrap_or(Source::Grammar);
                if source == Source::Grammar && rejected(judged.status, &judged.limits) {
                    grammar_rejected.get_or_insert_with(|| (slot_idx, language.clone()));
                }
                (source, judged)
            }
            SpellingSource::Dictionary(pack) => {
                if let Some(scripts) = &mut dict_scripts {
                    let pack_scripts = crate::script::scripts_from_bcp47(&pack.identity().language);
                    if pack_scripts.is_empty() {
                        dict_scripts = None;
                    } else {
                        scripts.extend(pack_scripts);
                    }
                }
                let mut hit = HashSet::new();
                let decided = judge_marked_with_case_eval(
                    verdicts.bounds.marks(),
                    &verdicts.lists,
                    language.as_deref(),
                    &mut hit,
                    word,
                    case_eval,
                );
                for w in hit {
                    marked.insert((None, w));
                }
                match decided {
                    Some(judged) => (judged.by.unwrap_or(Source::Fieldworks), judged),
                    None => (
                        Source::Dictionary,
                        judge_dictionary_with_case_eval(pack, word, case_eval),
                    ),
                }
            }
        };
        // An ignored word is a person's decision to stay silent; no later language reopens it.
        if matches!(judged.status, Status::Accepted | Status::Ignored) {
            return Ok(CheckResult {
                status: judged.status,
                language,
                source: Some(source),
                form: judged.form,
                ..result(judged.status)
            });
        }
        // An incomplete language outranks a misspelling: the next one may have been the one that accepts.
        let better = match &undecided {
            None => true,
            Some((_, _, kept)) => {
                kept.status == Status::Misspelled && judged.status == Status::Incomplete
            }
        };
        if better {
            undecided = Some((language, source, judged));
        }
    }
    let (language, source, judged) = undecided.expect("at least one language was held");
    let unsegmentable_at = if judged.status == Status::Incomplete {
        judged
            .invalid_shape_position
            .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(sent, pos))
    } else {
        None
    };
    let mut answer = CheckResult {
        status: judged.status,
        language,
        source: Some(source),
        form: judged.form,
        limits: judged.limits,
        unsegmentable_at,
        fix: None,
        foreign_letters: Vec::new(),
        out_of_inventory_letters: Vec::new(),
        encoding_defects: Vec::new(),
        rule_id: None,
    };
    if let (true, Some((slot_idx, language))) =
        (rejected(answer.status, &answer.limits), grammar_rejected)
    {
        let pre = nfc_rewrite.as_ref().map(|_| {
            (
                answer.status,
                answer.form,
                answer.limits.clone(),
                answer.unsegmentable_at,
            )
        });
        let flag_lang = language.clone();
        let flag_case_eval = effective_case_eval(
            session,
            policy_snap,
            request.case_policy,
            flag_lang.as_deref(),
        );
        flag_script(
            session,
            slot_idx,
            flag_case_eval,
            verdicts,
            marked,
            sent,
            language,
            &mut answer,
        );
        if answer.status != Status::WrongScript && (nfc_rewrite.is_some() || eq_rewrite.is_some()) {
            let raw_defects = crate::script::scan_encoding_defects(raw_word);
            if !raw_defects.is_empty() {
                if let Some(pre_saved) = pre {
                    strip_nfc_decomposed_defects(
                        &mut answer,
                        &raw_defects,
                        nfc_rewrite.as_ref(),
                        eq_rewrite.as_ref(),
                        pre_saved,
                    );
                }
                answer.encoding_defects = raw_defects;
            }
        }
    } else if !saw_grammar
        && answer.status == Status::Misspelled
        && answer.source == Some(Source::Dictionary)
    {
        if let Some(known) = dict_scripts {
            if let Some(foreign) = crate::script::foreign_if_wholly_other_script(sent, &known) {
                answer.status = Status::OtherScript;
                answer.form = None;
                answer.limits.clear();
                answer.foreign_letters = foreign;
            }
        }
    }
    if nfc_rewrite
        .as_ref()
        .is_some_and(|r| !r.replacements.is_empty())
        || eq_rewrite
            .as_ref()
            .is_some_and(|r| !r.replacements.is_empty())
    {
        remap_check_offsets(&mut answer, nfc_rewrite.as_ref(), eq_rewrite.as_ref());
    }
    Ok(answer)
}

#[inline(never)]
fn check_non_word_policy(
    request: &CheckRequest,
    verdicts: &Verdicts<'_>,
    marked: &mut HashSet<(Option<usize>, String)>,
    held: &[(Option<String>, SpellingSource<'_>)],
    sent: &str,
    word: &str,
) -> Option<CheckResult> {
    let policy_snap = verdicts.bounds.text_policy();
    for (language, spelling_source) in held {
        let case_eval = effective_case_eval(
            verdicts.session,
            policy_snap,
            request.case_policy,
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
    match_non_word(sent, &policy_snap.effective.non_word_rules).map(|hit| CheckResult {
        status: Status::Ignored,
        language: held[0].0.clone(),
        source: Some(Source::Policy),
        rule_id: Some(hit.rule_id),
        ..result(Status::Ignored)
    })
}

#[inline(never)]
pub(super) fn map_sent_to_raw(
    char_index: usize,
    offset: usize,
    nfc_rw: Option<&EquivalenceRewrite>,
    eq_rw: Option<&EquivalenceRewrite>,
) -> (usize, usize) {
    let (nc, nb) = eq_rw.map_or((char_index, offset), |rw| {
        rw.map_rewritten_to_original(char_index, offset)
    });
    nfc_rw.map_or((nc, nb), |rw| rw.map_rewritten_to_original(nc, nb))
}

#[inline(never)]
fn strip_nfc_decomposed_defects(
    answer: &mut CheckResult,
    raw_defects: &[EncodingDefect],
    nfc_rw: Option<&EquivalenceRewrite>,
    eq_rw: Option<&EquivalenceRewrite>,
    pre: (
        Status,
        Option<CaseForm>,
        Vec<String>,
        Option<UnsegmentableAt>,
    ),
) {
    let Some(nfc) = nfc_rw else {
        return;
    };
    let from_nfc_ligature = |sent_at: usize| -> bool {
        if eq_rw.is_some_and(|rw| {
            rw.replacements
                .iter()
                .any(|r| sent_at >= r.new_char_index && sent_at < r.new_char_index + r.new_char_len)
        }) {
            return false;
        }
        let norm_at = eq_rw.map_or(sent_at, |rw| rw.map_rewritten_to_original(sent_at, 0).0);
        let in_nfc_change = nfc
            .replacements
            .iter()
            .any(|r| norm_at >= r.new_char_index && norm_at < r.new_char_index + r.new_char_len);
        if !in_nfc_change {
            return false;
        }
        let orig_at = nfc.map_rewritten_to_original(norm_at, 0).0;
        raw_defects.iter().any(|d| d.at == orig_at)
    };
    answer.foreign_letters.retain(|l| !from_nfc_ligature(l.at));
    answer
        .out_of_inventory_letters
        .retain(|l| !from_nfc_ligature(l.at));
    if answer.status == Status::OtherScript && answer.foreign_letters.is_empty() {
        answer.status = pre.0;
        answer.form = pre.1;
        answer.limits = pre.2;
        answer.unsegmentable_at = pre.3;
    }
}

#[inline(never)]
fn remap_check_offsets(
    answer: &mut CheckResult,
    nfc_rw: Option<&EquivalenceRewrite>,
    eq_rw: Option<&EquivalenceRewrite>,
) {
    if let Some(u) = &mut answer.unsegmentable_at {
        let (c, b) = map_sent_to_raw(u.char_index, u.offset, nfc_rw, eq_rw);
        u.char_index = c;
        u.offset = b;
    }
    if let Some(fix) = &mut answer.fix {
        for c in &mut fix.changes {
            c.at = map_sent_to_raw(c.at, 0, nfc_rw, eq_rw).0;
        }
    }
    for l in &mut answer.foreign_letters {
        l.at = map_sent_to_raw(l.at, 0, nfc_rw, eq_rw).0;
    }
    for l in &mut answer.out_of_inventory_letters {
        l.at = map_sent_to_raw(l.at, 0, nfc_rw, eq_rw).0;
    }
}

/// The limit a rejected word carries when its swapped form could not be decided.
pub(super) const SCRIPT_CHECK_INCOMPLETE: &str = "script_check_incomplete";

/// Whether the language turned the word down: it was searched and not found, or the orthography cannot hold a letter of it.
pub(super) fn rejected(status: Status, limits: &[String]) -> bool {
    status == Status::Misspelled || (status == Status::Incomplete && limits == ["invalid_shape"])
}

/// Flags a rejected word's wrong-script letters: `wrong-script` with a fix when the grammar accepts the swapped word.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn flag_script(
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
            };
            return;
        }
        // A swapped word a bound stopped may still be a repair: say so rather than keep the status alone.
        if judged.status == Status::Incomplete && judged.limits.iter().any(|l| l != "invalid_shape")
        {
            answer.limits.push(SCRIPT_CHECK_INCOMPLETE.to_string());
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

/// Answers one `check` request. Words are checked in request order; a cancel stops the run and the checks it did not
/// reach are `skipped`. The request's work, time and memory bounds are per word, as everywhere.
pub(crate) fn run(
    session: &Session,
    request: &CheckRequest,
    bounds: &Bounds,
) -> Result<CheckAnswer, ErrorBody> {
    if session.is_multi_grammar()
        && ((request.checks.is_empty() && request.languages.is_none())
            || request
                .checks
                .iter()
                .any(|c| c.runs.is_none() && c.languages.is_none() && request.languages.is_none()))
    {
        return Err(ErrorBody::new(
            crate::envelope::ErrorCode::BadRequest,
            "this session holds multiple grammars; \"languages\" is required",
        )
        .with_field("reason", "languages_required"));
    }
    let mut verdicts = Verdicts::new(session, bounds);
    let mut marked: HashSet<(Option<usize>, String)> = HashSet::new();
    let mut results = Vec::with_capacity(request.checks.len());
    let mut stop_reason = None;
    for check in &request.checks {
        if bounds.is_cancelled() || verdicts.cancelled {
            stop_reason = Some(StopReason::Cancelled);
            results.push(result(Status::Skipped));
            continue;
        }
        let one = check_one(session, request, check, &mut verdicts, &mut marked)?;
        // A cancel that cut this word short makes its answer undecided, which `incomplete` already says.
        results.push(one);
    }
    if stop_reason.is_none() && verdicts.cancelled {
        stop_reason = Some(StopReason::Cancelled);
    }
    if request.checks.is_empty() && bounds.is_cancelled() {
        stop_reason = Some(StopReason::Cancelled);
    }
    let lexicon_hashes: Vec<String> = (0..session.grammar_count())
        .map(|i| match &verdicts.views[i] {
            Some(view) => view.lexicon_hash.clone(),
            None => session.lexicon_content_hash_of(i),
        })
        .collect();
    let hash_refs: Vec<&str> = lexicon_hashes.iter().map(String::as_str).collect();
    let inputs_stamp = session.inputs_stamp_with_hashes(
        bounds.marks(),
        &verdicts.lists,
        &hash_refs,
        bounds.text_policy().stamp_sha256.as_deref(),
    );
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
        results,
        wordforms: seen_count + extra_marked,
        stop_reason,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn describe_lists_the_request_fields_the_schema_has() {
        super::super::tests_support::assert_request_fields::<super::CheckRequest>(
            &super::REQUEST_FIELDS,
        );
    }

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
