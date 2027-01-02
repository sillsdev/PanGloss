//! Request-level caching, pooling, and multi-slot dispatch for `suggest`.

use std::sync::Arc;

use unicode_normalization::UnicodeNormalization;
use web_time::Instant;

use super::{
    capitals, readings, screen_state_for_request, search_grammar_slot, stage, suggest_dictionary,
    timeout_duration, weights_of, Costing, ScoringBasis, ScreenState, SuggestAnswer, SuggestGroup,
    SuggestRequest, SuggestStatus,
};
use crate::bounds::Bounds;
use crate::candidates;
use crate::cost_table::CostTable;
use crate::envelope::{ErrorBody, ErrorCode};
use crate::morpheme_stats::{CoverageState, LiveShape, Training};
use crate::ranking::slot_config::EffectiveSlotRanking;
#[cfg(feature = "morphlm")]
use crate::ranking::slot_config::{prepare_morphlm_context, PreparedContext};
#[cfg(feature = "morphlm")]
use crate::ranking::ContextSignals;
use crate::ranking::{self, CandidateScorer, SurfaceWordCounts, WeightedLinearScorer};
use crate::session::{Session, SpellingSource};
use crate::suggest_weights::Weights;
use crate::Source;

/// Re-applies static training and optional MorphLM ranking to a cache-hit answer (live documents bypass the cache).
fn rerank_cached_answer(
    session: &Session,
    answer: &mut SuggestAnswer,
    #[cfg_attr(not(feature = "morphlm"), allow(unused_variables))] request: &SuggestRequest,
    bounds: &Bounds,
    weights: &Weights,
    max_cost: Option<u64>,
) {
    for group in &mut answer.results {
        let slot_idx = grammar_slot_of(session, group.language.as_deref());
        let resolved =
            if group.source == Source::Grammar && group.status != SuggestStatus::UnknownLanguage {
                EffectiveSlotRanking::resolve(
                    session,
                    slot_idx,
                    group.language.as_deref(),
                    weights,
                    request,
                )
            } else {
                EffectiveSlotRanking {
                    weights: Arc::clone(weights.for_language(group.language.as_deref())),
                    #[cfg(feature = "morphlm")]
                    has_morphlm: false,
                    #[cfg(feature = "morphlm")]
                    lm_units_per_nat: 0.0,
                    #[cfg(feature = "morphlm")]
                    lm_scoring: crate::ranking::MorphLmScoringConfig::default(),
                }
            };
        let scorer = WeightedLinearScorer::new(Arc::clone(&resolved.weights));
        group.weights = scorer.weights_used();
        if group.source != Source::Grammar || group.status != SuggestStatus::Suggestions {
            continue;
        }
        let attested_active = scorer.uses_attested_word_counts();
        let doc_rec_active = resolved.needs_doc_recency();
        let need_shape = resolved.needs_training_shape();
        #[cfg(feature = "morphlm")]
        let lm_plan = resolved
            .morphlm_active()
            .then(|| session.morphlm_of(slot_idx))
            .flatten()
            .map(|runtime| (runtime, resolved.lm_units_per_nat, resolved.lm_scoring));
        let slot_training = (need_shape || attested_active || doc_rec_active)
            .then(|| session.training_of(slot_idx))
            .flatten();
        #[cfg_attr(not(feature = "morphlm"), allow(unused_mut))]
        let mut signals = ranking::suggest_signals(
            session,
            slot_idx,
            bounds,
            slot_training.as_deref().filter(|_| need_shape),
            None,
            slot_training
                .as_deref()
                .filter(|_| attested_active || doc_rec_active)
                .and_then(Training::word_counts),
            None,
            None,
            None,
            max_cost,
            scorer.cheapest_flat_edit(),
        );
        #[cfg(feature = "morphlm")]
        let mut verdict_cache = std::collections::HashMap::new();
        #[cfg(feature = "morphlm")]
        let cache_opt = lm_plan.is_some().then_some(&mut verdict_cache);
        #[cfg(not(feature = "morphlm"))]
        let cache_opt: Option<
            &mut std::collections::HashMap<String, Arc<crate::verdict::WordVerdict>>,
        > = None;
        ranking::rerank_suggest_group_with_verdicts(
            session, slot_idx, group, bounds, &scorer, &signals, cache_opt,
        );
        group.scoring_basis.morph_lm = false;
        #[cfg(feature = "morphlm")]
        if let Some((runtime, weight, scoring)) = lm_plan {
            if !group.suggestions.is_empty() && !bounds.is_cancelled() {
                let has_ctx = !request.context_left.is_empty() || !request.context_right.is_empty();
                let ctx_bounds = bounds.within(timeout_duration(request.timeout_ms));
                let skip_for_budget = ctx_bounds.remaining_time().is_some_and(|r| r.is_zero());
                if !skip_for_budget {
                    let prepared_ctx = has_ctx
                        .then(|| {
                            prepare_morphlm_context(
                                session,
                                slot_idx,
                                &request.context_left,
                                &request.context_right,
                                runtime.model().config.max_seq_len,
                                &ctx_bounds,
                            )
                        })
                        .flatten();
                    let ctx_tokens = prepared_ctx.as_ref().map(PreparedContext::tokens);
                    if let (Some(prepared), Some(tokens)) =
                        (prepared_ctx.as_ref(), ctx_tokens.as_deref())
                    {
                        signals = signals.with_context(ContextSignals {
                            sentence_tokens: tokens,
                            target_idx: Some(prepared.target_idx),
                            ..Default::default()
                        });
                    }
                    let verdicts: Vec<Option<Arc<crate::verdict::WordVerdict>>> = group
                        .suggestions
                        .iter()
                        .map(|s| {
                            (s.from_grammar
                                && !s.from_override
                                && s.kind != super::SuggestionKind::Script)
                                .then(|| {
                                    verdict_cache.get(&s.word).map(Arc::clone).unwrap_or_else(
                                        || {
                                            let nfd: String = s.word.nfd().collect();
                                            session.check_word_bounded_of(
                                                slot_idx,
                                                &nfd,
                                                &ctx_bounds,
                                            )
                                        },
                                    )
                                })
                        })
                        .collect();
                    let empty_readings: &[pg_parse::WordAnalysis] = &[];
                    let readings_by_idx: Vec<&[pg_parse::WordAnalysis]> = verdicts
                        .iter()
                        .map(|v| match v.as_deref() {
                            Some(v) if v.status == crate::verdict::Status::Accepted => {
                                v.structured.as_slice()
                            }
                            _ => empty_readings,
                        })
                        .collect();
                    group.scoring_basis.morph_lm = if scoring.is_s0_default() {
                        ranking::rerank_morphlm_suggestions(
                            &mut group.suggestions,
                            &readings_by_idx,
                            &scorer,
                            runtime,
                            weight,
                            &signals,
                            &ctx_bounds,
                        )
                    } else {
                        ranking::rerank_morphlm_suggestions_with_config(
                            &mut group.suggestions,
                            &readings_by_idx,
                            &scorer,
                            runtime,
                            weight,
                            scoring,
                            &signals,
                            &ctx_bounds,
                        )
                    };
                }
            }
        }
    }
}

