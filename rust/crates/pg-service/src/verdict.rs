//! The word verdict: the one place a word is checked. Every adapter that asks whether a grammar accepts a word, the
//! CLI's `analyze-text`, the C ABI and the browser, asks here and reads the same answer.
//!
//! The policy is fixed, not per adapter: a root the grammar guesses is never evidence that a word is valid, so the
//! check never guesses. The answer depends on the grammar, the engine configuration and the supplied lexicon at one
//! revision.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use pg_analyzer::intake::{judge_case_policy, CaseEval, FormOutcome, PreparedToken};
use pg_analyzer::rewrite::{is_turkic_locale, lowercase_for_locale};
use pg_analyzer::{CaseForm, CasePolicy, CheckStatus, LimitReason, WordCheck, WordChecker};
use pg_lexicon::Revision;
use pg_parse::{AnalysisProvenance, ParseOptions, StopReasons, UnsegmentableAt, WordAnalysis};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

use crate::held_word_lists::Listed;
use crate::text_policy::TextPolicySnapshot;
pub use crate::verdict_cache::VerdictCache;
use crate::{Bounds, CallCtx, ForeignLetter, ScriptFix, Session, Source, SpellingMark};

/// What a check concludes. The vocabulary is the resident `check` op's (#911): a word verdict produces `accepted`,
/// `misspelled` and `incomplete`; the others describe a span or a text, and are the vocabulary's, not this module's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// The grammar analyses the word.
    Accepted,
    /// The search finished and the grammar has no analysis for the word.
    Misspelled,
    /// No language of the span accepts the word, and none was chosen for it.
    UnknownLanguage,
    /// Different parts of the span are accepted by different languages.
    Mixed,
    /// The search stopped (a cap, a timeout, a word outside the orthography) before it could say.
    Incomplete,
    /// The word was not checked.
    Skipped,
    /// The grammar rejects the word as sent but accepts it with its look-alike letters from another script replaced.
    WrongScript,
    /// The person asked for this word not to be flagged: it is neither right nor wrong, and nothing is offered for it.
    Ignored,
    /// The grammar rejects the word and every letter of it is in a script the language does not use, with no look-alike swap that makes it a word (a foreign word, not a misspelling).
    OtherScript,
}

/// The analyses a grammar and a lexicon revision give one exact wordform.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordVerdict {
    pub status: Status,
    /// Each analysis as its `(morphemes, glosses)` text pair, in `structured` order.
    pub analyses: Vec<(String, String)>,
    pub structured: Vec<WordAnalysis>,
    pub capped: bool,
    /// The retained-capture ceiling (not the step cap) stopped the search; `capped` is also true then.
    pub capture_capped: bool,
    /// The per-word retained parser-state memory budget interrupted the search; `capped` is also true then.
    pub word_mem_capped: bool,
    pub invalid_shape: bool,
    /// NFD character index where segmentation stopped; internal to `ops::check` and omitted from `WordVerdict` JSON.
    #[serde(skip)]
    pub invalid_shape_position: Option<usize>,
    pub timed_out: bool,
    /// A cancel stopped the search; the verdict is incomplete and is never cached.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    /// True when an analysis carries the guess mark; the check never asks the parser to guess, so it is false.
    pub guessed: bool,
    pub candidates_generated: usize,
    /// Parser work steps consumed by the search; internal to `ops::parse` and omitted from `WordVerdict` JSON.
    #[serde(skip)]
    pub work_steps: usize,
    /// Whether `push_unique` dropped duplicate analyses from the raw parse; internal to `ops::parse`.
    #[serde(skip)]
    pub had_duplicates: bool,
    /// The supplied-lexicon revision the verdict was computed at.
    pub revision: Revision,
}

