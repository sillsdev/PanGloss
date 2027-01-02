//! Unit tests proving exact score/tie-break parity and custom [`CandidateScorer`] swapability.

use std::collections::HashMap;
use std::sync::Arc;

use pg_parse::{EngineConfig, SettleRank};
use serde_json::json;

use super::*;
use crate::bounds::Bounds;
use crate::cost_table::UNIT;
use crate::morpheme_stats::{blended_penalty, count_texts, Training};
use crate::ops::stems::{self, StemsBody, StemsRequest};
use crate::ops::suggest::{self, SuggestRequest, SuggestWeightsUsed, Suggestion, SuggestionKind};
use crate::suggest_weights::SuggestWeights;
use crate::{CallCtx, CancelToken, Request, Session, Source};

const DIACRITIC_XML: &str = include_str!("../../tests/data/suggest-diacritic.xml");
const STEMS_GUESS_XML: &str = include_str!("../../tests/data/stems-guess.xml");
const DEFAULT_TOML: &str = include_str!("../../weights/default.toml");

fn suggestion_stub(
    word: &str,
    kind: SuggestionKind,
    edits: u8,
    cost_units: u64,
    idx: u32,
) -> Suggestion {
    Suggestion {
        word: word.to_string(),
        kind,
        edits,
        changes: Vec::new(),
        source: None,
        cost_units,
        base_cost_units: cost_units,
        penalty_units: 0,
        search_index: idx,
        from_grammar: true,
        from_override: false,
        log_prob: None,
        analyses: None,
        has_verdict: false,
    }
}

#[test]
fn default_scorer_matches_default_toml_formula_for_every_kind_tier_vouch_and_clamp() {
    let weights = SuggestWeights::default_weights();
    let scorer = WeightedLinearScorer::default_scorer();
    let empty = SignalStore::empty();

    let policy = scorer.suggest_policy(&empty);
    assert!(policy.stages_strictly_ordered);
    assert!(!policy.has_dynamic_signals);
    assert_eq!(policy.stage_floors, weights.stage_floors(UNIT));
    assert_eq!(scorer.weights_used(), weights.used());
    assert!(scorer.uses_document());
    assert!(!scorer.uses_word_shape_document());
    assert!(scorer.uses_doc_word_counts());
    assert!(scorer.uses_word_shape_signals());
    assert!(!scorer.wants_document_class_probabilities());
    assert_eq!(scorer.flat_edit_costs(), None);

    let zero_freq_toml = DEFAULT_TOML.replace("units_per_nat = 0.033", "units_per_nat = 0.0");
    let zero_freq_scorer = WeightedLinearScorer::new(Arc::new(
        SuggestWeights::from_text(&zero_freq_toml).unwrap(),
    ));
    assert!(!zero_freq_scorer.uses_word_shape_signals());
    assert_eq!(scorer.cheapest_flat_edit(), weights.cheapest_flat_edit());
    assert!(empty.cost_table().is_none());

    for kind in [
        SuggestionKind::Script,
        SuggestionKind::Case,
        SuggestionKind::Diacritic,
        SuggestionKind::Edit,
    ] {
        for edits in 0..=2u8 {
            for raw in [0u64, UNIT / 2, UNIT, 2 * UNIT] {
                for swapped in [false, true] {
                    let expected_base = weights.score(kind, edits, raw, swapped);
                    let got = scorer.score_suggest(
                        &SuggestFeatures {
                            word: "fom",
                            kind,
                            edits,
                            raw_edit_cost_units: raw,
                            script_swapped: swapped,
                            origin: CandidateOrigin::Grammar,
                            readings: &[],
                        },
                        &empty,
                    );
                    assert_eq!(got.base_cost_units, expected_base);
                    assert_eq!(got.penalty_units, 0);
                    assert_eq!(got.cost_units, expected_base);

                    // Verify clamping with max_cost and penalty preservation.
                    let clamped_signals = SignalStore::empty().with_max_cost_units(Some(UNIT));
                    let rescored = scorer.rescore_suggest_with_penalty(
                        &SuggestFeatures {
                            word: "fom",
                            kind,
                            edits,
                            raw_edit_cost_units: raw,
                            script_swapped: swapped,
                            origin: CandidateOrigin::Grammar,
                            readings: &[],
                        },
                        750,
                        &clamped_signals,
                    );
                    assert_eq!(rescored.base_cost_units, expected_base);
                    assert_eq!(rescored.penalty_units, 750);
                    assert_eq!(
                        rescored.cost_units,
                        weights.clamp_penalty(expected_base, kind, edits, Some(UNIT), swapped, 750)
                    );
                }
            }
        }
    }

    for source in [Source::Wordlist, Source::Fieldworks] {
        for (kind, edits) in [
            (SuggestionKind::Case, 0),
            (SuggestionKind::Diacritic, 0),
            (SuggestionKind::Edit, 1),
            (SuggestionKind::Edit, 2),
        ] {
            let expected = weights.vouched(kind, edits);
            let got = scorer.score_suggest(
                &SuggestFeatures {
                    word: "Vom",
                    kind,
                    edits,
                    raw_edit_cost_units: 999,
                    script_swapped: false,
                    origin: CandidateOrigin::Vouched(source),
                    readings: &[],
                },
                &empty,
            );
            assert_eq!(
                got,
                SuggestScore {
                    cost_units: expected,
                    base_cost_units: expected,
                    penalty_units: 0,
                    log_prob: None,
                }
            );
        }
    }

    // `sort_suggest` preserves `search_index` on ties; `sort_costed_edit1` breaks ties by NFD word.
    let mut items = vec![
        suggestion_stub("zeta", SuggestionKind::Edit, 1, 1000, 0),
        suggestion_stub("alpha", SuggestionKind::Edit, 1, 1000, 1),
        suggestion_stub("beta", SuggestionKind::Case, 0, 0, 2),
    ];
    scorer.sort_suggest(&mut items);
    let order: Vec<&str> = items.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(order, ["beta", "zeta", "alpha"]);

    scorer.sort_costed_edit1(&mut items);
    let costed_order: Vec<&str> = items.iter().map(|s| s.word.as_str()).collect();
    assert_eq!(costed_order, ["beta", "alpha", "zeta"]);
}

#[test]
fn default_scorer_matches_blended_penalty_and_rerank_parity() {
    let session =
        Session::open_hc_xml(DIACRITIC_XML, EngineConfig::cli().with_work_cap(5_000_000)).unwrap();
    let texts: Vec<&[u8]> = ["fom", "fom", "fom", "vem"]
        .into_iter()
        .map(str::as_bytes)
        .collect();
    let stats = count_texts(&session, texts, 1).unwrap();
    let training = Training::load(&session, &stats).unwrap();

    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let doc_req = Request::from_value(json!({
        "id": "doc",
        "op": "documentStats",
        "documentId": "d1",
        "replace": "vem vemid vemut",
    }))
    .unwrap();
    crate::handle(&session, doc_req, &ctx);

    let custom_toml = DEFAULT_TOML
        .replace("document_weight = 0.0", "document_weight = 0.5")
        .replace("units_per_nat = 0.033", "units_per_nat = 0.5");
    let weights = Arc::new(SuggestWeights::from_text(&custom_toml).unwrap());
    let scorer = WeightedLinearScorer::new(Arc::clone(&weights));

    let snap = {
        let mut docs = session.documents().lock().unwrap();
        docs.rank_snapshot(
            "d1",
            &session,
            scorer.uses_word_shape_document(),
            scorer.uses_doc_word_counts(),
        )
        .unwrap()
    };
    let doc_shape = snap.live_shape.expect("live document shape built");
    let bounds = Bounds::unbounded(&cancel);
    let signals = suggest_signals(
        &session,
        0,
        &bounds,
        Some(&training),
        Some(&doc_shape),
        None,
        None,
        None,
        None,
        Some(UNIT),
        scorer.cheapest_flat_edit(),
    );

    let policy = scorer.suggest_policy(&signals);
    assert!(policy.has_dynamic_signals);
    assert!(!policy.stages_strictly_ordered);

    let added = training.mapper().added_roots(&session);
    for candidate in ["fom", "vem"] {
        let verdict = session.check_word(candidate, &ctx);
        let expected_penalty = blended_penalty(
            training.mapper(),
            Some(training.shape()),
            Some(doc_shape.shape()),
            verdict.structured.iter().filter(|a| !a.guessed),
            &added,
            &weights.frequency,
        );
        let expected_base = weights.score(SuggestionKind::Edit, 1, UNIT, false);
        let expected_cost = weights.clamp_penalty(
            expected_base,
            SuggestionKind::Edit,
            1,
            Some(UNIT),
            false,
            expected_penalty,
        );

        let scored = scorer.score_suggest(
            &SuggestFeatures {
                word: candidate,
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: UNIT,
                script_swapped: false,
                origin: CandidateOrigin::Grammar,
                readings: &verdict.structured,
            },
            &signals,
        );
        assert_eq!(scored.base_cost_units, expected_base);
        assert_eq!(scored.penalty_units, expected_penalty);
        assert_eq!(scored.cost_units, expected_cost);

        let reranked = scorer.rerank_cached_suggest(
            &CachedSuggestFeatures {
                word: candidate,
                kind: SuggestionKind::Edit,
                edits: 1,
                base_cost_units: expected_base,
                script_swapped: false,
                from_grammar: true,
                source: None,
                readings: &verdict.structured,
            },
            &signals,
        );
        assert_eq!(reranked, scored);
    }
}

