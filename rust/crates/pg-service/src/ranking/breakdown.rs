//! Raw per-signal feature breakdown for `speller-bench --dump-features` and weight calibration.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
#[cfg(feature = "morphlm")]
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::morphlm_score::MorphLmScoringConfig;
#[cfg(feature = "morphlm")]
use super::morphlm_score::{apply_bayes_lift, median_of_sorted, MAX_LM_NATS, MAX_OOV_ROOT_NLL};
use super::{CandidateScorer, SurfaceWordCounts, WeightedLinearScorer};
#[cfg(feature = "morphlm")]
use super::{ContextSignals, MorphLmToken};
use crate::bounds::Bounds;
use crate::cost_table::UNIT;
use crate::morpheme_stats::{LiveShape, RecentWindow, Training};
use crate::ops::suggest::{SuggestGroup, Suggestion, SuggestionKind};
use crate::session::{Session, SpellingSource};
use crate::suggest_weights::SuggestWeights;
use crate::verdict::Status;
use crate::CancelToken;

#[cfg(feature = "morphlm")]
const MAX_CONTEXT_SIDE: usize = 16;

/// Unscaled per-candidate ranking signals aligned with `pangloss.speller_bench.features/v1`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CandidateSignalBreakdown {
    pub edit_cost: f64,
    pub tier_offset: f64,
    pub trng_shape_nll: f64,
    pub trng_attested_bonus: f64,
    pub lm_nll: f64,
    pub lm_entropy: f64,
    pub doc_word_bonus: f64,
    pub doc_recency: f64,
    pub is_vouched: bool,
}

fn sanitize_nonneg(v: f64) -> f64 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

fn grammar_slot_of(session: &Session, language: Option<&str>) -> usize {
    language
        .and_then(|tag| match session.spelling_source(tag) {
            Some((_, SpellingSource::Grammar(idx))) => Some(idx),
            _ => None,
        })
        .unwrap_or(0)
}

/// Splits `base_cost_units` into `(edit_cost, tier_offset)` in `UNIT`-normalized terms so `tier.edit2_offset` is never scaled by `vouched_cost_scale`.
fn split_edit_and_tier_cost(s: &Suggestion, weights: &SuggestWeights) -> (f64, f64) {
    let is_vouched = !s.from_grammar && s.source.is_some();
    if is_vouched {
        let edit_portion = weights.vouched_edit_portion(s.kind, s.edits);
        let scale_units = weights.vouched_edit_portion(SuggestionKind::Edit, 1);
        let non_edit = s.base_cost_units.saturating_sub(edit_portion);
        let tier_offset = sanitize_nonneg((non_edit as f64) / (UNIT as f64));
        let edit_cost = if scale_units > 0 && edit_portion > 0 {
            sanitize_nonneg((edit_portion as f64) / (scale_units as f64))
        } else if s.kind == SuggestionKind::Edit {
            f64::from(s.edits)
        } else {
            0.0
        };
        return (edit_cost, tier_offset);
    }
    let non_edit_offset = weights
        .score(s.kind, s.edits, 0, !s.changes.is_empty())
        .min(s.base_cost_units);
    let scalable_edit = s.base_cost_units.saturating_sub(non_edit_offset);
    (
        sanitize_nonneg((scalable_edit as f64) / (UNIT as f64)),
        sanitize_nonneg((non_edit_offset as f64) / (UNIT as f64)),
    )
}

#[cfg(feature = "morphlm")]
struct PreparedContext {
    slots: Vec<Option<(Option<Arc<crate::verdict::WordVerdict>>, bool)>>,
    target_idx: usize,
}

