//! `suggest`: spelling suggestions for one word, each one verified by the grammar. Wire shape and the search rules:
//! `docs/formats/serve-protocol.md`, "Op `suggest`". The candidates are made by `crate::candidates`; the verdict on
//! each is [`Session::check_word_bounded`] (so its verdict cache), and, on a build with `screen`, a candidate the
//! screen proves unparsable is skipped without a parse. This module owns the request, the language order, the
//! total deadline and what the answer says about how far the search got.

use std::collections::HashSet;
use std::iter::Peekable;
use std::sync::Arc;

use pg_analyzer::intake::CaseEval;
use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::check::Verdicts;
use super::suggest_screen::screen_state_of;
use super::{suggest_dictionary, suggest_words};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind, Tier2};
use crate::cost_table::{self, CostTable};
use crate::envelope::{ErrorBody, ErrorCode};
use crate::morpheme_stats::{CoverageState, LiveShape, Training};
use crate::ranking::{
    self, CandidateOrigin, CandidateScorer, SignalStore, SuggestFeatures, SuggestScore,
    SuggestSearchPolicy, SurfaceWordCounts, WeightedLinearScorer,
};
use crate::session::{Session, SpellingSource};
use crate::suggest_weights::{SuggestWeights, Weights};
use crate::verdict::{
    casing_locale, judge_marked_with_case_eval, judge_with_case_eval_bounded, Status,
};
use crate::{ScriptChange, Source, StopReason};

