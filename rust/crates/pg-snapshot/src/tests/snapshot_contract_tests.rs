use super::super::*;
use crate::common::WsForm;
use crate::feature::{
    ClosedFeature, FeatureStructure, FeatureSystem, FeatureValue, FeatureValueKind,
    FeatureValueSymbol,
};
use crate::lexicon::{Allomorph, LexEntry, Lexicon, Msa, Sense};
use crate::morphology::{MorphType, Morphology, ParserParameters, PartOfSpeech};
use crate::phonology::{Phoneme, Phonology};

fn ws(ws: &str, form: &str) -> WsForm {
    WsForm {
        ws: ws.to_string(),
        form: form.to_string(),
    }
}

#[test]
fn streaming_grammar_hash_matches_pretty_json_digest() {
    use sha2::{Digest, Sha256};
    let mut escaped = sample_snapshot();
    escaped.project.name = "quotes \" slash \\ newline\n\u{2603}".into();
    let fixture = Snapshot::from_json(include_str!(
        "../../../../../docs/formats/examples/trace-details-v2-sample.snapshot.json"
    ))
    .unwrap();
    for snapshot in [sample_snapshot(), escaped, fixture] {
        let json = serde_json::to_string_pretty(&GrammarHashInput::from(&snapshot)).unwrap();
        let expected = format!("{:x}", Sha256::digest(json.as_bytes()));
        assert_eq!(snapshot.grammar_hash(), expected);
    }
}

#[test]
fn grammar_hash_ignores_writing_systems_but_not_exemplars() {
    let mut snapshot = sample_snapshot();
    snapshot.project.exemplar_characters = vec!["a".into(), "ch".into()];
    let before = snapshot.grammar_hash();
    snapshot.project.writing_systems = vec![crate::WritingSystem {
        tag: "sen".into(),
        direction: Some(crate::Direction::Rtl),
        default_font: Some("Charis".into()),
        exemplar: None,
        auxiliary: None,
        punctuation: None,
    }];
    assert_eq!(snapshot.grammar_hash(), before);
    let mut hashed = serde_json::to_value(&snapshot.project).unwrap();
    let obj = hashed.as_object_mut().unwrap();
    obj.remove("name");
    obj.remove("writingSystems");
    assert_eq!(
        serde_json::to_value(ProjectHashInput::from(&snapshot.project)).unwrap(),
        hashed,
        "the hash input is the project less name and display-only writing systems"
    );
    snapshot.project.exemplar_characters.clear();
    assert_ne!(snapshot.grammar_hash(), before);
}

#[test]
fn grammar_hash_ignores_morphology_descriptions() {
    let mut snapshot = sample_snapshot();
    let before = snapshot.grammar_hash();
    snapshot.morphology.descriptions.insert(
        snapshot.morphology.parts_of_speech[0].guid.clone(),
        "Words that name entities".to_string(),
    );
    assert_eq!(snapshot.grammar_hash(), before);
    let mut hashed = serde_json::to_value(&snapshot.morphology).unwrap();
    hashed.as_object_mut().unwrap().remove("descriptions");
    assert_eq!(
        serde_json::to_value(MorphologyHashInput::from(&snapshot.morphology)).unwrap(),
        hashed
    );
}

#[test]
fn grammar_hash_and_digest_ignore_phonology_descriptions() {
    let mut snapshot = sample_snapshot();
    assert!(!snapshot.to_json().contains("\"descriptions\""));
    let hash_before = snapshot.grammar_hash();
    let digest_before = snapshot.grammar_digest();
    snapshot.phonology.descriptions.insert(
        snapshot.phonology.phonemes[0].guid.clone(),
        "Low central vowel".to_string(),
    );
    assert_eq!(snapshot.grammar_hash(), hash_before);
    assert_eq!(snapshot.grammar_digest(), digest_before);
    let mut hashed = serde_json::to_value(&snapshot.phonology).unwrap();
    hashed.as_object_mut().unwrap().remove("descriptions");
    assert_eq!(
        serde_json::to_value(PhonologyHashInput::from(&snapshot.phonology)).unwrap(),
        hashed
    );
    let round_tripped = Snapshot::from_json(&snapshot.to_json()).expect("snapshot round-trips");
    assert_eq!(
        round_tripped.phonology.descriptions,
        snapshot.phonology.descriptions
    );
}

#[test]
fn to_json_without_provenance_omits_key_and_reparses() {
    let mut snapshot = sample_snapshot();
    snapshot.phonology.descriptions.insert(
        snapshot.phonology.phonemes[0].guid.clone(),
        "Low central vowel".to_string(),
    );
    let full: serde_json::Value = serde_json::from_str(&snapshot.to_json()).unwrap();
    assert!(full.get("conversionProvenance").is_some());

    let reduced_json = snapshot.to_json_without_provenance();
    let reduced: serde_json::Value = serde_json::from_str(&reduced_json).unwrap();
    assert!(reduced.get("conversionProvenance").is_none());
    assert_eq!(
        reduced["phonology"]["descriptions"],
        full["phonology"]["descriptions"]
    );
    let reparsed = Snapshot::from_json(&reduced_json).expect("reduced snapshot parses");
    assert_eq!(reparsed.conversion_provenance.schema_version, 0);
    assert_eq!(
        reparsed.conversion_provenance.source_inventory_status,
        crate::SourceInventoryStatus::Unknown
    );
    assert_eq!(reparsed.phonology, snapshot.phonology);
    assert_eq!(reparsed.grammar_digest(), snapshot.grammar_digest());
}

