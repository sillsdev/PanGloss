use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::export::ExportRun;
use super::manifest::Manifest;
use crate::FactsError;

pub(super) type RawDimension = (i64, Option<String>, Option<String>);

pub(super) struct CacheData {
    pub(super) schema_version: i64,
    pub(super) counter_semantics: i64,
    pub(super) run: ExportRun,
    pub(super) morphemes: Vec<RawDimension>,
    pub(super) strata: Vec<RawDimension>,
    pub(super) allomorphs: Vec<RawDimension>,
    pub(super) objects: Vec<RawObject>,
    pub(super) words: Vec<RawWord>,
    pub(super) facts: Vec<RawFact>,
}

pub(super) struct RawObject {
    pub(super) id: i64,
    pub(super) key: String,
    pub(super) kind: String,
    pub(super) label: String,
    pub(super) quality: String,
    pub(super) morpheme_id: i64,
}

pub(super) struct RawWord {
    pub(super) id: i64,
    pub(super) form: String,
    pub(super) elapsed_ns: u64,
    pub(super) passes: u64,
    pub(super) capped: bool,
    pub(super) timed_out: bool,
    pub(super) invalid_shape: bool,
}

pub(super) struct RawFact {
    pub(super) word_id: i64,
    pub(super) object_id: i64,
    pub(super) stratum_id: i64,
    pub(super) allomorph_id: i64,
    pub(super) direction: String,
    pub(super) attempts: u64,
    pub(super) work: u64,
    pub(super) outputs: u64,
    pub(super) not_applied: u64,
    pub(super) no_root: u64,
    pub(super) surface_mismatch: u64,
    pub(super) uses: u64,
    pub(super) self_time_ns: u64,
}

