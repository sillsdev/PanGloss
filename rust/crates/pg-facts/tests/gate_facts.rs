use pg_snapshot::feature::{FeatureStructure, FeatureValue, FeatureValueKind};
use pg_snapshot::lexicon::Msa;
use pg_snapshot::morphology::MorphType;

mod common;
use common::base::*;
use common::gate::*;
use common::reference::*;

const INFL_CLASS_UNDEFINED: &str = "00000000-0000-0000-0000-0000000000b5";

const STEM_NAME_UNDEFINED: &str = "00000000-0000-0000-0000-0000000000b7";

const ALLO_DERIVED: &str = "00000000-0000-0000-0000-0000000000b9";

const MSA_DERIVED: &str = "00000000-0000-0000-0000-0000000000ba";

const ENTRY_DERIVED: &str = "00000000-0000-0000-0000-0000000000bb";

const SENSE_DERIVED: &str = "00000000-0000-0000-0000-0000000000bc";

const ENTRY_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000bd";

const SENSE_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000be";

const ALLO_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000bf";

const MSA_GATED_ORPHAN: &str = "00000000-0000-0000-0000-0000000000c0";

#[test]
fn guid_shaped_stem_names_remain_verbatim_and_distinct_in_gate_signatures() {
    let mut source = gate_snapshot();
    let upper = "D7F71344-6E6E-4E5B-8E2A-0A1B2C3D4E5F";
    let lower = upper.to_ascii_lowercase();
    let stems = &mut source.morphology.parts_of_speech[0].stem_names;
    stems[0].name = upper.into();
    let mut second = stems[0].clone();
    second.guid = STEM_NAME_UNDEFINED.into();
    second.name = lower.clone();
    stems.push(second);
    allomorph_mut(&mut source, ALLO_ROOT).stem_name = Some(STEM_NAME.into());
    allomorph_mut(&mut source, ALLO_ROOT_TWO).stem_name = Some(STEM_NAME_UNDEFINED.into());
    let db = publish_gates(&source, "guid-stem-names.sqlite");
    let signature = |allomorph: &str| -> String {
        db.query_row(
            "SELECT gate_signature FROM compiled_output WHERE output_id=?1",
            [output_for_allomorph(&db, allomorph)],
            |row| row.get(0),
        )
        .unwrap()
    };
    let upper_signature = signature(ALLO_ROOT);
    let lower_signature = signature(ALLO_ROOT_TWO);
    assert_ne!(upper_signature, lower_signature);
    for (stem, name, signature) in [
        (STEM_NAME, upper, upper_signature),
        (STEM_NAME_UNDEFINED, lower.as_str(), lower_signature),
    ] {
        assert_eq!(signature, format!("mpr=;xmpr=;fs=[];stem={name}"));
        assert_eq!(
            db.query_row("SELECT name FROM stem_name WHERE guid=?1", [stem], |row| {
                row.get::<_, String>(0)
            })
            .unwrap(),
            name
        );
    }
}

#[test]
fn allomorph_form_class_matches_source_class() {
    let db = publish_gates(&gate_snapshot(), "form-class.sqlite");
    let class_of = |guid: &str| -> String {
        db.query_row(
            "SELECT form_class FROM allomorph WHERE guid = ?1",
            [guid],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(class_of(ALLO_ROOT), "stem");
    assert_eq!(class_of(ALLO_SUFFIX), "affix");
    assert_eq!(class_of(ALLO_PROCESS), "process");
}

#[test]
fn ms_env_part_of_speech_is_an_ignored_gate() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_part_of_speech = Some(POS.into());
    let db = publish_gates(&source, "part-of-speech.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate(
            "required_category",
            0,
            Some(POS),
            "ignored",
            Some("msEnvPartOfSpeechNotRead"),
        )]
    );
}