#[test]
fn to_compact_json_minimal_provenance_is_compact_valid_and_preserves_hashes() {
    let mut snapshot = sample_snapshot();
    snapshot.phonology.descriptions.insert(
        snapshot.phonology.phonemes[0].guid.clone(),
        "Low central vowel".to_string(),
    );
    snapshot.conversion_provenance.source_inventory_status =
        crate::SourceInventoryStatus::ImportedComplete;
    snapshot.conversion_provenance.writing_systems_read = Some(true);
    snapshot
        .conversion_provenance
        .source_census
        .total_occurrences = 3;
    snapshot
        .conversion_provenance
        .source_census
        .class_occurrences
        .insert("LexEntry".to_string(), 3);
    let key = crate::InventoryKey::object(crate::InventoryKind::Entry, "entry-1");
    snapshot
        .conversion_provenance
        .graph_to_snapshot
        .authored
        .insert(key.clone());
    snapshot
        .conversion_provenance
        .source_objects
        .push(crate::RawSourceObject {
            ordinal: 1,
            class_name: "LexEntry".to_string(),
            raw_guid: "00000000-0000-0000-0000-000000000001".to_string(),
            canonical_guid: Some("00000000-0000-0000-0000-000000000001".to_string()),
            handled: true,
            inventory_kind: Some(crate::InventoryKind::Entry),
            retained: true,
            duplicate: false,
        });
    snapshot
        .conversion_provenance
        .import_load_decisions
        .push(crate::LoadDecision {
            subject: key,
            pipeline_stage: crate::LoadPipelineStage::Import,
            decision_ordinal: 0,
            context_key: String::new(),
            disposition: crate::LoadDisposition::Represented,
            loaded: Some(true),
            reason_code: crate::LoadReasonCode::Represented,
            effective_value_json: None,
            issue_code: None,
        });

    let full_json = snapshot.to_json();
    let minimal_json = snapshot.to_compact_json_minimal_provenance();
    assert!(
        !minimal_json.contains('\n'),
        "expected compact single-line JSON"
    );
    assert!(minimal_json.len() < full_json.len());

    let parsed: serde_json::Value = serde_json::from_str(&minimal_json).unwrap();
    let prov = &parsed["conversionProvenance"];
    assert_eq!(prov["schemaVersion"], 1);
    assert_eq!(prov["sourceInventoryStatus"], "importedComplete");
    assert_eq!(prov["writingSystemsRead"], true);
    assert_eq!(prov["sourceCensus"]["totalOccurrences"], 3);
    assert_eq!(prov["sourceObjects"], serde_json::json!([]));
    assert_eq!(prov["importLoadDecisions"], serde_json::json!([]));
    assert_eq!(prov["graphToSnapshot"]["authored"], serde_json::json!([]));

    let reparsed = Snapshot::from_json(&minimal_json).expect("minimal snapshot parses");
    assert!(reparsed.conversion_provenance.validate().is_ok());
    assert_eq!(reparsed.phonology, snapshot.phonology);
    assert_eq!(reparsed.grammar_hash(), snapshot.grammar_hash());
    assert_eq!(reparsed.grammar_digest(), snapshot.grammar_digest());
    assert_eq!(
        reparsed.conversion_provenance.writing_systems_read,
        Some(true)
    );
}

#[test]
fn to_compact_json_and_to_json_minimal_provenance_preserve_hashes_and_contract() {
    let mut snapshot = sample_snapshot();
    snapshot.conversion_provenance.source_inventory_status =
        crate::SourceInventoryStatus::ImportedComplete;
    snapshot.conversion_provenance.writing_systems_read = Some(true);
    snapshot
        .conversion_provenance
        .source_census
        .total_occurrences = 1;
    snapshot
        .conversion_provenance
        .source_census
        .class_occurrences
        .insert("LexEntry".to_string(), 1);
    snapshot
        .conversion_provenance
        .source_objects
        .push(crate::RawSourceObject {
            ordinal: 1,
            class_name: "LexEntry".to_string(),
            raw_guid: "00000000-0000-0000-0000-000000000001".to_string(),
            canonical_guid: Some("00000000-0000-0000-0000-000000000001".to_string()),
            handled: true,
            inventory_kind: Some(crate::InventoryKind::Entry),
            retained: true,
            duplicate: false,
        });

    let full_json = snapshot.to_json();
    let compact_json = snapshot.to_compact_json();
    assert!(!compact_json.contains('\n'), "expected single-line JSON");
    assert!(compact_json.len() < full_json.len());
    let compact_reparsed = Snapshot::from_json(&compact_json).expect("compact snapshot parses");
    assert_eq!(compact_reparsed, snapshot);
    assert_eq!(compact_reparsed.grammar_hash(), snapshot.grammar_hash());
    assert_eq!(compact_reparsed.grammar_digest(), snapshot.grammar_digest());

    let pretty_minimal = snapshot.to_json_minimal_provenance();
    assert!(
        pretty_minimal.contains("\n  "),
        "expected pretty-printed minimal JSON"
    );
    let compact_minimal = snapshot.to_compact_json_minimal_provenance();
    assert!(compact_minimal.len() < pretty_minimal.len());
    let min_reparsed =
        Snapshot::from_json(&pretty_minimal).expect("pretty minimal snapshot parses");
    assert!(min_reparsed.conversion_provenance.validate().is_ok());
    assert!(min_reparsed.conversion_provenance.is_minimal_stub());
    assert_eq!(min_reparsed.phonology, snapshot.phonology);
    assert_eq!(min_reparsed.grammar_hash(), snapshot.grammar_hash());
    assert_eq!(min_reparsed.grammar_digest(), snapshot.grammar_digest());
    assert_eq!(
        min_reparsed.conversion_provenance.writing_systems_read,
        Some(true)
    );
}

#[test]
fn grammar_hash_ignores_lexicon_homograph_numbers() {
    let mut snapshot = sample_snapshot();
    let before = snapshot.grammar_hash();
    snapshot
        .lexicon
        .homograph_numbers
        .insert(snapshot.lexicon.entries[0].guid.clone(), 2);
    assert_eq!(snapshot.grammar_hash(), before);
    let mut hashed = serde_json::to_value(&snapshot.lexicon).unwrap();
    hashed.as_object_mut().unwrap().remove("homographNumbers");
    assert_eq!(
        serde_json::to_value(LexiconHashInput::from(&snapshot.lexicon)).unwrap(),
        hashed
    );
}

#[test]
fn grammar_hash_ignores_wfi_glosses_and_omits_when_empty() {
    let mut snapshot = sample_snapshot();
    assert!(!snapshot.to_json().contains("wfiGlosses"));
    let hash_before = snapshot.grammar_hash();
    let digest_before = snapshot.grammar_digest();

    snapshot
        .wfi_glosses
        .insert("zopa".to_string(), vec!["bright stone".to_string()]);
    assert_eq!(snapshot.grammar_hash(), hash_before);
    assert_eq!(snapshot.grammar_digest(), digest_before);

    let json = snapshot.to_json();
    assert!(json.contains("wfiGlosses"));
    let round_tripped = Snapshot::from_json(&json).expect("snapshot round-trips");
    assert_eq!(round_tripped.wfi_glosses, snapshot.wfi_glosses);
    assert_eq!(round_tripped.grammar_hash(), hash_before);
}

