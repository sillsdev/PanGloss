use rusqlite::Connection;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod common;
use common::base::*;
use common::environment::*;
use common::light::*;
use common::reference::*;
use common::t2::*;

/// Subject kind and GUID, then final stage, loaded, dispositions and primary reason.
type ObjectStates = BTreeMap<(String, String), (String, Option<i64>, String, String)>;
/// One `load_fact` row: subject kind, GUID, stage, ordinal, key, context, disposition, loaded, reason.
type LoadRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    Option<i64>,
    String,
);

/// Mirrors the documented rule: compact over compile over snapshot over import, per subject.
fn expected_object_state(db: &Connection) -> ObjectStates {
    fn rank(stage: &str) -> i64 {
        match stage {
            "import" => 0,
            "snapshot" => 1,
            "compile" => 2,
            "compact" => 3,
            other => panic!("unknown stage {other}"),
        }
    }
    let mut statement = db
        .prepare(
            "SELECT subject_kind, subject_guid, pipeline_stage, decision_ordinal, subject_key, \
             context_key, disposition, loaded, reason_code FROM load_fact \
             WHERE subject_guid IS NOT NULL",
        )
        .unwrap();
    let rows: Vec<LoadRow> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut groups: BTreeMap<(String, String), Vec<_>> = BTreeMap::new();
    for entry in rows {
        groups
            .entry((entry.0.clone(), entry.1.clone()))
            .or_default()
            .push(entry);
    }
    groups
        .into_iter()
        .map(|(subject, entries)| {
            let final_rank = entries.iter().map(|e| rank(&e.2)).max().unwrap();
            let at_final: Vec<_> = entries
                .iter()
                .filter(|e| rank(&e.2) == final_rank)
                .collect();
            let stage = at_final[0].2.clone();
            let loaded = {
                let first = at_final[0].7;
                if first.is_some() && at_final.iter().all(|e| e.7 == first) {
                    first
                } else {
                    None
                }
            };
            let dispositions: BTreeSet<&str> = at_final.iter().map(|e| e.6.as_str()).collect();
            let dispositions = dispositions.into_iter().collect::<Vec<_>>().join(",");
            let primary = at_final
                .iter()
                .min_by(|a, b| (a.3, &a.4, &a.5).cmp(&(b.3, &b.4, &b.5)))
                .unwrap()
                .8
                .clone();
            (subject, (stage, loaded, dispositions, primary))
        })
        .collect()
}

fn stored_object_state(db: &Connection) -> ObjectStates {
    let mut statement = db
        .prepare(
            "SELECT subject_kind, subject_guid, final_stage, loaded, dispositions, primary_reason \
             FROM object_state",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                (row.get(0)?, row.get(1)?),
                (row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?),
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn object_state_prefers_compact_then_compile_then_import() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("object-state.sqlite");
    build(
        &output,
        compacted_snapshot().to_json().as_bytes(),
        context(),
    )
    .unwrap();
    let db = Connection::open(output).unwrap();
    let stored = stored_object_state(&db);
    assert_eq!(stored, expected_object_state(&db));
    let stages: BTreeSet<&str> = stored.values().map(|value| value.0.as_str()).collect();
    assert!(stages.contains("compact"), "fixture compacts an object");
    assert!(stages.contains("compile"), "fixture compiles an object");
    let compacted = stored
        .iter()
        .find(|((_, guid), _)| guid == PROHIBITION_COMPACTED_TARGET)
        .map(|(_, value)| value.clone())
        .expect("compacted target has an object_state row");
    assert_eq!(compacted.0, "compact");
    assert_eq!(compacted.2, "compacted");
}

/// Subjects whose only `load_fact` rows are import rows, with their object_state values.
fn import_only_subjects(db: &Connection) -> Vec<(String, String, Option<i64>, String)> {
    db.prepare(
        "SELECT o.subject_kind, o.subject_guid, o.loaded, o.final_stage FROM object_state o \
         WHERE NOT EXISTS (SELECT 1 FROM load_fact f WHERE f.subject_kind = o.subject_kind \
         AND f.subject_guid = o.subject_guid AND f.pipeline_stage <> 'import')",
    )
    .unwrap()
    .query_map([], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn object_state_import_only_subjects_take_their_import_state() {
    let fwdata =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata");
    let (imported, _) = pg_fwdata::import_file(&fwdata).unwrap();
    let fixtures = [
        snapshot(),
        compacted_snapshot(),
        closure_snapshot(),
        t2_snapshot(),
        reference_snapshot(),
        environment_snapshot(),
        imported,
    ];
    let mut checked = 0;
    for (index, fixture) in fixtures.iter().enumerate() {
        let temp = tempfile::tempdir().unwrap();
        let output = temp.path().join("import-only.sqlite");
        build(&output, fixture.to_json().as_bytes(), context()).unwrap();
        let db = Connection::open(output).unwrap();
        for (kind, guid, loaded, final_stage) in import_only_subjects(&db) {
            assert_eq!(final_stage, "import", "fixture {index}: {kind} {guid}");
            let own: Option<i64> = db
                .query_row(
                    "SELECT loaded FROM load_fact WHERE subject_kind = ?1 AND subject_guid = ?2 \
                     ORDER BY decision_ordinal LIMIT 1",
                    [&kind, &guid],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                loaded, own,
                "fixture {index}: {kind} {guid} takes its import loaded value"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "some fixture has an import-only subject");
}

#[test]
fn object_state_loaded_is_null_when_rows_disagree() {
    let temp = tempfile::tempdir().unwrap();
    let output = temp.path().join("object-state.sqlite");
    build(&output, snapshot().to_json().as_bytes(), context()).unwrap();
    let db = Connection::open(output).unwrap();
    assert_eq!(stored_object_state(&db), expected_object_state(&db));
    let disagreeing: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM object_state o WHERE (SELECT COUNT(DISTINCT IFNULL(f.loaded, -1)) \
             FROM load_fact f WHERE f.subject_kind = o.subject_kind AND f.subject_guid = o.subject_guid \
             AND f.pipeline_stage = o.final_stage) > 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        disagreeing > 0,
        "fixture has a subject whose final-stage rows disagree"
    );
    let not_null_when_disagreeing: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM object_state o WHERE o.loaded IS NOT NULL AND (SELECT COUNT(DISTINCT IFNULL(f.loaded, -1)) \
             FROM load_fact f WHERE f.subject_kind = o.subject_kind AND f.subject_guid = o.subject_guid \
             AND f.pipeline_stage = o.final_stage) > 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(not_null_when_disagreeing, 0);
}
