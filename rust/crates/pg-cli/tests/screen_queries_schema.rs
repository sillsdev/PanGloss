//! `docs/pangloss-screen-queries.schema.json` against the `--query` parser (run through `pangloss screen`): the same accept/reject set, and the examples in docs/formats/screen.md validate.
//! The validator is a declared subset (the keywords the schema uses); an unknown keyword panics so the schema cannot outgrow it silently.

use serde_json::{json, Value};

use crate::screen_query_cli::run;

const SCHEMA: &str = include_str!("../../../../docs/pangloss-screen-queries.schema.json");
const SCREEN_MD: &str = include_str!("../../../../docs/formats/screen.md");

fn type_matches(value: &Value, name: &str) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        other => panic!("validator does not know type {other}"),
    }
}

fn valid(value: &Value, schema: &Value, root: &Value) -> bool {
    for (keyword, c) in schema.as_object().unwrap() {
        let ok = match keyword.as_str() {
            "$schema" | "$id" | "title" | "description" | "default" | "$defs" => true,
            "$ref" => {
                let pointer = c.as_str().unwrap().strip_prefix('#').unwrap();
                valid(value, root.pointer(pointer).unwrap(), root)
            }
            "type" => type_matches(value, c.as_str().unwrap()),
            "const" => value == c,
            "enum" => c.as_array().unwrap().contains(value),
            "required" => value.as_object().is_none_or(|o| {
                c.as_array()
                    .unwrap()
                    .iter()
                    .all(|n| o.contains_key(n.as_str().unwrap()))
            }),
            "additionalProperties" => {
                assert_eq!(c, false);
                value
                    .as_object()
                    .is_none_or(|o| o.keys().all(|k| schema["properties"].get(k).is_some()))
            }
            "properties" => value.as_object().is_none_or(|o| {
                c.as_object()
                    .unwrap()
                    .iter()
                    .all(|(k, s)| o.get(k).is_none_or(|v| valid(v, s, root)))
            }),
            "items" => value
                .as_array()
                .is_none_or(|a| a.iter().all(|v| valid(v, c, root))),
            "minItems" => value
                .as_array()
                .is_none_or(|a| a.len() as u64 >= c.as_u64().unwrap()),
            "minLength" => value
                .as_str()
                .is_none_or(|s| s.chars().count() as u64 >= c.as_u64().unwrap()),
            "pattern" => {
                assert_eq!(c, "\\S", "validator knows only the non-whitespace pattern");
                value
                    .as_str()
                    .is_none_or(|s| s.chars().any(|ch| !ch.is_whitespace()))
            }
            "if" | "then" => true,
            other => panic!("validator does not know keyword {other}"),
        };
        if !ok {
            return false;
        }
    }
    match (schema.get("if"), schema.get("then")) {
        (Some(i), Some(t)) if valid(value, i, root) => valid(value, t, root),
        (None, None) => true,
        (Some(_), Some(_)) => true,
        _ => panic!("`if` and `then` come as a pair"),
    }
}

fn schema() -> Value {
    serde_json::from_str(SCHEMA).unwrap()
}

fn schema_accepts(doc: &Value) -> bool {
    let root = schema();
    valid(doc, &root, &root)
}

/// Whether `pangloss screen --query` takes the file; a refusal must be the `bad_request` raised before anything is written.
fn parser_accepts(doc: &Value) -> bool {
    let dir = tempfile::tempdir().unwrap();
    let output = run(dir.path(), Some(&doc.to_string()));
    if output.status.success() {
        return true;
    }
    let summary: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join("summary.json")).unwrap())
            .unwrap();
    assert_eq!(output.status.code(), Some(1), "{summary}");
    assert_eq!(summary["code"], "bad_request", "{summary}");
    false
}

fn file(queries: Value) -> Value {
    json!({"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": queries})
}

fn q(objects: Value) -> Value {
    json!([{"name": "a", "objects": objects}])
}

#[test]
fn the_examples_in_screen_md_validate_and_parse() {
    let mut count = 0;
    let mut rest = SCREEN_MD;
    while let Some(start) = rest.find("```json\n") {
        let body = &rest[start + 8..];
        let end = body.find("```").unwrap();
        let doc: Value = serde_json::from_str(&body[..end]).unwrap();
        if doc["schema"] == "pangloss.screen-queries" {
            count += 1;
            assert!(schema_accepts(&doc), "schema rejects {doc}");
            assert!(parser_accepts(&doc), "parser rejects {doc}");
        }
        rest = &body[end..];
    }
    assert!(count >= 1, "screen.md carries a screen-queries example");
}

