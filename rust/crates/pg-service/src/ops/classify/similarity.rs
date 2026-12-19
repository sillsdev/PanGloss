//! Bounded similarity search for `classify`: reuses `suggest` candidates, `CostedTier2`, and FST screen prefiltering.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::{
    ClassifyNearMiss, ClassifySimilarityOptions, ClassifyStopReason, DEFAULT_MAX_CANDIDATES,
    DEFAULT_MAX_RESULTS, DEFAULT_MAX_SIMILARITY_WORDS,
};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind};
use crate::cost_table::{self, CostTable};
use crate::ops::check::{never_offered, Verdicts};
use crate::ops::suggest::alphabet_of_slot;
use crate::ops::suggest_screen::{screen_rejects_words, screen_state_of, ScreenState};
use crate::ops::suggest_words;
use crate::session::Session;
use crate::suggest_weights::SuggestWeights;
use crate::verdict::Status;

const CHUNK: usize = 64;

/// Per-request budget tracking unique eligible rejected types evaluated via similarity.
pub(super) struct SimilarityBudget {
    pub(super) enabled: bool,
    pub(super) max_similarity_words: usize,
    pub(super) max_candidates: usize,
    pub(super) max_results: usize,
    used_words: usize,
}

impl SimilarityBudget {
    pub(super) fn from_options(options: Option<&ClassifySimilarityOptions>) -> Self {
        match options {
            Some(opts) if opts.enabled => Self {
                enabled: true,
                max_similarity_words: opts
                    .max_similarity_words
                    .unwrap_or(DEFAULT_MAX_SIMILARITY_WORDS),
                max_candidates: opts.max_candidates.unwrap_or(DEFAULT_MAX_CANDIDATES),
                max_results: opts.max_results.unwrap_or(DEFAULT_MAX_RESULTS),
                used_words: 0,
            },
            _ => Self {
                enabled: false,
                max_similarity_words: 0,
                max_candidates: 0,
                max_results: 0,
                used_words: 0,
            },
        }
    }

    pub(super) fn can_take(&self) -> bool {
        self.used_words < self.max_similarity_words
    }

    pub(super) fn take(&mut self) {
        self.used_words += 1;
    }
}

struct SearchCtx<'a, 'v> {
    session: &'a Session,
    verdicts: &'a mut Verdicts<'v>,
    primary_lang: Option<&'a str>,
    screen_state: ScreenState,
    max_candidates: usize,
    max_results: usize,
    deadline: Option<Instant>,
    verified: usize,
    found: HashMap<String, u8>,
    self_nfc: String,
}

impl<'a, 'v> SearchCtx<'a, 'v> {
    fn check_stop(&self) -> Result<(), ClassifyStopReason> {
        if self.verdicts.bounds.is_cancelled() || self.verdicts.cancelled {
            return Err(ClassifyStopReason::Cancelled);
        }
        if self.deadline.is_some_and(|dl| Instant::now() >= dl) {
            return Err(ClassifyStopReason::TimedOut);
        }
        Ok(())
    }

    fn remaining(&self) -> Option<Duration> {
        self.deadline
            .map(|dl| dl.saturating_duration_since(Instant::now()))
    }

    fn done(&self) -> bool {
        self.verified >= self.max_candidates || self.found.len() >= self.max_results
    }