pub(super) fn read_cache(path: &Path, manifest: &Manifest) -> Result<CacheData, FactsError> {
    let mut connection = pg_stats::pack::open_read(path)?;
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .map_err(stats_db_error)?;
    let (identity_schema, identity_grammar, identity_engine): (i64, String, Option<String>) = tx
        .query_row(
            "SELECT schema_version, grammar_hash, engine FROM cache_identity WHERE cache_id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(stats_db_error)?;
    let run_count: i64 = tx
        .query_row("SELECT COUNT(*) FROM run", [], |row| row.get(0))
        .map_err(stats_db_error)?;
    if run_count != 1 {
        return Err(FactsError::StatsRunUnavailable(format!(
            "frozen stats cache must contain exactly one run, found {run_count}"
        )));
    }
    let (
        run_id,
        schema_version,
        counter_semantics,
        build_info,
        grammar_hash,
        engine,
        options_hash,
        options_json,
        word_count,
        work_cap,
        created_utc,
    ) = tx
        .query_row(
            "SELECT run_id, schema_version, counter_semantics, build_info, grammar_hash, engine, options_hash, options_json, word_count, work_cap, created_utc FROM run",
            [],
            |row| Ok((
                row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?, row.get::<_, String>(4)?, row.get::<_, String>(5)?,
                row.get::<_, String>(6)?, row.get::<_, String>(7)?, row.get::<_, i64>(8)?,
                row.get::<_, Option<i64>>(9)?, row.get::<_, String>(10)?,
            )),
        )
        .optional()
        .map_err(stats_db_error)?
        .ok_or_else(|| FactsError::StatsRunUnavailable("stats run row is absent".into()))?;
    let profile = pg_stats::StatsProfile::from_schema_version(identity_schema)?;
    if identity_schema != schema_version
        || identity_grammar != grammar_hash
        || identity_grammar != manifest.source.grammar_hash
        || identity_engine.as_deref() != Some(engine.as_str())
        || engine != manifest.run.engine
        || grammar_hash != manifest.run.grammar_hash
        || options_hash != manifest.run.options_hash
        || options_json != manifest.run.options_json
        || run_id != manifest.run.id
        || build_info != manifest.compiler.build_identity
        || manifest.cache.schema_version != schema_version
        || manifest.cache.counter_semantics_version != counter_semantics
    {
        return Err(FactsError::StatsRunUnavailable(
            "stats cache identity and run row do not match the frozen manifest".into(),
        ));
    }
    if profile != manifest.profile {
        return Err(FactsError::StatsRunUnavailable(format!(
            "frozen stats manifest profile {} disagrees with cache schema {identity_schema}",
            manifest.profile
        )));
    }
    profile.require_object_facts()?;
    let expected_cache_words = manifest.completion.requested - manifest.completion.missing;
    if word_count < 0 || word_count as usize != expected_cache_words {
        return Err(FactsError::StatsRunUnavailable(format!(
            "stats run declares {word_count} word rows but manifest requires {expected_cache_words}"
        )));
    }
    let run = ExportRun {
        run_id,
        engine,
        grammar_hash,
        options_hash,
        options_json,
        created_utc,
        work_cap,
        cache_word_count: word_count,
        requested_word_count: manifest.input.word_count,
        batch_options_json: serde_json::to_string(&serde_json::json!({
            "engine": manifest.batch.engine,
            "threads": manifest.batch.threads,
            "work_cap": manifest.batch.work_cap,
            "word_mem_cap": manifest.batch.word_mem_cap,
            "search_budget_semantics": manifest.batch.search_budget_semantics,
            "word_timeout_ms": manifest.batch.word_timeout_ms,
            "guess": manifest.batch.guess,
            "always_enforce_final_templates": manifest.batch.always_enforce_final_templates,
            "start": manifest.batch.start,
            "analyses_requested": manifest.batch.analyses_requested,
        }))
        .map_err(|error| FactsError::StatsRunUnavailable(error.to_string()))?,
    };

    let morphemes = read_dimensions(&tx, "morpheme", "morpheme_id")?;
    let strata = read_dimensions(&tx, "stratum", "stratum_id")?;
    let allomorphs = read_dimensions(&tx, "allomorph", "allomorph_id")?;
    let objects = {
        let mut statement = tx
            .prepare(
                "SELECT object_id, key, kind, label, identity_quality, morpheme_id FROM object",
            )
            .map_err(stats_db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(RawObject {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    kind: row.get(2)?,
                    label: row.get(3)?,
                    quality: row.get(4)?,
                    morpheme_id: row.get(5)?,
                })
            })
            .map_err(stats_db_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(stats_db_error)?;
        rows
    };
    let words = {
        let mut statement = tx
            .prepare("SELECT word_id, form, elapsed_ns, passes, capped, timed_out, invalid_shape FROM word WHERE run_id=?1")
            .map_err(stats_db_error)?;
        let rows = statement
            .query_map(params![run_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, u64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })
            .map_err(stats_db_error)?
            .map(|row| {
                let (id, form, elapsed_ns, passes, capped, timed_out, invalid_shape) =
                    row.map_err(stats_db_error)?;
                Ok(RawWord {
                    id,
                    form,
                    elapsed_ns,
                    passes,
                    capped: cache_bool("capped", capped)?,
                    timed_out: cache_bool("timed_out", timed_out)?,
                    invalid_shape: cache_bool("invalid_shape", invalid_shape)?,
                })
            })
            .collect::<Result<Vec<_>, FactsError>>()?;
        rows
    };
    if words.len() as i64 != word_count {
        return Err(FactsError::StatsRunUnavailable(format!(
            "stats cache run declares {word_count} words but owns {} rows",
            words.len()
        )));
    }
    let facts = {
        let mut statement = tx
            .prepare("SELECT word_id, object_id, stratum_id, allomorph_id, direction, attempts, work, outputs, not_applied, no_root, surface_mismatch, uses, self_time_ns FROM fact ORDER BY word_id, object_id, stratum_id, allomorph_id, direction")
            .map_err(stats_db_error)?;
        let rows = statement
            .query_map([], |row| {
                Ok(RawFact {
                    word_id: row.get(0)?,
                    object_id: row.get(1)?,
                    stratum_id: row.get(2)?,
                    allomorph_id: row.get(3)?,
                    direction: row.get(4)?,
                    attempts: row.get(5)?,
                    work: row.get(6)?,
                    outputs: row.get(7)?,
                    not_applied: row.get(8)?,
                    no_root: row.get(9)?,
                    surface_mismatch: row.get(10)?,
                    uses: row.get(11)?,
                    self_time_ns: row.get(12)?,
                })
            })
            .map_err(stats_db_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(stats_db_error)?;
        rows
    };
    tx.commit().map_err(stats_db_error)?;
    drop(connection);

    let mut actual_forms: BTreeSet<String> = BTreeSet::new();
    for word in &words {
        if !actual_forms.insert(word.form.clone()) {
            return Err(FactsError::StatsRunUnavailable(format!(
                "stats cache contains duplicate word {:?}",
                word.form
            )));
        }
    }
    Ok(CacheData {
        schema_version,
        counter_semantics,
        run,
        morphemes,
        strata,
        allomorphs,
        objects,
        words,
        facts,
    })
}

fn read_dimensions(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    id_column: &str,
) -> Result<Vec<RawDimension>, FactsError> {
    // Table and column names are closed constants selected by this module.
    let sql = format!("SELECT {id_column}, key, label FROM {table} ORDER BY {id_column}");
    let mut statement = tx.prepare(&sql).map_err(stats_db_error)?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .map_err(stats_db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(stats_db_error)?;
    Ok(rows)
}

fn cache_bool(field: &'static str, value: i64) -> Result<bool, FactsError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(FactsError::StatsRunUnavailable(format!(
            "cache word has invalid {field} flag {value}"
        ))),
    }
}