impl WordVerdict {
    /// Whether a limit or a cancel cut the search short, so the word's absence of analyses proves nothing. A word the
    /// orthography cannot hold (`invalid_shape`) was never searched and is not a stop.
    pub fn stopped(&self) -> bool {
        self.capped
            || self.capture_capped
            || self.word_mem_capped
            || self.timed_out
            || self.cancelled
    }

    /// The limits that stopped the search, in the order the text analysis reports them.
    pub fn limits(&self) -> Vec<LimitReason> {
        [
            (self.capped, LimitReason::Capped),
            (self.capture_capped, LimitReason::CaptureCapped),
            (self.timed_out, LimitReason::TimedOut),
            (self.invalid_shape, LimitReason::InvalidShape),
        ]
        .into_iter()
        .filter_map(|(present, reason)| present.then_some(reason))
        .collect()
    }
}

/// A confirmed analysis of the grammar's own roots made by a proposer in front of the parser; the parser then supplies
/// the supplied roots only.
#[derive(Debug, Clone)]
pub struct OfficialOutcome {
    pub analyses: Vec<(String, String)>,
    pub structured: Vec<WordAnalysis>,
    pub candidates_generated: usize,
    /// Which limits stopped the confirming parser; `analyses` is empty by omission when any is set, and each reason surfaces as the verdict's flag of the same name.
    pub confirmation_stop: StopReasons,
}

impl Session {
    /// How many verdicts the cache holds, for tests that prove a word was never searched.
    #[cfg(test)]
    pub(crate) fn cached_verdicts(&self) -> usize {
        self.overlay
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Verdict cache counters, for tests that prove `check` and `parse` share entries.
    #[cfg(test)]
    pub(crate) fn verdict_cache_stats(&self) -> crate::second_chance_cache::CacheStats {
        self.overlay
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats()
    }

    /// How many times `check` or `parse_readings` invoked `parse_word_run`, for tests.
    #[cfg(test)]
    pub(crate) fn parse_runs(&self) -> usize {
        self.overlay.parse_runs()
    }

    pub(crate) fn cached_verdict_of(
        &self,
        slot_idx: usize,
        revision: &Revision,
        word: &str,
    ) -> Option<Arc<WordVerdict>> {
        self.overlay
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_for(slot_idx, revision, word)
    }

    pub(crate) fn cache_verdict_of(&self, slot_idx: usize, word: &str, verdict: Arc<WordVerdict>) {
        self.overlay
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert_for(slot_idx, word, verdict);
    }

    /// Builds a [`WordVerdict`] from one `parse_word_run` outcome with `check`'s dedup semantics,
    /// recording `work_steps` and whether any duplicate analysis was dropped (`had_duplicates`).
    pub(crate) fn verdict_from_outcome(
        normal: pg_parse::ParseOutcome,
        cancelled: bool,
        revision: Revision,
    ) -> WordVerdict {
        let raw_len = normal.structured.len();
        let mut analyses = Vec::with_capacity(normal.analyses.len());
        let mut structured = Vec::with_capacity(raw_len);
        for (pair, analysis) in normal.analyses.into_iter().zip(normal.structured) {
            push_unique(&mut analyses, &mut structured, pair, analysis);
        }
        let had_duplicates = structured.len() != raw_len;
        let status = if cancelled {
            Status::Incomplete
        } else if !structured.is_empty() {
            Status::Accepted
        } else if normal.capped
            || normal.capture_capped
            || normal.word_mem_capped
            || normal.invalid_shape
            || normal.timed_out
        {
            Status::Incomplete
        } else {
            Status::Misspelled
        };
        WordVerdict {
            status,
            guessed: structured.iter().any(|analysis| analysis.guessed),
            analyses,
            structured,
            capped: normal.capped,
            capture_capped: normal.capture_capped,
            word_mem_capped: normal.word_mem_capped,
            invalid_shape: normal.invalid_shape,
            invalid_shape_position: normal.invalid_shape_position,
            timed_out: normal.timed_out,
            cancelled,
            candidates_generated: normal.candidates_generated,
            work_steps: normal.work_steps,
            had_duplicates,
            revision,
        }
    }

    /// The verdict on `word`, exact as written (the engine is case-exact and writing-system aware), computed once per
    /// lexicon revision under the call's cancel. A word that stopped on its deadline or a cancel is recomputed each time.
    pub fn check_word(&self, word: &str, ctx: &CallCtx) -> Arc<WordVerdict> {
        self.check_word_bounded(word, &Bounds::unbounded(ctx.cancel))
    }

    /// [`check_word`](Self::check_word) under a request's own per-word bounds and cancel.
    pub fn check_word_bounded(&self, word: &str, bounds: &Bounds) -> Arc<WordVerdict> {
        self.check_word_bounded_of(0, word, bounds)
    }

    pub(crate) fn check_word_bounded_of(
        &self,
        slot_idx: usize,
        word: &str,
        bounds: &Bounds,
    ) -> Arc<WordVerdict> {
        let view = self.parse_view_of(slot_idx);
        self.check_word_in_view_of(slot_idx, word, bounds, &view)
    }

    /// [`check_word_bounded_of`](Self::check_word_bounded_of) against one snapshotted lexicon view.
    pub(crate) fn check_word_in_view_of(
        &self,
        slot_idx: usize,
        word: &str,
        bounds: &Bounds,
        view: &crate::session::ParseView,
    ) -> Arc<WordVerdict> {
        let revision = &view.revision;
        // The cache holds one verdict per `(slot_idx, NFD wordform)`; the engine matches in NFD, so the form asked changes nothing.
        let word: std::borrow::Cow<'_, str> = if unicode_normalization::is_nfd(word) {
            word.into()
        } else {
            word.nfd().collect::<String>().into()
        };
        let word: &str = &word;
        if let Some(hit) = self.cached_verdict_of(slot_idx, revision, word) {
            return hit;
        }
        let budget = view.morpher.bounded_word_budget(&bounds.run_bounds());
        let run = pg_parse::ParseRun::default().budget(&budget);
        #[cfg(test)]
        self.overlay.record_parse_run();
        let (normal, _) = view
            .morpher
            .parse_word_run(word, &ParseOptions::default(), &run);
        let verdict = Arc::new(Self::verdict_from_outcome(
            normal,
            budget.cancelled(),
            revision.clone(),
        ));
        let stopped_by_request = bounds.names_a_bound() && verdict.stopped();
        if !verdict.timed_out && !verdict.cancelled && !stopped_by_request {
            self.cache_verdict_of(slot_idx, word, Arc::clone(&verdict));
        }
        verdict
    }

