//! Tests for `MLM1` loading, hash checks, `MorphLmScorer`, and additive `stems` metadata (ADR 0038).

use std::sync::Arc;

use pg_morphlm::{ModelConfig, MorphLm, Precision};
use pg_pack::{
    fingerprint_v2_hex, replace_morphlm_section_v2, write_pack_v2, PackLimits, PackManifest,
    PackV2Sections, RequiredRuntimeFeatures, MANIFEST_SCHEMA_VERSION,
};
use pg_parse::{EngineConfig, WordAnalysis};
use serde_json::{json, Value};

use crate::bounds::Bounds;
use crate::envelope::Request;
use crate::ops::stems::{LikelyProperNoun, StemChoice, StemParse, SuggestedGloss};
use crate::ops::suggest::{
    run_grammar_with_scorer, SuggestRequest, SuggestWeightsUsed, Suggestion, SuggestionKind,
};
use crate::pack_payload::{
    build_pack_metadata, encode_pack_metadata, encode_runtime_payload, PACK_METADATA_VERSION,
    RUNTIME_PAYLOAD_FORMAT_VERSION,
};
use crate::ranking::{
    morphlm_grammar_hash, morphlm_vocab_hash, rerank_morphlm_suggestions, CachedSuggestFeatures,
    CandidateOrigin, CandidateScorer, ContextSignals, MorphLmRuntime, MorphLmScorer, MorphLmStatus,
    MorphLmToken, PredictFeatures, SignalStore, StemScorer, SuggestFeatures, SuggestScore,
    SuggestSearchPolicy, WeightedLinearScorer,
};
use crate::session::{GrammarSource, LoadReport, Session};
use crate::{CallCtx, CancelToken};

pub(super) fn tiny_config() -> ModelConfig {
    ModelConfig {
        d_model: 32,
        n_layers: 1,
        n_heads: 2,
        d_ff: 64,
        max_seq_len: 16,
        n_roots: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_morph: 0,
        n_slot: 0,
        n_ord: 0,
        n_excl_logits: 2,
        n_rep: 2,
        qk_norm: true,
        attn_gate: false,
        diff_attn: false,
        tie_root_out: true,
        rope_base: 10000.0,
        norm_eps: 1e-6,
    }
}

fn synthetic_mlm_bytes(grammar_hash: [u8; 32], vocab_hash: [u8; 32]) -> Vec<u8> {
    let mut model = MorphLm::synthetic(tiny_config(), 7, Precision::I8);
    model.grammar_hash = grammar_hash;
    model.vocab_hash = vocab_hash;
    model.to_bytes(true).expect("serialize PGMLM1")
}

pub(super) fn load_fixture_session(
    xml_path: &str,
) -> (Arc<pg_grammar::model::Grammar>, GrammarSource, Session) {
    let xml = std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(xml_path),
    )
    .expect("read fixture xml");
    let grammar = Arc::new(pg_grammar::load(&xml).expect("load fixture grammar"));
    let semantic_hash = "ab".repeat(32);
    let source = GrammarSource {
        semantic_hash,
        writing_system_digest: None,
    };
    let session = Session::open(
        Arc::clone(&grammar),
        source.clone(),
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    (grammar, source, session)
}

fn build_pack_bytes(grammar: &pg_grammar::model::Grammar, source: &GrammarSource) -> Vec<u8> {
    let engine_build = crate::ENGINE_BUILD;
    let grammar_id_parts = crate::GrammarIdParts::new(
        source,
        &crate::Engine {
            version: env!("CARGO_PKG_VERSION").to_string(),
            build: engine_build.to_string(),
        },
    );
    let grammar_id = grammar_id_parts.id();
    let encoded_runtime = encode_runtime_payload(grammar).expect("encode runtime");
    let trace_meta = crate::rich_trace::TraceMetadata {
        source_kind: "hc-xml".to_string(),
        grammar_hash_semantics: Some("hc-xml".to_string()),
        ..Default::default()
    };
    let meta = build_pack_metadata(
        grammar_id.clone(),
        source,
        &trace_meta,
        encoded_runtime.catalog,
    );
    assert_eq!(meta.metadata_version, PACK_METADATA_VERSION);
    let meta_bytes = encode_pack_metadata(&meta).expect("encode meta");
    let manifest = PackManifest {
        manifest_schema_version: MANIFEST_SCHEMA_VERSION,
        grammar_id,
        package_fingerprint: fingerprint_v2_hex(
            &encoded_runtime.bytes,
            b"",
            Some(&meta_bytes),
            None,
            None,
        ),
        required_runtime_features: RequiredRuntimeFeatures {
            payload_format_version: RUNTIME_PAYLOAD_FORMAT_VERSION,
            runtime_operations: vec![],
            foma_feature_level: 1,
            hc_port_semver: (0, 47, 0),
            extensions: vec![],
        },
        fst_health: pg_health::health::HealthReport::new(vec![]),
        backend_assessments: vec![],
        license: None,
        created_by: "test".to_string(),
        created_at: String::new(),
        text_policy: None,
        signature: None,
    };
    write_pack_v2(
        &manifest,
        &PackV2Sections {
            runtime_payload: &encoded_runtime.bytes,
            runtime_flags: 0,
            foma_payload: b"",
            meta_payload: Some(&meta_bytes),
            meta_flags: 0,
            screen_payload: None,
            screen_flags: 0,
            tier0_payload: None,
            training_payload: None,
            morphlm_payload: None,
            morphlm_vocab_payload: None,
            speller_weights_payload: None,
        },
    )
    .expect("write pack v2")
}

/// Deterministic mock scorer that reverses candidate ranking by word length / lexicographic order.
struct ReverseWordScorer {
    inner: WeightedLinearScorer,
}

impl CandidateScorer for ReverseWordScorer {
    fn weights_used(&self) -> SuggestWeightsUsed {
        SuggestWeightsUsed {
            language: "mock-reverse".to_string(),
            sha: "0".repeat(64),
        }
    }

    fn uses_word_shape_signals(&self) -> bool {
        false
    }

    fn suggest_policy(&self, _signals: &SignalStore<'_>) -> SuggestSearchPolicy {
        SuggestSearchPolicy {
            stages_strictly_ordered: false,
            has_dynamic_signals: true,
            stage_floors: [0, 0, 0],
        }
    }

    fn score_suggest(
        &self,
        features: &SuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base = self.inner.score_suggest(features, signals);
        let penalty = features
            .word
            .bytes()
            .last()
            .map_or(0, |b| u64::from(u8::MAX - b) * 10_000);
        SuggestScore {
            cost_units: base.base_cost_units.saturating_add(penalty),
            base_cost_units: base.base_cost_units,
            penalty_units: penalty,
            log_prob: None,
        }
    }

    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        self.inner
            .rescore_suggest_with_penalty(features, penalty_units, signals)
    }

    fn rerank_cached_suggest(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let penalty = cached
            .word
            .bytes()
            .last()
            .map_or(0, |b| u64::from(u8::MAX - b) * 10_000);
        SuggestScore {
            cost_units: cached.base_cost_units.saturating_add(penalty),
            base_cost_units: cached.base_cost_units,
            penalty_units: penalty,
            log_prob: None,
        }
        .tap_unused(signals)
    }

    fn prepare_stems<'a>(&'a self, signals: &'a SignalStore<'a>) -> Box<dyn StemScorer + 'a> {
        self.inner.prepare_stems(signals)
    }
}

trait TapUnused: Sized {
    fn tap_unused(self, _signals: &SignalStore<'_>) -> Self {
        self
    }
}
impl TapUnused for SuggestScore {}

#[test]
fn pgpack_mlm1_loads_verifies_hashes_and_degrades_cleanly() {
    let (grammar, source, _) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let base_pack = build_pack_bytes(&grammar, &source);
    let limits = PackLimits::untrusted_native();
    let expected_grammar = morphlm_grammar_hash(&source.semantic_hash);
    let expected_vocab = morphlm_vocab_hash(&grammar).expect("vocab hash");

    // Case A: absent MLM1 -> no-op, no report, no model.
    let read_absent = pg_pack::read_pack_with_limits(&base_pack, limits).expect("read absent");
    let session_absent =
        Session::open_pack(&read_absent, &limits, EngineConfig::cli()).expect("open absent");
    assert!(session_absent.morphlm_of(0).is_none());
    assert!(session_absent.morphlm_report_of(0).is_none());

    // Case B: valid matching MLM1 -> Loaded and runtime attached.
    let good_mlm = synthetic_mlm_bytes(expected_grammar, expected_vocab);
    let pack_good =
        replace_morphlm_section_v2(&base_pack, Some(&good_mlm), limits).expect("attach good MLM1");
    let read_good = pg_pack::read_pack_with_limits(&pack_good, limits).expect("read good");
    assert_eq!(
        read_good.manifest.package_fingerprint, read_absent.manifest.package_fingerprint,
        "attaching unsigned MLM1 must not alter package_fingerprint"
    );
    let session_good =
        Session::open_pack(&read_good, &limits, EngineConfig::cli()).expect("open good");
    assert!(session_good.morphlm_of(0).is_some());
    assert_eq!(
        session_good.morphlm_report_of(0).map(|r| r.status),
        Some(MorphLmStatus::Loaded)
    );

    // Baseline suggest & stems outputs must be identical with default lm_units_per_nat = 0.0.
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let suggest_req = r#"{"id":"s1","op":"suggest","word":"vxm","maxEdits":1}"#;
    let base_suggest =
        serde_json::to_value(crate::handle_line(&session_absent, suggest_req, &ctx)).unwrap();
    let good_suggest =
        serde_json::to_value(crate::handle_line(&session_good, suggest_req, &ctx)).unwrap();
    assert_eq!(base_suggest, good_suggest);

    let stems_req = r#"{"id":"st1","op":"stems","words":["zaz"]}"#;
    let base_stems =
        serde_json::to_value(crate::handle_line(&session_absent, stems_req, &ctx)).unwrap();
    let good_stems =
        serde_json::to_value(crate::handle_line(&session_good, stems_req, &ctx)).unwrap();
    assert_eq!(base_stems, good_stems);

    // Case C: grammar_hash mismatch -> pack still opens, degrades cleanly to None.
    let bad_grammar_mlm = synthetic_mlm_bytes([0xEE; 32], expected_vocab);
    let pack_bad_g = replace_morphlm_section_v2(&base_pack, Some(&bad_grammar_mlm), limits)
        .expect("attach bad grammar hash");
    let read_bad_g = pg_pack::read_pack_with_limits(&pack_bad_g, limits).expect("read bad g");
    let session_bad_g =
        Session::open_pack(&read_bad_g, &limits, EngineConfig::cli()).expect("open bad g");
    assert!(session_bad_g.morphlm_of(0).is_none());
    let report_g = session_bad_g.morphlm_report_of(0).expect("report bad g");
    assert_eq!(report_g.status, MorphLmStatus::Mismatch);
    assert_eq!(report_g.reason.as_deref(), Some("grammar_hash"));

    // Case D: vocab_hash mismatch -> pack still opens, degrades cleanly to None.
    let bad_vocab_mlm = synthetic_mlm_bytes(expected_grammar, [0xDD; 32]);
    let pack_bad_v = replace_morphlm_section_v2(&base_pack, Some(&bad_vocab_mlm), limits)
        .expect("attach bad vocab hash");
    let read_bad_v = pg_pack::read_pack_with_limits(&pack_bad_v, limits).expect("read bad v");
    let session_bad_v =
        Session::open_pack(&read_bad_v, &limits, EngineConfig::cli()).expect("open bad v");
    assert!(session_bad_v.morphlm_of(0).is_none());
    let report_v = session_bad_v.morphlm_report_of(0).expect("report bad v");
    assert_eq!(report_v.status, MorphLmStatus::Mismatch);
    assert_eq!(report_v.reason.as_deref(), Some("vocab_hash"));

    // Case E: corrupt bytes -> pack still opens, degrades cleanly to Ignored.
    let pack_corrupt =
        replace_morphlm_section_v2(&base_pack, Some(b"not-a-pgmlm1-archive"), limits)
            .expect("attach corrupt bytes");
    let read_corrupt = pg_pack::read_pack_with_limits(&pack_corrupt, limits).expect("read corrupt");
    let session_corrupt =
        Session::open_pack(&read_corrupt, &limits, EngineConfig::cli()).expect("open corrupt");
    assert!(session_corrupt.morphlm_of(0).is_none());
    let report_c = session_corrupt
        .morphlm_report_of(0)
        .expect("report corrupt");
    assert_eq!(report_c.status, MorphLmStatus::Ignored);
    assert_eq!(report_c.reason.as_deref(), Some("format"));
}

