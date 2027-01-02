//! End-to-end tests wiring `MorphLmScoringConfig` through `SuggestRequest`, `SuggestCache`, and `suggest`.

use std::sync::Arc;

use pg_morphlm::{ModelConfig, MorphLm, Precision};
use serde_json::json;

use super::stage::key_of;
use super::{SuggestRequest, SuggestStatus};
use crate::bounds::Bounds;
use crate::envelope::OpRequest;
use crate::ranking::{
    morphlm_grammar_hash, morphlm_vocab_hash, MorphLmRuntime, MorphLmScoringConfig, MorphLmVocab,
};
use crate::{AnswerBody, CallCtx, CancelToken, Op, Request, Response, Session};

fn attach_synthetic_morphlm(
    session: &Session,
    grammar: &Arc<pg_grammar::model::Grammar>,
    hash: &str,
) {
    let mut root_to_id = serde_json::Map::new();
    let mut pos_to_id = serde_json::Map::new();
    let mut excl_to_id = serde_json::Map::new();
    let mut rep_to_id = serde_json::Map::new();
    let mut next_root = 4usize;
    let mut next_excl = 0usize;
    let mut next_rep = 0usize;
    let key_of_m = |m: &pg_grammar::model::MorphemeInfo| {
        let entry = m
            .owner
            .as_ref()
            .map_or("-", |owner| owner.entry_guid.as_str());
        let msa = m.source_msa_guid.as_deref().unwrap_or("-");
        format!("{entry}:{msa}")
    };
    if let Some(pg_grammar::model::SynFeatureKind::Symbolic { symbols, .. }) = grammar
        .syn_features
        .features
        .get(grammar.syn_features.pos.0 as usize)
        .map(|f| &f.kind)
    {
        for (p_idx, (_, label)) in symbols.iter().enumerate() {
            pos_to_id.insert(label.clone(), json!(2 + (p_idx % 8)));
        }
    }
    for m in &grammar.morphemes {
        let key = key_of_m(m);
        if m.owner.is_some() {
            if next_root < 14 {
                root_to_id.insert(key, json!(next_root));
                next_root += 1;
            }
        } else {
            if next_excl < 4 {
                excl_to_id.insert(key.clone(), json!(next_excl));
                excl_to_id.insert(m.xml_key.clone(), json!(next_excl));
                next_excl += 1;
            }
            if next_rep < 4 {
                rep_to_id.insert(key, json!(next_rep));
                rep_to_id.insert(m.xml_key.clone(), json!(next_rep));
                next_rep += 1;
            }
        }
    }
    let mlv = json!({
        "version": 1,
        "root_to_id": root_to_id,
        "pos_to_id": pos_to_id,
        "excl_to_id": excl_to_id,
        "rep_to_id": rep_to_id,
    });
    let vocab = MorphLmVocab::from_json_bytes(&serde_json::to_vec(&mlv).unwrap()).expect("mlv1");
    let cfg = ModelConfig {
        max_seq_len: 8,
        d_model: 8,
        n_heads: 2,
        n_layers: 1,
        d_ff: 16,
        n_roots: grammar.morphemes.len().max(16),
        n_pos: 12,
        n_root_pos: 12,
        n_excl_logits: 6,
        n_rep: 4,
        ..ModelConfig::c43_default()
    };
    let mut model = MorphLm::synthetic(cfg, 307, Precision::F32);
    // Bias affix and root heads strongly so affix weight, entropy gate, and temperature all shift scores.
    for b in &mut model.head.excl_b {
        *b -= 6.0;
    }
    for b in &mut model.head.rep_b {
        *b -= 6.0;
    }
    model.grammar_hash = morphlm_grammar_hash(hash);
    model.vocab_hash = morphlm_vocab_hash(grammar).expect("vocab hash");
    let rt = Arc::new(
        MorphLmRuntime::from_model(Arc::new(model))
            .expect("runtime")
            .with_lexicon(grammar)
            .with_vocab(grammar, &vocab),
    );
    session.set_morphlm_of(0, rt);
}