#[test]
fn inflection_classes_on_inflectional_affix_are_applied_and_derivational_are_ignored() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).inflection_classes = vec![INFL_CLASS.into()];
    let mut derived = allomorph(ALLO_DERIVED, MorphType::Suffix, "ka");
    derived.inflection_classes = vec![INFL_CLASS.into()];
    source.lexicon.entries.push(entry(
        ENTRY_DERIVED,
        SENSE_DERIVED,
        derived,
        Msa::Derivational {
            guid: MSA_DERIVED.into(),
            from_part_of_speech: Some(POS.into()),
            to_part_of_speech: Some(POS.into()),
            from_features: None,
            to_features: None,
            from_inflection_class: None,
            to_inflection_class: None,
            from_exception_features: Vec::new(),
            to_exception_features: Vec::new(),
            from_stem_name: None,
        },
        "derived",
    ));
    let db = publish_gates(&source, "inflection-applied.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "applied",
            None
        )]
    );
    assert_eq!(
        gate_rows(&db, ALLO_DERIVED),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "ignored",
            Some("derivationalMsaIgnoresAlloClasses"),
        )]
    );
}

#[test]
fn process_allomorph_inflection_classes_are_applied() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_PROCESS).inflection_classes = vec![INFL_CLASS.into()];
    let db = publish_gates(&source, "process-classes.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_PROCESS),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "applied",
            None
        )]
    );
}

#[test]
fn unresolved_inflection_class_gate_is_unresolved() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).inflection_classes = vec![INFL_CLASS_UNDEFINED.into()];
    let db = publish_gates(&source, "unresolved-class.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS_UNDEFINED),
            "unresolved",
            None,
        )]
    );
}

#[test]
fn required_features_gate_points_at_a_feature_structure() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_features = Some(FeatureStructure {
        values: vec![FeatureValue {
            feature: MS_NUMBER.into(),
            value: FeatureValueKind::Closed {
                value: MS_PLURAL.into(),
            },
        }],
    });
    let db = publish_gates(&source, "required-features.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate("required_features", 0, None, "applied", None)]
    );
    let (owner_kind, owner_guid, role, value): (String, String, String, String) = db
        .query_row(
            "SELECT fs.owner_kind, fs.owner_guid, fs.role, fa.value_guid \
             FROM allomorph_gate g JOIN feature_structure fs ON fs.fs_id = g.fs_id \
             JOIN feature_assignment fa ON fa.fs_id = fs.fs_id \
             WHERE g.allomorph_guid = ?1 AND g.gate_kind = 'required_features'",
            [ALLO_SUFFIX],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (
            owner_kind.as_str(),
            owner_guid.as_str(),
            role.as_str(),
            value.as_str()
        ),
        ("allomorph", ALLO_SUFFIX, "required_features", MS_PLURAL)
    );
}

#[test]
fn stem_name_gate_is_applied_when_it_resolves_and_unresolved_otherwise() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_ROOT).stem_name = Some(STEM_NAME.into());
    allomorph_mut(&mut source, ALLO_ROOT_TWO).stem_name = Some(STEM_NAME_UNDEFINED.into());
    let db = publish_gates(&source, "stem-name.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_ROOT),
        vec![gate("stem_name", 0, Some(STEM_NAME), "applied", None)]
    );
    assert_eq!(
        gate_rows(&db, ALLO_ROOT_TWO),
        vec![gate(
            "stem_name",
            0,
            Some(STEM_NAME_UNDEFINED),
            "unresolved",
            None,
        )]
    );
}

#[test]
fn gate_of_an_owner_the_compiler_never_loaded_is_owner_not_loaded() {
    let mut source = gate_snapshot();
    let mut orphan = entry(
        ENTRY_GATED_ORPHAN,
        SENSE_GATED_ORPHAN,
        allomorph(ALLO_GATED_ORPHAN, MorphType::Suffix, "ni"),
        Msa::Inflectional {
            guid: MSA_GATED_ORPHAN.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "orphan",
    );
    orphan.msas.clear();
    orphan.senses[0].msa = None;
    orphan.allomorphs[0].inflection_classes = vec![INFL_CLASS.into()];
    source.lexicon.entries.push(orphan);
    let db = publish_gates(&source, "owner-not-loaded.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_GATED_ORPHAN),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "owner_not_loaded",
            None,
        )]
    );
}

