use pg_grammar::compile::test_support::compile_output;
use pg_snapshot::Snapshot;
use rusqlite::Connection;
use std::path::Path;

mod common;
use common::base::*;
use common::environment::*;
use common::gate::*;

fn uppercase_guids(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if pg_snapshot::canonical_guid(text).is_some() {
                *text = text.to_ascii_uppercase();
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(uppercase_guids),
        serde_json::Value::Object(map) => map.values_mut().for_each(uppercase_guids),
        _ => {}
    }
}

fn table_rows(db: &Connection, table: &str) -> Vec<String> {
    let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
    let columns = statement.column_count();
    let mut rows: Vec<String> = statement
        .query_map([], |row| {
            let values: Vec<rusqlite::types::Value> =
                (0..columns).map(|index| row.get(index).unwrap()).collect();
            Ok(format!("{values:?}"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort();
    rows
}

#[test]
fn uppercase_guids_keep_features_and_joins() {
    let temp = tempfile::tempdir().unwrap();
    let lower_json = environment_snapshot().to_json();
    let mut value: serde_json::Value = serde_json::from_str(&lower_json).unwrap();
    uppercase_guids(&mut value);
    let upper_json = value.to_string();
    assert_ne!(upper_json, lower_json);

    let lower_path = temp.path().join("lower.sqlite");
    let upper_path = temp.path().join("upper.sqlite");
    build(&lower_path, lower_json.as_bytes(), context()).unwrap();
    let result = build(&upper_path, upper_json.as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "completed");
    let db = Connection::open(&upper_path).unwrap();

    for guid in [NC_VOICED, PHONEME_K] {
        let features: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM feature_structure WHERE owner_guid=?1",
                [guid],
                |row| row.get(0),
            )
            .unwrap();
        assert!(features > 0, "no feature structure for {guid}");
    }
    let parse_status: String = db
        .query_row(
            "SELECT parse_status FROM environment WHERE guid=?1",
            [ENV_VALID],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(parse_status, "valid");

    let mut statement = db
        .prepare(
            "SELECT m.name, p.name FROM sqlite_master AS m, pragma_table_info(m.name) AS p \
             WHERE m.type='table' AND p.name LIKE '%guid'",
        )
        .unwrap();
    let guid_columns: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(!guid_columns.is_empty());
    for (table, column) in &guid_columns {
        let upper: i64 = db
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM \"{table}\" WHERE \"{column}\" <> lower(\"{column}\")"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(upper, 0, "{table}.{column} holds uppercase GUIDs");
    }

    let lower_db = Connection::open(&lower_path).unwrap();
    let mut tables = statement_tables(&lower_db);
    tables.retain(|table| table != "artifact_meta");
    for table in tables {
        assert_eq!(
            table_rows(&db, &table),
            table_rows(&lower_db, &table),
            "{table} differs between uppercase and lowercase input"
        );
    }
}

fn statement_tables(db: &Connection) -> Vec<String> {
    let mut statement = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Morph-type GUIDs that pg-fwdata matches case-sensitively, so they stay lowercase in both variants.
fn importer_matches_lowercase_only(window: &str) -> bool {
    window.starts_with("d7f713")
        || matches!(
            window,
            "c2d140e5-7ca9-41f4-a69a-22fc7049dd2c"
                | "56db04bf-3d58-44cc-b292-4c8aa68538f4"
                | "a23b6faa-1052-4f4d-984b-4b338bdaf95f"
                | "0cc8c35a-cee9-434d-be58-5d29130fba5b"
                | "af6537b0-7175-4387-ba6a-36547d37fb13"
                | "18d9b1c3-b5b6-4c07-b92c-2fe1d2281bd4"
                | "3433683d-08a9-4bae-ae53-2a7798f64068"
        )
}

fn recase_guid_text(text: &str, upper: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        match rest.get(..36) {
            Some(window) if pg_snapshot::canonical_guid(window).is_some() => {
                let cased = if upper && !importer_matches_lowercase_only(window) {
                    window.to_ascii_uppercase()
                } else {
                    window.to_ascii_lowercase()
                };
                out.push_str(&cased);
                rest = &rest[36..];
            }
            _ => {
                out.push(character);
                rest = &rest[character.len_utf8()..];
            }
        }
    }
    out
}

fn has_uppercase_guid(text: &str) -> bool {
    text.char_indices().any(|(index, _)| {
        text.get(index..)
            .and_then(|rest| rest.get(..36))
            .is_some_and(|window| {
                pg_snapshot::canonical_guid(window).is_some()
                    && window.bytes().any(|byte| byte.is_ascii_uppercase())
            })
    })
}

fn table_rows_except(db: &Connection, table: &str, excluded: &[&str]) -> Vec<String> {
    let mut names = db
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .unwrap();
    let columns: Vec<String> = names
        .query_map([table], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .filter(|name: &String| !excluded.contains(&name.as_str()))
        .collect();
    let select = columns
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut statement = db
        .prepare(&format!("SELECT {select} FROM \"{table}\""))
        .unwrap();
    let mut rows: Vec<String> = statement
        .query_map([], |row| {
            let values: Vec<rusqlite::types::Value> = (0..columns.len())
                .map(|index| row.get(index).unwrap())
                .collect();
            Ok(format!("{values:?}"))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows.sort();
    rows
}

#[test]
fn uppercase_guid_snapshot_compiles_like_the_parser() {
    let temp = tempfile::tempdir().unwrap();
    let mut value: serde_json::Value =
        serde_json::from_str(&environment_snapshot().to_json()).unwrap();
    uppercase_guids(&mut value);
    let upper_json = value.to_string();
    let parsed = Snapshot::from_json(&upper_json).unwrap();
    let output = temp.path().join("facts.sqlite");
    let result = build(&output, upper_json.as_bytes(), context()).unwrap();
    assert_eq!(result.compile_status, "completed");
    assert_eq!(result.grammar_hash, parsed.grammar_hash());

    let compiled = compile_output(&parsed).unwrap();
    let mut expected: Vec<(String, String)> = compiled
        .compiled_mappings
        .iter()
        .map(|mapping| {
            (
                recase_guid_text(&mapping.source_key, false),
                recase_guid_text(
                    &compiled.compiled_outputs[mapping.output_id as usize - 1].key,
                    false,
                ),
            )
        })
        .collect();
    expected.sort();
    assert!(!expected.is_empty());
    let db = Connection::open(output).unwrap();
    let mut statement = db
        .prepare("SELECT m.source_key, o.key FROM compiled_mapping m JOIN compiled_output o USING (output_id) ORDER BY 1, 2")
        .unwrap();
    let stored: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(stored, expected);
}

#[test]
fn uppercase_source_headers_publish_lowercase_facts() {
    let temp = tempfile::tempdir().unwrap();
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../pg-fwdata/tests/data/fixture.fwdata");
    // The importer resolves this dangling reference only in uppercase; dropping it keeps both spellings equal.
    let source = std::fs::read_to_string(&fixture).unwrap().replace(
        "<objsur guid=\"00000000-0000-0000-0000-0000000000ff\" t=\"r\" />",
        "",
    );
    // Same file name in both directories: the project name is derived from it.
    std::fs::create_dir(temp.path().join("upper")).unwrap();
    std::fs::create_dir(temp.path().join("lower")).unwrap();
    let upper_path = temp.path().join("upper").join("fixture.fwdata");
    let lower_path = temp.path().join("lower").join("fixture.fwdata");
    std::fs::write(&upper_path, recase_guid_text(&source, true)).unwrap();
    std::fs::write(&lower_path, recase_guid_text(&source, false)).unwrap();
    let (upper, _) = pg_fwdata::import_file(&upper_path).unwrap();
    let (lower, _) = pg_fwdata::import_file(&lower_path).unwrap();
    assert!(upper
        .conversion_provenance
        .source_objects
        .iter()
        .any(|object| has_uppercase_guid(&object.raw_guid)));

    let upper_db_path = temp.path().join("upper.sqlite");
    let lower_db_path = temp.path().join("lower.sqlite");
    build(&upper_db_path, upper.to_json().as_bytes(), context()).unwrap();
    build(&lower_db_path, lower.to_json().as_bytes(), context()).unwrap();
    let upper_db = Connection::open(upper_db_path).unwrap();
    let lower_db = Connection::open(lower_db_path).unwrap();

    let uppercase_raw: i64 = upper_db
        .query_row(
            "SELECT COUNT(*) FROM source_object WHERE raw_guid <> lower(raw_guid)",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(uppercase_raw > 0);

    for table in statement_tables(&upper_db) {
        if table == "artifact_meta" {
            continue;
        }
        let mut statement = upper_db
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .unwrap();
        let columns = statement.column_count();
        let names: Vec<String> = (0..columns)
            .map(|index| statement.column_name(index).unwrap().to_string())
            .collect();
        let rows: Vec<Vec<rusqlite::types::Value>> = statement
            .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for row in &rows {
            for (name, value) in names.iter().zip(row) {
                if name == "raw_guid" || name.ends_with("_json") {
                    continue;
                }
                if let rusqlite::types::Value::Text(text) = value {
                    assert!(
                        !has_uppercase_guid(text),
                        "{table}.{name} stores an uppercase GUID: {text}"
                    );
                }
            }
        }
    }

    for table in statement_tables(&lower_db) {
        if table == "artifact_meta" {
            continue;
        }
        let excluded: &[&str] = match table.as_str() {
            "source_census" => &["raw_guid", "ordered_header_sha256"],
            "load_fact" => &["effective_value_json"],
            "parser_config" => &["source_value_json", "effective_value_json"],
            _ => &["raw_guid"],
        };
        assert_eq!(
            table_rows_except(&upper_db, &table, excluded),
            table_rows_except(&lower_db, &table, excluded),
            "{table} differs between uppercase and lowercase source headers"
        );
    }
}

#[test]
fn uppercase_allomorph_guid_with_required_features_publishes_its_gate() {
    let mut source = gate_snapshot();
    let suffix = allomorph_mut(&mut source, ALLO_SUFFIX);
    suffix.guid = ALLO_SUFFIX.to_uppercase();
    suffix.ms_env_features = Some(plural_number());
    let db = publish_gates(&source, "uppercase-features.sqlite");
    assert_eq!(
        gate_rows(&db, ALLO_SUFFIX),
        vec![gate("required_features", 0, None, "applied", None)]
    );
}
