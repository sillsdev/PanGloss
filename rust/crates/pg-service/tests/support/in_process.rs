//! A transcript adapter that calls one `Session` directly.

use pg_service::{CallCtx, CancelToken, Session, SpellingMarks};
use serde_json::{json, Value};

/// One session and the marks its service holds.
pub struct InProcess<'a>(pub &'a Session, pub SpellingMarks);

impl super::transcript::Adapter for InProcess<'_> {
    fn ready(&mut self) -> String {
        serde_json::to_string(&self.0.ready().with_spelling_marks(&self.1))
            .expect("ready serializes")
    }

    fn send(&mut self, line: &str) -> String {
        let cancel = CancelToken::new();
        let response = pg_service::handle_line(
            self.0,
            line,
            &CallCtx {
                cancel: &cancel,
                marks: Some(&self.1),
            },
        );
        serde_json::to_string(&response).expect("a response serializes")
    }

    fn has_lexicon(&self) -> bool {
        true
    }

    fn lexicon(&mut self, call: &str, request: &str) -> String {
        let envelope = |result: Result<Value, pg_lexicon::StructuredError>| match result {
            Ok(value) => json!({"ok": true, "value": value}),
            Err(error) => json!({"ok": false, "error": error}),
        };
        let lexicon = match self.0.lexicon() {
            Ok(lexicon) => lexicon,
            Err(error) => return envelope(Err(error)).to_string(),
        };
        let result = match call {
            "lexicon.add" => serde_json::from_str(request)
                .map_err(|e| e.to_string())
                .and_then(|r| {
                    lexicon
                        .add(r)
                        .map(|added| serde_json::to_value(added).expect("a result serializes"))
                        .map_err(|e| e.message)
                }),
            "lexicon.remove" => serde_json::from_str(request)
                .map_err(|e| e.to_string())
                .and_then(|r| {
                    lexicon
                        .remove(r)
                        .map(|removed| serde_json::to_value(removed).expect("a result serializes"))
                        .map_err(|e| e.message)
                }),
            "lexicon.catalog" => Ok(
                json!({"signatures": lexicon.catalog().signatures(), "revision": lexicon.snapshot().revision()}),
            ),
            other => Err(format!("unknown lexicon call {other}")),
        };
        envelope(result.map_err(|message| pg_lexicon::StructuredError {
            code: "invalid_request".into(),
            message,
            details: Value::Null,
        }))
        .to_string()
    }
}