#[test]
fn default_scorer_matches_stems_formula_and_tie_breaks() {
    let grammar = Arc::new(pg_grammar::load(STEMS_GUESS_XML).unwrap());
    let session = Session::open(
        grammar,
        crate::GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        crate::LoadReport::default(),
    );
    let lexicon = session.lexicon().unwrap();
    let signatures = lexicon.catalog().signatures();
    assert_eq!(signatures.len(), 2);

    let mut doc_probs = HashMap::new();
    doc_probs.insert(signatures[0].id.as_str().to_string(), 0.1);
    doc_probs.insert(signatures[1].id.as_str().to_string(), 0.9);

    for doc_weight in [0.0, 0.5, 1.0] {
        let weights = Arc::clone(SuggestWeights::default_weights());
        let scorer = WeightedLinearScorer::with_stem_document_weight(weights, doc_weight);
        let signals = stems_signals(lexicon, Some(&doc_probs), None, None);
        let stem_scorer = scorer.prepare_stems(&signals);
        let settle = SettleAdapter::new(stem_scorer.as_ref(), "da");

        let shape = lexicon.stem_shape();
        let w = &super::weighted_linear::StemWeights::FIXED;
        let total: f64 = signatures.iter().map(|s| s.entry_count as f64).sum();
        let spread = 0.5 * signatures.len() as f64;
        let roots = shape.roots() as f64;
        let earned = roots / (roots + w.shape_half_roots);
        let morpheme_w = w.morpheme + w.few_roots_morpheme * (1.0 - earned).powi(2);
        let shape_w = w.shape * earned;

        for sig in signatures {
            let p_base = (sig.entry_count as f64 + 0.5) / (total + spread);
            let p = if doc_weight > 0.0 {
                (1.0 - doc_weight) * p_base + doc_weight * doc_probs[sig.id.as_str()]
            } else {
                p_base
            };
            let class_cost = -p.ln();
            let expected_score =
                morpheme_w * 1.0 + w.class * class_cost + shape_w * shape.cost("da") + w.whole_word;
            let got_score = settle.score("da", &format!("wild:{}", sig.id.as_str()), &[u32::MAX]);
            assert!(
                (got_score - expected_score).abs() < 1e-12,
                "doc_weight={doc_weight} got={got_score} want={expected_score}"
            );

            let stem_cost = shape.cost("d");
            let expected_order = morpheme_w * 2.0
                + w.class * class_cost
                + shape_w * (w.order_shape * stem_cost + w.order_per_char * stem_cost);
            let got_order = settle.order("d", &format!("wild:{}", sig.id.as_str()), 2);
            assert!((got_order - expected_order).abs() < 1e-12);
            let got_two_morph_score =
                settle.score("d", &format!("wild:{}", sig.id.as_str()), &[u32::MAX, 0]);
            assert!(settle.lower_bound(1) <= got_score + 1e-12);
            assert!(settle.lower_bound(2) <= got_two_morph_score + 1e-12);
            assert!(settle.order_bound(2) <= got_order + 1e-12);
        }

        // Deterministic tie-breaking: score first, then class_id, then stem.
        assert_eq!(
            stem_scorer.cmp_rows((1.0, "sig_a", "z"), (1.0, "sig_b", "a")),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            stem_scorer.cmp_rows((1.0, "sig_a", "a"), (1.0, "sig_a", "b")),
            std::cmp::Ordering::Less
        );
    }
}

/// Prototype scorer rewarding live open-document probabilities and left-context prediction priors.
struct DocumentBoostedScorer {
    preferred_word_for_context: &'static str,
}

impl CandidateScorer for DocumentBoostedScorer {
    fn weights_used(&self) -> SuggestWeightsUsed {
        SuggestWeightsUsed {
            language: "custom-doc-boost".to_string(),
            sha: "0".repeat(64),
        }
    }

    fn uses_document(&self) -> bool {
        true
    }

    fn wants_document_class_probabilities(&self) -> bool {
        true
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
        let base = u64::from(features.edits) * UNIT;
        // Strongly reward candidates attested in the live open document (lower cost_units).
        let doc_prob = signals
            .word_probabilities(features.readings)
            .and_then(|(_, p_doc)| p_doc)
            .unwrap_or(0.0);
        let boost = (doc_prob * 500.0).round().min(base as f64) as u64;
        SuggestScore {
            cost_units: base.saturating_sub(boost),
            base_cost_units: base,
            penalty_units: 0,
            log_prob: None,
        }
    }

    fn rescore_suggest_with_penalty(
        &self,
        features: &SuggestFeatures<'_>,
        penalty_units: u64,
        _signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let base = features.raw_edit_cost_units;
        SuggestScore {
            cost_units: base.saturating_add(penalty_units),
            base_cost_units: base,
            penalty_units,
            log_prob: None,
        }
    }

    fn rerank_cached_suggest(
        &self,
        cached: &CachedSuggestFeatures<'_>,
        signals: &SignalStore<'_>,
    ) -> SuggestScore {
        let doc_prob = signals
            .word_probabilities(cached.readings)
            .and_then(|(_, p_doc)| p_doc)
            .unwrap_or(0.0);
        let boost = (doc_prob * 500.0)
            .round()
            .min(cached.base_cost_units as f64) as u64;
        SuggestScore {
            cost_units: cached.base_cost_units.saturating_sub(boost),
            base_cost_units: cached.base_cost_units,
            penalty_units: 0,
            log_prob: None,
        }
    }

    fn prepare_stems<'a>(&'a self, signals: &'a SignalStore<'a>) -> Box<dyn StemScorer + 'a> {
        Box::new(DocPriorityStemScorer {
            _owner: self,
            doc_probs: signals.doc_class_probs(),
        })
    }

    fn score_predict(&self, features: &PredictFeatures<'_>, signals: &SignalStore<'_>) -> u64 {
        let context_bonus = if signals
            .context()
            .left_context
            .last()
            .copied()
            .is_some_and(|prev| prev == "prefix-trigger")
            && features.word == self.preferred_word_for_context
        {
            400
        } else {
            signals
                .context()
                .extra
                .and_then(|src| src.feature(features.word))
                .map_or(0, |score| score.round() as u64)
        };
        features.model_cost_units.saturating_sub(context_bonus)
    }
}

struct DocPriorityStemScorer<'a> {
    _owner: &'a DocumentBoostedScorer,
    doc_probs: Option<&'a HashMap<String, f64>>,
}

impl StemScorer for DocPriorityStemScorer<'_> {
    fn score_row(&self, features: &StemFeatures<'_>) -> f64 {
        let p_doc = self
            .doc_probs
            .and_then(|probs| probs.get(features.class_id).copied())
            .unwrap_or(0.0);
        features.morphemes as f64 * 10.0 - p_doc * 50.0
    }

    fn order_row(&self, features: &StemFeatures<'_>) -> f64 {
        self.score_row(features)
    }

    fn order_bound(&self, floor_morphemes: usize) -> f64 {
        floor_morphemes as f64 * 10.0 - 50.0
    }

    fn lower_bound(&self, floor_morphemes: usize) -> f64 {
        floor_morphemes as f64 * 10.0 - 50.0
    }
}

struct StaticContextSource(HashMap<String, f64>);

impl ContextSignalSource for StaticContextSource {
    fn feature(&self, key: &str) -> Option<f64> {
        self.0.get(key).copied()
    }
}

