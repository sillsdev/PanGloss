use pg_snapshot::feature::{ClosedFeature, FeatureValueSymbol};
use pg_snapshot::lexicon::RuleMapping;
use pg_snapshot::phonology::{NaturalClass, PhonContext, Phoneme};
use pg_snapshot::Snapshot;
use rusqlite::Connection;
use std::collections::BTreeMap;

mod common;
use common::base::*;
use common::environment::*;
use common::gate::*;
use common::reference::*;
use common::rules::*;

const PHONEME_U: &str = "00000000-0000-0000-0000-000000000102";

const PHONEME_BARRED_U: &str = "00000000-0000-0000-0000-000000000107";

const PHONEME_D: &str = "00000000-0000-0000-0000-000000000108";

fn side_row(db: &Connection, environment: &str, side: &str) -> (String, String) {
    db.query_row(
        "SELECT canonical_key, shape FROM environment_side WHERE environment_guid=?1 AND side=?2",
        rusqlite::params![environment, side],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

fn side_members(db: &Connection, environment: &str, side: &str) -> Vec<(String, Option<String>)> {
    db.prepare(
        "SELECT member_kind, phoneme_guid FROM environment_side_member WHERE environment_guid=?1 AND side=?2 ORDER BY member_key",
    )
    .unwrap()
    .query_map(rusqlite::params![environment, side], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn equal_environments_written_differently_share_canonical_keys() {
    let db = publish_gates(&side_snapshot(), "equal-sides.sqlite");
    assert_eq!(
        side_row(&db, ENV_SIDE_V_SPACED, "left").0,
        side_row(&db, ENV_SIDE_V_COMPACT, "left").0,
        "spacing does not change the key"
    );
    assert_eq!(
        side_row(&db, ENV_SIDE_C_RIGHT, "right").0,
        side_row(&db, ENV_SIDE_CONSONANT_RIGHT, "right").0,
        "classes with the same effective members share a key"
    );
    assert_ne!(
        side_row(&db, ENV_SIDE_C_RIGHT, "right").0,
        side_row(&db, ENV_SIDE_V_COMPACT, "left").0,
        "different members give different keys"
    );
}

#[test]
fn single_segment_side_lists_its_members() {
    let db = publish_gates(&side_snapshot(), "single-segment.sqlite");
    assert_eq!(side_row(&db, ENV_SIDE_C_RIGHT, "right").1, "single_segment");
    assert_eq!(
        side_members(&db, ENV_SIDE_C_RIGHT, "right"),
        // The class lists K and M over featured sounds, so it takes every sound with their shared features.
        ["101", "102", "103", "104", "105", "106", "110"]
            .map(|n| (
                "phoneme".to_string(),
                Some(format!("00000000-0000-0000-0000-000000000{n}"))
            ))
            .to_vec()
    );
    assert_eq!(side_row(&db, ENV_RIGHT_ANCHOR, "right").1, "single_segment");
    assert_eq!(
        side_members(&db, ENV_RIGHT_ANCHOR, "right"),
        vec![
            ("phoneme".to_string(), Some(PHONEME_TS.to_string())),
            ("boundary".to_string(), None),
        ],
        "a word boundary beside the one segment is a member"
    );
    assert_eq!(side_row(&db, ENV_VALID, "left").1, "word_boundary");
    assert_eq!(
        side_members(&db, ENV_VALID, "left"),
        vec![("boundary".to_string(), None)]
    );
}

#[test]
fn multi_segment_side_is_complex_without_members() {
    let db = publish_gates(&side_snapshot(), "complex-side.sqlite");
    assert_eq!(side_row(&db, ENV_SIDE_MULTI, "left").1, "complex");
    assert!(side_members(&db, ENV_SIDE_MULTI, "left").is_empty());
    assert_eq!(side_row(&db, ENV_REPEAT, "left").1, "complex");
    assert!(side_members(&db, ENV_REPEAT, "left").is_empty());
    assert_eq!(side_row(&db, ENV_VALID, "right").1, "empty");
}

#[test]
fn only_valid_environments_have_sides() {
    let db = publish_gates(&side_snapshot(), "valid-sides.sqlite");
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_side s JOIN environment e ON e.guid=s.environment_guid WHERE e.parse_status <> 'valid'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_side WHERE environment_guid=?1",
            [ENV_INVALID],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM environment_side WHERE environment_guid=?1",
            [ENV_VALID],
            |row| row.get::<_, i64>(0),
        )
        .unwrap(),
        2
    );
}

#[test]
fn match_basis_uses_assignment_provenance_for_single_valued_features() {
    let mut source = environment_snapshot();
    source.feature_systems.phonological.closed_features[0]
        .values
        .truncate(1);
    for phoneme in &mut source.phonology.phonemes {
        phoneme.features = Some(closed_structure(FEATURE_VOICE, VALUE_PLUS));
    }
    let place = "00000000-0000-0000-0000-0000000001b0";
    let coronal = "00000000-0000-0000-0000-0000000001b1";
    source
        .feature_systems
        .phonological
        .closed_features
        .push(ClosedFeature {
            guid: place.into(),
            name: "Place".into(),
            abbreviation: "place".into(),
            values: vec![FeatureValueSymbol {
                guid: coronal.into(),
                name: "Coronal".into(),
                abbreviation: "cor".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        });
    source
        .phonology
        .phonemes
        .iter_mut()
        .find(|phoneme| phoneme.guid == PHONEME_TS)
        .unwrap()
        .features = Some(closed_structure(place, coronal));
    let labels = |source: &Snapshot| -> Vec<(String, String)> {
        let db = publish_gates(source, "single-valued-match-basis.sqlite");
        let rows = db.prepare(
            "SELECT phoneme_guid, match_basis FROM natural_class_effective_member WHERE natural_class_guid=?1 ORDER BY phoneme_guid",
        )
        .unwrap()
        .query_map([NC_VOICED], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
        rows
    };
    let expected: Vec<_> = source
        .phonology
        .phonemes
        .iter()
        .map(|phoneme| {
            (
                phoneme.guid.clone(),
                if phoneme.guid == PHONEME_TS {
                    "underspecified"
                } else {
                    "specified"
                }
                .to_string(),
            )
        })
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .collect();
    let single_valued = labels(&source);
    assert_eq!(single_valued, expected);
    source.feature_systems.phonological.closed_features[0]
        .values
        .push(FeatureValueSymbol {
            guid: VALUE_MINUS.into(),
            name: "Voiceless".into(),
            abbreviation: "-".into(),
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        });
    assert_eq!(
        labels(&source),
        single_valued,
        "an unused value cannot change assignment provenance"
    );
}

#[test]
fn underspecified_member_has_match_basis_underspecified() {
    let mut source = side_snapshot();
    let feature_guid = "00000000-0000-0000-0000-0000000001b0";
    let value_guid = "00000000-0000-0000-0000-0000000001b1";
    source
        .feature_systems
        .phonological
        .closed_features
        .push(ClosedFeature {
            guid: feature_guid.into(),
            name: "Place".into(),
            abbreviation: "place".into(),
            values: vec![FeatureValueSymbol {
                guid: value_guid.into(),
                name: "Coronal".into(),
                abbreviation: "cor".into(),
                catalog_source_id: None,
                gloss_abbreviation: String::new(),
            }],
            catalog_source_id: None,
            gloss_abbreviation: String::new(),
        });
    source
        .phonology
        .phonemes
        .iter_mut()
        .find(|phoneme| phoneme.guid == PHONEME_TS)
        .unwrap()
        .features = Some(closed_structure(feature_guid, value_guid));
    let db = publish_gates(&source, "match-basis.sqlite");
    let basis = |phoneme: &str| -> String {
        db.query_row(
            "SELECT match_basis FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid=?2",
            rusqlite::params![NC_VOICED, phoneme],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(
        basis(PHONEME_TS),
        "underspecified",
        "ts has no voicing value"
    );
    assert_eq!(basis(PHONEME_K), "specified", "k is explicitly voiced");
    let listed: String = db
        .query_row(
            "SELECT match_basis FROM natural_class_effective_member WHERE natural_class_guid=?1 AND phoneme_guid=?2",
            rusqlite::params![NC_C, PHONEME_M],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(listed, "listed");
}

#[test]
fn compiled_form_segments_follow_the_compiler() {
    let mut source = snapshot();
    for (guid, rep) in [(PHONEME_BARRED_U, "ɯ"), (PHONEME_D, "d")] {
        source.phonology.phonemes.push(Phoneme {
            guid: guid.into(),
            name: rep.into(),
            representations: vec![ws("qaa", rep)],
            features: None,
            basic_ipa_symbol: None,
        });
    }
    entry_mut(&mut source, ENTRY_SUFFIX).allomorphs[0].forms = vec![ws("qaa", "ɯd")];
    let db = publish_gates(&source, "compiled-suffix.sqlite");
    let suffix = output_for_allomorph(&db, ALLO_SUFFIX);
    assert_eq!(
        form_segments(&db, suffix),
        vec![
            (0, "boundary".to_string(), None),
            (1, "phoneme".to_string(), Some(PHONEME_BARRED_U.to_string())),
            (2, "phoneme".to_string(), Some(PHONEME_D.to_string())),
        ],
        "a suffix -ɯd is the compiler's morpheme boundary, then the segments ɯ and d"
    );
    assert_eq!(
        db.query_row(
            "SELECT token_text FROM compiled_form_segment WHERE output_id=?1 AND ordinal=0",
            [suffix],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        "+",
        "the synthetic morpheme boundary is identified by its text"
    );

    let mut process = process_snapshot(
        PROCESS_ALLO,
        vec![PhonContext::Variable],
        vec![
            RuleMapping::CopyFromInput { part: 1 },
            RuleMapping::InsertSegments { text: "u".into() },
            RuleMapping::InsertNaturalClass {
                natural_class: NC_C.into(),
            },
        ],
    );
    process.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_C.into(),
        name: "C".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&process, "compiled-process.sqlite");
    let output = output_for_allomorph(&db, PROCESS_ALLO);
    assert_eq!(
        db.prepare(
            "SELECT ordinal, segment_kind FROM compiled_form_segment WHERE output_id=?1 ORDER BY ordinal",
        )
        .unwrap()
        .query_map([output], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap(),
        vec![
            (0, "variable".to_string()),
            (1, "phoneme".to_string()),
            (2, "natural_class".to_string()),
        ]
    );
    assert_eq!(
        form_segments(&db, output)[1].2.as_deref(),
        Some(PHONEME_U),
        "an inserted literal is the phoneme it segments to"
    );
    assert_eq!(
        db.query_row(
            "SELECT natural_class_guid FROM compiled_form_segment WHERE output_id=?1 AND ordinal=2",
            [output],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
        NC_C
    );
}

fn form_segments(db: &Connection, output: i64) -> Vec<(i64, String, Option<String>)> {
    db.prepare(
        "SELECT ordinal, segment_kind, phoneme_guid FROM compiled_form_segment WHERE output_id=?1 ORDER BY ordinal",
    )
    .unwrap()
    .query_map([output], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}