    /// The verdict on `word` when a proposer already confirmed the grammar's own roots: those answer for the official
    /// roots, and the parser adds the supplied ones. Not cached, since the proposer's answer is an input.
    pub fn check_word_proposed(&self, word: &str, official: OfficialOutcome) -> WordVerdict {
        let view = self.parse_view();
        let normal = view.morpher.parse_word_opts(word, &ParseOptions::default());
        self.union_of(0, normal, Some(official), &view.overridden, view.revision)
    }

    fn union_of(
        &self,
        slot_idx: usize,
        normal: pg_parse::ParseOutcome,
        official: Option<OfficialOutcome>,
        overridden: &[String],
        revision: Revision,
    ) -> WordVerdict {
        let overridden: Vec<&str> = overridden.iter().map(String::as_str).collect();
        let mut analyses = Vec::new();
        let mut structured = Vec::new();
        let mut candidates_generated = normal.candidates_generated;
        let work_steps = normal.work_steps;
        let confirmation_stop = official
            .as_ref()
            .map_or_else(StopReasons::default, |official| official.confirmation_stop);
        if let Some(official) = official {
            candidates_generated += official.candidates_generated;
            for (pair, analysis) in official.analyses.into_iter().zip(official.structured) {
                if !self.is_overridden_of(slot_idx, &analysis, &overridden) {
                    push_unique(&mut analyses, &mut structured, pair, analysis);
                }
            }
            for (pair, analysis) in normal.analyses.into_iter().zip(normal.structured) {
                if !matches!(analysis.provenance, AnalysisProvenance::Grammar) {
                    push_unique(&mut analyses, &mut structured, pair, analysis);
                }
            }
        } else {
            for (pair, analysis) in normal.analyses.into_iter().zip(normal.structured) {
                push_unique(&mut analyses, &mut structured, pair, analysis);
            }
        }
        let capped = normal.capped || confirmation_stop.capped || confirmation_stop.capture_capped;
        let capture_capped = normal.capture_capped || confirmation_stop.capture_capped;
        let word_mem_capped = normal.word_mem_capped || confirmation_stop.word_mem_capped;
        let invalid_shape = normal.invalid_shape || confirmation_stop.invalid_shape;
        let invalid_shape_position = normal.invalid_shape_position;
        let timed_out = normal.timed_out || confirmation_stop.timed_out;
        let stopped = capped || capture_capped || word_mem_capped || invalid_shape || timed_out;
        let status = if !structured.is_empty() {
            Status::Accepted
        } else if stopped {
            Status::Incomplete
        } else {
            Status::Misspelled
        };
        WordVerdict {
            status,
            guessed: structured.iter().any(|analysis| analysis.guessed),
            analyses,
            structured,
            capped,
            capture_capped,
            word_mem_capped,
            invalid_shape,
            invalid_shape_position,
            timed_out,
            cancelled: false,
            candidates_generated,
            work_steps,
            had_duplicates: false,
            revision,
        }
    }

