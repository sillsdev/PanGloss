use super::*;
use pg_grammar_model::catalog::{CatalogEntry, CatalogMsa};
use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemDerivOp, SemMood, SemNumber, SemOp, SemOpSource, SemPerson, SemRole,
    SemTense, SemVoiceFocus, SemWarningCode, IR_SCHEMA_VERSION,
};
use pg_snapshot::{
    AffixSlot, ClosedFeature, ComplexFeature, FeatureStructure, FeatureStructureType,
    FeatureSystems, FeatureValue, FeatureValueKind, FeatureValueSymbol, LexEntry, MorphType,
    Morphology, PartOfSpeech, Project, Sense, WsForm,
};

fn ws(form: &str) -> Vec<WsForm> {
    vec![WsForm {
        ws: "en".into(),
        form: form.into(),
    }]
}

fn minimal_snapshot_with_pos(pos_catalog_id: Option<&str>, pos_name: &str) -> Snapshot {
    let pos = PartOfSpeech {
        guid: "pos-1".into(),
        name: pos_name.into(),
        abbreviation: pos_name.chars().take(1).collect(),
        catalog_source_id: pos_catalog_id.map(str::to_string),
        children: vec![],
        inflection_classes: vec![],
        default_inflection_class: None,
        inflectable_features: vec![],
        stem_names: vec![],
        affix_slots: vec![AffixSlot {
            guid: "slot-1".into(),
            name: "Agr".into(),
            optional: true,
        }],
        affix_templates: vec![],
    };
    Snapshot::new(
        Project {
            name: "invented".into(),
            vernacular_writing_systems: vec!["qaa-x-inv".into()],
            analysis_writing_systems: vec!["en".into()],
            exemplar_characters: vec![],
            writing_systems: vec![],
        },
        FeatureSystems::default(),
        Default::default(),
        Morphology {
            parts_of_speech: vec![pos],
            compound_rules: vec![],
            adhoc_prohibitions: vec![],
            adhoc_prohibition_groups: None,
            exception_features: vec![],
            lex_entry_infl_types: vec![],
            parser_parameters: Default::default(),
            descriptions: Default::default(),
        },
        Default::default(),
    )
}