#[test]
fn custom_candidate_scorer_deterministically_reranks_suggest() {
    let (_, _, session) = load_fixture_session("tests/data/stems-guess.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let req: SuggestRequest = serde_json::from_value(json!({
        "word": "zz",
        "maxEdits": 2,
        "maxSuggestions": 10,
    }))
    .unwrap();

    let default_group = run_grammar_with_scorer(
        &session,
        0,
        &req,
        &bounds,
        None,
        None,
        WeightedLinearScorer::default_static(),
    )
    .expect("default suggest");
    let default_words: Vec<String> = default_group
        .suggestions
        .iter()
        .map(|s| s.word.clone())
        .collect();
    assert!(
        default_words.len() >= 2,
        "need >= 2 suggestions to verify reranking, got {default_words:?}"
    );

    let mock_scorer = ReverseWordScorer {
        inner: WeightedLinearScorer::default_scorer(),
    };
    let mock_group_1 =
        run_grammar_with_scorer(&session, 0, &req, &bounds, None, None, &mock_scorer)
            .expect("mock suggest 1");
    let mock_group_2 =
        run_grammar_with_scorer(&session, 0, &req, &bounds, None, None, &mock_scorer)
            .expect("mock suggest 2");
    assert_eq!(mock_group_1.weights.language, "mock-reverse");

    let words_1: Vec<String> = mock_group_1
        .suggestions
        .iter()
        .map(|s| s.word.clone())
        .collect();
    let words_2: Vec<String> = mock_group_2
        .suggestions
        .iter()
        .map(|s| s.word.clone())
        .collect();
    assert_eq!(
        words_1, words_2,
        "custom scorer reranking must be deterministic"
    );
    assert_ne!(
        words_1, default_words,
        "custom scorer must change candidate order from baseline"
    );
    let mut expected_desc = words_1.clone();
    expected_desc.sort_by_key(|a| std::cmp::Reverse(a.bytes().last()));
    let got_last: Vec<Option<u8>> = words_1.iter().map(|w| w.bytes().last()).collect();
    let expected_last: Vec<Option<u8>> = expected_desc.iter().map(|w| w.bytes().last()).collect();
    assert_eq!(
        got_last, expected_last,
        "mock scorer must rank all candidates by descending last byte: {words_1:?}"
    );
}

#[test]
fn morphlm_scorer_noop_at_zero_weight_and_scores_with_positive_weight() {
    let model = Arc::new(MorphLm::synthetic(tiny_config(), 19, Precision::I8));
    let runtime = Arc::new(MorphLmRuntime::from_model(model).expect("runtime"));
    let base = WeightedLinearScorer::default_scorer();
    let noop = MorphLmScorer::new(base.clone(), Arc::clone(&runtime));
    let weighted =
        MorphLmScorer::new(base.clone(), Arc::clone(&runtime)).with_lm_units_per_nat(1.0);

    let reading = WordAnalysis {
        morpheme_ids: vec![1, 2],
        morph_occurrences: vec![],
        root_morpheme_index: 0,
        pos_id: Some(1),
        syn_fs: pg_featstruct::FeatureStruct::default(),
        mpr: pg_grammar_model::model::MprSet::default(),
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: pg_parse::AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None, None],
        compound_plan: None,
    };
    let readings = [reading];
    let signals = SignalStore::empty();
    let features = SuggestFeatures {
        word: "vem",
        kind: SuggestionKind::Edit,
        edits: 1,
        raw_edit_cost_units: 1_000,
        script_swapped: false,
        origin: CandidateOrigin::Grammar,
        readings: &readings,
    };

    let base_score = base.score_suggest(&features, &signals);
    let noop_score = noop.score_suggest(&features, &signals);
    let lm_score = weighted.score_suggest(&features, &signals);
    assert_eq!(
        noop_score, base_score,
        "default weight 0.0 must be exact no-op"
    );
    assert!(
        lm_score.penalty_units > base_score.penalty_units,
        "positive LM weight must add positive NLL penalty: base={base_score:?} lm={lm_score:?}"
    );
    assert_eq!(
        lm_score.cost_units - base_score.cost_units,
        lm_score.penalty_units - base_score.penalty_units
    );

    let cached = CachedSuggestFeatures {
        word: "vem",
        kind: SuggestionKind::Edit,
        edits: 1,
        base_cost_units: base_score.base_cost_units,
        script_swapped: false,
        from_grammar: true,
        source: None,
        readings: &readings,
    };
    assert_eq!(
        noop.rerank_cached_suggest(&cached, &signals),
        base.rerank_cached_suggest(&cached, &signals)
    );
    assert!(
        weighted.rerank_cached_suggest(&cached, &signals).cost_units
            > base.rerank_cached_suggest(&cached, &signals).cost_units
    );

    let pred = PredictFeatures {
        word: "vem",
        prefix: "v",
        readings: &readings,
        model_cost_units: 100,
    };
    assert_eq!(noop.score_predict(&pred, &signals), 100);
    assert!(weighted.score_predict(&pred, &signals) > 100);

    // Invalid weights sanitize to 0.0 (exact no-op).
    for bad in [f64::NAN, -1.0, f64::INFINITY] {
        let s = MorphLmScorer::new(base.clone(), Arc::clone(&runtime)).with_lm_units_per_nat(bad);
        assert_eq!(s.score_suggest(&features, &signals), base_score);
        assert!(!s.needs_readings());
    }
    assert!(weighted.needs_readings());

    // Empty and out-of-range readings return None / zero LM penalty without modulo aliasing.
    assert!(runtime.score_readings_nll(&[]).is_none());
    let mut oob_reading = readings[0].clone();
    oob_reading.morpheme_ids = vec![999, 2];
    oob_reading.pos_id = Some(999);
    assert!(runtime.score_readings_nll(&[oob_reading]).is_none());

    // `rescore_suggest_with_penalty` matches `score_suggest` identically (including clamping).
    let clamped_signals = SignalStore::empty().with_max_cost_units(Some(1_500));
    let scored_clamped = weighted.score_suggest(&features, &clamped_signals);
    let rescored_clamped = weighted.rescore_suggest_with_penalty(
        &features,
        scored_clamped.penalty_units,
        &clamped_signals,
    );
    assert_eq!(rescored_clamped, scored_clamped);

    // `SuggestionKind::Script` candidates skip LM scoring in both live and cached paths.
    let script_features = SuggestFeatures {
        kind: SuggestionKind::Script,
        ..features
    };
    assert_eq!(
        weighted.score_suggest(&script_features, &signals),
        base.score_suggest(&script_features, &signals)
    );
    let script_cached = CachedSuggestFeatures {
        kind: SuggestionKind::Script,
        ..cached
    };
    assert_eq!(
        weighted.rerank_cached_suggest(&script_cached, &signals),
        base.rerank_cached_suggest(&script_cached, &signals)
    );
}

#[test]
fn morphlm_rejects_oversized_workspace_before_allocation() {
    let (grammar, source, _) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let expected_grammar = morphlm_grammar_hash(&source.semantic_hash);
    let expected_vocab = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let mut cfg = tiny_config();
    cfg.d_model = 256;
    cfg.n_heads = 8;
    cfg.d_ff = 1024;
    // Passes `ModelConfig::validate()` (<= 128 MiB) while exceeding `MAX_POOLED_WORKSPACE_BYTES` (16 MiB).
    cfg.max_seq_len = 1024;
    let ws_bytes = cfg.try_workspace_bytes().expect("workspace bytes");
    assert!(
        ws_bytes > 16 * 1024 * 1024 && ws_bytes < 128 * 1024 * 1024,
        "test config must fall between 16 MiB and 128 MiB, got {ws_bytes}"
    );
    let mut model = MorphLm::synthetic(cfg, 23, Precision::I8);
    model.grammar_hash = expected_grammar;
    model.vocab_hash = expected_vocab;
    let bytes = model.to_bytes(true).expect("serialize oversized-ws PGMLM1");
    let err = MorphLmRuntime::from_bytes_verified(&bytes, &expected_grammar, &expected_vocab)
        .expect_err("oversized workspace must be rejected before allocation");
    assert!(
        err.to_string().contains("16777216"),
        "expected allocate_checked_workspace 16 MiB limit error, got: {err}"
    );
    let (rt, report) =
        crate::ranking::load_verified_morphlm(&bytes, bytes.len(), &source.semantic_hash, &grammar);
    assert!(rt.is_none());
    assert_eq!(report.status, MorphLmStatus::Ignored);
    assert_eq!(report.reason.as_deref(), Some("format"));
    assert!(
        report
            .message
            .as_deref()
            .is_some_and(|m| m.contains("16777216")),
        "unexpected report: {report:?}"
    );
}

#[test]
fn morphlm_loader_rejects_oversized_payload_and_suggest_key_tracks_model() {
    let (grammar, source, _) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let expected_grammar = morphlm_grammar_hash(&source.semantic_hash);
    let expected_vocab = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let good_mlm = synthetic_mlm_bytes(expected_grammar, expected_vocab);
    let (rt, report) =
        crate::ranking::load_verified_morphlm(&good_mlm, 16, &source.semantic_hash, &grammar);
    assert!(rt.is_none());
    assert_eq!(report.status, MorphLmStatus::Ignored);
    assert_eq!(report.reason.as_deref(), Some("too_large"));

    let (_, _, session_a) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let (_, _, session_b) = load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    assert_eq!(crate::ranking::morphlm_cache_key(&session_a, None), 0);
    let (rt_ok, ok_report) = crate::ranking::load_verified_morphlm(
        &good_mlm,
        good_mlm.len(),
        &source.semantic_hash,
        &grammar,
    );
    assert_eq!(ok_report.status, MorphLmStatus::Loaded);
    session_b.set_morphlm_of(0, rt_ok.expect("runtime"));
    assert_ne!(
        crate::ranking::morphlm_cache_key(&session_a, None),
        crate::ranking::morphlm_cache_key(&session_b, None)
    );
    assert_ne!(
        crate::ranking::morphlm_cache_key(&session_b, Some(0.0)),
        crate::ranking::morphlm_cache_key(&session_b, Some(10.0))
    );

    // Cached reranking must fetch readings when `needs_readings()` is true even without TRNG/doc counts.
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let req: SuggestRequest =
        serde_json::from_value(json!({"word": "vxm", "maxEdits": 1})).unwrap();
    let mut group = run_grammar_with_scorer(
        &session_a,
        0,
        &req,
        &bounds,
        None,
        None,
        WeightedLinearScorer::default_static(),
    )
    .expect("grammar group");
    assert!(!group.suggestions.is_empty());
    let before_costs: Vec<u64> = group.suggestions.iter().map(|s| s.cost_units).collect();
    let model = Arc::new(MorphLm::synthetic(tiny_config(), 19, Precision::I8));
    let rt = Arc::new(MorphLmRuntime::from_model(model).expect("runtime"));
    let lm_scorer =
        MorphLmScorer::new(WeightedLinearScorer::default_scorer(), rt).with_lm_units_per_nat(1.0);
    crate::ranking::rerank_suggest_group(
        &session_a,
        0,
        &mut group,
        &bounds,
        &lm_scorer,
        &SignalStore::empty(),
    );
    let after_costs: Vec<u64> = group.suggestions.iter().map(|s| s.cost_units).collect();
    assert_ne!(
        after_costs, before_costs,
        "cached rerank must score readings when needs_readings() is true without TRNG/doc counts"
    );
}

#[test]
fn derived_reading_is_scored_with_the_roots_lexical_pos() {
    let (grammar, source, _) = load_fixture_session("tests/data/stems-guess.xml");
    let pos_of = |xml_id: &str| {
        let entry = grammar
            .entries
            .iter()
            .find(|e| e.authored_id == xml_id)
            .expect("fixture entry");
        let pos = match grammar
            .fs_interner
            .get(entry.syn_fs)
            .get(grammar.syn_features.pos)
        {
            Some(pg_featstruct::FeatureValue::Symbolic(bits)) => bits.first(),
            _ => None,
        };
        (entry.morpheme.0, pos.expect("entry POS"))
    };
    let (noun_root, noun_pos) = pos_of("eGa");
    let (_, verb_pos) = pos_of("eGv");
    assert_ne!(noun_pos, verb_pos);

    let bytes = synthetic_mlm_bytes(
        morphlm_grammar_hash(&source.semantic_hash),
        morphlm_vocab_hash(&grammar).expect("vocab hash"),
    );
    let (loaded, _) =
        crate::ranking::load_verified_morphlm(&bytes, bytes.len(), &source.semantic_hash, &grammar);
    let loaded = loaded.expect("runtime");
    let root_id = noun_root as usize;
    assert_eq!(
        loaded.root_pos_id(root_id, verb_pos as usize),
        noun_pos as usize
    );

    let without_lexicon = MorphLmRuntime::from_bytes_verified(
        &bytes,
        &morphlm_grammar_hash(&source.semantic_hash),
        &morphlm_vocab_hash(&grammar).expect("vocab hash"),
    )
    .expect("runtime");
    let reading = |pos_id| WordAnalysis {
        morpheme_ids: vec![noun_root],
        morph_occurrences: vec![],
        root_morpheme_index: 0,
        pos_id: Some(pos_id),
        syn_fs: pg_featstruct::FeatureStruct::default(),
        mpr: pg_grammar_model::model::MprSet::default(),
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: pg_parse::AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None],
        compound_plan: None,
    };
    let derived = [reading(verb_pos)];
    assert_ne!(
        loaded.score_readings_nll(&derived),
        without_lexicon.score_readings_nll(&derived),
        "the lexical root POS must reach the model"
    );
    let underived = [reading(noun_pos)];
    assert_eq!(
        loaded.score_readings_nll(&underived),
        without_lexicon.score_readings_nll(&underived)
    );
}