    fn is_overridden_of(
        &self,
        slot_idx: usize,
        analysis: &WordAnalysis,
        overridden: &[&str],
    ) -> bool {
        let Ok(root_index) = usize::try_from(analysis.root_morpheme_index) else {
            return false;
        };
        let Some(&root_morpheme) = analysis.morpheme_ids.get(root_index) else {
            return false;
        };
        self.grammar_of(slot_idx).entries.iter().any(|entry| {
            entry.morpheme.0 == root_morpheme && overridden.contains(&entry.authored_id.as_str())
        })
    }
}

fn push_unique(
    pairs: &mut Vec<(String, String)>,
    structured: &mut Vec<WordAnalysis>,
    pair: (String, String),
    analysis: WordAnalysis,
) {
    if structured
        .iter()
        .zip(pairs.iter())
        .any(|(existing_analysis, existing_pair)| {
            existing_analysis == &analysis && existing_pair == &pair
        })
    {
        return;
    }
    pairs.push(pair);
    structured.push(analysis);
}

impl WordChecker for Session {
    fn check(&self, word: &str) -> WordCheck {
        let cancel = crate::CancelToken::new();
        let verdict = self.check_word(
            word,
            &CallCtx {
                cancel: &cancel,
                marks: None,
            },
        );
        WordCheck {
            status: match verdict.status {
                Status::Accepted => CheckStatus::Valid,
                Status::Incomplete => CheckStatus::Incomplete,
                _ => CheckStatus::NoAnalysis,
            },
            analyses: verdict.structured.len(),
            limits: verdict.limits(),
        }
    }
}

/// The limit a rejected word carries when its swapped form could not be decided.
pub(crate) const SCRIPT_CHECK_INCOMPLETE: &str = "script_check_incomplete";

/// Whether the language turned the word down: searched and not found, or unsegmentable orthography.
pub(crate) fn rejected(status: Status, limits: &[String]) -> bool {
    status == Status::Misspelled || (status == Status::Incomplete && limits == ["invalid_shape"])
}