#[test]
fn custom_scorer_swaps_suggest_stems_and_predict_without_touching_ops_or_session() {
    let custom_scorer = DocumentBoostedScorer {
        preferred_word_for_context: "fomes",
    };

    // 1. `suggest` swapability: live document has `vem` while training favors `fom`.
    let session =
        Session::open_hc_xml(DIACRITIC_XML, EngineConfig::cli().with_work_cap(5_000_000)).unwrap();
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let stats = count_texts(
        &session,
        ["fom", "fom", "fom", "fom", "vem"]
            .into_iter()
            .map(str::as_bytes),
        1,
    )
    .unwrap();
    let training = Training::load(&session, &stats).unwrap();
    let doc_req = Request::from_value(json!({
        "id": "d",
        "op": "documentStats",
        "documentId": "doc1",
        "replace": "vem vemid vemut vemon",
    }))
    .unwrap();
    crate::handle(&session, doc_req, &ctx);
    let snap = {
        let mut docs = session.documents().lock().unwrap();
        docs.rank_snapshot("doc1", &session, true, false).unwrap()
    };
    let doc_shape = snap.live_shape.expect("live doc shape");
    let bounds = Bounds::unbounded(&cancel);
    let mut req: SuggestRequest =
        serde_json::from_value(json!({"word": "vom", "maxEdits": 1})).unwrap();
    // `run_grammar_with_scorer` reads `request.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)` even when `bounds` is unbounded.
    req.timeout_ms = Some(365 * 24 * 60 * 60 * 1_000);

    let default_group = suggest::run_grammar_with_scorer(
        &session,
        0,
        &req,
        &bounds,
        Some(&training),
        Some(&doc_shape),
        &WeightedLinearScorer::default_scorer(),
    )
    .unwrap();
    assert_eq!(default_group.suggestions[0].word, "fom");

    let custom_group = suggest::run_grammar_with_scorer(
        &session,
        0,
        &req,
        &bounds,
        Some(&training),
        Some(&doc_shape),
        &custom_scorer,
    )
    .unwrap();
    assert_eq!(custom_group.weights.language, "custom-doc-boost");
    assert_eq!(custom_group.suggestions[0].word, "vem");
    assert!(custom_group.suggestions[0].cost_units < custom_group.suggestions[1].cost_units);

    // 2. `stems` swapability: live document counts flip class order through `run_slot_with_scorer`.
    let stems_grammar = Arc::new(pg_grammar::load(STEMS_GUESS_XML).unwrap());
    let stems_session = Session::open(
        stems_grammar,
        crate::GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        crate::LoadReport::default(),
    );
    let mut stems_req: StemsRequest = serde_json::from_value(json!({"words": ["da"]})).unwrap();
    stems_req.timeout_ms = Some(365 * 24 * 60 * 60 * 1_000);
    let base_body = stems::run_slot_with_scorer(
        &stems_session,
        0,
        &stems_req,
        &bounds,
        &WeightedLinearScorer::default_scorer(),
    )
    .unwrap();
    let classes_of = |body: StemsBody| -> Vec<String> {
        let StemsBody::Proposals(batch) = body else {
            panic!("expected proposals");
        };
        batch.results[0].choices[0]
            .classes
            .iter()
            .map(|c| c.signature.pos.as_ref().unwrap().label.clone())
            .collect()
    };
    let base_classes = classes_of(base_body);
    let second_pos = base_classes[1].clone();
    let doc_text = if second_pos == "N" { "ga gad" } else { "gd" };
    let ds_req = Request::from_value(json!({
        "id": "ds",
        "op": "documentStats",
        "documentId": "stems-doc",
        "replace": doc_text,
    }))
    .unwrap();
    crate::handle(&stems_session, ds_req, &ctx);

    let mut stems_doc_req: StemsRequest =
        serde_json::from_value(json!({"words": ["da"], "documentId": "stems-doc"})).unwrap();
    stems_doc_req.timeout_ms = Some(365 * 24 * 60 * 60 * 1_000);
    let custom_body =
        stems::run_slot_with_scorer(&stems_session, 0, &stems_doc_req, &bounds, &custom_scorer)
            .unwrap();
    let custom_classes = classes_of(custom_body);
    assert_eq!(custom_classes[0], second_pos);

    // 3. `predict` swapability: context hook reorders prefix completions cleanly.
    let extra = StaticContextSource(HashMap::from([("fomid".to_string(), 100.0)]));
    let left = ["prefix-trigger"];
    let pred_signals = SignalStore::empty().with_context(ContextSignals {
        left_context: &left,
        prefix: Some("fom"),
        priors: None,
        extra: Some(&extra),
        ..ContextSignals::default()
    });
    let mut predictions = [
        (
            "fomid",
            custom_scorer.score_predict(
                &PredictFeatures {
                    word: "fomid",
                    prefix: "fom",
                    readings: &[],
                    model_cost_units: 1000,
                },
                &pred_signals,
            ),
        ),
        (
            "fomes",
            custom_scorer.score_predict(
                &PredictFeatures {
                    word: "fomes",
                    prefix: "fom",
                    readings: &[],
                    model_cost_units: 1100,
                },
                &pred_signals,
            ),
        ),
    ];
    predictions.sort_by_key(|(_, cost)| *cost);
    assert_eq!(predictions[0].0, "fomes");
    assert_eq!(predictions[0].1, 700);
    assert_eq!(predictions[1].0, "fomid");
    assert_eq!(predictions[1].1, 900);
}

#[test]
fn surface_word_weights_activate_by_default_and_rank_attested_and_doc_words_monotonically() {
    let attested = SurfaceWordCounts::from_entries([("fom", 1u32), ("foma", 10u32)]);
    let doc_words = SurfaceWordCounts::from_entries([("vem", 1u32), ("vema", 10u32)]);
    let populated = SignalStore::empty()
        .with_attested_word_counts(Some(&attested))
        .with_doc_word_counts(Some(&doc_words));

    let default_scorer = WeightedLinearScorer::default_scorer();
    assert!(
        !default_scorer
            .suggest_policy(&populated)
            .stages_strictly_ordered
    );
    assert!(
        default_scorer
            .suggest_policy(&populated)
            .has_dynamic_signals
    );
    assert!(
        default_scorer
            .suggest_policy(&SignalStore::empty())
            .stages_strictly_ordered
    );
    assert!(default_scorer.max_surface_word_bonus(&populated) > 0);

    let zero_surface_toml = DEFAULT_TOML
        .replace("attested_word_weight = 0.662", "attested_word_weight = 0.0")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0");
    let zero_surface_scorer = WeightedLinearScorer::new(Arc::new(
        SuggestWeights::from_text(&zero_surface_toml).unwrap(),
    ));
    assert!(
        zero_surface_scorer
            .suggest_policy(&populated)
            .stages_strictly_ordered
    );
    assert!(
        !zero_surface_scorer
            .suggest_policy(&populated)
            .has_dynamic_signals
    );
    assert_eq!(zero_surface_scorer.max_surface_word_bonus(&populated), 0);
    for word in ["fom", "foma", "vem", "vema", "unseen"] {
        let got = zero_surface_scorer.score_suggest(
            &SuggestFeatures {
                word,
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: UNIT,
                script_swapped: false,
                origin: CandidateOrigin::Grammar,
                readings: &[],
            },
            &populated,
        );
        assert_eq!(
            got.cost_units, UNIT,
            "{word}: zero surface-word weights stay identical"
        );
        assert_eq!(got.base_cost_units, UNIT);
        assert_eq!(got.penalty_units, 0);
    }

    let attested_toml =
        zero_surface_toml.replace("attested_word_weight = 0.0", "attested_word_weight = 0.25");
    let attested_scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&attested_toml).unwrap()));
    assert!(!attested_scorer.uses_document());
    assert!(
        attested_scorer
            .suggest_policy(&populated)
            .has_dynamic_signals
    );
    assert!(
        attested_scorer
            .suggest_policy(&SignalStore::empty())
            .stages_strictly_ordered
    );
    let score_word = |scorer: &WeightedLinearScorer, word: &str, signals: &SignalStore<'_>| {
        scorer.score_suggest(
            &SuggestFeatures {
                word,
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: UNIT,
                script_swapped: false,
                origin: CandidateOrigin::Grammar,
                readings: &[],
            },
            signals,
        )
    };
    let max_att = (0.25 * 10.0_f64.ln_1p().ln_1p() * UNIT as f64).ceil() as u64;
    let b_att1 = (0.25 * 1.0_f64.ln_1p().ln_1p() * UNIT as f64).round() as u64;
    let b_att10 = (0.25 * 10.0_f64.ln_1p().ln_1p() * UNIT as f64).round() as u64;
    assert_eq!(attested_scorer.max_surface_word_bonus(&populated), max_att);
    let s_unseen = score_word(&attested_scorer, "unseen", &populated).cost_units;
    let s_att1 = score_word(&attested_scorer, "fom", &populated).cost_units;
    let s_att10 = score_word(&attested_scorer, "foma", &populated).cost_units;
    assert_eq!(s_unseen, UNIT + max_att);
    assert_eq!(s_att1, UNIT + (max_att - b_att1));
    assert_eq!(s_att10, UNIT + (max_att - b_att10));
    assert!(s_att10 < s_att1 && s_att1 < s_unseen);
    assert_eq!(
        score_word(&attested_scorer, "foma", &SignalStore::empty()).cost_units,
        UNIT
    );
    // Cached rerank shifts both attested AND unseen candidates by max_bonus.
    let reranked = attested_scorer.rerank_cached_suggest(
        &CachedSuggestFeatures {
            word: "foma",
            kind: SuggestionKind::Edit,
            edits: 1,
            base_cost_units: UNIT,
            script_swapped: false,
            from_grammar: true,
            source: None,
            readings: &[],
        },
        &populated,
    );
    assert_eq!(reranked.cost_units, UNIT + (max_att - b_att10));
    let reranked_unseen = attested_scorer.rerank_cached_suggest(
        &CachedSuggestFeatures {
            word: "unseen",
            kind: SuggestionKind::Edit,
            edits: 1,
            base_cost_units: UNIT,
            script_swapped: false,
            from_grammar: true,
            source: None,
            readings: &[],
        },
        &populated,
    );
    assert_eq!(reranked_unseen.cost_units, UNIT + max_att);

    let script_score = attested_scorer.score_suggest(
        &SuggestFeatures {
            word: "foma",
            kind: SuggestionKind::Script,
            edits: 0,
            raw_edit_cost_units: 0,
            script_swapped: true,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &populated,
    );
    assert_eq!(script_score.cost_units, max_att);
    assert_eq!(script_score.base_cost_units, 0);

    let doc_toml = zero_surface_toml.replace("doc_word_weight = 0.0", "doc_word_weight = 0.2");
    let doc_scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&doc_toml).unwrap()));
    assert!(doc_scorer.uses_document());
    assert!(!doc_scorer.uses_word_shape_document());
    assert!(doc_scorer.uses_doc_word_counts());
    assert!(doc_scorer.suggest_policy(&populated).has_dynamic_signals);
    let max_doc = (0.2 * 10.0_f64.ln_1p() * UNIT as f64).ceil() as u64;
    let b_doc1 = (0.2 * 1.0_f64.ln_1p() * UNIT as f64).round() as u64;
    let b_doc10 = (0.2 * 10.0_f64.ln_1p() * UNIT as f64).round() as u64;
    assert_eq!(doc_scorer.max_surface_word_bonus(&populated), max_doc);
    let d_unseen = score_word(&doc_scorer, "unseen", &populated).cost_units;
    let d_doc1 = score_word(&doc_scorer, "vem", &populated).cost_units;
    let d_doc10 = score_word(&doc_scorer, "vema", &populated).cost_units;
    assert_eq!(d_unseen, UNIT + max_doc);
    assert_eq!(d_doc1, UNIT + (max_doc - b_doc1));
    assert_eq!(d_doc10, UNIT + (max_doc - b_doc10));
    assert!(d_doc10 < d_doc1 && d_doc1 < d_unseen);
    let doc_reranked = doc_scorer.rerank_cached_suggest(
        &CachedSuggestFeatures {
            word: "vema",
            kind: SuggestionKind::Edit,
            edits: 1,
            base_cost_units: UNIT,
            script_swapped: false,
            from_grammar: true,
            source: None,
            readings: &[],
        },
        &populated,
    );
    assert_eq!(doc_reranked.cost_units, UNIT + (max_doc - b_doc10));
}

