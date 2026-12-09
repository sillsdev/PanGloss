//! A transcript adapter that calls one `Session` directly.

use pg_service::{CallCtx, CancelToken, Session};
use serde_json::{json, Value};

/// The pack `<crate>/<prefix>.{aff,dic,pgdict.json}` for `language`, read the way `pangloss serve --dictionary` reads it.
pub fn load_pack(
    crate_dir: &std::path::Path,
    language: &str,
    prefix: &str,
) -> pg_analyzer::DictionaryPack {
    let read = |ext: &str| {
        std::fs::read_to_string(crate_dir.join(format!("{prefix}.{ext}"))).expect("the pack file")
    };
    let (aff, dic, manifest) = (read("aff"), read("dic"), read("pgdict.json"));
    let manifest: Value = serde_json::from_str(&manifest).expect("the manifest is JSON");
    pg_analyzer::DictionaryPack::new(
        pg_analyzer::DictionaryIdentity {
            language: language.into(),
            source_id: prefix.into(),
            source_sha256: "00".repeat(32),
            version: manifest["version"].as_str().unwrap().into(),
            licence: manifest["licence"].as_str().unwrap().into(),
        },
        &aff,
        &dic,
    )
    .expect("the pack loads")
}

pub struct InProcess<'a>(pub &'a Session);

impl super::transcript::Adapter for InProcess<'_> {
    fn ready(&mut self) -> String {
        serde_json::to_string(&self.0.ready()).expect("ready serializes")
    }

    fn send(&mut self, line: &str) -> String {
        let cancel = CancelToken::new();
        let response = pg_service::handle_line(self.0, line, &CallCtx { cancel: &cancel });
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