#[test]
fn additive_stems_metadata_omits_none_and_roundtrips_some() {
    // SuggestedGloss & LikelyProperNoun omit None and round-trip Some cleanly.
    let gloss_plain = SuggestedGloss {
        gloss: "house".to_string(),
        confidence: 0.91,
        semantic_domain: None,
    };
    let gloss_plain_json: Value = serde_json::to_value(&gloss_plain).unwrap();
    assert!(gloss_plain_json.get("semanticDomain").is_none());
    let gloss_plain_rt: SuggestedGloss = serde_json::from_value(gloss_plain_json).unwrap();
    assert_eq!(gloss_plain_rt, gloss_plain);

    let gloss_dom = SuggestedGloss {
        gloss: "city".to_string(),
        confidence: 0.85,
        semantic_domain: Some("6.5.2".to_string()),
    };
    let gloss_dom_json: Value = serde_json::to_value(&gloss_dom).unwrap();
    assert_eq!(gloss_dom_json["semanticDomain"], "6.5.2");
    let gloss_dom_rt: SuggestedGloss = serde_json::from_value(gloss_dom_json).unwrap();
    assert_eq!(gloss_dom_rt, gloss_dom);

    let prop = LikelyProperNoun {
        entity_type: "place".to_string(),
        confidence: 0.77,
    };
    let prop_json: Value = serde_json::to_value(&prop).unwrap();
    assert_eq!(prop_json["entityType"], "place");
    assert_eq!(prop_json["confidence"], 0.77);
    let prop_rt: LikelyProperNoun = serde_json::from_value(prop_json).unwrap();
    assert_eq!(prop_rt, prop);

    // StemChoice omits None fields and emits camelCase keys when Some.
    let choice_none = StemChoice {
        stem: "da".to_string(),
        classes: vec![],
        parse: StemParse {
            morphemes: vec!["da".to_string()],
            root_index: Some(0),
        },
        detail: None,
        suggested_glosses: None,
        likely_proper_noun: None,
    };
    let none_json: Value = serde_json::to_value(&choice_none).unwrap();
    assert!(none_json.get("suggestedGlosses").is_none());
    assert!(none_json.get("likelyProperNoun").is_none());

    let choice_some = StemChoice {
        suggested_glosses: Some(vec![gloss_dom]),
        likely_proper_noun: Some(prop),
        ..choice_none
    };
    let some_json: Value = serde_json::to_value(&choice_some).unwrap();
    assert_eq!(some_json["suggestedGlosses"][0]["gloss"], "city");
    assert_eq!(some_json["suggestedGlosses"][0]["semanticDomain"], "6.5.2");
    assert_eq!(some_json["likelyProperNoun"]["entityType"], "place");

    // Live stems reply omits optional ADR 0038 fields when no model populates them.
    let (_, _, session) = load_fixture_session("tests/data/stems-guess.xml");
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let req = Request::from_value(json!({
        "id": "st-meta",
        "op": "stems",
        "words": ["da"]
    }))
    .unwrap();
    let reply: Value = serde_json::to_value(crate::handle(&session, req, &ctx)).unwrap();
    assert_eq!(reply["type"], "result", "{reply}");
    for choice in reply["results"][0]["choices"].as_array().unwrap() {
        assert!(choice.get("suggestedGlosses").is_none());
        assert!(choice.get("likelyProperNoun").is_none());
    }
}

fn ctx_runtime(max_seq_len: usize) -> Arc<MorphLmRuntime> {
    let config = ModelConfig {
        max_seq_len,
        n_morph: 8,
        n_slot: 4,
        n_ord: 17,
        ..tiny_config()
    };
    let model = Arc::new(MorphLm::synthetic(config, 41, Precision::I8));
    Arc::new(MorphLmRuntime::from_model(model).expect("runtime"))
}

pub(super) fn analysis(morpheme_ids: &[u32], root_index: i32, pos_id: u32) -> WordAnalysis {
    WordAnalysis {
        morpheme_ids: morpheme_ids.to_vec(),
        morph_occurrences: vec![],
        root_morpheme_index: root_index,
        pos_id: Some(pos_id),
        syn_fs: pg_featstruct::FeatureStruct::default(),
        mpr: pg_grammar_model::model::MprSet::default(),
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: pg_parse::AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None; morpheme_ids.len()],
        compound_plan: None,
    }
}

pub(super) fn word(readings: &[WordAnalysis]) -> MorphLmToken<'_> {
    MorphLmToken {
        readings,
        is_punct: false,
    }
}

#[test]
fn affixes_are_numbered_outward_from_the_root() {
    let runtime = ctx_runtime(16);
    assert_eq!(
        runtime.affixes_of(&analysis(&[2, 3, 5, 4, 6], 2, 1)),
        vec![(3, 1, 1), (2, 1, 2), (4, 1, 9), (6, 1, 10)]
    );
    // Ids outside the model's tables and the padding id are dropped.
    assert!(runtime.affixes_of(&analysis(&[0, 5, 99], 1, 1)).is_empty());
}

#[test]
fn masked_cloze_reads_the_context_and_never_the_target_token() {
    let runtime = ctx_runtime(16);
    let candidates = [analysis(&[5], 0, 1), analysis(&[6], 0, 2)];
    let before = [analysis(&[4], 0, 1)];
    let affixed = [analysis(&[2, 4], 1, 1)];
    let target_a = [analysis(&[5], 0, 1)];
    let target_b = [analysis(&[2, 7], 1, 2)];
    let score = |sentence: &[MorphLmToken<'_>], target| {
        runtime
            .score_readings_nll_ctx(sentence, target, &candidates)
            .expect("contextual score")
    };

    let base = score(&[word(&before), word(&target_a)], 1);
    assert_eq!(base, score(&[word(&before), word(&target_b)], 1));
    assert_eq!(base, score(&[word(&before), word(&[])], 1));
    assert_ne!(
        base,
        score(&[word(&affixed), word(&target_a)], 1),
        "context affixes must reach the model"
    );
    assert_eq!(
        runtime.score_readings_nll_ctx(&[word(&before)], 1, &candidates),
        None
    );
}

#[test]
fn a_long_sentence_is_cropped_around_the_target() {
    let runtime = ctx_runtime(4);
    let candidates = [analysis(&[5], 0, 1)];
    let near = [analysis(&[4], 0, 1)];
    let far = [analysis(&[7], 0, 2)];
    let score = |sentence: &[MorphLmToken<'_>], target| {
        runtime
            .score_readings_nll_ctx(sentence, target, &candidates)
            .expect("contextual score")
    };
    let mut sentence = vec![word(&near); 10];
    let whole = score(&sentence, 6);
    assert_eq!(whole, score(&sentence[4..8], 2));
    sentence[0] = word(&far);
    assert_eq!(whole, score(&sentence, 6), "outside the window");
    sentence[4] = word(&far);
    assert_ne!(whole, score(&sentence, 6), "inside the window");
    // At either end the window stays full.
    assert_eq!(score(&sentence, 0), score(&sentence[..4], 0));
    assert_eq!(score(&sentence, 9), score(&sentence[6..], 3));
}

#[test]
fn scorer_uses_context_only_when_a_target_slot_is_named() {
    let runtime = ctx_runtime(16);
    let scorer = MorphLmScorer::new(WeightedLinearScorer::default_scorer(), Arc::clone(&runtime))
        .with_lm_units_per_nat(1.0);
    let readings = [analysis(&[5], 0, 1)];
    let before = [analysis(&[2, 4], 1, 1)];
    let sentence = [word(&before), word(&[])];
    let cost = |target_idx| {
        let signals = SignalStore::empty().with_context(ContextSignals {
            sentence_tokens: &sentence,
            target_idx,
            ..ContextSignals::default()
        });
        let features = PredictFeatures {
            word: "vem",
            prefix: "v",
            readings: &readings,
            model_cost_units: 100,
        };
        scorer.score_predict(&features, &signals)
    };
    let features = PredictFeatures {
        word: "vem",
        prefix: "v",
        readings: &readings,
        model_cost_units: 100,
    };
    let without_context = scorer.score_predict(&features, &SignalStore::empty());
    assert_eq!(cost(None), without_context);
    assert_eq!(cost(Some(2)), without_context, "slot outside the sentence");
    assert_ne!(cost(Some(1)), without_context);
}

#[test]
fn mlv1_vocab_parses_and_rejects_bad_versions_or_json() {
    let valid = json!({
        "version": 1,
        "root_to_id": {"entry-1:msa-1": 6},
        "pos_to_id": {"n": 6},
        "morph_to_id": {"entry-2:msa-2": 2},
        "slot_to_id": {"S-NC|pre": 2, "<unslotted:suffix>": 3}
    });
    let parsed =
        crate::ranking::MorphLmVocab::from_json_bytes(&serde_json::to_vec(&valid).unwrap())
            .expect("valid MLV1");
    assert_eq!(parsed.version, 1);
    assert_eq!(parsed.root_to_id.get("entry-1:msa-1"), Some(&6));
    assert_eq!(parsed.pos_to_id.get("n"), Some(&6));
    assert_eq!(parsed.morph_to_id.get("entry-2:msa-2"), Some(&2));
    assert_eq!(parsed.slot_to_id.get("<unslotted:suffix>"), Some(&3));

    let bad_ver = json!({"version": 2});
    let err = crate::ranking::MorphLmVocab::from_json_bytes(&serde_json::to_vec(&bad_ver).unwrap())
        .expect_err("version 2 rejected");
    assert!(err.contains("version 2"), "{err}");
    assert!(crate::ranking::MorphLmVocab::from_json_bytes(b"{not-json").is_err());
}

#[test]
fn mlv1_dense_tables_map_keys_firing_order_and_fallbacks() {
    use pg_grammar_model::model::{SynFeatureKind, TemplateSlotZone};

    let (grammar, source, _) = load_fixture_session("tests/data/screen-template-stage-grammar.xml");
    let expected_grammar = morphlm_grammar_hash(&source.semantic_hash);
    let expected_vocab = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: 16,
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 53, Precision::I8);
    model.grammar_hash = expected_grammar;
    model.vocab_hash = expected_vocab;
    let mlm_bytes = model.to_bytes(true).expect("serialize PGMLM1");

    let key_for = |morph_id: usize| {
        let info = &grammar.morphemes[morph_id];
        let entry = info
            .owner
            .as_ref()
            .map_or("-", |owner| owner.entry_guid.as_str());
        let msa = info.source_msa_guid.as_deref().unwrap_or("-");
        format!("{entry}:{msa}")
    };

    let root_entry = &grammar.entries[0];
    let root_id = root_entry.morpheme.0;
    let root_key = key_for(root_id as usize);
    let (pos_label, raw_pos_id) = match grammar
        .syn_features
        .features
        .get(grammar.syn_features.pos.0 as usize)
        .map(|f| &f.kind)
    {
        Some(SynFeatureKind::Symbolic { symbols, .. }) => (symbols[0].1.clone(), 0u32),
        _ => panic!("expected symbolic pos feature"),
    };

    let mut slotted: Option<(u32, String, String)> = None;
    for slot in grammar.templates.iter().flat_map(|t| &t.slots) {
        let side = match slot.zone {
            TemplateSlotZone::Prefix => "pre",
            TemplateSlotZone::Suffix => "suf",
            TemplateSlotZone::LegacyUnspecified => "other",
        };
        let name = slot
            .name
            .as_deref()
            .or(slot.source_guid.as_deref())
            .unwrap_or("");
        for rule in &slot.rules {
            if let Some(m) = grammar
                .mrules
                .get(rule.0 as usize)
                .and_then(|r| r.morpheme())
            {
                slotted = Some((m.0, key_for(m.0 as usize), format!("{name}|{side}")));
                break;
            }
        }
        if slotted.is_some() {
            break;
        }
    }
    let (affix_id, affix_key, slot_key) = slotted.expect("fixture has at least one slotted affix");
    let unslotted_id = grammar.morphemes.len() as u32;

    let mlv_json = serde_json::to_vec(&json!({
        "version": 1,
        "root_to_id": { root_key: 9 },
        "pos_to_id": { pos_label: 7 },
        "morph_to_id": { affix_key: 5 },
        "slot_to_id": {
            slot_key: 4,
            "<unslotted:prefix>": 2,
            "<unslotted:suffix>": 3,
            "<unslotted:clitic>": 8
        }
    }))
    .unwrap();

    let (rt_opt, report) = crate::ranking::load_verified_morphlm_with_vocab(
        &mlm_bytes,
        mlm_bytes.len(),
        Some(&mlv_json),
        mlv_json.len(),
        &source.semantic_hash,
        &grammar,
    );
    assert_eq!(report.status, MorphLmStatus::Loaded);
    let rt = rt_opt.expect("loaded runtime with MLV1");
    assert_eq!(rt.root_pos_id(root_id as usize, 0), 7);

    // Prefix innermost-first (1, 2) followed by suffix outward (9), with ID_UNK fallback on unmapped morphs.
    let reading = analysis(
        &[unslotted_id, affix_id, root_id, unslotted_id],
        2,
        raw_pos_id,
    );
    assert_eq!(
        rt.affixes_of(&reading),
        vec![(5, 4, 1), (1, 2, 2), (1, 3, 9)]
    );

    // Oversized or malformed MLV1 payload reports Ignored with the specific reason.
    let (rt_big, rep_big) = crate::ranking::load_verified_morphlm_with_vocab(
        &mlm_bytes,
        mlm_bytes.len(),
        Some(&mlv_json),
        8,
        &source.semantic_hash,
        &grammar,
    );
    assert!(rt_big.is_none());
    assert_eq!(rep_big.status, MorphLmStatus::Ignored);
    assert_eq!(rep_big.reason.as_deref(), Some("vocab_too_large"));

    let (rt_bad, rep_bad) = crate::ranking::load_verified_morphlm_with_vocab(
        &mlm_bytes,
        mlm_bytes.len(),
        Some(br#"{"version": 99}"#),
        1024,
        &source.semantic_hash,
        &grammar,
    );
    assert!(rt_bad.is_none());
    assert_eq!(rep_bad.status, MorphLmStatus::Ignored);
    assert_eq!(rep_bad.reason.as_deref(), Some("vocab_format"));

    // Unmapped root still scores via ID_UNK fallback (never dropped as None).
    let missing_root = analysis(&[u32::MAX - 1], 0, raw_pos_id);
    assert!(rt.score_readings_nll(&[missing_root]).is_some());
    // Unparsed context word maps to ID_UNPARSED and still scores.
    let candidate = [analysis(&[root_id], 0, raw_pos_id)];
    assert!(rt
        .score_readings_nll_ctx(&[word(&[]), word(&[])], 1, &candidate)
        .is_some());
    // Punctuation context token maps to ID_UNK cleanly.
    let punct = MorphLmToken {
        readings: &[],
        is_punct: true,
    };
    assert!(rt
        .score_readings_nll_ctx(&[punct, word(&[])], 1, &candidate)
        .is_some());
}