/// Gives a kept answer its readings from the verdict cache, parsing a word again if its verdict was evicted.
fn attach_cached_readings(session: &Session, answer: &mut SuggestAnswer, bounds: &Bounds) {
    for group in &mut answer.results {
        let slot_idx = grammar_slot_of(session, group.language.as_deref());
        readings::attach(
            session.grammar_of(slot_idx),
            &mut group.suggestions,
            |word| {
                let nfd: String = word.nfd().collect();
                Some(session.check_word_bounded_of(slot_idx, &nfd, bounds))
            },
        );
    }
}

/// The grammar slot that answered the group of `language`.
fn grammar_slot_of(session: &Session, language: Option<&str>) -> usize {
    language
        .and_then(|tag| match session.spelling_source(tag) {
            Some((_, SpellingSource::Grammar(idx))) => Some(idx),
            _ => None,
        })
        .unwrap_or(0)
}

/// Runs `suggest` with the training counts it holds named: one set for the key, the search and the ranking.
pub(super) fn run_with_training(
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
    let (doc_owner, doc_coverage, doc_shape, doc_word_counts, doc_recency) = match &request
        .document_id
    {
        Some(doc_id) => {
            let (snap, recency) = {
                let mut docs = session
                    .documents()
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let snap = docs
                    .rank_snapshot(
                        doc_id,
                        session,
                        EffectiveSlotRanking::any_slot_needs_doc_shape(session, &weights, request),
                        EffectiveSlotRanking::any_slot_needs_doc_words(session, &weights),
                    )
                    .map_err(|e| super::super::document_stats::rank_document_error("suggest", e))?;
                let recency = EffectiveSlotRanking::any_slot_needs_doc_recency(session, &weights)
                    .then(|| docs.recency_snapshot(doc_id))
                    .flatten();
                (snap, recency)
            };
            (
                Some(snap.slot_idx),
                Some(snap.coverage),
                snap.live_shape,
                snap.word_counts,
                recency,
            )
        }
        None => (None, None, None, None, None),
    };
    let use_cache = doc_shape.is_none() && doc_word_counts.is_none() && doc_recency.is_none();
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
                request,
                bounds,
                &weights,
                request.max_cost.map(CostTable::units_of),
            );
            if request.include_analyses {
                attach_cached_readings(session, &mut answer, bounds);
            }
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
            doc_recency: doc_recency.as_ref(),
            document_coverage: doc_coverage,
            weights: &weights,
        },
    )?;
    if use_cache && stage::cacheable(&answer) {
        stage::keep(session, key, &answer);
    }
    Ok(answer)
}