fn stats_db_error(error: rusqlite::Error) -> FactsError {
    FactsError::StatsRunUnavailable(format!("read frozen stats cache: {error}"))
}

pub(super) fn refuse_nonempty_wal(cache_path: &Path) -> Result<(), FactsError> {
    let mut wal_name = cache_path.as_os_str().to_os_string();
    wal_name.push("-wal");
    let wal_path = wal_name;
    match std::fs::metadata(&wal_path) {
        Ok(metadata) if metadata.len() > 0 => Err(FactsError::StatsRunUnavailable(format!(
            "frozen stats cache still has unpublished WAL bytes at {}",
            Path::new(&wal_path).display()
        ))),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(FactsError::StatsRunUnavailable(format!(
            "inspect frozen stats WAL {}: {error}",
            Path::new(&wal_path).display()
        ))),
    }
}

pub(super) fn digest_cache(path: &Path) -> Result<(String, u64), FactsError> {
    use sha2::{Digest, Sha256};
    let mut file = File::open(path).map_err(|error| {
        FactsError::StatsRunUnavailable(format!("open stats cache {}: {error}", path.display()))
    })?;
    let bytes = file
        .metadata()
        .map_err(|error| {
            FactsError::StatsRunUnavailable(format!("stat stats cache {}: {error}", path.display()))
        })?
        .len();
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).map_err(|error| {
            FactsError::StatsRunUnavailable(format!("read stats cache {}: {error}", path.display()))
        })?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    let hex = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok((format!("sha256:{hex}"), bytes))
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::super::test_fixtures::{
        fixture_manifest, fixture_run_metadata, manifest_value, GRAMMAR_HASH,
    };
    use super::*;

    #[test]
    fn legacy_frozen_phon_rule_zero_keeps_unwired_support() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("legacy.sqlite");
        let mut cache = pg_stats::StatsCache::open(&path, GRAMMAR_HASH)
            .unwrap()
            .cache;
        let mut manifest = fixture_manifest();
        let run_id = cache
            .flush(
                &fixture_run_metadata(&manifest),
                &[pg_stats::WordRecord {
                    gates: None,
                    form: "kuma".into(),
                    elapsed_ns: 1,
                    work: 0,
                    passes: 1,
                    capped: false,
                    timed_out: false,
                    invalid_shape: false,
                    facts: vec![pg_stats::FactRecord {
                        object_key: "phon-rule".into(),
                        object_kind: pg_stats::ObjectKind::PhonRule,
                        object_label: "Phon rule".into(),
                        identity_quality: pg_stats::IdentityQuality::Authored,
                        stratum: None,
                        allomorph: None,
                        morpheme: None,
                        direction: pg_stats::Direction::Analysis,
                        attempts: 1,
                        work: 1,
                        work_steps: 0,
                        outputs: 0,
                        not_applied: 0,
                        no_root: 0,
                        surface_mismatch: 0,
                        uses: 0,
                        self_time_ns: 0,
                    }],
                }],
            )
            .unwrap();
        cache.checkpoint_and_close().unwrap();
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE run SET counter_semantics=3", [])
            .unwrap();
        manifest.run.id = run_id;
        manifest.cache.counter_semantics_version = 3;
        let run = read_cache(&path, &manifest).unwrap();
        assert_eq!(run.counter_semantics, 3);
        assert_eq!(run.facts.len(), 1);
        assert_eq!(run.facts[0].uses, 0);
        pg_stats::pack::pack(&path).unwrap();
        let packed = read_cache(&path, &manifest).unwrap();
        assert_eq!(packed.counter_semantics, run.counter_semantics);
        assert_eq!(packed.facts.len(), run.facts.len());
        assert_eq!(packed.facts[0].uses, run.facts[0].uses);
        assert_eq!(packed.facts[0].work, run.facts[0].work);
        assert_eq!(packed.facts[0].attempts, run.facts[0].attempts);

        let mut facts = Connection::open_in_memory().unwrap();
        facts.execute_batch(include_str!("../schema.sql")).unwrap();
        let tx = facts.transaction().unwrap();
        crate::stats::insert::insert_catalog(&tx, run.counter_semantics).unwrap();
        let support: String = tx.query_row(
            "SELECT support FROM stats_counter_support WHERE object_kind='phon_rule' AND counter='uses' AND direction='both'",
            [], |row| row.get(0),
        ).unwrap();
        assert_eq!(
            support, "not_wired",
            "a legacy stored zero has no measurement provenance"
        );
    }

    #[test]
    fn frozen_profile_must_match_cache_even_when_no_object_facts_were_written() {
        let temp = tempfile::tempdir().unwrap();
        for schema_version in [
            pg_stats::SCHEMA_VERSION,
            pg_stats::COMPACT_SCHEMA_VERSION,
            pg_stats::WORD_ONLY_SCHEMA_VERSION,
        ] {
            let path = temp.path().join(format!("{schema_version}.sqlite"));
            let word_only = schema_version == pg_stats::WORD_ONLY_SCHEMA_VERSION;
            let open = match schema_version {
                pg_stats::SCHEMA_VERSION => pg_stats::StatsCache::open,
                pg_stats::COMPACT_SCHEMA_VERSION => pg_stats::StatsCache::open_compact,
                _ => pg_stats::StatsCache::open_word_only,
            };
            let mut cache = open(&path, GRAMMAR_HASH).unwrap().cache;
            let mut value = manifest_value();
            let manifest = fixture_manifest();
            let run_id = cache
                .flush(
                    &fixture_run_metadata(&manifest),
                    &[pg_stats::WordRecord {
                        form: manifest.input.words[0].clone(),
                        elapsed_ns: 1,
                        work: 2,
                        passes: 1,
                        capped: false,
                        timed_out: false,
                        invalid_shape: false,
                        gates: None,
                        facts: Vec::new(),
                    }],
                )
                .unwrap();
            cache.checkpoint_and_close().unwrap();
            value["run"]["id"] = run_id.into();
            value["cache"]["schema_version"] = schema_version.into();
            for declared in [None, Some("full"), Some("word-only")] {
                let mut declaration = value.clone();
                if let Some(profile) = declared {
                    declaration["profile"] = profile.into();
                }
                let manifest: Manifest = serde_json::from_value(declaration).unwrap();
                let result = read_cache(&path, &manifest).map(|cache| cache.words.len());
                match (word_only, declared) {
                    (false, None | Some("full")) => assert_eq!(result.unwrap(), 1),
                    (true, Some("word-only")) => {
                        let error = result.unwrap_err();
                        assert!(matches!(error, FactsError::MissingObjectFacts));
                        assert_eq!(error.code(), "missing_object_facts");
                    }
                    _ => assert!(matches!(result, Err(FactsError::StatsRunUnavailable(_)))),
                }
            }

            if word_only {
                value["cache"]["schema_version"] = pg_stats::SCHEMA_VERSION.into();
                let forged = serde_json::from_value(value).unwrap();
                assert!(matches!(
                    read_cache(&path, &forged),
                    Err(FactsError::StatsRunUnavailable(_))
                ));
            }
        }
    }
}
