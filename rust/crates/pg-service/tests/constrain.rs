//! Integration tests for the read-only `constrain` serve op using synthetic lexemes only (#1545).

use std::sync::Arc;

use pg_grammar::compile::test_support::compile_grammar;
use pg_grammar::model::{
    CoOccurrenceAdjacency, MorphRuleDef, MorphemeCoOccurrenceRuleDef, MprFeatureDef, MprId, MprSet,
};
use pg_lexicon::{identity_class_id, AddRequest, SignatureId};
use pg_parse::EngineConfig;
use pg_service::{
    build_pack_metadata, encode_pack_metadata, encode_runtime_payload, CallCtx, CancelToken,
    GrammarIdParts, GrammarSource, LoadReport, Request, Session, RUNTIME_PAYLOAD_FORMAT_VERSION,
};
use pg_snapshot::feature::{
    ClosedFeature, FeatureStructure, FeatureSystem, FeatureSystems, FeatureValue, FeatureValueKind,
    FeatureValueSymbol,
};
use pg_snapshot::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use pg_snapshot::morphology::{
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    CompoundRuleBeforeCompounding, MorphType, Morphology, ParserParameters, PartOfSpeech,
};
use pg_snapshot::phonology::{BoundaryMarker, Phoneme, Phonology};
use pg_snapshot::project::Project;
use pg_snapshot::{Snapshot, WsForm};
use serde_json::{json, Value};

fn ws(lang: &str, form: &str) -> WsForm {
    WsForm {
        ws: lang.into(),
        form: form.into(),
    }
}

fn phon(ch: &str) -> Phoneme {
    Phoneme {
        guid: format!("ph-{ch}"),
        name: ch.into(),
        representations: vec![ws("en", ch)],
        features: None,
        basic_ipa_symbol: None,
    }
}

fn simple_allo(guid: &str, morph_type: MorphType, form: &str) -> Allomorph {
    Allomorph {
        guid: guid.into(),
        morph_type,
        is_abstract: false,
        forms: vec![ws("en", form)],
        environments: Vec::new(),
        positions: Vec::new(),
        stem_name: None,
        inflection_classes: Vec::new(),
        ms_env_features: None,
        ms_env_part_of_speech: None,
        process: None,
    }
}

fn simple_sense(guid: &str, gloss: &str, msa: &str) -> Sense {
    Sense {
        guid: guid.into(),
        gloss: vec![ws("en", gloss)],
        definition: Vec::new(),
        msa: Some(msa.into()),
    }
}