fn make_catalog(snapshot: &Snapshot) -> CatalogLexicon {
    let mut parts_of_speech = BTreeMap::new();
    for p in &snapshot.morphology.parts_of_speech {
        let mut name = BTreeMap::new();
        name.insert("en".into(), p.name.clone());
        let mut abbr = BTreeMap::new();
        abbr.insert("en".into(), p.abbreviation.clone());
        parts_of_speech.insert(
            p.guid.clone(),
            CatalogPos {
                abbr,
                name,
                catalog_source_id: p.catalog_source_id.clone(),
            },
        );
    }
    let mut entries = BTreeMap::new();
    for e in &snapshot.lexicon.entries {
        let msas = e
            .msas
            .iter()
            .map(|m| match m {
                Msa::Inflectional {
                    guid,
                    part_of_speech,
                    ..
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Inflectional,
                    part_of_speech: part_of_speech.clone(),
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
                Msa::Derivational {
                    guid,
                    from_part_of_speech,
                    to_part_of_speech,
                    ..
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Derivational,
                    part_of_speech: None,
                    from_part_of_speech: from_part_of_speech.clone(),
                    to_part_of_speech: to_part_of_speech.clone(),
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
                Msa::Stem {
                    guid,
                    part_of_speech,
                    ..
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Stem,
                    part_of_speech: part_of_speech.clone(),
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
                Msa::Unclassified {
                    guid,
                    part_of_speech,
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Affix,
                    part_of_speech: part_of_speech.clone(),
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
            })
            .collect();
        entries.insert(
            e.guid.clone(),
            CatalogEntry {
                citation_form: BTreeMap::new(),
                lexeme_form: BTreeMap::new(),
                morph_type: e.lexeme_morph_type,
                homograph: None,
                allomorphs: vec![],
                senses: vec![],
                msas,
                complex_form_links: vec![],
                is_abstract: false,
            },
        );
    }
    CatalogLexicon {
        default_analysis_ws: Some("en".into()),
        default_vernacular_ws: Some("qaa-x-inv".into()),
        parts_of_speech,
        entries,
        links_kept: true,
        word_forms: None,
        translation_revision: None,
        ir_schema_version: None,
        sem_compile_warnings: vec![],
        wfi_glosses: BTreeMap::new(),
        inflection_classes: BTreeMap::new(),
        feature_defs: BTreeMap::new(),
        feature_values: BTreeMap::new(),
        feature_sets: vec![],
    }
}

fn infl_entry(guid: &str, msa_guid: &str, gloss: &str, fs: Option<FeatureStructure>) -> LexEntry {
    LexEntry {
        guid: guid.into(),
        citation_form: vec![],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![],
        msas: vec![Msa::Inflectional {
            guid: msa_guid.into(),
            part_of_speech: Some("pos-1".into()),
            slots: vec!["slot-1".into()],
            features: fs,
            exception_features: vec![],
        }],
        senses: if gloss.is_empty() {
            vec![]
        } else {
            vec![Sense {
                guid: format!("{guid}-s"),
                gloss: ws(gloss),
                definition: vec![],
                msa: Some(msa_guid.into()),
            }]
        },
        entry_refs: vec![],
    }
}

#[test]
fn resolves_agreement_containers_via_catalog_source_id_and_feat_struc_type() {
    let mut snap = minimal_snapshot_with_pos(Some("Verb"), "cat-v");
    let ms = &mut snap.feature_systems.morphosyntactic;
    ms.feature_structure_types = vec![
        FeatureStructureType {
            guid: "t-subj".into(),
            name: "Subject agreement".into(),
            abbreviation: "subj".into(),
            catalog_source_id: Some("tSubjAgr".into()),
        },
        FeatureStructureType {
            guid: "t-obj".into(),
            name: "Object agreement".into(),
            abbreviation: "obj".into(),
            catalog_source_id: Some("tObjAgr".into()),
        },
        FeatureStructureType {
            guid: "t-poss".into(),
            name: "Possessor agreement".into(),
            abbreviation: "poss".into(),
            catalog_source_id: Some("tPossessorAgr".into()),
        },
    ];
    ms.complex_features = vec![
        ComplexFeature {
            guid: "c-subj".into(),
            name: "subj".into(),
            abbreviation: "s".into(),
            catalog_source_id: Some("cSubjAgr".into()),
            gloss_abbreviation: String::new(),
            feature_type: Some("t-subj".into()),
        },
        ComplexFeature {
            guid: "c-obj".into(),
            name: "obj".into(),
            abbreviation: "o".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
            feature_type: Some("t-obj".into()),
        },
        ComplexFeature {
            guid: "c-poss".into(),
            name: "poss".into(),
            abbreviation: "p".into(),
            catalog_source_id: Some("cPossessorAgr".into()),
            gloss_abbreviation: String::new(),
            feature_type: Some("t-poss".into()),
        },
    ];
    ms.closed_features = vec![
        ClosedFeature {
            guid: "f-pers".into(),
            name: "person".into(),
            abbreviation: "pers".into(),
            catalog_source_id: Some("fPers".into()),
            gloss_abbreviation: String::new(),
            values: vec![
                FeatureValueSymbol {
                    guid: "v-1".into(),
                    name: "1".into(),
                    abbreviation: "1".into(),
                    catalog_source_id: Some("v1".into()),
                    gloss_abbreviation: String::new(),
                },
                FeatureValueSymbol {
                    guid: "v-3".into(),
                    name: "3".into(),
                    abbreviation: "3".into(),
                    catalog_source_id: Some("v3".into()),
                    gloss_abbreviation: String::new(),
                },
            ],
        },
        ClosedFeature {
            guid: "f-num".into(),
            name: "number".into(),
            abbreviation: "num".into(),
            catalog_source_id: Some("fNum".into()),
            gloss_abbreviation: String::new(),
            values: vec![
                FeatureValueSymbol {
                    guid: "v-sg".into(),
                    name: "sg".into(),
                    abbreviation: "sg".into(),
                    catalog_source_id: Some("vSg".into()),
                    gloss_abbreviation: String::new(),
                },
                FeatureValueSymbol {
                    guid: "v-pl".into(),
                    name: "pl".into(),
                    abbreviation: "pl".into(),
                    catalog_source_id: Some("vPl".into()),
                    gloss_abbreviation: String::new(),
                },
            ],
        },
    ];
    let fs = FeatureStructure {
        values: vec![
            FeatureValue {
                feature: "c-subj".into(),
                value: FeatureValueKind::Complex {
                    value: FeatureStructure {
                        values: vec![
                            FeatureValue {
                                feature: "f-pers".into(),
                                value: FeatureValueKind::Closed {
                                    value: "v-1".into(),
                                },
                            },
                            FeatureValue {
                                feature: "f-num".into(),
                                value: FeatureValueKind::Closed {
                                    value: "v-sg".into(),
                                },
                            },
                        ],
                    },
                },
            },
            FeatureValue {
                feature: "c-obj".into(),
                value: FeatureValueKind::Complex {
                    value: FeatureStructure {
                        values: vec![
                            FeatureValue {
                                feature: "f-pers".into(),
                                value: FeatureValueKind::Closed {
                                    value: "v-3".into(),
                                },
                            },
                            FeatureValue {
                                feature: "f-num".into(),
                                value: FeatureValueKind::Closed {
                                    value: "v-pl".into(),
                                },
                            },
                        ],
                    },
                },
            },
            FeatureValue {
                feature: "c-poss".into(),
                value: FeatureValueKind::Complex {
                    value: FeatureStructure {
                        values: vec![FeatureValue {
                            feature: "f-pers".into(),
                            value: FeatureValueKind::Closed {
                                value: "v-3".into(),
                            },
                        }],
                    },
                },
            },
        ],
    };
    snap.lexicon
        .entries
        .push(infl_entry("e1", "m1", "x-agr", Some(fs)));
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics(&snap, &mut cat, Some("en"));
    let sem = cat.msa_sem_ops("m1").expect("compiled");
    assert_eq!(sem.source, SemOpSource::FwCatalogId);
    assert_eq!(cat.ir_schema_version, Some(IR_SCHEMA_VERSION));
    assert_eq!(
        sem.alternatives[0],
        vec![
            SemOp::Person {
                role: SemRole::Who,
                value: SemPerson::First
            },
            SemOp::Number {
                role: SemRole::Who,
                value: SemNumber::Singular
            },
            SemOp::Person {
                role: SemRole::Whom,
                value: SemPerson::Third
            },
            SemOp::Number {
                role: SemRole::Whom,
                value: SemNumber::Plural
            },
            SemOp::Person {
                role: SemRole::Owner,
                value: SemPerson::Third
            },
        ]
    );
    assert_eq!(
        cat.msas_with_sem_op(&SemOp::Person {
            role: SemRole::Whom,
            value: SemPerson::Third
        }),
        vec!["m1"]
    );
}

#[test]
fn portmanteau_sym_feat_val_expands_to_multiple_sem_ops() {
    let mut snap = minimal_snapshot_with_pos(Some("Noun"), "cat-n");
    snap.feature_systems.morphosyntactic.closed_features = vec![ClosedFeature {
        guid: "f-cell".into(),
        name: "Cell".into(),
        abbreviation: "cell".into(),
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
        values: vec![
            FeatureValueSymbol {
                guid: "v-gensg".into(),
                name: "gen.sg".into(),
                abbreviation: "gen.sg".into(),
                catalog_source_id: None,
                gloss_abbreviation: "GEN.SG".into(),
            },
            FeatureValueSymbol {
                guid: "v-indprtconneg".into(),
                name: "indprtconneg".into(),
                abbreviation: "indprtconneg".into(),
                catalog_source_id: None,
                gloss_abbreviation: "INDPRTCONNEG".into(),
            },
        ],
    }];
    snap.lexicon.entries.push(infl_entry(
        "e1",
        "m1",
        "",
        Some(FeatureStructure {
            values: vec![FeatureValue {
                feature: "f-cell".into(),
                value: FeatureValueKind::Closed {
                    value: "v-gensg".into(),
                },
            }],
        }),
    ));
    snap.lexicon.entries.push(infl_entry(
        "e2",
        "m2",
        "",
        Some(FeatureStructure {
            values: vec![FeatureValue {
                feature: "f-cell".into(),
                value: FeatureValueKind::Closed {
                    value: "v-indprtconneg".into(),
                },
            }],
        }),
    ));
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics(&snap, &mut cat, Some("en"));
    assert_eq!(
        cat.msa_sem_ops("m1").unwrap().alternatives[0],
        vec![
            SemOp::Case {
                value: SemCase::Genitive
            },
            SemOp::LooseNumber {
                value: SemNumber::Singular
            },
        ]
    );
    assert_eq!(
        cat.msa_sem_ops("m2").unwrap().alternatives[0],
        vec![
            SemOp::Mood {
                value: SemMood::Indicative
            },
            SemOp::Tense {
                value: SemTense::Preterite
            },
            SemOp::Mood {
                value: SemMood::Connegative
            },
        ]
    );
}

#[test]
fn pos_aware_std_fallback_and_etic_gaps() {
    let mut snap_v = minimal_snapshot_with_pos(Some("Verb"), "Verb");
    for (i, label) in [
        "LF", "CAUS", "INF", "PRF", "PTCP", "GER", "CONV", "CONNEG", "ABIL", "POT", "NMLZ", "REL",
        "COP", "POSS", "LOC.PASS",
    ]
    .iter()
    .enumerate()
    {
        snap_v
            .lexicon
            .entries
            .push(infl_entry(&format!("e{i}"), &format!("m{i}"), label, None));
    }
    let mut cat_v = make_catalog(&snap_v);
    compile_catalog_semantics(&snap_v, &mut cat_v, Some("en"));
    assert!(cat_v.sem_compile_warnings.is_empty());
    assert_eq!(
        cat_v.msa_sem_ops("m0").unwrap().alternatives[0],
        vec![SemOp::Voice {
            value: SemVoiceFocus::Locative
        }]
    );
    assert_eq!(
        cat_v.msa_sem_ops("m1").unwrap().alternatives[0],
        vec![SemOp::Deriv {
            value: SemDerivOp::Caus
        }]
    );
    assert_eq!(
        cat_v.msa_sem_ops("m13").unwrap().alternatives[0],
        vec![SemOp::Mood {
            value: SemMood::Possibility
        }]
    );
    assert_eq!(
        cat_v.msa_sem_ops("m14").unwrap().alternatives[0],
        vec![SemOp::Voice {
            value: SemVoiceFocus::Locative
        }]
    );

    let mut snap_n = minimal_snapshot_with_pos(Some("Noun"), "Noun");
    snap_n
        .lexicon
        .entries
        .push(infl_entry("e0", "m0", "POSS", None));
    snap_n
        .lexicon
        .entries
        .push(infl_entry("e1", "m1", "LOC", None));
    let mut cat_n = make_catalog(&snap_n);
    compile_catalog_semantics(&snap_n, &mut cat_n, Some("en"));
    assert_eq!(
        cat_n.msa_sem_ops("m0").unwrap().alternatives[0],
        vec![SemOp::Case {
            value: SemCase::Possessive
        }]
    );
    assert_eq!(
        cat_n.msa_sem_ops("m1").unwrap().alternatives[0],
        vec![SemOp::Case {
            value: SemCase::Locative
        }]
    );
}

#[test]
fn ambiguous_labels_overrides_and_non_fatal_warnings() {
    let mut snap = minimal_snapshot_with_pos(Some("Verb"), "Verb");
    snap.lexicon
        .entries
        .push(infl_entry("e-syn", "m-syn", "SG/PL", None));
    snap.lexicon
        .entries
        .push(infl_entry("e-ovr", "m-ovr", "ZORKTAG", None));
    snap.lexicon
        .entries
        .push(infl_entry("e-unk", "m-unk", "NOPE", None));
    snap.lexicon
        .entries
        .push(infl_entry("e-miss", "m-miss", "", None));
    snap.lexicon.entries.push(LexEntry {
        guid: "e-slot".into(),
        citation_form: vec![],
        lexeme_morph_type: MorphType::Suffix,
        allomorphs: vec![],
        msas: vec![Msa::Inflectional {
            guid: "m-slot".into(),
            part_of_speech: Some("pos-1".into()),
            slots: vec!["missing-slot".into()],
            features: None,
            exception_features: vec![],
        }],
        senses: vec![Sense {
            guid: "s-slot".into(),
            gloss: ws("PST"),
            definition: vec![],
            msa: Some("m-slot".into()),
        }],
        entry_refs: vec![],
    });
    let mut overrides = LabelOverrideMap::new();
    overrides.insert(
        "ZORKTAG".into(),
        vec![
            vec![SemOp::Tense {
                value: SemTense::Past,
            }],
            vec![SemOp::Aspect {
                value: SemAspect::Perfect,
            }],
        ],
    );
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics_with_overrides(&snap, &mut cat, Some("en"), &overrides);

    let syn = cat.msa_sem_ops("m-syn").unwrap();
    assert!(syn.ambiguous);
    assert_eq!(syn.alternatives.len(), 2);
    assert_eq!(syn.source, SemOpSource::StdTag);

    let ovr = cat.msa_sem_ops("m-ovr").unwrap();
    assert!(ovr.ambiguous);
    assert_eq!(ovr.alternatives.len(), 2);
    assert_eq!(ovr.source, SemOpSource::OverrideMap);

    let unk = cat.msa_sem_ops("m-unk").unwrap();
    assert_eq!(unk.source, SemOpSource::Unmapped);
    assert_eq!(unk.unmapped_reason, Some(SemWarningCode::UnmappedTag));

    let miss = cat.msa_sem_ops("m-miss").unwrap();
    assert_eq!(miss.source, SemOpSource::Unmapped);
    assert_eq!(miss.unmapped_reason, Some(SemWarningCode::MissingFwGloss));

    let codes: Vec<_> = cat.sem_compile_warnings.iter().map(|w| w.code).collect();
    assert!(codes.contains(&SemWarningCode::AmbiguousTag));
    assert!(codes.contains(&SemWarningCode::UnmappedTag));
    assert!(codes.contains(&SemWarningCode::MissingFwGloss));
    assert!(codes.contains(&SemWarningCode::UnknownSlot));
}

#[test]
fn untagged_morphotactic_features_do_not_warn() {
    let mut snap = minimal_snapshot_with_pos(Some("Verb"), "Verb");
    snap.feature_systems.morphosyntactic.closed_features = vec![ClosedFeature {
        guid: "f-gate".into(),
        name: "allows-x".into(),
        abbreviation: "ax".into(),
        catalog_source_id: None,
        gloss_abbreviation: String::new(),
        values: vec![FeatureValueSymbol {
            guid: "v-yes".into(),
            name: "yes".into(),
            abbreviation: "y".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        }],
    }];
    snap.lexicon.entries.push(infl_entry(
        "e1",
        "m1",
        "PST",
        Some(FeatureStructure {
            values: vec![FeatureValue {
                feature: "f-gate".into(),
                value: FeatureValueKind::Closed {
                    value: "v-yes".into(),
                },
            }],
        }),
    ));
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics(&snap, &mut cat, Some("en"));
    assert!(cat.sem_compile_warnings.is_empty());
    assert_eq!(
        cat.msa_sem_ops("m1").unwrap().alternatives[0],
        vec![SemOp::Tense {
            value: SemTense::Past
        }]
    );
}

#[test]
fn fw_object_and_possessor_containers_do_not_duplicate_unroled_gloss_tags() {
    let mut snap = minimal_snapshot_with_pos(Some("Verb"), "Verb");
    let ms = &mut snap.feature_systems.morphosyntactic;
    ms.complex_features = vec![
        ComplexFeature {
            guid: "c-obj".into(),
            name: "obj".into(),
            abbreviation: "o".into(),
            catalog_source_id: Some("cObjAgr".into()),
            gloss_abbreviation: String::new(),
            feature_type: None,
        },
        ComplexFeature {
            guid: "c-poss".into(),
            name: "poss".into(),
            abbreviation: "p".into(),
            catalog_source_id: Some("cPossessorAgr".into()),
            gloss_abbreviation: String::new(),
            feature_type: None,
        },
    ];
    ms.closed_features = vec![
        ClosedFeature {
            guid: "f-pers".into(),
            name: "person".into(),
            abbreviation: "pers".into(),
            catalog_source_id: Some("fPers".into()),
            gloss_abbreviation: String::new(),
            values: vec![
                FeatureValueSymbol {
                    guid: "v-1".into(),
                    name: "1".into(),
                    abbreviation: "1".into(),
                    catalog_source_id: Some("v1".into()),
                    gloss_abbreviation: String::new(),
                },
                FeatureValueSymbol {
                    guid: "v-3".into(),
                    name: "3".into(),
                    abbreviation: "3".into(),
                    catalog_source_id: Some("v3".into()),
                    gloss_abbreviation: String::new(),
                },
            ],
        },
        ClosedFeature {
            guid: "f-num".into(),
            name: "number".into(),
            abbreviation: "num".into(),
            catalog_source_id: Some("fNum".into()),
            gloss_abbreviation: String::new(),
            values: vec![
                FeatureValueSymbol {
                    guid: "v-sg".into(),
                    name: "sg".into(),
                    abbreviation: "sg".into(),
                    catalog_source_id: Some("vSg".into()),
                    gloss_abbreviation: String::new(),
                },
                FeatureValueSymbol {
                    guid: "v-pl".into(),
                    name: "pl".into(),
                    abbreviation: "pl".into(),
                    catalog_source_id: Some("vPl".into()),
                    gloss_abbreviation: String::new(),
                },
            ],
        },
    ];
    let obj_fs = FeatureStructure {
        values: vec![FeatureValue {
            feature: "c-obj".into(),
            value: FeatureValueKind::Complex {
                value: FeatureStructure {
                    values: vec![
                        FeatureValue {
                            feature: "f-pers".into(),
                            value: FeatureValueKind::Closed {
                                value: "v-3".into(),
                            },
                        },
                        FeatureValue {
                            feature: "f-num".into(),
                            value: FeatureValueKind::Closed {
                                value: "v-pl".into(),
                            },
                        },
                    ],
                },
            },
        }],
    };
    let poss_fs = FeatureStructure {
        values: vec![FeatureValue {
            feature: "c-poss".into(),
            value: FeatureValueKind::Complex {
                value: FeatureStructure {
                    values: vec![
                        FeatureValue {
                            feature: "f-pers".into(),
                            value: FeatureValueKind::Closed {
                                value: "v-1".into(),
                            },
                        },
                        FeatureValue {
                            feature: "f-num".into(),
                            value: FeatureValueKind::Closed {
                                value: "v-sg".into(),
                            },
                        },
                    ],
                },
            },
        }],
    };
    snap.lexicon
        .entries
        .push(infl_entry("e-obj", "m-obj", "3PL.PST", Some(obj_fs)));
    snap.lexicon
        .entries
        .push(infl_entry("e-poss", "m-poss", "1SG", Some(poss_fs)));
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics(&snap, &mut cat, Some("en"));

    assert_eq!(
        cat.msa_sem_ops("m-obj").unwrap().alternatives[0],
        vec![
            SemOp::Person {
                role: SemRole::Whom,
                value: SemPerson::Third
            },
            SemOp::Number {
                role: SemRole::Whom,
                value: SemNumber::Plural
            },
            SemOp::Tense {
                value: SemTense::Past
            },
        ]
    );
    assert_eq!(
        cat.msa_sem_ops("m-poss").unwrap().alternatives[0],
        vec![
            SemOp::Person {
                role: SemRole::Owner,
                value: SemPerson::First
            },
            SemOp::Number {
                role: SemRole::Owner,
                value: SemNumber::Singular
            },
        ]
    );
}

#[test]
fn role_plus_modifier_tags_without_person_resolve_cleanly() {
    let mut snap = minimal_snapshot_with_pos(Some("Noun"), "Noun");
    for (i, label) in ["SBJ.SG", "OBJ.PL", "POSS.SG"].iter().enumerate() {
        snap.lexicon
            .entries
            .push(infl_entry(&format!("e{i}"), &format!("m{i}"), label, None));
    }
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics(&snap, &mut cat, Some("en"));
    assert!(cat.sem_compile_warnings.is_empty());
    assert_eq!(
        cat.msa_sem_ops("m0").unwrap().alternatives[0],
        vec![SemOp::Number {
            role: SemRole::Who,
            value: SemNumber::Singular
        }]
    );
    assert_eq!(
        cat.msa_sem_ops("m1").unwrap().alternatives[0],
        vec![SemOp::Number {
            role: SemRole::Whom,
            value: SemNumber::Plural
        }]
    );
    assert_eq!(
        cat.msa_sem_ops("m2").unwrap().alternatives[0],
        vec![SemOp::Number {
            role: SemRole::Owner,
            value: SemNumber::Singular
        }]
    );
}

#[test]
fn override_map_supersedes_shipped_std_tag_table() {
    let mut snap = minimal_snapshot_with_pos(Some("Verb"), "Verb");
    snap.lexicon
        .entries
        .push(infl_entry("e1", "m1", "PST", None));
    let mut overrides = LabelOverrideMap::new();
    overrides.insert(
        "PST".into(),
        vec![vec![SemOp::Aspect {
            value: SemAspect::Perfect,
        }]],
    );
    let mut cat = make_catalog(&snap);
    compile_catalog_semantics_with_overrides(&snap, &mut cat, Some("en"), &overrides);
    let sem = cat.msa_sem_ops("m1").unwrap();
    assert_eq!(sem.source, SemOpSource::OverrideMap);
    assert_eq!(
        sem.alternatives[0],
        vec![SemOp::Aspect {
            value: SemAspect::Perfect
        }]
    );
}
