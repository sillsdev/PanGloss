//! Unit tests for `MorphLmScoringConfig`, affix-head scoring, Bayes lift, entropy gating, and temperature.

use std::sync::Arc;

use pg_morphlm::{ModelConfig, MorphLm, Precision};
use pg_parse::WordAnalysis;

use crate::bounds::Bounds;
use crate::ops::suggest::{Suggestion, SuggestionKind};
use crate::ranking::morphlm_tests::{analysis, load_fixture_session, tiny_config, word};
use crate::ranking::scorer::CandidateScorer;
use crate::ranking::{
    morphlm_grammar_hash, morphlm_vocab_hash, rerank_morphlm_suggestions_with_config,
    MorphLmRuntime, SignalStore, WeightedLinearScorer,
};
use crate::CancelToken;

#[test]
fn morphlm_scoring_config_default_matches_s0_and_sanitizes_invalid_values() {
    use super::morphlm_score::MorphLmScoringConfig;

    let def = MorphLmScoringConfig::default();
    assert!(def.is_s0_default());
    assert_eq!(def.affix_weight, 0.0);
    assert_eq!(def.bayes_lift_alpha, 0.0);
    assert_eq!(def.entropy_gate_strength, 0.0);
    assert_eq!(def.temperature, 1.0);

    let bad = MorphLmScoringConfig {
        affix_weight: -2.0,
        bayes_lift_alpha: 5.0,
        entropy_gate_strength: f64::NAN,
        temperature: 0.0,
    }
    .sanitized();
    assert_eq!(bad.affix_weight, 0.0);
    assert_eq!(bad.bayes_lift_alpha, 1.0);
    assert_eq!(bad.entropy_gate_strength, 0.0);
    assert_eq!(bad.temperature, 1.0);

    let bad_t = MorphLmScoringConfig {
        temperature: f64::NAN,
        affix_weight: f64::INFINITY,
        bayes_lift_alpha: -0.5,
        entropy_gate_strength: 2.5,
    }
    .sanitized();
    assert_eq!(bad_t.temperature, 1.0);
    assert_eq!(bad_t.affix_weight, 0.0);
    assert_eq!(bad_t.bayes_lift_alpha, 0.0);
    assert_eq!(bad_t.entropy_gate_strength, 1.0);

    // Default config is bit-identical to S0 across single, ctx, and batch scoring.
    let model = Arc::new(MorphLm::synthetic(tiny_config(), 251, Precision::F32));
    let rt = Arc::new(MorphLmRuntime::from_model(model).expect("runtime"));
    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];
    let r_a = [analysis(&[2], 0, 1)];
    let r_b = [analysis(&[3], 0, 2), analysis(&[4], 0, 1)];
    assert_eq!(
        rt.score_readings_nll(&r_a),
        rt.score_readings_scored(&r_a, def).map(|(n, _)| n)
    );
    assert_eq!(
        rt.score_readings_nll_ctx(&tokens, 1, &r_b),
        rt.score_readings_ctx_scored(&tokens, 1, &r_b, def)
            .map(|(n, _)| n)
    );
    let (batch_nlls, g_ent) =
        rt.score_readings_batch_scored_ctx(&tokens, 1, &[&r_a, &r_b], def, None);
    assert_eq!(
        batch_nlls,
        rt.score_readings_batch_nll_ctx(&tokens, 1, &[&r_a, &r_b])
    );
    assert_eq!(g_ent, 1.0);
}