#[test]
fn msa_features_are_normalized_rows() {
    let mut source = gate_snapshot();
    if let Msa::Inflectional { features, .. } = &mut entry_mut(&mut source, ENTRY_SUFFIX).msas[0] {
        *features = Some(FeatureStructure {
            values: vec![FeatureValue {
                feature: MS_NUMBER.into(),
                value: FeatureValueKind::Closed {
                    value: MS_PLURAL.into(),
                },
            }],
        });
    } else {
        panic!("suffix fixture must have an inflectional MSA");
    }
    let db = publish_gates(&source, "msa-features.sqlite");
    let json_columns: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master m, pragma_table_info(m.name) p \
             WHERE m.type = 'table' AND p.name LIKE '%structure%' AND p.name LIKE '%json%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(json_columns, 0);
    let legacy_table: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'msa_feature_structure'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(legacy_table, 0);
    let (fs_id, role): (i64, String) = db
        .query_row(
            "SELECT fs_id, role FROM feature_structure WHERE owner_kind = 'msa' AND owner_guid = ?1",
            [MSA_SUFFIX],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(role, "features");
    let value: String = db
        .query_row(
            "SELECT value_guid FROM feature_assignment WHERE fs_id = ?1",
            [fs_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(value, MS_PLURAL);
}

const ENTRY_GATE_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000c1";

const SENSE_GATE_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000c2";

const MSA_GATE_CIRCUMFIX: &str = "00000000-0000-0000-0000-0000000000c3";

const ALLO_GATE_PREFIX: &str = "00000000-0000-0000-0000-0000000000c4";

const ALLO_GATE_SUFFIX: &str = "00000000-0000-0000-0000-0000000000c5";

#[test]
fn circumfix_halves_publish_prefix_classes_applied_and_suffix_gates_ignored() {
    let mut source = gate_snapshot();
    let mut prefix = allomorph(ALLO_GATE_PREFIX, MorphType::Prefix, "ma");
    prefix.inflection_classes = vec![INFL_CLASS.into()];
    let mut suffix = allomorph(ALLO_GATE_SUFFIX, MorphType::Suffix, "u");
    suffix.inflection_classes = vec![INFL_CLASS.into()];
    suffix.ms_env_features = Some(plural_number());
    let mut circumfix = entry(
        ENTRY_GATE_CIRCUMFIX,
        SENSE_GATE_CIRCUMFIX,
        prefix,
        Msa::Inflectional {
            guid: MSA_GATE_CIRCUMFIX.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "circumfix",
    );
    circumfix.lexeme_morph_type = MorphType::Circumfix;
    circumfix.allomorphs.push(suffix);
    source.lexicon.entries.push(circumfix);
    let db = publish_gates(&source, "circumfix-gates.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_GATE_PREFIX),
        vec![gate(
            "inflection_class",
            0,
            Some(INFL_CLASS),
            "applied",
            None
        )]
    );
    assert_eq!(
        gate_rows(&db, ALLO_GATE_SUFFIX),
        vec![
            gate(
                "inflection_class",
                0,
                Some(INFL_CLASS),
                "ignored",
                Some("circumfixSuffixClassesNotRead"),
            ),
            gate(
                "required_features",
                0,
                None,
                "ignored",
                Some("circumfixIgnoresAllomorphGates"),
            ),
        ]
    );
}

#[test]
fn process_allomorph_required_features_is_not_attempted() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_PROCESS).ms_env_features = Some(plural_number());
    let db = publish_gates(&source, "process-features.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_PROCESS),
        vec![gate(
            "required_features",
            0,
            None,
            "not_attempted",
            Some("notAnAffixAllomorph"),
        )]
    );
}
