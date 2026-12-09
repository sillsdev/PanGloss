//! The checked-in JSON Schema is the one the Rust types generate, and `ready.capabilities` names every `op` in it.

use pg_service::schema::service_schema;
use pg_service::{Op, Request};
use serde_json::Value;

#[cfg(feature = "screen")]
mod checked_in_schema {
    use std::path::PathBuf;

    use pg_service::schema::service_schema_text;

    fn checked_in() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../docs/formats/pangloss-service.schema.json")
    }

    #[test]
    fn the_checked_in_schema_is_what_the_types_generate() {
        let path = checked_in();
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        assert!(
            on_disk == service_schema_text(),
            "docs/formats/pangloss-service.schema.json is stale: run `bash rust/tools/gen-service-types.sh`, which regenerates it and the TypeScript types"
        );
    }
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
fn a_ready_line_without_packs_validates_because_dictionaries_is_optional() {
    let schema = service_schema();
    let required = schema["definitions"]["Ready"]["required"]
        .as_array()
        .expect("Ready lists its required members");
    assert!(
        !required.iter().any(|name| name == "dictionaries"),
        "{required:?}"
    );
    assert!(schema["definitions"]["Ready"]["properties"]["dictionaries"].is_object());
}
