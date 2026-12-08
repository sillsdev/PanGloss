use pg_snapshot::lexicon::RuleMapping;
use pg_snapshot::phonology::{NaturalClass, PhonContext};

mod common;
use common::base::*;
use common::environment::*;
use common::gate::*;
use common::rules::*;

type ProcessInputPatternRow = (
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
);

type ProcessOutputRow = (i64, String, Option<i64>, Option<String>, Option<String>);

#[test]
fn affix_process_parts_and_outputs_are_published() {
    let source = process_snapshot(
        PROCESS_ALLO,
        vec![PhonContext::Variable],
        vec![
            RuleMapping::CopyFromInput { part: 1 },
            RuleMapping::InsertSegments { text: "u".into() },
        ],
    );
    let db = publish_gates(&source, "process-parts.sqlite");
    let inputs: Vec<(i64, i64, Option<i64>)> = db
        .prepare("SELECT part, is_variable, pattern_root_id FROM affix_process_input WHERE allomorph_guid = ?1 ORDER BY part")
        .unwrap()
        .query_map([PROCESS_ALLO], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(inputs, vec![(1, 1, None)]);
    let outputs: Vec<ProcessOutputRow> = db
        .prepare("SELECT ordinal, kind, part, natural_class_guid, text FROM affix_process_output WHERE allomorph_guid = ?1 ORDER BY ordinal")
        .unwrap()
        .query_map([PROCESS_ALLO], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        outputs,
        vec![
            (0, "copy".into(), Some(1), None, None),
            (1, "insert_segments".into(), None, None, Some("u".into())),
        ]
    );
}

#[test]
fn natural_class_in_a_process_input_has_a_pattern_root() {
    let mut source = process_snapshot(
        PROCESS_NC_ALLO,
        vec![
            PhonContext::NaturalClass {
                natural_class: NC_C.into(),
                plus_variables: Vec::new(),
                minus_variables: Vec::new(),
            },
            PhonContext::Variable,
        ],
        vec![
            RuleMapping::InsertNaturalClass {
                natural_class: NC_C.into(),
            },
            RuleMapping::CopyFromInput { part: 2 },
        ],
    );
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_C.into(),
        name: "C".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&source, "process-pattern-root.sqlite");
    let inputs: Vec<ProcessInputPatternRow> = db
        .prepare(
            "SELECT i.part, i.is_variable, r.owner_kind, r.role, r.ordinal, n.kind, n.natural_class_guid \
             FROM affix_process_input i \
             LEFT JOIN pattern_root r ON r.root_id = i.pattern_root_id \
             LEFT JOIN pattern_node n ON n.root_id = r.root_id AND n.parent_node_id IS NULL \
             WHERE i.allomorph_guid = ?1 ORDER BY i.part",
        )
        .unwrap()
        .query_map([PROCESS_NC_ALLO], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let root = |kind: &str| Some(kind.to_string());
    assert_eq!(
        inputs,
        vec![
            (
                1,
                0,
                root("affixProcess"),
                root("process_input"),
                Some(0),
                root("naturalClass"),
                Some(NC_C.into()),
            ),
            (2, 1, None, None, None, None, None),
        ]
    );
    let output_kind: String = db
        .query_row(
            "SELECT kind FROM affix_process_output WHERE allomorph_guid = ?1 AND ordinal = 0",
            [PROCESS_NC_ALLO],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(output_kind, "insert_class");
}