#[test]
fn surface_word_bonus_shift_prevents_zero_clamp_collapse_at_a4_scale() {
    let scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(DEFAULT_TOML).unwrap()));
    let attested = SurfaceWordCounts::from_entries([("hi", 5_000u32), ("mid", 1_000u32)]);
    let doc_words = SurfaceWordCounts::from_entries([("hi", 100u32), ("mid", 50u32)]);
    let signals = SignalStore::empty()
        .with_attested_word_counts(Some(&attested))
        .with_doc_word_counts(Some(&doc_words));

    // Unshifted costs: 1.20 - 1.64 = -0.44 and 1.25 - 1.50 = -0.25 (both would clamp to 0).
    let hi = scorer.rescore_suggest_with_penalty(
        &SuggestFeatures {
            word: "hi",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        (0.20 * UNIT as f64).round() as u64,
        &signals,
    );
    let mid = scorer.rescore_suggest_with_penalty(
        &SuggestFeatures {
            word: "mid",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        (0.25 * UNIT as f64).round() as u64,
        &signals,
    );
    assert!(hi.cost_units > 0 && mid.cost_units > 0);
    assert!(
        hi.cost_units < mid.cost_units,
        "A4_4wt shift must preserve exact order: hi={} mid={}",
        hi.cost_units,
        mid.cost_units
    );
    let b_hi = (0.662 * 5_000.0_f64.ln_1p().ln_1p() + 0.032 * 100.0_f64.ln_1p()) * UNIT as f64;
    let b_mid = (0.662 * 1_000.0_f64.ln_1p().ln_1p() + 0.032 * 50.0_f64.ln_1p()) * UNIT as f64;
    let expected_diff = ((0.25 - 0.20) * UNIT as f64 + (b_hi - b_mid)).round() as u64;
    assert_eq!(mid.cost_units - hi.cost_units, expected_diff);

    // Vouched words ignore attested_word_weight and clamp doc_word_weight to scaled edit cost so 0-edit fixes stay dominant.
    let max_bonus = scorer.max_surface_word_bonus(&signals);
    let vouched_edit1 = scorer.score_suggest(
        &SuggestFeatures {
            word: "other",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(crate::Source::Wordlist),
            readings: &[],
        },
        &signals,
    );
    assert_eq!(vouched_edit1.base_cost_units, UNIT);
    assert_eq!(vouched_edit1.cost_units, UNIT + max_bonus);
    let grammar_case_unseen = scorer.score_suggest(
        &SuggestFeatures {
            word: "unseen-case",
            kind: SuggestionKind::Case,
            edits: 0,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &signals,
    );
    let grammar_diac_attested = scorer.score_suggest(
        &SuggestFeatures {
            word: "mid",
            kind: SuggestionKind::Diacritic,
            edits: 0,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &signals,
    );
    assert_eq!(grammar_case_unseen.cost_units, max_bonus);
    assert!(grammar_diac_attested.cost_units < vouched_edit1.cost_units);
    let vouched_reranked = scorer.rerank_cached_suggest(
        &CachedSuggestFeatures {
            word: "other",
            kind: SuggestionKind::Edit,
            edits: 1,
            base_cost_units: 0,
            script_swapped: false,
            from_grammar: false,
            source: Some(crate::Source::Wordlist),
            readings: &[],
        },
        &signals,
    );
    assert_eq!(vouched_reranked.cost_units, max_bonus);

    // At w = 100.0, 2-edit vouched stays behind unseen 0-edit Case/Diacritic and 1-edit grammar.
    let extreme_toml = DEFAULT_TOML
        .replace(
            "attested_word_weight = 0.662",
            "attested_word_weight = 100.0",
        )
        .replace("doc_word_weight = 0.032", "doc_word_weight = 100.0");
    let extreme_scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&extreme_toml).unwrap()));
    let extreme_max = extreme_scorer.max_surface_word_bonus(&signals);
    let vouched_edit2 = extreme_scorer.score_suggest(
        &SuggestFeatures {
            word: "two",
            kind: SuggestionKind::Edit,
            edits: 2,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(crate::Source::Fieldworks),
            readings: &[],
        },
        &signals,
    );
    let unseen_case_ext = extreme_scorer.score_suggest(
        &SuggestFeatures {
            word: "case",
            kind: SuggestionKind::Case,
            edits: 0,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &signals,
    );
    let unseen_edit1_ext = extreme_scorer.score_suggest(
        &SuggestFeatures {
            word: "one",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &signals,
    );
    let unseen_script_ext = extreme_scorer.score_suggest(
        &SuggestFeatures {
            word: "swapped",
            kind: SuggestionKind::Script,
            edits: 0,
            raw_edit_cost_units: 0,
            script_swapped: true,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &signals,
    );
    assert_eq!(vouched_edit2.cost_units, 103 * UNIT + extreme_max);
    assert_eq!(unseen_case_ext.cost_units, extreme_max);
    assert_eq!(unseen_script_ext.cost_units, extreme_max);
    assert_eq!(unseen_edit1_ext.cost_units, UNIT + extreme_max);
    assert!(unseen_case_ext.cost_units < vouched_edit2.cost_units);
    assert!(unseen_edit1_ext.cost_units < vouched_edit2.cost_units);

    // Predict also applies combined attested + doc bonuses.
    let pred_hi = scorer.score_predict(
        &PredictFeatures {
            word: "hi",
            prefix: "h",
            readings: &[],
            model_cost_units: 2 * UNIT,
        },
        &signals,
    );
    let pred_unseen = scorer.score_predict(
        &PredictFeatures {
            word: "unseen",
            prefix: "u",
            readings: &[],
            model_cost_units: 2 * UNIT,
        },
        &signals,
    );
    assert_eq!(pred_unseen, 2 * UNIT);
    assert_eq!(pred_hi, 2 * UNIT - b_hi.round() as u64);
}

#[test]
fn surface_word_bonus_guards_against_nan_and_infinite_weights() {
    let attested = SurfaceWordCounts::from_entries([("fom", 10u32)]);
    let doc_words = SurfaceWordCounts::from_entries([("fom", 20u32)]);
    let signals = SignalStore::empty()
        .with_attested_word_counts(Some(&attested))
        .with_doc_word_counts(Some(&doc_words));

    for (aw, dw) in [
        (f64::NAN, 0.0),
        (0.0, f64::NAN),
        (f64::INFINITY, 0.0),
        (0.0, f64::NEG_INFINITY),
        (-1.0, -2.0),
    ] {
        let mut weights = SuggestWeights::default_weights().as_ref().clone();
        weights.frequency.attested_word_weight = aw;
        weights.frequency.doc_word_weight = dw;
        let scorer = WeightedLinearScorer::new(Arc::new(weights));
        assert_eq!(scorer.max_surface_word_bonus(&signals), 0);
        assert!(!scorer.suggest_policy(&signals).has_dynamic_signals);
        let got = scorer.score_suggest(
            &SuggestFeatures {
                word: "fom",
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: UNIT,
                script_swapped: false,
                origin: CandidateOrigin::Grammar,
                readings: &[],
            },
            &signals,
        );
        assert_eq!(got.cost_units, UNIT);
        let pred = scorer.score_predict(
            &PredictFeatures {
                word: "fom",
                prefix: "f",
                readings: &[],
                model_cost_units: UNIT,
            },
            &signals,
        );
        assert_eq!(pred, UNIT);
    }
}

#[test]
fn surface_word_counts_nfc_exact_first_sparse_folded_and_validation() {
    use unicode_normalization::UnicodeNormalization;

    let nfd_e = "e\u{0301}".to_string();
    let nfc_e: String = nfd_e.nfc().collect();
    let wc = SurfaceWordCounts::from_entries([
        (nfd_e.as_str(), 2u32),
        (nfc_e.as_str(), 3u32),
        ("Dog", 5u32),
        ("dog", 3u32),
        ("cat", 10u32),
    ]);
    assert_eq!(wc.len(), 4);
    assert_eq!(wc.folded_len(), 1, "only mixed-case 'Dog' populates folded");
    assert_eq!(
        wc.folded_turkish_len(),
        0,
        "non-Turkish mixed-case 'Dog' stays out of folded_turkish"
    );
    assert_eq!(wc.max_count(), 10);
    assert_eq!(wc.get(&nfd_e), 5);
    assert_eq!(wc.get(&nfc_e), 5);
    assert_eq!(wc.get("Dog"), 5);
    assert_eq!(wc.get("dog"), 3);
    assert_eq!(wc.get("DOG"), 5);
    assert_eq!(wc.get("Cat"), 10);
    assert_eq!(wc.get("missing"), 0);
    assert_eq!(wc.get_folded("dog", true), 5);

    // Sparse Turkish folding keeps dotted `i` and dotless `ı` distinct in O(1), including `Biz` vs `Irma`.
    let tr_lower_only = SurfaceWordCounts::from_entries([("ip", 2u32), ("\u{0131}p", 7u32)]);
    assert_eq!(tr_lower_only.folded_turkish_len(), 0);
    let tr_wc = SurfaceWordCounts::from_entries([
        ("\u{0130}stanbul", 11u32),
        ("Is\u{0131}", 5u32),
        ("isi", 3u32),
        ("Biz", 4u32),
        ("Irma", 9u32),
        ("Dog", 6u32),
    ]);
    assert_eq!(tr_wc.folded_turkish_len(), 4);
    assert_eq!(tr_wc.get_folded("istanbul", true), 11);
    assert_eq!(tr_wc.get_folded("Istanbul", true), 0);
    assert_eq!(tr_wc.get_folded("\u{0131}s\u{0131}", true), 5);
    assert_eq!(tr_wc.get_folded("isi", true), 3);
    assert_eq!(tr_wc.get_folded("ISI", true), 5);
    assert_eq!(tr_wc.get_folded("biz", true), 4);
    assert_eq!(tr_wc.get_folded("irma", true), 0);
    assert_eq!(tr_wc.get_folded("\u{0131}rma", true), 9);
    assert_eq!(tr_wc.get_folded("dog", true), 6);
    assert_eq!(tr_wc.get_folded("I\u{0307}stanbul", true), 11);

    let sorted = wc.to_sorted_pairs();
    let roundtrip = SurfaceWordCounts::from_sorted_pairs(&sorted).unwrap();
    assert_eq!(roundtrip, wc);

    assert!(SurfaceWordCounts::from_sorted_pairs(&[]).is_err());
    assert!(SurfaceWordCounts::from_sorted_pairs(&[("".into(), 1)]).is_err());
    assert!(SurfaceWordCounts::from_sorted_pairs(&[("a".into(), 0)]).is_err());
    assert!(SurfaceWordCounts::from_sorted_pairs(&[(nfd_e, 1)]).is_err());
    assert!(SurfaceWordCounts::from_sorted_pairs(&[("b".into(), 1), ("a".into(), 1)]).is_err());
    assert!(SurfaceWordCounts::from_sorted_pairs(&[("a".into(), 1), ("a".into(), 2)]).is_err());

    // Empty SurfaceWordCounts must not disable fast-stop or mark dynamic signals active.
    let empty_wc = SurfaceWordCounts::empty();
    let empty_signals = SignalStore::empty()
        .with_attested_word_counts(Some(&empty_wc))
        .with_doc_word_counts(Some(&empty_wc));
    assert!(!empty_signals.has_attested_word_counts());
    assert!(!empty_signals.has_doc_word_counts());
    let toml = DEFAULT_TOML.replace("units_per_nat = 0.033", "units_per_nat = 0.0");
    let scorer = WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&toml).unwrap()));
    let policy = scorer.suggest_policy(&empty_signals);
    assert!(!policy.has_dynamic_signals);
    assert!(policy.stages_strictly_ordered);
}