#[test]
fn affix_head_scoring_separates_same_root_inflections_and_marginalizes() {
    use super::morphlm_score::MorphLmScoringConfig;

    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        n_excl_logits: 6,
        n_rep: 4,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 257, Precision::F32);
    // Strongly favor excl affix 2 and rep affix 1; strongly disfavor excl affix 5 and rep affix 3.
    model.head.excl_b[2] += 8.0;
    model.head.excl_b[5] -= 8.0;
    model.head.rep_b[1] += 8.0;
    model.head.rep_b[3] -= 8.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("runtime"));
    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];

    // Same (pos_id=1, root_id=4) with different affixes.
    let good_aff = [analysis(&[2, 4, 1], 1, 1)]; // excl=2, rep=1
    let bad_aff = [analysis(&[5, 4, 3], 1, 1)]; // excl=5, rep=3
    let multi_aff = [analysis(&[2, 4, 1], 1, 1), analysis(&[5, 4, 3], 1, 1)];
    let dup_aff = [analysis(&[2, 4, 1], 1, 1), analysis(&[1, 4, 2], 1, 1)];

    // At affix_weight = 0.0 (S0), all share the exact same (pos_id, root_id) score.
    let s0 = rt.score_readings_batch_nll_ctx(&tokens, 1, &[&good_aff, &bad_aff, &multi_aff]);
    assert_eq!(s0[0], s0[1]);
    assert_eq!(s0[0], s0[2]);

    // At affix_weight = 1.0, good inflection decisively beats bad inflection, and exact affix-set dup doesn't inflate.
    let aff_cfg = MorphLmScoringConfig {
        affix_weight: 1.0,
        ..Default::default()
    };
    let (sa, g) = rt.score_readings_batch_scored_ctx(
        &tokens,
        1,
        &[&good_aff, &bad_aff, &multi_aff, &dup_aff],
        aff_cfg,
        None,
    );
    let n_good = sa[0].expect("good affix");
    let n_bad = sa[1].expect("bad affix");
    let n_multi = sa[2].expect("multi affix");
    let n_dup = sa[3].expect("dup affix");
    assert_eq!(g, 1.0);
    assert!(
        n_good < n_bad,
        "favored affix reading ({n_good}) must beat disfavored ({n_bad})"
    );
    assert_eq!(
        n_good, n_dup,
        "reordered identical affix set must deduplicate without ln(2) bonus"
    );
    assert!(
        (n_multi - n_good).abs() < 1e-3,
        "skewed [good, bad] marginal ({n_multi}) should match ~good ({n_good})"
    );
}

#[test]
fn entropy_gate_and_temperature_behave_monotonically_without_nans() {
    use super::morphlm_score::{
        entropy_gate, logit_log_z_temp, logit_nll_from_log_z_temp, normalized_entropy,
        normalized_root_entropy, MorphLmScoringConfig,
    };

    // Uniform logits -> normalized entropy = 1.0; peaked logits -> ~0.0.
    let flat = [0.0f32; 8];
    let h_flat = normalized_entropy(&flat, 1.0);
    assert!((h_flat - 1.0).abs() < 1e-9, "flat H={h_flat}");
    assert!((entropy_gate(h_flat, Some(h_flat), 0.75) - 0.25).abs() < 1e-9);
    assert_eq!(entropy_gate(h_flat, Some(h_flat), 0.0), 1.0);

    let peaked = [20.0f32, -20.0, -20.0, -20.0, -20.0, -20.0, -20.0, -20.0];
    let h_peaked = normalized_entropy(&peaked, 1.0);
    assert!(h_peaked < 1e-6, "peaked H={h_peaked}");
    assert!(entropy_gate(h_peaked, Some(h_peaked), 0.75) > 0.999);

    // Edge cases: V <= 1 and V <= 4 yield 0.0 with zero NaNs.
    assert_eq!(normalized_entropy(&[1.0], 1.0), 0.0);
    assert_eq!(normalized_entropy(&[], 1.0), 0.0);
    assert_eq!(
        normalized_root_entropy(&[1.0, 2.0, 3.0, 4.0, 5.0], 1.0),
        0.0
    );
    assert!(!normalized_root_entropy(&[0.0; 6], 1.0).is_nan());

    // Higher temperature softens NLL gaps monotonically.
    let logits = [6.0f32, 0.0, -2.0, -4.0];
    let gap_at = |t: f64| {
        let lz = logit_log_z_temp(&logits, t).unwrap();
        let n0 = logit_nll_from_log_z_temp(&logits, lz, 0, t).unwrap();
        let n1 = logit_nll_from_log_z_temp(&logits, lz, 1, t).unwrap();
        n1 - n0
    };
    let g_sharp = gap_at(0.5);
    let g_unit = gap_at(1.0);
    let g_soft = gap_at(2.0);
    assert!(g_sharp > g_unit && g_unit > g_soft && g_soft > 0.0);

    // End-to-end: flat model gets shrunk LM penalty vs peaked model when entropy_gate_strength > 0.
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut flat_model = MorphLm::synthetic(cfg.clone(), 263, Precision::F32);
    // Zero out weights/biases so pos and root distributions are near-uniform.
    flat_model.head.pos_b.fill(0.0);
    flat_model.head.root_b.fill(0.0);
    let mut peak_model = MorphLm::synthetic(cfg, 263, Precision::F32);
    peak_model.head.pos_b[1] = 15.0;
    peak_model.head.root_b[4] = 15.0;

    let rt_flat = MorphLmRuntime::from_model(Arc::new(flat_model)).expect("flat rt");
    let rt_peak = MorphLmRuntime::from_model(Arc::new(peak_model)).expect("peak rt");
    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];
    let r = [analysis(&[4], 0, 1)];
    let ent_cfg = MorphLmScoringConfig {
        entropy_gate_strength: 0.9,
        ..Default::default()
    };
    let (_, g_flat) = rt_flat
        .score_readings_ctx_scored(&tokens, 1, &r, ent_cfg)
        .expect("flat");
    let (_, g_peak) = rt_peak
        .score_readings_ctx_scored(&tokens, 1, &r, ent_cfg)
        .expect("peak");
    assert!(
        g_flat < g_peak,
        "flat logits must gate down LM weight more than peaked logits: flat={g_flat} peak={g_peak}"
    );
}

