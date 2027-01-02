//! Unified per-slot ranking configuration, cache identity, context prep, and shared MorphLM cohort scoring.

use std::sync::Arc;

#[cfg(feature = "morphlm")]
use pg_parse::WordAnalysis;
#[cfg(feature = "morphlm")]
use unicode_normalization::char::is_combining_mark;
#[cfg(feature = "morphlm")]
use unicode_normalization::UnicodeNormalization;
#[cfg(feature = "morphlm")]
use web_time::Instant;

#[cfg(feature = "morphlm")]
use super::morphlm::MorphLmRuntime;
#[cfg(feature = "morphlm")]
use super::morphlm_score::{
    apply_bayes_lift, median_of_sorted, MorphLmScoringConfig, MAX_LM_NATS, MAX_OOV_ROOT_NLL,
};
#[cfg(feature = "morphlm")]
use super::morphlm_scorer::deadline_or_cancelled;
#[cfg(feature = "morphlm")]
use super::{MorphLmToken, SignalStore, WeightedLinearScorer};
#[cfg(feature = "morphlm")]
use crate::bounds::Bounds;
#[cfg(feature = "morphlm")]
use crate::cost_table::UNIT;
#[cfg(not(feature = "morphlm"))]
use crate::ops::suggest::SuggestRequest;
#[cfg(feature = "morphlm")]
use crate::ops::suggest::{SuggestRequest, Suggestion, SuggestionKind};
use crate::session::Session;
use crate::suggest_weights::{SuggestWeights, Weights};

#[cfg(feature = "morphlm")]
const MAX_CONTEXT_SIDE: usize = 16;

/// Resolved ranking weights and optional `PGMLM1` configuration for one grammar slot.
#[derive(Debug, Clone)]
pub(crate) struct EffectiveSlotRanking {
    pub(crate) weights: Arc<SuggestWeights>,
    #[cfg(feature = "morphlm")]
    pub(crate) has_morphlm: bool,
    #[cfg(feature = "morphlm")]
    pub(crate) lm_units_per_nat: f64,
    #[cfg(feature = "morphlm")]
    pub(crate) lm_scoring: MorphLmScoringConfig,
}