fn build_snapshot(inflect_before_compound: bool, derive_before_compound: bool) -> Snapshot {
    let slot_subj = AffixSlot {
        guid: "slot-subj".into(),
        name: "Subject".into(),
        optional: false,
    };
    let slot_tense = AffixSlot {
        guid: "slot-tense".into(),
        name: "Tense".into(),
        optional: true,
    };
    let slot_suf = AffixSlot {
        guid: "slot-suf".into(),
        name: "Final".into(),
        optional: true,
    };
    let slot_noun_num = AffixSlot {
        guid: "slot-num".into(),
        name: "Number".into(),
        optional: true,
    };

    let fs_pl = FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-num".into(),
            value: FeatureValueKind::Closed {
                value: "val-pl".into(),
            },
        }],
    };
    let fs_sg = FeatureStructure {
        values: vec![FeatureValue {
            feature: "feat-num".into(),
            value: FeatureValueKind::Closed {
                value: "val-sg".into(),
            },
        }],
    };

    let verb_pos = PartOfSpeech {
        guid: "pos-verb".into(),
        name: "Verb".into(),
        abbreviation: "v".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: Vec::new(),
        stem_names: Vec::new(),
        affix_slots: vec![slot_subj.clone(), slot_tense.clone(), slot_suf.clone()],
        affix_templates: vec![AffixTemplate {
            guid: "tmpl-verb".into(),
            name: "Verb template".into(),
            disabled: false,
            is_final: true,
            // In FieldWorks snapshots, prefix_slots are outermost-to-innermost (left-to-right surface order).
            prefix_slots: vec![slot_subj.guid.clone(), slot_tense.guid.clone()],
            suffix_slots: vec![slot_suf.guid.clone()],
        }],
    };
    let noun_pos = PartOfSpeech {
        guid: "pos-noun".into(),
        name: "Noun".into(),
        abbreviation: "n".into(),
        catalog_source_id: None,
        children: Vec::new(),
        inflection_classes: Vec::new(),
        default_inflection_class: None,
        inflectable_features: vec!["feat-num".into()],
        stem_names: Vec::new(),
        affix_slots: vec![slot_noun_num.clone()],
        affix_templates: vec![AffixTemplate {
            guid: "tmpl-noun".into(),
            name: "Noun template".into(),
            disabled: false,
            is_final: true,
            prefix_slots: Vec::new(),
            suffix_slots: vec![slot_noun_num.guid.clone()],
        }],
    };

    let feat_num = ClosedFeature {
        guid: "feat-num".into(),
        name: "Number".into(),
        abbreviation: "num".into(),
        values: vec![
            FeatureValueSymbol {
                guid: "val-sg".into(),
                name: "Singular".into(),
                abbreviation: "sg".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
            FeatureValueSymbol {
                guid: "val-pl".into(),
                name: "Plural".into(),
                abbreviation: "pl".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            },
        ],
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
    };

    let entry_verb = LexEntry {
        guid: "entry-verb-1".into(),
        citation_form: vec![ws("en", "pala")],
        lexeme_morph_type: MorphType::Root,
        allomorphs: vec![simple_allo("all-verb-1", MorphType::Root, "pala")],
        msas: vec![Msa::Stem {
            guid: "msa-verb-1".into(),
            part_of_speech: Some("pos-verb".into()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![simple_sense("sense-verb-1", "walk", "msa-verb-1")],
        entry_refs: Vec::new(),
    };
    let entry_noun = LexEntry {
        guid: "entry-noun-1".into(),
        citation_form: vec![ws("en", "muna")],
        lexeme_morph_type: MorphType::Root,
        allomorphs: vec![simple_allo("all-noun-1", MorphType::Root, "muna")],
        msas: vec![Msa::Stem {
            guid: "msa-noun-1".into(),
            part_of_speech: Some("pos-noun".into()),
            inflection_class: None,
            features: None,
            exception_features: Vec::new(),
            from_parts_of_speech: Vec::new(),
            slots: Vec::new(),
        }],
        senses: vec![simple_sense("sense-noun-1", "stone", "msa-noun-1")],
        entry_refs: Vec::new(),
    };
    let entry_subj = LexEntry {
        guid: "entry-subj-ni".into(),
        citation_form: vec![ws("en", "ni-")],
        lexeme_morph_type: MorphType::Prefix,
        allomorphs: vec![simple_allo("all-subj-ni", MorphType::Prefix, "ni")],
        msas: vec![Msa::Inflectional {
            guid: "msa-subj-ni".into(),
            part_of_speech: Some("pos-verb".into()),
            slots: vec![slot_subj.guid.clone()],
            features: Some(fs_sg),
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-subj-ni", "1SG", "msa-subj-ni")],
        entry_refs: Vec::new(),
    };
    let entry_tense = LexEntry {
        guid: "entry-tense-ta".into(),
        citation_form: vec![ws("en", "ta-")],
        lexeme_morph_type: MorphType::Prefix,
        allomorphs: vec![simple_allo("all-tense-ta", MorphType::Prefix, "ta")],
        msas: vec![Msa::Inflectional {
            guid: "msa-tense-ta".into(),
            part_of_speech: Some("pos-verb".into()),
            slots: vec![slot_tense.guid.clone()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-tense-ta", "FUT", "msa-tense-ta")],
        entry_refs: Vec::new(),
    };
    let entry_suf = LexEntry {
        guid: "entry-suf-o".into(),
        citation_form: vec![ws("en", "-o")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![simple_allo("all-suf-o", MorphType::Suffix, "o")],
        msas: vec![Msa::Inflectional {
            guid: "msa-suf-o".into(),
            part_of_speech: Some("pos-verb".into()),
            slots: vec![slot_suf.guid.clone()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-suf-o", "FV", "msa-suf-o")],
        entry_refs: Vec::new(),
    };
    let entry_num = LexEntry {
        guid: "entry-num-s".into(),
        citation_form: vec![ws("en", "-s")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![simple_allo("all-num-s", MorphType::Suffix, "s")],
        msas: vec![Msa::Inflectional {
            guid: "msa-num-s".into(),
            part_of_speech: Some("pos-noun".into()),
            slots: vec![slot_noun_num.guid.clone()],
            features: Some(fs_pl),
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-num-s", "PL", "msa-num-s")],
        entry_refs: Vec::new(),
    };
    let entry_deriv = LexEntry {
        guid: "entry-deriv-er".into(),
        citation_form: vec![ws("en", "-er")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![simple_allo("all-deriv-er", MorphType::Suffix, "er")],
        msas: vec![Msa::Derivational {
            guid: "msa-deriv-er".into(),
            from_part_of_speech: Some("pos-verb".into()),
            to_part_of_speech: Some("pos-noun".into()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        }],
        senses: vec![simple_sense("sense-deriv-er", "AG", "msa-deriv-er")],
        entry_refs: Vec::new(),
    };

    let compound = CompoundRule::Endocentric {
        guid: "cmp-vn".into(),
        name: "Verb-Noun Compound".into(),
        disabled: false,
        head_last: false,
        left: CompoundConstituentRequirement {
            part_of_speech: Some("pos-verb".into()),
            ..Default::default()
        },
        right: CompoundConstituentRequirement {
            part_of_speech: Some("pos-noun".into()),
            ..Default::default()
        },
        overriding: CompoundOutcome {
            part_of_speech: Some("pos-noun".into()),
            inflection_class: None,
        },
    };

    let mut params = ParserParameters::default();
    params
        .compound_rule_before_compounding
        .push(CompoundRuleBeforeCompounding {
            compound_rule: "cmp-vn".into(),
            inflect_before_compounding: inflect_before_compound,
            derive_before_compounding: derive_before_compound,
            require_affixed_non_head: false,
        });

    Snapshot::new(
        Project {
            name: "synthetic-constrain".into(),
            vernacular_writing_systems: vec!["en".into()],
            analysis_writing_systems: vec!["en".into()],
            writing_systems: Vec::new(),
            exemplar_characters: Vec::new(),
        },
        FeatureSystems {
            phonological: FeatureSystem::default(),
            morphosyntactic: FeatureSystem {
                closed_features: vec![feat_num],
                complex_features: Vec::new(),
                feature_structure_types: vec![],
            },
        },
        Phonology {
            phoneme_set: None,
            phonemes: [
                "a", "e", "i", "k", "l", "m", "n", "o", "p", "r", "s", "t", "u",
            ]
            .into_iter()
            .map(phon)
            .collect(),
            natural_classes: Vec::new(),
            environments: Vec::new(),
            boundary_markers: vec![BoundaryMarker {
                guid: "bm-plus".into(),
                name: "+".into(),
                representations: vec![ws("en", "+")],
            }],
            rules: Vec::new(),
            feature_constraints: Vec::new(),
            descriptions: Default::default(),
        },
        Morphology {
            parts_of_speech: vec![verb_pos, noun_pos],
            compound_rules: vec![compound],
            adhoc_prohibitions: Vec::new(),
            adhoc_prohibition_groups: None,
            exception_features: Vec::new(),
            lex_entry_infl_types: Vec::new(),
            parser_parameters: params,
            descriptions: Default::default(),
        },
        Lexicon {
            entries: vec![
                entry_verb,
                entry_noun,
                entry_subj,
                entry_tense,
                entry_suf,
                entry_num,
                entry_deriv,
            ],
            msa_equality: None,
            homograph_numbers: Default::default(),
            missing_lexeme_forms: Default::default(),
        },
    )
}

fn session_of(snapshot: &Snapshot) -> Session {
    let (grammar, _) = compile_grammar(snapshot).expect("snapshot compiles");
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: snapshot.grammar_hash(),
            writing_system_digest: Some(snapshot.writing_system_digest()),
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn session_of_grammar(grammar: Arc<pg_grammar::model::Grammar>) -> Session {
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

fn ask_op(session: &Session, op: &str, mut body: Value) -> Value {
    body["id"] = json!("c1");
    body["op"] = json!(op);
    let resp = match Request::from_value(body) {
        Ok(req) => pg_service::handle(
            session,
            req,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(err) => *err,
    };
    serde_json::to_value(resp).unwrap()
}

fn ask(session: &Session, body: Value) -> Value {
    ask_op(session, "constrain", body)
}

fn rule_id_for(answer: &Value, entry_guid: &str) -> String {
    answer["nextMorphemes"]
        .as_array()
        .expect("nextMorphemes array")
        .iter()
        .find(|m| m["entryGuid"].as_str() == Some(entry_guid))
        .unwrap_or_else(|| panic!("entryGuid {entry_guid} missing from {answer}"))["ruleId"]
        .as_str()
        .expect("ruleId string")
        .to_string()
}

fn has_entry(answer: &Value, entry_guid: &str) -> bool {
    answer["nextMorphemes"]
        .as_array()
        .expect("nextMorphemes array")
        .iter()
        .any(|m| m["entryGuid"].as_str() == Some(entry_guid))
}

fn has_compound(answer: &Value) -> bool {
    answer["nextMorphemes"]
        .as_array()
        .expect("nextMorphemes array")
        .iter()
        .any(|m| m["kind"].as_str() == Some("compound"))
}

fn compound_rule_id(answer: &Value) -> String {
    answer["nextMorphemes"]
        .as_array()
        .expect("nextMorphemes array")
        .iter()
        .find(|m| m["kind"].as_str() == Some("compound"))
        .unwrap_or_else(|| panic!("compound missing from {answer}"))["ruleId"]
        .as_str()
        .expect("ruleId string")
        .to_string()
}

#[test]
fn selector_validation_returns_typed_reasons() {
    let session = session_of(&build_snapshot(false, false));

    let missing = ask(&session, json!({}));
    assert_eq!(missing["type"], "error");
    assert_eq!(missing["code"], "bad_request");
    assert_eq!(missing["reason"], "missing_selector");

    let conflict = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "stemClass": format!("sig_{}", "0".repeat(64)),
        }),
    );
    assert_eq!(conflict["reason"], "conflicting_selector");

    let inner_conflict = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1", "suppliedEntry": "pgl_1" },
        }),
    );
    assert_eq!(inner_conflict["reason"], "conflicting_selector");

    let unknown_entry = ask(
        &session,
        json!({ "root": { "entryGuid": "missing-entry" } }),
    );
    assert_eq!(unknown_entry["reason"], "unknown_entry");

    let unknown_msa = ask(
        &session,
        json!({ "root": { "entryGuid": "entry-verb-1", "msaGuid": "missing-msa" } }),
    );
    assert_eq!(unknown_msa["reason"], "unknown_msa");

    let unknown_sig = ask(
        &session,
        json!({ "stemClass": format!("sig_{}", "f".repeat(64)) }),
    );
    assert_eq!(unknown_sig["reason"], "unknown_stem_class");

    let unknown_morph = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": "no-such-rule" }],
        }),
    );
    assert_eq!(unknown_morph["reason"], "unknown_morpheme");
}

#[test]
fn inflectional_template_walk_transitions_can_end_and_blocks_after_final() {
    let session = session_of(&build_snapshot(false, false));

    // Verb template has required Subject slot, so bare verb cannot end yet.
    let start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1", "msaGuid": "msa-verb-1" },
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(start["type"], "result");
    assert_eq!(start["phonologyChecked"], false);
    assert_eq!(start["valid"], true);
    assert_eq!(start["canEnd"], false);
    assert_eq!(start["currentPos"]["abbreviation"], "v");
    assert!(has_entry(&start, "entry-tense-ta"));
    assert!(has_entry(&start, "entry-suf-o"));
    assert!(has_entry(&start, "entry-subj-ni"));

    let suf_id = rule_id_for(&start, "entry-suf-o");
    let tense_id = rule_id_for(&start, "entry-tense-ta");
    let subj_id = rule_id_for(&start, "entry-subj-ni");

    // Skipping optional Final and Tense still requires Subject -> canEnd remains false.
    let after_tense = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": tense_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_tense["valid"], true);
    assert_eq!(after_tense["canEnd"], false);
    assert!(has_entry(&after_tense, "entry-subj-ni"));
    assert!(!has_entry(&after_tense, "entry-tense-ta"));

    // Satisfying required Subject completes the final template -> canEnd is true, no further slots.
    let after_subj = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": suf_id }, { "ruleId": tense_id }, { "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_subj["valid"], true);
    assert_eq!(after_subj["canEnd"], true);
    assert_eq!(after_subj["nextMorphemes"], json!([]));

    // Illegal order (Subject before Tense inside firing order) yields valid: false with empty continuations.
    let bad_order = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": subj_id }, { "ruleId": tense_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(bad_order["type"], "result");
    assert_eq!(bad_order["valid"], false);
    assert_eq!(bad_order["canEnd"], false);
    assert_eq!(bad_order["nextSlots"], json!([]));
    assert_eq!(bad_order["nextMorphemes"], json!([]));
}

#[test]
fn derivation_flag_gates_pos_changing_rule_and_unlocks_target_templates() {
    let session = session_of(&build_snapshot(false, false));

    let no_deriv = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert!(!has_entry(&no_deriv, "entry-deriv-er"));

    let with_deriv = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert!(has_entry(&with_deriv, "entry-deriv-er"));
    let deriv_id = rule_id_for(&with_deriv, "entry-deriv-er");

    // Applying V -> N derivation changes currentPos to "n" and unlocks noun Number suffix (-s).
    let derived = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": deriv_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(derived["valid"], true);
    assert_eq!(derived["canEnd"], true);
    assert_eq!(derived["currentPos"]["abbreviation"], "n");
    assert!(has_entry(&derived, "entry-num-s"));
}

#[test]
fn compounding_respects_flag_and_before_compounding_constraints() {
    let blocked = session_of(&build_snapshot(false, false));
    let no_cmp = ask(
        &blocked,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert!(!has_compound(&no_cmp));

    let with_cmp = ask(
        &blocked,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    assert!(has_compound(&with_cmp));
    let cmp_id = compound_rule_id(&with_cmp);

    // Verb-Noun compound overrides output POS to noun.
    let after_cmp = ask(
        &blocked,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": cmp_id }],
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    assert_eq!(after_cmp["valid"], true);
    assert_eq!(after_cmp["currentPos"]["abbreviation"], "n");
    // max_apps == 1 by default: compound rule disappears after firing once.
    assert!(!has_compound(&after_cmp));

    // deriveBeforeCompounding governs the non-head, so a derived head may still compound when head_required_syn_fs matches.
    let (mut head_cmp_grammar, _) =
        compile_grammar(&build_snapshot(false, false)).expect("compiles");
    let cmp_idx = head_cmp_grammar
        .mrules
        .iter()
        .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
        .expect("compound rule");
    if let MorphRuleDef::Compounding(def) = &mut head_cmp_grammar.mrules[cmp_idx] {
        def.head_required_syn_fs = pg_featstruct::FsId(0);
        assert!(!def.derive_before_compounding);
    }
    let head_cmp_session = session_of_grammar(Arc::new(head_cmp_grammar));
    let deriv_id = rule_id_for(&with_cmp, "entry-deriv-er");
    let deriv_then_cmp = ask(
        &head_cmp_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": deriv_id }, { "ruleId": cmp_id }],
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    assert_eq!(deriv_then_cmp["valid"], true, "{deriv_then_cmp}");
    assert_eq!(deriv_then_cmp["currentPos"]["abbreviation"], "n");
}

#[test]
fn supplied_root_matches_official_root_of_same_stem_class_and_removed_root_errors() {
    let snapshot = build_snapshot(false, false);
    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let verb_entry = grammar
        .entries
        .iter()
        .find(|e| e.source_guid.as_deref() == Some("entry-verb-1"))
        .expect("verb entry");
    let verb_sig = identity_class_id(&grammar, verb_entry)
        .expect("verb stemClass")
        .as_str()
        .to_string();
    let grammar_arc = Arc::new(grammar);
    let scratch = session_of_grammar(Arc::clone(&grammar_arc));
    let scratch_lex = scratch.lexicon().expect("scratch lexicon");
    let added = scratch_lex
        .add(AddRequest {
            stem: "taka".into(),
            gloss: String::new(),
            signatures: vec![SignatureId::parse(&verb_sig).expect("sig parses")],
            expected_revision: None,
        })
        .expect("add supplied root");
    let supplied_id = added.value.id.as_str().to_string();
    let doc = scratch_lex.export_document();

    let session = session_of_grammar(Arc::clone(&grammar_arc));
    let lex_reply = ask_op(&session, "lexicon", json!({ "document": doc }));
    assert_eq!(lex_reply["type"], "result", "lexicon failed: {lex_reply}");

    let official = ask(&session, json!({ "root": { "entryGuid": "entry-verb-1" } }));
    let supplied = ask(
        &session,
        json!({ "root": { "suppliedEntry": supplied_id } }),
    );
    let abstract_class = ask(&session, json!({ "stemClass": verb_sig }));

    assert_eq!(supplied["valid"], true);
    assert_eq!(supplied["canEnd"], official["canEnd"]);
    assert_eq!(supplied["currentPos"], official["currentPos"]);
    assert_eq!(supplied["nextSlots"], official["nextSlots"]);
    assert_eq!(supplied["nextMorphemes"], official["nextMorphemes"]);
    assert_eq!(abstract_class["nextSlots"], official["nextSlots"]);
    assert_eq!(abstract_class["nextMorphemes"], official["nextMorphemes"]);

    // Clear lexicon: previously active supplied root now returns typed bad_request.
    let empty_scratch = session_of_grammar(grammar_arc);
    let empty_doc = empty_scratch
        .lexicon()
        .expect("empty lexicon")
        .export_document();
    let cleared = ask_op(&session, "lexicon", json!({ "document": empty_doc }));
    assert_eq!(cleared["type"], "result", "clear failed: {cleared}");

    let removed = ask(
        &session,
        json!({ "root": { "suppliedEntry": supplied_id } }),
    );
    assert_eq!(removed["type"], "error");
    assert_eq!(removed["reason"], "unknown_supplied_root");
}

#[test]
fn surface_order_supports_prefix_exploration_without_root_and_root_suffix_continuation() {
    let session = session_of(&build_snapshot(false, false));

    // No root yet in surface mode: outermost prefix slot (Subject) is offered first.
    let initial = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(initial["valid"], true);
    assert_eq!(initial["canEnd"], false);
    assert_eq!(initial["canTakeRoot"], true);
    assert!(has_entry(&initial, "entry-subj-ni"));
    assert!(!has_entry(&initial, "entry-tense-ta"));
    assert!(!has_entry(&initial, "entry-suf-o"));

    let subj_id = rule_id_for(&initial, "entry-subj-ni");
    let after_subj = ask(
        &session,
        json!({
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_subj["valid"], true);
    assert_eq!(after_subj["canEnd"], false);
    assert_eq!(after_subj["canTakeRoot"], true);
    assert!(has_entry(&after_subj, "entry-tense-ta"));

    // Root + suffix continuation in surface mode.
    let noun_start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(noun_start["valid"], true);
    assert_eq!(noun_start["canEnd"], true);
    assert!(has_entry(&noun_start, "entry-num-s"));

    // Prefix+suffix verb root in surface mode: morphemes=[] keeps required prefix visible.
    let verb_empty = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(verb_empty["valid"], true);
    assert_eq!(verb_empty["canEnd"], false);
    assert!(has_entry(&verb_empty, "entry-subj-ni"));
    assert!(has_entry(&verb_empty, "entry-tense-ta"));
    assert!(has_entry(&verb_empty, "entry-suf-o"));

    let tense_id = rule_id_for(&verb_empty, "entry-tense-ta");
    let suf_id = rule_id_for(&verb_empty, "entry-suf-o");

    // Full left-to-right surface sequence [subj, tense, suf] validates identically to firing [suf, tense, subj].
    let full_surface = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }, { "ruleId": tense_id }, { "ruleId": suf_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(full_surface["valid"], true);
    assert_eq!(full_surface["canEnd"], true);

    // Skipping required Subject prefix leaves canEnd: false.
    let missing_subj = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": tense_id }, { "ruleId": suf_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(missing_subj["valid"], true);
    assert_eq!(missing_subj["canEnd"], false);

    // Suffix followed by prefix is illegal in surface order.
    let reversed = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": suf_id }, { "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(reversed["valid"], false);
    assert_eq!(reversed["canEnd"], false);
    assert_eq!(reversed["nextMorphemes"], json!([]));
}

#[test]
fn max_apps_co_occurrence_and_excluded_mpr_filter_continuations() {
    let snapshot = build_snapshot(false, false);
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");

    grammar.mpr_names.push("no_fut".into());
    grammar.mpr_features.push(MprFeatureDef {
        xml_id: "mpr-no-fut".into(),
        name: "no_fut".into(),
        abbreviation: None,
        description: None,
    });
    let no_fut_id = MprId(0);

    let verb_idx = grammar
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-verb-1"))
        .expect("verb entry");
    let tense_rule_idx = grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                grammar.morphemes[m.0 as usize]
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == "entry-tense-ta")
            })
        })
        .expect("tense rule");
    let suf_morpheme = grammar
        .mrules
        .iter()
        .find_map(|r| {
            let m = r.morpheme()?;
            let owner = grammar.morphemes[m.0 as usize].owner.as_ref()?;
            (owner.entry_guid == "entry-suf-o").then_some(m)
        })
        .expect("suf morpheme");

    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[tense_rule_idx] {
        let tense_m = def.morpheme;
        def.allomorphs[0].excluded_mpr.insert(no_fut_id);
        grammar.morphemes[tense_m.0 as usize]
            .co_occurrence
            .push(MorphemeCoOccurrenceRuleDef {
                require: false,
                others: vec![suf_morpheme],
                adjacency: CoOccurrenceAdjacency::Anywhere,
                source_guid: None,
            });
    }

    let mut excluded_mpr = MprSet::EMPTY;
    excluded_mpr.insert(no_fut_id);

    let baseline_session = session_of_grammar(Arc::new(
        compile_grammar(&snapshot).expect("snapshot compiles").0,
    ));
    let baseline = ask(
        &baseline_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let suf_id = rule_id_for(&baseline, "entry-suf-o");

    // Co-occurrence excludes tense after suf-o.
    let cooc_session = session_of_grammar(Arc::new(grammar));
    let after_suf = ask(
        &cooc_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": suf_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_suf["valid"], true);
    assert!(!has_entry(&after_suf, "entry-tense-ta"));

    // Excluded MPR feature on the verb root itself removes tense immediately.
    let (mut mpr_grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    mpr_grammar.mpr_names.push("no_fut".into());
    mpr_grammar.mpr_features.push(MprFeatureDef {
        xml_id: "mpr-no-fut".into(),
        name: "no_fut".into(),
        abbreviation: None,
        description: None,
    });
    if let MorphRuleDef::AffixProcess(def) = &mut mpr_grammar.mrules[tense_rule_idx] {
        def.allomorphs[0].excluded_mpr.insert(no_fut_id);
    }
    mpr_grammar.entries[verb_idx].mpr = excluded_mpr;
    let mpr_session = session_of_grammar(Arc::new(mpr_grammar));
    let blocked_by_mpr = ask(
        &mpr_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert!(!has_entry(&blocked_by_mpr, "entry-tense-ta"));

    // Explicit max_apps == 2 on a derivational rule allows 2 applications and blocks the 3rd.
    let (mut cap_grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let deriv_idx = cap_grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                cap_grammar.morphemes[m.0 as usize]
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == "entry-deriv-er")
            })
        })
        .expect("deriv rule");
    if let MorphRuleDef::AffixProcess(def) = &mut cap_grammar.mrules[deriv_idx] {
        def.max_apps = 2;
        def.required_syn_fs = pg_featstruct::FsId(0);
    }
    let cap_session = session_of_grammar(Arc::new(cap_grammar));
    let cap_start = ask(
        &cap_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let deriv_id = rule_id_for(&cap_start, "entry-deriv-er");
    let once = ask(
        &cap_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": deriv_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(once["valid"], true);
    assert!(has_entry(&once, "entry-deriv-er"));
    let twice = ask(
        &cap_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": deriv_id }, { "ruleId": deriv_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(twice["valid"], true);
    assert!(!has_entry(&twice, "entry-deriv-er"));
    let thrice = ask(
        &cap_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": deriv_id }, { "ruleId": deriv_id }, { "ruleId": deriv_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(thrice["valid"], false);
}

#[test]
fn constrain_matches_on_pgpack_v2_roundtrip() {
    let snapshot = build_snapshot(false, false);
    let direct = session_of(&snapshot);
    let direct_ready = direct.ready();
    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let encoded = encode_runtime_payload(&grammar).expect("runtime encodes");
    let sem = snapshot.grammar_hash();
    let ws = snapshot.writing_system_digest();
    let id = GrammarIdParts::new(
        &GrammarSource {
            semantic_hash: sem.clone(),
            writing_system_digest: Some(ws.clone()),
        },
        &direct_ready.engine,
    )
    .id();
    let source = GrammarSource {
        semantic_hash: sem,
        writing_system_digest: Some(ws),
    };
    let trace_meta = pg_service::rich_trace::TraceMetadata {
        source_kind: "snapshot".to_string(),
        grammar_hash_semantics: Some("snapshot".to_string()),
        ..Default::default()
    };
    let pack_meta = build_pack_metadata(id.clone(), &source, &trace_meta, encoded.catalog);
    let meta_bytes = encode_pack_metadata(&pack_meta).expect("metadata encodes");
    let manifest = pg_pack::PackManifest {
        manifest_schema_version: pg_pack::MANIFEST_SCHEMA_VERSION,
        grammar_id: id,
        package_fingerprint: pg_pack::fingerprint_v2_hex(
            &encoded.bytes,
            b"",
            Some(&meta_bytes),
            None,
            None,
        ),
        required_runtime_features: pg_pack::RequiredRuntimeFeatures {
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
    let pack_bytes = pg_pack::write_pack_v2(
        &manifest,
        &pg_pack::PackV2Sections {
            runtime_payload: &encoded.bytes,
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
    .expect("pack writes");
    let read = pg_pack::read_pack(&pack_bytes).expect("pack reads");
    let packed = Session::open_pack(
        &read,
        &pg_pack::PackLimits::untrusted_native(),
        EngineConfig::cli(),
    )
    .expect("pack opens");

    for req in [
        json!({ "root": { "entryGuid": "entry-verb-1" } }),
        json!({ "order": "surface" }),
    ] {
        assert_eq!(ask(&packed, req.clone()), ask(&direct, req));
    }
}

#[test]
fn non_final_template_cannot_end_or_cross_blocking_stratum() {
    use pg_grammar::model::{
        MRuleId, PartialMorphemeReason, StratumDef, StratumId, TableId, TemplateId,
    };
    let snapshot = build_snapshot(false, false);
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");

    // Mark Verb template non-final and add a blocking second stratum with a compounding rule.
    let verb_tmpl_idx = grammar
        .templates
        .iter()
        .position(|t| t.source_guid.as_deref() == Some("tmpl-verb"))
        .expect("verb template");
    grammar.templates[verb_tmpl_idx].is_final = false;

    let cmp_idx = grammar
        .mrules
        .iter()
        .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
        .expect("compound rule");
    let cmp_id = MRuleId(cmp_idx as u32);
    let deriv_idx = grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                grammar.morphemes[m.0 as usize]
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == "entry-deriv-er")
            })
        })
        .expect("deriv rule");
    let deriv_id = MRuleId(deriv_idx as u32);

    // Move deriv and compound into stratum 1 (outer stratum) so stratum 0 is the blocking final-template boundary.
    grammar.strata[0]
        .mrules
        .retain(|&r| r != cmp_id && r != deriv_id);
    let outer_stratum = grammar.strata.len() as u8;
    grammar.strata.push(StratumDef {
        name: Some("Outer".into()),
        table: TableId(0),
        mrule_order: pg_grammar::model::MorphRuleOrder::Unordered,
        prules: Vec::new(),
        mrules: vec![deriv_id, cmp_id],
        templates: Vec::new(),
        entries: Vec::new(),
    });
    if let Some(m) = grammar.mrules[deriv_idx].morpheme() {
        grammar.morphemes[m.0 as usize].stratum = StratumId(outer_stratum);
    }

    // Without prules, stratum 0 is non-blocking so `Some(false)` crosses intact and blocks partial rules.
    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[deriv_idx] {
        def.partial_reason = Some(PartialMorphemeReason::Unspecified);
    }
    let session = session_of_grammar(Arc::new(grammar));
    let start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    let suf_id = rule_id_for(&start, "entry-suf-o");
    let tense_id = rule_id_for(&start, "entry-tense-ta");
    let subj_id = rule_id_for(&start, "entry-subj-ni");

    let after_nonfinal = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": suf_id }, { "ruleId": tense_id }, { "ruleId": subj_id }],
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    assert_eq!(after_nonfinal["valid"], true);
    assert_eq!(
        after_nonfinal["canEnd"], false,
        "non-final template must not report canEnd: true: {after_nonfinal}"
    );
    assert!(
        !has_entry(&after_nonfinal, "entry-deriv-er"),
        "partial rule must be prohibited after non-final template: {after_nonfinal}"
    );
    // A non-partial rule (compound) IS allowed across a non-blocking stratum, and clears is_last_applied_rule_final -> canEnd: true.
    assert!(
        has_compound(&after_nonfinal),
        "non-partial compound rule should remain allowed after non-final template: {after_nonfinal}"
    );

    // Unused import guard for TemplateId.
    let _ = TemplateId(0);
}

#[test]
fn realizational_rule_updates_syn_fs_and_bound_root_requires_affix() {
    use pg_featstruct::{FeatureStructBuilder, FeatureValue as FsVal, SymbolBits};
    use pg_grammar::model::{
        AffixAllomorphDef, AllomorphId, MRuleId, MorphemeId, RealizationalRuleDef, StratumId,
        TableId,
    };
    let snapshot = build_snapshot(false, false);
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");

    // Mark noun root as bound -> bare noun cannot end until affixed.
    let noun_idx = grammar
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-noun-1"))
        .expect("noun entry");
    grammar.entries[noun_idx].allomorphs[0].is_bound = true;

    // Attach a realizational rule that sets Number=pl via `real_fs` (no POS constraint).
    let mut b = FeatureStructBuilder::new();
    let mut pl_bits = SymbolBits::EMPTY;
    pl_bits.set(1);
    let real_fs_id = if let Some(head) = grammar.syn_features.head {
        let mut inner = FeatureStructBuilder::new();
        let num_feat = pg_featstruct::FeatId(head.0 + 1);
        inner.add(num_feat, FsVal::Symbolic(pl_bits));
        b.add(head, FsVal::Complex(inner.build()));
        grammar.fs_interner.intern(b.build())
    } else {
        pg_featstruct::FsId(0)
    };
    let real_morph_id = MorphemeId(grammar.morphemes.len() as u32);
    grammar.morphemes.push(pg_grammar::model::MorphemeInfo {
        xml_key: "real-pl".into(),
        source_msa_guid: None,
        source_msa_class: None,
        source_infl_type_guid: None,
        owner: None,
        morph_id: Some("REAL_PL".into()),
        gloss: Some("RPL".into()),
        stratum: StratumId(0),
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });
    let real_allo_id = AllomorphId(grammar.allomorph_owners.len() as u32);
    let real_rule_id = MRuleId(grammar.mrules.len() as u32);
    grammar
        .allomorph_owners
        .push(pg_grammar::model::AllomorphOwner::Affix(real_rule_id, 0));
    grammar
        .allomorph_sources
        .push(pg_grammar::model::AllomorphSource {
            form_guids: Vec::new(),
            form_texts: vec![Some("-rpl".into())],
            omitted: false,
            placement: pg_grammar::model::SourceMorphPlacement::Append,
        });
    grammar
        .mrules
        .push(MorphRuleDef::Realizational(RealizationalRuleDef {
            morpheme: real_morph_id,
            name: Some("RealPl".into()),
            blockable: false,
            required_syn_fs: pg_featstruct::FsId(0),
            real_fs: real_fs_id,
            allomorphs: vec![AffixAllomorphDef {
                id: real_allo_id,
                xml_key: "real-pl-allo".into(),
                required_syn_fs: pg_featstruct::FsId(0),
                required_mpr: MprSet::EMPTY,
                excluded_mpr: MprSet::EMPTY,
                out_mpr: MprSet::EMPTY,
                environments: Vec::new(),
                env_guids: Vec::new(),
                co_occurrence: Vec::new(),
                properties: Vec::new(),
                vars: pg_grammar::model::VarTable::default(),
                lhs: Vec::new(),
                rhs: Vec::new(),
                redup_hint: pg_grammar::model::ReduplicationHint::Implicit,
            }],
        }));
    grammar.strata[0].mrules.push(real_rule_id);
    let _ = TableId(0);

    let session = session_of_grammar(Arc::new(grammar));
    let bare_bound = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(bare_bound["valid"], true);
    assert_eq!(
        bare_bound["canEnd"], false,
        "lone bound root must report canEnd: false: {bare_bound}"
    );
    assert!(
        bare_bound["nextMorphemes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["gloss"] == "RPL"),
        "realizational rule should be offered: {bare_bound}"
    );
    let rpl_id = bare_bound["nextMorphemes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["gloss"] == "RPL")
        .unwrap()["ruleId"]
        .as_str()
        .unwrap()
        .to_string();
    let after_rpl = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "morphemes": [{ "ruleId": rpl_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_rpl["valid"], true);
    assert_eq!(after_rpl["canEnd"], true);
}

#[test]
fn output_prod_restrictions_mpr_and_obligatory_features_are_enforced() {
    let snapshot = build_snapshot(false, false);
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");

    grammar.mpr_names.push("from_cmp".into());
    grammar.mpr_features.push(MprFeatureDef {
        xml_id: "mpr-from-cmp".into(),
        name: "from_cmp".into(),
        abbreviation: None,
        description: None,
    });
    let from_cmp = MprId(0);

    // Compound sets output_prod_restrictions_mpr = {from_cmp}; noun -s excludes {from_cmp}.
    let cmp_idx = grammar
        .mrules
        .iter()
        .position(|r| matches!(r, MorphRuleDef::Compounding(_)))
        .expect("compound rule");
    if let MorphRuleDef::Compounding(def) = &mut grammar.mrules[cmp_idx] {
        def.output_prod_restrictions_mpr.insert(from_cmp);
    }
    let num_idx = grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                grammar.morphemes[m.0 as usize]
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == "entry-num-s")
            })
        })
        .expect("num rule");
    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[num_idx] {
        def.allomorphs[0].excluded_mpr.insert(from_cmp);
    }

    // Also add an obligatory head feature on entry-suf-o when missing from verb root.
    let suf_idx = grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                grammar.morphemes[m.0 as usize]
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == "entry-suf-o")
            })
        })
        .expect("suf rule");
    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[suf_idx] {
        // Impossible synthetic FeatId not present in root syn_fs.
        def.obligatory_features.push(pg_featstruct::FeatId(99));
    }

    let session = session_of_grammar(Arc::new(grammar));
    let start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    let cmp_id = compound_rule_id(&start);
    let after_cmp = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": cmp_id }],
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    assert_eq!(after_cmp["valid"], true);
    assert!(
        !has_entry(&after_cmp, "entry-num-s"),
        "output_prod_restrictions_mpr should exclude -s: {after_cmp}"
    );

    let suf_id = rule_id_for(&start, "entry-suf-o");
    let tense_id = rule_id_for(&start, "entry-tense-ta");
    let subj_id = rule_id_for(&start, "entry-subj-ni");
    let after_suf_subj = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": suf_id }, { "ruleId": tense_id }, { "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_suf_subj["valid"], true);
    assert_eq!(
        after_suf_subj["canEnd"], false,
        "unsatisfied obligatory feature must keep canEnd: false: {after_suf_subj}"
    );
}

#[test]
fn surface_order_prefix_before_required_suffix_stays_valid_and_pending() {
    let mut snapshot = build_snapshot(false, false);
    let verb_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .expect("pos-verb");
    for slot in &mut verb_pos.affix_slots {
        match slot.guid.as_str() {
            "slot-suf" => slot.optional = false,
            "slot-subj" | "slot-tense" => slot.optional = true,
            _ => {}
        }
    }

    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let grammar = Arc::new(grammar);
    let verb_entry = grammar
        .entries
        .iter()
        .find(|e| e.source_guid.as_deref() == Some("entry-verb-1"))
        .expect("verb entry");
    let verb_sig = identity_class_id(&grammar, verb_entry)
        .expect("verb stem class")
        .as_str()
        .to_string();
    let session = session_of_grammar(grammar);

    // Discover rule IDs in firing order where required suffix slot is emitted first.
    let firing_start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let suf_id = rule_id_for(&firing_start, "entry-suf-o");
    let after_suf = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "firing",
            "morphemes": [{ "ruleId": suf_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let tense_id = rule_id_for(&after_suf, "entry-tense-ta");
    let subj_id = rule_id_for(&after_suf, "entry-subj-ni");

    // Prefix-only surface sequence before a required suffix slot stays valid with canEnd: false.
    let prefix_only = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(prefix_only["valid"], true, "{prefix_only}");
    assert_eq!(prefix_only["canEnd"], false, "{prefix_only}");
    assert!(
        prefix_only["nextSlots"]
            .as_array()
            .expect("nextSlots")
            .iter()
            .any(|s| s["guid"].as_str() == Some("slot-suf")),
        "nextSlots must include required suffix slot: {prefix_only}"
    );
    assert!(has_entry(&prefix_only, "entry-suf-o"), "{prefix_only}");

    // Two prefixes in outermost-to-innermost surface order stay valid with suffix still pending.
    let two_prefixes = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }, { "ruleId": tense_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(two_prefixes["valid"], true, "{two_prefixes}");
    assert_eq!(two_prefixes["canEnd"], false, "{two_prefixes}");
    assert!(has_entry(&two_prefixes, "entry-suf-o"), "{two_prefixes}");

    // Supplying the required suffix after the prefix completes the word.
    let complete = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }, { "ruleId": suf_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(complete["valid"], true, "{complete}");
    assert_eq!(complete["canEnd"], true, "{complete}");

    // Abstract stemClass behaves identically to root.
    let by_class = ask(
        &session,
        json!({
            "stemClass": verb_sig,
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(by_class["valid"], true, "{by_class}");
    assert_eq!(by_class["canEnd"], false, "{by_class}");
    assert!(has_entry(&by_class, "entry-suf-o"), "{by_class}");

    // Reversed prefix order stays invalid.
    let bad_prefix_order = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": tense_id }, { "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(bad_prefix_order["valid"], false, "{bad_prefix_order}");

    // Wrong-POS root with verb prefix stays invalid.
    let wrong_pos = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(wrong_pos["valid"], false, "{wrong_pos}");
}

#[test]
fn surface_order_merges_required_suffix_template_with_optional_template() {
    let mut snapshot = build_snapshot(false, false);
    let slot_req_suf = AffixSlot {
        guid: "slot-req-suf".into(),
        name: "RequiredFinal".into(),
        optional: false,
    };
    let verb_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-verb")
        .expect("pos-verb");
    for slot in &mut verb_pos.affix_slots {
        if slot.guid == "slot-subj" || slot.guid == "slot-tense" || slot.guid == "slot-suf" {
            slot.optional = true;
        }
    }
    verb_pos.affix_slots.push(slot_req_suf.clone());
    // Second verb template requires `slot-req-suf` after the shared optional `slot-subj` prefix.
    verb_pos.affix_templates.push(AffixTemplate {
        guid: "tmpl-verb-req-suf".into(),
        name: "VerbReqSuf".into(),
        is_final: false,
        disabled: false,
        prefix_slots: vec!["slot-subj".into()],
        suffix_slots: vec!["slot-req-suf".into()],
    });
    snapshot.lexicon.entries.push(LexEntry {
        guid: "entry-req-suf-e".into(),
        citation_form: vec![ws("en", "-e")],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![simple_allo("all-req-suf-e", MorphType::Suffix, "e")],
        msas: vec![Msa::Inflectional {
            guid: "msa-req-suf-e".into(),
            part_of_speech: Some("pos-verb".into()),
            slots: vec!["slot-req-suf".into()],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-req-suf-e", "REQ", "msa-req-suf-e")],
        entry_refs: Vec::new(),
    });

    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let session = session_of_grammar(Arc::new(grammar));

    let start = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let subj_id = rule_id_for(&start, "entry-subj-ni");

    // First template allows ending after `subj_id`, while the second template requires `slot-req-suf`.
    let reply = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(reply["valid"], true, "{reply}");
    assert_eq!(reply["canEnd"], true, "{reply}");
    assert!(
        reply["nextSlots"]
            .as_array()
            .expect("nextSlots")
            .iter()
            .any(|s| s["guid"].as_str() == Some("slot-req-suf")),
        "nextSlots must include required suffix slot from second template: {reply}"
    );
    assert!(
        has_entry(&reply, "entry-req-suf-e"),
        "nextMorphemes must include required suffix rule from second template: {reply}"
    );
}

#[test]
fn compact_false_preserves_full_fields_and_compact_true_omits_heavy_fields() {
    let session = session_of(&build_snapshot(false, false));

    let default_ans = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": true,
        }),
    );
    let full_ans = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": true,
            "compact": false,
        }),
    );
    let compact_ans = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": true,
            "compact": true,
        }),
    );

    assert_eq!(default_ans, full_ans);
    assert_eq!(compact_ans["type"], "result");
    assert_eq!(compact_ans["valid"], full_ans["valid"]);
    assert_eq!(compact_ans["canEnd"], full_ans["canEnd"]);
    assert_eq!(compact_ans["currentPos"], full_ans["currentPos"]);
    assert_eq!(compact_ans["nextSlots"], full_ans["nextSlots"]);

    let full_items = full_ans["nextMorphemes"].as_array().expect("full items");
    let compact_items = compact_ans["nextMorphemes"]
        .as_array()
        .expect("compact items");
    assert_eq!(compact_items.len(), full_items.len());
    assert!(full_items.iter().any(|m| m["kind"] == "affix"));
    assert!(full_items.iter().any(|m| m["kind"] == "compound"));

    for (full, compact) in full_items.iter().zip(compact_items.iter()) {
        assert!(full.get("forms").is_some(), "full must keep forms: {full}");
        assert!(
            full.get("features").is_some(),
            "full must keep features: {full}"
        );
        if full["kind"] == "affix" {
            assert!(
                full.get("senseGuid").is_some(),
                "full affix must keep senseGuid: {full}"
            );
            assert!(
                full.get("gloss").is_some(),
                "full affix must keep gloss: {full}"
            );
        }
        for omitted in ["forms", "gloss", "features", "senseGuid"] {
            assert!(
                compact.get(omitted).is_none(),
                "compact must omit {omitted}: {compact}"
            );
        }
        for kept in ["ruleId", "kind", "slotGuid", "side", "outPos"] {
            assert_eq!(
                compact.get(kept),
                full.get(kept),
                "compact must preserve {kept}: full={full} compact={compact}"
            );
        }
    }

    // Surface prefix exploration honors compact as well.
    let surface_compact = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
            "compact": true,
        }),
    );
    let surface_items = surface_compact["nextMorphemes"]
        .as_array()
        .expect("surface compact items");
    assert!(!surface_items.is_empty());
    for item in surface_items {
        for omitted in ["forms", "gloss", "features", "senseGuid"] {
            assert!(item.get(omitted).is_none(), "{omitted} in {item}");
        }
        assert!(item.get("ruleId").is_some());
        assert!(item.get("kind").is_some());
    }
}

#[test]
fn prune_dead_ends_drops_unreachable_rules_and_terminates_on_cycle() {
    let snapshot = build_snapshot(false, false);
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");

    // Mark the derivational rule with an unsatisfiable obligatory feature so it can never reach canEnd: true.
    let deriv_idx = grammar
        .mrules
        .iter()
        .position(|r| {
            r.morpheme().is_some_and(|m| {
                grammar.morphemes[m.0 as usize]
                    .owner
                    .as_ref()
                    .is_some_and(|o| o.entry_guid == "entry-deriv-er")
            })
        })
        .expect("deriv rule");
    if let MorphRuleDef::AffixProcess(def) = &mut grammar.mrules[deriv_idx] {
        def.obligatory_features.push(pg_featstruct::FeatId(99));
    }

    let session = session_of_grammar(Arc::new(grammar));
    let unpruned = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(unpruned["valid"], true);
    assert!(
        has_entry(&unpruned, "entry-deriv-er"),
        "default pruneDeadEnds=false must keep dead-end rule: {unpruned}"
    );

    let pruned = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
            "pruneDeadEnds": true,
        }),
    );
    assert_eq!(pruned["valid"], true);
    assert!(
        !has_entry(&pruned, "entry-deriv-er"),
        "pruneDeadEnds=true must drop dead-end rule: {pruned}"
    );
    assert!(
        has_entry(&pruned, "entry-subj-ni"),
        "valid template rule must survive pruning: {pruned}"
    );
    assert!(
        has_entry(&pruned, "entry-suf-o"),
        "valid optional suffix must survive pruning: {pruned}"
    );

    // Cyclic dead-end derivation (unlimited max_apps, self-looping POS, impossible obligatory feature) must terminate and be pruned.
    let (mut cyclic_grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    if let MorphRuleDef::AffixProcess(def) = &mut cyclic_grammar.mrules[deriv_idx] {
        def.max_apps = u16::MAX;
        def.required_syn_fs = pg_featstruct::FsId(0);
        def.out_syn_fs = pg_featstruct::FsId(0);
        def.obligatory_features.push(pg_featstruct::FeatId(99));
    }
    let cyclic_session = session_of_grammar(Arc::new(cyclic_grammar));
    let cyclic_pruned = ask(
        &cyclic_session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
            "pruneDeadEnds": true,
        }),
    );
    assert_eq!(cyclic_pruned["valid"], true);
    assert_eq!(cyclic_pruned["complete"], true);
    assert!(
        !has_entry(&cyclic_pruned, "entry-deriv-er"),
        "cyclic dead-end rule must be pruned within bounded lookahead: {cyclic_pruned}"
    );
}