#[test]
fn bayes_context_lift_cancels_frequency_double_counting_and_favors_contextual_rare_root() {
    use super::morphlm_score::apply_bayes_lift;

    // When raw LM NLL equals background prior NLL at alpha=1.0, both cancel identically to 0.0.
    let common_lifted = apply_bayes_lift(2.0, Some(2.0), 1.0, 5.0);
    let rare_lifted = apply_bayes_lift(8.0, Some(8.0), 1.0, 5.0);
    assert_eq!(common_lifted, 0.0);
    assert_eq!(rare_lifted, 0.0);

    // When context favors a rarer root over a common root, Bayes lift flips the winner.
    let ctx_common = apply_bayes_lift(6.0, Some(2.0), 1.0, 5.0); // +4.0
    let ctx_rare = apply_bayes_lift(4.0, Some(8.0), 1.0, 5.0); // -4.0
    assert!(ctx_rare < ctx_common);

    // Missing background prior uses finite cohort fallback (no free-ride at 0).
    let missing_bg = apply_bayes_lift(4.0, None, 1.0, 5.0);
    assert_eq!(missing_bg, -1.0);
    assert_eq!(apply_bayes_lift(4.0, Some(8.0), 0.0, 5.0), 4.0);

    // End-to-end through `rerank_morphlm_suggestions_with_config` with real TRNG counts.
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    // Count bare "kib" many times and inflected "zodes" once so "kib" has lower TRNG word-shape NLL than "zodes".
    let stats = crate::morpheme_stats::count_texts(
        &session,
        [b"kib kib kib kib kib kib kib kib kib kib zodes".as_slice()],
        1,
    )
    .expect("count texts");
    let training = crate::morpheme_stats::Training::load(&session, &stats).expect("training");
    let signals = SignalStore::empty().with_training(Some(&training));
    let scorer = WeightedLinearScorer::default_scorer();

    let v_kib = session.check_word_bounded_of(0, "kib", &bounds);
    let v_zod = session.check_word_bounded_of(0, "zodes", &bounds);
    assert_eq!(v_kib.status, crate::verdict::Status::Accepted);
    assert_eq!(v_zod.status, crate::verdict::Status::Accepted);
    let bg_kib = scorer
        .word_shape_nll(&v_kib.structured, &signals)
        .expect("kib shape nll");
    let bg_zod = scorer
        .word_shape_nll(&v_zod.structured, &signals)
        .expect("zodes shape nll");
    assert!(
        bg_kib < bg_zod,
        "frequent bare kib ({bg_kib}) must have lower TRNG shape NLL than rare inflected zodes ({bg_zod})"
    );

    let cfg = ModelConfig {
        max_seq_len: 8,
        n_roots: grammar.morphemes.len().max(16),
        n_pos: 12,
        n_root_pos: 12,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 269, Precision::F32);
    model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let kib_root =
        v_kib.structured[0].morpheme_ids[v_kib.structured[0].root_morpheme_index as usize] as usize;
    let zod_root =
        v_zod.structured[0].morpheme_ids[v_zod.structured[0].root_morpheme_index as usize] as usize;
    // Give kib a small raw LM edge (< bg_zod - bg_kib) so without lift kib wins; with Bayes lift zodes wins!
    let half_gap = 0.5 * (bg_zod - bg_kib);
    let base_rt = MorphLmRuntime::from_model(Arc::new(model.clone()))
        .expect("base rt")
        .with_lexicon(&grammar);
    let raw_kib = base_rt.score_readings_nll(&v_kib.structured).unwrap();
    let raw_zod = base_rt.score_readings_nll(&v_zod.structured).unwrap();
    let target_shift = (raw_kib - raw_zod) + half_gap;
    if kib_root != zod_root {
        model.head.root_b[kib_root] += target_shift as f32;
    }
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("rt")
            .with_lexicon(&grammar),
    );
    let make_sugg = |w: &str, idx: u32| Suggestion {
        word: w.to_string(),
        kind: SuggestionKind::Edit,
        edits: 1,
        changes: Vec::new(),
        source: None,
        cost_units: 1_000,
        base_cost_units: 1_000,
        penalty_units: 0,
        search_index: idx,
        from_grammar: true,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: true,
    };
    let readings: Vec<&[WordAnalysis]> =
        vec![v_kib.structured.as_slice(), v_zod.structured.as_slice()];

    let mut no_lift = vec![make_sugg("kib", 0), make_sugg("zodes", 1)];
    assert!(rerank_morphlm_suggestions_with_config(
        &mut no_lift,
        &readings,
        &scorer,
        &rt,
        30.0,
        super::morphlm_score::MorphLmScoringConfig::default(),
        &signals,
        &bounds,
    ));
    let mut with_lift = vec![make_sugg("kib", 0), make_sugg("zodes", 1)];
    assert!(rerank_morphlm_suggestions_with_config(
        &mut with_lift,
        &readings,
        &scorer,
        &rt,
        30.0,
        super::morphlm_score::MorphLmScoringConfig {
            bayes_lift_alpha: 1.0,
            ..Default::default()
        },
        &signals,
        &bounds,
    ));
    assert_eq!(no_lift[0].word, "kib", "without lift, kib should lead");
    assert_eq!(
        with_lift[0].word, "zodes",
        "Bayes lift must boost rare-shape zodes when LM gap < bg gap"
    );
}

