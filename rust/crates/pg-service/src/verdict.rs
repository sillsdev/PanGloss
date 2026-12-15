//! The word verdict: the one place a word is checked. Every adapter that asks whether a grammar accepts a word, the
//! CLI's `analyze-text`, the C ABI and the browser, asks here and reads the same answer.
//!
//! The policy is fixed, not per adapter: a root the grammar guesses is never evidence that a word is valid, so the
//! check never guesses. The answer depends on the grammar, the engine configuration and the supplied lexicon at one
//! revision, and the cache says so in its key.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use pg_analyzer::{CheckStatus, LimitReason, WordCheck, WordChecker};
use pg_lexicon::Revision;
use pg_parse::{AnalysisProvenance, ParseOptions, StopReasons, WordAnalysis};
use serde::Serialize;
use unicode_normalization::UnicodeNormalization;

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
    pub timed_out: bool,
    /// A cancel stopped the search; the verdict is incomplete and is never cached.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VerdictKey {
    grammar_id: String,
    config_hash: String,
    revision: Revision,
    word: String,
}

/// The most verdicts a session keeps; the oldest goes first.
const CACHE_CAPACITY: usize = 8192;

/// Verdicts for one lexicon revision. A new revision drops the old ones: a root added changes any word's answer.
#[derive(Default)]
pub struct VerdictCache {
    entries: HashMap<VerdictKey, Arc<WordVerdict>>,
    order: VecDeque<VerdictKey>,
}

impl VerdictCache {
    fn insert(&mut self, key: VerdictKey, verdict: Arc<WordVerdict>) {
        if self
            .order
            .front()
            .is_some_and(|oldest| oldest.revision != key.revision)
        {
            self.entries.clear();
            self.order.clear();
        }
        if self.order.len() >= CACHE_CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        if self.entries.insert(key.clone(), verdict).is_none() {
            self.order.push_back(key);
        }
    }
}

impl Session {
    /// The verdict on `word`, exact as written (the engine is case-exact and writing-system aware), computed once per
    /// lexicon revision under the call's cancel. A word that stopped on its deadline or a cancel is recomputed each time.
    pub fn check_word(&self, word: &str, ctx: &CallCtx) -> Arc<WordVerdict> {
        self.check_word_bounded(word, &Bounds::unbounded(ctx.cancel))
    }

    /// [`check_word`](Self::check_word) under a request's own per-word bounds and cancel. A verdict computed under a
    /// bound the request named is kept only when no limit stopped it, since a larger bound could have finished it.
    pub fn check_word_bounded(&self, word: &str, bounds: &Bounds) -> Arc<WordVerdict> {
        #[cfg(all(test, feature = "screen"))]
        asked::checked(word);
        let (revision, morpher, overridden) = self.parse_view();
        // The cache holds one verdict per NFD wordform; the engine matches in NFD, so the form asked changes nothing.
        let word: std::borrow::Cow<'_, str> = if unicode_normalization::is_nfd(word) {
            word.into()
        } else {
            word.nfd().collect::<String>().into()
        };
        let word: &str = &word;
        let key = VerdictKey {
            grammar_id: self.grammar_id().to_string(),
            config_hash: self.config_hash().to_string(),
            revision,
            word: word.to_string(),
        };
        let cache = self
            .verdicts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(hit) = cache.entries.get(&key) {
            return Arc::clone(hit);
        }
        drop(cache);
        let budget = morpher.bounded_word_budget(&bounds.run_bounds());
        let run = pg_parse::ParseRun::default().budget(&budget);
        let (normal, _) = morpher.parse_word_run(word, &ParseOptions::default(), &run);
        let mut verdict = self.union(normal, None, &overridden, key.revision.clone());
        if budget.cancelled() {
            verdict.cancelled = true;
            verdict.status = Status::Incomplete;
        }
        let verdict = Arc::new(verdict);
        let stopped_by_request = bounds.names_a_bound() && verdict.stopped();
        if !verdict.timed_out && !verdict.cancelled && !stopped_by_request {
            self.verdicts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(key, Arc::clone(&verdict));
        }
        verdict
    }

    /// The verdict on `word` when a proposer already confirmed the grammar's own roots: those answer for the official
    /// roots, and the parser adds the supplied ones. Not cached, since the proposer's answer is an input.
    pub fn check_word_proposed(&self, word: &str, official: OfficialOutcome) -> WordVerdict {
        let (revision, morpher, overridden) = self.parse_view();
        let normal = morpher.parse_word_opts(word, &ParseOptions::default());
        self.union(normal, Some(official), &overridden, revision)
    }

    fn union(
        &self,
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
                if !self.is_overridden(&analysis, &overridden) {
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
            timed_out,
            cancelled: false,
            candidates_generated,
            revision,
        }
    }

    fn is_overridden(&self, analysis: &WordAnalysis, overridden: &[&str]) -> bool {
        let Ok(root_index) = usize::try_from(analysis.root_morpheme_index) else {
            return false;
        };
        let Some(&root_morpheme) = analysis.morpheme_ids.get(root_index) else {
            return false;
        };
        self.grammar().entries.iter().any(|entry| {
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
        let verdict = self.check_word(word, &CallCtx { cancel: &cancel });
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

/// What one request asked of the word verdict and of the screen, kept by the tests that count asks (#1188).
#[cfg(all(test, feature = "screen"))]
pub(crate) mod asked {
    use std::cell::RefCell;

    use crate::candidates::Candidate;

    thread_local! {
        static LOG: RefCell<Option<(Vec<String>, Vec<String>)>> = const { RefCell::new(None) };
        static PER_CANDIDATE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// How many words the per-candidate screen (not the ball) was asked since `record`.
    pub(crate) fn per_candidate_count() -> usize {
        PER_CANDIDATE.with(std::cell::Cell::get)
    }

    pub(crate) fn per_candidate(chunk: &[Candidate]) {
        PER_CANDIDATE.with(|n| n.set(n.get() + chunk.len()));
    }

    /// Starts counting on this thread: the words asked of the verdict, then the words asked of the screen.
    pub(crate) fn record() {
        PER_CANDIDATE.with(|n| n.set(0));
        LOG.with(|log| *log.borrow_mut() = Some((Vec::new(), Vec::new())));
    }

    /// Stops counting and returns `(verdict asks, screen asks)`.
    pub(crate) fn take() -> (Vec<String>, Vec<String>) {
        LOG.with(|log| log.borrow_mut().take().expect("recording was started"))
    }

    pub(crate) fn checked(word: &str) {
        LOG.with(|log| {
            if let Some((verdicts, _)) = log.borrow_mut().as_mut() {
                verdicts.push(word.to_string());
            }
        });
    }

    pub(crate) fn screened(chunk: &[Candidate]) {
        LOG.with(|log| {
            if let Some((_, screen)) = log.borrow_mut().as_mut() {
                screen.extend(chunk.iter().map(|c| c.word.clone()));
            }
        });
    }
}