/// Runs `suggest` with the cost pool's edit-2 cap named.
#[cfg(test)]
pub(super) fn run_pooled(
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
            doc_recency: None,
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
    doc_recency: Option<&'a crate::morpheme_stats::RecentWindow>,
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
        doc_recency,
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
    let screen_interrupt = bounds.interrupt();
    let screen = if held.is_empty() {
        Some(screen_state_for_request(session, 0, &screen_interrupt))
    } else {
        first_grammar_slot.map(|idx| screen_state_for_request(session, idx, &screen_interrupt))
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
            counts_loaded: false,
            scoring_basis: ScoringBasis::default(),
            screen: None,
        });
    }
    for (language, source) in held {
        let group = match source {
            SpellingSource::Grammar(slot_idx) => {
                let r = EffectiveSlotRanking::resolve(
                    session,
                    slot_idx,
                    language.as_deref(),
                    weights,
                    request,
                );
                let scorer = WeightedLinearScorer::new(Arc::clone(&r.weights));
                let slot_screen = if Some(slot_idx) == first_grammar_slot {
                    screen.unwrap_or(ScreenState::Absent)
                } else {
                    screen_state_for_request(session, slot_idx, &screen_interrupt)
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
                #[cfg(feature = "morphlm")]
                let morphlm_rerank = r
                    .morphlm_active()
                    .then(|| session.morphlm_of(slot_idx))
                    .flatten()
                    .map(|runtime| super::MorphLmRerank {
                        base: &scorer,
                        runtime,
                        lm_units_per_nat: r.lm_units_per_nat,
                        scoring: r.lm_scoring,
                    });
                #[cfg(not(feature = "morphlm"))]
                let morphlm_rerank: Option<super::MorphLmRerank<'_>> = None;
                let active_doc =
                    doc_shape.filter(|_| r.needs_doc_shape() && doc_owner == Some(slot_idx));
                let active_doc_wc =
                    doc_word_counts.filter(|_| r.needs_doc_words() && doc_owner == Some(slot_idx));
                let active_doc_rec =
                    doc_recency.filter(|_| r.needs_doc_recency() && doc_owner == Some(slot_idx));
                search_grammar_slot(
                    (session, slot_idx),
                    request,
                    bounds,
                    (slot_screen, use_ball, stage.as_ref()),
                    (started, timeout),
                    language,
                    (costing.as_ref(), pool_cap),
                    (slot_training, active_doc, active_doc_wc, active_doc_rec),
                    &scorer,
                    morphlm_rerank,
                )
            }
            SpellingSource::Dictionary(pack) => {
                let scorer = WeightedLinearScorer::new(Arc::clone(
                    weights.for_language(language.as_deref()),
                ));
                suggest_dictionary::search_dictionary(
                    pack,
                    request,
                    bounds,
                    started,
                    timeout,
                    language.expect("a dictionary has a language"),
                    &scorer,
                )?
            }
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