#[test]
fn schema_and_parser_agree_on_good_and_bad_documents() {
    let guid = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    let cases: Vec<(&str, Value, bool)> = vec![
        (
            "root with id",
            file(q(json!([{"kind": "root", "id": guid}]))),
            true,
        ),
        (
            "mayBeAbsent",
            file(q(
                json!([{"kind": "affix", "id": guid, "mayBeAbsent": true}]),
            )),
            true,
        ),
        (
            "compound-default without id",
            file(q(json!([{"kind": "compound-default"}]))),
            true,
        ),
        (
            "unknown kind with id",
            file(q(json!([{"kind": "template", "id": "t"}]))),
            true,
        ),
        (
            "unknown kind without id",
            file(q(json!([{"kind": "brand-new"}]))),
            true,
        ),
        (
            "two queries",
            file(
                json!([{"name": "a", "objects": [{"kind": "root", "id": "r"}]}, {"name": "b", "objects": [{"kind": "feature", "id": "f"}]}]),
            ),
            true,
        ),
        ("root without id", file(q(json!([{"kind": "root"}]))), false),
        (
            "phon-rule without id",
            file(q(json!([{"kind": "phon-rule"}]))),
            false,
        ),
        (
            "empty id",
            file(q(json!([{"kind": "root", "id": ""}]))),
            false,
        ),
        (
            "numeric id",
            file(q(json!([{"kind": "root", "id": 7}]))),
            false,
        ),
        ("empty kind", file(q(json!([{"kind": ""}]))), false),
        ("missing kind", file(q(json!([{"id": "x"}]))), false),
        ("numeric kind", file(q(json!([{"kind": 3}]))), false),
        (
            "mayBeAbsent string",
            file(q(
                json!([{"kind": "compound-default", "mayBeAbsent": "yes"}]),
            )),
            false,
        ),
        (
            "unknown object field",
            file(q(json!([{"kind": "compound-default", "extra": 1}]))),
            false,
        ),
        (
            "unknown query field",
            file(json!([{"name": "a", "objects": [{"kind": "compound-default"}], "note": "x"}])),
            false,
        ),
        (
            "unknown top field",
            json!({"schema": "pangloss.screen-queries", "schemaVersion": 1, "queries": q(json!([{"kind": "compound-default"}])), "extra": 1}),
            false,
        ),
        ("empty objects", file(q(json!([]))), false),
        (
            "objects not an array",
            file(json!([{"name": "a", "objects": {"kind": "root"}}])),
            false,
        ),
        ("empty queries", file(json!([])), false),
        ("queries not an array", file(json!({})), false),
        (
            "empty name",
            file(json!([{"name": "", "objects": [{"kind": "compound-default"}]}])),
            false,
        ),
        (
            "blank name",
            file(json!([{"name": "  ", "objects": [{"kind": "compound-default"}]}])),
            false,
        ),
        (
            "missing name",
            file(json!([{"objects": [{"kind": "compound-default"}]}])),
            false,
        ),
        ("query not an object", file(json!(["a"])), false),
        ("object not an object", file(q(json!(["root"]))), false),
        (
            "wrong schema",
            json!({"schema": "pangloss.other", "schemaVersion": 1, "queries": q(json!([{"kind": "compound-default"}]))}),
            false,
        ),
        (
            "wrong version",
            json!({"schema": "pangloss.screen-queries", "schemaVersion": 2, "queries": q(json!([{"kind": "compound-default"}]))}),
            false,
        ),
        (
            "missing version",
            json!({"schema": "pangloss.screen-queries", "queries": q(json!([{"kind": "compound-default"}]))}),
            false,
        ),
        (
            "missing queries",
            json!({"schema": "pangloss.screen-queries", "schemaVersion": 1}),
            false,
        ),
        ("not an object", json!([]), false),
    ];
    for (name, doc, expected) in cases {
        assert_eq!(parser_accepts(&doc), expected, "parser on {name}");
        assert_eq!(schema_accepts(&doc), expected, "schema on {name}");
    }
}

#[test]
fn the_one_rule_the_schema_cannot_state_is_still_the_parsers() {
    let dup = file(json!([
        {"name": "a", "objects": [{"kind": "compound-default"}]},
        {"name": "a", "objects": [{"kind": "compound-default"}]}
    ]));
    assert!(!parser_accepts(&dup), "duplicate names are a bad_request");
    assert!(schema_accepts(&dup), "the schema documents it instead");
}
