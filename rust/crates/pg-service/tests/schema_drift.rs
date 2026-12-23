//! The checked-in JSON Schema is the one the Rust types generate, and `ready.capabilities` names every `op` in it.

use pg_service::schema::service_schema;
use pg_service::{Op, Request};
use serde_json::Value;

/// The checked-in file at `name` holds `generated`; with `PANGLOSS_WRITE_SCHEMA` set it is written instead (`gen-service-types.sh`).
fn check_or_write(name: &str, generated: &str) {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/formats")
        .join(name);
    if std::env::var_os("PANGLOSS_WRITE_SCHEMA").is_some() {
        std::fs::write(&path, generated)
            .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
        return;
    }
    let on_disk =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    assert!(
        on_disk == generated,
        "docs/formats/{name} is stale: run `bash rust/tools/gen-service-types.sh`, which regenerates it and the TypeScript types"
    );
}

#[cfg(all(feature = "screen", feature = "keyboard"))]
mod checked_in_schema {
    use pg_service::schema::service_schema_text;

    #[test]
    fn the_checked_in_schema_is_what_the_types_generate() {
        super::check_or_write("pangloss-service.schema.json", &service_schema_text());
    }
}

#[test]
fn the_checked_in_cost_table_schema_is_what_the_types_generate() {
    check_or_write(
        "cost-table.schema.json",
        &pg_service::schema::cost_table_schema_text(),
    );
}

#[test]
fn every_op_in_the_schema_is_a_capability_and_back() {
    let schema = service_schema();
    let mut tags: Vec<String> = schema["definitions"]["Request"]["oneOf"]
        .as_array()
        .expect("Request is a oneOf of its ops")
        .iter()
        .map(|variant| {
            variant["properties"]["op"]["const"]
                .as_str()
                .expect("each variant carries its op tag as a const")
                .to_string()
        })
        .collect();
    tags.sort();
    let mut names: Vec<String> = Op::NAMES.iter().map(|n| n.to_string()).collect();
    names.sort();
    assert_eq!(tags, names, "Op::NAMES must list exactly the Op variants");
}

#[test]
fn the_schema_refuses_what_the_parser_refuses() {
    let schema = service_schema();
    let parse = &schema["definitions"]["Request"]["oneOf"][0];
    assert_eq!(parse["additionalProperties"], Value::Bool(false), "{parse}");
    let mut required: Vec<&str> = parse["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    required.sort();
    assert_eq!(required, ["id", "op", "word"]);
    // The Rust side agrees: an unknown field is a refusal naming it.
    let refused = Request::from_line(r#"{"id":"1","op":"parse","word":"x","wrod":"y"}"#)
        .expect_err("an unknown field is refused");
    assert!(format!("{refused:?}").contains("wrod"), "{refused:?}");
}

#[test]
fn a_real_ready_line_without_packs_carries_every_member_the_schema_requires() {
    let xml = std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/trace-family.xml"),
    )
    .unwrap();
    let session = pg_service::Session::open_hc_xml(&xml, pg_parse::EngineConfig::cli()).unwrap();
    let line = serde_json::to_value(session.ready()).unwrap();
    let schema = service_schema();
    let required = schema["definitions"]["Ready"]["required"]
        .as_array()
        .unwrap();
    for name in required {
        let name = name.as_str().unwrap();
        assert!(
            line.get(name).is_some(),
            "ready lacks required member {name}: {line}"
        );
    }
    assert!(line.get("dictionaries").is_none());
    assert!(!required.iter().any(|name| name == "dictionaries"));
}
