//! One module per op: its request struct, its answer struct and the function that runs it.

pub mod effects;
pub mod generate;
pub mod inventory;
pub mod match_;
pub mod parse;
pub mod segment;

mod budget;

#[cfg(test)]
mod tests_support {
    /// The described request fields are the struct's own, so a field added to one is added to both.
    #[cfg(feature = "schema")]
    pub(super) fn assert_request_fields<T: schemars::JsonSchema>(described: &[&str]) {
        let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
        let mut fields: Vec<&str> = schema["properties"]
            .as_object()
            .map(|p| p.keys().map(String::as_str).collect())
            .unwrap_or_default();
        fields.sort_unstable();
        let mut described = described.to_vec();
        described.sort_unstable();
        assert_eq!(fields, described);
    }
}

/// Runs one request through [`crate::handle`] on a session with no extras, and reads the response as JSON.
#[cfg(test)]
pub(crate) mod test_support_ask {
    use pg_grammar::model::Grammar;
    use pg_parse::Morpher;
    use serde_json::{json, Value};

    use crate::{CallCtx, CancelToken, Engine, Limits, LoadInfo, Request, Session};

    /// The response to `{"id": "x", "op": op, ...fields}`.
    pub(crate) fn ask(grammar: &Grammar, morpher: &Morpher<'_>, op: &str, fields: &Value) -> Value {
        let session = Session::new(
            grammar,
            morpher,
            LoadInfo {
                load_ms: 0,
                diagnostics: json!({}),
                timing: None,
                engine: Engine {
                    version: "test".into(),
                    build: "test".into(),
                },
                source: crate::GrammarSource {
                    semantic_hash: "ab".repeat(32),
                    writing_system_digest: None,
                },
                metadata: Default::default(),
                guess: false,
                ceilings: Limits::default(),
            },
        );
        let mut line = fields.clone();
        line["id"] = json!("x");
        line["op"] = json!(op);
        let response = match Request::from_value(line) {
            Ok(request) => crate::handle(
                &session,
                request,
                &CallCtx {
                    cancel: &CancelToken::new(),
                },
            ),
            Err(refused) => *refused,
        };
        serde_json::to_value(response).unwrap()
    }
}
