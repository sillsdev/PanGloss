//! Bounded similarity search for `classify`: reuses `suggest` candidates, lazy `Tier2`, and FST screen prefiltering.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use unicode_normalization::UnicodeNormalization;
use web_time::{Duration, Instant};

use super::{
    ClassifyNearMiss, ClassifySimilarityOptions, ClassifyStopReason, DEFAULT_MAX_CANDIDATES,
    DEFAULT_MAX_RESULTS, DEFAULT_MAX_SIMILARITY_WORDS,
};
use crate::bounds::Bounds;
use crate::candidates::{self, Alphabet, Candidate, Kind};
use crate::cost_table;
use crate::ops::check::{never_offered, Verdicts};
use crate::ops::suggest::{alphabet_of_slot, MAX_WORD_CHARS};
use crate::ops::suggest_screen::{screen_rejects_words, screen_state_of, ScreenState};
use crate::ops::suggest_words;
use crate::ranking::{SignalStore, WeightedLinearScorer};
use crate::session::Session;
use crate::suggest_weights::SuggestWeights;
use crate::verdict::Status;

const CHUNK: usize = 64;
/// Default wall-clock cap for each ball-filter build when `timeoutMs` is omitted.
#[cfg(feature = "screen-runtime")]
const DEFAULT_BALL_BUDGET: Duration = Duration::from_millis(500);
/// Hard cap on unique edit-2 candidates inspected per rejected type (prevents spinning when the screen rejects everything).
#[cfg(feature = "screen-runtime")]
const MAX_TIER2_CANDIDATES: usize = 65_536;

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
        #[cfg(feature = "screen-runtime")] ball: Option<&crate::screen::BallFilter>,
    ) -> Result<(), ClassifyStopReason> {
        let mut iter = iter.peekable();
        while !self.done() && iter.peek().is_some() {
            self.check_stop()?;
            let chunk: Vec<Candidate> = iter.by_ref().take(CHUNK).collect();
            let rejected = self.screen_chunk(
                &chunk,
                #[cfg(feature = "screen-runtime")]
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
        #[cfg(feature = "screen-runtime")] ball: Option<&crate::screen::BallFilter>,
    ) -> Vec<bool> {
        if self.screen_state != ScreenState::Used {
            return vec![false; chunk.len()];
        }
        #[cfg(feature = "screen-runtime")]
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

    #[cfg(feature = "screen-runtime")]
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
            Some(rem) => {
                if rem.is_zero() {
                    return Err(ClassifyStopReason::TimedOut);
                }
                cap_budget.min(rem)
            }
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
    if search_word_nfd.nfc().count() > MAX_WORD_CHARS {
        return Ok(Vec::new());
    }
    let (tier0, _) = candidates::tier0(search_word_nfd, &alphabet);
    let mut seen: HashSet<String> = tier0.iter().map(|c| c.word.clone()).collect();
    seen.insert(search_word_nfd.to_string());
    seen.insert(orig_nfd.to_string());

    // Tier 0: case and diacritic variants (distance 0).
    ctx.run_chunks(
        tier0.into_iter(),
        #[cfg(feature = "screen-runtime")]
        None,
    )?;

    // Tier 1: edit-1 candidates (distance 1).
    let mut seen_tier1 = seen;
    let edit1_words = candidates::tier1(search_word_nfd, &alphabet, &mut seen_tier1);
    if !ctx.done() && !edit1_words.is_empty() {
        #[cfg(feature = "screen-runtime")]
        let ball1 = ctx.ball_filter(search_word_nfd, &alphabet, 1, DEFAULT_BALL_BUDGET)?;
        let tier1_candidates = edit1_words.iter().cloned().map(|word| Candidate {
            word,
            kind: Kind::Edit,
            edits: 1,
            cost: cost_table::UNIT,
        });
        ctx.run_chunks(
            tier1_candidates,
            #[cfg(feature = "screen-runtime")]
            ball1.as_ref(),
        )?;
    }

    // Tier 2: genuinely lazy one-parent-at-a-time edit-2 via `candidates::Tier2` (only when screen == Used).
    if max_edits >= 2 && !ctx.done() && !edit1_words.is_empty() {
        run_tier2(
            &mut ctx,
            search_word_nfd,
            &alphabet,
            seen_tier1,
            &edit1_words,
        )?;
    }

    // Merge vouched words (wordLists accepted / fieldworks correct) within max_edits.
    ctx.check_stop()?;
    let scorer = WeightedLinearScorer::new(Arc::clone(SuggestWeights::default_weights()));
    let signals = SignalStore::empty()
        .with_word_lists(Some(ctx.verdicts.bounds.lists()))
        .with_spelling_marks(Some(ctx.verdicts.bounds.marks()));
    let (vouched, _) = suggest_words::scan_until(
        ctx.verdicts.bounds,
        primary_lang,
        search_word_nfd,
        max_edits,
        &scorer,
        &signals,
        ctx.deadline,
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

#[cfg(feature = "screen-runtime")]
fn run_tier2(
    ctx: &mut SearchCtx<'_, '_>,
    search_word_nfd: &str,
    alphabet: &Alphabet,
    seen: HashSet<String>,
    edit1_words: &[String],
) -> Result<(), ClassifyStopReason> {
    let ball2 = ctx.ball_filter(search_word_nfd, alphabet, 2, DEFAULT_BALL_BUDGET)?;
    let mut tier2 = candidates::Tier2::new(edit1_words, alphabet, seen);
    let mut inspected = 0usize;
    run_lazy_tier2(
        ctx,
        &mut tier2,
        &mut inspected,
        MAX_TIER2_CANDIDATES,
        ball2.as_ref(),
    )
}

#[cfg(feature = "screen-runtime")]
fn run_lazy_tier2(
    ctx: &mut SearchCtx<'_, '_>,
    tier2: &mut candidates::Tier2<'_>,
    inspected: &mut usize,
    max_tier2_candidates: usize,
    ball: Option<&crate::screen::BallFilter>,
) -> Result<(), ClassifyStopReason> {
    while !ctx.done() && *inspected < max_tier2_candidates {
        ctx.check_stop()?;
        let take = CHUNK.min(max_tier2_candidates - *inspected);
        let chunk: Vec<Candidate> = tier2
            .by_ref()
            .take(take)
            .map(|word| Candidate {
                word,
                kind: Kind::Edit,
                edits: 2,
                cost: 2 * cost_table::UNIT,
            })
            .collect();
        if chunk.is_empty() {
            break;
        }
        *inspected += chunk.len();
        let rejected = ctx.screen_chunk(&chunk, ball);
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

#[cfg(not(feature = "screen-runtime"))]
fn run_tier2(
    _ctx: &mut SearchCtx<'_, '_>,
    _search_word_nfd: &str,
    _alphabet: &Alphabet,
    _seen: HashSet<String>,
    _edit1_words: &[String],
) -> Result<(), ClassifyStopReason> {
    Ok(())
}

#[cfg(all(test, feature = "screen-runtime"))]
mod tests {
    use super::*;
    use crate::bounds::CancelToken;
    use crate::rich_trace::TraceMetadata;
    use crate::{GrammarSource, LoadReport};
    use pg_parse::EngineConfig;

    fn test_session() -> Session {
        const TRACE_XML: &str = include_str!("../../../../pg-parse/tests/data/trace-family.xml");
        let grammar = Arc::new(pg_grammar::load(TRACE_XML).expect("trace grammar loads"));
        Session::open(
            grammar,
            GrammarSource {
                semantic_hash: "aa".repeat(32),
                writing_system_digest: Some("bb".repeat(32)),
            },
            EngineConfig::cli().with_work_cap(5_000_000),
            LoadReport {
                metadata: TraceMetadata {
                    vernacular_writing_systems: vec!["qaa".into()],
                    ..TraceMetadata::default()
                },
                ..LoadReport::default()
            },
        )
    }

    #[test]
    fn lazy_tier2_stops_at_candidate_budget_without_expanding_all_parents() {
        let session = test_session();
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let mut verdicts = Verdicts::new(&session, &bounds);
        let alphabet = Alphabet::new(["a", "b", "c", "d", "e", "f"]);
        let mut seen = HashSet::new();
        let parents = candidates::tier1("abcdef", &alphabet, &mut seen);
        assert!(parents.len() > 20, "need enough parents to prove laziness");

        let mut tier2 = candidates::Tier2::new(&parents, &alphabet, seen);
        let mut ctx = SearchCtx {
            session: &session,
            verdicts: &mut verdicts,
            primary_lang: Some("qaa"),
            screen_state: ScreenState::Absent,
            max_candidates: 256,
            max_results: 20,
            deadline: None,
            verified: 0,
            found: HashMap::new(),
            self_nfc: "abcdef".to_string(),
        };
        let mut inspected = 0usize;
        run_lazy_tier2(&mut ctx, &mut tier2, &mut inspected, CHUNK, None).unwrap();

        assert_eq!(inspected, CHUNK);
        assert!(
            tier2.parents_expanded() < parents.len(),
            "expected lazy expansion, expanded {} of {} parents",
            tier2.parents_expanded(),
            parents.len()
        );
    }

    #[test]
    fn lazy_tier2_stops_immediately_when_deadline_expired() {
        let session = test_session();
        let cancel = CancelToken::new();
        let bounds = Bounds::unbounded(&cancel);
        let mut verdicts = Verdicts::new(&session, &bounds);
        let alphabet = Alphabet::new(["a", "b", "c", "d"]);
        let mut seen = HashSet::new();
        let parents = candidates::tier1("abcd", &alphabet, &mut seen);
        let mut tier2 = candidates::Tier2::new(&parents, &alphabet, seen);
        let mut ctx = SearchCtx {
            session: &session,
            verdicts: &mut verdicts,
            primary_lang: Some("qaa"),
            screen_state: ScreenState::Absent,
            max_candidates: 256,
            max_results: 20,
            deadline: Some(Instant::now()),
            verified: 0,
            found: HashMap::new(),
            self_nfc: "abcd".to_string(),
        };
        let mut inspected = 0usize;
        let err = run_lazy_tier2(
            &mut ctx,
            &mut tier2,
            &mut inspected,
            MAX_TIER2_CANDIDATES,
            None,
        )
        .unwrap_err();
        assert_eq!(err, ClassifyStopReason::TimedOut);
        assert_eq!(inspected, 0);
        assert_eq!(tier2.parents_expanded(), 0);
    }
}
