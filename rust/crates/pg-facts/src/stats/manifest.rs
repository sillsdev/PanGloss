use std::collections::BTreeSet;
use std::str::FromStr;

use serde::Deserialize;

use super::export::ExportRun;
use super::{sha256, sha256_hex, StatsExpectation};
use crate::FactsError;

pub(super) const SCHEMA: &str = crate::STATS_MANIFEST_SCHEMA;
pub(super) const SCHEMA_VERSION: u32 = crate::STATS_MANIFEST_FORMAT_VERSION;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) schema: String,
    #[serde(rename = "schemaVersion")]
    pub(super) schema_version: u32,
    #[serde(default)]
    pub(super) profile: pg_stats::StatsProfile,
    pub(super) source: ManifestSource,
    pub(super) compiler: ManifestCompiler,
    pub(super) cache: ManifestCache,
    pub(super) run: ManifestRun,
    pub(super) batch: ManifestBatch,
    pub(super) input: ManifestInput,
    pub(super) completion: ManifestCompletion,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestSource {
    pub(super) kind: String,
    pub(super) source_sha256: String,
    pub(super) grammar_hash: String,
    pub(super) model_fingerprint: String,
    pub(super) compile_options_json: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestCompiler {
    pub(super) version: String,
    pub(super) build_identity: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestCache {
    pub(super) sha256: String,
    pub(super) bytes: u64,
    pub(super) schema_version: i64,
    pub(super) counter_semantics_version: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestRun {
    pub(super) id: i64,
    pub(super) engine: String,
    pub(super) grammar_hash: String,
    pub(super) options_hash: String,
    pub(super) options_json: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestBatch {
    pub(super) engine: String,
    pub(super) threads: usize,
    pub(super) work_cap: String,
    pub(super) word_mem_cap: Option<usize>,
    pub(super) search_budget_semantics: u32,
    pub(super) word_timeout_ms: Option<u64>,
    pub(super) guess: bool,
    pub(super) always_enforce_final_templates: bool,
    pub(super) start: usize,
    pub(super) analyses_requested: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestInput {
    pub(super) word_count: usize,
    pub(super) word_list_sha256: String,
    pub(super) words: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestCompletion {
    pub(super) requested: usize,
    pub(super) complete: usize,
    pub(super) incomplete: usize,
    pub(super) invalid_shape: usize,
    pub(super) missing: usize,
    pub(super) words: Vec<ManifestWordCompletion>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestWordCompletion {
    pub(super) index: usize,
    pub(super) form: String,
    pub(super) status: String,
    pub(super) capped: bool,
    pub(super) timed_out: bool,
    pub(super) invalid_shape: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunOptions {
    engine: String,
    work_cap: Option<String>,
    word_mem_cap: Option<usize>,
    search_budget_semantics: u32,
    word_timeout_ms: Option<u64>,
    guess: bool,
    always_enforce_final_templates: bool,
}

pub(super) fn validate_cache_digest(
    manifest: &Manifest,
    cache_sha256: &str,
    cache_bytes: u64,
) -> Result<(), FactsError> {
    if cache_sha256 != manifest.cache.sha256 || cache_bytes != manifest.cache.bytes {
        return Err(FactsError::StatsRunUnavailable(
            "stats cache digest or byte count differs from the frozen manifest".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_manifest_context(
    manifest: &Manifest,
    expected: &StatsExpectation<'_>,
) -> Result<(), FactsError> {
    if manifest.schema != SCHEMA || manifest.schema_version != SCHEMA_VERSION {
        return Err(FactsError::StatsContextMismatch(format!(
            "unsupported stats manifest identity {} version {}",
            manifest.schema, manifest.schema_version
        )));
    }
    if manifest.source.kind != "snapshot"
        || manifest.source.source_sha256 != expected.source_sha256
        || manifest.source.grammar_hash != expected.grammar_hash
        || manifest.source.model_fingerprint != expected.model_fingerprint
        || manifest.source.compile_options_json.as_deref() != Some(expected.compile_options_json)
    {
        return Err(FactsError::StatsContextMismatch(
            "stats manifest source identity does not match the supplied Snapshot and production compile options".into(),
        ));
    }
    if manifest.compiler.version != expected.producer.compiler_version
        || !expected.producer.wrote(&manifest.compiler.build_identity)
    {
        return Err(FactsError::StatsContextMismatch(
            "stats manifest compiler/build identity does not match this facts writer".into(),
        ));
    }
    if manifest.batch.engine != "hc" || manifest.run.engine != "hc" {
        return Err(FactsError::StatsRunUnavailable(format!(
            "stats engine {:?} has no per-object facts projection",
            manifest.batch.engine
        )));
    }
    if manifest.batch.threads == 0 || manifest.batch.start != 0 {
        return Err(FactsError::StatsRunUnavailable(
            "frozen stats manifest has a non-positive thread count or resumed start index".into(),
        ));
    }
    pg_stats::WorkCap::from_str(&manifest.batch.work_cap).map_err(|error| {
        FactsError::StatsRunUnavailable(format!("invalid stats manifest work cap: {error}"))
    })?;
    if manifest.batch.search_budget_semantics == 0 {
        return Err(FactsError::StatsRunUnavailable(
            "frozen stats manifest has invalid search budget options".into(),
        ));
    }

    let word_bytes = serde_json::to_vec(&manifest.input.words).map_err(|error| {
        FactsError::StatsRunUnavailable(format!("serialize frozen stats input words: {error}"))
    })?;
    if manifest.input.word_count != manifest.input.words.len()
        || manifest.input.word_list_sha256 != sha256(&word_bytes)
        || manifest.completion.requested != manifest.input.word_count
        || manifest.completion.words.len() != manifest.input.word_count
    {
        return Err(FactsError::StatsRunUnavailable(
            "frozen stats manifest input identity or completion census is inconsistent".into(),
        ));
    }
    let mut unique_words = BTreeSet::new();
    let mut complete = 0;
    let mut incomplete = 0;
    let mut invalid_shape = 0;
    let mut missing = 0;
    for (index, (form, completion)) in manifest
        .input
        .words
        .iter()
        .zip(&manifest.completion.words)
        .enumerate()
    {
        if !unique_words.insert(form.as_str())
            || completion.index != index
            || completion.form != *form
        {
            return Err(FactsError::StatsRunUnavailable(format!(
                "frozen stats word list is duplicate or misordered at index {index}"
            )));
        }
        match completion.status.as_str() {
            "complete"
                if !completion.capped && !completion.timed_out && !completion.invalid_shape =>
            {
                complete += 1;
            }
            "incomplete"
                if (completion.capped || completion.timed_out) && !completion.invalid_shape =>
            {
                incomplete += 1;
            }
            "invalid_shape" if completion.invalid_shape => invalid_shape += 1,
            "missing"
                if !completion.capped && !completion.timed_out && !completion.invalid_shape =>
            {
                missing += 1;
            }
            _ => {
                return Err(FactsError::StatsRunUnavailable(format!(
                    "frozen stats completion status and flags disagree for word {form:?}"
                )));
            }
        }
    }
    if complete != manifest.completion.complete
        || incomplete != manifest.completion.incomplete
        || invalid_shape != manifest.completion.invalid_shape
        || missing != manifest.completion.missing
    {
        return Err(FactsError::StatsRunUnavailable(
            "frozen stats completion counts do not match per-word completion rows".into(),
        ));
    }
    Ok(())
}

pub(super) fn validate_run_options(manifest: &Manifest, run: &ExportRun) -> Result<(), FactsError> {
    let options: RunOptions = serde_json::from_str(&run.options_json).map_err(|error| {
        FactsError::StatsRunUnavailable(format!("invalid stats run options JSON: {error}"))
    })?;
    let expected_work_cap = Some(manifest.batch.work_cap.as_str());
    let option_work_cap = options.work_cap.as_deref();
    if options.engine != manifest.batch.engine
        || option_work_cap != expected_work_cap
        || options.word_mem_cap != manifest.batch.word_mem_cap
        || options.search_budget_semantics != manifest.batch.search_budget_semantics
        || options.word_timeout_ms != manifest.batch.word_timeout_ms
        || options.guess != manifest.batch.guess
        || options.always_enforce_final_templates != manifest.batch.always_enforce_final_templates
        || run.engine != manifest.run.engine
        || run.grammar_hash != manifest.run.grammar_hash
        || run.options_hash != manifest.run.options_hash
        || run.options_json != manifest.run.options_json
        || run.options_hash != sha256_hex(run.options_json.as_bytes())
        || run.run_id != manifest.run.id
        || run.work_cap
            != pg_stats::WorkCap::from_str(&manifest.batch.work_cap)
                .ok()
                .and_then(|cap| cap.to_storage().ok())
    {
        return Err(FactsError::StatsRunUnavailable(
            "stats batch options do not match the declared cache run".into(),
        ));
    }
    if manifest.batch.engine != "hc" {
        return Err(FactsError::StatsRunUnavailable(
            "only HermitCrab per-object stats are supported".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::test_fixtures::{expectation, fixture_manifest, manifest_value};
    use super::*;

    #[test]
    fn stats_manifest_is_closed_and_bound_to_the_exact_model() {
        let manifest = fixture_manifest();
        validate_manifest_context(&manifest, &expectation()).unwrap();

        let mut stale_model = fixture_manifest();
        stale_model.source.model_fingerprint = "stale-model".into();
        assert!(matches!(
            validate_manifest_context(&stale_model, &expectation()),
            Err(FactsError::StatsContextMismatch(_))
        ));

        let mut stale_version = fixture_manifest();
        stale_version.schema_version += 1;
        assert!(matches!(
            validate_manifest_context(&stale_version, &expectation()),
            Err(FactsError::StatsContextMismatch(_))
        ));

        let mut wrong_compile_options = expectation();
        wrong_compile_options.compile_options_json = "{\"different\":true}";
        assert!(matches!(
            validate_manifest_context(&manifest, &wrong_compile_options),
            Err(FactsError::StatsContextMismatch(_))
        ));

        let mut open_manifest = manifest_value();
        open_manifest["unexpected"] = serde_json::Value::Bool(true);
        assert!(serde_json::from_value::<Manifest>(open_manifest).is_err());
    }

    #[test]
    fn stats_manifest_completion_and_cache_digest_must_match() {
        let manifest = fixture_manifest();
        validate_cache_digest(&manifest, "sha256:cache", 10).unwrap();
        assert!(matches!(
            validate_cache_digest(&manifest, "sha256:changed", 10),
            Err(FactsError::StatsRunUnavailable(_))
        ));
        assert!(matches!(
            validate_cache_digest(&manifest, "sha256:cache", 11),
            Err(FactsError::StatsRunUnavailable(_))
        ));

        let mut inconsistent_completion = manifest;
        inconsistent_completion.completion.complete = 0;
        assert!(matches!(
            validate_manifest_context(&inconsistent_completion, &expectation()),
            Err(FactsError::StatsRunUnavailable(_))
        ));
    }
}