#[test]
fn suggest_request_validates_lm_units_per_nat_and_isolates_cache_keys() {
    use crate::envelope::OpRequest;
    let base: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 1
    }))
    .unwrap();
    assert!(base.validate().is_ok());
    let zero = SuggestRequest {
        lm_units_per_nat: Some(0.0),
        ..base.clone()
    };
    assert!(zero.validate().is_ok());
    let pos = SuggestRequest {
        lm_units_per_nat: Some(15.5),
        ..base.clone()
    };
    assert!(pos.validate().is_ok());
    let neg = SuggestRequest {
        lm_units_per_nat: Some(-1.0),
        ..base.clone()
    };
    assert!(neg.validate().is_err());
    let nan = SuggestRequest {
        lm_units_per_nat: Some(f64::NAN),
        ..base.clone()
    };
    assert!(nan.validate().is_err());
    let inf = SuggestRequest {
        lm_units_per_nat: Some(f64::INFINITY),
        ..base.clone()
    };
    assert!(inf.validate().is_err());

    // Wire serialization omits empty context vectors.
    let ctx_empty_json = serde_json::to_value(json!({
        "word": "vxm",
        "contextLeft": [],
        "contextRight": []
    }))
    .unwrap();
    let ctx_req: SuggestRequest = serde_json::from_value(ctx_empty_json).unwrap();
    assert!(ctx_req.context_left.is_empty());
    assert!(ctx_req.context_right.is_empty());

    // Surrounding context shifts costs when lmUnitsPerNat > 0, and weight 0 matches baseline.
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let expected_grammar = morphlm_grammar_hash(&source.semantic_hash);
    let expected_vocab = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: 16,
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 61, Precision::I8);
    model.grammar_hash = expected_grammar;
    model.vocab_hash = expected_vocab;
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(&grammar),
    );
    session.set_morphlm_of(0, rt);

    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let run_costs = |req: &SuggestRequest| -> Vec<(String, u64)> {
        let ans = crate::ops::suggest::run(&session, req, &bounds).expect("suggest::run");
        ans.results[0]
            .suggestions
            .iter()
            .map(|s| (s.word.clone(), s.cost_units))
            .collect()
    };

    let req_no_ctx = SuggestRequest {
        lm_units_per_nat: Some(0.0),
        ..base.clone()
    };
    let req_zero_with_ctx = SuggestRequest {
        lm_units_per_nat: Some(0.0),
        context_left: vec!["vxm".to_string()],
        ..base.clone()
    };
    assert_eq!(run_costs(&req_no_ctx), run_costs(&req_zero_with_ctx));

    let req_ctx_a = SuggestRequest {
        lm_units_per_nat: Some(10.0),
        context_left: vec!["vxm".to_string()],
        ..base.clone()
    };
    let req_ctx_b = SuggestRequest {
        lm_units_per_nat: Some(10.0),
        context_left: vec![".".to_string()],
        ..base.clone()
    };
    let req_no_ctx_w = SuggestRequest {
        lm_units_per_nat: Some(10.0),
        ..base
    };
    let costs_a = run_costs(&req_ctx_a);
    let costs_b = run_costs(&req_ctx_b);
    let costs_no_ctx_w = run_costs(&req_no_ctx_w);
    assert!(
        costs_a.len() >= 2,
        "need >= 2 suggestions to verify relative LM shifts after cohort min_nll subtraction: {costs_a:?}"
    );
    assert_ne!(costs_a, costs_no_ctx_w, "context must invoke cloze pass");
    assert_ne!(
        costs_a, costs_b,
        "different contexts must not collide in cache"
    );

    // Verify `SuggestKey` directly separates contexts and weights.
    let weights = crate::suggest_weights::Weights::Shipped;
    let k_a =
        crate::ops::suggest::stage::key_of(&session, &req_ctx_a, &bounds, 0, vec![], &weights);
    let k_b =
        crate::ops::suggest::stage::key_of(&session, &req_ctx_b, &bounds, 0, vec![], &weights);
    let k_0 = crate::ops::suggest::stage::key_of(
        &session,
        &req_zero_with_ctx,
        &bounds,
        0,
        vec![],
        &weights,
    );
    assert_ne!(k_a.context_hash, k_b.context_hash);
    assert_ne!(k_a.morphlm, k_0.morphlm);
}

#[test]
fn mlv1_slot_guid_precedence_contiguous_ord_and_attached_punct_context() {
    use pg_grammar_model::model::TemplateSlotZone;

    let xml = std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/screen-template-stage-grammar.xml"),
    )
    .expect("read fixture xml");
    let mut grammar = pg_grammar::load(&xml).expect("load fixture grammar");
    let semantic_hash = "ab".repeat(32);
    let slot = &mut grammar.templates[0].slots[0];
    let slot_name = slot.name.clone().expect("slot has name");
    slot.source_guid = Some("slot-guid-1".to_string());
    let side = match slot.zone {
        TemplateSlotZone::Prefix => "pre",
        TemplateSlotZone::Suffix => "suf",
        TemplateSlotZone::LegacyUnspecified => "other",
    };
    let affix_id = grammar
        .mrules
        .get(slot.rules[0].0 as usize)
        .and_then(|r| r.morpheme())
        .expect("slot rule has morpheme")
        .0;
    let info = &grammar.morphemes[affix_id as usize];
    let affix_key = format!(
        "{}:{}",
        info.owner
            .as_ref()
            .map_or("-", |owner| owner.entry_guid.as_str()),
        info.source_msa_guid.as_deref().unwrap_or("-")
    );
    let root_id = grammar.entries[0].morpheme.0;
    let unslotted_id = grammar.morphemes.len() as u32;
    let grammar = Arc::new(grammar);

    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: 16,
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let expected_grammar = morphlm_grammar_hash(&semantic_hash);
    let expected_vocab = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let mut model = MorphLm::synthetic(cfg.clone(), 73, Precision::I8);
    model.grammar_hash = expected_grammar;
    model.vocab_hash = expected_vocab;
    let mlm_bytes = model.to_bytes(true).expect("serialize PGMLM1");

    // Both `source_guid|side` (id 6) and `name|side` (id 4) present: `source_guid` wins.
    let mlv_guid_wins = serde_json::to_vec(&json!({
        "version": 1,
        "morph_to_id": { affix_key.clone(): 5 },
        "slot_to_id": {
            format!("slot-guid-1|{side}"): 6,
            format!("{slot_name}|{side}"): 4,
            "<unslotted:prefix>": 2,
            "<unslotted:suffix>": 3
        }
    }))
    .unwrap();
    let (rt_guid, rep_guid) = crate::ranking::load_verified_morphlm_with_vocab(
        &mlm_bytes,
        mlm_bytes.len(),
        Some(&mlv_guid_wins),
        mlv_guid_wins.len(),
        &semantic_hash,
        &grammar,
    );
    assert_eq!(rep_guid.status, MorphLmStatus::Loaded);
    let rt_guid = rt_guid.expect("runtime loaded");

    // Skipped `u32::MAX` and root entries must not leave gaps in `aff_ord`.
    let reading_with_skips = analysis(
        &[
            unslotted_id,
            root_id,
            u32::MAX,
            affix_id,
            root_id,
            u32::MAX,
            affix_id,
        ],
        4,
        0,
    );
    assert_eq!(
        rt_guid.affixes_of(&reading_with_skips),
        vec![(5, 6, 1), (1, 2, 2), (5, 6, 9)]
    );

    // Without MLV1, skipped `u32::MAX` and root entries must also leave no gaps in `aff_ord`.
    let raw_affix_id = grammar
        .mrules
        .iter()
        .filter_map(|r| r.morpheme())
        .map(|m| m.0)
        .find(|&m| m != 0 && m != root_id)
        .expect("non-zero affix morpheme");
    let raw_reading_with_skips = analysis(
        &[
            root_id,
            u32::MAX,
            raw_affix_id,
            root_id,
            u32::MAX,
            raw_affix_id,
        ],
        3,
        0,
    );
    let rt_raw = MorphLmRuntime::from_model(Arc::new(model))
        .expect("raw runtime")
        .with_lexicon(&grammar);
    let raw_affixes = rt_raw.affixes_of(&raw_reading_with_skips);
    assert_eq!(raw_affixes.len(), 2);
    assert_eq!(raw_affixes[0].2, 1);
    assert_eq!(raw_affixes[1].2, 9);

    // When `source_guid|side` is absent, fallback matches `name|side` (id 4).
    let mlv_name_fallback = serde_json::to_vec(&json!({
        "version": 1,
        "morph_to_id": { affix_key: 5 },
        "slot_to_id": {
            format!("{slot_name}|{side}"): 4,
            "<unslotted:prefix>": 2,
            "<unslotted:suffix>": 3
        }
    }))
    .unwrap();
    let (rt_fallback, _) = crate::ranking::load_verified_morphlm_with_vocab(
        &mlm_bytes,
        mlm_bytes.len(),
        Some(&mlv_name_fallback),
        mlv_name_fallback.len(),
        &semantic_hash,
        &grammar,
    );
    let rt_fallback = rt_fallback.expect("fallback runtime");
    let single_prefix = analysis(&[affix_id, root_id], 1, 0);
    assert_eq!(rt_fallback.affixes_of(&single_prefix), vec![(5, 4, 1)]);

    // Whitespace-only `source_guid` must be ignored and fall back to `<name>|<side>`.
    let mut blank_guid_grammar = pg_grammar::load(&xml).expect("load fixture grammar");
    blank_guid_grammar.templates[0].slots[0].source_guid = Some("   ".to_string());
    let mut blank_model = MorphLm::synthetic(cfg.clone(), 73, Precision::I8);
    blank_model.grammar_hash = expected_grammar;
    blank_model.vocab_hash = morphlm_vocab_hash(&blank_guid_grammar).expect("blank vocab hash");
    let blank_mlm_bytes = blank_model.to_bytes(true).expect("serialize blank PGMLM1");
    let mlv_blank_guid = serde_json::to_vec(&json!({
        "version": 1,
        "morph_to_id": {},
        "slot_to_id": {
            format!("   |{side}"): 7,
            format!("{slot_name}|{side}"): 4,
            "<unslotted:prefix>": 2,
            "<unslotted:suffix>": 3
        }
    }))
    .unwrap();
    let (rt_blank, rep_blank) = crate::ranking::load_verified_morphlm_with_vocab(
        &blank_mlm_bytes,
        blank_mlm_bytes.len(),
        Some(&mlv_blank_guid),
        mlv_blank_guid.len(),
        &semantic_hash,
        &blank_guid_grammar,
    );
    assert_eq!(rep_blank.status, MorphLmStatus::Loaded, "{rep_blank:?}");
    assert_eq!(
        rt_blank
            .expect("blank guid runtime")
            .affixes_of(&single_prefix),
        vec![(1, 4, 1)]
    );

    // Attached prose punctuation ("„kib", "zod.") scores identically to bare ("kib", "zod") and differs from unparsed.
    let (tf_grammar, tf_source, tf_session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let mut tf_model = MorphLm::synthetic(cfg, 79, Precision::I8);
    tf_model.grammar_hash = morphlm_grammar_hash(&tf_source.semantic_hash);
    tf_model.vocab_hash = morphlm_vocab_hash(&tf_grammar).expect("tf vocab hash");
    let tf_rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(tf_model))
            .expect("tf runtime")
            .with_lexicon(&tf_grammar),
    );
    tf_session.set_morphlm_of(0, tf_rt);
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let run_costs = |left: &[&str], right: &[&str]| -> Vec<(String, u64)> {
        let req: SuggestRequest = serde_json::from_value(json!({
            "word": "vom",
            "maxEdits": 1,
            "lmUnitsPerNat": 10.0,
            "contextLeft": left,
            "contextRight": right
        }))
        .unwrap();
        let ans = crate::ops::suggest::run(&tf_session, &req, &bounds).expect("suggest::run");
        ans.results[0]
            .suggestions
            .iter()
            .map(|s| (s.word.clone(), s.cost_units))
            .collect()
    };
    let costs_bare = run_costs(&["kib"], &["zod"]);
    let costs_punct = run_costs(&["„kib"], &["zod."]);
    let costs_unparsed = run_costs(&["zzzzz"], &["zzzzz"]);
    assert!(
        costs_bare.len() >= 2,
        "need >= 2 suggestions to verify relative LM shifts after cohort min_nll subtraction: {costs_bare:?}"
    );
    assert_eq!(costs_punct, costs_bare);
    assert_ne!(costs_punct, costs_unparsed);
}