fn outcome_of(verdict: &WordVerdict) -> FormOutcome {
    if verdict.status == Status::Accepted {
        FormOutcome::Accepted
    } else if verdict.stopped() {
        FormOutcome::Stopped
    } else if verdict.invalid_shape {
        FormOutcome::Unsearchable
    } else {
        FormOutcome::Rejected
    }
}

fn limit_reason_code(reason: LimitReason) -> &'static str {
    match reason {
        LimitReason::Capped => "capped",
        LimitReason::CaptureCapped => "capture_capped",
        LimitReason::TimedOut => "timed_out",
        LimitReason::InvalidShape => "invalid_shape",
        LimitReason::AlternativesCapped => "alternatives_capped",
        LimitReason::SuggestionsCapped => "suggestions_capped",
    }
}

/// Request-scoped verdicts keyed by `(grammar_slot, nfd_word)`, with lazy per-slot lexicon snapshots
/// and one held word-list snapshot.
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

    pub(crate) fn of_bounded(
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

/// One language's verdict on a word under the case policy: status, matching form, and any limits.
pub(crate) struct Judged {
    pub(crate) status: Status,
    pub(crate) form: Option<CaseForm>,
    pub(crate) limits: Vec<String>,
    pub(crate) invalid_shape_position: Option<usize>,
    /// Set when a person's decision decided the word and not the source: a FieldWorks mark or a word list.
    pub(crate) by: Option<Source>,
}

/// The casing language without a text policy: the source's, else the session's, and only when it cases I its own way, so that every other language keeps the Unicode rule and a dictionary its own case folding.
fn default_locale<'a>(session: &'a Session, held_language: Option<&'a str>) -> Option<&'a str> {
    held_language
        .or_else(|| session.check_language())
        .filter(|tag| is_turkic_locale(Some(tag)))
}

/// Resolves the effective [`CaseEval`] for a language from the active policy snapshot and request policy.
pub(crate) fn effective_case_eval<'a>(
    session: &'a Session,
    policy_snap: &'a TextPolicySnapshot,
    request_policy: Option<CasePolicy>,
    held_language: Option<&'a str>,
) -> CaseEval<'a> {
    if policy_snap.is_default() {
        return CaseEval {
            policy: request_policy.unwrap_or(CasePolicy::WrittenThenLower),
            title_case_only: false,
            locale: default_locale(session, held_language),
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

/// Resolves [`CaseEval`] when an explicit per-request override preserves the active policy's `locale`.
pub(crate) fn effective_case_eval_for_override<'a>(
    session: &'a Session,
    policy_snap: &'a TextPolicySnapshot,
    override_policy: Option<CasePolicy>,
    held_language: Option<&'a str>,
) -> CaseEval<'a> {
    if policy_snap.is_default() {
        return CaseEval {
            policy: override_policy.unwrap_or(CasePolicy::WrittenThenLower),
            title_case_only: false,
            locale: default_locale(session, held_language),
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
    CaseEval::from_override(override_policy, eff.normalization.case_policy, locale)
}

/// Prepares a token under the active text policy's ADR 0024 normalization and equivalences.
pub(crate) fn prepare_policy_word<'a>(
    policy_snap: &TextPolicySnapshot,
    raw_word: &'a str,
    raw_nfd: &'a str,
) -> PreparedToken<'a> {
    if policy_snap.is_default() {
        return PreparedToken::borrowed(raw_word, raw_nfd);
    }
    PreparedToken::prepare(
        raw_word,
        Some(raw_nfd),
        policy_snap.effective.normalization.unicode,
        &policy_snap.effective.normalization.equivalences,
    )
}