#[test]
fn doc_word_weight_keeps_stage_floors_sound_across_extreme_counts() {
    for dw in ["0.032", "25.0", "100.0"] {
        let toml = DEFAULT_TOML
            .replace("units_per_nat = 0.033", "units_per_nat = 0.0")
            .replace(
                "doc_word_weight = 0.032",
                &format!("doc_word_weight = {dw}"),
            );
        let scorer = WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&toml).unwrap()));
        let doc_words = SurfaceWordCounts::from_entries([("common", 50_000u32), ("rare", 1u32)]);
        let signals = SignalStore::empty().with_doc_word_counts(Some(&doc_words));
        let policy = scorer.suggest_policy(&signals);
        assert!(policy.has_dynamic_signals);
        let floors = policy.stage_floors;

        for (stage, kind, edits, raw_edit) in [
            (0, SuggestionKind::Case, 0, 0),
            (0, SuggestionKind::Diacritic, 0, 0),
            (1, SuggestionKind::Edit, 1, UNIT),
            (2, SuggestionKind::Edit, 2, 2 * UNIT),
        ] {
            for word in ["common", "rare", "unseen"] {
                let got = scorer.score_suggest(
                    &SuggestFeatures {
                        word,
                        kind,
                        edits,
                        raw_edit_cost_units: raw_edit,
                        script_swapped: false,
                        origin: CandidateOrigin::Grammar,
                        readings: &[],
                    },
                    &signals,
                );
                assert!(
                    got.cost_units >= floors[stage],
                    "dw={dw} stage={stage} word={word}: score {} < floor {}",
                    got.cost_units,
                    floors[stage]
                );
            }
        }
    }
}

#[test]
fn surface_word_counts_prefix_matches_and_turkish_case_folding() {
    let counts = SurfaceWordCounts::from_entries([
        ("ipin", 5u32),
        ("İzmir", 9u32),
        ("ısık", 7u32),
        ("Irma", 4u32),
        ("kala", 3u32),
        ("kalalar", 8u32),
    ]);

    let kal = counts.prefix_matches("kal", false, 10);
    assert_eq!(
        kal,
        vec![("kalalar".to_string(), 8), ("kala".to_string(), 3)]
    );

    let dotted: Vec<String> = counts
        .prefix_matches("İ", true, 10)
        .into_iter()
        .map(|(w, _)| w)
        .collect();
    assert!(dotted.contains(&"ipin".to_string()), "{dotted:?}");
    assert!(dotted.contains(&"İzmir".to_string()), "{dotted:?}");
    assert!(!dotted.contains(&"ısık".to_string()), "{dotted:?}");
    assert!(!dotted.contains(&"Irma".to_string()), "{dotted:?}");

    let dotless: Vec<String> = counts
        .prefix_matches("I", true, 10)
        .into_iter()
        .map(|(w, _)| w)
        .collect();
    assert!(dotless.contains(&"ısık".to_string()), "{dotless:?}");
    assert!(dotless.contains(&"Irma".to_string()), "{dotless:?}");
    assert!(!dotless.contains(&"ipin".to_string()), "{dotless:?}");
    assert!(!dotless.contains(&"İzmir".to_string()), "{dotless:?}");

    let decomposed: Vec<String> = counts
        .prefix_matches("I\u{0307}p", true, 10)
        .into_iter()
        .map(|(w, _)| w)
        .collect();
    assert_eq!(decomposed, vec!["ipin".to_string()]);
}

