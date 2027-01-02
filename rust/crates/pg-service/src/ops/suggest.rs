//! `suggest`: spelling suggestions for one word, each one verified by the grammar. Wire shape and the search rules:
//! `docs/formats/serve-protocol.md`, "Op `suggest`". The candidates are made by `crate::candidates`; the verdict on
//! each is [`Session::check_word_bounded`] (so its verdict cache), and, on a build with `screen`, a candidate the
//! screen proves unparsable is skipped without a parse. This module owns the request, the language order, the
//! total deadline and what the answer says about how far the search got.

use std::collections::{HashMap, HashSet};
use std::iter::Peekable;
use std::sync::Arc;

use pg_analyzer::intake::CaseEval;
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::check::Verdicts;
use super::suggest_budget::{
    BudgetConfig, ChargeOutcome, StageMask, SuggestStage, SuggestWorkBudget,
};
use super::suggest_screen::screen_state_for_request;
use super::{suggest_dictionary, suggest_words};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind};
use crate::cost_table::{self, CostTable};
use crate::envelope::ErrorBody;
#[cfg(test)]
use crate::envelope::ErrorCode;
use crate::morpheme_stats::{LiveShape, Training};
use crate::ranking::{
    self, CandidateOrigin, CandidateScorer, SignalStore, SuggestFeatures, SuggestScore,
    SuggestSearchPolicy, SurfaceWordCounts,
};
use crate::session::Session;
use crate::suggest_weights::{SuggestWeights, Weights};
use crate::verdict::{
    casing_locale, judge_marked_with_case_eval, judge_with_case_eval_bounded, Status, WordVerdict,
};
use crate::{ScriptChange, Source, StopReason};

pub use super::suggest_screen::ScreenState;
pub use super::suggest_types::{
    describe, ScoringBasis, SuggestAnswer, SuggestGroup, SuggestMorph, SuggestReading,
    SuggestRequest, SuggestStatus, SuggestWeightsUsed, Suggestion, SuggestionKind,
    DEFAULT_SUGGESTIONS, DEFAULT_TIMEOUT_MS, MAX_CANDIDATES, MAX_EDITS, MAX_MAX_COST,
    MAX_SUGGESTIONS, MAX_TIMEOUT_MS, MAX_WORD_CHARS,
};

/// Maps `timeoutMs` to a `Duration`; `0` means no wall-clock deadline (`Duration::MAX`).
pub(super) fn timeout_duration(timeout_ms: Option<u64>) -> Duration {
    match timeout_ms {
        Some(0) => Duration::MAX,
        Some(ms) => Duration::from_millis(ms),
        None => Duration::from_millis(DEFAULT_TIMEOUT_MS),
    }
}

/// Candidates screened and then verified as one batch.
const CHUNK: usize = 64;
/// Most edits a search makes without the screen.
const MAX_EDITS_WITHOUT_SCREEN: u64 = 1;
/// Fallback oversampling window when dynamic swing cannot bound early stop in stage 2.
const STAGE2_UNBOUNDED_FALLBACK_MULT: usize = 4;
const STAGE2_UNBOUNDED_FALLBACK_CAP: usize = 64;
/// Most per-candidate screen rejections allowed in fallback mode before stopping with `work_limit`.
const MAX_FALLBACK_SCREENED: u64 = 200_000;
/// Most Tier-0 candidates inspected once at least one suggestion is already held and fewer than `max`.
const TIER0_TAIL_CAP: usize = CHUNK;

#[cfg(test)]
pub(crate) fn alphabet_of(session: &Session) -> Alphabet {
    session.alphabet_of(0).clone()
}

pub(crate) fn limit_code(reason: pg_analyzer::LimitReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .expect("a limit reason serializes to a string")
}

/// How the screen and ranking seam back one search.
#[derive(Clone, Copy)]
struct Screening<'a> {
    /// The request's first-answer state, when it asked for one and the call can carry it.
    stage: Option<&'a stage::Stage>,
    state: ScreenState,
    /// Whether the edit tiers may use the ball screen; off, they are screened candidate by candidate.
    ball: bool,
    scorer: &'a dyn CandidateScorer,
    signals: &'a SignalStore<'a>,
}

/// Active Phase-2 MorphLM rerank parameters; Phase 1 searches with the base scorer.
#[derive(Clone, Copy)]
pub(super) struct MorphLmRerank<'a> {
    #[cfg(feature = "morphlm")]
    pub(super) base: &'a crate::ranking::WeightedLinearScorer,
    #[cfg(feature = "morphlm")]
    pub(super) runtime: &'a Arc<crate::ranking::MorphLmRuntime>,
    #[cfg(feature = "morphlm")]
    pub(super) lm_units_per_nat: f64,
    #[cfg(feature = "morphlm")]
    pub(super) scoring: crate::ranking::MorphLmScoringConfig,
    #[cfg(not(feature = "morphlm"))]
    _marker: std::marker::PhantomData<&'a ()>,
}

/// Minimum Edit-1 survivor pool size when MorphLM reranking is active.
#[cfg(feature = "morphlm")]
const MORPHLM_EDIT1_OVERSAMPLE_MIN: usize = 20;
/// Lower bound on wall-clock time reserved for Phase-2 MorphLM context parsing and scoring.
#[cfg(feature = "morphlm")]
const MORPHLM_PHASE2_RESERVE_MIN: Duration = Duration::from_millis(100);
/// Upper bound on wall-clock time reserved for Phase-2 MorphLM context parsing and scoring.
#[cfg(feature = "morphlm")]
const MORPHLM_PHASE2_RESERVE_MAX: Duration = Duration::from_millis(300);