impl EffectiveSlotRanking {
    /// Returns the effective weights file for `slot_idx`: host override > pack `SWGT` > shipped.
    pub(crate) fn effective_weights<'a>(
        session: &'a Session,
        slot_idx: usize,
        language: Option<&str>,
        request_weights: &'a Weights,
    ) -> &'a Arc<SuggestWeights> {
        match request_weights {
            Weights::Host(own) => own,
            Weights::Shipped => session
                .speller_weights_of(slot_idx)
                .unwrap_or_else(|| request_weights.for_language(language)),
        }
    }

    /// Resolves strict precedence: `request.lm* > request.suggestWeights[Path] > pack SWGT > shipped`.
    pub(crate) fn resolve(
        session: &Session,
        slot_idx: usize,
        language: Option<&str>,
        request_weights: &Weights,
        request: &SuggestRequest,
    ) -> Self {
        let weights = Arc::clone(Self::effective_weights(
            session,
            slot_idx,
            language,
            request_weights,
        ));
        #[cfg(feature = "morphlm")]
        let (has_morphlm, lm_units_per_nat, lm_scoring) = {
            let has_model = session.morphlm_of(slot_idx).is_some();
            let raw_w = request
                .lm_units_per_nat
                .unwrap_or_else(|| weights.lm_units_per_nat());
            let w = super::effective_lm_units_per_nat(Some(raw_w));
            let scoring =
                request.morphlm_scoring_config_with_defaults(weights.morphlm_scoring_config());
            (has_model, w, scoring)
        };
        #[cfg(not(feature = "morphlm"))]
        let _ = request;
        Self {
            weights,
            #[cfg(feature = "morphlm")]
            has_morphlm,
            #[cfg(feature = "morphlm")]
            lm_units_per_nat,
            #[cfg(feature = "morphlm")]
            lm_scoring,
        }
    }

    /// True when a verified `MLM1` model is loaded on this slot and effective `lm_units_per_nat > 0`.
    #[cfg(feature = "morphlm")]
    pub(crate) fn morphlm_active(&self) -> bool {
        self.has_morphlm && self.lm_units_per_nat.is_finite() && self.lm_units_per_nat > 0.0
    }

    /// True when active `PGMLM1` reranking requests Bayes context lift (`bayes_lift_alpha > 0`).
    pub(crate) fn morphlm_needs_bayes_lift(&self) -> bool {
        #[cfg(feature = "morphlm")]
        {
            self.morphlm_active() && self.lm_scoring.bayes_lift_alpha > 0.0
        }
        #[cfg(not(feature = "morphlm"))]
        {
            false
        }
    }

    /// True when static `TRNG` word-shape counts should be attached (frequency scoring or Bayes lift).
    pub(crate) fn needs_training_shape(&self) -> bool {
        self.weights.counts_weigh() || self.morphlm_needs_bayes_lift()
    }

    /// True when open-document word-shape counts should be snapshotted (blending or Bayes lift).
    pub(crate) fn needs_doc_shape(&self) -> bool {
        self.weights.uses_word_shape_document() || self.morphlm_needs_bayes_lift()
    }

    /// True when open-document raw surface-word counts should be snapshotted.
    pub(crate) fn needs_doc_words(&self) -> bool {
        self.weights.uses_doc_word_counts()
    }

    /// True when open-document bounded recency should be snapshotted.
    pub(crate) fn needs_doc_recency(&self) -> bool {
        self.weights.uses_doc_recency()
    }

    /// Whether any grammar slot needs an open-document word-shape snapshot for `request`.
    pub(crate) fn any_slot_needs_doc_shape(
        session: &Session,
        request_weights: &Weights,
        request: &SuggestRequest,
    ) -> bool {
        (0..session.grammar_count()).any(|slot_idx| {
            let resolved = Self::resolve(
                session,
                slot_idx,
                session.check_language_of(slot_idx),
                request_weights,
                request,
            );
            resolved.needs_doc_shape()
        }) || (matches!(request_weights, Weights::Shipped)
            && request_weights.any_uses_word_shape_document()
            && (0..session.grammar_count()).any(|i| session.speller_weights_of(i).is_none()))
    }

    /// Whether any grammar slot uses open-document raw surface-word counts.
    pub(crate) fn any_slot_needs_doc_words(session: &Session, request_weights: &Weights) -> bool {
        any_effective_weight_matches(
            request_weights,
            session,
            Weights::any_uses_doc_word_counts,
            SuggestWeights::uses_doc_word_counts,
        )
    }

    /// Whether any grammar slot uses open-document bounded recency.
    pub(crate) fn any_slot_needs_doc_recency(session: &Session, request_weights: &Weights) -> bool {
        any_effective_weight_matches(
            request_weights,
            session,
            Weights::any_uses_doc_recency,
            SuggestWeights::uses_doc_recency,
        )
    }

    /// Single authoritative `(weights_id, morphlm_key)` identity for `SuggestCache`.
    pub(crate) fn cache_identity(
        session: &Session,
        request_weights: &Weights,
        request: &SuggestRequest,
    ) -> (String, u64) {
        let base_weights = request_weights.identity();
        let weights_key = if matches!(request_weights, Weights::Host(_)) {
            base_weights
        } else {
            let pack_slots: Vec<String> = (0..session.grammar_count())
                .filter_map(|i| {
                    session
                        .speller_weights_of(i)
                        .map(|w| format!("{i}:{}", w.id()))
                })
                .collect();
            if pack_slots.is_empty() {
                base_weights
            } else {
                format!("{base_weights}|pack:{}", pack_slots.join(","))
            }
        };

        let morphlm_base = super::morphlm_cache_key(session, request.lm_units_per_nat);
        #[cfg(feature = "morphlm")]
        let morphlm_key = if morphlm_base != 0 {
            use std::hash::{Hash, Hasher};
            let mut h = std::hash::DefaultHasher::new();
            morphlm_base.hash(&mut h);
            let mut mixed = false;
            for slot_idx in 0..session.grammar_count() {
                let resolved = Self::resolve(
                    session,
                    slot_idx,
                    session.check_language_of(slot_idx),
                    request_weights,
                    request,
                );
                if !resolved.has_morphlm {
                    continue;
                }
                let weight = resolved.lm_units_per_nat;
                let cfg = resolved.lm_scoring;
                if weight > 0.0 || resolved.weights.lm_units_per_nat() > 0.0 || !cfg.is_s0_default()
                {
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
                h.finish()
            } else {
                morphlm_base
            }
        } else {
            morphlm_base
        };
        #[cfg(not(feature = "morphlm"))]
        let morphlm_key = morphlm_base;

        (weights_key, morphlm_key)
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

/// Pre-parsed sentence window surrounding a target word for masked `PGMLM1` scoring.
#[cfg(feature = "morphlm")]
pub(crate) struct PreparedContext {
    // `None` means the target slot itself; `Some((verdict, is_punct))` holds a parsed neighbor.
    slots: Vec<Option<(Option<Arc<crate::verdict::WordVerdict>>, bool)>>,
    pub(crate) target_idx: usize,
}

#[cfg(feature = "morphlm")]
impl PreparedContext {
    /// Borrows this prepared window as `MorphLmToken` slices aligned with `target_idx`.
    pub(crate) fn tokens(&self) -> Vec<MorphLmToken<'_>> {
        self.slots
            .iter()
            .map(|slot| match slot {
                None => MorphLmToken {
                    readings: &[],
                    is_punct: false,
                },
                Some((None, is_punct)) => MorphLmToken {
                    readings: &[],
                    is_punct: *is_punct,
                },
                Some((Some(verdict), is_punct)) => {
                    let readings = if verdict.status == crate::verdict::Status::Accepted {
                        verdict.structured.as_slice()
                    } else {
                        &[]
                    };
                    MorphLmToken {
                        readings,
                        is_punct: *is_punct,
                    }
                }
            })
            .collect()
    }
}

#[cfg(feature = "morphlm")]
fn token_is_punct(word: &str) -> bool {
    !word.is_empty() && !word.chars().any(char::is_alphanumeric)
}

#[cfg(feature = "morphlm")]
fn trim_outer_punct(word: &str) -> &str {
    // Keep Mn/Mc/Me combining marks so Indic viramas/matras (e.g. "மரம்.") and NFD accents survive trimming.
    word.trim_matches(|c: char| !c.is_alphanumeric() && !is_combining_mark(c))
}

/// Yields `(slot_idx, word)` outward from `target_idx = left.len()` so nearest neighbors parse first.
#[cfg(feature = "morphlm")]
pub(crate) fn outward_context_order<'a>(
    left: &'a [String],
    right: &'a [String],
) -> Vec<(usize, &'a str)> {
    let target_idx = left.len();
    let mut order = Vec::with_capacity(left.len() + right.len());
    let max_dist = left.len().max(right.len());
    for dist in 1..=max_dist {
        if dist <= left.len() {
            let slot_idx = target_idx - dist;
            order.push((slot_idx, left[slot_idx].as_str()));
        }
        if dist <= right.len() {
            let slot_idx = target_idx + dist;
            order.push((slot_idx, right[dist - 1].as_str()));
        }
    }
    order
}

