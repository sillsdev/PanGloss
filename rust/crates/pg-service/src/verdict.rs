//! The word verdict: the one place a word is checked. Every adapter that asks whether a grammar accepts a word, the
//! CLI's `analyze-text`, the C ABI and the browser, asks here and reads the same answer.
//!
//! The policy is fixed, not per adapter: a root the grammar guesses is never evidence that a word is valid, so the
//! check never guesses. The answer depends on the grammar, the engine configuration and the supplied lexicon at one
//! revision.

use std::sync::Arc;

use pg_analyzer::{CheckStatus, LimitReason, WordCheck, WordChecker};
use pg_lexicon::Revision;
use pg_parse::{AnalysisProvenance, ParseOptions, StopReasons, WordAnalysis};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

pub use crate::verdict_cache::VerdictCache;
use crate::{Bounds, CallCtx, Session};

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
        let hit = self
            .overlay
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get_for(slot_idx, revision, word);
        if let Some(hit) = hit {
            return hit;
        }
        let budget = view.morpher.bounded_word_budget(&bounds.run_bounds());
        let run = pg_parse::ParseRun::default().budget(&budget);
        let (normal, _) = view
            .morpher
            .parse_word_run(word, &ParseOptions::default(), &run);
        let mut verdict = self.union_of(slot_idx, normal, None, &view.overridden, revision.clone());
        if budget.cancelled() {
            verdict.cancelled = true;
            verdict.status = Status::Incomplete;
        }
        let verdict = Arc::new(verdict);
        let stopped_by_request = bounds.names_a_bound() && verdict.stopped();
        if !verdict.timed_out && !verdict.cancelled && !stopped_by_request {
            self.overlay
                .verdicts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert_for(slot_idx, word, Arc::clone(&verdict));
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