#[test]
fn oov_added_root_pays_affix_bce_and_legacy_mlv1_skips_affixes() {
    use super::morphlm_score::{affix_nll_from_logits, MorphLmScoringConfig};
    use crate::ranking::MorphLmVocab;

    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        n_excl_logits: 6,
        n_rep: 4,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg.clone(), 271, Precision::F32);
    model.head.excl_b.fill(3.0);
    model.head.rep_b.fill(3.0);
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model.clone())).expect("rt"));
    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];

    let aff_cfg = MorphLmScoringConfig {
        affix_weight: 1.0,
        ..Default::default()
    };
    let no_aff_cfg = MorphLmScoringConfig::default();
    let added_bare = [analysis(&[u32::MAX], 0, 1)];
    let added_with_aff = [analysis(&[2, u32::MAX, 1], 1, 1)];
    let (s_with_aff, _) = rt.score_readings_batch_scored_ctx(
        &tokens,
        1,
        &[&added_bare, &added_with_aff],
        aff_cfg,
        None,
    );
    let (s_no_aff, _) = rt.score_readings_batch_scored_ctx(
        &tokens,
        1,
        &[&added_bare, &added_with_aff],
        no_aff_cfg,
        None,
    );
    assert!(
        s_with_aff[0].unwrap() > s_no_aff[0].unwrap(),
        "OOV/added root must NOT get 0.0 affix free-ride: with={:?} without={:?}",
        s_with_aff[0],
        s_no_aff[0]
    );
    assert!(
        s_with_aff[1].unwrap() < s_with_aff[0].unwrap(),
        "OOV root carrying predicted affixes should beat bare OOV root"
    );

    // Non-finite affix logits or overflow at tiny T fail closed (None), never 0.0.
    assert_eq!(
        affix_nll_from_logits(&[f32::NAN, 0.0], &[], &[0.0], &[], 1.0),
        None
    );
    assert_eq!(
        affix_nll_from_logits(&[0.0], &[], &[f32::INFINITY], &[], 1.0),
        None
    );
    assert_eq!(
        affix_nll_from_logits(&[10.0], &[], &[0.0], &[], 1e-320),
        None
    );

    // Legacy MLV1 without excl_to_id/rep_to_id reports supports_affix_scoring() == false.
    let (grammar, source, _) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let legacy_vocab = MorphLmVocab::from_json_bytes(br#"{"version": 1}"#).expect("legacy mlv1");
    let mut legacy_model = MorphLm::synthetic(cfg, 277, Precision::F32);
    legacy_model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    legacy_model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let legacy_rt = MorphLmRuntime::from_model(Arc::new(legacy_model))
        .expect("rt")
        .with_lexicon(&grammar)
        .with_vocab(&grammar, &legacy_vocab);
    assert!(!legacy_rt.supports_affix_scoring());
    assert!(rt.supports_affix_scoring());
}