/// Parses bounded surrounding sentence tokens outward from the target slot under `bounds`.
#[cfg(feature = "morphlm")]
pub(crate) fn prepare_morphlm_context(
    session: &Session,
    slot_idx: usize,
    left: &[String],
    right: &[String],
    max_seq_len: usize,
    bounds: &Bounds,
) -> Option<PreparedContext> {
    if (left.is_empty() && right.is_empty()) || max_seq_len == 0 {
        return None;
    }
    let left_cap = MAX_CONTEXT_SIDE.min(max_seq_len / 2);
    let left_start = left.len().saturating_sub(left_cap);
    let left_slice = &left[left_start..];
    let right_cap = MAX_CONTEXT_SIDE.min(max_seq_len.saturating_sub(left_slice.len() + 1));
    let right_slice = &right[..right.len().min(right_cap)];

    let started = Instant::now();
    let remaining = bounds.remaining_time();
    if remaining.is_some_and(|r| r.is_zero()) || bounds.is_cancelled() {
        return None;
    }
    let mut stopped = false;
    let parse_word = |word: &str, stopped: &mut bool| {
        let is_punct = token_is_punct(word);
        if is_punct || word.is_empty() || *stopped {
            return Some((None, is_punct));
        }
        if bounds.is_cancelled() {
            *stopped = true;
            return Some((None, false));
        }
        let iter_bounds = match remaining {
            Some(total) => {
                let left = total.saturating_sub(started.elapsed());
                if left.is_zero() {
                    *stopped = true;
                    return Some((None, false));
                }
                bounds.within_from_now(left)
            }
            None => bounds.clone(),
        };
        let nfd: String = word.nfd().collect();
        let verdict = session.check_word_bounded_of(slot_idx, &nfd, &iter_bounds);
        if verdict.cancelled || verdict.timed_out {
            *stopped = true;
            return Some((Some(verdict), false));
        }
        if verdict.status == crate::verdict::Status::Accepted {
            return Some((Some(verdict), false));
        }
        let trimmed = trim_outer_punct(word);
        if !trimmed.is_empty() && trimmed.len() != word.len() {
            let trimmed_nfd: String = trimmed.nfd().collect();
            let retry = session.check_word_bounded_of(slot_idx, &trimmed_nfd, &iter_bounds);
            if retry.cancelled || retry.timed_out {
                *stopped = true;
            }
            if retry.status == crate::verdict::Status::Accepted {
                return Some((Some(retry), false));
            }
        }
        Some((Some(verdict), false))
    };

    let target_idx = left_slice.len();
    let mut slots = vec![None; left_slice.len() + 1 + right_slice.len()];
    for (pos, word) in outward_context_order(left_slice, right_slice) {
        slots[pos] = parse_word(word, &mut stopped);
    }
    Some(PreparedContext { slots, target_idx })
}