#[test]
fn batch_cloze_scoring_matches_individual_and_handles_empty_oob() {
    let model = Arc::new(MorphLm::synthetic(tiny_config(), 97, Precision::I8));
    let rt = Arc::new(MorphLmRuntime::from_model(model).expect("runtime"));
    let r_a = [analysis(&[1, 2], 0, 1)];
    let r_b = [analysis(&[2, 2], 0, 2), analysis(&[3, 2], 0, 1)];
    let r_empty: [WordAnalysis; 0] = [];
    let r_oob = [analysis(&[999, 2], 0, 999)];
    let ctx_left = [analysis(&[1], 0, 1)];
    let ctx_right = [analysis(&[2], 0, 2)];
    let tokens = [
        MorphLmToken {
            readings: &ctx_left,
            is_punct: false,
        },
        MorphLmToken {
            readings: &[],
            is_punct: false,
        },
        MorphLmToken {
            readings: &ctx_right,
            is_punct: false,
        },
    ];
    let batch = rt.score_readings_batch_nll_ctx(&tokens, 1, &[&r_a, &r_b, &r_empty, &r_oob]);
    assert_eq!(batch[0], rt.score_readings_nll_ctx(&tokens, 1, &r_a));
    assert_eq!(batch[1], rt.score_readings_nll_ctx(&tokens, 1, &r_b));
    assert_eq!(batch[2], None);
    assert_eq!(batch[3], None);
    assert!(batch[0].is_some() && batch[1].is_some());
    assert!(rt
        .score_readings_batch_nll_ctx(&tokens, 1, &[&r_empty, &r_oob])
        .iter()
        .all(Option::is_none));
}

#[test]
fn two_phase_morphlm_skips_edit2_oversamples_edit1_and_respects_budget() {
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);

    // Find an Edit-1 runner-up with a distinct root_id so biasing root_b proves oversampling promotes it over base #1.
    let req_w0: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 5,
        "lmUnitsPerNat": 0.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let base_ans = crate::ops::suggest::run(&session, &req_w0, &bounds).expect("base w=0");
    let base_suggestions = &base_ans.results[0].suggestions;
    let root_id_of = |word: &str| -> Option<usize> {
        let v = session.check_word_bounded_of(0, word, &bounds);
        let r = v.structured.first()?;
        let idx = usize::try_from(r.root_morpheme_index).ok()?;
        let id = *r.morpheme_ids.get(idx)?;
        (id != u32::MAX).then_some(id as usize)
    };
    let top1_root = root_id_of(&base_suggestions[0].word).expect("base top1 root");
    let promoted_root = base_suggestions
        .iter()
        .skip(1)
        .filter(|s| s.edits == 1)
        .find_map(|s| root_id_of(&s.word).filter(|&id| id != top1_root))
        .expect("distinct edit-1 runner-up root");

    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: grammar.morphemes.len().max(promoted_root + 1).max(16),
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 101, Precision::I8);
    model.head.root_b[promoted_root] += 25.0;
    model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(&grammar),
    );
    session.set_morphlm_of(0, rt);

    // Query with Edit-1 hits at w=30 must not spill into Edit-2 and must keep w=0 completion semantics.
    let req_w30: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 5,
        "lmUnitsPerNat": 30.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let ans_w0 = crate::ops::suggest::run(&session, &req_w0, &bounds).expect("w=0");
    let ans_w30 = crate::ops::suggest::run(&session, &req_w30, &bounds).expect("w=30");
    let g0 = &ans_w0.results[0];
    let g30 = &ans_w30.results[0];
    assert!(!g0.suggestions.is_empty());
    assert!(g30.suggestions.iter().all(|s| s.edits <= 1));
    assert_eq!(g30.complete, g0.complete);
    assert!(g30.scoring_basis.morph_lm);
    assert!(!g0.scoring_basis.morph_lm);
    assert!(g30.suggestions.iter().all(|s| s.analyses.is_none()));

    // Oversampling Edit-1 lets w=30 promote a candidate outside the base top-1 pool.
    let req_top1_w0: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 1,
        "lmUnitsPerNat": 0.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let req_top1_w30: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 1,
        "lmUnitsPerNat": 30.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let top1_w0 = crate::ops::suggest::run(&session, &req_top1_w0, &bounds).expect("top1 w=0");
    let top1_w30 = crate::ops::suggest::run(&session, &req_top1_w30, &bounds).expect("top1 w=30");
    let best_in_full_w30 = &g30.suggestions[0].word;
    assert_eq!(&top1_w30.results[0].suggestions[0].word, best_in_full_w30);
    assert_ne!(
        top1_w30.results[0].suggestions[0].word,
        top1_w0.results[0].suggestions[0].word
    );
    assert!(top1_w30.results[0].suggestions.iter().all(|s| s.edits <= 1));
    assert!(!top1_w0.results[0].suggestions.is_empty());

    // Costed maxEdits=2 keeps oversampled Edit-1 hits through settle_edit1 without spilling into Edit-2.
    let cost_table = json!({
        "schema": "pangloss.costTable",
        "schemaVersion": 1,
        "id": "t",
        "version": "1",
        "source": "user",
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "sub": {"f": {"v": 0.9}, "e": {"o": 1.1}}
    });
    let req_costed_full_w30: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 5,
        "costTable": cost_table,
        "lmUnitsPerNat": 30.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let req_costed_top1_w0: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 1,
        "costTable": cost_table,
        "lmUnitsPerNat": 0.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let req_costed_top1_w30: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 2,
        "maxSuggestions": 1,
        "costTable": cost_table,
        "lmUnitsPerNat": 30.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let costed_full_w30 =
        crate::ops::suggest::run(&session, &req_costed_full_w30, &bounds).expect("costed full");
    let costed_top1_w0 =
        crate::ops::suggest::run(&session, &req_costed_top1_w0, &bounds).expect("costed top1 w=0");
    let costed_top1_w30 = crate::ops::suggest::run(&session, &req_costed_top1_w30, &bounds)
        .expect("costed top1 w=30");
    let cg30 = &costed_full_w30.results[0];
    assert!(cg30.suggestions.iter().all(|s| s.edits <= 1));
    assert!(cg30.scoring_basis.morph_lm);
    assert_eq!(
        costed_top1_w30.results[0].suggestions[0].word,
        cg30.suggestions[0].word
    );
    assert_ne!(
        costed_top1_w30.results[0].suggestions[0].word,
        costed_top1_w0.results[0].suggestions[0].word
    );

    // Zero-candidate query skips Phase 2 completely.
    let req_none: SuggestRequest = serde_json::from_value(json!({
        "word": "qqqqqqqq",
        "maxEdits": 1,
        "lmUnitsPerNat": 30.0,
        "contextLeft": ["kib"],
        "contextRight": ["zod"]
    }))
    .unwrap();
    let ans_none = crate::ops::suggest::run(&session, &req_none, &bounds).expect("no hits");
    assert!(ans_none.results[0].suggestions.is_empty());
    assert!(!ans_none.results[0].scoring_basis.morph_lm);

    // Exhausted bounds make context preparation return None instead of parsing neighbors.
    let zero_bounds = bounds.within(std::time::Duration::ZERO);
    assert!(zero_bounds.remaining_time() == Some(std::time::Duration::ZERO));
    let ans_zero = crate::ops::suggest::run(&session, &req_w30, &zero_bounds).expect("zero bound");
    assert!(!ans_zero.results[0].scoring_basis.morph_lm);
}

#[test]
fn rerank_morphlm_suggestions_respects_deadline_and_cancel_without_context() {
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: grammar.morphemes.len().max(16),
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 107, Precision::I8);
    model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(&grammar),
    );
    let scorer = WeightedLinearScorer::new(Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let signals = SignalStore::empty();
    let v = session.check_word_bounded_of(0, "kib", &bounds);
    assert_eq!(v.status, crate::verdict::Status::Accepted);
    let base_suggestions = vec![Suggestion {
        word: "kib".to_string(),
        kind: crate::ops::suggest::SuggestionKind::Edit,
        edits: 1,
        changes: Vec::new(),
        source: None,
        cost_units: 100,
        base_cost_units: 100,
        penalty_units: 0,
        search_index: 0,
        from_grammar: true,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: true,
    }];
    let readings: Vec<&[WordAnalysis]> = vec![v.structured.as_slice()];

    // Zero-remaining bound (no context) skips reranking without mutating suggestions.
    let zero_bounds = bounds.within(std::time::Duration::ZERO);
    let mut zero_sugg = base_suggestions.clone();
    assert!(!rerank_morphlm_suggestions(
        &mut zero_sugg,
        &readings,
        &scorer,
        &rt,
        30.0,
        &signals,
        &zero_bounds,
    ));
    assert_eq!(zero_sugg, base_suggestions);

    // Forced deadline (no context) skips reranking without mutating suggestions.
    let timed_bounds = bounds.within(std::time::Duration::from_secs(5));
    let mut forced_sugg = base_suggestions.clone();
    let applied = crate::bounds::with_deadline_passed(|| {
        rerank_morphlm_suggestions(
            &mut forced_sugg,
            &readings,
            &scorer,
            &rt,
            30.0,
            &signals,
            &timed_bounds,
        )
    });
    assert!(!applied);
    assert_eq!(forced_sugg, base_suggestions);

    // Cancelled token (no context) skips reranking without mutating suggestions.
    cancel.cancel();
    let mut cancelled_sugg = base_suggestions.clone();
    assert!(!rerank_morphlm_suggestions(
        &mut cancelled_sugg,
        &readings,
        &scorer,
        &rt,
        30.0,
        &signals,
        &bounds,
    ));
    assert_eq!(cancelled_sugg, base_suggestions);
}

#[test]
fn suggest_skips_uncontextual_phase2_when_budget_expired() {
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: grammar.morphemes.len().max(16),
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 109, Precision::I8);
    model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(&grammar),
    );
    session.set_morphlm_of(0, rt);

    // Without context, an expired deadline must still skip Phase 2.
    let req_noctx: SuggestRequest = serde_json::from_value(json!({
        "word": "vom",
        "maxEdits": 1,
        "maxSuggestions": 5,
        "lmUnitsPerNat": 30.0
    }))
    .unwrap();
    let zero_bounds = bounds.within(std::time::Duration::ZERO);
    let ans = crate::ops::suggest::run(&session, &req_noctx, &zero_bounds).expect("zero bound");
    assert!(!ans.results[0].scoring_basis.morph_lm);
}