#[test]
fn grammar_hash_ignores_semantic_domains_and_omits_when_empty() {
    let mut snapshot = sample_snapshot();
    let empty_json = snapshot.to_json();
    assert!(!empty_json.contains("semanticDomains"));
    assert!(!empty_json.contains("senseSemanticDomains"));
    let hash_before = snapshot.grammar_hash();
    let digest_before = snapshot.grammar_digest();

    let root_guid = "dddddddd-0000-0000-0000-000000000001".to_string();
    let child_guid = "dddddddd-0000-0000-0000-000000000002".to_string();
    let sense_guid = snapshot.lexicon.entries[0].senses[0].guid.clone();
    snapshot.semantic_domains.insert(
        root_guid.clone(),
        SemanticDomain {
            abbreviation: vec![ws("en", "1")],
            name: vec![ws("en", "Universe, creation")],
            parent: None,
        },
    );
    snapshot.semantic_domains.insert(
        child_guid.clone(),
        SemanticDomain {
            abbreviation: vec![ws("en", "1.1"), ws("fr", "1.1")],
            name: vec![ws("en", "Sky"), ws("fr", "Ciel")],
            parent: Some(root_guid.clone()),
        },
    );
    snapshot
        .sense_semantic_domains
        .insert(sense_guid.clone(), vec![child_guid.clone()]);

    assert_eq!(snapshot.grammar_hash(), hash_before);
    assert_eq!(snapshot.grammar_digest(), digest_before);

    let json = snapshot.to_json();
    assert!(json.contains("\"semanticDomains\""));
    assert!(json.contains("\"senseSemanticDomains\""));
    let round_tripped = Snapshot::from_json(&json).expect("snapshot round-trips");
    assert_eq!(round_tripped.semantic_domains, snapshot.semantic_domains);
    assert_eq!(
        round_tripped.sense_semantic_domains,
        snapshot.sense_semantic_domains
    );
    assert_eq!(round_tripped.grammar_hash(), hash_before);

    let resolved: Vec<_> = round_tripped
        .semantic_domains_for_sense(&sense_guid)
        .collect();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].0, child_guid.as_str());
    assert_eq!(resolved[0].1.parent.as_deref(), Some(root_guid.as_str()));
    assert_eq!(resolved[0].1.abbreviation[0].form, "1.1");
    assert_eq!(resolved[0].1.name[0].form, "Sky");
    assert!(round_tripped
        .sense_semantic_domain_guids("missing-sense")
        .is_empty());
}

#[test]
fn older_snapshot_without_semantic_domains_deserializes_empty() {
    let snap = sample_snapshot();
    let mut value: serde_json::Value = serde_json::from_str(&snap.to_json()).unwrap();
    let obj = value.as_object_mut().unwrap();
    obj.remove("semanticDomains");
    obj.remove("senseSemanticDomains");
    let reparsed = Snapshot::from_value(value).expect("older snapshot must deserialize");
    assert!(reparsed.semantic_domains.is_empty());
    assert!(reparsed.sense_semantic_domains.is_empty());
    assert_eq!(reparsed, snap);
}