/// One language's search.
struct Search<'a> {
    session: &'a Session,
    slot_idx: usize,
    bounds: &'a Bounds,
    /// The language this group searches, whose marks a candidate is checked against.
    language: Option<String>,
    screen: ScreenState,
    started: Instant,
    timeout: Duration,
    max: usize,
    /// Wider survivor cap for Tier-0/Edit-1 when MorphLM reranking runs in Phase 2 (`None` leaves Edit-1 equal to `max`).
    edit1_oversample_max: Option<usize>,
    found: Vec<Suggestion>,
    limits: Vec<String>,
    tried: u64,
    /// The request's `maxCandidates` (bounds unique candidate generation in `CostedTier2`).
    work: Option<u64>,
    /// Per-stage deterministic parse/screen work budget.
    budget: SuggestWorkBudget,
    /// Stage currently charging against `budget`.
    budget_stage: SuggestStage,
    verified: u64,
    screened_out: u64,
    made: u64,
    stop: Option<StopReason>,
    /// Why the cost pool lost candidates (its generation was cut, or it reached its cap), when it did: the answer is then incomplete, as the uncosted lazy edit-2 tier's is when its deadline passes.
    pool_cut: Option<StopReason>,
    /// `max` was reached while candidates remained.
    more_after_full: bool,
    /// While set, reaching `max` stops a tier only at a candidate costing less than this, which no later raise of a cost can overtake; anything else is resolved after the tier.
    settle: Option<u64>,
    /// The word as sent, whose capitals a partial frame's suggestions take.
    typed: &'a str,
    /// The word's wrong-script swaps, which every suggestion lists.
    swaps: Vec<ScriptChange>,
    /// The first-answer state, when the request asked for one.
    stage: Option<&'a stage::Stage>,
    scorer: &'a dyn CandidateScorer,
    signals: &'a SignalStore<'a>,
    /// The verdicts of accepted words, held for this search when readings were asked for, so none is parsed again.
    kept: Option<HashMap<String, Arc<WordVerdict>>>,
    policy: SuggestSearchPolicy,
    /// The first stage whose candidates the search has not finished.
    stage_now: usize,
    /// Grammar candidates accepted during the edit-2 tier.
    stage2_accepted: usize,
    /// The edits this group's search makes, for a snapshot's `maxEditsApplied`.
    max_edits: u64,
    /// The edits the request asked for before any screen-less cap.
    requested_max_edits: u64,
    use_ball: bool,
    /// The ball screen's survivors for the edit tier now running; `None` screens candidate by candidate.
    ball: Option<crate::screen::BallFilter>,
    /// True when the last `ball_screen` call hit a cap or its own time slice and fell back.
    ball_limited: bool,
    /// Confusable rewrite words whose raw edit distance may exceed the active edit-1 ball filter.
    confusable_words: HashSet<String>,
    /// Separate cap on screened-out misses in fallback mode so `maxCandidates` is never starved by misses.
    fallback_screen_cap: u64,
}

impl<'a> Search<'a> {
    fn new(
        session: &'a Session,
        slot_idx: usize,
        bounds: &'a Bounds,
        screening: Screening<'a>,
        started: Instant,
        timeout: Duration,
        max: usize,
    ) -> Self {
        let policy = screening.scorer.suggest_policy(screening.signals);
        Self {
            session,
            slot_idx,
            bounds,
            language: None,
            screen: screening.state,
            started,
            timeout,
            max,
            edit1_oversample_max: None,
            found: Vec::new(),
            limits: Vec::new(),
            tried: 0,
            work: None,
            budget: SuggestWorkBudget::unbounded(),
            budget_stage: SuggestStage::Tier0,
            verified: 0,
            screened_out: 0,
            made: 0,
            stop: None,
            pool_cut: None,
            more_after_full: false,
            settle: None,
            typed: "",
            swaps: Vec::new(),
            stage: screening.stage,
            scorer: screening.scorer,
            signals: screening.signals,
            kept: None,
            policy,
            stage_now: 0,
            stage2_accepted: 0,
            max_edits: 0,
            requested_max_edits: 0,
            use_ball: screening.ball,
            ball: None,
            ball_limited: false,
            confusable_words: HashSet::new(),
            fallback_screen_cap: MAX_FALLBACK_SCREENED,
        }
    }

    /// Whether the search may stop with `max` suggestions held: with no dynamic signals, when the stages are strictly ordered; with dynamic signals, when no unseen candidate can score below the `max`-th best held score.
    fn may_stop(&self, from_stage: usize) -> bool {
        self.may_stop_with_floor(from_stage, None)
    }

    /// Wall-clock reserve kept for Phase 2 when oversampling Edit-1 under a finite deadline (`None` in deterministic mode).
    #[cfg(feature = "morphlm")]
    fn phase2_reserve(&self) -> Option<Duration> {
        if self.edit1_oversample_max.is_none() || self.timeout == Duration::MAX {
            return None;
        }
        let scaled =
            (self.timeout / 4).clamp(MORPHLM_PHASE2_RESERVE_MIN, MORPHLM_PHASE2_RESERVE_MAX);
        Some(scaled.min(self.timeout / 2))
    }

    /// True once `max` verified suggestions exist and remaining time is within the Phase-2 reserve.
    #[cfg(feature = "morphlm")]
    fn oversample_budget_spent(&self) -> bool {
        self.phase2_reserve()
            .is_some_and(|reserve| self.found.len() >= self.max && self.remaining() <= reserve)
    }

    /// True once `max` verified suggestions exist and remaining time is within the Phase-2 reserve.
    #[cfg(not(feature = "morphlm"))]
    fn oversample_budget_spent(&self) -> bool {
        false
    }

    /// Static Tier-0/Edit-1 survivor cap used when truncating so already-verified candidates are kept for Phase 2.
    pub(super) fn edit1_keep_max(&self) -> usize {
        self.edit1_oversample_max.unwrap_or(self.max)
    }

    /// Effective survivor cap for Tier-0/Edit-1 (`edit1_oversample_max` when MorphLM reranking is active and budget permits, else `self.max`).
    pub(super) fn edit1_target_max(&self) -> usize {
        if self.oversample_budget_spent() {
            self.max
        } else {
            self.edit1_keep_max()
        }
    }