#[test]
fn rerank_morphlm_suggestions_respects_server_time_and_all_none_scores() {
    let (grammar, source, session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let cancel = CancelToken::new();
    let req_limits = crate::envelope::Limits {
        time_ms: Some(0),
        ..Default::default()
    };
    let server_ceilings = crate::envelope::Limits {
        time_ms: Some(0),
        ..Default::default()
    };
    let server_zero_bounds = Bounds::new(Some(&req_limits), &server_ceilings, None, &cancel)
        .expect("bounds with server_time=0 and request timeout_ms=0");
    assert_eq!(server_zero_bounds.requested_time(), None);
    assert_eq!(
        server_zero_bounds.remaining_time(),
        Some(std::time::Duration::ZERO)
    );

    let cfg = ModelConfig {
        max_seq_len: 16,
        n_roots: grammar.morphemes.len().max(16),
        n_pos: 12,
        n_root_pos: 12,
        n_morph: 16,
        n_slot: 12,
        n_ord: 17,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 113, Precision::I8);
    model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(&grammar),
    );
    let scorer = WeightedLinearScorer::new(Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let signals = SignalStore::empty();
    let unbounded = Bounds::unbounded(&cancel);
    let v = session.check_word_bounded_of(0, "kib", &unbounded);
    assert_eq!(v.status, crate::verdict::Status::Accepted);
    let base_suggestions = vec![Suggestion {
        word: "kib".to_string(),
        kind: crate::ops::suggest::SuggestionKind::Edit,
        edits: 1,
        changes: Vec::new(),
        source: None,
        cost_units: 100,
        base_cost_units: 100,
        penalty_units: 0,
        search_index: 0,
        from_grammar: true,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: true,
    }];
    let readings: Vec<&[WordAnalysis]> = vec![v.structured.as_slice()];

    let mut sugg = base_suggestions.clone();
    assert!(!rerank_morphlm_suggestions(
        &mut sugg,
        &readings,
        &scorer,
        &rt,
        30.0,
        &signals,
        &server_zero_bounds,
    ));
    assert_eq!(sugg, base_suggestions);

    // When every score_readings_* call returns None, reranking returns false without sorting.
    let mut oob = v.structured[0].clone();
    oob.morpheme_ids = vec![999_999];
    oob.pos_id = Some(999_999);
    let oob_slice = [oob];
    let oob_readings: Vec<&[WordAnalysis]> = vec![oob_slice.as_slice(), oob_slice.as_slice()];
    let mut unsorted = vec![
        Suggestion {
            cost_units: 200,
            base_cost_units: 200,
            word: "zzz".to_string(),
            ..base_suggestions[0].clone()
        },
        Suggestion {
            cost_units: 100,
            base_cost_units: 100,
            word: "aaa".to_string(),
            ..base_suggestions[0].clone()
        },
    ];
    let before = unsorted.clone();
    assert!(!rerank_morphlm_suggestions(
        &mut unsorted,
        &oob_readings,
        &scorer,
        &rt,
        30.0,
        &signals,
        &unbounded,
    ));
    assert_eq!(unsorted, before);
}

fn reference_batch_nll_per_pos(
    model: &MorphLm,
    ctx_left: &[WordAnalysis],
    ctx_right: &[WordAnalysis],
    candidates: &[&[WordAnalysis]],
) -> Vec<Option<f64>> {
    use pg_morphlm::{Backend, ReadingInput, Workspace};

    let cfg = &model.config;
    let valid_of = |readings: &[WordAnalysis]| -> Vec<(usize, usize, usize)> {
        readings
            .iter()
            .filter_map(|r| {
                let root_id = usize::try_from(r.root_morpheme_index)
                    .ok()
                    .and_then(|idx| r.morpheme_ids.get(idx).copied())
                    .filter(|&id| id != u32::MAX)
                    .map(|id| id as usize)
                    .filter(|&id| id < cfg.n_roots)?;
                let pos_id = r
                    .pos_id
                    .map(|id| id as usize)
                    .filter(|&id| id < cfg.n_pos)?;
                let root_pos_id = if pos_id < cfg.n_root_pos { pos_id } else { 0 };
                Some((pos_id, root_id, root_pos_id))
            })
            .collect()
    };

    let left_v = valid_of(ctx_left);
    let right_v = valid_of(ctx_right);
    let left_w = 1.0f32 / (left_v.len() as f32);
    let right_w = 1.0f32 / (right_v.len() as f32);
    let left_in: Vec<ReadingInput<'_>> = left_v
        .iter()
        .map(|&(pos_id, root_id, root_pos_id)| ReadingInput {
            root_id,
            pos_id,
            root_pos_id,
            affixes: &[],
            weight: left_w,
        })
        .collect();
    let right_in: Vec<ReadingInput<'_>> = right_v
        .iter()
        .map(|&(pos_id, root_id, root_pos_id)| ReadingInput {
            root_id,
            pos_id,
            root_pos_id,
            affixes: &[],
            weight: right_w,
        })
        .collect();
    let slices: [&[ReadingInput<'_>]; 3] = [left_in.as_slice(), &[], right_in.as_slice()];
    let masked = [false, true, false];

    let mut ws = Workspace::new(cfg);
    let state = model.forward_masked_target(&slices, &masked, 1, &mut ws, Backend::Auto);
    let pos_logits = &state.pos_logits[..cfg.n_pos];
    let pos_log_z = super::morphlm::logit_log_z(pos_logits).expect("finite pos logits");

    let mut out = Vec::with_capacity(candidates.len());
    for readings in candidates {
        let mut valid: Vec<(usize, usize, usize)> = Vec::new();
        for item in valid_of(readings) {
            if !valid.iter().any(|&(p, r, _)| p == item.0 && r == item.1) {
                valid.push(item);
            }
        }
        if valid.is_empty() {
            out.push(None);
            continue;
        }
        let mut nlls = Vec::with_capacity(valid.len());
        let mut ok = true;
        for &(pos_id, root_id, _) in &valid {
            let Some(pos_nll) = super::morphlm::logit_nll_from_log_z(pos_logits, pos_log_z, pos_id)
            else {
                ok = false;
                break;
            };
            model.forward_root_logits_from_hidden(&state.hidden, pos_id, &mut ws, Backend::Auto);
            let root_logits = &ws.root_logits[..cfg.n_roots];
            let Some(root_log_z) = super::morphlm::logit_log_z(root_logits) else {
                ok = false;
                break;
            };
            let Some(root_nll) =
                super::morphlm::logit_nll_from_log_z(root_logits, root_log_z, root_id)
            else {
                ok = false;
                break;
            };
            nlls.push(pos_nll + root_nll);
        }
        out.push(
            ok.then(|| super::morphlm::combine_reading_nlls(&nlls))
                .flatten(),
        );
    }
    out
}

fn rank_order(scores: &[Option<f64>]) -> Vec<usize> {
    let mut order: Vec<usize> = scores
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.is_some().then_some(i))
        .collect();
    order.sort_by(|&a, &b| {
        scores[a]
            .unwrap()
            .total_cmp(&scores[b].unwrap())
            .then_with(|| a.cmp(&b))
    });
    order
}

#[test]
fn batched_root_logits_match_per_pos_reference_across_k_and_chunking() {
    let ctx_left = [analysis(&[1], 0, 1)];
    let ctx_right = [analysis(&[2], 0, 2)];
    let tokens = [word(&ctx_left), word(&[]), word(&ctx_right)];

    // Candidates spanning K = 1, 2, 3, and 5 distinct POS (plus duplicates and OOB).
    let c_pos1_a = [analysis(&[1], 0, 1)];
    let c_pos1_dup = [analysis(&[2], 0, 1), analysis(&[3], 0, 1)];
    let c_exact_dup = [analysis(&[2], 0, 1), analysis(&[2], 0, 1)];
    let c_pos4 = [analysis(&[4], 0, 4)];
    let c_pos6 = [analysis(&[5], 0, 6)];
    let c_pos0 = [analysis(&[6], 0, 0)];
    let c_pos2 = [analysis(&[7], 0, 2)];
    let c_multi3 = [
        analysis(&[3], 0, 5),
        analysis(&[1], 0, 1),
        analysis(&[4], 0, 4),
    ];
    let c_multi5 = [
        analysis(&[2], 0, 6),
        analysis(&[1], 0, 0),
        analysis(&[3], 0, 4),
        analysis(&[4], 0, 2),
        analysis(&[5], 0, 5),
        analysis(&[3], 0, 4), // exact (pos_id, root_id) duplicate
    ];
    let c_empty: [WordAnalysis; 0] = [];
    let c_oob_pos = [analysis(&[1], 0, 999)];
    let c_oob_root = [analysis(&[999], 0, 1)];
    let c_mixed_oob = [analysis(&[1], 0, 999), analysis(&[3], 0, 4)];

    for (precision, max_seq_len) in [
        (Precision::I8, 8usize), // K = 5 in one batch straddling 4-row tile boundary
        (Precision::I8, 4usize), // K = 5 chunked into [4 batched, 1 single-POS]
        (Precision::F32, 8usize),
    ] {
        let cfg = ModelConfig {
            max_seq_len,
            n_pos: 7,
            n_root_pos: 7,
            ..tiny_config()
        };
        let model = Arc::new(MorphLm::synthetic(cfg, 131, precision));
        let rt = Arc::new(MorphLmRuntime::from_model(Arc::clone(&model)).expect("runtime"));

        let cases: [&[&[WordAnalysis]]; 6] = [
            &[],
            &[&c_pos1_a, &c_pos1_dup, &c_exact_dup],
            &[&c_pos1_a, &c_pos4, &c_pos1_dup, &c_exact_dup],
            &[&c_pos1_a, &c_pos4, &c_pos6],
            &[&c_pos1_a, &c_pos4, &c_pos6, &c_pos0, &c_pos2],
            &[
                &c_pos1_a,
                &c_exact_dup,
                &c_empty,
                &c_oob_pos,
                &c_oob_root,
                &c_multi3,
                &c_multi5,
                &c_mixed_oob,
            ],
        ];

        for cands in cases {
            let got = rt.score_readings_batch_nll_ctx(&tokens, 1, cands);
            let want = reference_batch_nll_per_pos(&model, &ctx_left, &ctx_right, cands);
            assert_eq!(got.len(), want.len());
            for (ci, (g, w)) in got.iter().zip(want.iter()).enumerate() {
                match (g, w) {
                    (Some(gv), Some(wv)) => {
                        let diff = (gv - wv).abs();
                        assert!(
                            diff <= 1e-6,
                            "precision={precision:?} max_seq_len={max_seq_len} cand={ci}: got={gv} want={wv} diff={diff}"
                        );
                    }
                    (None, None) => {}
                    _ => panic!(
                        "precision={precision:?} max_seq_len={max_seq_len} cand={ci}: got={g:?} want={w:?}"
                    ),
                }
            }
            assert_eq!(
                rank_order(&got),
                rank_order(&want),
                "ranking mismatch precision={precision:?} max_seq_len={max_seq_len}"
            );
        }

        // Single-candidate multi-POS cloze scoring also routes through the batched helper.
        for multi in [&c_multi3[..], &c_multi5[..]] {
            let got = rt
                .score_readings_nll_ctx(&tokens, 1, multi)
                .expect("multi-POS score");
            let want = reference_batch_nll_per_pos(&model, &ctx_left, &ctx_right, &[multi])[0]
                .expect("reference multi-POS score");
            assert!(
                (got - want).abs() <= 1e-6,
                "single-cand multi-POS mismatch precision={precision:?} max_seq_len={max_seq_len}: got={got} want={want}"
            );
        }
    }
}

#[test]
fn visit_root_logits_handles_empty_duplicates_and_oob_pos() {
    use pg_morphlm::{Backend, Workspace};

    let cfg = ModelConfig {
        max_seq_len: 4,
        n_pos: 7,
        n_root_pos: 7,
        ..tiny_config()
    };
    let model = Arc::new(MorphLm::synthetic(cfg.clone(), 137, Precision::I8));
    let rt = MorphLmRuntime::from_model(Arc::clone(&model)).expect("runtime");

    // Deduplicates repeated POS tags and drops out-of-bounds POS ids while preserving order.
    let valid = vec![
        (0, 5, 1, 5),
        (1, 7, 2, 0), // OOB (>= n_pos)
        (2, 5, 3, 5), // duplicate
        (3, 2, 1, 2),
        (4, 99, 1, 0), // OOB
        (5, 0, 4, 0),
        (6, 2, 5, 2), // duplicate
        (7, 6, 1, 6),
        (8, 3, 2, 3),
    ];
    let mut distinct_pos = Vec::new();
    super::morphlm::push_distinct_pos(&mut distinct_pos, &valid, cfg.n_pos);
    assert_eq!(distinct_pos, vec![5, 2, 0, 6, 3]);

    let mut ws = Workspace::new(&cfg);
    let mut ref_ws = Workspace::new(&cfg);
    model.forward_backbone(&[1, 3], &[0, 2], &mut ws, Backend::Auto);
    let hidden = ws.x[cfg.d_model..2 * cfg.d_model].to_vec();
    model.forward_pos_logits_hidden(&hidden, &mut ws, Backend::Auto);
    let pos_logits = ws.pos_logits[..cfg.n_pos].to_vec();
    let pos_log_z = super::morphlm::logit_log_z(&pos_logits).expect("finite pos logits");

    // Empty distinct_pos invokes the callback zero times.
    let mut empty_calls = 0usize;
    rt.visit_root_logits_for_pos(&hidden, &pos_logits, pos_log_z, &[], &mut ws, |_, _| {
        empty_calls += 1;
        true
    });
    assert_eq!(empty_calls, 0);

    // K = 1, 2, 3, and 5 (straddling max_seq_len = 4 chunk boundary) match per-POS reference.
    for subset in [
        &[5usize][..],
        &[5, 2][..],
        &[5, 2, 0][..],
        &[5, 2, 0, 6, 3][..],
    ] {
        let mut seen = Vec::new();
        rt.visit_root_logits_for_pos(
            &hidden,
            &pos_logits,
            pos_log_z,
            subset,
            &mut ws,
            |pos_id, entry| {
                let (pos_nll, root_logits, root_log_z) = entry.expect("finite root logits");
                seen.push(pos_id);
                let ref_pos_nll =
                    super::morphlm::logit_nll_from_log_z(&pos_logits, pos_log_z, pos_id)
                        .expect("ref pos nll");
                assert!((pos_nll - ref_pos_nll).abs() < 1e-12);
                model.forward_root_logits_from_hidden(&hidden, pos_id, &mut ref_ws, Backend::Auto);
                let ref_root = &ref_ws.root_logits[..cfg.n_roots];
                let ref_root_log_z = super::morphlm::logit_log_z(ref_root).expect("ref root log_z");
                assert!((root_log_z - ref_root_log_z).abs() < 1e-6);
                for (a, b) in root_logits.iter().zip(ref_root.iter()) {
                    assert!((a - b).abs() <= 1e-6, "pos_id={pos_id}: got={a} ref={b}");
                }
                true
            },
        );
        assert_eq!(seen, subset);
    }

    // Unmapped POS degrades to ID_UNK (1) alongside a mapped POS (4), exercising batching (K = 2).
    use pg_grammar_model::model::SynFeatureKind;
    let (grammar, source, _session) =
        load_fixture_session("../pg-parse/tests/data/trace-family.xml");
    let (pos_label, raw_pos_id) = match grammar
        .syn_features
        .features
        .get(grammar.syn_features.pos.0 as usize)
        .map(|f| &f.kind)
    {
        Some(SynFeatureKind::Symbolic { symbols, .. }) => (symbols[0].1.clone(), 0u32),
        _ => panic!("expected symbolic pos feature"),
    };
    let mlv = crate::ranking::MorphLmVocab::from_json_bytes(
        serde_json::to_vec(&json!({
            "version": 1,
            "pos_to_id": { pos_label: 4 }
        }))
        .expect("serialize mlv")
        .as_slice(),
    )
    .expect("parse mlv");
    let mut mlv_model = MorphLm::synthetic(cfg, 139, Precision::I8);
    mlv_model.grammar_hash = morphlm_grammar_hash(&source.semantic_hash);
    mlv_model.vocab_hash = morphlm_vocab_hash(&grammar).expect("vocab hash");
    let mlv_rt = MorphLmRuntime::from_model(Arc::new(mlv_model))
        .expect("mlv runtime")
        .with_lexicon(&grammar)
        .with_vocab(&grammar, &mlv);
    let r_a = [analysis(&[0], 0, 99)]; // unmapped POS -> ID_UNK (1)
    let r_b = [analysis(&[1], 0, raw_pos_id)]; // mapped POS -> 4
    let tokens = [word(&r_b), word(&[]), word(&r_b)];
    let batch = mlv_rt.score_readings_batch_nll_ctx(&tokens, 1, &[&r_a, &r_b]);
    assert!(batch[0].is_some() && batch[1].is_some());
    assert_ne!(
        batch[0], batch[1],
        "unmapped and mapped POS must stay distinct"
    );
    assert!(
        (batch[0].unwrap() - mlv_rt.score_readings_nll_ctx(&tokens, 1, &r_a).unwrap()).abs()
            <= 1e-6
    );
    assert!(
        (batch[1].unwrap() - mlv_rt.score_readings_nll_ctx(&tokens, 1, &r_b).unwrap()).abs()
            <= 1e-6
    );
}

#[test]
fn batched_root_logits_partial_non_finite_isolates_bad_pos_and_short_circuits() {
    use pg_morphlm::{Backend, Linear, ReadingInput, Workspace};

    let cfg = ModelConfig {
        max_seq_len: 4,
        n_pos: 7,
        n_root_pos: 7,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg.clone(), 143, Precision::F32);
    // Corrupt only emb_pos row 1; context tokens use POS 0 and 2 so pos_logits stays finite.
    if let Linear::F32 { cols, weight, .. } = &mut model.emb_pos {
        let cols = *cols;
        weight[cols..2 * cols].fill(f32::NAN);
    } else {
        panic!("expected F32 emb_pos");
    }
    let model = Arc::new(model);
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::clone(&model)).expect("runtime"));

    let ctx_left = [analysis(&[1], 0, 0)];
    let ctx_right = [analysis(&[2], 0, 2)];
    let tokens = [word(&ctx_left), word(&[]), word(&ctx_right)];
    let c_bad = [analysis(&[1], 0, 1)];
    let c_ok = [analysis(&[3], 0, 4)];
    let c_mixed = [analysis(&[1], 0, 1), analysis(&[3], 0, 4)];

    let batch = rt.score_readings_batch_nll_ctx(&tokens, 1, &[&c_bad, &c_ok, &c_mixed]);
    assert_eq!(batch[0], None);
    let ok_single = rt
        .score_readings_nll_ctx(&tokens, 1, &c_ok)
        .expect("finite sibling scored");
    assert!(
        (batch[1].expect("finite sibling in batch") - ok_single).abs() <= 1e-6,
        "batch={:?} single={ok_single}",
        batch[1]
    );
    assert_eq!(batch[2], None);
    assert_eq!(rt.score_readings_nll_ctx(&tokens, 1, &c_mixed), None);

    let mut ws = Workspace::new(&cfg);
    let left_in = [ReadingInput {
        root_id: 1,
        pos_id: 0,
        root_pos_id: 0,
        affixes: &[],
        weight: 1.0,
    }];
    let right_in = [ReadingInput {
        root_id: 2,
        pos_id: 2,
        root_pos_id: 2,
        affixes: &[],
        weight: 1.0,
    }];
    let slices: [&[ReadingInput<'_>]; 3] = [&left_in, &[], &right_in];
    let state =
        model.forward_masked_target(&slices, &[false, true, false], 1, &mut ws, Backend::Auto);
    let pos_logits = &state.pos_logits[..cfg.n_pos];
    let pos_log_z = super::morphlm::logit_log_z(pos_logits).expect("finite pos logits");

    // Partial-batch continuation visits all POS rows and reports None only for corrupted POS 1.
    let mut visited = Vec::new();
    rt.visit_root_logits_for_pos(
        &state.hidden,
        pos_logits,
        pos_log_z,
        &[1, 4, 2],
        &mut ws,
        |pos_id, entry| {
            visited.push((pos_id, entry.is_some()));
            true
        },
    );
    assert_eq!(visited, vec![(1, false), (4, true), (2, true)]);

    // Returning false on None stops remaining rows in the current and subsequent chunks.
    let mut stopped = Vec::new();
    rt.visit_root_logits_for_pos(
        &state.hidden,
        pos_logits,
        pos_log_z,
        &[4, 2, 1, 5, 6],
        &mut ws,
        |pos_id, entry| {
            stopped.push((pos_id, entry.is_some()));
            entry.is_some()
        },
    );
    assert_eq!(stopped, vec![(4, true), (2, true), (1, false)]);
}

#[test]
fn rerank_morphlm_suggestions_multi_pos_matches_per_pos_scores() {
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 7,
        n_root_pos: 7,
        ..tiny_config()
    };
    let model = Arc::new(MorphLm::synthetic(cfg, 149, Precision::I8));
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::clone(&model)).expect("runtime"));
    let scorer = WeightedLinearScorer::new(Arc::clone(
        crate::suggest_weights::SuggestWeights::default_weights(),
    ));
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);

    let ctx_left = [analysis(&[1], 0, 1)];
    let ctx_right = [analysis(&[2], 0, 2)];
    let tokens = [word(&ctx_left), word(&[]), word(&ctx_right)];
    let signals = SignalStore::empty().with_context(ContextSignals {
        sentence_tokens: &tokens,
        target_idx: Some(1),
        ..Default::default()
    });

    // Five candidates spanning five distinct POS tags (K = 5 > 4-row tile boundary).
    let r0 = [analysis(&[1], 0, 0)];
    let r1 = [analysis(&[2], 0, 1)];
    let r2 = [analysis(&[3], 0, 2)];
    let r3 = [analysis(&[4], 0, 4)];
    let r4 = [analysis(&[5], 0, 6)];
    let reading_slices: Vec<&[WordAnalysis]> = vec![&r0, &r1, &r2, &r3, &r4];

    let make_sugg = |word: &str, idx: u32| Suggestion {
        word: word.to_string(),
        kind: SuggestionKind::Edit,
        edits: 1,
        changes: Vec::new(),
        source: None,
        cost_units: 100,
        base_cost_units: 100,
        penalty_units: 0,
        search_index: idx,
        from_grammar: true,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: true,
    };
    let base_suggestions = vec![
        make_sugg("w0", 0),
        make_sugg("w1", 1),
        make_sugg("w2", 2),
        make_sugg("w3", 3),
        make_sugg("w4", 4),
    ];
    let lm_units_per_nat = 30.0;

    let mut actual = base_suggestions.clone();
    assert!(rerank_morphlm_suggestions(
        &mut actual,
        &reading_slices,
        &scorer,
        &rt,
        lm_units_per_nat,
        &signals,
        &bounds,
    ));

    let ref_nlls = reference_batch_nll_per_pos(&model, &ctx_left, &ctx_right, &reading_slices);
    let min_nll = ref_nlls
        .iter()
        .filter_map(|v| *v)
        .fold(f64::INFINITY, f64::min);
    let mut expected = base_suggestions;
    for (idx, nll) in ref_nlls.into_iter().enumerate() {
        let nll = nll.expect("reference nll");
        let lm_penalty =
            ((nll - min_nll).max(0.0) * lm_units_per_nat * (crate::cost_table::UNIT as f64))
                .round()
                .min(f64::from(u32::MAX)) as u64;
        if lm_penalty == 0 {
            continue;
        }
        let s = &mut expected[idx];
        let rescored = scorer.rerank_cached_with_lm_penalty(
            &CachedSuggestFeatures {
                word: &s.word,
                kind: s.kind,
                edits: s.edits,
                base_cost_units: s.base_cost_units,
                script_swapped: !s.changes.is_empty(),
                from_grammar: s.from_grammar,
                source: s.source,
                readings: reading_slices[idx],
            },
            s.penalty_units,
            lm_penalty,
            &signals,
        );
        s.cost_units = rescored.cost_units;
        s.penalty_units = rescored.penalty_units;
    }
    scorer.sort_suggest(&mut expected);

    assert_eq!(actual, expected);
}

