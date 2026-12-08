use pg_snapshot::lexicon::{Allomorph, Msa, RuleMapping};
use pg_snapshot::morphology::MorphType;
use pg_snapshot::phonology::{
    Environment, NaturalClass, PhonContext, PhonologicalRule, RewriteRhs, RewriteRule,
    RuleDirection,
};
use rusqlite::Connection;
use std::collections::BTreeSet;

mod common;
use common::base::*;
use common::entries::*;
use common::environment::*;
use common::gate::*;
use common::reference::*;
use common::rules::*;

const NC_PROCESS_ONLY: &str = "00000000-0000-0000-0000-0000000001a1";

const NC_RULE_ONLY: &str = "00000000-0000-0000-0000-0000000001a2";

const NC_UNUSED: &str = "00000000-0000-0000-0000-0000000001a3";

const ENV_INFIX: &str = "00000000-0000-0000-0000-0000000001a4";

/// (referrer_kind, referrer_guid, role, parser_effect) for one statement_reference target.
type StatementRow = (String, String, String, String);

fn row(referrer_kind: &str, referrer: &str, role: &str, effect: &str) -> StatementRow {
    (
        referrer_kind.into(),
        referrer.into(),
        role.into(),
        effect.into(),
    )
}

fn statement_rows(db: &Connection, target_kind: &str, target: &str) -> Vec<StatementRow> {
    db.prepare(
        "SELECT referrer_kind, referrer_guid, role, parser_effect FROM statement_reference \
         WHERE target_kind = ?1 AND target_guid = ?2 ORDER BY referrer_kind, referrer_guid, role, ordinal",
    )
    .unwrap()
    .query_map([target_kind, target], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn natural_class_used_only_by_an_affix_process_is_referenced() {
    let mut source = process_snapshot(
        PROCESS_NC_ALLO,
        vec![
            PhonContext::NaturalClass {
                natural_class: NC_PROCESS_ONLY.into(),
                plus_variables: Vec::new(),
                minus_variables: Vec::new(),
            },
            PhonContext::Variable,
        ],
        vec![RuleMapping::CopyFromInput { part: 2 }],
    );
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_PROCESS_ONLY.into(),
        name: "Process class".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&source, "reference-process.sqlite");
    assert_eq!(
        statement_rows(&db, "naturalClass", NC_PROCESS_ONLY),
        vec![row(
            "affixProcess",
            PROCESS_NC_ALLO,
            "process_input",
            "applied"
        )]
    );
}

#[test]
fn natural_class_used_only_in_a_rule_context_is_referenced() {
    let mut source = snapshot();
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_RULE_ONLY.into(),
        name: "Rule class".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    source.phonology.rules = vec![PhonologicalRule::Rewrite(RewriteRule {
        guid: RULE_REWRITE.into(),
        name: "Rule".into(),
        direction: RuleDirection::LeftToRight,
        structural_description: vec![PhonContext::Segment {
            phoneme: PHONEME_K.into(),
        }],
        feature_constraint_variables: Vec::new(),
        right_hand_sides: vec![RewriteRhs {
            structural_change: vec![PhonContext::Segment {
                phoneme: PHONEME_M.into(),
            }],
            left_context: Some(PhonContext::NaturalClass {
                natural_class: NC_RULE_ONLY.into(),
                plus_variables: Vec::new(),
                minus_variables: Vec::new(),
            }),
            ..RewriteRhs::default()
        }],
    })];
    let db = publish_gates(&source, "reference-rule.sqlite");
    assert_eq!(
        statement_rows(&db, "naturalClass", NC_RULE_ONLY),
        vec![row(
            "phonologicalRule",
            RULE_REWRITE,
            "rewrite_left_context",
            "applied"
        )]
    );
}

#[test]
fn environment_used_only_as_an_infix_position_is_referenced() {
    let mut source = environment_snapshot();
    source.phonology.environments.push(Environment {
        guid: ENV_INFIX.into(),
        name: "Infix position".into(),
        representation: "/[C]_".into(),
    });
    source.lexicon.entries.push(entry(
        ENTRY_INFIX,
        SENSE_INFIX,
        Allomorph {
            positions: vec![ENV_INFIX.into()],
            ..allomorph(ALLO_INFIX, MorphType::Infix, "ku")
        },
        Msa::Inflectional {
            guid: MSA_INFIX.into(),
            part_of_speech: Some(POS.into()),
            slots: Vec::new(),
            features: None,
            exception_features: Vec::new(),
        },
        "infix",
    ));
    let db = publish_gates(&source, "reference-infix.sqlite");
    assert_eq!(
        statement_rows(&db, "environment", ENV_INFIX),
        vec![row("allomorph", ALLO_INFIX, "position_env", "applied")]
    );
}

#[test]
fn ignored_gate_reference_is_ignored() {
    let mut source = gate_snapshot();
    allomorph_mut(&mut source, ALLO_SUFFIX).ms_env_part_of_speech = Some(POS.into());
    let db = publish_gates(&source, "reference-ignored-gate.sqlite");
    let gate_rows: Vec<StatementRow> = statement_rows(&db, "category", POS)
        .into_iter()
        .filter(|statement| statement.0 == "allomorph")
        .collect();
    assert_eq!(
        gate_rows,
        vec![row(
            "allomorph",
            ALLO_SUFFIX,
            "required_category",
            "ignored"
        )]
    );
}

#[test]
fn unused_class_has_no_statement_reference() {
    let mut source = snapshot();
    source.phonology.natural_classes = vec![NaturalClass::Segments {
        guid: NC_UNUSED.into(),
        name: "Unused".into(),
        display_name: None,
        phonemes: vec![PHONEME_K.into()],
    }];
    let db = publish_gates(&source, "reference-unused.sqlite");
    assert!(statement_rows(&db, "naturalClass", NC_UNUSED).is_empty());
}

/// Reference columns the compiler cannot populate, as (table, column, reason); values are still checked.
const NOT_POPULATED_BY_COMPILER: &[(&str, &str, &str)] = &[
    (
        "environment_side_member",
        "boundary_guid",
        "environment text is segmented by phonemes only, so a boundary marker is never a literal member",
    ),
    (
        "compiled_form_segment",
        "boundary_guid",
        "boundary character definitions carry no source GUID (chardef.rs), so compiled boundaries have none",
    ),
];

/// Whether a (table, column) pair is exempted by `EXEMPT_GUID_COLUMNS`.
fn exempt_guid_column(table: &str, column: &str) -> bool {
    EXEMPT_GUID_COLUMNS
        .iter()
        .any(|(exempt_table, exempt_column, _)| *exempt_table == table && *exempt_column == column)
}

#[test]
fn every_reference_table_row_has_a_statement_reference() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("references.sqlite");
    build(
        &output,
        reference_snapshot().to_json().as_bytes(),
        context(),
    )
    .unwrap();
    let db = Connection::open(output).unwrap();
    let tables = text_column(
        &db,
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
    );
    let mut guid_columns = BTreeSet::new();
    for table in &tables {
        let mut statement = db
            .prepare(&format!(
                "SELECT name, pk FROM pragma_table_info('{table}')"
            ))
            .unwrap();
        let columns: Vec<(String, i64)> = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let primary_keys = columns.iter().filter(|(_, pk)| *pk > 0).count();
        for (column, pk) in columns {
            let own_identity = pk > 0 && primary_keys == 1;
            if (column.ends_with("_guid") || column == "guid") && !own_identity {
                guid_columns.insert((table.clone(), column));
            }
        }
    }
    for (table, column, _) in NOT_POPULATED_BY_COMPILER {
        assert!(
            guid_columns.contains(&(table.to_string(), column.to_string())),
            "unreachable entry {table}.{column} matches no GUID column"
        );
    }
    for (table, column, _) in EXEMPT_GUID_COLUMNS {
        assert!(
            tables.iter().any(|name| name == table),
            "exemption names no table {table}"
        );
        assert!(
            guid_columns.contains(&(table.to_string(), column.to_string())),
            "exemption {table}.{column} matches no GUID column"
        );
    }
    for (table, column) in &guid_columns {
        if exempt_guid_column(table, column) {
            continue;
        }
        let populated: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM \"{table}\" WHERE \"{column}\" IS NOT NULL"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let unreachable = NOT_POPULATED_BY_COMPILER
            .iter()
            .any(|(t, c, _)| *t == table && *c == column);
        assert!(
            populated > 0 || unreachable,
            "the fixture never populates {table}.{column}"
        );
        let values = text_column(
            &db,
            &format!(
                "SELECT DISTINCT \"{column}\" FROM \"{table}\" WHERE \"{column}\" IS NOT NULL"
            ),
        );
        for value in values {
            let found: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM statement_reference WHERE target_guid = ?1",
                    [&value],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(
                found > 0,
                "{table}.{column} = {value} is not published in statement_reference"
            );
        }
    }
}