    /// Like `Self::may_stop`, using `remaining_floor` as the tight lower bound for stage 2 when survivors are ordered prior-first.
    fn may_stop_with_floor(&self, from_stage: usize, remaining_floor: Option<u64>) -> bool {
        #[cfg(test)]
        if crate::suggest_weights::tests::NO_EARLY_STOP.with(std::cell::Cell::get) {
            return false;
        }
        let target_max = if from_stage <= 1 {
            self.edit1_target_max()
        } else {
            self.max
        };
        if self.found.len() < target_max {
            return false;
        }
        if !self.policy.has_dynamic_signals {
            return self.policy.stages_strictly_ordered;
        }
        let mut scores: Vec<u64> = self.found.iter().map(|s| s.cost_units).collect();
        scores.sort_unstable();
        // When Edit-1 is oversampled for MorphLM, keep checking the `self.max`-th best score against stage floors.
        let worst = scores[self.max - 1];
        let floor_settles = if from_stage == 2 {
            let active_floor = remaining_floor.unwrap_or(self.policy.stage_floors[2]);
            active_floor >= worst
        } else {
            self.policy.stage_floors[from_stage..]
                .iter()
                .all(|&floor| floor >= worst)
        };
        if floor_settles {
            return true;
        }
        // Bounded fallback when dynamic swing is unbounded or cannot yet rule out better unseen stage-2 candidates.
        if from_stage == 2 {
            let cap = self
                .max
                .saturating_mul(STAGE2_UNBOUNDED_FALLBACK_MULT)
                .min(STAGE2_UNBOUNDED_FALLBACK_CAP);
            if self.stage2_accepted >= cap {
                return true;
            }
        }
        false
    }

    /// Between tiers: with dynamic signals held, whether `max` suggestions are in hand that no candidate of `stage` or later can beat. `more` is whether such candidates exist.
    fn done_before(&mut self, stage: usize, more: bool) -> bool {
        self.stage_now = stage;
        if self.policy.has_dynamic_signals && self.may_stop(stage) {
            self.more_after_full |= more;
            return true;
        }
        false
    }

    /// True when accepted script, tier0, or edit-1 hits are guaranteed to outrank every edit-2 candidate, so edit-2 is skipped cleanly.
    fn tier_confidence_stops_before_edit2(&self) -> bool {
        #[cfg(test)]
        if crate::suggest_weights::tests::NO_EARLY_STOP.with(std::cell::Cell::get) {
            return false;
        }
        if self.found.is_empty() {
            return false;
        }
        let worst_held = self.found.iter().map(|s| s.cost_units).max().unwrap_or(0);
        self.policy.stages_strictly_ordered || self.policy.stage_floors[2] > worst_held
    }

    fn remaining(&self) -> Duration {
        if self.timeout == Duration::MAX {
            Duration::MAX
        } else {
            self.timeout.saturating_sub(self.started.elapsed())
        }
    }