#[test]
fn entropy_stability_pos_weighting_temperature_and_single_candidate_lift() {
    use super::morphlm_score::{
        inv_temperature, logit_log_z_temp, logit_nll_from_log_z_temp, normalized_entropy,
        normalized_root_entropy, weighted_conditional_entropy, MorphLmScoringConfig,
    };
    use crate::ranking::{CandidateOrigin, CandidateScorer, MorphLmScorer, SuggestFeatures};

    // Shift-invariant entropy does not cancel at extreme logit/T ratios.
    let h_extreme = normalized_entropy(&[1.0, 1.0], 1e-16);
    assert!(
        (h_extreme - 1.0).abs() < 1e-9,
        "uniform [1.0, 1.0] at T=1e-16 must stay ~1.0, got {h_extreme}"
    );
    // Non-finite logits (including root_logits[0..4]) fail closed to 1.0 uncertainty.
    assert_eq!(normalized_entropy(&[f32::NAN, 0.0], 1.0), 1.0);
    assert_eq!(
        normalized_root_entropy(&[f32::NAN, 0.0, 0.0, 0.0, 1.0, 1.0], 1.0),
        1.0
    );
    // Subnormal T overflowing 1/T is rejected, and * inv_t keeps argmax NLL exact.
    assert_eq!(inv_temperature(1e-320), None);
    let lz = logit_log_z_temp(&[0.7, 0.0], 7e-10).expect("log_z");
    assert_eq!(
        logit_nll_from_log_z_temp(&[0.7, 0.0], lz, 0, 7e-10),
        Some(0.0)
    );

    // P(pos|ctx)-weighted conditional entropy resists unlikely high-entropy POS tags.
    let pos_logits = [10.0f32, 0.0];
    let w_h = weighted_conditional_entropy(&pos_logits, &[(0, 0.02), (1, 1.0)], 1.0)
        .expect("weighted entropy");
    assert!(
        w_h < 0.03,
        "dominant POS (P~0.99995, H=0.02) must dominate rare POS (H=1.0), got {w_h}"
    );

    // Single-candidate MorphLmScorer with bayes_lift_alpha preserves negative lift ordering and rescore parity.
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let stats = crate::morpheme_stats::count_texts(
        &session,
        [b"kib kib kib kib kib kib kib kib kib kib zodes".as_slice()],
        1,
    )
    .expect("count texts");
    let training = crate::morpheme_stats::Training::load(&session, &stats).expect("training");
    let signals = SignalStore::empty()
        .with_training(Some(&training))
        .with_max_cost_units(Some(1_500));
    let v_kib = session.check_word_bounded_of(0, "kib", &bounds);
    let v_zod = session.check_word_bounded_of(0, "zodes", &bounds);

    let cfg = ModelConfig {
        max_seq_len: 8,
        n_roots: grammar.morphemes.len().max(16),
        n_pos: 12,
        n_root_pos: 12,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 281, Precision::F32);
    model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("rt")
            .with_lexicon(&grammar),
    );
    let scoring = MorphLmScoringConfig {
        bayes_lift_alpha: 1.0,
        entropy_gate_strength: 0.5,
        ..Default::default()
    };
    let lm_scorer = MorphLmScorer::new(WeightedLinearScorer::default_scorer(), rt)
        .with_lm_units_per_nat(30.0)
        .with_scoring_config(scoring);
    let f_kib = SuggestFeatures {
        word: "kib",
        kind: SuggestionKind::Edit,
        edits: 1,
        raw_edit_cost_units: 1_000,
        script_swapped: false,
        origin: CandidateOrigin::Grammar,
        readings: &v_kib.structured,
    };
    let f_zod = SuggestFeatures {
        word: "zodes",
        ..f_kib
    };
    let f_zod = SuggestFeatures {
        readings: &v_zod.structured,
        ..f_zod
    };
    let s_kib = lm_scorer.score_suggest(&f_kib, &signals);
    let s_zod = lm_scorer.score_suggest(&f_zod, &signals);
    assert!(s_kib.cost_units != s_zod.cost_units);
    assert!(lm_scorer.max_frequency_swing(&signals).is_finite());
    let res_kib = lm_scorer.rescore_suggest_with_penalty(&f_kib, s_kib.penalty_units, &signals);
    let res_zod = lm_scorer.rescore_suggest_with_penalty(&f_zod, s_zod.penalty_units, &signals);
    assert_eq!(
        (
            res_kib.cost_units,
            res_kib.base_cost_units,
            res_kib.penalty_units
        ),
        (s_kib.cost_units, s_kib.base_cost_units, s_kib.penalty_units)
    );
    assert_eq!(
        (
            res_zod.cost_units,
            res_zod.base_cost_units,
            res_zod.penalty_units
        ),
        (s_zod.cost_units, s_zod.base_cost_units, s_zod.penalty_units)
    );
}

