//! The grammar digest `import --digest` and `batch --analyses` report.

use pg_snapshot::Snapshot;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DigestReport {
    grammar_digest: String,
    grammar_digest_semantics: &'static str,
    /// False when the import could not read the project's writing systems whole; null when the snapshot does not say.
    complete: Option<bool>,
}

impl DigestReport {
    pub(crate) fn new(snapshot: &Snapshot) -> Self {
        Self {
            grammar_digest: snapshot.grammar_digest(),
            grammar_digest_semantics: pg_snapshot::GRAMMAR_DIGEST_SEMANTICS,
            complete: snapshot.conversion_provenance.writing_systems_read,
        }
    }

    pub(crate) fn to_json(&self) -> String {
        serde_json::to_string(self).expect("DigestReport serialization is infallible")
    }
}
