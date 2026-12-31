use std::path::Path;

use pg_grammar::model::Grammar;
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_snapshot::Snapshot;

use crate::{FactsError, ProducerIdentity};

mod cache;
mod expected;
mod export;
pub(crate) mod insert;
mod manifest;
mod remap;

use cache::{digest_cache, read_cache, refuse_nonempty_wal};
use expected::{expected_dimensions, expected_objects};
use export::{
    ExportAllomorph, ExportAllomorphSource, ExportDimension, ExportFact, ExportObject,
    ExportObjectSource, ExportRun, ExportWord,
};
use manifest::{validate_cache_digest, validate_manifest_context, validate_run_options, Manifest};
use remap::remap_cache;

/// Inputs for attaching one frozen `batch --stats-manifest` run to a facts artifact.
#[derive(Debug, Clone, Copy)]
pub struct StatsInput<'a> {
    pub cache_path: &'a Path,
    pub manifest_path: &'a Path,
}

impl<'a> StatsInput<'a> {
    pub fn new(cache_path: &'a Path, manifest_path: &'a Path) -> Self {
        Self {
            cache_path,
            manifest_path,
        }
    }
}

pub(crate) struct StatsExpectation<'a> {
    pub source_sha256: &'a str,
    pub grammar_hash: &'a str,
    pub model_fingerprint: &'a str,
    pub compile_options_json: &'a str,
    pub producer: ProducerIdentity<'a>,
}

pub(crate) struct StatsProjection {
    cache_sha256: String,
    cache_bytes: u64,
    pub(crate) manifest_sha256: String,
    schema_version: i64,
    pub(crate) counter_semantics: i64,
    run: ExportRun,
    morphemes: Vec<ExportDimension>,
    strata: Vec<ExportDimension>,
    allomorphs: Vec<ExportAllomorph>,
    objects: Vec<ExportObject>,
    object_sources: Vec<ExportObjectSource>,
    allomorph_sources: Vec<ExportAllomorphSource>,
    words: Vec<ExportWord>,
    facts: Vec<ExportFact>,
}

pub(crate) fn read_projection(
    input: StatsInput<'_>,
    expectation: StatsExpectation<'_>,
    snapshot: &Snapshot,
    grammar: &Grammar,
) -> Result<StatsProjection, FactsError> {
    let manifest_bytes = std::fs::read(input.manifest_path).map_err(|error| {
        FactsError::StatsRunUnavailable(format!(
            "read stats manifest {}: {error}",
            input.manifest_path.display()
        ))
    })?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        FactsError::StatsContextMismatch(format!("invalid stats manifest JSON: {error}"))
    })?;
    validate_manifest_context(&manifest, &expectation)?;
    let (cache_sha256, cache_bytes) = digest_cache(input.cache_path)?;
    validate_cache_digest(&manifest, &cache_sha256, cache_bytes)?;
    refuse_nonempty_wal(input.cache_path)?;
    let cache = read_cache(input.cache_path, &manifest)?;
    refuse_nonempty_wal(input.cache_path)?;
    let (after_sha256, after_bytes) = digest_cache(input.cache_path)?;
    if after_sha256 != cache_sha256 || after_bytes != cache_bytes {
        return Err(FactsError::StatsRunUnavailable(
            "stats cache changed while its facts were being read".into(),
        ));
    }
    validate_run_options(&manifest, &cache.run)?;
    let identities = StatsIdentityCatalog::new(grammar);
    let owners = expected_objects(snapshot, grammar, &identities)?;
    let dimensions = expected_dimensions(grammar, snapshot, &identities)?;
    remap_cache(
        cache,
        manifest,
        owners,
        dimensions,
        cache_sha256,
        cache_bytes,
        sha256(&manifest_bytes),
    )
}

pub(super) fn sha256(bytes: &[u8]) -> String {
    pg_assess::source_sha256(bytes)
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    sha256(bytes)
        .strip_prefix("sha256:")
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
pub(super) mod test_fixtures {
    use super::manifest::{Manifest, SCHEMA, SCHEMA_VERSION};
    use super::{sha256, StatsExpectation};
    use crate::ProducerIdentity;

    pub(super) const SOURCE_SHA256: &str = "sha256:source";
    pub(super) const GRAMMAR_HASH: &str = "grammar-hash";
    pub(super) const MODEL_FINGERPRINT: &str = "model-fingerprint";
    pub(super) const OPTIONS_JSON: &str = "{}";

    pub(super) fn manifest_value() -> serde_json::Value {
        serde_json::json!({
            "schema": SCHEMA,
            "schemaVersion": SCHEMA_VERSION,
            "source": {
                "kind": "snapshot",
                "source_sha256": SOURCE_SHA256,
                "grammar_hash": GRAMMAR_HASH,
                "model_fingerprint": MODEL_FINGERPRINT,
                "compile_options_json": OPTIONS_JSON,
            },
            "compiler": {
                "version": "0.6.1",
                "build_identity": "fixture-build",
            },
            "cache": {
                "sha256": "sha256:cache",
                "bytes": 10,
                "schema_version": pg_stats::SCHEMA_VERSION,
                "counter_semantics_version": pg_stats::COUNTER_SEMANTICS_VERSION,
            },
            "run": {
                "id": 1,
                "engine": "hc",
                "grammar_hash": GRAMMAR_HASH,
                "options_hash": "options-hash",
                "options_json": "{\"engine\":\"hc\"}",
            },
            "batch": {
                "engine": "hc",
                "threads": 1,
                "work_cap": "20000000",
                "search_budget_semantics": 3,
                "word_timeout_ms": null,
                "guess": false,
                "always_enforce_final_templates": false,
                "start": 0,
                "analyses_requested": false,
            },
            "input": {
                "word_count": 1,
                "word_list_sha256": sha256(br#"["kuma"]"#),
                "words": ["kuma"],
            },
            "completion": {
                "requested": 1,
                "complete": 1,
                "incomplete": 0,
                "invalid_shape": 0,
                "missing": 0,
                "words": [{
                    "index": 0,
                    "form": "kuma",
                    "status": "complete",
                    "capped": false,
                    "timed_out": false,
                    "invalid_shape": false,
                }],
            },
        })
    }

    pub(super) fn fixture_manifest() -> Manifest {
        serde_json::from_value(manifest_value()).unwrap()
    }

    pub(super) fn fixture_run_metadata(manifest: &Manifest) -> pg_stats::RunMetadata {
        pg_stats::RunMetadata {
            build_info: manifest.compiler.build_identity.clone(),
            fwdata_path: "fixture.fwdata".into(),
            grammar_hash: GRAMMAR_HASH.into(),
            engine: "hc".into(),
            options_hash: manifest.run.options_hash.clone(),
            options_json: manifest.run.options_json.clone(),
            created_utc: "unix:1".into(),
            work_cap: Some("20000000".parse().unwrap()),
        }
    }

    pub(super) fn expectation() -> StatsExpectation<'static> {
        StatsExpectation {
            source_sha256: SOURCE_SHA256,
            grammar_hash: GRAMMAR_HASH,
            model_fingerprint: MODEL_FINGERPRINT,
            compile_options_json: OPTIONS_JSON,
            producer: ProducerIdentity {
                compiler_version: "0.6.1",
                source_revision: "fixture-revision",
                build_identity: "fixture-build",
            },
        }
    }
}
