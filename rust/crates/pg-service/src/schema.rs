//! The contract's JSON Schema, generated from the Rust types.

use schemars::generate::SchemaSettings;
use serde_json::{json, Value};

use crate::{Ready, Request, Response};

/// The one schema document: the request a host sends, the response lines it reads and the `ready` line, each a named
/// definition. `docs/formats/pangloss-service.schema.json` is this value, and the TypeScript types are generated from
/// that file.
pub fn service_schema() -> Value {
    // Draft-07, not 2020-12: the pinned json-schema-to-typescript cannot resolve `$defs`.
    let mut generator = SchemaSettings::draft07().into_generator();
    generator.subschema_for::<Request>();
    generator.subschema_for::<Response>();
    generator.subschema_for::<Ready>();
    let mut definitions = generator.take_definitions(true);
    close_request(&mut definitions);
    json!({
        "$schema": "https://json-schema.org/draft-07/schema",
        "title": "PanglossService",
        "description": "The pangloss service contract: the request lines a host writes, the `ready` line a server writes first, and the response lines that follow.",
        "type": "object",
        "properties": {
            "request": {"$ref": "#/definitions/Request"},
            "ready": {"$ref": "#/definitions/Ready"},
            "response": {"$ref": "#/definitions/Response"},
        },
        "required": ["request", "ready", "response"],
        "additionalProperties": false,
        "definitions": definitions,
    })
}

/// [`service_schema`] as the file's bytes: pretty-printed, one trailing newline.
pub fn service_schema_text() -> String {
    let mut text = serde_json::to_string_pretty(&service_schema()).expect("a schema serializes");
    text.push('\n');
    text
}

/// Moves the envelope's fields into each op variant and closes it to other fields.
fn close_request(definitions: &mut serde_json::Map<String, Value>) {
    let request = definitions
        .get_mut("Request")
        .and_then(Value::as_object_mut)
        .expect("Request is defined");
    let envelope = request.remove("properties").unwrap_or_default();
    request.remove("type");
    let required = request.remove("required").unwrap_or_default();
    for variant in request
        .get_mut("oneOf")
        .and_then(Value::as_array_mut)
        .expect("Request is a oneOf of its ops")
    {
        let variant = variant.as_object_mut().expect("an op variant is an object");
        let properties = variant
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .expect("an op has properties");
        properties.extend(envelope.as_object().cloned().unwrap_or_default());
        let needed = variant.entry("required").or_insert_with(|| json!([]));
        needed
            .as_array_mut()
            .expect("required is a list")
            .extend(required.as_array().cloned().unwrap_or_default());
        variant.insert("additionalProperties".into(), json!(false));
    }
}

/// The JSON Schema of one `pangloss.costTable/1` document, the file `docs/formats/cost-table.schema.json`.
pub fn cost_table_schema_text() -> String {
    let generator = SchemaSettings::draft07().into_generator();
    let mut schema =
        serde_json::to_value(generator.into_root_schema_for::<crate::cost_table::CostTableWire>())
            .expect("a schema serializes");
    let fields = schema.as_object_mut().expect("a schema is an object");
    fields.insert("title".into(), json!("pangloss.costTable/1"));
    let mut text = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    text.push('\n');
    text
}