fn fixture_session() -> Session {
    let xml = include_str!("../../../pg-parse/tests/data/trace-family.xml");
    let grammar = Arc::new(pg_grammar::load(xml).expect("grammar loads"));
    let hash = "a".repeat(64);
    let session = Session::open(
        Arc::clone(&grammar),
        crate::GrammarSource {
            semantic_hash: hash.clone(),
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli(),
        crate::LoadReport::default(),
    );
    attach_synthetic_morphlm(&session, &grammar, &hash);
    session
}

fn run_suggest_costs(session: &Session, req: SuggestRequest) -> (Vec<(String, u64)>, bool) {
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let resp = crate::handle(
        session,
        Request {
            id: "s1-cfg".to_string(),
            schema_version: None,
            max_work: None,
            word_timeout_ms: None,
            max_mem_mib: None,
            op: Op::Suggest(req),
        },
        &ctx,
    );
    match resp {
        Response::Result(ans) => {
            let AnswerBody::Suggest(body) = ans.body else {
                panic!("expected suggest answer");
            };
            let g = body.results.into_iter().next().expect("primary group");
            assert_ne!(g.status, SuggestStatus::UnknownLanguage);
            let costs = g
                .suggestions
                .into_iter()
                .map(|s| (s.word, s.cost_units))
                .collect();
            (costs, g.scoring_basis.morph_lm)
        }
        other => panic!("unexpected response: {other:?}"),
    }
}

#[test]
fn suggest_request_validates_morphlm_scoring_config_bounds() {
    let base: SuggestRequest = serde_json::from_value(json!({
        "word": "kib",
        "maxEdits": 1
    }))
    .unwrap();
    assert!(base.validate().is_ok());
    assert_eq!(
        base.morphlm_scoring_config(),
        MorphLmScoringConfig::default()
    );

    let valid: SuggestRequest = serde_json::from_value(json!({
        "word": "kib",
        "maxEdits": 1,
        "lmUnitsPerNat": 20.0,
        "lmAffixWeight": 0.5,
        "lmBayesLiftAlpha": 0.25,
        "lmEntropyGateStrength": 0.75,
        "lmTemperature": 1.5
    }))
    .unwrap();
    assert!(valid.validate().is_ok());
    assert_eq!(
        valid.morphlm_scoring_config(),
        MorphLmScoringConfig {
            affix_weight: 0.5,
            bayes_lift_alpha: 0.25,
            entropy_gate_strength: 0.75,
            temperature: 1.5,
        }
    );

    let bad_requests = [
        SuggestRequest {
            lm_affix_weight: Some(-0.1),
            ..base.clone()
        },
        SuggestRequest {
            lm_affix_weight: Some(f64::NAN),
            ..base.clone()
        },
        SuggestRequest {
            lm_affix_weight: Some(f64::INFINITY),
            ..base.clone()
        },
        SuggestRequest {
            lm_bayes_lift_alpha: Some(-0.01),
            ..base.clone()
        },
        SuggestRequest {
            lm_bayes_lift_alpha: Some(1.01),
            ..base.clone()
        },
        SuggestRequest {
            lm_bayes_lift_alpha: Some(f64::NAN),
            ..base.clone()
        },
        SuggestRequest {
            lm_entropy_gate_strength: Some(-0.01),
            ..base.clone()
        },
        SuggestRequest {
            lm_entropy_gate_strength: Some(1.01),
            ..base.clone()
        },
        SuggestRequest {
            lm_entropy_gate_strength: Some(f64::INFINITY),
            ..base.clone()
        },
        SuggestRequest {
            lm_temperature: Some(0.0),
            ..base.clone()
        },
        SuggestRequest {
            lm_temperature: Some(-1.0),
            ..base.clone()
        },
        SuggestRequest {
            lm_temperature: Some(f64::NAN),
            ..base.clone()
        },
        SuggestRequest {
            lm_temperature: Some(f64::INFINITY),
            ..base.clone()
        },
        SuggestRequest {
            lm_temperature: Some(-0.0),
            ..base.clone()
        },
        SuggestRequest {
            lm_temperature: Some(1e-320),
            ..base.clone()
        },
    ];
    for req in bad_requests {
        assert!(req.validate().is_err(), "expected invalid request: {req:?}");
    }

    let boundary_ok = [
        SuggestRequest {
            lm_affix_weight: Some(0.0),
            lm_bayes_lift_alpha: Some(0.0),
            lm_entropy_gate_strength: Some(0.0),
            lm_temperature: Some(1.0),
            ..base.clone()
        },
        SuggestRequest {
            lm_affix_weight: Some(-0.0),
            lm_bayes_lift_alpha: Some(-0.0),
            lm_entropy_gate_strength: Some(-0.0),
            lm_temperature: Some(f64::MIN_POSITIVE),
            ..base.clone()
        },
        SuggestRequest {
            lm_affix_weight: Some(10.0),
            lm_bayes_lift_alpha: Some(1.0),
            lm_entropy_gate_strength: Some(1.0),
            lm_temperature: Some(10.0),
            ..base
        },
    ];
    for req in boundary_ok {
        assert!(req.validate().is_ok(), "expected valid boundary: {req:?}");
    }
}

#[test]
fn suggest_cache_key_isolates_scoring_config_only_when_lm_weight_positive() {
    let session = fixture_session();
    let weights = crate::suggest_weights::Weights::Shipped;
    let cancel = CancelToken::new();
    let bounds = Bounds::unbounded(&cancel);
    let key = |req: &SuggestRequest| key_of(&session, req, &bounds, 0, Vec::new(), &weights);

    let zero_a: SuggestRequest = serde_json::from_value(json!({
        "word": "kxb",
        "maxEdits": 1,
        "lmUnitsPerNat": 0.0,
        "lmAffixWeight": 0.5
    }))
    .unwrap();
    let zero_b: SuggestRequest = serde_json::from_value(json!({
        "word": "kxb",
        "maxEdits": 1,
        "lmUnitsPerNat": 0.0,
        "lmTemperature": 2.0
    }))
    .unwrap();
    assert_eq!(key(&zero_a), key(&zero_b));

    let s0_none: SuggestRequest = serde_json::from_value(json!({
        "word": "kxb",
        "maxEdits": 1,
        "lmUnitsPerNat": 20.0
    }))
    .unwrap();
    let s0_explicit: SuggestRequest = serde_json::from_value(json!({
        "word": "kxb",
        "maxEdits": 1,
        "lmUnitsPerNat": 20.0,
        "lmAffixWeight": 0.0,
        "lmBayesLiftAlpha": 0.0,
        "lmEntropyGateStrength": 0.0,
        "lmTemperature": 1.0
    }))
    .unwrap();
    assert_eq!(key(&s0_none), key(&s0_explicit));

    let diff_affix = SuggestRequest {
        lm_affix_weight: Some(1.0),
        ..s0_none.clone()
    };
    let diff_lift = SuggestRequest {
        lm_bayes_lift_alpha: Some(0.5),
        ..s0_none.clone()
    };
    let diff_ent = SuggestRequest {
        lm_entropy_gate_strength: Some(0.8),
        ..s0_none.clone()
    };
    let diff_temp = SuggestRequest {
        lm_temperature: Some(2.0),
        ..s0_none.clone()
    };
    let base_key = key(&s0_none);
    assert_ne!(base_key, key(&diff_affix));
    assert_ne!(base_key, key(&diff_lift));
    assert_ne!(base_key, key(&diff_ent));
    assert_ne!(base_key, key(&diff_temp));

    // -0.0 and +0.0 canonicalize identically in SuggestCache keys (both default and non-default paths).
    let neg_zero = SuggestRequest {
        lm_affix_weight: Some(-0.0),
        lm_bayes_lift_alpha: Some(-0.0),
        lm_entropy_gate_strength: Some(-0.0),
        lm_temperature: Some(1.0),
        ..s0_none
    };
    assert_eq!(base_key, key(&neg_zero));
    let non_default_pos = SuggestRequest {
        lm_affix_weight: Some(1.5),
        lm_bayes_lift_alpha: Some(0.0),
        lm_entropy_gate_strength: Some(0.0),
        ..diff_affix.clone()
    };
    let non_default_neg = SuggestRequest {
        lm_bayes_lift_alpha: Some(-0.0),
        lm_entropy_gate_strength: Some(-0.0),
        ..non_default_pos.clone()
    };
    assert_eq!(key(&non_default_pos), key(&non_default_neg));
}

#[test]
fn suggest_applies_morphlm_scoring_config_without_stale_cache_hits() {
    let session = fixture_session();
    let base: SuggestRequest = serde_json::from_value(json!({
        "word": "fome",
        "maxEdits": 2,
        "maxSuggestions": 10,
        "timeoutMs": 10000,
        "lmUnitsPerNat": 30.0
    }))
    .unwrap();
    let s0_explicit = SuggestRequest {
        lm_affix_weight: Some(0.0),
        lm_bayes_lift_alpha: Some(0.0),
        lm_entropy_gate_strength: Some(0.0),
        lm_temperature: Some(1.0),
        ..base.clone()
    };
    let with_affix = SuggestRequest {
        lm_affix_weight: Some(1.5),
        ..base.clone()
    };
    let with_ent = SuggestRequest {
        lm_affix_weight: Some(1.5),
        lm_entropy_gate_strength: Some(0.9),
        ..base.clone()
    };
    let with_temp = SuggestRequest {
        lm_affix_weight: Some(1.5),
        lm_temperature: Some(3.0),
        ..base.clone()
    };

    let (costs_s0, applied_s0) = run_suggest_costs(&session, base.clone());
    let (costs_s0_exp, applied_exp) = run_suggest_costs(&session, s0_explicit);
    assert!(applied_s0 && applied_exp);
    assert!(costs_s0.len() >= 2, "need >= 2 suggestions: {costs_s0:?}");
    assert_eq!(costs_s0, costs_s0_exp);

    // Pair entropy/temperature with nonzero affix weight so the cohort delta is nonzero.
    let (costs_affix, applied_affix) = run_suggest_costs(&session, with_affix.clone());
    // Repeat the same non-default request to exercise SuggestPool cached reranking.
    let hits_before = session.overlay.suggestions.lock().unwrap().stats().hits;
    let (costs_affix_cached, applied_affix_cached) = run_suggest_costs(&session, with_affix);
    let hits_after = session.overlay.suggestions.lock().unwrap().stats().hits;
    assert_eq!(
        hits_after,
        hits_before + 1,
        "repeat request must hit SuggestCache and run cached reranking"
    );
    let (costs_ent, applied_ent) = run_suggest_costs(&session, with_ent);
    let (costs_temp, applied_temp) = run_suggest_costs(&session, with_temp);
    assert!(applied_affix && applied_affix_cached && applied_ent && applied_temp);
    assert_eq!(costs_affix, costs_affix_cached);
    assert_ne!(costs_s0, costs_affix, "affix weight must change LM costs");
    assert_ne!(
        costs_affix, costs_ent,
        "entropy gate must change nonzero LM delta"
    );
    assert_ne!(
        costs_affix, costs_temp,
        "temperature must change nonzero LM delta"
    );
    assert_ne!(costs_ent, costs_temp);
}

#[test]
fn suggest_applies_bayes_lift_alpha_with_training_counts() {
    let session = fixture_session();
    let stats = crate::morpheme_stats::count_texts(
        &session,
        [b"fom fom fom fom fom fom fom fom fom fom fomes".as_slice()],
        1,
    )
    .expect("count texts");
    let training = crate::morpheme_stats::Training::load(&session, &stats).expect("training");
    session.replace_training_of(0, Some(training));

    let base: SuggestRequest = serde_json::from_value(json!({
        "word": "fome",
        "maxEdits": 2,
        "maxSuggestions": 10,
        "timeoutMs": 10000,
        "lmUnitsPerNat": 30.0,
        "lmAffixWeight": 1.5
    }))
    .unwrap();
    let with_lift = SuggestRequest {
        lm_bayes_lift_alpha: Some(1.0),
        ..base.clone()
    };
    let (costs_no_lift, applied_no_lift) = run_suggest_costs(&session, base);
    let (costs_with_lift, applied_with_lift) = run_suggest_costs(&session, with_lift);
    assert!(applied_no_lift && applied_with_lift);
    assert!(costs_no_lift.len() >= 2, "{costs_no_lift:?}");
    assert_ne!(
        costs_no_lift, costs_with_lift,
        "bayesLiftAlpha must change LM costs when TRNG word-shape counts are loaded"
    );
}