#[test]
fn suggest_signals_enables_turkish_surface_folding_for_turkish_sessions() {
    let open_with_lang = |tag: &str| {
        let mut input =
            crate::GrammarInput::from_hc_xml(DIACRITIC_XML, EngineConfig::cli(), None).unwrap();
        input.report.metadata.vernacular_writing_systems = vec![tag.to_string()];
        Session::open(input.grammar, input.source, input.config, input.report)
    };
    let tr_session = open_with_lang("tr");
    let en_session = open_with_lang("en");
    let attested = SurfaceWordCounts::from_entries([("İzmir", 120u32), ("Irmak", 90u32)]);
    let doc = SurfaceWordCounts::from_entries([("İzmir", 12u32), ("Irmak", 9u32)]);
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);

    let tr_signals = suggest_signals(
        &tr_session,
        0,
        &bounds,
        None,
        None,
        Some(&attested),
        Some(&doc),
        None,
        None,
        None,
        UNIT,
    );
    let en_signals = suggest_signals(
        &en_session,
        0,
        &bounds,
        None,
        None,
        Some(&attested),
        Some(&doc),
        None,
        None,
        None,
        UNIT,
    );

    assert_eq!(tr_signals.attested_word_count("izmir"), 120);
    assert_eq!(tr_signals.attested_word_count("ırmak"), 90);
    assert_eq!(tr_signals.doc_word_count("izmir"), 12);
    assert_eq!(tr_signals.doc_word_count("ırmak"), 9);

    assert_eq!(en_signals.attested_word_count("izmir"), 0);
    assert_eq!(en_signals.attested_word_count("ırmak"), 0);
    assert_eq!(en_signals.doc_word_count("izmir"), 0);
    assert_eq!(en_signals.doc_word_count("ırmak"), 0);

    let scorer = WeightedLinearScorer::new(Arc::clone(SuggestWeights::default_weights()));
    let tr_score = scorer.score_suggest(
        &SuggestFeatures {
            word: "izmir",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &tr_signals,
    );
    let en_score = scorer.score_suggest(
        &SuggestFeatures {
            word: "izmir",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &en_signals,
    );
    assert!(
        tr_score.cost_units < en_score.cost_units,
        "Turkish suggest ranking should fold İ/i to reward attested Turkish word: tr={} en={}",
        tr_score.cost_units,
        en_score.cost_units
    );
}

#[test]
fn surface_prior_hint_and_max_frequency_swing_defaults_and_weighted_linear() {
    // Custom scorer inheriting trait defaults reports zero hint and unbounded swing.
    let custom = DocumentBoostedScorer {
        preferred_word_for_context: "fom",
    };
    let empty = SignalStore::empty();
    assert_eq!(custom.surface_prior_hint("fom", &empty), 0.0);
    assert!(custom.max_prior_bonus(&empty).is_infinite());
    assert!(custom.max_frequency_swing(&empty).is_infinite());

    // Default scorer with empty signals has zero hint and zero swing.
    let no_trng_toml = DEFAULT_TOML
        .replace("units_per_nat = 0.033", "units_per_nat = 0.0")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 1.0");
    let no_trng =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&no_trng_toml).unwrap()));
    assert_eq!(no_trng.surface_prior_hint("fom", &empty), 0.0);
    assert_eq!(no_trng.max_prior_bonus(&empty), 0.0);
    assert_eq!(no_trng.max_frequency_swing(&empty), 0.0);

    // With surface word counts and no TRNG, hint is monotone (and NFD-safe) and swing matches max bonus.
    let doc_words = SurfaceWordCounts::from_entries([("café", 100u32), ("rare", 1u32)]);
    let doc_signals = SignalStore::empty().with_doc_word_counts(Some(&doc_words));
    let hint_high = no_trng.surface_prior_hint("café", &doc_signals);
    let hint_high_nfd = no_trng.surface_prior_hint("cafe\u{301}", &doc_signals);
    let hint_low = no_trng.surface_prior_hint("rare", &doc_signals);
    let hint_zero = no_trng.surface_prior_hint("unseen", &doc_signals);
    assert_eq!(hint_high, hint_high_nfd);
    assert!(hint_high > hint_low && hint_low > hint_zero && hint_zero == 0.0);

    let swing = no_trng.max_frequency_swing(&doc_signals);
    assert!(swing.is_finite());
    assert_eq!(swing, no_trng.max_surface_word_bonus(&doc_signals) as f64);
    let score_unseen = no_trng.score_suggest(
        &SuggestFeatures {
            word: "unseen",
            kind: SuggestionKind::Edit,
            edits: 2,
            raw_edit_cost_units: 2 * UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &doc_signals,
    );
    let score_high = no_trng.score_suggest(
        &SuggestFeatures {
            word: "café",
            kind: SuggestionKind::Edit,
            edits: 2,
            raw_edit_cost_units: 2 * UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &doc_signals,
    );
    assert!((score_unseen.cost_units - score_high.cost_units) as f64 <= swing);

    // With TRNG active, swing is unbounded without maxCost and bounded when maxCost is set.
    let session =
        Session::open_hc_xml(DIACRITIC_XML, EngineConfig::cli().with_work_cap(5_000_000)).unwrap();
    let stats = count_texts(&session, [b"fom fom vem".as_slice()], 1).unwrap();
    let training = Training::load(&session, &stats).unwrap();
    let with_trng = WeightedLinearScorer::default_scorer();
    let trng_unbounded = SignalStore::empty()
        .with_training(Some(&training))
        .with_doc_word_counts(Some(&doc_words));
    assert!(with_trng.max_frequency_swing(&trng_unbounded).is_infinite());

    let max_cost = 2 * UNIT;
    let trng_bounded = trng_unbounded.with_max_cost_units(Some(max_cost));
    let bounded_swing = with_trng.max_frequency_swing(&trng_bounded);
    let expected = with_trng.max_surface_word_bonus(&trng_bounded) as f64 + max_cost as f64;
    assert_eq!(bounded_swing, expected);
}

/// `STEMS_GUESS_XML` with a second `+d` suffix, `mrAlt`; verbs take only `mrEd`.
fn two_suffix_grammar() -> String {
    let start = STEMS_GUESS_XML.find("<MorphologicalRule id=").unwrap();
    let close = "</MorphologicalRule>";
    let end = STEMS_GUESS_XML.find(close).unwrap() + close.len();
    let rule = &STEMS_GUESS_XML[start..end];
    let alt = rule.replace("mrEd", "mrAlt").replace("subEd", "subAlt");
    let alt = alt.replace("id=\"stem\"", "id=\"stemAlt\"");
    let alt = alt.replace("index=\"stem\"", "index=\"stemAlt\"");
    let either = rule.replace("\"posN\"", "\"posN posV\"");
    let strata_rules = "morphologicalRules=\"mrEd mrAlt\"";
    STEMS_GUESS_XML
        .replace("morphologicalRules=\"mrEd\"", strata_rules)
        .replace(rule, &format!("{either}{alt}"))
}

fn counted(session: &Session, text: &str) -> serde_json::Value {
    let texts: Vec<&[u8]> = text.split_whitespace().map(str::as_bytes).collect();
    serde_json::to_value(count_texts(session, texts, 1).unwrap()).unwrap()
}

#[test]
fn a_rare_affix_sequence_costs_a_stem_more_and_only_when_counts_are_loaded() {
    let session = Session::open_hc_xml(&two_suffix_grammar(), EngineConfig::cli()).unwrap();
    let lexicon = session.lexicon().unwrap();
    let texts = "gdd gdd gdd gdd".split(' ').map(str::as_bytes);
    let stats = count_texts(&session, texts, 1).unwrap();
    let training = Training::load(&session, &stats).unwrap();
    let id = |key: &str| {
        let morphemes = &session.grammar().morphemes;
        morphemes.iter().position(|m| m.xml_key == key).unwrap() as u32
    };
    let (common, rare) = (id("mrEd"), id("mrAlt"));
    let scorer = WeightedLinearScorer::default_scorer();
    let plain = stems_signals(lexicon, None, None, None);
    let trained = stems_signals(lexicon, None, Some(&training), None);
    for signature in lexicon.catalog().signatures() {
        let score = |signals: &SignalStore<'_>, ids: &[u32]| {
            scorer.prepare_stems(signals).score_row(&StemFeatures {
                word: "dad",
                stem: "da",
                class_id: signature.id.as_str(),
                morphemes: 2,
                morpheme_ids: ids,
                is_whole_word: false,
            })
        };
        assert_eq!(score(&plain, &[common]), score(&plain, &[rare]));
        assert!(score(&trained, &[common]) < score(&trained, &[rare]));
        let floor = scorer.prepare_stems(&trained).lower_bound(2);
        assert!(floor <= score(&trained, &[common]));
        assert!(floor <= score(&trained, &[]));
    }
}