#[test]
fn vouched_only_candidate_imputes_cohort_median_in_morphlm_rerank() {
    use super::morphlm_score::MorphLmScoringConfig;

    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 283, Precision::F32);
    model.head.root_b[4] += 6.0;
    model.head.root_b[5] -= 6.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("rt"));
    let scorer = WeightedLinearScorer::default_scorer();
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let signals = SignalStore::empty();

    let r_best = [analysis(&[4], 0, 1)];
    let r_worst = [analysis(&[5], 0, 1)];
    let empty_r: [WordAnalysis; 0] = [];
    let make_sugg = |w: &str, idx: u32, from_grammar: bool| Suggestion {
        word: w.to_string(),
        kind: SuggestionKind::Edit,
        edits: 1,
        changes: Vec::new(),
        source: (!from_grammar).then_some(crate::Source::Wordlist),
        cost_units: 1_000_000,
        base_cost_units: 1_000_000,
        penalty_units: 0,
        search_index: idx,
        from_grammar,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: from_grammar,
    };
    let mut suggs = vec![
        make_sugg("vouched_decoy", 0, false),
        make_sugg("worst", 1, true),
        make_sugg("best", 2, true),
    ];
    let readings: Vec<&[WordAnalysis]> = vec![&empty_r, &r_worst, &r_best];
    assert!(rerank_morphlm_suggestions_with_config(
        &mut suggs,
        &readings,
        &scorer,
        &rt,
        30.0,
        MorphLmScoringConfig::default(),
        &signals,
        &bounds,
    ));
    let order: Vec<&str> = suggs.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(order, vec!["best", "vouched_decoy", "worst"]);
    assert_eq!(suggs[0].penalty_units, 0);
    assert!(
        suggs[1].penalty_units > 0 && suggs[1].penalty_units < suggs[2].penalty_units,
        "vouched-only decoy must impute cohort median instead of free-riding at 0: {suggs:?}"
    );

    // All-vouched cohort returns false without mutating or sorting.
    let mut all_vouched = vec![make_sugg("v2", 0, false), make_sugg("v1", 1, false)];
    let before = all_vouched.clone();
    assert!(!rerank_morphlm_suggestions_with_config(
        &mut all_vouched,
        &[&empty_r, &empty_r],
        &scorer,
        &rt,
        30.0,
        MorphLmScoringConfig::default(),
        &signals,
        &bounds,
    ));
    assert_eq!(all_vouched, before);

    // Word splits (from_grammar=false, source=None) are excluded from LM median imputation.
    let split_sugg = Suggestion {
        word: "a b".to_string(),
        source: None,
        from_grammar: false,
        has_verdict: false,
        ..make_sugg("a b", 0, false)
    };
    let mut mixed = vec![
        split_sugg,
        make_sugg("vouched_decoy", 1, false),
        make_sugg("best", 2, true),
        make_sugg("worst", 3, true),
    ];
    assert!(rerank_morphlm_suggestions_with_config(
        &mut mixed,
        &[&empty_r, &empty_r, &r_best, &r_worst],
        &scorer,
        &rt,
        30.0,
        MorphLmScoringConfig::default(),
        &signals,
        &bounds,
    ));
    let split_after = mixed.iter().find(|s| s.word == "a b").unwrap();
    let vouched_after = mixed.iter().find(|s| s.word == "vouched_decoy").unwrap();
    assert_eq!(split_after.penalty_units, 0, "word split stays excluded");
    assert!(vouched_after.penalty_units > 0, "vouched gets median");

    // Adding lm_penalty > 0 to a vouched candidate must keep doc-only clamping and 0-edit dominance.
    let attested = crate::ranking::SurfaceWordCounts::from_entries([("vouched_decoy", 5_000u32)]);
    let doc = crate::ranking::SurfaceWordCounts::from_entries([("vouched_decoy", 100u32)]);
    let rich_signals = SignalStore::empty()
        .with_attested_word_counts(Some(&attested))
        .with_doc_word_counts(Some(&doc));
    for scale in ["1.0", "0.0"] {
        let toml = include_str!("../../weights/default.toml")
            .replace(
                "vouched_cost_scale = 1.0",
                &format!("vouched_cost_scale = {scale}"),
            )
            .replace("doc_word_weight = 0.032", "doc_word_weight = 100.0");
        let s = WeightedLinearScorer::new(Arc::new(
            crate::suggest_weights::SuggestWeights::from_text(&toml).unwrap(),
        ));
        let max_b = s.max_surface_word_bonus(&rich_signals);
        let base_score = s.score_suggest(
            &crate::ranking::SuggestFeatures {
                word: "vouched_decoy",
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: 0,
                script_swapped: false,
                origin: crate::ranking::CandidateOrigin::Vouched(crate::Source::Wordlist),
                readings: &[],
            },
            &rich_signals,
        );
        let mut cohort = vec![
            Suggestion {
                word: "vouched_decoy".to_string(),
                cost_units: base_score.cost_units,
                base_cost_units: base_score.base_cost_units,
                ..make_sugg("vouched_decoy", 0, false)
            },
            make_sugg("best", 1, true),
            make_sugg("worst", 2, true),
        ];
        assert!(rerank_morphlm_suggestions_with_config(
            &mut cohort,
            &[&empty_r, &r_best, &r_worst],
            &s,
            &rt,
            30.0,
            MorphLmScoringConfig::default(),
            &rich_signals,
            &bounds,
        ));
        let after = cohort.iter().find(|x| x.word == "vouched_decoy").unwrap();
        assert!(
            after.penalty_units > 0,
            "scale={scale}: expected median LM penalty"
        );
        assert!(
            after.cost_units >= base_score.cost_units,
            "scale={scale}: lm_penalty lowered vouched cost ({} < {})",
            after.cost_units,
            base_score.cost_units
        );
        assert!(
            after.cost_units >= max_b,
            "scale={scale}: vouched edit-1 broke 0-edit dominance ({} < {max_b})",
            after.cost_units
        );
    }
}

