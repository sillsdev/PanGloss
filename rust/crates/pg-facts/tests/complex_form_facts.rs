use pg_snapshot::lexicon::{EntryRef, RefType};
use pg_snapshot::Snapshot;
use rusqlite::Connection;

mod common;
use common::base::*;
use common::entries::*;
use common::gate::*;
use common::light::*;

const PLAIN_VARIANT_TYPE: &str = "00000000-0000-0000-0000-0000000000d4";

const VARIANT_REF: &str = "00000000-0000-0000-0000-0000000000d5";

const UNRESOLVED_COMPONENT: &str = "00000000-0000-0000-0000-0000000000d6";

#[test]
fn variant_links_name_component_and_types() {
    let mut source = snapshot();
    source.morphology.lex_entry_infl_types = vec![infl_type(Vec::new(), None)];
    entry_mut(&mut source, ENTRY_ROOT_TWO).entry_refs = vec![EntryRef::Variant {
        ref_type: RefType::Variant,
        guid: VARIANT_REF.into(),
        component_lexemes: vec![
            SENSE_ROOT.into(),
            ENTRY_ROOT.into(),
            UNRESOLVED_COMPONENT.into(),
        ],
        variant_entry_types: vec![INFL_TYPE.into(), PLAIN_VARIANT_TYPE.into()],
    }];
    let db = publish_gates(&source, "variants.sqlite");
    let components: Vec<(String, String, i64, String, String)> = db
        .prepare("SELECT variant_entry_guid, ref_guid, ordinal, component_guid, component_kind FROM entry_variant ORDER BY ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let component = |ordinal: i64, guid: &str, kind: &str| {
        (
            ENTRY_ROOT_TWO.into(),
            VARIANT_REF.into(),
            ordinal,
            guid.into(),
            kind.into(),
        )
    };
    assert_eq!(
        components,
        vec![
            component(0, SENSE_ROOT, "sense"),
            component(1, ENTRY_ROOT, "entry"),
            component(2, UNRESOLVED_COMPONENT, "unresolved"),
        ]
    );
    let types: Vec<(String, i64, String, i64)> = db
        .prepare("SELECT ref_guid, ordinal, type_guid, is_infl_type FROM entry_variant_type ORDER BY ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        types,
        vec![
            (VARIANT_REF.into(), 0, INFL_TYPE.into(), 1),
            (VARIANT_REF.into(), 1, PLAIN_VARIANT_TYPE.into(), 0),
        ]
    );
}

#[test]
fn complex_form_links_are_published_only_for_sense_less_entries() {
    let mut source = snapshot();
    let complex = |guid: &str| EntryRef::ComplexForm {
        ref_type: RefType::ComplexForm,
        guid: guid.into(),
        component_lexemes: vec![ENTRY_ROOT.into()],
        complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
    };
    {
        let sense_less = entry_mut(&mut source, ENTRY_ROOT_TWO);
        sense_less.senses.clear();
        sense_less.entry_refs = vec![complex(VARIANT_REF)];
    }
    let with_senses = entry_mut(&mut source, ENTRY_ROOT);
    assert!(
        !with_senses.senses.is_empty(),
        "the control entry keeps its senses"
    );
    with_senses.entry_refs = vec![complex(UNRESOLVED_COMPONENT)];
    let db = publish_gates(&source, "complex-form-variants.sqlite");
    let links: Vec<(String, String, String, String)> = db
        .prepare("SELECT variant_entry_guid, ref_guid, component_guid, component_kind FROM entry_variant ORDER BY ordinal")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        links,
        vec![(
            ENTRY_ROOT_TWO.into(),
            VARIANT_REF.into(),
            ENTRY_ROOT.into(),
            "entry".into()
        )]
    );
    let type_rows: i64 = db
        .query_row("SELECT COUNT(*) FROM entry_variant_type", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(type_rows, 0, "a complex-form link has no variant types");
    let referenced: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM statement_reference WHERE role = 'variant_component' AND referrer_guid = ?1",
            [ENTRY_ROOT_TWO],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(referenced, 1);
}

const REF_EMPTY: &str = "00000000-0000-0000-0000-00000000ee01";

const REF_TYPES_ONLY: &str = "00000000-0000-0000-0000-00000000ee02";

const REF_NORMAL: &str = "00000000-0000-0000-0000-00000000ee03";

const REF_COMPLEX_ON_SENSED: &str = "00000000-0000-0000-0000-00000000ee04";

