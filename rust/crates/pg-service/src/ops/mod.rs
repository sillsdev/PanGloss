//! One module per op: its request struct, its answer struct and the function that runs it.

pub mod check;
mod check_lid;
pub mod classification;
pub mod classify;
pub mod constrain;
pub mod document_stats;
pub mod effects;
#[cfg(not(target_arch = "wasm32"))]
pub mod export_fwmd;
pub mod find;
mod find_match;
pub mod generate;
pub mod intake;
pub mod inventory;
#[cfg(feature = "keyboard")]
pub mod keyboard;
pub mod lexicon;
pub mod lexicon_entry;
pub mod lexicon_search;
pub mod lexicon_supplied_roots;
pub mod match_;
pub mod morpheme_stats;
pub mod parse;
pub mod predict;
pub mod query_words;
pub mod registry;
#[cfg(not(target_arch = "wasm32"))]
pub mod screen;
pub mod screen_query;
pub mod segment;
pub mod stems;
pub mod stems_detail;
mod stems_display;
pub mod stems_group;
pub mod suggest;
pub(crate) mod suggest_ball_cost;
pub(crate) mod suggest_budget;
pub mod suggest_dictionary;
mod suggest_screen;
mod suggest_types;
mod suggest_words;
pub mod templates;
pub mod text_policy;
pub mod word_lists;
pub mod word_states;

pub use registry::{describe_all, ServiceOp};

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