#[test]
fn doc_recency_preserves_vouched_clamping_and_monotonicity_under_morphlm_rerank() {
    use super::morphlm_score::MorphLmScoringConfig;
    use crate::morpheme_stats::live::DocumentStatsLimits;
    use crate::morpheme_stats::Documents;
    use crate::ranking::SurfaceWordCounts;

    let (_, _, session) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 283, Precision::F32);
    model.head.root_b[4] += 6.0;
    model.head.root_b[5] -= 6.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("rt"));

    let mut docs = Documents::new(DocumentStatsLimits::default());
    docs.replace_text("d1", &session, "vouched_decoy").unwrap();
    let attested = SurfaceWordCounts::from_entries([("vouched_decoy", 1u32), ("other", 9_999u32)]);
    let doc_wc = SurfaceWordCounts::from_entries([("vouched_decoy", 50u32)]);
    let rich_signals = SignalStore::empty()
        .with_attested_word_counts(Some(&attested))
        .with_doc_word_counts(Some(&doc_wc))
        .with_documents(Some(&docs))
        .with_document_id(Some("d1"));

    let r_best = [analysis(&[4], 0, 1)];
    let r_worst = [analysis(&[5], 0, 1)];
    let empty_r: [WordAnalysis; 0] = [];
    let make_sugg = |w: &str, idx: u32, from_grammar: bool| Suggestion {
        word: w.to_string(),
        kind: SuggestionKind::Edit,
        edits: 1,
        changes: Vec::new(),
        source: (!from_grammar).then_some(crate::Source::Wordlist),
        cost_units: 1_000_000,
        base_cost_units: 1_000_000,
        penalty_units: 0,
        search_index: idx,
        from_grammar,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: from_grammar,
    };

    for scale in ["1.0", "0.0"] {
        let toml = include_str!("../../weights/default.toml")
            .replace(
                "vouched_cost_scale = 1.0",
                &format!("vouched_cost_scale = {scale}"),
            )
            .replace("doc_word_weight = 0.032", "doc_word_weight = 100.0")
            .replace("doc_recency_weight = 0.0", "doc_recency_weight = 100.0");
        let s = WeightedLinearScorer::new(Arc::new(
            crate::suggest_weights::SuggestWeights::from_text(&toml).unwrap(),
        ));
        let max_b = s.max_surface_word_bonus(&rich_signals);
        let base_score = s.score_suggest(
            &crate::ranking::SuggestFeatures {
                word: "vouched_decoy",
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: 0,
                script_swapped: false,
                origin: crate::ranking::CandidateOrigin::Vouched(crate::Source::Wordlist),
                readings: &[],
            },
            &rich_signals,
        );
        let mut cohort = vec![
            Suggestion {
                word: "vouched_decoy".to_string(),
                cost_units: base_score.cost_units,
                base_cost_units: base_score.base_cost_units,
                ..make_sugg("vouched_decoy", 0, false)
            },
            make_sugg("best", 1, true),
            make_sugg("worst", 2, true),
        ];
        assert!(rerank_morphlm_suggestions_with_config(
            &mut cohort,
            &[&empty_r, &r_best, &r_worst],
            &s,
            &rt,
            30.0,
            MorphLmScoringConfig::default(),
            &rich_signals,
            &bounds,
        ));
        let after = cohort.iter().find(|x| x.word == "vouched_decoy").unwrap();
        assert!(
            after.penalty_units > 0,
            "scale={scale}: expected median LM penalty"
        );
        assert!(after.cost_units >= base_score.cost_units, "scale={scale}");
        assert!(after.cost_units >= max_b, "scale={scale}");
    }
}
