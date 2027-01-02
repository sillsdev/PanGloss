//! Staged `suggest`: the first-answer frame and the finished-answer cache.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use web_time::{Duration, Instant};

use super::{
    ScreenState, Search, Source, StopReason, SuggestAnswer, SuggestGroup, SuggestRequest,
    SuggestStatus,
};
use crate::bounds::{Bounds, PartialSink};
use crate::morpheme_stats::CoverageState;
use crate::suggest_cache::SuggestKey;
use crate::{AnswerBody, Session};

/// The `firstAnswerMs` that `ready.suggestStaging` recommends.
pub const RECOMMENDED_FIRST_ANSWER_MS: u64 = 1_000;
/// The `timeoutMs` that `ready.suggestStaging` recommends.
pub const RECOMMENDED_TIMEOUT_MS: u64 = 3_000;

/// What a `partial` frame is built from: the groups the search has published so far.
struct State {
    sent: bool,
    done: bool,
    screen: Option<ScreenState>,
    document_coverage: Option<CoverageState>,
    prior: Vec<SuggestGroup>,
    current: Option<SuggestGroup>,
}

struct Shared {
    at: Duration,
    started: Instant,
    sink: PartialSink,
    word: String,
    state: Mutex<State>,
    /// `State::sent`, readable without the lock on the search's hot path.
    sent: AtomicBool,
    /// The request's cancel flag: a cancelled request sends no `partial`.
    cancel: pg_fst::work::CancelFlag,
    #[cfg(test)]
    skew: Duration,
    /// Test only: the skew counts once the search has published this many suggestions (0: at once), so the first poll after it sends a partial that has them.
    #[cfg(test)]
    skew_from_found: usize,
    #[cfg(test)]
    skewed: AtomicBool,
    wake: Condvar,
}

#[cfg(test)]
thread_local! {
    /// What the next `Stage::of` on this thread adds to the clock, and, if not 0, how many suggestions the search must have published before it counts; per thread, so tests sharing a process do not meet.
    static SKEW: std::cell::Cell<(u64, usize)> = const { std::cell::Cell::new((0, 0)) };
}