/// A small but structurally rich snapshot: one closed feature, one phoneme, one POS, one lex entry with a stem MSA and a sense referencing it.
fn sample_snapshot() -> Snapshot {
    let noun_pos_guid = "11111111-1111-1111-1111-111111111111".to_string();
    let number_feature_guid = "22222222-2222-2222-2222-222222222222".to_string();
    let sg_guid = "33333333-3333-3333-3333-333333333333".to_string();
    let pl_guid = "44444444-4444-4444-4444-444444444444".to_string();
    let phoneme_guid = "55555555-5555-5555-5555-555555555555".to_string();
    let entry_guid = "66666666-6666-6666-6666-666666666666".to_string();
    let allomorph_guid = "77777777-7777-7777-7777-777777777777".to_string();
    let msa_guid = "88888888-8888-8888-8888-888888888888".to_string();
    let sense_guid = "99999999-9999-9999-9999-999999999999".to_string();

    let project = Project {
        name: "Test Project".to_string(),
        vernacular_writing_systems: vec!["sen".to_string()],
        analysis_writing_systems: vec!["en".to_string()],
        exemplar_characters: Vec::new(),
        writing_systems: Vec::new(),
    };

    let feature_systems = FeatureSystems {
        phonological: FeatureSystem::default(),
        morphosyntactic: FeatureSystem {
            closed_features: vec![ClosedFeature {
                guid: number_feature_guid.clone(),
                name: "Number".to_string(),
                abbreviation: "num".to_string(),
                values: vec![
                    FeatureValueSymbol {
                        guid: sg_guid.clone(),
                        name: "singular".to_string(),
                        abbreviation: "sg".to_string(),
                        catalog_source_id: None,
                        gloss_abbreviation: String::new(),
                    },
                    FeatureValueSymbol {
                        guid: pl_guid.clone(),
                        name: "plural".to_string(),
                        abbreviation: "pl".to_string(),
                        catalog_source_id: None,
                        gloss_abbreviation: String::new(),
                    },
                ],
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
            complex_features: vec![],
            feature_structure_types: vec![],
        },
    };

    let phonology = Phonology {
        phonemes: vec![Phoneme {
            guid: phoneme_guid,
            name: "a".to_string(),
            representations: vec![ws("sen", "a")],
            features: None,
            basic_ipa_symbol: Some("a".to_string()),
        }],
        ..Phonology::default()
    };

    let morphology = Morphology {
        parts_of_speech: vec![PartOfSpeech {
            guid: noun_pos_guid.clone(),
            name: "Noun".to_string(),
            abbreviation: "n".to_string(),
            children: vec![],
            inflection_classes: vec![],
            default_inflection_class: None,
            inflectable_features: vec![number_feature_guid.clone()],
            stem_names: vec![],
            affix_slots: vec![],
            catalog_source_id: None,
            affix_templates: vec![],
        }],
        compound_rules: vec![],
        adhoc_prohibitions: vec![],
        adhoc_prohibition_groups: None,
        exception_features: vec![],
        lex_entry_infl_types: vec![],
        parser_parameters: ParserParameters::default(),
        descriptions: Default::default(),
    };

    let lexicon = Lexicon {
        msa_equality: None,
        homograph_numbers: Default::default(),
        missing_lexeme_forms: Default::default(),
        entries: vec![LexEntry {
            guid: entry_guid,
            citation_form: vec![ws("sen", "kanga")],
            lexeme_morph_type: MorphType::Stem,
            allomorphs: vec![Allomorph {
                guid: allomorph_guid,
                morph_type: MorphType::Stem,
                is_abstract: false,
                forms: vec![ws("sen", "kanga")],
                environments: vec![],
                positions: vec![],
                stem_name: None,
                inflection_classes: vec![],
                ms_env_features: None,
                ms_env_part_of_speech: None,
                process: None,
            }],
            msas: vec![Msa::Stem {
                guid: msa_guid.clone(),
                part_of_speech: Some(noun_pos_guid),
                inflection_class: None,
                features: Some(FeatureStructure {
                    values: vec![FeatureValue {
                        feature: number_feature_guid,
                        value: FeatureValueKind::Closed { value: sg_guid },
                    }],
                }),
                exception_features: vec![],
                from_parts_of_speech: vec![],
                slots: vec![],
            }],
            senses: vec![Sense {
                guid: sense_guid,
                gloss: vec![ws("en", "dog")],
                definition: vec![],
                msa: Some(msa_guid),
            }],
            entry_refs: vec![],
        }],
    };

    Snapshot::new(project, feature_systems, phonology, morphology, lexicon)
}

#[test]
fn round_trips_through_json() {
    let snap = sample_snapshot();
    let json = snap.to_json();
    let parsed = Snapshot::from_json(&json).expect("valid snapshot JSON must parse");
    assert_eq!(snap, parsed);
}

#[test]
fn to_json_is_deterministic_across_calls() {
    let snap = sample_snapshot();
    assert_eq!(snap.to_json(), snap.to_json());
}

#[test]
fn grammar_hash_is_stable_across_repeated_calls_on_the_same_snapshot() {
    let snap = sample_snapshot();
    assert_eq!(snap.grammar_hash(), snap.grammar_hash());
}

#[test]
fn grammar_hash_is_stable_across_two_loads_of_the_same_source() {
    let snap_a = sample_snapshot();
    let json = snap_a.to_json();
    let snap_b = Snapshot::from_json(&json).expect("round-trip must parse");
    assert_eq!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_differs_for_different_grammars() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.lexicon.entries[0].citation_form = vec![ws("sen", "different")];
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_ignores_feature_catalog_source_id_gloss_abbr_and_types() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    let ms = &mut snap_b.feature_systems.morphosyntactic;
    ms.closed_features[0].catalog_source_id = Some("fNum".into());
    ms.closed_features[0].gloss_abbreviation = "NUM".into();
    ms.closed_features[0].values[0].catalog_source_id = Some("vSg".into());
    ms.closed_features[0].values[0].gloss_abbreviation = "SG".into();
    ms.feature_structure_types.push(FeatureStructureType {
        guid: "00000000-0000-0000-0000-0000000000f1".into(),
        name: "Subject agreement".into(),
        abbreviation: "subj".into(),
        catalog_source_id: Some("tSubjAgr".into()),
    });
    assert_eq!(snap_a.grammar_hash(), snap_b.grammar_hash());
    assert_eq!(snap_a.grammar_digest(), snap_b.grammar_digest());
}

#[test]
fn grammar_digest_ignores_citation_form_without_strata() {
    assert_eq!(GRAMMAR_DIGEST_SEMANTICS, "snapshot-grammar-sha256-v2");
    for strata in [None, Some("   ".to_string())] {
        let mut snap_a = sample_snapshot();
        snap_a.morphology.parser_parameters.strata = strata;
        let mut snap_b = snap_a.clone();
        snap_b.lexicon.entries[0].citation_form = vec![ws("sen", "different")];
        assert_eq!(
            snap_a.grammar_digest(),
            snap_b.grammar_digest(),
            "citation form must not move grammar_digest when strata is unset/blank"
        );
        assert_ne!(
            snap_a.grammar_hash(),
            snap_b.grammar_hash(),
            "grammar_hash still covers citation_form"
        );

        let mut snap_c = snap_a.clone();
        snap_c.lexicon.entries[0].citation_form.clear();
        assert_eq!(snap_a.grammar_digest(), snap_c.grammar_digest());
    }
}

#[test]
fn grammar_digest_includes_citation_form_with_strata() {
    let mut snap_a = sample_snapshot();
    snap_a.morphology.parser_parameters.strata = Some("Morphology,Phonology".to_string());
    let mut snap_b = snap_a.clone();
    snap_b.lexicon.entries[0].citation_form = vec![ws("sen", "different")];
    assert_ne!(
        snap_a.grammar_digest(),
        snap_b.grammar_digest(),
        "citation form must move grammar_digest when strata is set"
    );

    let hash_input = GrammarHashInput::from(&snap_a);
    assert_eq!(
        snap_a.grammar_digest(),
        format!("sha256:{}", sha256_of_json(&hash_input)),
        "with strata set and no homograph/missing metadata, grammar_digest matches grammar_hash"
    );
}

#[test]
fn grammar_digest_ignores_homograph_and_missing_lexeme_without_strata() {
    for strata in [None, Some("   ".to_string())] {
        let mut base = sample_snapshot();
        base.morphology.parser_parameters.strata = strata;
        let base_digest = base.grammar_digest();
        let base_hash = base.grammar_hash();
        let entry_guid = base.lexicon.entries[0].guid.clone();

        let mut with_homograph = base.clone();
        with_homograph
            .lexicon
            .homograph_numbers
            .insert(entry_guid.clone(), 2);
        assert_eq!(
            with_homograph.grammar_digest(),
            base_digest,
            "homograph_numbers must not move grammar_digest when strata is unset/blank"
        );
        assert_eq!(with_homograph.grammar_hash(), base_hash);

        let mut with_missing = base.clone();
        with_missing
            .lexicon
            .missing_lexeme_forms
            .insert(entry_guid.clone());
        assert_eq!(
            with_missing.grammar_digest(),
            base_digest,
            "missing_lexeme_forms must not move grammar_digest when strata is unset/blank"
        );
        assert_eq!(with_missing.grammar_hash(), base_hash);

        let mut with_both = with_homograph.clone();
        with_both.lexicon.missing_lexeme_forms.insert(entry_guid);
        assert_eq!(with_both.grammar_digest(), base_digest);
        assert_eq!(with_both.grammar_hash(), base_hash);
    }
}

#[test]
fn grammar_digest_includes_homograph_and_missing_lexeme_with_strata() {
    let mut base = sample_snapshot();
    base.morphology.parser_parameters.strata = Some("(xuma2)".to_string());
    let base_digest = base.grammar_digest();
    let base_hash = base.grammar_hash();
    let entry_guid = base.lexicon.entries[0].guid.clone();
    let other_guid = "aaaaaaaa-0000-0000-0000-000000000002".to_string();

    let mut homograph_2 = base.clone();
    homograph_2
        .lexicon
        .homograph_numbers
        .insert(entry_guid.clone(), 2);
    let d_h2 = homograph_2.grammar_digest();
    assert_ne!(
        d_h2, base_digest,
        "homograph_numbers must move grammar_digest when strata is set"
    );
    assert_eq!(homograph_2.grammar_hash(), base_hash);

    let mut homograph_3 = base.clone();
    homograph_3
        .lexicon
        .homograph_numbers
        .insert(entry_guid.clone(), 3);
    let d_h3 = homograph_3.grammar_digest();
    assert_ne!(
        d_h3, d_h2,
        "changing a homograph number must move grammar_digest when strata is set"
    );
    assert_eq!(homograph_3.grammar_hash(), base_hash);

    let mut cleared_h = homograph_2.clone();
    cleared_h.lexicon.homograph_numbers.clear();
    assert_eq!(cleared_h.grammar_digest(), base_digest);

    let mut missing_1 = base.clone();
    missing_1
        .lexicon
        .missing_lexeme_forms
        .insert(entry_guid.clone());
    let d_m1 = missing_1.grammar_digest();
    assert_ne!(
        d_m1, base_digest,
        "missing_lexeme_forms must move grammar_digest when strata is set"
    );
    assert_eq!(missing_1.grammar_hash(), base_hash);

    let mut missing_2 = base.clone();
    missing_2.lexicon.missing_lexeme_forms.insert(other_guid);
    let d_m2 = missing_2.grammar_digest();
    assert_ne!(
        d_m2, d_m1,
        "changing missing_lexeme_forms must move grammar_digest when strata is set"
    );
    assert_eq!(missing_2.grammar_hash(), base_hash);

    let mut cleared_m = missing_1.clone();
    cleared_m.lexicon.missing_lexeme_forms.clear();
    assert_eq!(cleared_m.grammar_digest(), base_digest);

    let mut both = homograph_2;
    both.lexicon.missing_lexeme_forms.insert(entry_guid);
    let d_both = both.grammar_digest();
    assert_ne!(d_both, d_h2);
    assert_ne!(d_both, d_m1);
    assert_eq!(both.grammar_hash(), base_hash);
}

#[test]
fn grammar_hash_is_a_64_char_hex_digest() {
    let snap = sample_snapshot();
    let hash = snap.grammar_hash();
    assert_eq!(hash.len(), 64, "expected a SHA-256 hex digest: {hash:?}");
    assert!(
        hash.chars().all(|c| c.is_ascii_hexdigit()),
        "expected only hex digits: {hash:?}"
    );
}

#[test]
fn grammar_hash_ignores_conversion_provenance_differences() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b
        .conversion_provenance
        .import_issues
        .push(ConversionIssue {
            code: ImportWarningCode::Unregistered("test.issue".to_string()),
            class: IssueClass::AmbiguousSource,
            source: None,
            fatal: false,
            message: "an import diagnostic".to_string(),
        });
    assert_ne!(snap_a.conversion_provenance, snap_b.conversion_provenance);
    assert_eq!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_ignores_project_name() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.project.name = "Different Project".to_string();
    assert_eq!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_project_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b
        .project
        .vernacular_writing_systems
        .push("xyz".to_string());
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_feature_systems_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.feature_systems.morphosyntactic.closed_features[0].name = "Different".to_string();
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_phonology_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.phonology.phonemes[0].name = "different".to_string();
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_morphology_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.morphology.parts_of_speech[0].name = "Different".to_string();
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_lexicon_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.lexicon.entries[0].citation_form = vec![ws("sen", "different")];
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_version_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.schema_version = 5;
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn grammar_hash_changes_when_format_changes() {
    let snap_a = sample_snapshot();
    let mut snap_b = sample_snapshot();
    snap_b.schema = "different-format".to_string();
    assert_ne!(snap_a.grammar_hash(), snap_b.grammar_hash());
}

#[test]
fn missing_conversion_provenance_deserializes_as_schema_version_zero_unknown() {
    let snap = sample_snapshot();
    let mut json_value: serde_json::Value = serde_json::from_str(&snap.to_json()).unwrap();
    json_value
        .as_object_mut()
        .unwrap()
        .remove("conversionProvenance");
    let json_without_provenance = serde_json::to_string(&json_value).unwrap();
    let reparsed = Snapshot::from_json(&json_without_provenance)
        .expect("must parse without conversionProvenance");
    assert_eq!(reparsed.conversion_provenance.schema_version, 0);
    assert_eq!(
        reparsed.conversion_provenance.source_inventory_status,
        SourceInventoryStatus::Unknown
    );
}

/// Old-style JSON without provenance still parses and hashes as the semantic projection (less `project.name`).
#[test]
fn old_style_json_without_provenance_hashes_as_the_semantic_projection() {
    use sha2::{Digest, Sha256};
    let snap = sample_snapshot();
    let old_style_json = snap.to_json_without_provenance();
    assert!(!old_style_json.contains("conversionProvenance"));
    let reparsed = Snapshot::from_json(&old_style_json)
        .expect("old-style JSON (no provenance) must still parse");
    let projection_json = serde_json::to_string_pretty(&GrammarHashInput::from(&snap))
        .expect("GrammarHashInput serialization is infallible");
    assert!(!projection_json.contains("conversionProvenance"));
    assert!(
        !projection_json.contains(&snap.project.name),
        "semantic projection must omit project.name"
    );
    let mut hasher = Sha256::new();
    hasher.update(projection_json.as_bytes());
    let expected_hash: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(reparsed.grammar_hash(), expected_hash);
}

#[test]
fn snapshot_loaded_from_provenance_lacking_json_hashes_stably_after_reserialization() {
    let snap = sample_snapshot();
    let old_style_json = snap.to_json_without_provenance();
    let reparsed = Snapshot::from_json(&old_style_json)
        .expect("old-style JSON (no provenance) must still parse");
    let hash_before = reparsed.grammar_hash();
    let reparsed_again = Snapshot::from_json(&reparsed.to_json())
        .expect("must re-parse this crate's own to_json output");
    assert_eq!(hash_before, reparsed_again.grammar_hash());
}

#[test]
fn to_json_emits_envelope_first() {
    let snap = sample_snapshot();
    let json = snap.to_json();
    let format_pos = json.find("\"schema\"").unwrap();
    let version_pos = json.find("\"schemaVersion\"").unwrap();
    let project_pos = json.find("\"project\"").unwrap();
    assert!(format_pos < version_pos);
    assert!(version_pos < project_pos);
}

#[test]
fn sample_snapshot_validates_clean() {
    let snap = sample_snapshot();
    let warnings = snap.validate();
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
}

#[test]
fn from_json_rejects_wrong_format_tag() {
    let mut snap = sample_snapshot();
    snap.schema = "some-other-format".to_string();
    let json = snap.to_json();
    let err = Snapshot::from_json(&json).unwrap_err();
    assert!(matches!(err, SnapshotError::UnknownFormat { found } if found == "some-other-format"));
}

#[test]
fn a_version_1_snapshot_with_an_entry_ref_reports_the_version_not_a_missing_field() {
    let json = r#"{"schema":"pangloss.snapshot","schemaVersion":1,"lexicon":{"entries":[{"entryRefs":[{"kind":"variant","guid":"g","component_lexemes":[],"variant_entry_types":[]}]}]}}"#;
    let err = Snapshot::from_json(json).unwrap_err();
    assert!(matches!(
        err,
        SnapshotError::UnsupportedVersion { found: 1 }
    ));
    let message = err.to_string();
    assert!(message.contains("format 1") && message.contains("reads format 4"));
    assert!(message.contains("pangloss import"));
}

#[test]
fn from_json_rejects_unsupported_version() {
    let mut snap = sample_snapshot();
    snap.schema_version = 999;
    let json = snap.to_json();
    let err = Snapshot::from_json(&json).unwrap_err();
    assert!(matches!(
        err,
        SnapshotError::UnsupportedVersion { found: 999 }
    ));
}

#[test]
fn from_json_rejects_malformed_json() {
    let err = Snapshot::from_json("{ not json").unwrap_err();
    assert!(matches!(err, SnapshotError::Json(_)));
}

#[test]
fn validate_reports_dangling_sense_msa_reference_as_warning_not_error() {
    let mut snap = sample_snapshot();
    // Points the sense at a nonexistent MSA guid (a stale FieldWorks reference): must warn, and `from_json` must still succeed on the round-tripped JSON.
    snap.lexicon.entries[0].senses[0].msa =
        Some("00000000-0000-0000-0000-000000000000".to_string());
    let json = snap.to_json();
    let reparsed = Snapshot::from_json(&json).expect("dangling refs must not block parsing");
    let warnings = reparsed.validate();
    assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
    assert!(warnings[0].contains("00000000-0000-0000-0000-000000000000"));
    assert!(warnings[0].subjects.iter().any(|subject| {
        subject.status == FwSubjectStatus::UnresolvedReference
            && subject.guid.as_deref() == Some("00000000-0000-0000-0000-000000000000")
    }));
}

#[test]
fn validate_reports_dangling_environment_reference() {
    let mut snap = sample_snapshot();
    snap.lexicon.entries[0].allomorphs[0]
        .environments
        .push("dangling-env-guid".to_string());
    let warnings = snap.validate();
    let warning = warnings
        .iter()
        .find(|w| w.contains("dangling-env-guid"))
        .expect("dangling environment reference warning must be present");
    assert_eq!(warning.subjects.len(), 2);
    assert_eq!(warning.subjects[0].class, FwClass::MoForm);
    assert_eq!(
        warning.subjects[0].guid.as_deref(),
        Some("77777777-7777-7777-7777-777777777777")
    );
    assert_eq!(warning.subjects[0].name.as_deref(), Some("kanga"));
    assert_eq!(warning.subjects[1].class, FwClass::PhEnvironment);
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("dangling-env-guid")
    );
    assert_eq!(
        warning.subjects[1].status,
        FwSubjectStatus::UnresolvedReference
    );
}

#[test]
fn validate_feature_structure_warning_names_its_source_and_missing_value() {
    let mut snap = sample_snapshot();
    if let Msa::Stem {
        features: Some(features),
        ..
    } = &mut snap.lexicon.entries[0].msas[0]
    {
        if let FeatureValueKind::Closed { value } = &mut features.values[0].value {
            *value = "missing-value-guid".to_string();
        } else {
            panic!("expected a closed feature value");
        }
    } else {
        panic!("expected the sample entry's MSA to have features");
    }

    let warning = snap
        .validate()
        .into_iter()
        .find(|warning| warning.code == "snapshot.feature-structure-unresolved")
        .expect("feature-structure warning must be present");
    assert_eq!(warning.subjects.len(), 2);
    assert_eq!(warning.subjects[0].class, FwClass::MoStemMsa);
    assert_eq!(
        warning.subjects[0].guid.as_deref(),
        Some("88888888-8888-8888-8888-888888888888")
    );
    assert_eq!(warning.subjects[1].class, FwClass::FsSymFeatVal);
    assert_eq!(
        warning.subjects[1].guid.as_deref(),
        Some("missing-value-guid")
    );
    assert_eq!(
        warning.subjects[1].status,
        FwSubjectStatus::UnresolvedReference
    );
}

#[test]
fn validate_rule_feature_warning_names_its_rule_and_unresolved_feature() {
    let mut snap = sample_snapshot();
    snap.phonology
        .rules
        .push(crate::phonology::PhonologicalRule::Rewrite(
            crate::phonology::RewriteRule {
                guid: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".to_string(),
                name: "Voicing rule".to_string(),
                direction: crate::phonology::RuleDirection::LeftToRight,
                structural_description: vec![],
                feature_constraint_variables: vec![],
                right_hand_sides: vec![crate::phonology::RewriteRhs {
                    required_rule_features: vec!["missing-rule-feature".to_string()],
                    ..Default::default()
                }],
            },
        ));

    let warning = snap
        .validate()
        .into_iter()
        .find(|warning| warning.code == "snapshot.rule-feature-unresolved")
        .expect("rule-feature warning must be present");
    assert_eq!(warning.subjects[0].class, FwClass::PhRegularRule);
    assert_eq!(warning.subjects[0].name.as_deref(), Some("Voicing rule"));
    assert!(warning.subjects.iter().any(|subject| {
        subject.guid.as_deref() == Some("missing-rule-feature")
            && subject.status == FwSubjectStatus::UnresolvedReference
    }));
}

#[test]
fn validate_reports_dangling_exception_feature_reference() {
    let mut snap = sample_snapshot();
    if let Msa::Stem {
        exception_features, ..
    } = &mut snap.lexicon.entries[0].msas[0]
    {
        exception_features.push("no-such-exception-feature".to_string());
    } else {
        panic!("expected the sample entry's MSA to be Msa::Stem");
    }
    let warnings = snap.validate();
    assert!(warnings
        .iter()
        .any(|w| w.contains("no-such-exception-feature")));
}

#[test]
fn validate_accepts_exception_feature_present_in_registry() {
    let mut snap = sample_snapshot();
    snap.morphology
        .exception_features
        .push(crate::morphology::ExceptionFeature {
            guid: "latinate-guid".to_string(),
            name: "Latinate".to_string(),
            abbreviation: "lat".to_string(),
        });
    if let Msa::Stem {
        exception_features, ..
    } = &mut snap.lexicon.entries[0].msas[0]
    {
        exception_features.push("latinate-guid".to_string());
    } else {
        panic!("expected the sample entry's MSA to be Msa::Stem");
    }
    let warnings = snap.validate();
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
}

#[test]
fn validate_reports_dangling_adhoc_prohibition_reference() {
    let mut snap = sample_snapshot();
    snap.morphology
        .adhoc_prohibitions
        .push(crate::morphology::AdhocProhibition::Morpheme {
            guid: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".to_string(),
            disabled: false,
            primary: "does-not-exist".to_string(),
            others: vec!["also-missing".to_string()],
            adjacency: crate::morphology::Adjacency::Anywhere,
        });
    let warnings = snap.validate();
    assert!(warnings.iter().any(|w| w.contains("does-not-exist")));
    assert!(warnings.iter().any(|w| w.contains("also-missing")));
}

#[test]
fn validate_reports_dangling_before_compounding_rule() {
    let mut snap = sample_snapshot();
    snap.morphology
        .parser_parameters
        .compound_rule_before_compounding
        .push(crate::CompoundRuleBeforeCompounding {
            compound_rule: "no-such-compound-rule".to_string(),
            inflect_before_compounding: true,
            derive_before_compounding: false,
            require_affixed_non_head: false,
        });
    let warnings = snap.validate();
    let hit = warnings
        .iter()
        .find(|w| w.contains("no-such-compound-rule") && w.contains("before-compounding"))
        .expect("the dangling before-compounding warning must be present");
    assert_eq!(hit.code, "snapshot.dangling-reference");
}

// --- warning codes -----------------------------------------------------------------------

#[test]
fn validate_dangling_reference_carries_the_expected_code() {
    let mut snap = sample_snapshot();
    snap.lexicon.entries[0].allomorphs[0]
        .environments
        .push("dangling-env-guid".to_string());
    let warnings = snap.validate();
    let hit = warnings
        .iter()
        .find(|w| w.contains("dangling-env-guid"))
        .expect("the dangling-environment warning must be present");
    assert_eq!(hit.code, "snapshot.dangling-reference");
}

/// Two structurally different situations -- a dangling cross-reference vs. a sense's MSA resolving fine globally but not within its own entry -- must get different codes.
#[test]
fn validate_out_of_scope_reference_gets_a_different_code_than_dangling_reference() {
    let mut snap = sample_snapshot();
    let target_msa = snap.lexicon.entries[0].msas.pop().unwrap();
    let target_guid = target_msa.guid().to_string();
    snap.lexicon.entries.push(LexEntry {
        guid: "88888888-8888-8888-8888-888888888888".to_string(),
        citation_form: vec![ws("sen", "second entry")],
        lexeme_morph_type: MorphType::Stem,
        allomorphs: vec![],
        msas: vec![target_msa],
        senses: vec![],
        entry_refs: vec![],
    });
    snap.lexicon.entries[0].allomorphs[0]
        .environments
        .push("dangling-env-guid".to_string());
    let warnings = snap.validate();
    let scope_warning = warnings
        .iter()
        .find(|w| w.contains("does not resolve within this entry"))
        .expect("the out-of-scope sense/msa warning must be present");
    let dangling_warning = warnings
        .iter()
        .find(|w| w.contains("dangling-env-guid"))
        .expect("the dangling-environment warning must be present");
    assert_ne!(scope_warning.code, dangling_warning.code);
    assert_eq!(scope_warning.code, "snapshot.reference-out-of-scope");
    assert_eq!(dangling_warning.code, "snapshot.dangling-reference");
    assert_eq!(scope_warning.subjects.len(), 2);
    assert_eq!(scope_warning.subjects[0].class, FwClass::LexSense);
    assert_eq!(
        scope_warning.subjects[0].guid.as_deref(),
        Some("99999999-9999-9999-9999-999999999999")
    );
    let target = scope_warning
        .subjects
        .iter()
        .find(|subject| subject.guid.as_deref() == Some(target_guid.as_str()))
        .expect("the globally defined MSA must be identified");
    assert_eq!(target.status, FwSubjectStatus::Object);
    assert_eq!(target.class, FwClass::MoStemMsa);
    assert_eq!(target.name.as_deref(), Some("second entry"));
}

/// The same check, fired with two different dangling guids (different interpolated `message` text), must still produce the identical `code` both times.
#[test]
fn validate_dangling_reference_code_is_stable_regardless_of_message_text() {
    let mut snap_a = sample_snapshot();
    snap_a.lexicon.entries[0].allomorphs[0]
        .environments
        .push("guid-aaa".to_string());
    let mut snap_b = sample_snapshot();
    snap_b.lexicon.entries[0].allomorphs[0]
        .environments
        .push("guid-bbb".to_string());

    let warnings_a = snap_a.validate();
    let warnings_b = snap_b.validate();
    assert_eq!(warnings_a.len(), 1);
    assert_eq!(warnings_b.len(), 1);
    assert_ne!(warnings_a[0].message, warnings_b[0].message);
    assert_eq!(warnings_a[0].code, warnings_b[0].code);
}

/// Pins the same warning prose that `validate_reports_dangling_sense_msa_reference_as_warning_not_error` already asserts as a substring, now exactly.
#[test]
fn validate_warning_prose_is_unchanged_at_representative_sites() {
    let mut snap = sample_snapshot();
    let entry_guid = snap.lexicon.entries[0].guid.clone();
    let sense_guid = snap.lexicon.entries[0].senses[0].guid.clone();
    let dangling_msa = "00000000-0000-0000-0000-000000000000".to_string();
    snap.lexicon.entries[0].senses[0].msa = Some(dangling_msa.clone());
    let warnings = snap.validate();
    assert_eq!(warnings.len(), 1);
    let expected = format!(
        "lex entry {entry_guid:?} sense {sense_guid:?}: msa {dangling_msa:?} does not \
             resolve within this entry"
    );
    assert_eq!(warnings[0].message, expected);
}

/// The fields a derived `Deserialize` declares for `T`, including those `to_json` leaves out when empty.
fn fields_of<'de, T: serde::Deserialize<'de>>() -> &'static [&'static str] {
    use serde::de::{value::Error, Error as _, Visitor};
    struct Probe<'a>(&'a mut &'static [&'static str]);
    impl<'de> serde::Deserializer<'de> for Probe<'_> {
        type Error = Error;
        fn deserialize_struct<V: Visitor<'de>>(
            self,
            _: &'static str,
            fields: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Error> {
            *self.0 = fields;
            Err(Error::custom("only the field names are wanted"))
        }
        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Error> {
            Err(Error::custom("not a struct"))
        }
        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
            option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier
            ignored_any
        }
    }
    let mut fields: &'static [&'static str] = &[];
    let _ = T::deserialize(Probe(&mut fields));
    assert!(!fields.is_empty());
    fields
}