#[test]
fn referrer_effects_follow_each_owners_compile_state() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("effects.sqlite");
    build(
        &output,
        reference_snapshot().to_json().as_bytes(),
        context(),
    )
    .unwrap();
    let db = Connection::open(output).unwrap();
    assert!(statement_rows(&db, "slot", SLOT).contains(&row("msa", MSA_SUFFIX, "slot", "applied")));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "msa",
        MSA_UNSLOTTED,
        "pos",
        "applied"
    )));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "msa",
        MSA_INFIX,
        "pos",
        "owner_not_loaded"
    )));
    assert!(statement_rows(&db, "naturalClass", NC_C).contains(&row(
        "environment",
        ENV_REPEAT,
        "env_token",
        "applied"
    )));
    assert!(
        statement_rows(&db, "slot", SLOT).contains(&row("inflType", INFL_TYPE, "slot", "applied"))
    );
    assert!(statement_rows(&db, "slot", SLOT).contains(&row(
        "template",
        TEMPLATE,
        "suffix_slot",
        "applied"
    )));
    assert!(statement_rows(&db, "slot", SLOT_PREFIX).contains(&row(
        "template",
        TEMPLATE_DISABLED,
        "suffix_slot",
        "owner_not_loaded"
    )));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "compoundRule",
        COMPOUND_ENDO,
        "left_category",
        "applied"
    )));
    assert!(statement_rows(&db, "category", POS).contains(&row(
        "compoundRule",
        COMPOUND_EXO,
        "outcome_category",
        "owner_not_loaded"
    )));
    assert!(statement_rows(&db, "msa", MSA_ROOT).contains(&row(
        "adhocProhibition",
        PROHIBITION_MORPHEME,
        "primary",
        "applied"
    )));
    assert!(statement_rows(&db, "msa", MSA_ROOT).contains(&row(
        "adhocProhibition",
        PROHIBITION_DISABLED,
        "primary",
        "owner_not_loaded"
    )));
    assert!(
        statement_rows(&db, "inflectionClass", INFL_CLASS_CHILD).contains(&row(
            "allomorph",
            ALLO_ROOT,
            "via_ancestor",
            "ignored"
        ))
    );
    assert!(
        statement_rows(&db, "mprFeature", REFERENCE_DANGLING_FEATURE).contains(&row(
            "phonologicalRule",
            RULE_REWRITE,
            "rule_feature_required",
            "unresolved"
        ))
    );
}