#[cfg(feature = "morphlm")]
impl PreparedContext {
    fn tokens(&self) -> Vec<MorphLmToken<'_>> {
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
                    let readings = if verdict.status == Status::Accepted {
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
    word.trim_matches(|c: char| !c.is_alphanumeric() && !is_combining_mark(c))
}

#[cfg(feature = "morphlm")]
fn outward_context_order<'a>(left: &'a [String], right: &'a [String]) -> Vec<(usize, &'a str)> {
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

#[cfg(feature = "morphlm")]
fn prepare_breakdown_context(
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

    let target_idx = left_slice.len();
    let mut slots = vec![None; left_slice.len() + 1 + right_slice.len()];
    for (pos, word) in outward_context_order(left_slice, right_slice) {
        let is_punct = token_is_punct(word);
        if is_punct || word.is_empty() {
            slots[pos] = Some((None, is_punct));
            continue;
        }
        let nfd: String = word.nfd().collect();
        let verdict = session.check_word_bounded_of(slot_idx, &nfd, bounds);
        if verdict.status == Status::Accepted {
            slots[pos] = Some((Some(verdict), false));
            continue;
        }
        let trimmed = trim_outer_punct(word);
        if !trimmed.is_empty() && trimmed.len() != word.len() {
            let trimmed_nfd: String = trimmed.nfd().collect();
            let retry = session.check_word_bounded_of(slot_idx, &trimmed_nfd, bounds);
            if retry.status == Status::Accepted {
                slots[pos] = Some((Some(retry), false));
                continue;
            }
        }
        slots[pos] = Some((Some(verdict), false));
    }
    Some(PreparedContext { slots, target_idx })
}

fn load_doc_snapshot(
    session: &Session,
    slot_idx: usize,
    document_id: Option<&str>,
) -> (
    Option<LiveShape>,
    Option<Arc<SurfaceWordCounts>>,
    Option<RecentWindow>,
) {
    let Some(doc_id) = document_id else {
        return (None, None, None);
    };
    let (snap, recency) = {
        let mut docs = session
            .documents()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let snap = docs.rank_snapshot(doc_id, session, true, true).ok();
        let recency = snap
            .as_ref()
            .filter(|s| s.slot_idx == slot_idx)
            .and_then(|_| docs.recency_snapshot(doc_id));
        (snap, recency)
    };
    match snap {
        Some(s) if s.slot_idx == slot_idx => (s.live_shape, s.word_counts, recency),
        _ => (None, None, None),
    }
}

#[cfg(feature = "morphlm")]
#[allow(clippy::too_many_arguments)]
fn fill_morphlm_signals(
    out: &mut [CandidateSignalBreakdown],
    suggestions: &[Suggestion],
    readings_by_idx: &[&[pg_parse::WordAnalysis]],
    base: &WeightedLinearScorer,
    runtime: &super::MorphLmRuntime,
    scoring: MorphLmScoringConfig,
    signals: &super::SignalStore<'_>,
    bounds: &Bounds,
) {
    let scoring = scoring.sanitized();
    let eligible: Vec<usize> = suggestions
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| {
            let is_vouched_only = !s.from_grammar && s.source.is_some();
            if s.from_override
                || s.kind == SuggestionKind::Script
                || (!s.from_grammar && !is_vouched_only)
            {
                return None;
            }
            Some(idx)
        })
        .collect();
    if eligible.is_empty() {
        return;
    }
    let empty_readings: &[pg_parse::WordAnalysis] = &[];
    let reading_slices: Vec<&[pg_parse::WordAnalysis]> = eligible
        .iter()
        .map(|&idx| readings_by_idx.get(idx).copied().unwrap_or(empty_readings))
        .collect();
    let context = signals.context();
    let (nlls, cohort_h): (Vec<Option<f64>>, Option<f64>) = match context.target_idx {
        Some(target) if target < context.sentence_tokens.len() => {
            let (nlls, _, raw_h) = runtime.score_readings_batch_with_entropy_ctx(
                context.sentence_tokens,
                target,
                &reading_slices,
                scoring,
                true,
                Some(bounds),
            );
            (nlls, raw_h)
        }
        _ => {
            // Compute cohort-mean H_pos matching `morphlm_scorer.rs` no-context fallback.
            let mut nlls = Vec::with_capacity(reading_slices.len());
            let mut h_sum = 0.0f64;
            let mut h_cnt = 0usize;
            for readings in &reading_slices {
                match runtime.score_readings_scored_with_entropy(readings, scoring, true) {
                    Some((nll, _, h)) => {
                        nlls.push(Some(nll));
                        if let Some(hv) = h.filter(|v| v.is_finite()) {
                            h_sum += hv.clamp(0.0, 1.0);
                            h_cnt += 1;
                        }
                    }
                    None => nlls.push(None),
                }
            }
            let mean_h = (h_cnt > 0).then(|| (h_sum / (h_cnt as f64)).clamp(0.0, 1.0));
            (nlls, mean_h)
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
    let lifted: Vec<Option<f64>> = nlls
        .iter()
        .zip(bg_nlls.iter())
        .map(|(nll, bg)| {
            nll.filter(|v| v.is_finite())
                .map(|v| apply_bayes_lift(v, *bg, scoring.bayes_lift_alpha, bg_fallback))
        })
        .collect();
    let mut finite_nlls: Vec<f64> = lifted
        .iter()
        .filter_map(|opt| opt.filter(|v| v.is_finite()))
        .collect();
    if finite_nlls.is_empty() {
        return;
    }
    finite_nlls.sort_by(f64::total_cmp);
    let min_nll = finite_nlls[0];
    let fallback_nll = median_of_sorted(&finite_nlls).unwrap_or(MAX_OOV_ROOT_NLL);
    let eff_h = cohort_h
        .filter(|v| v.is_finite())
        .map_or(0.0, |v| v.clamp(0.0, 1.0));
    for (idx, nll) in eligible.into_iter().zip(lifted) {
        let eff_nll = nll.filter(|v| v.is_finite()).unwrap_or(fallback_nll);
        out[idx].lm_nll = (eff_nll - min_nll).clamp(0.0, MAX_LM_NATS);
        out[idx].lm_entropy = eff_h;
    }
}

impl Session {
    /// Computes raw unscaled per-candidate ranking signals for `group`, independent of active scalar weights.
    pub fn suggest_signal_breakdowns(
        &self,
        group: &SuggestGroup,
        document_id: Option<&str>,
        context_left: &[String],
        context_right: &[String],
        scoring: MorphLmScoringConfig,
        weights: Option<&SuggestWeights>,
    ) -> Vec<CandidateSignalBreakdown> {
        if group.suggestions.is_empty() {
            return Vec::new();
        }
        let slot_idx = grammar_slot_of(self, group.language.as_deref());
        let effective_weights = weights
            .or_else(|| self.speller_weights_of(slot_idx).map(Arc::as_ref))
            .unwrap_or_else(|| SuggestWeights::default_weights());
        let token = CancelToken::new();
        let bounds = Bounds::unbounded(&token);
        let slot_training = self.training_of(slot_idx);
        let (live_shape, doc_word_counts, doc_recency) =
            load_doc_snapshot(self, slot_idx, document_id);
        let base_scorer = WeightedLinearScorer::new(Arc::new(effective_weights.clone()));

        #[cfg_attr(not(feature = "morphlm"), allow(unused_mut))]
        let mut signals = super::suggest_signals(
            self,
            slot_idx,
            &bounds,
            slot_training.as_deref(),
            live_shape.as_ref(),
            slot_training.as_deref().and_then(Training::word_counts),
            doc_word_counts.as_deref(),
            doc_recency.as_ref(),
            None,
            None,
            base_scorer.cheapest_flat_edit(),
        );

        let verdicts: Vec<Option<Arc<crate::verdict::WordVerdict>>> = group
            .suggestions
            .iter()
            .map(|s| {
                (s.from_grammar && !s.from_override && s.kind != SuggestionKind::Script).then(
                    || {
                        let nfd: String = s.word.nfd().collect();
                        self.check_word_bounded_of(slot_idx, &nfd, &bounds)
                    },
                )
            })
            .collect();
        let empty_readings: &[pg_parse::WordAnalysis] = &[];
        let readings_by_idx: Vec<&[pg_parse::WordAnalysis]> = verdicts
            .iter()
            .map(|v| match v.as_deref() {
                Some(v) if v.status == Status::Accepted => v.structured.as_slice(),
                _ => empty_readings,
            })
            .collect();

        let mut out: Vec<CandidateSignalBreakdown> = group
            .suggestions
            .iter()
            .enumerate()
            .map(|(idx, s)| {
                let is_vouched = !s.from_grammar && s.source.is_some();
                let (edit_cost, tier_offset) = split_edit_and_tier_cost(s, effective_weights);
                if s.from_override {
                    return CandidateSignalBreakdown {
                        edit_cost,
                        tier_offset,
                        is_vouched,
                        ..CandidateSignalBreakdown::default()
                    };
                }
                let trng_shape_nll = if is_vouched || s.kind == SuggestionKind::Script {
                    0.0
                } else {
                    base_scorer
                        .word_shape_nll(readings_by_idx[idx], &signals)
                        .or_else(|| s.log_prob.map(|lp| (-lp).max(0.0)))
                        .map_or(0.0, sanitize_nonneg)
                };
                let trng_attested_bonus = if is_vouched || s.kind == SuggestionKind::Script {
                    0.0
                } else {
                    let count = signals.attested_word_count(&s.word);
                    sanitize_nonneg(f64::from(count).ln_1p().ln_1p())
                };
                let doc_word_bonus = if s.kind == SuggestionKind::Script {
                    0.0
                } else {
                    let count = signals.doc_word_count(&s.word);
                    sanitize_nonneg(f64::from(count).ln_1p())
                };
                let doc_recency = if s.kind == SuggestionKind::Script {
                    0.0
                } else {
                    sanitize_nonneg(signals.doc_recency_score(&s.word))
                };
                CandidateSignalBreakdown {
                    edit_cost,
                    tier_offset,
                    trng_shape_nll,
                    trng_attested_bonus,
                    lm_nll: 0.0,
                    lm_entropy: 0.0,
                    doc_word_bonus,
                    doc_recency,
                    is_vouched,
                }
            })
            .collect();

        #[cfg(feature = "morphlm")]
        if let Some(runtime) = self.morphlm_of(slot_idx) {
            let max_seq_len = runtime.model().config.max_seq_len;
            let prepared_ctx = prepare_breakdown_context(
                self,
                slot_idx,
                context_left,
                context_right,
                max_seq_len,
                &bounds,
            );
            let ctx_tokens = prepared_ctx.as_ref().map(PreparedContext::tokens);
            if let (Some(prepared), Some(tokens)) = (prepared_ctx.as_ref(), ctx_tokens.as_deref()) {
                signals = signals.with_context(ContextSignals {
                    sentence_tokens: tokens,
                    target_idx: Some(prepared.target_idx),
                    ..Default::default()
                });
            }
            fill_morphlm_signals(
                &mut out,
                &group.suggestions,
                &readings_by_idx,
                &base_scorer,
                runtime,
                scoring,
                &signals,
                &bounds,
            );
        }
        #[cfg(not(feature = "morphlm"))]
        let _ = (context_left, context_right, scoring);

        let _ = &mut out;
        out
    }
}

#[cfg(all(test, feature = "morphlm"))]
mod tests {
    use std::sync::Arc;

    use pg_morphlm::{ModelConfig, MorphLm, Precision};

    use super::*;
    use crate::morpheme_stats::count_texts;
    use crate::ops::suggest::{
        ScoringBasis, SuggestStatus, SuggestWeightsUsed, Suggestion, SuggestionKind,
    };
    use crate::ranking::morphlm_tests::{load_fixture_session, tiny_config};
    use crate::ranking::MorphLmRuntime;
    use crate::Source;

    fn make_suggestion(
        word: &str,
        edits: u8,
        base_cost_units: u64,
        from_grammar: bool,
        source: Option<Source>,
    ) -> Suggestion {
        Suggestion {
            word: word.to_string(),
            kind: SuggestionKind::Edit,
            edits,
            cost_units: base_cost_units,
            changes: Vec::new(),
            log_prob: None,
            source,
            analyses: None,
            penalty_units: 0,
            base_cost_units,
            search_index: 0,
            from_grammar,
            from_override: false,
            has_verdict: false,
        }
    }

    fn make_group(suggestions: Vec<Suggestion>) -> SuggestGroup {
        SuggestGroup {
            language: None,
            source: Source::Grammar,
            status: SuggestStatus::Suggestions,
            complete: true,
            stop_reason: None,
            limits: Vec::new(),
            max_edits_applied: 2,
            candidates_tried: suggestions.len() as u64,
            verified: suggestions.len() as u64,
            screened_out: 0,
            candidates_made: 0,
            suggestions,
            counts_loaded: false,
            scoring_basis: ScoringBasis::default(),
            weights: SuggestWeightsUsed {
                language: "default".to_string(),
                sha: "0".repeat(64),
            },
            screen: None,
        }
    }

    #[test]
    fn split_edit_and_tier_cost_separates_tier_offset_and_inverts_vouched_scale() {
        let toml = r#"
format = "pangloss-suggest-weights/v1"
language = "test"
[edit]
sub = 1.0
ins = 1.0
del = 1.0
trans = 1.0
[variant]
case = 0.2
diacritic = 0.3
script = 0.5
[tier]
edit1_offset = 0.5
edit2_offset = 101.0
[wordlist]
vouched_cost_scale = 1.5
[frequency]
units_per_nat = 0.0
[keyboard]
scale = 1.0
"#;
        let w = SuggestWeights::from_text(toml).expect("parse weights");
        let vouched_e1 = w.vouched(SuggestionKind::Edit, 1);
        assert_eq!(vouched_e1, 2 * UNIT);
        let s_v1 = make_suggestion("foo", 1, vouched_e1, false, Some(Source::Wordlist));
        assert_eq!(split_edit_and_tier_cost(&s_v1, &w), (1.0, 0.5));

        let vouched_e2 = w.vouched(SuggestionKind::Edit, 2);
        assert_eq!(vouched_e2, 104 * UNIT);
        let s_v2 = make_suggestion("foo2", 2, vouched_e2, false, Some(Source::Wordlist));
        assert_eq!(split_edit_and_tier_cost(&s_v2, &w), (2.0, 101.0));

        let s_g2 = make_suggestion("bar2", 2, 103 * UNIT, true, Some(Source::Grammar));
        assert_eq!(split_edit_and_tier_cost(&s_g2, &w), (2.0, 101.0));

        let w0 = SuggestWeights::from_text(
            &toml.replace("vouched_cost_scale = 1.5", "vouched_cost_scale = 0.0"),
        )
        .expect("parse zero-scale weights");
        let s_v0 = make_suggestion(
            "foo0",
            2,
            w0.vouched(SuggestionKind::Edit, 2),
            false,
            Some(Source::Wordlist),
        );
        assert_eq!(split_edit_and_tier_cost(&s_v0, &w0), (2.0, 101.0));
    }

    #[test]
    fn breakdown_emits_raw_trng_attested_doc_recency_lm_entropy_and_vouched_signals() {
        let (grammar, _src, session) =
            load_fixture_session("../pg-parse/tests/data/trace-family.xml");
        let stats = count_texts(
            &session,
            [b"kib kib kib kib kib kib kib kib kib kib zodes".as_slice()],
            1,
        )
        .expect("count texts");
        let attested =
            SurfaceWordCounts::from_entries([("kib", 7u32), ("zodes", 1u32), ("filler", 9_992u32)]);
        let training = Training::load(&session, &stats)
            .expect("load training")
            .with_word_counts(Arc::new(attested));
        session.replace_training_of(0, Some(training));

        // Open a zero-parse document containing recent "kib" so doc_word_bonus and doc_recency are active.
        let doc_req = crate::Request::from_value(serde_json::json!({
            "id": "doc",
            "op": "documentStats",
            "documentId": "doc1",
            "replace": "zodes kib kib",
            "maxChecks": 0
        }))
        .expect("doc request");
        let cancel = CancelToken::new();
        let ctx = crate::CallCtx {
            cancel: &cancel,
            marks: None,
        };
        assert!(matches!(
            crate::handle(&session, doc_req, &ctx),
            crate::Response::Result(_)
        ));

        let cfg = ModelConfig {
            max_seq_len: 8,
            n_roots: grammar.morphemes.len().max(16),
            n_pos: 12,
            n_root_pos: 12,
            ..tiny_config()
        };
        let model = MorphLm::synthetic(cfg, 11, Precision::F32);
        let runtime = MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(&grammar);
        session.set_morphlm_of(0, Arc::new(runtime));

        let group = make_group(vec![
            make_suggestion("kib", 1, UNIT, true, Some(Source::Grammar)),
            make_suggestion("zodes", 2, 103 * UNIT, true, Some(Source::Grammar)),
            make_suggestion("vouchedxyz", 1, UNIT, false, Some(Source::Wordlist)),
        ]);

        // Contextual pass with default zero lm_units_per_nat / entropy_gate_strength.
        let breakdowns = session.suggest_signal_breakdowns(
            &group,
            Some("doc1"),
            &["kib".to_string()],
            &["zodes".to_string()],
            MorphLmScoringConfig::default(),
            None,
        );
        assert_eq!(breakdowns.len(), 3);
        assert!((breakdowns[0].edit_cost - 1.0).abs() < 1e-9);
        assert!((breakdowns[0].tier_offset - 0.0).abs() < 1e-9);
        assert!((breakdowns[1].edit_cost - 2.0).abs() < 1e-9);
        assert!((breakdowns[1].tier_offset - 101.0).abs() < 1e-9);
        assert!(breakdowns[0].trng_shape_nll > 0.0, "{:?}", breakdowns[0]);
        assert!(
            breakdowns[0].trng_shape_nll < breakdowns[1].trng_shape_nll,
            "frequent kib ({}) should have lower shape NLL than rare zodes ({})",
            breakdowns[0].trng_shape_nll,
            breakdowns[1].trng_shape_nll
        );
        assert!(
            (breakdowns[0].trng_attested_bonus - 7.0f64.ln_1p().ln_1p()).abs() < 1e-9,
            "{:?}",
            breakdowns[0]
        );
        assert!(
            (breakdowns[1].trng_attested_bonus - 1.0f64.ln_1p().ln_1p()).abs() < 1e-9,
            "{:?}",
            breakdowns[1]
        );
        assert!(breakdowns[0].doc_word_bonus > 0.0, "{:?}", breakdowns[0]);
        assert!(
            breakdowns[0].doc_recency > 0.0 && breakdowns[0].doc_recency.is_finite(),
            "recent doc word must have positive doc_recency: {:?}",
            breakdowns[0]
        );
        assert!(
            breakdowns[0].lm_entropy > 0.0 && breakdowns[0].lm_entropy <= 1.0,
            "raw H_norm must be computed even when entropy_gate_strength == 0: {:?}",
            breakdowns[0]
        );
        assert!(breakdowns[0].lm_nll >= 0.0 && breakdowns[0].lm_nll <= MAX_LM_NATS);
        assert!(breakdowns[1].lm_nll >= 0.0 && breakdowns[1].lm_nll <= MAX_LM_NATS);
        assert!(
            breakdowns[0].lm_nll == 0.0 || breakdowns[1].lm_nll == 0.0,
            "cohort shift puts best candidate at 0.0: {:?}",
            breakdowns
        );
        assert!(!breakdowns[0].is_vouched);
        assert!(breakdowns[2].is_vouched);
        assert_eq!(breakdowns[2].trng_shape_nll, 0.0);
        assert_eq!(breakdowns[2].trng_attested_bonus, 0.0);
        assert_eq!(breakdowns[2].doc_word_bonus, 0.0);
        assert_eq!(breakdowns[2].doc_recency, 0.0);
        assert!(breakdowns[2].lm_entropy > 0.0 && breakdowns[2].lm_entropy <= 1.0);

        // No-context pass applies cohort-mean entropy uniformly to all eligible candidates including vouched-only.
        let no_ctx = session.suggest_signal_breakdowns(
            &group,
            None,
            &[],
            &[],
            MorphLmScoringConfig::default(),
            None,
        );
        assert!(no_ctx[0].lm_entropy > 0.0 && no_ctx[0].lm_entropy <= 1.0);
        assert_eq!(no_ctx[0].lm_entropy, no_ctx[1].lm_entropy);
        assert_eq!(no_ctx[0].lm_entropy, no_ctx[2].lm_entropy);
    }

    #[test]
    fn breakdown_honors_slot_swgt_weights_when_override_is_none() {
        let (_grammar, _src, session) =
            load_fixture_session("../pg-parse/tests/data/trace-family.xml");
        let toml = r#"
format = "pangloss-suggest-weights/v1"
language = "swgt-test"
[edit]
sub = 1.0
ins = 1.0
del = 1.0
trans = 1.0
[variant]
case = 0.0
diacritic = 0.0
script = 0.0
[tier]
edit1_offset = 0.5
edit2_offset = 50.0
[wordlist]
vouched_cost_scale = 2.0
[frequency]
units_per_nat = 0.0
[keyboard]
scale = 1.0
"#;
        let swgt = SuggestWeights::from_text(toml).expect("parse swgt");
        let vouched_e2 = swgt.vouched(SuggestionKind::Edit, 2);
        session
            .set_speller_weights_of(0, Arc::new(swgt))
            .expect("install swgt");

        let group = make_group(vec![
            make_suggestion("kib", 2, 52 * UNIT, true, Some(Source::Grammar)),
            make_suggestion("vouchedxyz", 2, vouched_e2, false, Some(Source::Wordlist)),
        ]);
        let breakdowns = session.suggest_signal_breakdowns(
            &group,
            None,
            &[],
            &[],
            MorphLmScoringConfig::default(),
            None,
        );
        assert_eq!(
            (breakdowns[0].edit_cost, breakdowns[0].tier_offset),
            (2.0, 50.0)
        );
        assert_eq!(
            (breakdowns[1].edit_cost, breakdowns[1].tier_offset),
            (2.0, 50.0)
        );
    }
}
