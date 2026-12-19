//! One module per op: its request struct, its answer struct and the function that runs it.

pub mod check;
mod check_lid;
pub mod classify;
pub mod document_stats;
pub mod effects;
pub mod generate;
pub mod inventory;
#[cfg(feature = "keyboard")]
pub mod keyboard;
pub mod lexicon;
pub mod lexicon_search;
pub mod match_;
pub mod morpheme_stats;
pub mod parse;
#[cfg(feature = "screen")]
pub mod screen;
pub mod segment;
pub mod stems;
pub mod stems_detail;
mod stems_display;
pub mod suggest;
mod suggest_dictionary;
mod suggest_screen;
mod suggest_types;
mod suggest_words;
pub mod templates;
pub mod text_policy;
pub mod word_lists;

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
        // The envelope's bounds belong to every request, not to one op's struct.
        let mut described: Vec<&str> = described
            .iter()
            .copied()
            .filter(|name| !["maxWork", "wordTimeoutMs", "maxMemMib"].contains(name))
            .collect();
        described.sort_unstable();
        assert_eq!(fields, described);
    }
}

/// Runs one request through [`crate::handle`] on a session with no extras, and reads the response as JSON.
#[cfg(test)]
pub(crate) mod test_support_ask {
    use std::sync::Arc;

    use pg_grammar::model::Grammar;
    use pg_parse::EngineConfig;
    use serde_json::{json, Value};

    use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

    /// The response to `{"id": "x", "op": op, ...fields}`.
    pub(crate) fn ask(grammar: &Arc<Grammar>, work_cap: usize, op: &str, fields: &Value) -> Value {
        let session = Session::open(
            Arc::clone(grammar),
            GrammarSource {
                semantic_hash: "ab".repeat(32),
                writing_system_digest: None,
            },
            EngineConfig::cli().with_work_cap(work_cap),
            LoadReport::default(),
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
                    marks: None,
                },
            ),
            Err(refused) => *refused,
        };
        serde_json::to_value(response).unwrap()
    }
}