#[test]
fn oov_added_root_imputes_pos_plus_median_root_and_no_pos_imputes_batch_median() {
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 5,
        n_root_pos: 5,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg.clone(), 211, Precision::F32);
    // Make root 1 strongly favored, root 7 strongly disfavored, and POS 1 favored over POS 3.
    model.head.root_b[1] += 8.0;
    model.head.root_b[7] -= 8.0;
    model.head.pos_b[1] += 6.0;
    model.head.pos_b[3] -= 4.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("runtime"));
    let scorer = WeightedLinearScorer::default_scorer();
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);

    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];
    let signals = SignalStore::empty().with_context(ContextSignals {
        sentence_tokens: &tokens,
        target_idx: Some(1),
        ..Default::default()
    });

    let r_best = [analysis(&[1], 0, 1)];
    let r_worst = [analysis(&[7], 0, 3)];
    let r_added_pos1 = [analysis(&[u32::MAX], 0, 1)];
    let r_added_pos3 = [analysis(&[u32::MAX], 0, 3)];
    let r_no_pos = [analysis(&[u32::MAX], 0, 999)];

    // Added-root candidates produce finite scores and are differentiated by P(pos | ctx).
    let nlls = rt.score_readings_batch_nll_ctx(
        &tokens,
        1,
        &[&r_best, &r_worst, &r_added_pos1, &r_added_pos3, &r_no_pos],
    );
    let n_best = nlls[0].expect("best in-vocab");
    let n_worst = nlls[1].expect("worst in-vocab");
    let n_add1 = nlls[2].expect("added root pos 1");
    let n_add3 = nlls[3].expect("added root pos 3");
    assert!(n_best.is_finite() && n_worst.is_finite() && n_add1.is_finite() && n_add3.is_finite());
    assert!(
        n_best < n_add1,
        "in-vocab best ({n_best}) must beat added root pos1 ({n_add1})"
    );
    assert!(
        n_add1 < n_add3,
        "added root pos1 ({n_add1}) must beat added root pos3 ({n_add3})"
    );
    assert!(
        n_add1 < n_worst,
        "added root pos1 ({n_add1}) must beat worst tail ({n_worst})"
    );
    assert_eq!(
        nlls[4], None,
        "no in-vocab POS returns None from raw scorer"
    );

    // In rerank_morphlm_suggestions, neither added-root nor no-POS candidate gets a 0-penalty free-ride.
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
    let mut suggs = vec![
        make_sugg("no_pos", 0),
        make_sugg("added_pos3", 1),
        make_sugg("added_pos1", 2),
        make_sugg("worst_vocab", 3),
        make_sugg("best_vocab", 4),
    ];
    let readings: Vec<&[WordAnalysis]> =
        vec![&r_no_pos, &r_added_pos3, &r_added_pos1, &r_worst, &r_best];
    assert!(rerank_morphlm_suggestions(
        &mut suggs, &readings, &scorer, &rt, 30.0, &signals, &bounds,
    ));
    assert_eq!(suggs[0].word, "best_vocab");
    assert_eq!(suggs[0].penalty_units, 0, "cohort min gets 0 delta penalty");
    let no_pos_sugg = suggs.iter().find(|s| s.word == "no_pos").unwrap();
    let add1_sugg = suggs.iter().find(|s| s.word == "added_pos1").unwrap();
    let add3_sugg = suggs.iter().find(|s| s.word == "added_pos3").unwrap();
    assert!(
        no_pos_sugg.penalty_units > 0,
        "no-POS candidate must not free-ride at 0"
    );
    assert!(
        add1_sugg.penalty_units > 0,
        "added-root candidate must not free-ride at 0"
    );
    assert!(
        add1_sugg.cost_units < add3_sugg.cost_units,
        "POS must differentiate added roots"
    );

    // Empty/degenerate root_logits falls back to finite MAX_OOV_ROOT_NLL.
    let fb = super::morphlm::median_root_nll(&[], 1.0, 1.0);
    assert!(fb.is_finite() && fb > 0.0);
    let fb_nan = super::morphlm::median_root_nll(&[f32::NAN], f64::NAN, 1.0);
    assert!(fb_nan.is_finite() && fb_nan > 0.0);
}

