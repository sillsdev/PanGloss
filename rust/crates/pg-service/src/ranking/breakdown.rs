//! Raw per-signal feature breakdown for `speller-bench --dump-features` and weight calibration.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::morphlm_score::MorphLmScoringConfig;
use super::slot_config::EffectiveSlotRanking;
#[cfg(feature = "morphlm")]
use super::slot_config::{
    eligible_morphlm_indices, prepare_morphlm_context, score_morphlm_cohort, PreparedContext,
};
#[cfg(feature = "morphlm")]
use super::ContextSignals;
use super::{CandidateScorer, SurfaceWordCounts, WeightedLinearScorer};
use crate::bounds::Bounds;
use crate::cost_table::UNIT;
use crate::morpheme_stats::{LiveShape, RecentWindow, Training};
use crate::ops::suggest::{SuggestGroup, SuggestRequest, Suggestion, SuggestionKind};
use crate::session::{Session, SpellingSource};
use crate::suggest_weights::{SuggestWeights, Weights};
use crate::verdict::Status;
use crate::CancelToken;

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
    let eligible = eligible_morphlm_indices(suggestions);
    if eligible.is_empty() {
        return;
    }
    let empty_readings: &[pg_parse::WordAnalysis] = &[];
    let reading_slices: Vec<&[pg_parse::WordAnalysis]> = eligible
        .iter()
        .map(|&idx| readings_by_idx.get(idx).copied().unwrap_or(empty_readings))
        .collect();
    let Some(cohort) = score_morphlm_cohort(
        &reading_slices,
        base,
        runtime,
        0.0,
        scoring,
        signals,
        bounds,
        true,
        true,
    ) else {
        return;
    };
    let eff_h = cohort
        .lm_entropy
        .filter(|v| v.is_finite())
        .map_or(0.0, |v| v.clamp(0.0, 1.0));
    for (idx, delta_nll) in eligible.into_iter().zip(cohort.delta_nlls) {
        out[idx].lm_nll = delta_nll;
        out[idx].lm_entropy = eff_h;
    }
}