/// Returns indices of candidates eligible for `PGMLM1` scoring (grammar and vouched-only, excluding overrides, splits, and script fixes).
#[cfg(feature = "morphlm")]
pub(crate) fn eligible_morphlm_indices(suggestions: &[Suggestion]) -> Vec<usize> {
    suggestions
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            // Include vouched-only candidates (not word splits) so they impute cohort median instead of 0.
            let is_vouched_only = !s.from_grammar && s.source.is_some();
            if s.from_override
                || s.kind == SuggestionKind::Script
                || (!s.from_grammar && !is_vouched_only)
            {
                return None;
            }
            Some(idx)
        })
        .collect()
}

/// Shared cohort-level `PGMLM1` scoring breakdown consumed by reranking and diagnostics.
#[cfg(feature = "morphlm")]
pub(crate) struct CohortLmScores {
    pub(crate) lm_entropy: Option<f64>,
    pub(crate) delta_nlls: Vec<f64>,
    pub(crate) penalties_units: Vec<u64>,
}

/// Scores an eligible cohort's readings once with Bayes lift, entropy gating, median imputation, and min-NLL shifting.
#[cfg(feature = "morphlm")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn score_morphlm_cohort(
    reading_slices: &[&[WordAnalysis]],
    base: &WeightedLinearScorer,
    runtime: &MorphLmRuntime,
    lm_units_per_nat: f64,
    scoring: MorphLmScoringConfig,
    signals: &SignalStore<'_>,
    bounds: &Bounds,
    want_entropy: bool,
    allow_zero_weight: bool,
) -> Option<CohortLmScores> {
    if (!allow_zero_weight && (lm_units_per_nat <= 0.0 || !lm_units_per_nat.is_finite()))
        || reading_slices.is_empty()
        || deadline_or_cancelled(bounds)
    {
        return None;
    }
    let scoring = scoring.sanitized();
    let want_raw_h = want_entropy || scoring.entropy_gate_strength > 0.0;
    let context = signals.context();
    let (raw_nlls, g_ent, lm_entropy) = match context.target_idx {
        Some(target) if target < context.sentence_tokens.len() => runtime
            .score_readings_batch_with_entropy_ctx(
                context.sentence_tokens,
                target,
                reading_slices,
                scoring,
                want_raw_h,
                Some(bounds),
            ),
        _ => {
            let mut out = Vec::with_capacity(reading_slices.len());
            let mut g_sum = 0.0f64;
            let mut g_cnt = 0usize;
            let mut h_sum = 0.0f64;
            let mut h_cnt = 0usize;
            for readings in reading_slices {
                if deadline_or_cancelled(bounds) {
                    return None;
                }
                match runtime.score_readings_scored_with_entropy(readings, scoring, want_raw_h) {
                    Some((nll, g, h)) => {
                        out.push(Some(nll));
                        g_sum += g;
                        g_cnt += 1;
                        if let Some(hv) = h.filter(|v| v.is_finite()) {
                            h_sum += hv.clamp(0.0, 1.0);
                            h_cnt += 1;
                        }
                    }
                    None => out.push(None),
                }
            }
            let g = if g_cnt > 0 {
                g_sum / (g_cnt as f64)
            } else {
                1.0
            };
            let raw_h =
                (want_entropy && h_cnt > 0).then(|| (h_sum / (h_cnt as f64)).clamp(0.0, 1.0));
            (out, g, raw_h)
        }
    };
    let use_bayes = scoring.bayes_lift_alpha > 0.0;
    let bg_nlls: Vec<Option<f64>> = if use_bayes {
        reading_slices
            .iter()
            .map(|r| base.word_shape_nll(r, signals))
            .collect()
    } else {
        vec![None; reading_slices.len()]
    };
    let bg_fallback = if use_bayes {
        let mut finite_bg: Vec<f64> = bg_nlls
            .iter()
            .filter_map(|opt| opt.filter(|v| v.is_finite()))
            .collect();
        finite_bg.sort_by(f64::total_cmp);
        median_of_sorted(&finite_bg).unwrap_or(0.0)
    } else {
        0.0
    };
    let lifted_nlls: Vec<Option<f64>> = raw_nlls
        .iter()
        .zip(bg_nlls.iter())
        .map(|(nll, bg)| {
            nll.filter(|v| v.is_finite())
                .map(|v| apply_bayes_lift(v, *bg, scoring.bayes_lift_alpha, bg_fallback))
        })
        .collect();
    let mut finite_nlls: Vec<f64> = lifted_nlls
        .iter()
        .filter_map(|opt| opt.filter(|v| v.is_finite()))
        .collect();
    if finite_nlls.is_empty() {
        return None;
    }
    finite_nlls.sort_by(f64::total_cmp);
    let min_nll = finite_nlls[0];
    let fallback_nll = median_of_sorted(&finite_nlls).unwrap_or(MAX_OOV_ROOT_NLL);
    let safe_w = if lm_units_per_nat.is_finite() && lm_units_per_nat > 0.0 {
        lm_units_per_nat
    } else {
        0.0
    };
    let effective_weight = safe_w * g_ent.clamp(0.0, 1.0);
    let mut delta_nlls = Vec::with_capacity(lifted_nlls.len());
    let mut penalties_units = Vec::with_capacity(lifted_nlls.len());
    for nll in &lifted_nlls {
        let eff_nll = nll.filter(|v| v.is_finite()).unwrap_or(fallback_nll);
        // Subtract cohort min NLL so best-LM stays at 0 and edit-1 isn't pushed past edit2_offset.
        let delta_nll = (eff_nll - min_nll).clamp(0.0, MAX_LM_NATS);
        let penalty = (delta_nll * effective_weight * (UNIT as f64))
            .round()
            .min(f64::from(u32::MAX)) as u64;
        delta_nlls.push(delta_nll);
        penalties_units.push(penalty);
    }
    Some(CohortLmScores {
        lm_entropy: want_entropy.then_some(lm_entropy).flatten(),
        delta_nlls,
        penalties_units,
    })
}