#[test]
fn max_cost_does_not_collapse_morphlm_reranking() {
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 223, Precision::F32);
    model.head.root_b[1] += 6.0;
    model.head.root_b[2] += 2.0;
    model.head.root_b[3] -= 4.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("runtime"));
    let scorer = WeightedLinearScorer::default_scorer();
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);

    let r1 = [analysis(&[1], 0, 1)];
    let r2 = [analysis(&[2], 0, 1)];
    let r3 = [analysis(&[3], 0, 1)];
    let readings: Vec<&[WordAnalysis]> = vec![&r3, &r2, &r1];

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

    for max_cost in [Some(1_500u64), Some(2_000u64), None] {
        let signals = SignalStore::empty().with_max_cost_units(max_cost);
        let mut suggs = vec![make_sugg("r3", 0), make_sugg("r2", 1), make_sugg("r1", 2)];
        assert!(rerank_morphlm_suggestions(
            &mut suggs, &readings, &scorer, &rt, 30.0, &signals, &bounds,
        ));
        let order: Vec<&str> = suggs.iter().map(|s| s.word.as_str()).collect();
        assert_eq!(order, vec!["r1", "r2", "r3"], "max_cost={max_cost:?}");
        assert!(
            suggs[0].cost_units < suggs[1].cost_units && suggs[1].cost_units < suggs[2].cost_units,
            "costs must not collapse under max_cost={max_cost:?}: {suggs:?}"
        );
    }

    // MorphLmScorer::score_suggest also preserves ordering under max_cost = Some(1_500).
    let lm_scorer = MorphLmScorer::new(scorer, rt).with_lm_units_per_nat(30.0);
    let clamped = SignalStore::empty().with_max_cost_units(Some(1_500));
    let score_of = |w: &str, r: &[WordAnalysis]| {
        lm_scorer.score_suggest(
            &SuggestFeatures {
                word: w,
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: 1_000,
                script_swapped: false,
                origin: CandidateOrigin::Grammar,
                readings: r,
            },
            &clamped,
        )
    };
    let s1 = score_of("r1", &r1);
    let s2 = score_of("r2", &r2);
    let s3 = score_of("r3", &r3);
    assert!(
        s1.cost_units < s2.cost_units && s2.cost_units < s3.cost_units,
        "score_suggest collapsed: s1={s1:?} s2={s2:?} s3={s3:?}"
    );
}

#[test]
fn ambiguous_readings_combine_via_neg_logsumexp() {
    let single = super::morphlm::combine_reading_nlls(&[4.25]).expect("single");
    assert_eq!(single, 4.25);

    let skewed = super::morphlm::combine_reading_nlls(&[1.0, 12.0]).expect("skewed");
    let balanced = super::morphlm::combine_reading_nlls(&[3.0, 3.0]).expect("balanced");
    assert!(
        (skewed - 1.0).abs() < 1e-3,
        "expected ~1.0 nat, got {skewed}"
    );
    assert!(
        skewed < balanced,
        "skewed [1.0, 12.0] ({skewed}) must beat balanced [3.0, 3.0] ({balanced})"
    );
    assert_eq!(super::morphlm::combine_reading_nlls(&[0.0, 0.0]), Some(0.0));
    assert_eq!(super::morphlm::combine_reading_nlls(&[]), None);
    assert_eq!(super::morphlm::combine_reading_nlls(&[1.0, f64::NAN]), None);

    // End-to-end check: a word with [good, rare] readings beats [mid, mid] under MorphLmRuntime.
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 227, Precision::F32);
    model.head.root_b[1] += 10.0; // very likely
    model.head.root_b[2] += 4.0; // moderate
    model.head.root_b[3] += 4.0; // moderate
    model.head.root_b[7] -= 10.0; // very rare
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("runtime"));
    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];
    let c_skewed = [analysis(&[1], 0, 1), analysis(&[7], 0, 1)];
    let c_balanced = [analysis(&[2], 0, 1), analysis(&[3], 0, 1)];
    let scores = rt.score_readings_batch_nll_ctx(&tokens, 1, &[&c_skewed, &c_balanced]);
    let s_skewed = scores[0].expect("skewed");
    let s_balanced = scores[1].expect("balanced");
    assert!(
        s_skewed < s_balanced,
        "end-to-end -logsumexp skewed={s_skewed} must beat balanced={s_balanced}"
    );
}

#[test]
fn morphlm_scorer_max_frequency_swing_is_finite_and_bounded() {
    let model = Arc::new(MorphLm::synthetic(tiny_config(), 229, Precision::I8));
    let rt = Arc::new(MorphLmRuntime::from_model(model).expect("runtime"));
    let base = WeightedLinearScorer::default_scorer();
    let empty = SignalStore::empty();

    let zero_w = MorphLmScorer::new(base.clone(), Arc::clone(&rt)).with_lm_units_per_nat(0.0);
    assert_eq!(zero_w.max_frequency_swing(&empty), 0.0);
    assert_eq!(zero_w.max_prior_bonus(&empty), 0.0);

    let pos_w = MorphLmScorer::new(base, rt).with_lm_units_per_nat(30.0);
    let swing = pos_w.max_frequency_swing(&empty);
    assert!(
        swing.is_finite() && swing > 0.0,
        "expected finite > 0, got {swing}"
    );
    let expected = (super::morphlm::MAX_LM_NATS * 30.0 * (crate::cost_table::UNIT as f64))
        .ceil()
        .min(f64::from(u32::MAX));
    assert_eq!(swing, expected);
    assert!(pos_w.max_prior_bonus(&empty).is_finite());
}

#[test]
fn duplicate_pos_root_readings_do_not_inflate_logsumexp() {
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let model = Arc::new(MorphLm::synthetic(cfg, 233, Precision::F32));
    let rt = Arc::new(MorphLmRuntime::from_model(model).expect("runtime"));
    let ctx_left = [analysis(&[1], 0, 1)];
    let tokens = [word(&ctx_left), word(&[])];

    // Three readings with the same (pos_id=1, root_id=2) across different affix shapes.
    let single = [analysis(&[2], 0, 1)];
    let dup_affixes = [
        analysis(&[2], 0, 1),
        analysis(&[5, 2], 1, 1),
        analysis(&[2, 6], 0, 1),
    ];
    let distinct = [analysis(&[2], 0, 1), analysis(&[3], 0, 1)];

    let scores = rt.score_readings_batch_nll_ctx(&tokens, 1, &[&single, &dup_affixes, &distinct]);
    let s_single = scores[0].expect("single");
    let s_dup = scores[1].expect("dup");
    let s_distinct = scores[2].expect("distinct");
    assert_eq!(
        s_single, s_dup,
        "duplicate (pos_id, root_id) readings must not gain a spurious ln(k) bonus"
    );
    assert_eq!(
        rt.score_readings_nll_ctx(&tokens, 1, &dup_affixes),
        Some(s_single)
    );
    assert!(
        s_distinct < s_single,
        "distinct (pos_id, root_id) readings must still marginalize via -logsumexp"
    );
}

#[test]
fn empty_readings_grammar_candidate_imputes_median_and_median_root_skips_special_ids() {
    // 1. `median_root_nll` skips special ids 0..=3 (set to extremes) when len > 4.
    let odd_logits = [100.0f32, 100.0, 100.0, 100.0, 1.0, 5.0, 3.0];
    let med_odd = super::morphlm::median_root_nll(&odd_logits, 10.0, 1.0);
    assert!((med_odd - (10.0 - 3.0)).abs() < 1e-12, "got {med_odd}");

    let even_logits = [-100.0f32, -100.0, -100.0, -100.0, 1.0, 7.0, 3.0, 5.0];
    let med_even = super::morphlm::median_root_nll(&even_logits, 10.0, 1.0);
    assert!((med_even - (10.0 - 4.0)).abs() < 1e-12, "got {med_even}");

    // Short vocab (len <= 4) uses all finite entries instead of returning empty.
    let short_logits = [1.0f32, 3.0, 5.0];
    let med_short = super::morphlm::median_root_nll(&short_logits, 10.0, 1.0);
    assert!((med_short - (10.0 - 3.0)).abs() < 1e-12, "got {med_short}");

    // 2. Grammar candidate with empty readings slice stays eligible and gets batch median penalty.
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 239, Precision::F32);
    model.head.root_b[4] += 6.0;
    model.head.root_b[5] -= 6.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("runtime"));
    let scorer = WeightedLinearScorer::default_scorer();
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let signals = SignalStore::empty();

    let r_best = [analysis(&[4], 0, 1)];
    let r_worst = [analysis(&[5], 0, 1)];
    let empty_r: [WordAnalysis; 0] = [];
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
    let mut suggs = vec![
        make_sugg("empty_readings", 0),
        make_sugg("worst", 1),
        make_sugg("best", 2),
    ];
    let readings: Vec<&[WordAnalysis]> = vec![&empty_r, &r_worst, &r_best];
    assert!(rerank_morphlm_suggestions(
        &mut suggs, &readings, &scorer, &rt, 30.0, &signals, &bounds,
    ));
    let order: Vec<&str> = suggs.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(order, vec!["best", "empty_readings", "worst"]);
    assert_eq!(suggs[0].penalty_units, 0);
    assert!(
        suggs[1].penalty_units > 0 && suggs[1].penalty_units < suggs[2].penalty_units,
        "empty-readings candidate must sit at cohort median, got {suggs:?}"
    );
}

#[test]
fn morphlm_rescore_clamps_trng_only_and_keeps_lm_monotonic() {
    let cfg = ModelConfig {
        max_seq_len: 8,
        n_pos: 4,
        n_root_pos: 4,
        n_roots: 8,
        ..tiny_config()
    };
    let mut model = MorphLm::synthetic(cfg, 241, Precision::F32);
    model.head.root_b[1] += 4.0;
    model.head.root_b[2] -= 4.0;
    let rt = Arc::new(MorphLmRuntime::from_model(Arc::new(model)).expect("runtime"));
    let base = WeightedLinearScorer::default_scorer();
    let lm_scorer = MorphLmScorer::new(base.clone(), rt).with_lm_units_per_nat(30.0);
    let signals = SignalStore::empty().with_max_cost_units(Some(1_500));

    let r1 = [analysis(&[1], 0, 1)];
    let r2 = [analysis(&[2], 0, 1)];
    fn feat<'a>(w: &'a str, r: &'a [WordAnalysis]) -> SuggestFeatures<'a> {
        SuggestFeatures {
            word: w,
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 1_000,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: r,
        }
    }

    // With huge TRNG penalty (e.g. 5_000) above max_cost (1_500), TRNG is clamped to 1_500 while LM adds unclamped.
    let s1 = lm_scorer.score_suggest(&feat("w1", &r1), &signals);
    let s2 = lm_scorer.score_suggest(&feat("w2", &r2), &signals);
    let res1 = lm_scorer.rescore_suggest_with_penalty(
        &feat("w1", &r1),
        s1.penalty_units + 5_000,
        &signals,
    );
    let res2 = lm_scorer.rescore_suggest_with_penalty(
        &feat("w2", &r2),
        s2.penalty_units + 5_000,
        &signals,
    );

    // Base clamped cost is 1_500; LM delta matches score_suggest's LM penalty exactly.
    assert_eq!(res1.cost_units, 1_500 + s1.penalty_units);
    assert_eq!(res2.cost_units, 1_500 + s2.penalty_units);
    assert!(
        res1.cost_units < res2.cost_units,
        "LM ordering must stay intact when TRNG hits maxCost ceiling"
    );
    // Exact round-trip with score_suggest penalty remains identical.
    assert_eq!(
        lm_scorer.rescore_suggest_with_penalty(&feat("w1", &r1), s1.penalty_units, &signals),
        s1
    );
}