impl Session {
    /// Computes raw unscaled per-candidate ranking signals for `group` using `request`'s effective slot weights and `[morphlm]` precedence.
    pub fn suggest_signal_breakdowns_for_request(
        &self,
        group: &SuggestGroup,
        request: &SuggestRequest,
        weights: Option<&SuggestWeights>,
    ) -> Vec<CandidateSignalBreakdown> {
        if group.suggestions.is_empty() {
            return Vec::new();
        }
        let slot_idx = grammar_slot_of(self, group.language.as_deref());
        let request_weights = match weights {
            Some(w) => Weights::Host(Arc::new(w.clone())),
            None => Weights::Shipped,
        };
        let resolved = EffectiveSlotRanking::resolve(
            self,
            slot_idx,
            group.language.as_deref(),
            &request_weights,
            request,
        );
        #[cfg(feature = "morphlm")]
        let scoring = resolved.lm_scoring;
        #[cfg(not(feature = "morphlm"))]
        let scoring = MorphLmScoringConfig::default();
        self.compute_signal_breakdowns(
            slot_idx,
            group,
            request.document_id.as_deref(),
            &request.context_left,
            &request.context_right,
            scoring,
            &resolved.weights,
        )
    }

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
        let request_weights = match weights {
            Some(w) => Weights::Host(Arc::new(w.clone())),
            None => Weights::Shipped,
        };
        let effective_weights = EffectiveSlotRanking::effective_weights(
            self,
            slot_idx,
            group.language.as_deref(),
            &request_weights,
        );
        self.compute_signal_breakdowns(
            slot_idx,
            group,
            document_id,
            context_left,
            context_right,
            scoring,
            effective_weights,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_signal_breakdowns(
        &self,
        slot_idx: usize,
        group: &SuggestGroup,
        document_id: Option<&str>,
        context_left: &[String],
        context_right: &[String],
        scoring: MorphLmScoringConfig,
        effective_weights: &Arc<SuggestWeights>,
    ) -> Vec<CandidateSignalBreakdown> {
        let token = CancelToken::new();
        let bounds = Bounds::unbounded(&token);
        let slot_training = self.training_of(slot_idx);
        let (live_shape, doc_word_counts, doc_recency) =
            load_doc_snapshot(self, slot_idx, document_id);
        let base_scorer = WeightedLinearScorer::new(Arc::clone(effective_weights));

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
            let prepared_ctx = prepare_morphlm_context(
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
    use crate::ranking::morphlm_score::MAX_LM_NATS;
    use crate::ranking::morphlm_tests::{load_fixture_session, tiny_config};
    use crate::ranking::{
        rerank_morphlm_suggestions_with_config, CandidateOrigin, MorphLmRuntime, SuggestFeatures,
    };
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

    #[test]
    fn live_cost_matches_pg_train_eval_formula_with_and_without_context() {
        let (grammar, _src, session) =
            load_fixture_session("../pg-parse/tests/data/trace-family.xml");
        let stats = count_texts(
            &session,
            [b"kib kib kib kib kib kib kib kib kib kib zodes".as_slice()],
            1,
        )
        .expect("count texts");
        let attested =
            SurfaceWordCounts::from_entries([("kib", 5u32), ("zodes", 1u32), ("filler", 9_994u32)]);
        let training = Training::load(&session, &stats)
            .expect("load training")
            .with_word_counts(Arc::new(attested));
        session.replace_training_of(0, Some(training));

        // Open a document containing recent grammar word "kib" and vouched words (clamped vs unclamped).
        let doc_req = crate::Request::from_value(serde_json::json!({
            "id": "doc-parity",
            "op": "documentStats",
            "documentId": "doc-parity",
            "replace": "vouchclmp vouchclmp vouchclmp vouchclmp vouchclmp vouchclmp vouchclmp vouchclmp vouchclmp vouchclmp vouchunc kib kib",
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
        let model = MorphLm::synthetic(cfg, 17, Precision::F32);
        let runtime = Arc::new(
            MorphLmRuntime::from_model(Arc::new(model))
                .expect("runtime")
                .with_lexicon(&grammar),
        );
        session.set_morphlm_of(0, Arc::clone(&runtime));

        let vouched_cost_scale = 1.5;
        let trng_units_per_nat_raw = 8.0;
        let attested_word_weight = 0.8;
        let doc_word_weight = 0.6;
        let doc_recency_weight = 0.8;
        let lm_units_per_nat = 10.0;
        let bayes_lift_alpha = 0.3;
        let entropy_gate_strength = 0.4;
        let temperature = 1.2;

        let toml = format!(
            r#"
format = "pangloss-suggest-weights/v1"
language = "parity"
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
edit1_offset = 0.0
edit2_offset = 101.0
[wordlist]
vouched_cost_scale = {vouched_cost_scale}
[frequency]
units_per_nat = {trng_units_per_nat_raw}
attested_word_weight = {attested_word_weight}
doc_word_weight = {doc_word_weight}
doc_recency_weight = {doc_recency_weight}
[keyboard]
scale = 1.0
[morphlm]
lm_units_per_nat = {lm_units_per_nat}
bayes_lift_alpha = {bayes_lift_alpha}
entropy_gate_strength = {entropy_gate_strength}
temperature = {temperature}
"#
        );
        let swgt = Arc::new(SuggestWeights::from_text(&toml).expect("parse parity swgt"));
        session
            .set_speller_weights_of(0, Arc::clone(&swgt))
            .expect("install swgt");

        for (label, left, right) in [
            (
                "with_context",
                vec!["kib".to_string()],
                vec!["zodes".to_string()],
            ),
            ("no_context", Vec::new(), Vec::new()),
        ] {
            let token = CancelToken::new();
            let bounds = Bounds::unbounded(&token);
            let slot_training = session.training_of(0);
            let (live_shape, doc_word_counts, doc_recency) =
                load_doc_snapshot(&session, 0, Some("doc-parity"));
            let scorer = WeightedLinearScorer::new(Arc::clone(&swgt));
            let mut signals = super::super::suggest_signals(
                &session,
                0,
                &bounds,
                slot_training.as_deref(),
                live_shape.as_ref(),
                slot_training.as_deref().and_then(Training::word_counts),
                doc_word_counts.as_deref(),
                doc_recency.as_ref(),
                None,
                None,
                scorer.cheapest_flat_edit(),
            );
            let prepared = prepare_morphlm_context(
                &session,
                0,
                &left,
                &right,
                runtime.model().config.max_seq_len,
                &bounds,
            );
            let ctx_tokens = prepared.as_ref().map(PreparedContext::tokens);
            if let (Some(p), Some(toks)) = (prepared.as_ref(), ctx_tokens.as_deref()) {
                signals = signals.with_context(ContextSignals {
                    sentence_tokens: toks,
                    target_idx: Some(p.target_idx),
                    ..Default::default()
                });
            }

            let raw_cands: Vec<(&str, u8, u64, bool, Option<Source>)> = vec![
                ("kib", 1, UNIT, true, Some(Source::Grammar)),
                ("zodes", 2, 103 * UNIT, true, Some(Source::Grammar)),
                (
                    "vouchunc",
                    1,
                    swgt.vouched(SuggestionKind::Edit, 1),
                    false,
                    Some(Source::Wordlist),
                ),
                (
                    "vouchclmp",
                    1,
                    swgt.vouched(SuggestionKind::Edit, 1),
                    false,
                    Some(Source::Wordlist),
                ),
                (
                    "vouche2",
                    2,
                    swgt.vouched(SuggestionKind::Edit, 2),
                    false,
                    Some(Source::Wordlist),
                ),
            ];
            let verdicts: Vec<Option<Arc<crate::verdict::WordVerdict>>> = raw_cands
                .iter()
                .map(|(word, _, _, from_grammar, _)| {
                    from_grammar.then(|| {
                        let nfd: String = word.nfd().collect();
                        session.check_word_bounded_of(0, &nfd, &bounds)
                    })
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

            let mut suggestions: Vec<Suggestion> = raw_cands
                .iter()
                .enumerate()
                .map(
                    |(idx, (word, edits, _base_cost_units, from_grammar, source))| {
                        let origin = if *from_grammar {
                            CandidateOrigin::Grammar
                        } else {
                            CandidateOrigin::Vouched(source.expect("vouched source"))
                        };
                        let scored = scorer.score_suggest(
                            &SuggestFeatures {
                                word,
                                kind: SuggestionKind::Edit,
                                edits: *edits,
                                raw_edit_cost_units: u64::from(*edits) * UNIT,
                                script_swapped: false,
                                origin,
                                readings: readings_by_idx[idx],
                            },
                            &signals,
                        );
                        Suggestion {
                            word: (*word).to_string(),
                            kind: SuggestionKind::Edit,
                            edits: *edits,
                            cost_units: scored.cost_units,
                            changes: Vec::new(),
                            log_prob: scored.log_prob,
                            source: *source,
                            analyses: None,
                            penalty_units: scored.penalty_units,
                            base_cost_units: scored.base_cost_units,
                            search_index: idx as u32,
                            from_grammar: *from_grammar,
                            from_override: false,
                            has_verdict: *from_grammar,
                        }
                    },
                )
                .collect();

            assert!(
                rerank_morphlm_suggestions_with_config(
                    &mut suggestions,
                    &readings_by_idx,
                    &scorer,
                    &runtime,
                    lm_units_per_nat,
                    swgt.morphlm_scoring_config(),
                    &signals,
                    &bounds,
                ),
                "{label}: morphlm rerank must apply"
            );

            // Re-align readings after sort_suggest.
            let sorted_readings: Vec<&[pg_parse::WordAnalysis]> = suggestions
                .iter()
                .map(|s| readings_by_idx[s.search_index as usize])
                .collect();
            assert_eq!(sorted_readings.len(), suggestions.len());

            // Build SuggestRequest inheriting SWGT [morphlm] defaults (all lm* fields None).
            let req = SuggestRequest {
                word: "kibx".to_string(),
                languages: None,
                max_suggestions: None,
                max_edits: Some(2),
                timeout_ms: None,
                cost_table: None,
                max_cost: None,
                first_answer_ms: None,
                max_candidates: None,
                suggest_weights: None,
                suggest_weights_path: None,
                document_id: Some("doc-parity".to_string()),
                include_analyses: false,
                lm_units_per_nat: None,
                lm_affix_weight: None,
                lm_bayes_lift_alpha: None,
                lm_entropy_gate_strength: None,
                lm_temperature: None,
                context_left: left,
                context_right: right,
            };
            let group = make_group(suggestions.clone());
            let breakdowns = session.suggest_signal_breakdowns_for_request(&group, &req, None);
            assert_eq!(breakdowns.len(), suggestions.len());

            let max_bonus_shift = (scorer.max_surface_word_bonus(&signals) as f64) / (UNIT as f64);
            let trng_units_per_nat = trng_units_per_nat_raw;
            let mut eval_costs = Vec::with_capacity(breakdowns.len());
            for (idx, (s, c)) in suggestions.iter().zip(breakdowns.iter()).enumerate() {
                let lm_gate = (1.0 - entropy_gate_strength * c.lm_entropy.clamp(0.0, 1.0)).max(0.0);
                let lm_term = lm_units_per_nat * lm_gate * c.lm_nll;
                let recon = if c.is_vouched {
                    let scaled_edit = vouched_cost_scale * c.edit_cost;
                    let raw_doc =
                        doc_word_weight * c.doc_word_bonus + doc_recency_weight * c.doc_recency;
                    if s.word == "vouchclmp" {
                        assert!(
                            raw_doc > scaled_edit,
                            "{label}: vouchclmp must exercise clamping"
                        );
                    }
                    if s.word == "vouchunc" {
                        assert!(
                            raw_doc < scaled_edit,
                            "{label}: vouchunc must stay unclamped"
                        );
                    }
                    c.tier_offset + (scaled_edit - raw_doc).max(0.0) + lm_term
                } else {
                    c.tier_offset + c.edit_cost + trng_units_per_nat * c.trng_shape_nll
                        - attested_word_weight * c.trng_attested_bonus
                        - doc_word_weight * c.doc_word_bonus
                        - doc_recency_weight * c.doc_recency
                        + lm_term
                };
                let live_shifted = s.cost() - max_bonus_shift;
                let diff = (recon - live_shifted).abs();
                // Three independent `.round()` calls (TRNG, surface bonus, LM) bound total drift at 3 * 0.5 / UNIT.
                assert!(
                    diff <= 1.5 / (UNIT as f64),
                    "{label} cand {} ({}): recon={recon} live_shifted={live_shifted} diff={diff} > 1.5/UNIT ({:?})",
                    idx,
                    s.word,
                    c
                );
                eval_costs.push((idx, recon));
            }
            let live_order: Vec<usize> = (0..suggestions.len()).collect();
            eval_costs.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            let recon_order: Vec<usize> = eval_costs.into_iter().map(|(i, _)| i).collect();
            assert_eq!(recon_order, live_order, "{label}: ranking order mismatch");
        }
    }
}