impl Shared {
    fn elapsed(&self) -> Duration {
        #[cfg(test)]
        let skew = if self.skew_from_found > 0 && !self.skewed.load(Ordering::Relaxed) {
            Duration::ZERO
        } else {
            self.skew
        };
        #[cfg(not(test))]
        let skew = Duration::ZERO;
        self.started.elapsed() + skew
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends stage 1 if it is due and not yet sent, under the lock, so `finish` waits for a frame in flight.
    fn emit_if_due(&self) {
        let mut state = self.lock();
        if state.sent
            || state.done
            || self.cancel.load(Ordering::Relaxed)
            || self.elapsed() < self.at
        {
            return;
        }
        state.sent = true;
        self.sent.store(true, Ordering::Relaxed);
        let mut results = state.prior.clone();
        results.extend(state.current.clone());
        let max_edits_applied = results
            .iter()
            .map(|g| g.max_edits_applied)
            .max()
            .unwrap_or(0);
        self.sink.send(AnswerBody::Suggest(SuggestAnswer {
            word: self.word.clone(),
            screen: state.screen,
            document_coverage: state.document_coverage,
            max_edits_applied,
            results,
            stage: Some(1),
        }));
    }

    fn finish(&self) {
        self.lock().done = true;
        self.wake.notify_all();
    }

    /// The timer thread: sleeps to `firstAnswerMs` whatever the search is doing, then sends stage 1.
    #[cfg(not(target_arch = "wasm32"))]
    fn keep_time(&self) {
        let mut state = self.lock();
        while !state.sent && !state.done {
            let left = self.at.saturating_sub(self.elapsed());
            if left.is_zero() {
                drop(state);
                self.emit_if_due();
                return;
            }
            state = self
                .wake
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// One request's stage-1 state: a timer sends it at `firstAnswerMs`, or the search's next poll where no thread exists.
pub(super) struct Stage {
    shared: Arc<Shared>,
    timer: Option<std::thread::JoinHandle<()>>,
}

impl Stage {
    /// `None` unless the request asked for a first answer and the call can carry one.
    pub(super) fn of(
        request: &SuggestRequest,
        bounds: &Bounds,
        word: String,
        document_coverage: Option<CoverageState>,
    ) -> Option<Self> {
        let shared = Arc::new(Shared {
            at: Duration::from_millis(request.first_answer_ms?),
            started: Instant::now(),
            sink: bounds.partial()?.clone(),
            word,
            state: Mutex::new(State {
                sent: false,
                done: false,
                screen: None,
                document_coverage,
                prior: Vec::new(),
                current: None,
            }),
            sent: AtomicBool::new(false),
            cancel: bounds.cancel_flag(),
            #[cfg(test)]
            skew: Duration::from_millis(SKEW.with(|skew| skew.get().0)),
            #[cfg(test)]
            skew_from_found: SKEW.with(|skew| skew.get().1),
            #[cfg(test)]
            skewed: AtomicBool::new(false),
            wake: Condvar::new(),
        });
        shared.emit_if_due();
        #[cfg(not(target_arch = "wasm32"))]
        let timer = {
            let timed = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("suggest-stage".to_string())
                .spawn(move || timed.keep_time())
                .ok()
        };
        #[cfg(target_arch = "wasm32")]
        let timer = None;
        Some(Self { shared, timer })
    }

    pub(super) fn set_screen(&self, screen: Option<ScreenState>) {
        self.shared.lock().screen = screen;
    }

    /// The running group as it stands.
    pub(super) fn publish(&self, group: SuggestGroup) {
        #[cfg(test)]
        let reached = group.suggestions.len() >= self.shared.skew_from_found;
        self.shared.lock().current = Some(group);
        // Test only: the skew counts from this publish, so the frame goes out now with this group, not at a timer's whim.
        #[cfg(test)]
        if reached && self.shared.skew_from_found > 0 {
            self.shared.skewed.store(true, Ordering::Relaxed);
            self.shared.emit_if_due();
        }
    }

    /// A language's finished group, kept for the snapshot of the languages after it.
    pub(super) fn finished(&self, group: &SuggestGroup) {
        let mut state = self.shared.lock();
        state.current = None;
        state.prior.push(group.clone());
    }

    /// Whether `firstAnswerMs` has passed with stage 1 not yet sent: the search publishes, then calls `emit`.
    pub(super) fn due(&self) -> bool {
        self.shared.elapsed() >= self.shared.at && !self.shared.sent.load(Ordering::Relaxed)
    }

    pub(super) fn emit(&self) {
        self.shared.emit_if_due();
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        self.shared.finish();
        if let Some(timer) = self.timer.take() {
            let _ = timer.join();
        }
    }
}

impl Search<'_> {
    /// The group as it stands, for a `partial` frame: not complete, stopped by `stage`.
    pub(super) fn snapshot(&self) -> SuggestGroup {
        let scoring_basis = self.scorer.scoring_basis(self.signals);
        let mut group = SuggestGroup {
            language: self.language.clone(),
            source: Source::Grammar,
            status: if self.found.is_empty() {
                SuggestStatus::None
            } else {
                SuggestStatus::Suggestions
            },
            max_edits_applied: self.max_edits,
            // The costed search runs on past `max` while it settles the order, and cuts to `max` only then; a partial never shows more than the final can.
            suggestions: self.found.iter().take(self.max).cloned().collect(),
            complete: false,
            stop_reason: Some(StopReason::Stage),
            limits: self.limits.clone(),
            candidates_tried: self.tried,
            verified: self.verified,
            screened_out: self.screened_out,
            candidates_made: self.made,
            weights: self.scorer.weights_used(),
            counts_loaded: scoring_basis.counts_loaded(),
            scoring_basis,
            screen: self.session.is_multi_grammar().then_some(self.screen),
        };
        super::capitals::apply(&mut group, self.typed, self.bounds);
        group
    }

    /// Hands the stage timer what this group has found, so a `partial` frame never waits on the search.
    pub(super) fn publish(&self) {
        if let Some(stage) = self.stage {
            stage.publish(self.snapshot());
        }
    }
}

fn casing_key(session: &Session, request: &SuggestRequest, bounds: &Bounds) -> Option<String> {
    let policy = bounds.text_policy();
    let Some(languages) = &request.languages else {
        return crate::verdict::casing_locale(policy, session.check_language()).map(str::to_string);
    };
    // Resolve each queried language to the spelling source casing uses, not slot 0.
    let mut locales: Vec<&str> = Vec::with_capacity(languages.len());
    for tag in languages {
        let language = session.spelling_source(tag).map(|(own, _)| own);
        locales.push(crate::verdict::casing_locale(policy, language).unwrap_or(""));
    }
    if locales.iter().all(|l| l.is_empty()) {
        None
    } else {
        Some(locales.join(","))
    }
}

const MAX_CONTEXT_SIDE_KEY: usize = 16;

fn context_cache_key(left: &[String], right: &[String]) -> u64 {
    if left.is_empty() && right.is_empty() {
        return 0;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    left[left.len().saturating_sub(MAX_CONTEXT_SIDE_KEY)..].hash(&mut h);
    right[..right.len().min(MAX_CONTEXT_SIDE_KEY)].hash(&mut h);
    h.finish()
}

fn morphlm_request_cache_key(
    session: &Session,
    request: &SuggestRequest,
    weights: &crate::suggest_weights::Weights,
) -> u64 {
    let base = crate::ranking::morphlm_cache_key(session, request.lm_units_per_nat);
    #[cfg(feature = "morphlm")]
    if base != 0 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        base.hash(&mut h);
        let mut mixed = false;
        for slot_idx in 0..session.grammar_count() {
            if session.morphlm_of(slot_idx).is_none() {
                continue;
            }
            let slot_w = super::effective_weights_for_slot(
                weights,
                session,
                slot_idx,
                session.check_language_of(slot_idx),
            );
            let weight = crate::ranking::effective_lm_units_per_nat(Some(
                request
                    .lm_units_per_nat
                    .unwrap_or_else(|| slot_w.lm_units_per_nat()),
            ));
            let cfg = request.morphlm_scoring_config_with_defaults(slot_w.morphlm_scoring_config());
            if weight > 0.0 || slot_w.lm_units_per_nat() > 0.0 || !cfg.is_s0_default() {
                mixed = true;
                slot_idx.hash(&mut h);
                (weight + 0.0).to_bits().hash(&mut h);
                if weight > 0.0 && !cfg.is_s0_default() {
                    (cfg.affix_weight + 0.0).to_bits().hash(&mut h);
                    (cfg.bayes_lift_alpha + 0.0).to_bits().hash(&mut h);
                    (cfg.entropy_gate_strength + 0.0).to_bits().hash(&mut h);
                    (cfg.temperature + 0.0).to_bits().hash(&mut h);
                }
            }
        }
        if mixed {
            return h.finish();
        }
    }
    #[cfg(not(feature = "morphlm"))]
    let _ = weights;
    base
}

fn effective_weights_identity(
    session: &Session,
    weights: &crate::suggest_weights::Weights,
) -> String {
    let base = weights.identity();
    if matches!(weights, crate::suggest_weights::Weights::Host(_)) {
        return base;
    }
    let pack_slots: Vec<String> = (0..session.grammar_count())
        .filter_map(|i| {
            session
                .speller_weights_of(i)
                .map(|w| format!("{i}:{}", w.id()))
        })
        .collect();
    if pack_slots.is_empty() {
        base
    } else {
        format!("{base}|pack:{}", pack_slots.join(","))
    }
}

/// The cache key of `request`: spelling marks are keyed by their documents' hashes, a cost table by its content hash, the weights by their identity.
pub(crate) fn key_of(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    training_key: u64,
    slot_revisions: Vec<(usize, pg_lexicon::Revision)>,
    weights: &crate::suggest_weights::Weights,
) -> SuggestKey {
    use unicode_normalization::UnicodeNormalization;
    let primary_revision = slot_revisions
        .first()
        .map_or_else(|| session.lexicon_revision_of(0), |(_, r)| r.clone());
    SuggestKey {
        grammar_id: session.grammar_id().to_string(),
        config_hash: session.config_hash().to_string(),
        revision: primary_revision,
        slot_revisions: if session.is_multi_grammar() {
            slot_revisions
        } else {
            Vec::new()
        },
        word: request.word.nfd().collect(),
        languages: request.languages.clone(),
        max_suggestions: request
            .max_suggestions
            .unwrap_or(super::DEFAULT_SUGGESTIONS),
        max_edits: request.max_edits.unwrap_or(super::MAX_EDITS),
        cost_table: request
            .cost_table
            .as_ref()
            .map(|table| table.content_hash_hex()),
        max_cost_bits: request.max_cost.map(f64::to_bits),
        max_candidates: request.max_candidates,
        training: training_key,
        weights: effective_weights_identity(session, weights),
        morphlm: morphlm_request_cache_key(session, request, weights),
        context_hash: context_cache_key(&request.context_left, &request.context_right),
        marks: bounds
            .marks()
            .entries()
            .into_iter()
            .map(|entry| format!("{}:{}", entry.language, entry.source_sha256))
            .chain(bounds.lists().identities())
            .collect(),
        casing: casing_key(session, request, bounds),
    }
}

/// Whether a fresh search would repeat `answer`: every group finished with no limit noted and no screen build is still running.
pub(super) fn cacheable(answer: &SuggestAnswer) -> bool {
    let screen_ok = |s: Option<ScreenState>| match s {
        None
        | Some(
            ScreenState::Used
            | ScreenState::Refused
            | ScreenState::TooCostly
            | ScreenState::Absent
            | ScreenState::Failed,
        ) => true,
        Some(ScreenState::Building | ScreenState::RootsSupplied) => false,
    };
    answer
        .results
        .iter()
        .all(|group| group.complete && group.limits.is_empty() && screen_ok(group.screen))
        && screen_ok(answer.screen)
}

/// The cached answer for `key`, as this request's final frame.
pub(super) fn lookup(session: &Session, key: &SuggestKey) -> Option<Arc<SuggestAnswer>> {
    session
        .overlay
        .suggestions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(key)
}

pub(super) fn keep(session: &Session, key: SuggestKey, answer: &SuggestAnswer) {
    let mut unranked = answer.clone();
    unranked.document_coverage = None;
    unranked.stage = None;
    for group in &mut unranked.results {
        if group.source == Source::Grammar {
            group.scoring_basis.morph_lm = false;
            group.suggestions.sort_by_key(|s| s.search_index);
            for suggestion in &mut group.suggestions {
                suggestion.cost_units = suggestion.base_cost_units;
                suggestion.penalty_units = 0;
                suggestion.analyses = None;
            }
        }
    }
    session
        .overlay
        .suggestions
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(key, Arc::new(unranked));
}

#[cfg(test)]
#[path = "suggest_stage_tests.rs"]
mod tests;