#[test]
fn state_hash_is_deterministic_hex_and_omitted_when_invalid() {
    let session = session_of(&build_snapshot(false, false));

    let full = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let compact = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
            "compact": true,
            "pruneDeadEnds": true,
        }),
    );
    let h1 = full["stateHash"].as_str().expect("stateHash present");
    let h2 = compact["stateHash"].as_str().expect("stateHash present");
    assert_eq!(h1.len(), 16, "expected 16-char hex hash: {h1}");
    assert!(
        h1.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "expected lowercase hex hash: {h1}"
    );
    assert_eq!(
        h1, h2,
        "stateHash must depend only on walk states, not compact/pruneDeadEnds"
    );

    let suf_id = rule_id_for(&full, "entry-suf-o");
    let next = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": suf_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let h_next = next["stateHash"].as_str().expect("next stateHash");
    assert_ne!(h1, h_next, "advancing state must change stateHash");

    let invalid = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "morphemes": [{ "ruleId": suf_id }, { "ruleId": suf_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(invalid["valid"], false);
    assert!(
        invalid.get("stateHash").is_none(),
        "invalid answer must omit stateHash: {invalid}"
    );

    let surface_no_root = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let h_surface = surface_no_root["stateHash"]
        .as_str()
        .expect("no-root surface stateHash");
    assert_eq!(h_surface.len(), 16);
    assert_ne!(h_surface, h1);
}

#[test]
fn constrain_batch_matches_single_calls_and_enforces_limit() {
    let session = session_of(&build_snapshot(false, false));

    let empty = ask_op(&session, "constrainBatch", json!({ "requests": [] }));
    assert_eq!(empty["type"], "result");
    assert_eq!(empty["complete"], true);
    assert_eq!(empty["results"], json!([]));

    let r1 = json!({
        "root": { "entryGuid": "entry-verb-1" },
        "includeDerivation": true,
        "includeCompounding": true,
    });
    let r2 = json!({
        "order": "surface",
        "includeDerivation": false,
        "includeCompounding": false,
    });
    let r3 = json!({
        "root": { "entryGuid": "entry-noun-1" },
        "compact": true,
    });

    let batch = ask_op(
        &session,
        "constrainBatch",
        json!({ "requests": [r1.clone(), r2.clone(), r3.clone()] }),
    );
    assert_eq!(batch["type"], "result", "{batch}");
    assert_eq!(batch["complete"], true);
    assert!(batch.get("stopReason").is_none());
    let results = batch["results"].as_array().expect("results array");
    assert_eq!(results.len(), 3);

    for (i, req) in [r1, r2, r3].into_iter().enumerate() {
        let single = ask(&session, req);
        assert_eq!(results[i]["valid"], single["valid"]);
        assert_eq!(results[i]["canEnd"], single["canEnd"]);
        assert_eq!(results[i]["stateHash"], single["stateHash"]);
        assert_eq!(results[i]["nextSlots"], single["nextSlots"]);
        assert_eq!(results[i]["nextMorphemes"], single["nextMorphemes"]);
        assert_eq!(
            results[i]["compatibleStemClasses"],
            single["compatibleStemClasses"]
        );
    }

    let too_many: Vec<Value> = (0..1001)
        .map(|_| json!({ "order": "surface", "includeDerivation": false }))
        .collect();
    let refused = ask_op(&session, "constrainBatch", json!({ "requests": too_many }));
    assert_eq!(refused["type"], "error");
    assert_eq!(refused["code"], "bad_request");
    assert_eq!(refused["reason"], "too_many_requests");
}

#[test]
fn constrain_batch_shares_max_work_across_items() {
    let session = session_of(&build_snapshot(false, false));
    let root_ans = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let subj_rule = rule_id_for(&root_ans, "entry-subj-ni");
    let step_req = json!({
        "root": { "entryGuid": "entry-verb-1" },
        "morphemes": [{ "ruleId": subj_rule }],
        "includeDerivation": true,
        "includeCompounding": false,
    });

    // A single request succeeds within maxWork: 2.
    let mut single_req = step_req.clone();
    single_req["maxWork"] = json!(2);
    let single = ask(&session, single_req);
    assert_eq!(single["type"], "result", "{single}");
    assert_eq!(single["complete"], true, "{single}");
    assert!(single.get("stopReason").is_none(), "{single}");

    // Five identical 1-step requests share maxWork: 2 across the batch, so the third stops.
    let batch = ask_op(
        &session,
        "constrainBatch",
        json!({
            "maxWork": 2,
            "requests": [step_req, step_req, step_req, step_req, step_req],
        }),
    );
    assert_eq!(batch["type"], "result", "{batch}");
    assert_eq!(batch["complete"], false, "{batch}");
    assert_eq!(batch["stopReason"], "work_limit", "{batch}");
    let results = batch["results"].as_array().expect("results array");
    assert_eq!(results.len(), 3, "{batch}");
    assert_eq!(results[0]["complete"], true);
    assert_eq!(results[1]["complete"], true);
    assert_eq!(results[2]["complete"], false);
    assert_eq!(results[2]["stopReason"], "work_limit");
}

#[test]
fn compound_entries_report_non_head_pos_and_side() {
    let left_head = session_of(&build_snapshot(false, false));
    let ans_left = ask(
        &left_head,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "includeDerivation": false,
            "includeCompounding": true,
        }),
    );
    let cmp_left = ans_left["nextMorphemes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "compound")
        .expect("compound entry");
    assert_eq!(cmp_left["nonHeadPos"]["abbreviation"], "n", "{cmp_left}");
    assert_eq!(cmp_left["nonHeadSide"], "right", "{cmp_left}");

    for affix in ans_left["nextMorphemes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["kind"] == "affix")
    {
        assert!(affix.get("nonHeadPos").is_none(), "{affix}");
        assert!(affix.get("nonHeadSide").is_none(), "{affix}");
    }

    // Flip compound rule to head_last = true (non-head on the left).
    let mut right_snap = build_snapshot(false, false);
    if let CompoundRule::Endocentric { head_last, .. } =
        &mut right_snap.morphology.compound_rules[0]
    {
        *head_last = true;
    }
    let right_head = session_of(&right_snap);
    let ans_right = ask(
        &right_head,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "includeDerivation": false,
            "includeCompounding": true,
        }),
    );
    let cmp_right = ans_right["nextMorphemes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "compound")
        .expect("right-headed compound entry");
    assert_eq!(cmp_right["nonHeadPos"]["abbreviation"], "v", "{cmp_right}");
    assert_eq!(cmp_right["nonHeadSide"], "left", "{cmp_right}");
}