    fn verify_candidate(&mut self, candidate: &Candidate) -> Result<(), ClassifyStopReason> {
        self.check_stop()?;
        if self.done() {
            return Ok(());
        }
        if never_offered(self.verdicts.bounds, self.primary_lang, &candidate.word) {
            return Ok(());
        }
        let call_bounds: Cow<'_, Bounds> = match self.remaining() {
            Some(rem) => {
                if rem.is_zero() {
                    return Err(ClassifyStopReason::TimedOut);
                }
                Cow::Owned(self.verdicts.bounds.within(rem))
            }
            None => Cow::Borrowed(self.verdicts.bounds),
        };
        self.verified += 1;
        let verdict = self.verdicts.of_bounded(0, &candidate.word, &call_bounds);
        if verdict.cancelled || self.verdicts.bounds.is_cancelled() {
            return Err(ClassifyStopReason::Cancelled);
        }
        if verdict.timed_out && self.deadline.is_some_and(|dl| Instant::now() >= dl) {
            return Err(ClassifyStopReason::TimedOut);
        }
        if verdict.status == Status::Accepted {
            let nfc: String = candidate.word.nfc().collect();
            if nfc != self.self_nfc {
                self.found
                    .entry(nfc)
                    .and_modify(|d| *d = (*d).min(candidate.edits))
                    .or_insert(candidate.edits);
            }
        }
        Ok(())
    }

    fn run_chunks(
        &mut self,
        iter: impl Iterator<Item = Candidate>,
        #[cfg(feature = "screen")] ball: Option<&crate::screen::BallFilter>,
    ) -> Result<(), ClassifyStopReason> {
        let mut iter = iter.peekable();
        while !self.done() && iter.peek().is_some() {
            self.check_stop()?;
            let chunk: Vec<Candidate> = iter.by_ref().take(CHUNK).collect();
            let rejected = self.screen_chunk(
                &chunk,
                #[cfg(feature = "screen")]
                ball,
            );
            for (idx, candidate) in chunk.iter().enumerate() {
                if self.done() {
                    break;
                }
                if rejected[idx] {
                    continue;
                }
                self.verify_candidate(candidate)?;
            }
        }
        Ok(())
    }

    fn screen_chunk(
        &self,
        chunk: &[Candidate],
        #[cfg(feature = "screen")] ball: Option<&crate::screen::BallFilter>,
    ) -> Vec<bool> {
        if self.screen_state != ScreenState::Used {
            return vec![false; chunk.len()];
        }
        #[cfg(feature = "screen")]
        if let Some(filter) = ball {
            if let Some(rejected) = super::super::suggest_screen::ball_excludes_words(
                self.session,
                0,
                filter,
                chunk.iter().map(|c| c.word.as_str()),
            ) {
                return rejected;
            }
        }
        screen_rejects_words(
            self.session,
            0,
            self.verdicts.bounds,
            chunk.iter().map(|c| c.word.as_str()),
            chunk.len(),
            || {
                self.verdicts.bounds.is_cancelled()
                    || self.deadline.is_some_and(|dl| Instant::now() >= dl)
            },
        )
    }

    #[cfg(feature = "screen")]
    fn ball_filter(
        &self,
        word: &str,
        alphabet: &Alphabet,
        edits: u8,
        cap_budget: Duration,
    ) -> Result<Option<crate::screen::BallFilter>, ClassifyStopReason> {
        if self.screen_state != ScreenState::Used {
            return Ok(None);
        }
        let budget = match self.remaining() {
            Some(rem) => cap_budget.min(rem),
            None => cap_budget,
        };
        let Some(outcome) = super::super::suggest_screen::ball_filter_for_words(
            self.session,
            0,
            word,
            edits,
            alphabet,
            self.verdicts.bounds,
            budget,
        ) else {
            return Ok(None);
        };
        match outcome {
            crate::screen::Ball::Filter(filter) => Ok(Some(filter)),
            crate::screen::Ball::Undecided(_) => Ok(None),
            crate::screen::Ball::Stopped => {
                self.check_stop()?;
                Ok(None)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn find_near_misses(
    session: &Session,
    verdicts: &mut Verdicts<'_>,
    primary_lang: Option<&str>,
    orig_nfd: &str,
    search_word_nfd: &str,
    max_candidates: usize,
    max_results: usize,
    deadline: Option<Instant>,
) -> Result<Vec<ClassifyNearMiss>, ClassifyStopReason> {
    let screen_state = screen_state_of(session, 0);
    // Without a ready screen, cap at edit-1 (skip edit-2).
    let max_edits: u64 = if screen_state == ScreenState::Used {
        2
    } else {
        1
    };

    let mut ctx = SearchCtx {
        session,
        verdicts,
        primary_lang,
        screen_state,
        max_candidates,
        max_results,
        deadline,
        verified: 0,
        found: HashMap::new(),
        self_nfc: orig_nfd.nfc().collect(),
    };
    ctx.check_stop()?;

    let alphabet = alphabet_of_slot(session, 0);
    let (tier0, _) = candidates::tier0(search_word_nfd, &alphabet);
    let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
    seen.insert(search_word_nfd.to_string());
    seen.insert(orig_nfd.to_string());

    // Tier 0: case and diacritic variants (distance 0).
    ctx.run_chunks(
        tier0.into_iter(),
        #[cfg(feature = "screen")]
        None,
    )?;

    // Tier 1: edit-1 candidates (distance 1).
    let flat = CostTable::flat([cost_table::UNIT; 4]);
    let mut seen_tier1 = seen.clone();
    let edit1_words = candidates::tier1(search_word_nfd, &alphabet, &mut seen_tier1);
    if !ctx.done() && !edit1_words.is_empty() {
        #[cfg(feature = "screen")]
        let ball1 = ctx.ball_filter(search_word_nfd, &alphabet, 1, Duration::from_secs(2))?;
        let tier1_candidates = edit1_words.iter().cloned().map(|word| Candidate {
            word,
            kind: Kind::Edit,
            edits: 1,
            cost: cost_table::UNIT,
        });
        ctx.run_chunks(
            tier1_candidates,
            #[cfg(feature = "screen")]
            ball1.as_ref(),
        )?;
    }

    // Tier 2: lazy best-first edit-2 via CostedTier2 (only when screen == Used).
    if max_edits >= 2 && !ctx.done() && !edit1_words.is_empty() {
        run_tier2(
            &mut ctx,
            search_word_nfd,
            &alphabet,
            &flat,
            &seen,
            &edit1_words,
        )?;
    }

    // Merge vouched words (wordLists accepted / fieldworks correct) within max_edits.
    let weights = SuggestWeights::default_weights();
    let (vouched, _) = suggest_words::scan(
        ctx.verdicts.bounds,
        primary_lang,
        search_word_nfd,
        max_edits,
        weights,
    );
    ctx.check_stop()?;
    for item in vouched {
        if item.word != ctx.self_nfc {
            ctx.found
                .entry(item.word)
                .and_modify(|d| *d = (*d).min(item.edits))
                .or_insert(item.edits);
        }
    }

    let mut out: Vec<ClassifyNearMiss> = ctx
        .found
        .into_iter()
        .map(|(word, distance)| ClassifyNearMiss { word, distance })
        .collect();
    out.sort_by(|a, b| {
        a.distance
            .cmp(&b.distance)
            .then_with(|| a.word.cmp(&b.word))
    });
    out.truncate(max_results);
    Ok(out)
}

#[cfg(feature = "screen")]
fn run_tier2(
    ctx: &mut SearchCtx<'_, '_>,
    search_word_nfd: &str,
    alphabet: &Alphabet,
    flat: &CostTable,
    seen: &HashSet<String>,
    edit1_words: &[String],
) -> Result<(), ClassifyStopReason> {
    let ball2 = ctx.ball_filter(search_word_nfd, alphabet, 2, Duration::from_secs(2))?;
    let one: HashMap<String, u64> = edit1_words
        .iter()
        .map(|w| (w.clone(), cost_table::UNIT))
        .collect();
    let parents: Vec<(String, u64)> = edit1_words
        .iter()
        .map(|w| (w.clone(), cost_table::UNIT))
        .collect();
    let bounds = ctx.verdicts.bounds;
    let deadline = ctx.deadline;
    let mut stop = || bounds.is_cancelled() || deadline.is_some_and(|dl| Instant::now() >= dl);
    let mut tier2 = candidates::CostedTier2::new(
        alphabet,
        flat,
        seen,
        one,
        parents,
        None,
        candidates::MAX_COSTED_CANDIDATES,
        Some(candidates::MAX_COSTED_CANDIDATES as u64),
        &mut stop,
    );
    while !ctx.done() && tier2.peek_has_next() {
        ctx.check_stop()?;
        let chunk: Vec<Candidate> = tier2.by_ref().take(CHUNK).collect();
        if chunk.is_empty() {
            break;
        }
        let rejected = ctx.screen_chunk(&chunk, ball2.as_ref());
        for (idx, candidate) in chunk.iter().enumerate() {
            if ctx.done() {
                break;
            }
            if rejected[idx] {
                continue;
            }
            ctx.verify_candidate(candidate)?;
        }
    }
    ctx.check_stop()?;
    Ok(())
}

#[cfg(not(feature = "screen"))]
fn run_tier2(
    _ctx: &mut SearchCtx<'_, '_>,
    _search_word_nfd: &str,
    _alphabet: &Alphabet,
    _flat: &CostTable,
    _seen: &HashSet<String>,
    _edit1_words: &[String],
) -> Result<(), ClassifyStopReason> {
    Ok(())
}
