//! Staged `suggest`: the first-answer frame and the finished-answer cache.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use web_time::{Duration, Instant};

use super::{ScreenState, SuggestAnswer, SuggestGroup, SuggestRequest};
use crate::bounds::{Bounds, PartialSink};
use crate::suggest_cache::SuggestKey;
use crate::{AnswerBody, Session};

/// The `firstAnswerMs` that `ready.suggestStaging` recommends.
pub const RECOMMENDED_FIRST_ANSWER_MS: u64 = 1_000;
/// The `timeoutMs` that `ready.suggestStaging` recommends.
pub const RECOMMENDED_TIMEOUT_MS: u64 = 3_000;

/// One request's stage-1 state, shared by its language searches.
pub(super) struct Stage {
    at: Duration,
    sink: PartialSink,
    sent: Cell<bool>,
    word: String,
    screen: Option<ScreenState>,
    prior: RefCell<Vec<SuggestGroup>>,
}

impl Stage {
    /// `None` unless the request asked for a first answer and the call can carry one.
    pub(super) fn of(
        request: &SuggestRequest,
        bounds: &Bounds,
        word: String,
        screen: Option<ScreenState>,
    ) -> Option<Self> {
        let at = Duration::from_millis(request.first_answer_ms?);
        Some(Self {
            at,
            sink: bounds.partial()?.clone(),
            sent: Cell::new(false),
            word,
            screen,
            prior: RefCell::new(Vec::new()),
        })
    }

    /// A language's finished group, kept for the snapshot of the languages after it.
    pub(super) fn finished(&self, group: &SuggestGroup) {
        self.prior.borrow_mut().push(group.clone());
    }

    /// Sends stage 1 once, when `firstAnswerMs` has passed. `current` is built only then.
    pub(super) fn checkpoint(&self, started: Instant, current: impl FnOnce() -> SuggestGroup) {
        if self.sent.get() || started.elapsed() < self.at {
            return;
        }
        self.sent.set(true);
        let mut results = self.prior.borrow().clone();
        results.push(current());
        let max_edits_applied = results
            .iter()
            .map(|g| g.max_edits_applied)
            .max()
            .unwrap_or(0);
        self.sink.send(AnswerBody::Suggest(SuggestAnswer {
            word: self.word.clone(),
            screen: self.screen,
            max_edits_applied,
            results,
            stage: Some(1),
        }));
    }
}

/// The cache key of `request`: spelling marks are keyed by their documents' hashes, a cost table by its id and version.
pub(super) fn key_of(session: &Session, request: &SuggestRequest, bounds: &Bounds) -> SuggestKey {
    use unicode_normalization::UnicodeNormalization;
    SuggestKey {
        grammar_id: session.grammar_id().to_string(),
        config_hash: session.config_hash().to_string(),
        revision: session.parse_view().0,
        word: request.word.nfd().collect(),
        languages: request.languages.clone(),
        max_suggestions: request
            .max_suggestions
            .unwrap_or(super::DEFAULT_SUGGESTIONS),
        max_edits: request.max_edits.unwrap_or(super::MAX_EDITS),
        cost_table: request
            .cost_table
            .as_ref()
            .map(|table| format!("{}@{}", table.id, table.version)),
        max_cost_bits: request.max_cost.map(f64::to_bits),
        marks: bounds
            .marks()
            .entries()
            .into_iter()
            .map(|entry| format!("{}:{}", entry.language, entry.source_sha256))
            .collect(),
    }
}

/// Whether a fresh search would repeat `answer`: every group finished with no limit noted and no screen build is still running.
pub(super) fn cacheable(answer: &SuggestAnswer) -> bool {
    answer
        .results
        .iter()
        .all(|group| group.complete && group.limits.is_empty())
        && match answer.screen {
            None | Some(ScreenState::Used | ScreenState::Refused) => true,
            Some(ScreenState::Unavailable) => !cfg!(feature = "screen"),
        }
}

/// The cached answer for `key`, as this request's final frame.
pub(super) fn lookup(session: &Session, key: &SuggestKey) -> Option<Arc<SuggestAnswer>> {
    session
        .suggestions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(key)
}

pub(super) fn keep(session: &Session, key: SuggestKey, answer: &SuggestAnswer) {
    session
        .suggestions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, Arc::new(answer.clone()));
}

#[cfg(test)]
#[path = "suggest_stage_tests.rs"]
mod tests;