    /// Wall-clock deadline when a finite timeout is active, or `None` when unlimited (`timeoutMs: 0`).
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.started.checked_add(self.timeout)
    }

    /// Budget for an edit-1 ball screen: half the remaining time when a deadline is active, or unbounded when no deadline is set.
    pub(super) fn edit_ball_limit(&self) -> Duration {
        if self.timeout == Duration::MAX {
            Duration::MAX
        } else {
            self.remaining() / 2
        }
    }

    /// Budget for an edit-2 ball screen: one quarter of the remaining time when a deadline is active, or unbounded when no deadline is set.
    pub(super) fn edit2_ball_limit(&self) -> Duration {
        if self.timeout == Duration::MAX {
            Duration::MAX
        } else {
            self.remaining() / 4
        }
    }

    /// Charges one parse against the active budget stage and keeps `tried` synchronized.
    pub(super) fn charge_parse(&mut self) -> bool {
        match self.budget.try_charge_parse(self.budget_stage, 1) {
            ChargeOutcome::Allowed => {
                self.tried += 1;
                true
            }
            ChargeOutcome::BudgetExhausted => {
                if self.stop.is_none() {
                    self.stop = Some(StopReason::WorkLimit);
                }
                false
            }
            ChargeOutcome::StageExhausted(_) => {
                if self.pool_cut.is_none() {
                    self.pool_cut = Some(StopReason::WorkLimit);
                }
                false
            }
        }
    }

    /// Sets both the unique-generation `work` bound and the parse-only work budget (used by tests).
    #[cfg(test)]
    pub(super) fn set_work_limit(&mut self, work: Option<u64>) {
        self.work = work;
        self.budget = SuggestWorkBudget::parse_only(work);
    }

    /// Latches why the search must stop now, if it must.
    fn stop_now(&mut self) -> bool {
        if let Some(stage) = self.stage {
            if stage.due() {
                stage.publish(self.snapshot());
                stage.emit();
            }
        }
        if self.stop.is_none() {
            if self.bounds.is_cancelled() {
                self.stop = Some(StopReason::Cancelled);
            } else if self.remaining().is_zero() {
                self.stop = Some(StopReason::Deadline);
            } else if self.budget.remaining_for(self.budget_stage) == 0 {
                if self.budget.remaining_total() == 0 {
                    self.stop = Some(StopReason::WorkLimit);
                } else if self.pool_cut.is_none() {
                    self.pool_cut = Some(StopReason::WorkLimit);
                }
            }
        }
        self.stop.is_some()
    }

    fn note(&mut self, limit: String) {
        if !self.limits.contains(&limit) {
            self.limits.push(limit);
        }
    }

    /// Runs the ball screen, for at most `limit`, ahead of the edit tier that follows. A cancel or the request's own deadline latches the stop; a ball that overran only its `limit`, or cannot decide, leaves the tier on the per-candidate screen.
    pub(super) fn ball_screen(
        &mut self,
        word: &str,
        alphabet: &Alphabet,
        edits: u8,
        limit: Duration,
    ) {
        use crate::screen::{Ball, Undecided};
        self.ball = None;
        self.ball_limited = false;
        if !self.use_ball || self.screen != ScreenState::Used || self.stop_now() {
            return;
        }
        let budget = limit.min(self.remaining());
        let Some((outcome, detail)) = super::suggest_screen::ball_filter_with_detail_for_words(
            self.session,
            self.slot_idx,
            word,
            edits,
            alphabet,
            self.bounds,
            budget,
        ) else {
            return;
        };
        match outcome {
            Ball::Filter(filter) => {
                if edits == 2 {
                    self.budget.deactivate(SuggestStage::RootNgram);
                }
                self.ball = Some(filter);
            }
            Ball::Undecided(why) => {
                if matches!(why, Undecided::Capped) {
                    self.ball_limited = true;
                }
                self.note(why.limit_code().to_string());
                if matches!(why, Undecided::Capped) {
                    if let Some(detail) = detail {
                        self.note(detail.limit_code().to_string());
                    }
                }
            }
            Ball::Stopped => {
                if self.bounds.is_cancelled() {
                    self.stop = Some(StopReason::Cancelled);
                } else if self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                } else {
                    self.ball_limited = true;
                    self.note("ball_stopped".to_string());
                    if let Some(detail) = detail {
                        self.note(detail.limit_code().to_string());
                    }
                }
            }
        }
    }

    /// The candidates of an edit tier the ball excludes, by position; `None` without a ball.
    fn ball_rejects(&mut self, chunk: &[Candidate]) -> Option<Vec<bool>> {
        let ball = self.ball.as_ref()?;
        if self.confusable_words.is_empty() {
            let res = super::suggest_screen::ball_excludes_words(
                self.session,
                self.slot_idx,
                ball,
                chunk.iter().map(|c| c.word.as_str()),
            )?;
            let _ = self
                .budget
                .try_charge_screen(self.budget_stage, chunk.len() as u64);
            return Some(res);
        }
        // Confusable rewrites may exceed the edit-1 ball radius, so screen them individually.
        let mut rejected = vec![false; chunk.len()];
        let mut normal_idx: Vec<usize> = Vec::new();
        let mut normal_words: Vec<&str> = Vec::new();
        let mut conf_idx: Vec<usize> = Vec::new();
        let mut conf_words: Vec<&str> = Vec::new();
        for (at, candidate) in chunk.iter().enumerate() {
            if self.confusable_words.contains(&candidate.word) {
                conf_idx.push(at);
                conf_words.push(candidate.word.as_str());
            } else {
                normal_idx.push(at);
                normal_words.push(candidate.word.as_str());
            }
        }
        if !normal_words.is_empty() {
            let res = super::suggest_screen::ball_excludes_words(
                self.session,
                self.slot_idx,
                ball,
                normal_words.into_iter(),
            )?;
            for (at, is_rej) in normal_idx.into_iter().zip(res) {
                rejected[at] = is_rej;
            }
        }
        if !conf_words.is_empty() {
            let res = super::suggest_screen::screen_rejects_words(
                self.session,
                self.slot_idx,
                self.bounds,
                conf_words.into_iter(),
                conf_idx.len(),
                || self.bounds.is_cancelled() || self.remaining().is_zero(),
            );
            for (at, is_rej) in conf_idx.into_iter().zip(res) {
                rejected[at] = is_rej;
            }
        }
        let _ = self
            .budget
            .try_charge_screen(self.budget_stage, chunk.len() as u64);
        Some(rejected)
    }

    /// The candidates the screen proves unparsable, by position. Anything it cannot say, or does not reach, stays in.
    fn screen_rejects(&mut self, chunk: &[Candidate]) -> Vec<bool> {
        let res = super::suggest_screen::screen_rejects_words(
            self.session,
            self.slot_idx,
            self.bounds,
            chunk.iter().map(|c| c.word.as_str()),
            chunk.len(),
            || self.bounds.is_cancelled() || self.remaining().is_zero(),
        );
        let _ = self
            .budget
            .try_charge_screen(self.budget_stage, chunk.len() as u64);
        res
    }

    /// Verifies and scores one candidate: `Some(Some((word_nfc, score)))` accepted, `Some(None)` rejected, `None` the search must stop.
    fn verify(
        &mut self,
        candidate: &Candidate,
        kind: SuggestionKind,
        raw_edit_cost_units: u64,
    ) -> Option<Option<(String, SuggestScore)>> {
        if self.stop_now() {
            return None;
        }
        // A wordform a person marked incorrect or ignored is never a correction.
        if super::check::never_offered(self.bounds, self.language.as_deref(), &candidate.word) {
            return Some(None);
        }
        let bounds = self.bounds.within(self.remaining());
        let verdict = self
            .session
            .check_word_bounded_of(self.slot_idx, &candidate.word, &bounds);
        self.verified += 1;
        if verdict.cancelled {
            self.stop = Some(StopReason::Cancelled);
            return None;
        }
        if verdict.timed_out && self.remaining().is_zero() {
            self.stop = Some(StopReason::Deadline);
            return None;
        }
        if verdict.status != Status::Accepted {
            for reason in verdict.limits() {
                if reason != pg_analyzer::LimitReason::InvalidShape {
                    self.note(limit_code(reason));
                }
            }
            return Some(None);
        }
        let word_nfc: String = candidate.word.nfc().collect();
        if let Some(kept) = &mut self.kept {
            kept.insert(word_nfc.clone(), Arc::clone(&verdict));
        }
        let score = self.scorer.score_suggest(
            &SuggestFeatures {
                word: &word_nfc,
                kind,
                edits: candidate.edits,
                raw_edit_cost_units,
                script_swapped: !self.swaps.is_empty(),
                origin: CandidateOrigin::Grammar,
                readings: &verdict.structured,
            },
            self.signals,
        );
        Some(Some((word_nfc, score)))
    }

    /// One tier of candidates in order. `false` means the search is over (a stop, or `max` suggestions found).
    pub(super) fn run_tier<I: Iterator<Item = Candidate>>(
        &mut self,
        tier: I,
        later_tiers: bool,
    ) -> bool {
        self.run_tier_inner(tier, later_tiers, false, None)
    }

    /// Runs Tier-0 with a bounded tail-fill cap when `1 <= found < max`, leaving later tiers free to run.
    fn run_tier0<I: Iterator<Item = Candidate>>(&mut self, tier: I, later_tiers: bool) -> bool {
        self.run_tier_inner(tier, later_tiers, false, Some(TIER0_TAIL_CAP))
    }

    /// Like `Self::run_tier`, skipping screening when `prescreened` candidates already survived `crate::screen::BallFilter`.
    fn run_tier_inner<I: Iterator<Item = Candidate>>(
        &mut self,
        tier: I,
        later_tiers: bool,
        prescreened: bool,
        tail_cap: Option<usize>,
    ) -> bool {
        self.run_tier_with_floors(tier, later_tiers, prescreened, None, tail_cap)
    }

    /// Like `Self::run_tier_inner`, passing optional prior-sorted stage-2 remaining lower bounds.
    pub(super) fn run_tier_with_floors<I: Iterator<Item = Candidate>>(
        &mut self,
        tier: I,
        later_tiers: bool,
        prescreened: bool,
        remaining_floors: Option<&[u64]>,
        tail_cap: Option<usize>,
    ) -> bool {
        let mut tier: Peekable<I> = tier.peekable();
        let mut seen_in_tier: usize = 0;
        loop {
            if self.stop_now() {
                return false;
            }
            let chunk: Vec<Candidate> = tier.by_ref().take(CHUNK).collect();
            if chunk.is_empty() {
                return true;
            }
            let chunk_start = seen_in_tier;
            seen_in_tier += chunk.len();
            self.publish();
            let rejected = if prescreened || self.screen != ScreenState::Used {
                vec![false; chunk.len()]
            } else if let Some(rejected) = self.ball_rejects(&chunk) {
                rejected
            } else {
                self.screen_rejects(&chunk)
            };
            for (at, candidate) in chunk.iter().enumerate() {
                if rejected[at] {
                    self.screened_out += 1;
                    // Screened-out misses never charge `maxCandidates`; fallback mode enforces its own cap instead.
                    if self.ball.is_none() && self.screened_out >= self.fallback_screen_cap {
                        self.stop = Some(StopReason::WorkLimit);
                        return false;
                    }
                    continue;
                }
                let kind = match candidate.kind {
                    Kind::Case => SuggestionKind::Case,
                    Kind::Diacritic => SuggestionKind::Diacritic,
                    Kind::Edit => SuggestionKind::Edit,
                };
                let Some(accepted) = self.verify(candidate, kind, candidate.cost) else {
                    return false;
                };
                if !self.charge_parse() {
                    return self.stop.is_none();
                }
                let Some((word_nfc, score)) = accepted else {
                    continue;
                };
                self.found.push(Suggestion {
                    word: word_nfc,
                    kind,
                    edits: candidate.edits,
                    changes: self.swaps.clone(),
                    source: None,
                    cost_units: score.cost_units,
                    base_cost_units: score.base_cost_units,
                    penalty_units: score.penalty_units,
                    search_index: 0,
                    from_grammar: true,
                    from_override: false,
                    log_prob: score.log_prob,
                    analyses: None,
                    has_verdict: true,
                });
                if self.stage_now == 2 {
                    self.stage2_accepted += 1;
                }
                self.publish();
                let next_floor =
                    remaining_floors.and_then(|floors| floors.get(chunk_start + at + 1).copied());
                if self.may_stop_with_floor(self.stage_now, next_floor) {
                    let last = at + 1 == chunk.len() && tier.peek().is_none();
                    if self
                        .settle
                        .is_some_and(|limit| last || candidate.cost >= limit)
                    {
                        continue;
                    }
                    self.more_after_full =
                        at + 1 < chunk.len() || tier.peek().is_some() || later_tiers;
                    return false;
                }
            }
            if let Some(cap) = tail_cap {
                if seen_in_tier >= cap
                    && !self.found.is_empty()
                    && self.found.len() < self.max
                    && tier.peek().is_some()
                {
                    self.note("diacritic_variants_capped".to_string());
                    if self.pool_cut.is_none() {
                        self.pool_cut = Some(StopReason::WorkLimit);
                    }
                    return true;
                }
            }
        }
    }
}