/// Remaps script/unsegmentable diagnostic coordinates from `pw.sent` back to caller-sent coordinates.
#[inline(never)]
pub(crate) fn remap_script_evidence(
    pw: &PreparedToken<'_>,
    unsegmentable_at: &mut Option<UnsegmentableAt>,
    fix: &mut Option<ScriptFix>,
    foreign_letters: &mut [ForeignLetter],
    out_of_inventory_letters: &mut [ForeignLetter],
) {
    if !pw.changed() {
        return;
    }
    if let Some(u) = unsegmentable_at {
        let (c, b) = pw.map_to_raw(u.char_index, u.offset);
        u.char_index = c;
        u.offset = b;
    }
    if let Some(f) = fix {
        for c in &mut f.changes {
            c.at = pw.map_to_raw(c.at, 0).0;
        }
    }
    for l in foreign_letters {
        l.at = pw.map_to_raw(l.at, 0).0;
    }
    for l in out_of_inventory_letters {
        l.at = pw.map_to_raw(l.at, 0).0;
    }
}

pub(crate) fn judge(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    word: &str,
    policy: CasePolicy,
) -> Judged {
    judge_with_case_eval_bounded(
        verdicts,
        slot_idx,
        word,
        CaseEval {
            policy,
            title_case_only: false,
            locale: None,
        },
        verdicts.bounds,
    )
}

pub(crate) fn judge_with_case_eval_bounded(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    word: &str,
    case_eval: CaseEval<'_>,
    call_bounds: &Bounds,
) -> Judged {
    let already_cancelled = verdicts.cancelled;
    let eval = judge_case_policy(
        word,
        case_eval,
        |form| verdicts.of_bounded(slot_idx, form, call_bounds),
        |verdict| outcome_of(verdict),
        |verdict| already_cancelled || verdict.cancelled,
    );
    if let Some((form, _)) = eval.accepted {
        return Judged {
            status: Status::Accepted,
            form: Some(form),
            limits: Vec::new(),
            invalid_shape_position: None,
            by: None,
        };
    }
    let status = if eval.incomplete {
        Status::Incomplete
    } else {
        Status::Misspelled
    };
    let limits = if status == Status::Incomplete {
        let mut reasons: Vec<String> = Vec::new();
        for (_, _, verdict) in &eval.outcomes {
            for reason in verdict.limits() {
                let code = limit_reason_code(reason);
                if !reasons.iter().any(|r| r == code) {
                    reasons.push(code.to_string());
                }
            }
        }
        reasons
    } else {
        Vec::new()
    };
    let invalid_shape_position = (status == Status::Incomplete)
        .then(|| {
            eval.outcomes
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

/// The person's decision on `word` (NFD) in `language` and the form it was found on.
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

/// Whether a person's decision keeps `word` from ever being offered as a correction.
pub(crate) fn never_offered(bounds: &Bounds, language: Option<&str>, word: &str) -> bool {
    let nfd: String = word.nfd().collect();
    matches!(
        spelling_mark(bounds.marks(), language, &nfd, CasePolicy::WrittenThenLower),
        Some((SpellingMark::Rejected, _))
    ) || matches!(
        bounds.lists().lookup(language, &nfd, true),
        Some((Listed::Ignored, _))
    )
}

/// Applies FieldWorks spelling marks and user word lists before consulting any grammar or dictionary.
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

pub(crate) fn judge_marked_with_case_eval(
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

/// The grammar's verdict on a word with marks and word lists checked first.
pub(crate) fn judge_with_marks(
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
        Some(marked),
        word,
        case_eval,
        verdicts.bounds,
    )
}

pub(crate) fn judge_with_marks_bounded(
    verdicts: &mut Verdicts<'_>,
    slot_idx: usize,
    language: Option<&str>,
    marked: Option<&mut HashSet<(Option<usize>, String)>>,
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
    if let Some(marked) = marked {
        for w in hit {
            marked.insert((Some(slot_idx), w));
        }
    }
    judged.unwrap_or_else(|| {
        judge_with_case_eval_bounded(verdicts, slot_idx, word, case_eval, call_bounds)
    })
}

/// One dictionary's verdict on a word under the case policy; a dictionary never stops short.
pub(crate) fn judge_dictionary(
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

pub(crate) fn judge_dictionary_with_case_eval(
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
