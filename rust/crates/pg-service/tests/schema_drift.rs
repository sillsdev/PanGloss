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

#[cfg(feature = "keyboard")]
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

fn assert_has_required(schema: &Value, def_name: &str, value: &Value) {
    let required = schema["definitions"][def_name]["required"]
        .as_array()
        .unwrap_or_else(|| panic!("{def_name} has a required array"));
    for name in required {
        let name = name.as_str().unwrap();
        assert!(
            value.get(name).is_some(),
            "{def_name} lacks required member {name}: {value}"
        );
    }
}

fn call_line(session: &pg_service::Session, line: &str) -> Value {
    let cancel = pg_service::CancelToken::new();
    let response = pg_service::handle_line(
        session,
        line,
        &pg_service::CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let value = serde_json::to_value(response).unwrap();
    assert_eq!(value["type"], "result", "request {line} failed: {value}");
    value
}

#[test]
fn parse_answer_schema_omits_conditionally_skipped_fields() {
    let schema = service_schema();
    let required = schema["definitions"]["ParseAnswer"]["required"]
        .as_array()
        .expect("ParseAnswer has a required array");
    for optional in [
        "ruleCosts",
        "analyses",
        "stopReason",
        "unsegmentableAt",
        "refusedListedStemGuesses",
        "form",
        "unavailable",
        "timing",
    ] {
        assert!(
            !required.iter().any(|name| name == optional),
            "ParseAnswer.required must not include conditionally omitted field {optional}: {required:?}"
        );
    }
}

#[test]
fn live_replies_carry_every_member_their_schema_requires() {
    let xml = std::fs::read_to_string(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../pg-parse/tests/data/trace-family.xml"),
    )
    .unwrap();
    let session = pg_service::Session::open_hc_xml(&xml, pg_parse::EngineConfig::cli()).unwrap();
    let schema = service_schema();

    let parse_plain = call_line(
        &session,
        r#"{"id":"p1","op":"parse","word":"vem","analyses":false}"#,
    );
    assert!(parse_plain.get("ruleCosts").is_none());
    assert!(parse_plain.get("analyses").is_none());
    assert_has_required(&schema, "ParseAnswer", &parse_plain);

    for line in [
        r#"{"id":"p2","op":"parse","word":"vem","analyses":true}"#,
        r#"{"id":"p3","op":"parse","word":"vem","ruleCosts":true}"#,
        r#"{"id":"p4","op":"parse","word":"vem","traceDetails":true}"#,
        r#"{"id":"p5","op":"parse","word":"vem","analyses":true,"morphOccurrences":true}"#,
        r#"{"id":"p6","op":"parse","word":"vem","traceDetails":true,"morphOccurrences":true}"#,
    ] {
        let reply = call_line(&session, line);
        assert_has_required(&schema, "ParseAnswer", &reply);
    }

    let check = call_line(
        &session,
        r#"{"id":"c1","op":"check","checks":[{"word":"vem"}]}"#,
    );
    assert_has_required(&schema, "CheckAnswer", &check);

    let screen = call_line(&session, r#"{"id":"s1","op":"screen","words":["vem"]}"#);
    assert_has_required(&schema, "ScreenAnswer", &screen);
    for row in screen["rows"].as_array().unwrap() {
        assert_has_required(&schema, "ScreenRow", row);
    }

    let search = call_line(&session, r#"{"id":"l1","op":"lexiconSearch","query":""}"#);
    assert_has_required(&schema, "LexiconSearchAnswer", &search);

    let entry = call_line(
        &session,
        r#"{"id":"l2","op":"lexiconEntry","entryIds":["00000000-0000-0000-0000-000000000000"]}"#,
    );
    assert_has_required(&schema, "LexiconEntryAnswer", &entry);

    let supplied = call_line(&session, r#"{"id":"l3","op":"lexiconSuppliedRoots"}"#);
    assert_has_required(&schema, "LexiconSuppliedRootsAnswer", &supplied);

    let tmpl_default = call_line(&session, r#"{"id":"t1","op":"templates"}"#);
    assert_has_required(&schema, "TemplatesAnswer", &tmpl_default);
    let tmpl_deriv = call_line(
        &session,
        r#"{"id":"t2","op":"templates","includeDerivation":true}"#,
    );
    assert_has_required(&schema, "TemplatesAnswer", &tmpl_deriv);

    let pred = call_line(&session, r#"{"id":"pr1","op":"predict","prefix":"v"}"#);
    assert_has_required(&schema, "PredictAnswer", &pred);
    for cand in pred["candidates"].as_array().unwrap() {
        assert_has_required(&schema, "PredictCandidate", cand);
    }

    let constrain_surface = call_line(
        &session,
        r#"{"id":"k1","op":"constrain","order":"surface"}"#,
    );
    assert_has_required(&schema, "ConstrainAnswer", &constrain_surface);
}