#[path = "suggest_d2.rs"]
mod d2;

#[path = "suggest_pool.rs"]
mod pool;

#[cfg(test)]
use pool::run_pooled;
use pool::run_with_training;

#[path = "suggest_overrides.rs"]
mod overrides;

#[path = "suggest_readings.rs"]
mod readings;

#[path = "suggest_capitals.rs"]
mod capitals;

#[path = "suggest_costed.rs"]
mod costed;

#[path = "suggest_root_ngram.rs"]
pub(crate) mod root_ngram;

#[path = "suggest_split.rs"]
pub(crate) mod split;

/// A request's cost table, compiled, and its `maxCost` in [`cost_table::UNIT`]s.
struct Costing {
    table: Arc<CostTable>,
    max_cost: Option<u64>,
    /// How many edit-2 candidates the pool keeps; a test shrinks it.
    pool_cap: usize,
}

/// The reason an incomplete cost pool gives, if it is incomplete: cancel or the clock when generation was cut short, `work_limit` when the cap dropped edit-2 candidates.
fn pool_cut_reason(capped: bool, stopped: bool, cancelled: bool) -> Option<StopReason> {
    match (stopped, capped) {
        (true, _) if cancelled => Some(StopReason::Cancelled),
        (true, _) => Some(StopReason::Deadline),
        (false, true) => Some(StopReason::WorkLimit),
        (false, false) => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn search_language(
    (session, slot_idx): (&Session, usize),
    sent_request: &SuggestRequest,
    bounds: &Bounds,
    screening: Screening<'_>,
    (started, timeout): (Instant, Duration),
    language: Option<String>,
    costing: Option<&Costing>,
    morphlm_rerank: Option<MorphLmRerank<'_>>,
) -> SuggestGroup {
    // The search runs on NFD; the word as sent is kept for the positions a wrong-script fix reports.
    let sent = sent_request.word.as_str();
    let requested_max_edits = sent_request.max_edits.unwrap_or(MAX_EDITS);
    let max_edits = if screening.state == ScreenState::Used {
        requested_max_edits
    } else {
        requested_max_edits.min(MAX_EDITS_WITHOUT_SCREEN)
    };
    let request = &SuggestRequest {
        word: sent.nfd().collect(),
        max_edits: Some(max_edits),
        ..sent_request.clone()
    };
    let max = request.max_suggestions.unwrap_or(DEFAULT_SUGGESTIONS) as usize;
    let mut search = Search::new(session, slot_idx, bounds, screening, started, timeout, max);
    search.language.clone_from(&language);
    search.typed = sent;
    #[cfg(feature = "morphlm")]
    let keep_for_morphlm = morphlm_rerank.is_some();
    #[cfg(not(feature = "morphlm"))]
    let keep_for_morphlm = false;
    search.kept = (request.include_analyses || keep_for_morphlm).then(HashMap::new);
    #[cfg(feature = "morphlm")]
    if morphlm_rerank.is_some() {
        search.edit1_oversample_max = Some(max.max(MORPHLM_EDIT1_OVERSAMPLE_MIN));
    }
    search.max_edits = max_edits;
    search.requested_max_edits = requested_max_edits;
    search.work = request.max_candidates;
    search.budget = SuggestWorkBudget::new(
        BudgetConfig::parse_only(request.max_candidates),
        StageMask::for_request(max_edits, requested_max_edits, true),
    );
    search.budget_stage = SuggestStage::Tier0;
    search.publish();
    let group = |mut search: Search<'_>, status: SuggestStatus| {
        // A word that needs no fix pays no scan.
        if !matches!(status, SuggestStatus::Accepted | SuggestStatus::Ignored) {
            let (vouched, scan_cut) = suggest_words::scan(
                bounds,
                language.as_deref(),
                &request.word,
                max_edits,
                search.scorer,
                search.signals,
            );
            if scan_cut {
                search.note(suggest_words::SCAN_CUT.to_string());
            }
            suggest_words::merge(&mut search.found, &vouched);
        }
        for (idx, suggestion) in search.found.iter_mut().enumerate() {
            suggestion.search_index = idx as u32;
        }
        search.scorer.sort_suggest(&mut search.found);
        #[cfg(feature = "morphlm")]
        let morph_lm_applied = if let Some(lm) = morphlm_rerank {
            if !matches!(status, SuggestStatus::Accepted | SuggestStatus::Ignored)
                && !search.found.is_empty()
            {
                let has_ctx = !request.context_left.is_empty() || !request.context_right.is_empty();
                let remaining = search.remaining();
                let skip_for_budget = remaining.is_zero();
                if !skip_for_budget && !search.bounds.is_cancelled() {
                    let ctx_bounds = search.bounds.within_from_now(remaining);
                    let prepared_ctx = has_ctx
                        .then(|| {
                            pool::prepare_morphlm_context(
                                session,
                                slot_idx,
                                request,
                                lm.lm_units_per_nat,
                                &ctx_bounds,
                            )
                        })
                        .flatten();
                    let ctx_tokens = prepared_ctx.as_ref().map(pool::PreparedContext::tokens);
                    let mut lm_signals = search.signals.clone();
                    if let (Some(prepared), Some(tokens)) =
                        (prepared_ctx.as_ref(), ctx_tokens.as_deref())
                    {
                        lm_signals = lm_signals.with_context(crate::ranking::ContextSignals {
                            sentence_tokens: tokens,
                            target_idx: Some(prepared.target_idx),
                            ..Default::default()
                        });
                    }
                    let empty_readings: &[pg_parse::WordAnalysis] = &[];
                    let readings_by_idx: Vec<&[pg_parse::WordAnalysis]> = search
                        .found
                        .iter()
                        .map(|s| {
                            search
                                .kept
                                .as_ref()
                                .and_then(|map| map.get(&s.word))
                                .filter(|v| v.status == Status::Accepted)
                                .map_or(empty_readings, |v| v.structured.as_slice())
                        })
                        .collect();
                    let scoring = lm.scoring;
                    if scoring.is_s0_default() {
                        ranking::rerank_morphlm_suggestions(
                            &mut search.found,
                            &readings_by_idx,
                            lm.base,
                            lm.runtime,
                            lm.lm_units_per_nat,
                            &lm_signals,
                            &ctx_bounds,
                        )
                    } else {
                        ranking::rerank_morphlm_suggestions_with_config(
                            &mut search.found,
                            &readings_by_idx,
                            lm.base,
                            lm.runtime,
                            lm.lm_units_per_nat,
                            scoring,
                            &lm_signals,
                            &ctx_bounds,
                        )
                    }
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };
        #[cfg(not(feature = "morphlm"))]
        let morph_lm_applied = {
            let _ = morphlm_rerank;
            false
        };
        if search.found.len() > search.max {
            search.found.truncate(search.max);
            search.more_after_full = true;
        }
        if request.include_analyses {
            if let Some(kept) = &search.kept {
                readings::attach(session.grammar_of(slot_idx), &mut search.found, |word| {
                    kept.get(word).cloned()
                });
            }
        }
        let stop_reason = search
            .stop
            .or(search.pool_cut)
            .or(search.more_after_full.then_some(StopReason::MaxSuggestions));
        let complete = stop_reason.is_none();
        let mut scoring_basis = search.scorer.scoring_basis(search.signals);
        if morph_lm_applied {
            scoring_basis.morph_lm = true;
        }
        let status = match status {
            SuggestStatus::Accepted | SuggestStatus::Ignored => status,
            _ if search.found.is_empty() => SuggestStatus::None,
            _ => SuggestStatus::Suggestions,
        };
        SuggestGroup {
            language: language.clone(),
            source: Source::Grammar,
            status,
            max_edits_applied: max_edits,
            suggestions: search.found,
            complete,
            stop_reason,
            limits: search.limits,
            candidates_tried: search.tried,
            verified: search.verified,
            screened_out: search.screened_out,
            candidates_made: search.made,
            weights: search.scorer.weights_used(),
            counts_loaded: scoring_basis.counts_loaded(),
            scoring_basis,
            screen: session.is_multi_grammar().then_some(search.screen),
        }
    };

    // A word the grammar accepts, as `check` decides it, needs no suggestion.
    let first = bounds.within(search.remaining().max(Duration::from_millis(1)));
    let mut verdicts = Verdicts::new(session, &first);
    // A person's FieldWorks mark decides as `check` does: approved needs no fix, rejected gets fixes even if it parses.
    let nfd_word: String = request.word.nfd().collect();
    let case_eval = CaseEval {
        policy: super::check::CasePolicy::WrittenThenLower,
        title_case_only: false,
        locale: casing_locale(bounds.text_policy(), language.as_deref()),
    };
    let decided = judge_marked_with_case_eval(
        bounds.marks(),
        &verdicts.lists,
        language.as_deref(),
        &mut HashSet::new(),
        &nfd_word,
        case_eval,
    );
    let status = decided.as_ref().map_or_else(
        || {
            let bounds = verdicts.bounds;
            judge_with_case_eval_bounded(&mut verdicts, slot_idx, &request.word, case_eval, bounds)
                .status
        },
        |judged| judged.status,
    );
    if let Some(finished) = finished_status(status) {
        let mut done = group(search, finished);
        if let Some(by) = decided.and_then(|judged| judged.by) {
            done.source = by;
        }
        return done;
    }
    if verdicts.cancelled {
        search.stop = Some(StopReason::Cancelled);
        return group(search, SuggestStatus::None);
    }

    // Wrong-script letters are swapped first; every later tier searches from the swapped word.
    let analysis = session.script_inventory_of(slot_idx).analyse(sent);
    let swapped = analysis.has_candidate_fix();
    let word: String = if swapped {
        analysis.mapped.nfd().collect()
    } else {
        request.word.clone()
    };
    let status = SuggestStatus::Suggestions;
    let alphabet = session.alphabet_of(slot_idx).read_with(case_eval.locale);
    let alphabet = alphabet.as_ref();
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(word.nfd().collect());
    if !search.try_override_tier((&nfd_word, &word, swapped), case_eval, &mut seen, || {
        swapped || max_edits >= 1 || !candidates::tier0(&word, alphabet).0.is_empty()
    }) {
        return group(search, status);
    }
    if swapped {
        search.swaps = analysis.changes;
        if !search.script_tier(&word) {
            return group(search, status);
        }
    }
    let (tier0, capped) = candidates::tier0(&word, alphabet);
    if capped {
        search.note("diacritic_variants_capped".to_string());
    }
    let tier0: Vec<Candidate> = tier0
        .into_iter()
        .filter(|c| !seen.contains(&c.word))
        .collect();
    seen.extend(tier0.iter().map(|c| c.word.clone()));
    if !search.run_tier0(tier0.into_iter(), max_edits >= 1)
        || max_edits == 0
        || search.done_before(1, true)
    {
        return group(search, status);
    }
    if !search.run_word_split(&word, case_eval, &mut seen, costing) {
        return group(search, status);
    }
    // Edit 1 is the guaranteed tier: its ball gets half the time left, so one that overruns leaves edit 1 to the per-candidate screen with the rest.
    search.budget_stage = SuggestStage::Edit1;
    search.ball_screen(&word, alphabet, 1, search.edit_ball_limit());
    if let Some(costing) = costing {
        let seen_d2 =
            search.run_costed((&word, alphabet, &seen), (costing, max_edits), &mut |_| {
                false
            });
        // `run_costed` returns `Some` only on `max_edits == 1`; `max_edits >= 2` runs root n-gram before `CostedTier2`.
        if let Some(fallback_seen) = seen_d2.as_ref() {
            search.maybe_run_root_ngram(
                (&word, case_eval.locale, fallback_seen),
                requested_max_edits,
                Some(costing),
            );
        }
        return group(search, status);
    }
    let edit1 = candidates::tier1(&word, alphabet, &mut seen);
    let as_edit = |edits: u8| {
        move |word: String| Candidate {
            word,
            kind: Kind::Edit,
            edits,
            cost: u64::from(edits) * cost_table::UNIT,
        }
    };
    if !search.run_tier(
        edit1.iter().cloned().map(as_edit(1)),
        requested_max_edits >= 2,
    ) || requested_max_edits < 2
        || search.done_before(2, true)
        || search.tier_confidence_stops_before_edit2()
    {
        return group(search, status);
    }
    if max_edits < 2 {
        search.run_structured_d2(&word, alphabet, &mut seen, None, false);
        search.maybe_run_root_ngram((&word, case_eval.locale, &seen), requested_max_edits, None);
        return group(search, status);
    }
    search.run_uncosted_edit2(&word, alphabet, &edit1, &mut seen, as_edit(2));
    group(search, status)
}

/// The group status of a word a person or the source already decided: accepted and ignored words need no suggestion.
pub(super) fn finished_status(status: Status) -> Option<SuggestStatus> {
    match status {
        Status::Accepted => Some(SuggestStatus::Accepted),
        Status::Ignored => Some(SuggestStatus::Ignored),
        _ => None,
    }
}

/// Answers one `suggest` request.
pub(crate) fn run(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
) -> Result<SuggestAnswer, ErrorBody> {
    let training = session.training();
    let mut answer = run_with_training(session, request, bounds, training.as_deref())?;
    for group in &mut answer.results {
        capitals::apply(group, &request.word, bounds);
    }
    Ok(answer)
}

/// The weights `request` names: its inline file, its file, or `Weights::Shipped` (per-slot pack `SWGT` applies via `effective_weights_for_slot`).
fn weights_of(request: &SuggestRequest) -> Result<Weights, ErrorBody> {
    let text = match (&request.suggest_weights, &request.suggest_weights_path) {
        (Some(text), _) => text.clone(),
        (None, Some(path)) => super::word_lists::read_text("suggest weights", path)?,
        (None, None) => return Ok(Weights::Shipped),
    };
    Ok(Weights::Host(Arc::new(SuggestWeights::from_text(&text)?)))
}

/// Effective weights for one grammar slot: explicit request host file, else pack `SWGT`, else shipped.
pub(super) fn effective_weights_for_slot<'a>(
    request_weights: &'a Weights,
    session: &'a Session,
    slot_idx: usize,
    language: Option<&str>,
) -> &'a Arc<SuggestWeights> {
    match request_weights {
        Weights::Host(own) => own,
        Weights::Shipped => session
            .speller_weights_of(slot_idx)
            .unwrap_or_else(|| request_weights.for_language(language)),
    }
}

fn any_effective_weight_matches(
    request_weights: &Weights,
    session: &Session,
    shipped_any: fn(&Weights) -> bool,
    single: fn(&SuggestWeights) -> bool,
) -> bool {
    match request_weights {
        Weights::Host(_) => shipped_any(request_weights),
        Weights::Shipped => (0..session.grammar_count()).any(|slot_idx| {
            session
                .speller_weights_of(slot_idx)
                .map_or_else(|| shipped_any(request_weights), |w| single(w))
        }),
    }
}

/// Whether any effective weight file across `session`'s grammar slots uses live doc word-shape counts.
pub(super) fn any_effective_uses_word_shape_document(
    request_weights: &Weights,
    session: &Session,
) -> bool {
    any_effective_weight_matches(
        request_weights,
        session,
        Weights::any_uses_word_shape_document,
        SuggestWeights::uses_word_shape_document,
    )
}

/// Whether any effective weight file across `session`'s grammar slots uses live doc surface-word counts.
pub(super) fn any_effective_uses_doc_word_counts(
    request_weights: &Weights,
    session: &Session,
) -> bool {
    any_effective_weight_matches(
        request_weights,
        session,
        Weights::any_uses_doc_word_counts,
        SuggestWeights::uses_doc_word_counts,
    )
}

/// Whether any effective weight file across `session`'s grammar slots uses live doc recency.
pub(super) fn any_effective_uses_doc_recency(request_weights: &Weights, session: &Session) -> bool {
    any_effective_weight_matches(
        request_weights,
        session,
        Weights::any_uses_doc_recency,
        SuggestWeights::uses_doc_recency,
    )
}

/// Whether any effective weight file across `session`'s grammar slots enables MorphLM Bayes lift.
pub(super) fn any_effective_uses_morphlm_bayes_lift(
    request_weights: &Weights,
    session: &Session,
) -> bool {
    any_effective_weight_matches(
        request_weights,
        session,
        Weights::any_uses_morphlm_bayes_lift,
        SuggestWeights::uses_morphlm_bayes_lift,
    )
}

/// Runs one grammar slot through an arbitrary [`CandidateScorer`] implementation.
#[allow(clippy::too_many_arguments)]
fn search_grammar_slot(
    (session, slot_idx): (&Session, usize),
    request: &SuggestRequest,
    bounds: &Bounds,
    (slot_screen, use_ball, stage): (ScreenState, bool, Option<&stage::Stage>),
    (started, timeout): (Instant, Duration),
    language: Option<String>,
    (costing, pool_cap): (Option<&Costing>, usize),
    (slot_training, active_doc, active_doc_word_counts, active_doc_recency): (
        Option<&crate::morpheme_stats::Training>,
        Option<&LiveShape>,
        Option<&SurfaceWordCounts>,
        Option<&crate::morpheme_stats::RecentWindow>,
    ),
    scorer: &dyn CandidateScorer,
    morphlm_rerank: Option<MorphLmRerank<'_>>,
) -> SuggestGroup {
    // Scorers that price flat edits other than 1.0 give a request with no costTable the table of those prices.
    let flat = costing
        .is_none()
        .then(|| scorer.flat_edit_costs())
        .flatten()
        .map(|edit| Costing {
            table: Arc::new(CostTable::flat(edit)),
            max_cost: None,
            pool_cap,
        });
    let effective_costing = costing.or(flat.as_ref());
    // Include confusable rules so stage floors stay sound when a confusable undercuts `cheapest_edit`.
    let min_edit = effective_costing.map_or_else(
        || scorer.cheapest_flat_edit(),
        |c| {
            let cheapest = c.table.cheapest_edit();
            c.table
                .min_confusable()
                .map_or(cheapest, |m| cheapest.min(m))
        },
    );
    let max_cost_units = request.max_cost.map(CostTable::units_of);
    let counts_active = scorer.uses_word_shape_signals();
    #[cfg(feature = "morphlm")]
    let need_bayes_lift = morphlm_rerank.is_some_and(|lm| lm.scoring.bayes_lift_alpha > 0.0);
    #[cfg(not(feature = "morphlm"))]
    let need_bayes_lift = false;
    let need_shape = counts_active || need_bayes_lift;
    let signals = ranking::suggest_signals(
        session,
        slot_idx,
        bounds,
        slot_training.filter(|_| need_shape),
        active_doc.filter(|_| need_shape),
        slot_training.and_then(Training::word_counts),
        active_doc_word_counts,
        active_doc_recency,
        effective_costing.map(|c| c.table.as_ref()),
        max_cost_units,
        min_edit,
    );
    search_language(
        (session, slot_idx),
        request,
        bounds,
        Screening {
            state: slot_screen,
            ball: use_ball,
            stage,
            scorer,
            signals: &signals,
        },
        (started, timeout),
        language,
        effective_costing,
        morphlm_rerank,
    )
}

/// Runs a single-slot grammar `suggest` search with an explicit [`CandidateScorer`].
#[cfg(test)]
pub(crate) fn run_grammar_with_scorer(
    session: &Session,
    slot_idx: usize,
    request: &SuggestRequest,
    bounds: &Bounds,
    training: Option<&crate::morpheme_stats::Training>,
    live_document: Option<&LiveShape>,
    scorer: &dyn CandidateScorer,
) -> Result<SuggestGroup, ErrorBody> {
    let started = Instant::now();
    let timeout = timeout_duration(request.timeout_ms);
    let costing = match &request.cost_table {
        Some(wire) => Some(Costing {
            table: session
                .cost_table_of(slot_idx, wire)
                .map_err(|message| ErrorBody::new(ErrorCode::BadRequest, message))?,
            max_cost: request.max_cost.map(CostTable::units_of),
            pool_cap: candidates::MAX_COSTED_CANDIDATES,
        }),
        None => None,
    };
    let slot_screen = screen_state_for_request(session, slot_idx, &bounds.interrupt());
    let language = session.check_language_of(slot_idx).map(str::to_string);
    Ok(search_grammar_slot(
        (session, slot_idx),
        request,
        bounds,
        (slot_screen, true, None),
        (started, timeout),
        language,
        (costing.as_ref(), candidates::MAX_COSTED_CANDIDATES),
        (training, live_document, None, None),
        scorer,
        None,
    ))
}

/// `run`, with the ball screen on or off; off is the candidate-at-a-time path a test compares it with.
#[cfg(test)]
fn run_with(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    training: Option<&crate::morpheme_stats::Training>,
    weights: &Weights,
) -> Result<SuggestAnswer, ErrorBody> {
    run_pooled(
        session,
        request,
        bounds,
        use_ball,
        candidates::MAX_COSTED_CANDIDATES,
        (training, weights),
    )
}

#[path = "suggest_stage.rs"]
pub(crate) mod stage;

#[cfg(test)]
#[path = "."]
mod rank {
    #[path = "suggest_rank_tests.rs"]
    mod tests;
}

#[cfg(test)]
#[path = "suggest_stop_property_tests.rs"]
mod stop_property_tests;

#[cfg(test)]
#[path = "suggest_cost_order_tests.rs"]
mod cost_order_tests;

#[cfg(test)]
#[path = "suggest_ball_tests.rs"]
mod ball_tests;

#[cfg(test)]
#[path = "suggest_tests.rs"]
mod tests;

#[cfg(all(test, feature = "morphlm"))]
#[path = "suggest_morphlm_config_tests.rs"]
mod morphlm_config_tests;

#[cfg(test)]
#[path = "suggest_readings_tests.rs"]
mod readings_tests;

#[cfg(test)]
#[path = "suggest_swgt_tests.rs"]
mod swgt_tests;