fn entry_ref_source() -> Snapshot {
    let mut source = snapshot();
    source.morphology.lex_entry_infl_types = vec![infl_type(Vec::new(), None)];
    entry_mut(&mut source, ENTRY_ROOT_TWO).entry_refs = vec![
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_EMPTY.into(),
            component_lexemes: Vec::new(),
            variant_entry_types: Vec::new(),
        },
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_TYPES_ONLY.into(),
            component_lexemes: Vec::new(),
            variant_entry_types: vec![INFL_TYPE.into(), PLAIN_VARIANT_TYPE.into()],
        },
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_NORMAL.into(),
            component_lexemes: vec![ENTRY_ROOT.into()],
            variant_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
        },
    ];
    let sensed = entry_mut(&mut source, ENTRY_ROOT);
    assert!(
        !sensed.senses.is_empty(),
        "the complex-form owner has senses"
    );
    sensed.entry_refs = vec![EntryRef::ComplexForm {
        ref_type: RefType::ComplexForm,
        guid: REF_COMPLEX_ON_SENSED.into(),
        component_lexemes: vec![ENTRY_ROOT_TWO.into(), UNRESOLVED_COMPONENT.into()],
        complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
    }];
    source
}

#[test]
fn every_entry_ref_has_one_row_in_full_and_light_facts() {
    let source = entry_ref_source();
    let bytes = serde_json::to_vec(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    // ref, owner, ordinal, kind, components, variant types, complex types, published as variant
    let mut expected = vec![
        format!("{REF_EMPTY} {ENTRY_ROOT_TWO} 0 variant 0 0 0 1"),
        format!("{REF_TYPES_ONLY} {ENTRY_ROOT_TWO} 1 variant 0 2 0 1"),
        format!("{REF_NORMAL} {ENTRY_ROOT_TWO} 2 variant 1 1 0 1"),
        format!("{REF_COMPLEX_ON_SENSED} {ENTRY_ROOT} 0 complex_form 2 0 1 0"),
    ];
    expected.sort();
    for light in [false, true] {
        let path = temp.path().join(format!("entry-ref-{light}.sqlite"));
        build_as(&path, &bytes, light).unwrap();
        let db = Connection::open(path).unwrap();
        let mut rows: Vec<String> = db
            .prepare("SELECT ref_guid || ' ' || entry_guid || ' ' || ordinal || ' ' || ref_kind || ' ' || component_count || ' ' || variant_type_count || ' ' || complex_type_count || ' ' || published_as_variant FROM entry_ref")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        assert_eq!(rows, expected, "light={light}");
    }
}

#[test]
fn complex_form_refs_on_a_sense_less_entry_have_rows_published_as_variant() {
    let mut source = snapshot();
    {
        let entry = entry_mut(&mut source, ENTRY_ROOT_TWO);
        entry.senses.clear();
        entry.entry_refs = vec![
            EntryRef::ComplexForm {
                ref_type: RefType::ComplexForm,
                guid: REF_NORMAL.into(),
                component_lexemes: vec![ENTRY_ROOT.into()],
                complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
            },
            EntryRef::ComplexForm {
                ref_type: RefType::ComplexForm,
                guid: REF_EMPTY.into(),
                component_lexemes: Vec::new(),
                complex_entry_types: vec![PLAIN_VARIANT_TYPE.into()],
            },
        ];
    }
    let bytes = serde_json::to_vec(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    for light in [false, true] {
        let path = temp.path().join(format!("complex-{light}.sqlite"));
        build_as(&path, &bytes, light).unwrap();
        let db = Connection::open(path).unwrap();
        let mut rows: Vec<String> = db
            .prepare("SELECT ref_guid || ' ' || ref_kind || ' ' || component_count || ' ' || variant_type_count || ' ' || complex_type_count || ' ' || published_as_variant FROM entry_ref")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        let mut expected = vec![
            format!("{REF_NORMAL} complex_form 1 0 1 1"),
            format!("{REF_EMPTY} complex_form 0 0 1 1"),
        ];
        expected.sort();
        assert_eq!(rows, expected, "light={light}");
    }
}

#[test]
fn ref_kind_is_the_ref_type_even_when_a_ref_has_no_types() {
    let mut source = snapshot();
    entry_mut(&mut source, ENTRY_ROOT_TWO).entry_refs = vec![
        EntryRef::Variant {
            ref_type: RefType::ComplexForm,
            guid: REF_EMPTY.into(),
            component_lexemes: vec![ENTRY_ROOT.into()],
            variant_entry_types: Vec::new(),
        },
        EntryRef::Variant {
            ref_type: RefType::Variant,
            guid: REF_NORMAL.into(),
            component_lexemes: vec![ENTRY_ROOT.into()],
            variant_entry_types: Vec::new(),
        },
    ];
    let bytes = serde_json::to_vec(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    for light in [false, true] {
        let path = temp.path().join(format!("ref-type-{light}.sqlite"));
        build_as(&path, &bytes, light).unwrap();
        let db = Connection::open(path).unwrap();
        let mut rows: Vec<(String, String)> = db
            .prepare("SELECT ref_guid, ref_kind FROM entry_ref")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        rows.sort();
        assert_eq!(
            rows,
            vec![
                (REF_EMPTY.to_string(), "complex_form".to_string()),
                (REF_NORMAL.to_string(), "variant".to_string()),
            ],
            "light={light}"
        );
    }
}