pub use super::suggest_screen::ScreenState;
pub use super::suggest_types::{
    describe, SuggestAnswer, SuggestGroup, SuggestRequest, SuggestStatus, SuggestWeightsUsed,
    Suggestion, SuggestionKind, DEFAULT_SUGGESTIONS, DEFAULT_TIMEOUT_MS, MAX_CANDIDATES, MAX_EDITS,
    MAX_MAX_COST, MAX_SUGGESTIONS, MAX_TIMEOUT_MS, MAX_WORD_CHARS,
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
    found: Vec<Suggestion>,
    limits: Vec<String>,
    tried: u64,
    /// The request's `maxCandidates`.
    work: Option<u64>,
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
            found: Vec::new(),
            limits: Vec::new(),
            tried: 0,
            work: None,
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

    /// Like `Self::may_stop`, using `remaining_floor` as the tight lower bound for stage 2 when survivors are ordered prior-first.
    fn may_stop_with_floor(&self, from_stage: usize, remaining_floor: Option<u64>) -> bool {
        #[cfg(test)]
        if crate::suggest_weights::tests::NO_EARLY_STOP.with(std::cell::Cell::get) {
            return false;
        }
        if self.found.len() < self.max {
            return false;
        }
        if !self.policy.has_dynamic_signals {
            return self.policy.stages_strictly_ordered;
        }
        let mut scores: Vec<u64> = self.found.iter().map(|s| s.cost_units).collect();
        scores.sort_unstable();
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

    /// Budget for an edit-tier ball screen: half the remaining time when a deadline is active, or unbounded when no deadline is set.
    pub(super) fn edit_ball_limit(&self) -> Duration {
        if self.timeout == Duration::MAX {
            Duration::MAX
        } else {
            self.remaining() / 2
        }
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
            } else if self.work.is_some_and(|w| self.tried >= w) {
                self.stop = Some(StopReason::WorkLimit);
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
    fn ball_screen(&mut self, word: &str, alphabet: &Alphabet, edits: u8, limit: Duration) {
        use crate::screen::{Ball, Undecided};
        self.ball = None;
        self.ball_limited = false;
        if !self.use_ball || self.screen != ScreenState::Used || self.stop_now() {
            return;
        }
        let budget = limit.min(self.remaining());
        let Some(outcome) = super::suggest_screen::ball_filter_for_words(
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
            Ball::Filter(filter) => self.ball = Some(filter),
            Ball::Undecided(why) => {
                if matches!(why, Undecided::Capped) {
                    self.ball_limited = true;
                }
                self.note(why.limit_code().to_string());
            }
            Ball::Stopped => {
                if self.bounds.is_cancelled() {
                    self.stop = Some(StopReason::Cancelled);
                } else if self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                } else {
                    self.ball_limited = true;
                    self.note("ball_stopped".to_string());
                }
            }
        }
    }

    /// The candidates of an edit tier the ball excludes, by position; `None` without a ball.
    fn ball_rejects(&self, chunk: &[Candidate]) -> Option<Vec<bool>> {
        let ball = self.ball.as_ref()?;
        if self.confusable_words.is_empty() {
            return super::suggest_screen::ball_excludes_words(
                self.session,
                self.slot_idx,
                ball,
                chunk.iter().map(|c| c.word.as_str()),
            );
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
        Some(rejected)
    }

    /// The candidates the screen proves unparsable, by position. Anything it cannot say, or does not reach, stays in.
    fn screen_rejects(&self, chunk: &[Candidate]) -> Vec<bool> {
        super::suggest_screen::screen_rejects_words(
            self.session,
            self.slot_idx,
            self.bounds,
            chunk.iter().map(|c| c.word.as_str()),
            chunk.len(),
            || self.bounds.is_cancelled() || self.remaining().is_zero(),
        )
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

    /// Checks a Tier-0 `misspelled -> intended` override: skips self-maps and `never_offered` forms, accepts vouched or `check`-valid forms, and records at cost 0.
    fn override_tier(
        &mut self,
        intended_nfd: &str,
        case_eval: CaseEval<'_>,
        seen: &mut HashSet<String>,
        has_later_tiers: impl FnOnce() -> bool,
    ) -> bool {
        if self.stop_now() {
            return false;
        }
        let intended_nfc: String = intended_nfd.nfc().collect();
        let typed_nfc: String = self.typed.nfc().collect();
        if intended_nfc == typed_nfc
            || super::check::never_offered(self.bounds, self.language.as_deref(), intended_nfd)
        {
            return true;
        }
        let decided = judge_marked_with_case_eval(
            self.bounds.marks(),
            self.bounds.lists(),
            self.language.as_deref(),
            &mut HashSet::new(),
            intended_nfd,
            case_eval,
        );
        let source = if let Some(judged) = decided {
            if judged.status != Status::Accepted {
                return true;
            }
            judged.by.unwrap_or(Source::Wordlist)
        } else {
            let bounds = self.bounds.within(self.remaining());
            let mut verdicts = Verdicts::new(self.session, &bounds);
            let judged = judge_with_case_eval_bounded(
                &mut verdicts,
                self.slot_idx,
                intended_nfd,
                case_eval,
                &bounds,
            );
            let checked = verdicts
                .seen
                .values()
                .map(std::collections::HashMap::len)
                .sum::<usize>() as u64;
            self.verified += checked.max(1);
            if verdicts.cancelled {
                self.stop = Some(StopReason::Cancelled);
                return false;
            }
            if judged.status != Status::Accepted {
                if judged.limits.iter().any(|l| l == "timed_out") && self.remaining().is_zero() {
                    self.stop = Some(StopReason::Deadline);
                    return false;
                }
                for limit in judged.limits {
                    if limit != "invalid_shape" {
                        self.note(limit);
                    }
                }
                return true;
            }
            Source::Wordlist
        };
        let (kind, edits) =
            suggest_dictionary::classify(&typed_nfc, &intended_nfc, case_eval.locale);
        let edits = edits.min(usize::from(u8::MAX)) as u8;
        seen.insert(intended_nfd.to_string());
        self.tried += 1;
        self.found.push(Suggestion {
            word: intended_nfc,
            kind,
            edits,
            changes: Vec::new(),
            source: Some(source),
            cost_units: 0,
            base_cost_units: 0,
            penalty_units: 0,
            search_index: 0,
            from_grammar: false,
            from_override: true,
        });
        self.publish();
        if self.may_stop(0) {
            self.more_after_full = has_later_tiers();
            return false;
        }
        true
    }

    /// The script tier: the word with its wrong-script letters swapped, first when the grammar accepts it. `false` means the search is over.
    fn script_tier(&mut self, mapped: &str) -> bool {
        let candidate = Candidate {
            word: mapped.to_string(),
            kind: Kind::Edit,
            edits: 0,
            cost: 0,
        };
        let Some(accepted) = self.verify(&candidate, SuggestionKind::Script, 0) else {
            return false;
        };
        self.tried += 1;
        if let Some((word_nfc, score)) = accepted {
            self.found.push(Suggestion {
                word: word_nfc,
                kind: SuggestionKind::Script,
                edits: 0,
                changes: self.swaps.clone(),
                source: None,
                cost_units: score.cost_units,
                base_cost_units: score.base_cost_units,
                penalty_units: score.penalty_units,
                search_index: 0,
                from_grammar: true,
                from_override: false,
            });
            if self.may_stop(0) {
                self.more_after_full = true;
                return false;
            }
        }
        true
    }

    /// One tier of candidates in order. `false` means the search is over (a stop, or `max` suggestions found).
    fn run_tier<I: Iterator<Item = Candidate>>(&mut self, tier: I, later_tiers: bool) -> bool {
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
    fn run_tier_with_floors<I: Iterator<Item = Candidate>>(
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
                self.tried += 1;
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

    /// Verifies uncosted edit-2 ball survivors in deterministic prior-first NFD order without enumerating `Tier2`.
    fn run_ball_edit2(
        &mut self,
        filter: &crate::screen::BallFilter,
        seen: &HashSet<String>,
    ) -> bool {
        let mut raw_survivors: Vec<&str> = Vec::new();
        for (idx, word) in filter.words().enumerate() {
            if idx % 256 == 0 && self.stop_now() {
                return false;
            }
            if !seen.contains(word) {
                raw_survivors.push(word);
            }
        }
        let lists = self
            .signals
            .word_lists()
            .unwrap_or_else(|| self.bounds.lists());
        let marks = self
            .signals
            .spelling_marks()
            .unwrap_or_else(|| self.bounds.marks());
        let check_vouched = !lists.is_empty() || !marks.is_empty();
        let lang = self.language.as_deref();
        let mut saw_non_finite_hint = false;
        let mut survivors: Vec<(bool, f64, &str)> = raw_survivors
            .into_iter()
            .map(|word| {
                let vouched = check_vouched
                    && (marks
                        .mark_of(lang, word, false, None)
                        .is_some_and(|(m, _)| {
                            matches!(m, crate::spelling_overlay::SpellingMark::Approved)
                        })
                        || lists
                            .lookup_with_locale(lang, word, false, None)
                            .is_some_and(|(l, _)| {
                                matches!(l, crate::held_word_lists::Listed::Accepted)
                            }));
                let word_nfc: std::borrow::Cow<'_, str> = if word.is_ascii() {
                    std::borrow::Cow::Borrowed(word)
                } else {
                    std::borrow::Cow::Owned(word.nfc().collect())
                };
                let raw_hint = self
                    .scorer
                    .surface_prior_hint(word_nfc.as_ref(), self.signals);
                if !raw_hint.is_finite() {
                    saw_non_finite_hint = true;
                }
                // Canonicalize NaN so non-finite unknown priors sort ahead of finite hints without losing total order.
                let hint = if raw_hint.is_nan() {
                    f64::NAN
                } else {
                    raw_hint
                };
                (vouched, hint, word)
            })
            .collect();
        survivors.sort_unstable_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| a.2.cmp(b.2))
        });
        let remaining_floors = self.ball_edit2_remaining_floors(&survivors, saw_non_finite_hint);
        let candidates = survivors.into_iter().map(|(_, _, word)| Candidate {
            word: word.to_string(),
            kind: Kind::Edit,
            edits: 2,
            cost: 2 * cost_table::UNIT,
        });
        self.run_tier_with_floors(candidates, false, true, remaining_floors.as_deref(), None)
    }

    /// Lower-bound score for each unverified tail of prior-sorted edit-2 survivors, tightened only by `max_prior_bonus` (never `max_penalty`).
    fn ball_edit2_remaining_floors(
        &self,
        survivors: &[(bool, f64, &str)],
        saw_non_finite_hint: bool,
    ) -> Option<Vec<u64>> {
        if !self.policy.has_dynamic_signals || saw_non_finite_hint {
            return None;
        }
        let max_swing = self.scorer.max_frequency_swing(self.signals);
        let max_bonus = self.scorer.max_prior_bonus(self.signals);
        let can_bound = max_swing.is_finite()
            && max_swing >= 0.0
            && max_bonus.is_finite()
            && max_bonus >= 0.0
            && !(self.scorer.uses_word_shape_signals() && self.signals.has_word_shape_counts());
        if !can_bound {
            return None;
        }
        let base_floor = self.policy.stage_floors[2];
        Some(
            survivors
                .iter()
                .map(|&(vouched, hint, _)| {
                    if vouched {
                        base_floor
                    } else {
                        let bonus_ub = hint.max(0.0).ceil();
                        let shift_lb = (max_bonus - bonus_ub).max(0.0).floor() as u64;
                        base_floor.saturating_add(shift_lb)
                    }
                })
                .collect(),
        )
    }
}

#[path = "suggest_capitals.rs"]
mod capitals;

#[path = "suggest_costed.rs"]
mod costed;

#[path = "suggest_root_ngram.rs"]
pub(crate) mod root_ngram;

#[path = "suggest_split.rs"]
mod split;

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

fn search_language(
    (session, slot_idx): (&Session, usize),
    sent_request: &SuggestRequest,
    bounds: &Bounds,
    screening: Screening<'_>,
    (started, timeout): (Instant, Duration),
    language: Option<String>,
    costing: Option<&Costing>,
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
    search.max_edits = max_edits;
    search.requested_max_edits = requested_max_edits;
    search.work = request.max_candidates;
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
        if search.found.len() > search.max {
            search.found.truncate(search.max);
            search.more_after_full = true;
        }
        let stop_reason = search
            .stop
            .or(search.pool_cut)
            .or(search.more_after_full.then_some(StopReason::MaxSuggestions));
        let complete = stop_reason.is_none();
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
    if let Some(intended_nfd) = bounds
        .lists()
        .override_of(language.as_deref(), &nfd_word, case_eval.locale)
        .or_else(|| {
            swapped
                .then(|| {
                    bounds
                        .lists()
                        .override_of(language.as_deref(), &word, case_eval.locale)
                })
                .flatten()
        })
        .map(str::to_string)
    {
        if !search.override_tier(&intended_nfd, case_eval, &mut seen, || {
            swapped || max_edits >= 1 || !candidates::tier0(&word, alphabet).0.is_empty()
        }) {
            return group(search, status);
        }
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
    search.ball_screen(&word, alphabet, 1, search.edit_ball_limit());
    if let Some(costing) = costing {
        let seen_d2 =
            search.run_costed((&word, alphabet, &seen), (costing, max_edits), &mut |_| {
                false
            });
        if max_edits == 1 {
            if let Some(fallback_seen) = seen_d2.as_ref() {
                search.maybe_run_root_ngram(
                    (&word, case_eval.locale, fallback_seen),
                    requested_max_edits,
                    Some(costing),
                );
            }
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
    search.ball_screen(&word, alphabet, 2, search.edit_ball_limit());
    if let Some(filter) = search.ball.take() {
        search.run_ball_edit2(&filter, &seen);
    } else if search.stop.is_none() {
        // Run structured d=2 ahead of Tier2 only when ball_screen(2) hit a cap or time slice, keeping uncosted parity tests exact.
        if search.ball_limited && !search.run_structured_d2(&word, alphabet, &mut seen, None, true)
        {
            return group(search, status);
        }
        search.run_tier(Tier2::new(&edit1, alphabet, seen).map(as_edit(2)), false);
    }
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

/// The weights `request` names: its inline file, its file, or the shipped ones.
fn weights_of(request: &SuggestRequest) -> Result<Weights, ErrorBody> {
    let text = match (&request.suggest_weights, &request.suggest_weights_path) {
        (Some(text), _) => text.clone(),
        (None, Some(path)) => super::word_lists::read_text("suggest weights", path)?,
        (None, None) => return Ok(Weights::Shipped),
    };
    Ok(Weights::Host(Arc::new(SuggestWeights::from_text(&text)?)))
}

/// Re-applies frequency ranking (training + optional live document) to a cached unranked answer.
#[allow(clippy::too_many_arguments)]
fn rerank_cached_answer(
    session: &Session,
    answer: &mut SuggestAnswer,
    bounds: &Bounds,
    doc_owner: Option<usize>,
    doc: Option<&LiveShape>,
    doc_word_counts: Option<&SurfaceWordCounts>,
    weights: &Weights,
    max_cost: Option<u64>,
) {
    for group in &mut answer.results {
        let own = weights.for_language(group.language.as_deref());
        let scorer = WeightedLinearScorer::new(Arc::clone(own));
        group.weights = scorer.weights_used();
        if group.source != Source::Grammar || group.status != SuggestStatus::Suggestions {
            continue;
        }
        let slot_idx = group
            .language
            .as_deref()
            .and_then(|tag| match session.spelling_source(tag) {
                Some((_, SpellingSource::Grammar(idx))) => Some(idx),
                _ => None,
            })
            .unwrap_or(0);
        let counts_active = scorer.uses_word_shape_signals();
        let attested_active = scorer.uses_attested_word_counts();
        let doc_wc_active = scorer.uses_doc_word_counts();
        let slot_training = (counts_active || attested_active)
            .then(|| session.training_of(slot_idx))
            .flatten();
        let active_doc = doc.filter(|_| {
            counts_active && scorer.uses_word_shape_document() && doc_owner == Some(slot_idx)
        });
        let active_doc_wc =
            doc_word_counts.filter(|_| doc_wc_active && doc_owner == Some(slot_idx));
        let signals = ranking::suggest_signals(
            session,
            slot_idx,
            bounds,
            slot_training.as_deref().filter(|_| counts_active),
            active_doc,
            slot_training
                .as_deref()
                .filter(|_| attested_active)
                .and_then(Training::word_counts),
            active_doc_wc,
            None,
            max_cost,
            scorer.cheapest_flat_edit(),
        );
        ranking::rerank_suggest_group(session, slot_idx, group, bounds, &scorer, &signals);
    }
}

/// `run` with the training counts it holds named: one set for the key, the search and the ranking, whatever a load or clear does meanwhile.
fn run_with_training(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    training: Option<&crate::morpheme_stats::Training>,
) -> Result<SuggestAnswer, ErrorBody> {
    if session.is_multi_grammar() && request.languages.is_none() {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "this session holds multiple grammars; \"languages\" is required",
        )
        .with_field("reason", "languages_required"));
    }
    let weights = weights_of(request)?;
    let (doc_owner, doc_coverage, doc_shape, doc_word_counts) = match &request.document_id {
        Some(doc_id) => {
            let snap = {
                let mut docs = session
                    .documents()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                docs.rank_snapshot(
                    doc_id,
                    session,
                    weights.any_uses_word_shape_document(),
                    weights.any_uses_doc_word_counts(),
                )
                .map_err(|e| super::document_stats::rank_document_error("suggest", e))?
            };
            (
                Some(snap.slot_idx),
                Some(snap.coverage),
                snap.live_shape,
                snap.word_counts,
            )
        }
        None => (None, None, None, None),
    };
    let use_cache = doc_shape.is_none() && doc_word_counts.is_none();
    let slot_revisions: Vec<(usize, pg_lexicon::Revision)> = (0..session.grammar_count())
        .map(|i| (i, session.lexicon_revision_of(i)))
        .collect();
    let training_key = if session.is_multi_grammar() {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        for i in 0..session.grammar_count() {
            session.training_of(i).map_or(0, |t| t.id()).hash(&mut h);
        }
        h.finish()
    } else {
        training.map_or(0, |t| t.id())
    };
    let key = stage::key_of(
        session,
        request,
        bounds,
        training_key,
        slot_revisions,
        &weights,
    );
    // Active open-document signals skip SuggestCache to prevent cross-document poisoning; a cancelled request always stops via the search.
    if use_cache {
        if let Some(hit) = stage::lookup(session, &key).filter(|_| !bounds.is_cancelled()) {
            let mut answer = SuggestAnswer {
                stage: request.first_answer_ms.map(|_| 2),
                document_coverage: doc_coverage,
                ..(*hit).clone()
            };
            rerank_cached_answer(
                session,
                &mut answer,
                bounds,
                doc_owner,
                doc_shape.as_ref(),
                doc_word_counts.as_deref(),
                &weights,
                request.max_cost.map(CostTable::units_of),
            );
            return Ok(answer);
        }
    }
    let answer = run_pooled_with_doc(
        session,
        request,
        bounds,
        true,
        candidates::MAX_COSTED_CANDIDATES,
        RankContext {
            training,
            doc_owner,
            doc_shape: doc_shape.as_ref(),
            doc_word_counts: doc_word_counts.as_deref(),
            document_coverage: doc_coverage,
            weights: &weights,
        },
    )?;
    if use_cache && stage::cacheable(&answer) {
        stage::keep(session, key, &answer);
    }
    Ok(answer)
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
    (slot_training, active_doc, active_doc_word_counts): (
        Option<&crate::morpheme_stats::Training>,
        Option<&LiveShape>,
        Option<&SurfaceWordCounts>,
    ),
    scorer: &dyn CandidateScorer,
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
    let min_edit =
        effective_costing.map_or_else(|| scorer.cheapest_flat_edit(), |c| c.table.cheapest_edit());
    let max_cost_units = request.max_cost.map(CostTable::units_of);
    let counts_active = scorer.uses_word_shape_signals();
    let signals = ranking::suggest_signals(
        session,
        slot_idx,
        bounds,
        slot_training.filter(|_| counts_active),
        active_doc.filter(|_| counts_active),
        slot_training.and_then(Training::word_counts),
        active_doc_word_counts,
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
    let slot_screen = screen_state_of(session, slot_idx);
    let language = session.check_language_of(slot_idx).map(str::to_string);
    Ok(search_grammar_slot(
        (session, slot_idx),
        request,
        bounds,
        (slot_screen, true, None),
        (started, timeout),
        language,
        (costing.as_ref(), candidates::MAX_COSTED_CANDIDATES),
        (training, live_document, None),
        scorer,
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

/// `run_with`, with the cost pool's edit-2 cap named.
#[cfg(test)]
fn run_pooled(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    pool_cap: usize,
    (training, weights): (Option<&crate::morpheme_stats::Training>, &Weights),
) -> Result<SuggestAnswer, ErrorBody> {
    run_pooled_with_doc(
        session,
        request,
        bounds,
        use_ball,
        pool_cap,
        RankContext {
            training,
            doc_owner: None,
            doc_shape: None,
            doc_word_counts: None,
            document_coverage: None,
            weights,
        },
    )
}

struct RankContext<'a> {
    training: Option<&'a Training>,
    doc_owner: Option<usize>,
    doc_shape: Option<&'a LiveShape>,
    doc_word_counts: Option<&'a SurfaceWordCounts>,
    document_coverage: Option<CoverageState>,
    weights: &'a Weights,
}

fn run_pooled_with_doc(
    session: &Session,
    request: &SuggestRequest,
    bounds: &Bounds,
    use_ball: bool,
    pool_cap: usize,
    ctx: RankContext<'_>,
) -> Result<SuggestAnswer, ErrorBody> {
    let RankContext {
        training,
        doc_owner,
        doc_shape,
        doc_word_counts,
        document_coverage,
        weights,
    } = ctx;
    let started = Instant::now();
    let timeout = timeout_duration(request.timeout_ms);
    let order: Vec<Option<&str>> = match &request.languages {
        None => vec![None],
        Some(set) => set.iter().map(|tag| Some(tag.as_str())).collect(),
    };
    let stage = stage::Stage::of(
        request,
        bounds,
        request.word.nfc().collect(),
        document_coverage,
    );
    let mut held: Vec<(Option<String>, SpellingSource<'_>)> = Vec::new();
    for tag in order {
        let entry = match tag {
            None => Some((
                session.check_language().map(str::to_string),
                SpellingSource::Grammar(0),
            )),
            Some(tag) => session
                .spelling_source(tag)
                .map(|(own, source)| (Some(own.to_string()), source)),
        };
        if let Some(entry) = entry {
            if !held.iter().any(|(language, _)| *language == entry.0) {
                held.push(entry);
            }
        }
    }
    let first_grammar_slot = held.iter().find_map(|(_, source)| match source {
        SpellingSource::Grammar(idx) => Some(*idx),
        SpellingSource::Dictionary(_) => None,
    });
    let screen = if held.is_empty() {
        Some(screen_state_of(session, 0))
    } else {
        first_grammar_slot.map(|idx| screen_state_of(session, idx))
    };
    let costing = match &request.cost_table {
        Some(wire) => {
            let table = session
                .cost_table_of(first_grammar_slot.unwrap_or(0), wire)
                .map_err(|message| ErrorBody::new(ErrorCode::BadRequest, message))?;
            Some(Costing {
                table,
                max_cost: request.max_cost.map(CostTable::units_of),
                pool_cap,
            })
        }
        None => None,
    };
    if let Some(stage) = &stage {
        stage.set_screen(screen);
    }
    let mut results = Vec::new();
    if held.is_empty() {
        let language = request.languages.as_ref().and_then(|s| s.first().cloned());
        let scorer =
            WeightedLinearScorer::new(Arc::clone(weights.for_language(language.as_deref())));
        results.push(SuggestGroup {
            language,
            source: Source::Grammar,
            status: SuggestStatus::UnknownLanguage,
            max_edits_applied: 0,
            suggestions: Vec::new(),
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            candidates_tried: 0,
            verified: 0,
            screened_out: 0,
            candidates_made: 0,
            weights: scorer.weights_used(),
            screen: None,
        });
    }
    for (language, source) in held {
        let own: &Arc<SuggestWeights> = weights.for_language(language.as_deref());
        let scorer = WeightedLinearScorer::new(Arc::clone(own));
        let group = match source {
            SpellingSource::Grammar(slot_idx) => {
                let slot_screen = if Some(slot_idx) == first_grammar_slot {
                    screen.unwrap_or(ScreenState::Absent)
                } else {
                    screen_state_of(session, slot_idx)
                };
                let held_training = if slot_idx == 0 {
                    None
                } else {
                    session.training_of(slot_idx)
                };
                let slot_training = if slot_idx == 0 {
                    training
                } else {
                    held_training.as_deref()
                };
                let active_doc = doc_shape
                    .filter(|_| scorer.uses_word_shape_document() && doc_owner == Some(slot_idx));
                let active_doc_wc = doc_word_counts
                    .filter(|_| scorer.uses_doc_word_counts() && doc_owner == Some(slot_idx));
                search_grammar_slot(
                    (session, slot_idx),
                    request,
                    bounds,
                    (slot_screen, use_ball, stage.as_ref()),
                    (started, timeout),
                    language,
                    (costing.as_ref(), pool_cap),
                    (slot_training, active_doc, active_doc_wc),
                    &scorer,
                )
            }
            SpellingSource::Dictionary(pack) => suggest_dictionary::search_dictionary(
                pack,
                request,
                bounds,
                started,
                timeout,
                language.expect("a dictionary has a language"),
                &scorer,
            )?,
        };
        if let Some(stage) = &stage {
            let mut shown = group.clone();
            capitals::apply(&mut shown, &request.word, bounds);
            stage.finished(&shown);
        }
        results.push(group);
    }
    let applied = results
        .iter()
        .map(|group| group.max_edits_applied)
        .max()
        .unwrap_or(0);
    Ok(SuggestAnswer {
        word: request.word.nfc().collect(),
        screen,
        document_coverage,
        max_edits_applied: applied,
        results,
        stage: request.first_answer_ms.map(|_| 2),
    })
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
