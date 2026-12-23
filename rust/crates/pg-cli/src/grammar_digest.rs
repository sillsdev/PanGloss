//! The grammar digest `import --digest` and `batch --analyses` report.

use pg_snapshot::{ImportWarningCode, Snapshot, Warning};

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DigestReport {
    grammar_digest: String,
    grammar_digest_semantics: &'static str,
    /// False when the read that produced the snapshot could not read the project's writing systems.
    complete: bool,
}

impl DigestReport {
    pub(crate) fn new(snapshot: &Snapshot, warnings: &[Warning]) -> Self {
        let unreadable = ImportWarningCode::FwdataWritingSystemStoreUnreadable.wire();
        Self {
            grammar_digest: snapshot.grammar_digest(),
            grammar_digest_semantics: pg_snapshot::GRAMMAR_DIGEST_SEMANTICS,
            complete: !warnings.iter().any(|warning| warning.code == unreadable),
        }
    }

    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(self).expect("DigestReport serialization is infallible")
    }
}
