//! The `phonetic_pairs` section: `phonetic_pair` and `phonetic_skipped_rule` rows against the derivation `suggest` uses.

use pg_rules::phonetic_pairs::{derive_phonetic_pairs, PairSource};
use rusqlite::Connection;

mod common;
use common::base::*;
use common::environment::*;

fn publish(source: &pg_snapshot::Snapshot, name: &str) -> Connection {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join(name);
    build(&output, source.to_json().as_bytes(), context()).unwrap();
    Connection::open(output).unwrap()
}

fn section_status(db: &Connection) -> String {
    db.query_row(
        "SELECT status FROM artifact_section WHERE section='phonetic_pairs'",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

#[test]
fn pair_rows_match_the_derivation_the_service_uses() {
    let source = environment_snapshot();
    let db = publish(&source, "phonetic-pairs.sqlite");
    assert_eq!(section_status(&db), "complete");

    let (grammar, _) = pg_grammar::compile::test_support::compile_grammar(&source).unwrap();
    let derived = derive_phonetic_pairs(&grammar);
    assert!(!derived.pairs.is_empty(), "the fixture must give pairs");
    assert_eq!(count(&db, "phonetic_pair"), derived.pairs.len() as i64);
    assert_eq!(
        count(&db, "phonetic_skipped_rule"),
        derived.skipped.len() as i64
    );

    let mut statement = db
        .prepare("SELECT ordinal, source, from_code, to_code, bidirectional, rule_name FROM phonetic_pair ORDER BY ordinal")
        .unwrap();
    let rows: Vec<(i64, String, String, String, i64, Option<String>)> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for (row, pair) in rows.iter().zip(&derived.pairs) {
        assert_eq!(
            row.0 as usize,
            rows.iter().position(|r| r.0 == row.0).unwrap()
        );
        assert_eq!(row.1, pair.source.as_str());
        assert_eq!(
            (row.2.as_str(), row.3.as_str()),
            (pair.from.as_str(), pair.to.as_str())
        );
        assert_eq!(row.4 != 0, pair.bidirectional);
        assert_eq!(row.5, pair.rule);
    }
    // The fixture is featured, so its rewrite rule gives no pair (`featureChange`); its multigraph `ts` gives two.
    let multigraph: Vec<(&str, &str)> = rows
        .iter()
        .filter(|r| r.1 == PairSource::Multigraph.as_str() && r.5.is_none())
        .map(|r| (r.2.as_str(), r.3.as_str()))
        .collect();
    assert_eq!(multigraph, [("ts", "s"), ("ts", "t")]);
    let skipped: (String, Option<i64>, String) = db
        .query_row(
            "SELECT rule_name, subrule_ordinal, reason_code FROM phonetic_skipped_rule",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        skipped,
        ("k to m before V".into(), Some(0), "featureChange".into())
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM phonetic_pair WHERE (source='multigraph') <> (rule_name IS NULL)",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn a_multigraph_pair_with_a_rule_name_is_refused_by_the_table() {
    let db = publish(&snapshot(), "phonetic-check.sqlite");
    let multigraph_with_rule = db.execute(
        "INSERT INTO phonetic_pair(ordinal, source, from_code, to_code, bidirectional, rule_name, table_ordinal) VALUES (99, 'multigraph', 'ts', 't', 1, 'r', 0)",
        [],
    );
    assert!(multigraph_with_rule.is_err());
    let rule_without_name = db.execute(
        "INSERT INTO phonetic_pair(ordinal, source, from_code, to_code, bidirectional, rule_name, table_ordinal) VALUES (99, 'rule', 'k', 'm', 1, NULL, 0)",
        [],
    );
    assert!(rule_without_name.is_err());
}

#[test]
fn a_grammar_with_no_pairs_is_complete_with_no_rows() {
    let db = publish(&snapshot(), "phonetic-none.sqlite");
    assert_eq!(section_status(&db), "complete");
    assert_eq!(count(&db, "phonetic_pair"), 0);
    assert_eq!(count(&db, "phonetic_skipped_rule"), 0);
}

#[test]
fn a_refused_compile_leaves_the_section_unavailable_with_no_rows() {
    let mut source = snapshot();
    source.conversion_provenance = Default::default();
    let db = publish(&source, "phonetic-refused.sqlite");
    assert_eq!(section_status(&db), "unavailable");
    assert_eq!(
        db.query_row(
            "SELECT reason_code FROM artifact_section WHERE section='phonetic_pairs'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "compile_refused"
    );
    assert_eq!(count(&db, "phonetic_pair"), 0);
    assert_eq!(count(&db, "phonetic_skipped_rule"), 0);
}