#[test]
fn a_stem_keeps_the_reading_whose_affix_the_counts_favour() {
    let xml = two_suffix_grammar();
    let session = Session::open_hc_xml(&xml, EngineConfig::cli()).unwrap();
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let ask = |line: serde_json::Value| {
        let request = Request::from_value(line).unwrap();
        serde_json::to_value(crate::handle(&session, request, &ctx)).unwrap()
    };
    let suffixes = |answer: serde_json::Value| -> Vec<String> {
        answer["results"][0]["choices"]
            .as_array()
            .unwrap_or_else(|| panic!("no choices: {answer}"))
            .iter()
            .filter(|c| c["stem"] == "da")
            .map(|c| c["parse"]["morphemes"][1].as_str().unwrap().to_string())
            .collect()
    };
    let stems = json!({"id": "s", "op": "stems", "words": ["dad"], "timeoutMs": 10000});

    let without = suffixes(ask(stems.clone()));
    assert_eq!(without, ["mrEd"]);

    // The same counts, credited to the suffix the search does not try first.
    let document = counted(&session, "gdd gdd gdd gdd").to_string();
    assert!(document.contains("mrEd"), "{document}");
    let document: serde_json::Value =
        serde_json::from_str(&document.replace("mrEd", "mrAlt")).unwrap();
    ask(json!({"id": "m", "op": "morphemeStats", "document": document}));
    let with = suffixes(ask(stems));
    assert_eq!(with, ["mrAlt"]);
}

#[test]
fn vouched_words_pay_edit_cost_lose_ties_to_grammar_and_earn_surface_bonus() {
    let scorer = WeightedLinearScorer::default_scorer();
    let doc_words = SurfaceWordCounts::from_entries([("barack", 10u32)]);
    let signals = SignalStore::empty().with_doc_word_counts(Some(&doc_words));

    // Unattested vouched decoy at edit-1 ties grammar edit-1 on cost and loses tie-break.
    let mut items = vec![
        Suggestion {
            word: "katoz".to_string(),
            kind: SuggestionKind::Edit,
            edits: 1,
            changes: Vec::new(),
            source: Some(Source::Wordlist),
            cost_units: UNIT,
            base_cost_units: UNIT,
            penalty_units: 0,
            search_index: 0,
            from_grammar: false,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        },
        Suggestion {
            word: "gato".to_string(),
            kind: SuggestionKind::Edit,
            edits: 1,
            changes: Vec::new(),
            source: None,
            cost_units: UNIT,
            base_cost_units: UNIT,
            penalty_units: 0,
            search_index: 1,
            from_grammar: true,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: true,
        },
    ];
    scorer.sort_suggest(&mut items);
    assert_eq!(items[0].word, "gato");
    assert_eq!(items[1].word, "katoz");

    // Vouched edit-1 still beats grammar edit-2 (typo recall preserved).
    let vouched_1 = scorer.score_suggest(
        &SuggestFeatures {
            word: "katoz",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(Source::Wordlist),
            readings: &[],
        },
        &signals,
    );
    let grammar_2 = scorer.score_suggest(
        &SuggestFeatures {
            word: "other",
            kind: SuggestionKind::Edit,
            edits: 2,
            raw_edit_cost_units: 2 * UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &signals,
    );
    assert!(vouched_1.cost_units < grammar_2.cost_units);

    // Document-attested vouched word beats unattested grammar, ignores attested_word_weight, and keeps 0-edit dominance.
    let attested_words =
        SurfaceWordCounts::from_entries([("corpusonly", 5_000u32), ("barack", 5_000u32)]);
    let doc_and_att = SignalStore::empty()
        .with_attested_word_counts(Some(&attested_words))
        .with_doc_word_counts(Some(&doc_words));
    let max_b = scorer.max_surface_word_bonus(&doc_and_att);
    let vouched_corpus_only = scorer.score_suggest(
        &SuggestFeatures {
            word: "corpusonly",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(Source::Wordlist),
            readings: &[],
        },
        &doc_and_att,
    );
    assert_eq!(
        vouched_corpus_only.cost_units,
        UNIT + max_b,
        "vouched word must ignore static attested_word_weight"
    );
    let vouched_doc = scorer.score_suggest(
        &SuggestFeatures {
            word: "barack",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(Source::Wordlist),
            readings: &[],
        },
        &doc_and_att,
    );
    let grammar_unseen = scorer.score_suggest(
        &SuggestFeatures {
            word: "unseen",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &doc_and_att,
    );
    assert!(vouched_doc.cost_units < grammar_unseen.cost_units);
    assert!(
        vouched_doc.cost_units >= max_b,
        "must preserve 0-edit dominance"
    );

    // rerank_cached_suggest matches score_suggest identically for vouched words.
    let vouched_cached = scorer.rerank_cached_suggest(
        &CachedSuggestFeatures {
            word: "barack",
            kind: SuggestionKind::Edit,
            edits: 1,
            base_cost_units: UNIT,
            script_swapped: false,
            from_grammar: false,
            source: Some(Source::Wordlist),
            readings: &[],
        },
        &doc_and_att,
    );
    assert_eq!(vouched_cached.cost_units, vouched_doc.cost_units);

    // At extreme doc_word_weight = 100.0, vouched edit-1 still never drops below unseen 0-edit Case.
    let extreme_toml = DEFAULT_TOML.replace("doc_word_weight = 0.032", "doc_word_weight = 100.0");
    let extreme_scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&extreme_toml).unwrap()));
    let ext_max = extreme_scorer.max_surface_word_bonus(&doc_and_att);
    let vouched_ext = extreme_scorer.score_suggest(
        &SuggestFeatures {
            word: "barack",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(Source::Wordlist),
            readings: &[],
        },
        &doc_and_att,
    );
    assert_eq!(vouched_ext.cost_units, ext_max);

    // Word splits (from_grammar=false, source=None) must NOT be demoted behind vouched-only entries.
    let mut split_vs_vouched = vec![
        Suggestion {
            word: "katoz".to_string(),
            kind: SuggestionKind::Edit,
            edits: 1,
            changes: Vec::new(),
            source: Some(Source::Wordlist),
            cost_units: UNIT,
            base_cost_units: UNIT,
            penalty_units: 0,
            search_index: 0,
            from_grammar: false,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        },
        Suggestion {
            word: "a b".to_string(),
            kind: SuggestionKind::Edit,
            edits: 1,
            changes: Vec::new(),
            source: None,
            cost_units: UNIT,
            base_cost_units: UNIT,
            penalty_units: 0,
            search_index: 1,
            from_grammar: false,
            from_override: false,
            log_prob: None,
            analyses: None,
            has_verdict: false,
        },
    ];
    scorer.sort_suggest(&mut split_vs_vouched);
    assert_eq!(split_vs_vouched[0].word, "a b");

    // At vouched_cost_scale = 0.0, edit-1 vouched gets zero doc bonus so it never beats 0-edit fixes.
    let zero_toml = DEFAULT_TOML
        .replace("vouched_cost_scale = 1.0", "vouched_cost_scale = 0.0")
        .replace("doc_word_weight = 0.032", "doc_word_weight = 100.0");
    let zero_scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&zero_toml).unwrap()));
    let zero_max = zero_scorer.max_surface_word_bonus(&doc_and_att);
    let vouched_zero = zero_scorer.score_suggest(
        &SuggestFeatures {
            word: "barack",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: 0,
            script_swapped: false,
            origin: CandidateOrigin::Vouched(Source::Wordlist),
            readings: &[],
        },
        &doc_and_att,
    );
    assert_eq!(vouched_zero.cost_units, zero_max);
}