#[test]
fn bound_root_on_stem_class_matches_official_bound_root_and_rejects_conflicts() {
    let snapshot = build_snapshot(false, false);
    let (mut grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let noun_idx = grammar
        .entries
        .iter()
        .position(|e| e.source_guid.as_deref() == Some("entry-noun-1"))
        .expect("noun entry");
    grammar.entries[noun_idx].allomorphs[0].is_bound = true;
    let noun_sig = identity_class_id(&grammar, &grammar.entries[noun_idx])
        .expect("noun stem class")
        .as_str()
        .to_string();
    let session = session_of_grammar(Arc::new(grammar));

    let official_bound = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let class_bound = ask(
        &session,
        json!({
            "stemClass": noun_sig,
            "boundRoot": true,
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let class_free = ask(
        &session,
        json!({
            "stemClass": noun_sig,
            "boundRoot": false,
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(official_bound["canEnd"], false);
    assert_eq!(class_bound["canEnd"], false);
    assert_eq!(class_free["canEnd"], true);

    let num_id = rule_id_for(&class_bound, "entry-num-s");
    let affixed = ask(
        &session,
        json!({
            "stemClass": noun_sig,
            "boundRoot": true,
            "morphemes": [{ "ruleId": num_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(affixed["valid"], true);
    assert_eq!(affixed["canEnd"], true);

    let with_root = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-noun-1" },
            "boundRoot": true,
        }),
    );
    assert_eq!(with_root["type"], "error");
    assert_eq!(with_root["reason"], "conflicting_selector");

    let no_class = ask(
        &session,
        json!({
            "order": "surface",
            "boundRoot": true,
        }),
    );
    assert_eq!(no_class["type"], "error");
    assert_eq!(no_class["reason"], "conflicting_selector");
}

#[test]
fn surface_compatible_stem_classes_and_suffix_derivation_outer_prefix() {
    let mut snapshot = build_snapshot(false, false);
    let slot_noun_def = AffixSlot {
        guid: "slot-noun-def".into(),
        name: "Definite".into(),
        optional: true,
    };
    let noun_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-noun")
        .expect("pos-noun");
    noun_pos.affix_slots.push(slot_noun_def.clone());
    // Require noun suffix `-s` so we verify pending suffix slots stay visible behind outer prefix `def-`.
    noun_pos
        .affix_slots
        .iter_mut()
        .find(|s| s.guid == "slot-num")
        .unwrap()
        .optional = false;
    noun_pos.affix_templates[0]
        .prefix_slots
        .push(slot_noun_def.guid.clone());

    snapshot.lexicon.entries.push(LexEntry {
        guid: "entry-def-ka".into(),
        citation_form: vec![ws("en", "ka-")],
        lexeme_morph_type: MorphType::Prefix,
        allomorphs: vec![simple_allo("all-def-ka", MorphType::Prefix, "ka")],
        msas: vec![Msa::Inflectional {
            guid: "msa-def-ka".into(),
            part_of_speech: Some("pos-noun".into()),
            slots: vec![slot_noun_def.guid],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-def-ka", "DEF", "msa-def-ka")],
        entry_refs: Vec::new(),
    });

    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let verb_sig = identity_class_id(
        &grammar,
        grammar
            .entries
            .iter()
            .find(|e| e.source_guid.as_deref() == Some("entry-verb-1"))
            .unwrap(),
    )
    .unwrap()
    .as_str()
    .to_string();
    let noun_sig = identity_class_id(
        &grammar,
        grammar
            .entries
            .iter()
            .find(|e| e.source_guid.as_deref() == Some("entry-noun-1"))
            .unwrap(),
    )
    .unwrap()
    .as_str()
    .to_string();
    let session = session_of_grammar(Arc::new(grammar));

    // Empty surface prefix: compatibleStemClasses includes both verb and noun.
    let initial = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(initial["canTakeRoot"], true);
    let init_classes: Vec<&str> = initial["compatibleStemClasses"]
        .as_array()
        .expect("compatibleStemClasses")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(init_classes.contains(&verb_sig.as_str()), "{initial}");
    assert!(init_classes.contains(&noun_sig.as_str()), "{initial}");

    let def_id = rule_id_for(&initial, "entry-def-ka");
    let subj_id = rule_id_for(&initial, "entry-subj-ni");

    // Verb-only prefix `ni-` excludes noun class.
    let after_subj = ask(
        &session,
        json!({
            "order": "surface",
            "morphemes": [{ "ruleId": subj_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let subj_classes: Vec<&str> = after_subj["compatibleStemClasses"]
        .as_array()
        .expect("compatibleStemClasses")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(subj_classes.contains(&verb_sig.as_str()), "{after_subj}");
    assert!(!subj_classes.contains(&noun_sig.as_str()), "{after_subj}");

    // Noun outer prefix `ka-` includes noun always, and includes verb ONLY when includeDerivation=true (via -er).
    let after_def_no_deriv = ask(
        &session,
        json!({
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    let def_no_deriv_classes: Vec<&str> = after_def_no_deriv["compatibleStemClasses"]
        .as_array()
        .expect("compatibleStemClasses")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(def_no_deriv_classes.contains(&noun_sig.as_str()));
    assert!(!def_no_deriv_classes.contains(&verb_sig.as_str()));

    let after_def_with_deriv = ask(
        &session,
        json!({
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let def_with_deriv_classes: Vec<&str> = after_def_with_deriv["compatibleStemClasses"]
        .as_array()
        .expect("compatibleStemClasses")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(def_with_deriv_classes.contains(&noun_sig.as_str()));
    assert!(
        def_with_deriv_classes.contains(&verb_sig.as_str()),
        "verb must be compatible with noun prefix via V->N suffix derivation: {after_def_with_deriv}"
    );

    // Rooted surface walk: verb + outer noun prefix `ka-` waits for `-er` derivation when includeDerivation=true.
    let verb_ka_no_deriv = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }],
            "includeDerivation": false,
            "includeCompounding": false,
        }),
    );
    assert_eq!(verb_ka_no_deriv["valid"], false);

    let verb_ka = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(verb_ka["valid"], true, "{verb_ka}");
    assert_eq!(verb_ka["canEnd"], false, "{verb_ka}");
    assert!(
        has_entry(&verb_ka, "entry-deriv-er"),
        "pending outer prefix must offer V->N deriv suffix: {verb_ka}"
    );
    let deriv_id = rule_id_for(&verb_ka, "entry-deriv-er");

    // Supplying `[ka-, -er]` still requires noun suffix `-s` and keeps it visible in nextMorphemes.
    let verb_ka_er = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }, { "ruleId": deriv_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(verb_ka_er["valid"], true, "{verb_ka_er}");
    assert_eq!(verb_ka_er["canEnd"], false, "{verb_ka_er}");
    assert!(
        has_entry(&verb_ka_er, "entry-num-s"),
        "required noun suffix must remain pending after [ka-, -er]: {verb_ka_er}"
    );
    let num_id = rule_id_for(&verb_ka_er, "entry-num-s");

    // Completing `[ka-, -er, -s]` yields valid: true, canEnd: true.
    let verb_ka_er_s = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }, { "ruleId": deriv_id }, { "ruleId": num_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(verb_ka_er_s["valid"], true, "{verb_ka_er_s}");
    assert_eq!(verb_ka_er_s["canEnd"], true, "{verb_ka_er_s}");
}

#[test]
fn pending_suffix_derivations_cap_fails_open_with_incomplete_answer() {
    let mut snapshot = build_snapshot(false, false);
    let slot_noun_def = AffixSlot {
        guid: "slot-noun-def".into(),
        name: "Definite".into(),
        optional: true,
    };
    let noun_pos = snapshot
        .morphology
        .parts_of_speech
        .iter_mut()
        .find(|p| p.guid == "pos-noun")
        .expect("pos-noun");
    noun_pos.affix_slots.push(slot_noun_def.clone());
    noun_pos.affix_templates[0]
        .prefix_slots
        .push(slot_noun_def.guid.clone());

    snapshot.lexicon.entries.push(LexEntry {
        guid: "entry-def-ka".into(),
        citation_form: vec![ws("en", "ka-")],
        lexeme_morph_type: MorphType::Prefix,
        allomorphs: vec![simple_allo("all-def-ka", MorphType::Prefix, "ka")],
        msas: vec![Msa::Inflectional {
            guid: "msa-def-ka".into(),
            part_of_speech: Some("pos-noun".into()),
            slots: vec![slot_noun_def.guid],
            features: None,
            exception_features: Vec::new(),
        }],
        senses: vec![simple_sense("sense-def-ka", "DEF", "msa-def-ka")],
        entry_refs: Vec::new(),
    });

    // Remove V->N derivation so none of the first 64 explored states enable the noun prefix.
    snapshot
        .lexicon
        .entries
        .retain(|e| e.guid != "entry-deriv-er");

    // Add 70 distinct V -> V derivational suffixes to exceed the 64-state pending search cap.
    for i in 0..70 {
        let entry_guid = format!("entry-v-deriv-{i}");
        let msa_guid = format!("msa-v-deriv-{i}");
        let form = format!("d{i}");
        snapshot.lexicon.entries.push(LexEntry {
            guid: entry_guid,
            citation_form: vec![ws("en", &format!("-{form}"))],
            lexeme_morph_type: MorphType::Suffix,
            allomorphs: vec![simple_allo(
                &format!("all-v-deriv-{i}"),
                MorphType::Suffix,
                &form,
            )],
            msas: vec![Msa::Derivational {
                guid: msa_guid.clone(),
                from_part_of_speech: Some("pos-verb".into()),
                to_part_of_speech: Some("pos-verb".into()),
                from_features: None,
                to_features: None,
                from_inflection_class: None,
                to_inflection_class: None,
                from_exception_features: Vec::new(),
                to_exception_features: Vec::new(),
                from_stem_name: None,
            }],
            senses: vec![simple_sense(
                &format!("sense-v-deriv-{i}"),
                "DERIV",
                &msa_guid,
            )],
            entry_refs: Vec::new(),
        });
    }

    let (grammar, _) = compile_grammar(&snapshot).expect("snapshot compiles");
    let verb_sig = identity_class_id(
        &grammar,
        grammar
            .entries
            .iter()
            .find(|e| e.source_guid.as_deref() == Some("entry-verb-1"))
            .unwrap(),
    )
    .unwrap()
    .as_str()
    .to_string();
    let session = session_of_grammar(Arc::new(grammar));

    let initial = ask(
        &session,
        json!({
            "order": "surface",
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    let def_id = rule_id_for(&initial, "entry-def-ka");

    // Rooted surface walk must fail open (never valid: false, complete: true) when capped.
    let verb_ka = ask(
        &session,
        json!({
            "root": { "entryGuid": "entry-verb-1" },
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(verb_ka["valid"], true, "{verb_ka}");
    assert_eq!(verb_ka["complete"], false, "{verb_ka}");
    assert_eq!(verb_ka["stopReason"], "work_limit", "{verb_ka}");
    assert!(verb_ka.get("stateHash").is_none(), "{verb_ka}");

    // No-root surface walk must keep the unproved verb stem class and mark incomplete.
    let after_def = ask(
        &session,
        json!({
            "order": "surface",
            "morphemes": [{ "ruleId": def_id }],
            "includeDerivation": true,
            "includeCompounding": false,
        }),
    );
    assert_eq!(after_def["valid"], true, "{after_def}");
    assert_eq!(after_def["complete"], false, "{after_def}");
    assert_eq!(after_def["stopReason"], "work_limit", "{after_def}");
    assert!(after_def.get("stateHash").is_none(), "{after_def}");
    let classes: Vec<&str> = after_def["compatibleStemClasses"]
        .as_array()
        .expect("compatibleStemClasses")
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(
        classes.contains(&verb_sig.as_str()),
        "capped class must be conservatively retained: {after_def}"
    );
}
