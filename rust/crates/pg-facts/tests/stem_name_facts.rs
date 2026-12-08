use pg_snapshot::feature::FeatureStructure;
use pg_snapshot::morphology::{ExceptionFeature, StemName};

mod common;
use common::base::*;
use common::entries::*;
use common::gate::*;

const STEM_NAME_EMPTY: &str = "00000000-0000-0000-0000-0000000000d1";

const EXCEPTION_FEATURE: &str = "00000000-0000-0000-0000-0000000000d2";

#[test]
fn stem_names_with_regions_are_published() {
    let mut source = gate_snapshot();
    source.morphology.parts_of_speech[0]
        .stem_names
        .push(StemName {
            guid: STEM_NAME_EMPTY.into(),
            name: "Empty".into(),
            abbreviation: Some("E".into()),
            regions: vec![FeatureStructure { values: Vec::new() }],
        });
    let db = publish_gates(&source, "stem-names.sqlite");
    let stem = |guid: &str| -> (String, String, Option<String>, i64) {
        db.query_row(
            "SELECT category_guid, name, abbreviation, nonempty_region_count FROM stem_name WHERE guid = ?1",
            [guid],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap()
    };
    assert_eq!(stem(STEM_NAME), (POS.into(), "Region".into(), None, 1));
    assert_eq!(
        stem(STEM_NAME_EMPTY),
        (POS.into(), "Empty".into(), Some("E".into()), 0)
    );
    let region: (i64, String, String) = db
        .query_row(
            "SELECT r.ordinal, f.owner_kind, f.role FROM stem_name_region r \
             JOIN feature_structure f ON f.fs_id = r.fs_id WHERE r.stem_name_guid = ?1",
            [STEM_NAME],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(region, (0, "stemName".into(), "region".into()));
    let empty_region_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM stem_name_region WHERE stem_name_guid = ?1",
            [STEM_NAME_EMPTY],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(empty_region_rows, 1);
}

#[test]
fn exception_features_are_defined() {
    let mut source = snapshot();
    source.morphology.exception_features = vec![ExceptionFeature {
        guid: EXCEPTION_FEATURE.into(),
        name: "Hard stem".into(),
        abbreviation: "hard".into(),
    }];
    let db = publish_gates(&source, "exception-features.sqlite");
    let rows: Vec<(String, String, String)> = db
        .prepare("SELECT guid, name, abbreviation FROM exception_feature")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![(EXCEPTION_FEATURE.into(), "Hard stem".into(), "hard".into())]
    );
}

#[test]
fn irregular_inflection_types_carry_their_slots() {
    let mut source = snapshot();
    source.morphology.lex_entry_infl_types = vec![infl_type(
        vec![SLOT.into(), SLOT_TWO.into()],
        Some(plural_number()),
    )];
    let db = publish_gates(&source, "infl-types.sqlite");
    let (name, abbreviation, fs_id): (String, String, Option<i64>) = db
        .query_row(
            "SELECT name, abbreviation, fs_id FROM lex_entry_infl_type WHERE guid = ?1",
            [INFL_TYPE],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (name.as_str(), abbreviation.as_str()),
        ("Irregular plural", "irrPl")
    );
    let owner: (String, String) = db
        .query_row(
            "SELECT owner_kind, role FROM feature_structure WHERE fs_id = ?1",
            [fs_id.expect("the infl type's features are published")],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(owner, ("inflType".into(), "features".into()));
    let slots: Vec<(i64, String)> = db
        .prepare("SELECT ordinal, slot_guid FROM lex_entry_infl_type_slot WHERE infl_type_guid = ?1 ORDER BY ordinal")
        .unwrap()
        .query_map([INFL_TYPE], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(slots, vec![(0, SLOT.into()), (1, SLOT_TWO.into())]);
}