/// Every part of a snapshot, as `(section, field)`; `field` is empty for a section that is one value.
fn snapshot_parts() -> Vec<(&'static str, &'static str)> {
    let mut parts = Vec::new();
    for &section in fields_of::<Snapshot>() {
        let fields = match section {
            "project" => fields_of::<Project>(),
            "featureSystems" => fields_of::<FeatureSystems>(),
            "phonology" => fields_of::<Phonology>(),
            "morphology" => fields_of::<Morphology>(),
            "lexicon" => fields_of::<Lexicon>(),
            "schema"
            | "schemaVersion"
            | "wfiGlosses"
            | "semanticDomains"
            | "senseSemanticDomains"
            | "conversionProvenance" => &[""],
            other => panic!("list the fields of the new section {other} here"),
        };
        parts.extend(fields.iter().map(|&field| (section, field)));
    }
    parts
}

/// What the digest leaves out on purpose, and why.
const LEFT_OUT_OF_DIGEST: &[(&str, &str, &str)] = &[
    ("project", "name", "the project's file name; copies under other names share a digest"),
    (
        "project",
        "writingSystems",
        "text direction and default font only style display; the tags and exemplar characters that decide tokens are hashed from their own fields",
    ),
    (
        "phonology",
        "descriptions",
        "display text for phonemes, natural classes and phonological rules; no rule, token or spelling reads it",
    ),
    (
        "morphology",
        "descriptions",
        "display text for parts of speech and features; no rule, token or spelling reads it",
    ),
    (
        "lexicon",
        "homographNumbers",
        "display homograph numbers on entries; left out unless Strata is set, where entry short names append them",
    ),
    (
        "lexicon",
        "missingLexemeForms",
        "tracks entries whose LexemeFormOA was absent or rejected; left out unless Strata is set, where entry short names read it",
    ),
    ("wfiGlosses", "", "optional human-approved wordform display glosses; no rule, token or spelling reads them"),
    ("semanticDomains", "", "optional FieldWorks semantic-domain lookup table; no rule, token or spelling reads it"),
    ("senseSemanticDomains", "", "optional sense-to-semantic-domain references; no rule, token or spelling reads them"),
    ("conversionProvenance", "", "how the import went, not what it kept"),
];