fn closure_rows(db: &Connection, table: &str, guids: &[&str]) -> BTreeSet<(String, String, i64)> {
    let mut statement = db
        .prepare(&format!(
            "SELECT {table}_guid, ancestor_guid, depth FROM {table}_ancestor"
        ))
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .filter(|(subject, _, _): &(String, String, i64)| guids.contains(&subject.as_str()))
        .collect()
}

fn closure_row(subject: &str, ancestor: &str, depth: i64) -> (String, String, i64) {
    (subject.into(), ancestor.into(), depth)
}

#[test]
fn category_closure_includes_self_and_ancestors() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("closure.sqlite");
    build(&output, closure_snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    let actual = closure_rows(&db, "category", &[POS, CATEGORY_CHILD, CATEGORY_GRANDCHILD]);
    let expected = BTreeSet::from([
        closure_row(POS, POS, 0),
        closure_row(CATEGORY_CHILD, CATEGORY_CHILD, 0),
        closure_row(CATEGORY_CHILD, POS, 1),
        closure_row(CATEGORY_GRANDCHILD, CATEGORY_GRANDCHILD, 0),
        closure_row(CATEGORY_GRANDCHILD, CATEGORY_CHILD, 1),
        closure_row(CATEGORY_GRANDCHILD, POS, 2),
    ]);
    assert_eq!(actual, expected);
}

#[test]
fn inflection_class_closure_matches_compiler_descendants() {
    // The compiler expands a class to itself and its recursive subclasses; the closure is that relation.
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("closure.sqlite");
    build(&output, closure_snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    let actual = closure_rows(
        &db,
        "inflection_class",
        &[CLASS_ROOT, CLASS_MID, CLASS_LEAF],
    );
    let expected = BTreeSet::from([
        closure_row(CLASS_ROOT, CLASS_ROOT, 0),
        closure_row(CLASS_MID, CLASS_MID, 0),
        closure_row(CLASS_MID, CLASS_ROOT, 1),
        closure_row(CLASS_LEAF, CLASS_LEAF, 0),
        closure_row(CLASS_LEAF, CLASS_MID, 1),
        closure_row(CLASS_LEAF, CLASS_ROOT, 2),
    ]);
    assert_eq!(actual, expected);
}

/// The published descendants of `ancestor` in a closure table, read from the ancestor's side.
fn published_descendants(db: &Connection, table: &str, ancestor: &str) -> BTreeSet<String> {
    let mut statement = db
        .prepare(&format!(
            "SELECT {table}_guid FROM {table}_ancestor WHERE ancestor_guid = ?1"
        ))
        .unwrap();
    statement
        .query_map([ancestor], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn closure_tables_agree_with_compiler_descendants() {
    let source = closure_snapshot();
    let compiled = pg_grammar::compile::descendant_closures(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("closure.sqlite");
    build(&output, source.to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    assert!(compiled.categories.len() >= 3 && compiled.inflection_classes.len() == 3);
    for (table, expansion) in [
        ("category", &compiled.categories),
        ("inflection_class", &compiled.inflection_classes),
    ] {
        for (ancestor, descendants) in expansion {
            let expected: BTreeSet<String> = descendants.iter().cloned().collect();
            assert_eq!(
                published_descendants(&db, table, ancestor),
                expected,
                "{table} {ancestor}: published closure differs from the compiler"
            );
        }
        let rows: i64 = db
            .query_row(
                &format!("SELECT COUNT(*) FROM {table}_ancestor"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let expected_rows: usize = expansion.values().map(Vec::len).sum();
        assert_eq!(
            rows as usize, expected_rows,
            "{table} closure has extra rows"
        );
    }
}