#[test]
fn doc_recency_boosts_recent_rare_words_gates_stopwords_and_preserves_zero_edit_dominance() {
    use crate::morpheme_stats::live::DocumentStatsLimits;
    use crate::morpheme_stats::Documents;

    let session = Session::open_hc_xml(DIACRITIC_XML, EngineConfig::cli()).unwrap();
    let mut docs = Documents::new(DocumentStatsLimits::default());
    docs.replace_text(
        "d1",
        &session,
        "oldrare filler filler filler filler filler filler filler filler filler newrare oovrecent stopword",
    )
    .unwrap();
    docs.replace_text("d2", &session, "d2only").unwrap();

    let attested = SurfaceWordCounts::from_entries([
        ("stopword", 500u32),
        ("filler", 9_498u32),
        ("oldrare", 1u32),
        ("newrare", 1u32),
    ]);
    assert_eq!(attested.total_count(), 10_000);
    let sorted_att = SurfaceWordCounts::from_sorted_pairs(&attested.to_sorted_pairs()).unwrap();
    assert_eq!(sorted_att.total_count(), 10_000);

    let default_scorer = WeightedLinearScorer::default_scorer();
    let no_docs = SignalStore::empty().with_attested_word_counts(Some(&attested));
    let with_docs = no_docs
        .clone()
        .with_documents(Some(&docs))
        .with_document_id(Some("d1"));
    let all_docs = no_docs.clone().with_documents(Some(&docs));

    // Default doc_recency_weight = 0.0 is bit-identical with or without Documents attached.
    let feat_new = SuggestFeatures {
        word: "newrare",
        kind: SuggestionKind::Edit,
        edits: 1,
        raw_edit_cost_units: UNIT,
        script_swapped: false,
        origin: CandidateOrigin::Grammar,
        readings: &[],
    };
    assert_eq!(
        default_scorer.score_suggest(&feat_new, &with_docs),
        default_scorer.score_suggest(&feat_new, &no_docs)
    );
    assert!(!default_scorer.scoring_basis(&with_docs).document_words);

    // Positive doc_recency_weight lifts recent OOV/rare words and suppresses high-frequency stop-words.
    let rec_toml = DEFAULT_TOML
        .replace("doc_word_weight = 0.032", "doc_word_weight = 0.0")
        .replace("doc_recency_weight = 0.0", "doc_recency_weight = 0.5");
    let rec_scorer =
        WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&rec_toml).unwrap()));
    assert!(rec_scorer.scoring_basis(&with_docs).document_words);
    assert!(rec_scorer.suggest_policy(&with_docs).has_dynamic_signals);
    assert_eq!(with_docs.doc_recency_score("stopword"), 0.0);
    assert!(with_docs.doc_recency_score("oovrecent") > with_docs.doc_recency_score("newrare"));
    assert!(with_docs.doc_recency_score("newrare") > with_docs.doc_recency_score("oldrare"));
    assert_eq!(with_docs.doc_recency_score("d2only"), 0.0);
    assert!((all_docs.doc_recency_score("d2only") - 1.0).abs() < 1e-12);

    let score_for = |word: &'static str, origin: CandidateOrigin| {
        rec_scorer.score_suggest(
            &SuggestFeatures {
                word,
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: UNIT,
                script_swapped: false,
                origin,
                readings: &[],
            },
            &with_docs,
        )
    };
    let s_new = score_for("newrare", CandidateOrigin::Grammar);
    let s_oov = score_for("oovrecent", CandidateOrigin::Grammar);
    let s_old = score_for("oldrare", CandidateOrigin::Grammar);
    let s_stop = score_for("stopword", CandidateOrigin::Grammar);
    let s_unseen = score_for("unseen", CandidateOrigin::Grammar);
    assert!(s_new.cost_units < s_old.cost_units);
    assert!(s_old.cost_units < s_unseen.cost_units);
    assert!(s_oov.cost_units < s_unseen.cost_units);
    // Stopword is IDF-gated to 0.0 recency, keeping only its attested bonus vs unseen.
    let s_stop_no_docs = rec_scorer.score_suggest(
        &SuggestFeatures {
            word: "stopword",
            kind: SuggestionKind::Edit,
            edits: 1,
            raw_edit_cost_units: UNIT,
            script_swapped: false,
            origin: CandidateOrigin::Grammar,
            readings: &[],
        },
        &no_docs,
    );
    let max_rec = (0.5 * UNIT as f64).ceil() as u64;
    assert_eq!(s_stop.cost_units, s_stop_no_docs.cost_units + max_rec);

    // Exact parity between score_suggest, rerank_cached_suggest, and rerank_cached_with_penalty(..., 0).
    let cached_new = CachedSuggestFeatures {
        word: "newrare",
        kind: SuggestionKind::Edit,
        edits: 1,
        base_cost_units: UNIT,
        script_swapped: false,
        from_grammar: true,
        source: None,
        readings: &[],
    };
    assert_eq!(
        rec_scorer
            .rerank_cached_suggest(&cached_new, &with_docs)
            .cost_units,
        s_new.cost_units
    );
    #[cfg(feature = "morphlm")]
    assert_eq!(
        rec_scorer
            .rerank_cached_with_penalty(&cached_new, 0, &with_docs)
            .cost_units,
        s_new.cost_units
    );

    let s_vouched = score_for("newrare", CandidateOrigin::Vouched(Source::Wordlist));
    let cached_vouched = CachedSuggestFeatures {
        word: "newrare",
        kind: SuggestionKind::Edit,
        edits: 1,
        base_cost_units: UNIT,
        script_swapped: false,
        from_grammar: false,
        source: Some(Source::Wordlist),
        readings: &[],
    };
    assert_eq!(
        rec_scorer
            .rerank_cached_suggest(&cached_vouched, &with_docs)
            .cost_units,
        s_vouched.cost_units
    );
    #[cfg(feature = "morphlm")]
    assert_eq!(
        rec_scorer
            .rerank_cached_with_penalty(&cached_vouched, 0, &with_docs)
            .cost_units,
        s_vouched.cost_units
    );

    // Extreme doc_recency_weight = 100.0 preserves strict 0-edit dominance for vouched edit-1 candidates.
    for scale in ["1.0", "0.0"] {
        let ext_toml = DEFAULT_TOML
            .replace("doc_recency_weight = 0.0", "doc_recency_weight = 100.0")
            .replace(
                "vouched_cost_scale = 1.0",
                &format!("vouched_cost_scale = {scale}"),
            );
        let ext_scorer =
            WeightedLinearScorer::new(Arc::new(SuggestWeights::from_text(&ext_toml).unwrap()));
        let ext_max = ext_scorer.max_surface_word_bonus(&with_docs);
        let v_ext = ext_scorer.score_suggest(
            &SuggestFeatures {
                word: "newrare",
                kind: SuggestionKind::Edit,
                edits: 1,
                raw_edit_cost_units: 0,
                script_swapped: false,
                origin: CandidateOrigin::Vouched(Source::Wordlist),
                readings: &[],
            },
            &with_docs,
        );
        assert_eq!(v_ext.cost_units, ext_max, "scale={scale}");
        let v_cached = CachedSuggestFeatures {
            word: "newrare",
            kind: SuggestionKind::Edit,
            edits: 1,
            base_cost_units: v_ext.base_cost_units,
            script_swapped: false,
            from_grammar: false,
            source: Some(Source::Wordlist),
            readings: &[],
        };
        assert_eq!(
            ext_scorer
                .rerank_cached_suggest(&v_cached, &with_docs)
                .cost_units,
            v_ext.cost_units,
            "scale={scale}"
        );
        #[cfg(feature = "morphlm")]
        assert_eq!(
            ext_scorer
                .rerank_cached_with_penalty(&v_cached, 0, &with_docs)
                .cost_units,
            v_ext.cost_units,
            "scale={scale}"
        );
    }

    // Empty or absent attested_word_counts fails closed at 0.0 (never boosts stopwords as OOV).
    let no_corpus = SignalStore::empty()
        .with_documents(Some(&docs))
        .with_document_id(Some("d1"));
    let empty_att = SurfaceWordCounts::empty();
    let empty_corpus = no_corpus
        .clone()
        .with_attested_word_counts(Some(&empty_att));
    assert_eq!(no_corpus.doc_recency_score("stopword"), 0.0);
    assert_eq!(no_corpus.doc_recency_score("oovrecent"), 0.0);
    assert_eq!(empty_corpus.doc_recency_score("stopword"), 0.0);
    assert_eq!(empty_corpus.doc_recency_score("oovrecent"), 0.0);
    assert!(!rec_scorer.scoring_basis(&no_corpus).document_words);
    assert!(!rec_scorer.scoring_basis(&empty_corpus).document_words);

    // has_doc_recency respects the scoped document id.
    let missing_doc = no_docs
        .clone()
        .with_documents(Some(&docs))
        .with_document_id(Some("missing"));
    assert!(!missing_doc.has_doc_recency());
    assert!(with_docs.has_doc_recency());
    let snap = docs.recency_snapshot("d1").expect("d1 recency snapshot");
    let with_snap = no_docs.clone().with_doc_recency(Some(&snap));
    assert!(with_snap.has_doc_recency());
    assert_eq!(
        with_snap.doc_recency_score("newrare"),
        with_docs.doc_recency_score("newrare")
    );
}