/// A value for each part that no example snapshot fills in or changes.
fn own_values() -> serde_json::Value {
    let guid = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    serde_json::json!({
        "schema": "other",
        "schemaVersion": 99,
        "project": {
            "name": "Other",
            "analysisWritingSystems": ["zz"],
            "exemplarCharacters": ["q"],
            "writingSystems": [{"tag": "sen", "direction": "rtl"}],
        },
        "featureSystems": {
            "phonological": {"closedFeatures": [{"guid": guid, "name": "f", "abbreviation": "f", "values": []}], "complexFeatures": []},
        },
        "morphology": {
            "compoundRules": [{
                "kind": "endocentric", "guid": guid, "name": "c", "disabled": false, "head_last": true,
                "left": {}, "right": {}, "overriding": {},
            }],
            "adhocProhibitions": [{
                "kind": "morpheme", "guid": guid, "disabled": false, "primary": guid, "others": [], "adjacency": "anywhere",
            }],
            "adhocProhibitionGroups": [],
            "lexEntryInflTypes": [{"guid": guid, "name": "t", "abbreviation": "t", "glossPrepend": "", "glossAppend": "", "slots": []}],
            "descriptions": {guid: "text"},
        },
        "lexicon": {"msaEquality": [], "homographNumbers": {guid: 2}, "missingLexemeForms": [guid]},
        "wfiGlosses": {"zopa": ["bright stone"]},
        "semanticDomains": {guid: {"abbreviation": [{"ws": "en", "form": "1"}], "name": [{"ws": "en", "form": "Sky"}]}},
        "senseSemanticDomains": {guid: [guid]},
        "phonology": {
            "featureConstraints": [{"guid": guid, "feature": guid}],
            "descriptions": {guid: "text"},
        },
    })
}