#[cfg(all(test, feature = "morphlm"))]
mod tests {
    use super::{outward_context_order, trim_outer_punct};

    #[test]
    fn trim_outer_punct_preserves_combining_marks_for_morphlm() {
        assert_eq!(trim_outer_punct("மரம்."), "மரம்");
        assert_eq!(trim_outer_punct("கா,"), "கா");
        assert_eq!(trim_outer_punct("a\u{0301}."), "a\u{0301}");
        assert_eq!(trim_outer_punct("„Hafið"), "Hafið");
        assert_eq!(trim_outer_punct("Lazaro."), "Lazaro");
        assert_eq!(trim_outer_punct("(ng'ombe),"), "ng'ombe");
        assert_eq!(trim_outer_punct("mwana-ume!"), "mwana-ume");
    }

    #[test]
    fn outward_context_order_visits_closest_neighbors_first_and_preserves_slots() {
        let left: Vec<String> = ["l0", "l1", "l2"].into_iter().map(str::to_owned).collect();
        let right: Vec<String> = ["r0", "r1"].into_iter().map(str::to_owned).collect();
        let order = outward_context_order(&left, &right);
        assert_eq!(
            order,
            vec![(2, "l2"), (4, "r0"), (1, "l1"), (5, "r1"), (0, "l0")]
        );
        let mut slots = vec!["<target>"; left.len() + 1 + right.len()];
        for (pos, word) in order {
            slots[pos] = word;
        }
        assert_eq!(slots, vec!["l0", "l1", "l2", "<target>", "r0", "r1"]);

        let empty_left: Vec<String> = Vec::new();
        assert_eq!(
            outward_context_order(&empty_left, &right),
            vec![(1, "r0"), (2, "r1")]
        );
        let empty_right: Vec<String> = Vec::new();
        assert_eq!(
            outward_context_order(&left, &empty_right),
            vec![(2, "l2"), (1, "l1"), (0, "l0")]
        );
    }
}