#[test]
fn every_part_of_the_grammar_moves_the_digest_unless_listed_as_left_out() {
    let base = sample_snapshot();
    let base_json = serde_json::to_value(&base).unwrap();
    let mut donors = vec![own_values()];
    for example in [
        include_str!("../../../../../docs/divergences/evidence/071/kat-snapshot.json"),
        include_str!("../../../../../docs/formats/examples/trace-details-v2-sample.snapshot.json"),
    ] {
        donors.push(serde_json::from_str(example).unwrap());
    }
    let parts = snapshot_parts();
    for &(section, field, _) in LEFT_OUT_OF_DIGEST {
        assert!(
            parts.contains(&(section, field)),
            "{section}.{field} is gone"
        );
    }
    for (section, field) in parts {
        let pointer = if field.is_empty() {
            format!("/{section}")
        } else {
            format!("/{section}/{field}")
        };
        let changed = donors
            .iter()
            .filter_map(|donor| donor.pointer(&pointer))
            .filter_map(|value| {
                let mut json = base_json.clone();
                if field.is_empty() {
                    json[section] = value.clone();
                } else {
                    json[section][field] = value.clone();
                }
                let snapshot: Snapshot = serde_json::from_value(json)
                    .unwrap_or_else(|error| panic!("{pointer}: {error}"));
                (snapshot != base).then_some(snapshot)
            })
            .next()
            .unwrap_or_else(|| panic!("give own_values a value that changes {pointer}"));
        let left_out = LEFT_OUT_OF_DIGEST
            .iter()
            .any(|&(s, f, _)| (s, f) == (section, field));
        assert_eq!(
            changed.grammar_digest() == base.grammar_digest(),
            left_out,
            "{pointer}: a part is in the digest or in LEFT_OUT_OF_DIGEST, never both or neither"
        );
    }
}
