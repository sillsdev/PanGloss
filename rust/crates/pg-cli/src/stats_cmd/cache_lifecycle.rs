//! `BatchStatsCache` lifecycle: preparing, committing, packing, and validating reusable and frozen caches.
use super::*;

pub(crate) struct BatchStatsCache {
    pub(super) writer: Option<pg_stats::cache::staged::BatchWriter>,
    pub(super) write_notices: pg_stats::cache::staged::WriteNotices,
    pub(super) notice_directory: std::path::PathBuf,
    pub(super) analyzed: usize,
    pub(super) elapsed_ns: u128,
    pub(super) profile: StatsProfile,
    pub(super) prune_totals: Option<pg_rules::stats::PruneCounters>,
    pub(super) observations: Vec<pg_stats::FrozenWordSummary>,
    pub(super) grammar_hash: String,
    pub(super) existing_words: HashSet<String>,
    pub(super) skipped: usize,
    pub(super) warnings: u64,
    pub(super) options: StatsOptionsRecord,
    pub(super) mode: BatchStatsCacheMode,
    pub(super) pack: bool,
}

pub(super) enum BatchStatsCacheMode {
    Reusable {
        cache_path: PathBuf,
    },
    Frozen {
        cache_path: PathBuf,
        input_words: Vec<String>,
    },
}

impl BatchStatsCache {
    pub(crate) fn pack_on_finish(&mut self) {
        self.pack = true;
    }

    pub(crate) fn contains(&self, word: &str) -> bool {
        self.existing_words.contains(word)
    }

    pub(crate) fn existing_words(&self) -> &HashSet<String> {
        &self.existing_words
    }

    pub(crate) fn record(&mut self, word: BatchStatsWord) -> Result<(), String> {
        if self.contains(&word.record.form) {
            return Ok(());
        }
        self.analyzed += 1;
        self.warnings += word.warnings;
        self.elapsed_ns += u128::from(word.record.elapsed_ns);
        if let (Some(total), Some(prunes)) = (&mut self.prune_totals, word.prunes) {
            total.accumulate(&prunes);
        }
        if matches!(self.mode, BatchStatsCacheMode::Frozen { .. }) {
            self.observations.push(pg_stats::FrozenWordSummary {
                form: word.record.form.clone(),
                elapsed_ns: word.record.elapsed_ns,
                passes: word.record.passes,
                capped: word.record.capped,
                timed_out: word.record.timed_out,
                invalid_shape: word.record.invalid_shape,
            });
        }
        self.writer
            .as_mut()
            .expect("active stats writer")
            .write_word(word.record)
            .map_err(|e| e.to_string())
    }

    pub(super) fn finish_writing(&mut self) -> Result<(pg_stats::StatsCache, i64), String> {
        let finished = self.writer.take().expect("active stats writer").finish();
        for line in self.write_notices.lines(&self.notice_directory) {
            eprintln!("{line}");
        }
        let (cache, run_id) = finished.map_err(|error| error.to_string())?;
        let elapsed = Duration::from_nanos(self.elapsed_ns.min(u128::from(u64::MAX)) as u64);
        println!(
            "stats: analyzed={} skipped={} summed_word_ms={:.3}",
            self.analyzed,
            self.skipped,
            elapsed.as_secs_f64() * 1e3
        );
        if self.warnings > 0 {
            println!(
                "stats: warnings={} (words whose counters or facts could not be recorded in full)",
                self.warnings
            );
        }
        Ok((cache, run_id))
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_batch_stats_hc(
    grammar_path: &str,
    grammar_hash: &str,
    words: &[String],
    work_cap: WorkCap,
    word_mem_cap: Option<usize>,
    word_timeout_ms: Option<u64>,
    guess: bool,
    refuse_listed_stem_guesses: bool,
    always_enforce_final_templates: bool,
    cache_override: Option<&str>,
    compact: bool,
    profile: StatsProfile,
    word_search: WordOnlySearchOptions,
) -> Result<BatchStatsCache, String> {
    prepare_batch_stats_hc_inner(
        grammar_path,
        grammar_hash,
        words,
        work_cap,
        word_mem_cap,
        word_timeout_ms,
        guess,
        refuse_listed_stem_guesses,
        always_enforce_final_templates,
        cache_override,
        false,
        compact,
        profile,
        word_search,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_frozen_batch_stats_hc(
    grammar_path: &str,
    words: &[String],
    work_cap: WorkCap,
    word_mem_cap: Option<usize>,
    word_timeout_ms: Option<u64>,
    guess: bool,
    refuse_listed_stem_guesses: bool,
    always_enforce_final_templates: bool,
    cache_path: &str,
    grammar_hash: &str,
    compact: bool,
    profile: StatsProfile,
    word_search: WordOnlySearchOptions,
) -> Result<BatchStatsCache, String> {
    prepare_batch_stats_hc_inner(
        grammar_path,
        grammar_hash,
        words,
        work_cap,
        word_mem_cap,
        word_timeout_ms,
        guess,
        refuse_listed_stem_guesses,
        always_enforce_final_templates,
        Some(cache_path),
        true,
        compact,
        profile,
        word_search,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_batch_stats_hc_inner(
    grammar_path: &str,
    grammar_hash: &str,
    words: &[String],
    work_cap: WorkCap,
    word_mem_cap: Option<usize>,
    word_timeout_ms: Option<u64>,
    guess: bool,
    refuse_listed_stem_guesses: bool,
    always_enforce_final_templates: bool,
    cache_override: Option<&str>,
    frozen: bool,
    compact: bool,
    profile: StatsProfile,
    word_search: WordOnlySearchOptions,
) -> Result<BatchStatsCache, String> {
    if frozen {
        let mut seen = HashSet::with_capacity(words.len());
        if words.iter().any(|word| !seen.insert(word.as_str())) {
            return Err(
                "stats manifest: duplicate word forms would overwrite rows in the stats cache"
                    .into(),
            );
        }
    }
    let cache_path = resolve_cache_path(grammar_path, cache_override, profile)?;
    if frozen {
        refuse_nonempty_frozen_cache(&cache_path)?;
    }
    if profile == StatsProfile::WordOnly && compact {
        return Err(crate::cli_error::usage(
            "--stats-compact requires full stats",
        ));
    }
    let wait_notice: pg_stats::cache::staged::WaitNotifier = {
        let cache_path = cache_path.clone();
        std::sync::Arc::new(move || {
            eprintln!(
                "stats: waiting for the cache write lock at {}",
                cache_path.display()
            );
        })
    };
    let outcome =
        pg_stats::StatsCache::open_batch(&cache_path, grammar_hash, profile, compact, &mut || {
            wait_notice()
        })
        .map_err(|e| e.to_string())?;
    if frozen && outcome.wiped {
        return Err(format!(
            "stats manifest requires an initially empty cache: {}",
            cache_path.display()
        ));
    }
    if outcome.wiped {
        println!(
            "stats: cache wiped (grammar changed): {}",
            cache_path.display()
        );
    }
    refuse_if_cache_engine_differs(&outcome.cache, "hc", &cache_path)?;
    let check_run = {
        let cache_path = cache_path.clone();
        move |conn: &rusqlite::Connection| {
            refuse_if_final_template_policy_differs(
                conn,
                &cache_path,
                always_enforce_final_templates,
            )
            .and_then(|()| refuse_if_search_budget_semantics_differ(conn, &cache_path))
            .map_err(pg_stats::StatsError::IncompatibleRunOptions)
        }
    };
    check_run(outcome.cache.connection()).map_err(|e| e.to_string())?;
    outcome
        .cache
        .refuse_if_work_cap_differs(work_cap)
        .map_err(|e| e.to_string())?;

    let options = StatsOptionsRecord {
        engine: "hc",
        work_cap,
        word_mem_cap,
        search_budget_semantics: SEARCH_BUDGET_SEMANTICS,
        word_timeout_ms,
        guess,
        refuse_listed_stem_guesses,
        always_enforce_final_templates,
        word_only_search: (profile == StatsProfile::WordOnly).then_some(word_search),
    };
    let identity = stats_options_identity(&options)?;
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    let existing = outcome
        .cache
        .reusable_words(&refs, &identity.hash)
        .map_err(|e| e.to_string())?;
    let skipped = words
        .iter()
        .filter(|word| existing.contains(word.as_str()))
        .count();
    if frozen && !existing.is_empty() {
        return Err(format!(
            "stats manifest requires an initially empty cache: {}",
            cache_path.display()
        ));
    }

    let run = stats_run_metadata(grammar_path, grammar_hash, &options)?;
    let chunk = if frozen {
        None
    } else {
        std::num::NonZeroUsize::new(STATS_FLUSH_BATCH)
    };
    #[cfg(not(test))]
    let writer = pg_stats::cache::staged::BatchWriter::new_supervised;
    #[cfg(test)]
    let writer = pg_stats::cache::staged::BatchWriter::new_notifying;
    let writer = writer(outcome.cache, run, chunk, check_run, Some(wait_notice))
        .map_err(|e| e.to_string())?;
    let write_notices = writer.notices();
    let notice_directory = cache_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();

    Ok(BatchStatsCache {
        writer: Some(writer),
        write_notices,
        notice_directory,
        analyzed: 0,
        elapsed_ns: 0,
        profile,
        prune_totals: (profile == StatsProfile::Full).then(pg_rules::stats::PruneCounters::default),
        observations: Vec::new(),
        grammar_hash: grammar_hash.to_string(),
        existing_words: existing,
        skipped,
        warnings: 0,
        options,
        pack: false,
        mode: if frozen {
            BatchStatsCacheMode::Frozen {
                cache_path,
                input_words: words.to_vec(),
            }
        } else {
            BatchStatsCacheMode::Reusable { cache_path }
        },
    })
}

pub(super) fn refuse_nonempty_frozen_cache(cache_path: &Path) -> Result<(), String> {
    match std::fs::metadata(cache_path) {
        Ok(metadata) if metadata.is_file() && metadata.len() == 0 => Ok(()),
        Ok(_) => Err(format!(
            "stats manifest requires an initially empty cache: {}",
            cache_path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "inspect frozen stats cache {}: {error}",
            cache_path.display()
        )),
    }
}

pub(crate) fn finish_batch_stats_hc(
    mut prepared: BatchStatsCache,
) -> Result<Option<pg_rules::stats::PruneCounters>, String> {
    if matches!(prepared.mode, BatchStatsCacheMode::Frozen { .. }) {
        return Err("frozen stats cache requires the manifest finalizer".into());
    }
    let (mut cache, _) = prepared.finish_writing()?;
    report_retention(cache.enforce_cap(pg_stats::cache::DEFAULT_MAX_BYTES));
    let prune_totals = prepared.prune_totals;
    if prepared.pack {
        let BatchStatsCacheMode::Reusable { cache_path } = prepared.mode else {
            return Err("frozen stats cache requires the manifest finalizer".into());
        };
        if let Some(warning) = pack_committed_cache(cache, &cache_path) {
            eprintln!("warning: {warning}");
        }
    }
    if let Some(counters) = prune_totals {
        println!("{}", final_template_stats_line(counters));
    }
    Ok(prune_totals)
}

/// The batch's words are already committed, so a failed retention pass is a warning and the cache stays valid.
pub(super) fn report_retention(outcome: Result<pg_stats::cache::Eviction, pg_stats::StatsError>) {
    match outcome {
        Ok(eviction) if eviction.is_notable() => eprintln!("stats: {eviction}"),
        Ok(_) => {}
        Err(error) => eprintln!("warning: stats cache retention failed: {error}"),
    }
}

/// Packs a reusable cache whose words are already committed. A reader holding the cache can keep the checkpoint or the pack from finishing; the run still succeeded, so that is a warning and the cache stays unpacked but valid.
pub(super) fn pack_committed_cache(
    cache: pg_stats::StatsCache,
    cache_path: &Path,
) -> Option<String> {
    if let Err(error) = cache.checkpoint_and_close() {
        return Some(format!(
            "--cache-pack skipped, the run's words are committed and the cache is valid but unpacked: {error}"
        ));
    }
    pg_stats::pack::pack(cache_path).err().map(|error| {
        format!(
            "--cache-pack did not finish, the run's words are committed and the cache is valid: {error}"
        )
    })
}

pub(crate) fn finish_frozen_batch_stats_hc(
    mut prepared: BatchStatsCache,
    manifest_path: &Path,
    source: crate::stats_manifest::SourceIdentity,
    batch: crate::stats_manifest::BatchOptions,
) -> Result<Option<pg_rules::stats::PruneCounters>, String> {
    let BatchStatsCacheMode::Frozen { input_words, .. } = &prepared.mode else {
        return Err("stats manifest requires a frozen stats cache".into());
    };
    if prepared.skipped != 0 || !prepared.existing_words.is_empty() {
        return Err("stats manifest requires an initially empty cache".into());
    }
    let completion = frozen_completion(input_words, &prepared.observations)?;
    let input = crate::stats_manifest::input_identity(input_words)?;
    let (cache, run_id) = prepared.finish_writing()?;
    let BatchStatsCache {
        grammar_hash,
        options,
        mode,
        pack,
        profile,
        prune_totals,
        ..
    } = prepared;
    let BatchStatsCacheMode::Frozen { cache_path, .. } = mode else {
        unreachable!("frozen mode checked before committing");
    };
    let options_identity = stats_options_identity(&options)?;
    cache
        .checkpoint_and_close()
        .map_err(|error| format!("close frozen stats cache: {error}"))?;

    if pack {
        pg_stats::pack::pack(&cache_path).map_err(|e| e.to_string())?;
    }
    let cache_snapshot = pg_stats::StatsCache::read_frozen_run(&cache_path, run_id)
        .map_err(|error| format!("inspect frozen stats cache: {error}"))?;
    if StatsProfile::from_schema_version(cache_snapshot.schema_version)
        .map_err(|e| e.to_string())?
        != profile
    {
        return Err("frozen stats cache profile differs from the requested collection".into());
    }
    validate_frozen_cache(
        &cache_snapshot,
        run_id,
        &grammar_hash,
        &options_identity.hash,
        &options_identity.json,
        &completion,
    )?;
    refuse_uncheckpointed_wal(&cache_path)?;
    let (cache_sha256, cache_bytes) = hash_cache_file(&cache_path)?;
    let manifest = crate::stats_manifest::StatsRunManifest {
        schema: crate::stats_manifest::SCHEMA,
        schema_version: crate::stats_manifest::SCHEMA_VERSION,
        profile: (profile == StatsProfile::WordOnly).then_some(profile),
        source,
        compiler: crate::stats_manifest::CompilerIdentity {
            version: env!("CARGO_PKG_VERSION"),
            build_identity: crate::build_info::comparable_build(),
        },
        cache: crate::stats_manifest::CacheIdentity {
            sha256: cache_sha256,
            bytes: cache_bytes,
            schema_version: cache_snapshot.schema_version,
            counter_semantics_version: cache_snapshot.counter_semantics,
        },
        run: crate::stats_manifest::RunIdentity {
            id: cache_snapshot.run_id,
            engine: cache_snapshot.engine,
            grammar_hash: cache_snapshot.grammar_hash,
            options_hash: cache_snapshot.options_hash,
            options_json: cache_snapshot.options_json,
        },
        batch,
        input,
        completion,
    };
    let published = crate::stats_manifest::publish_noclobber(manifest_path, &manifest)?;
    eprintln!(
        "stats manifest: published {} ({} bytes, sha256={})",
        published.path.display(),
        published.bytes,
        published.sha256
    );
    if let Some(counters) = prune_totals {
        println!("{}", final_template_stats_line(counters));
    }
    Ok(prune_totals)
}

pub(super) fn hash_cache_file(path: &Path) -> Result<(String, u64), String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("read frozen stats cache: {e}"))?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|e| format!("read frozen stats cache: {e}"))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        bytes += count as u64;
    }
    Ok((format!("sha256:{:x}", hash.finalize()), bytes))
}

pub(super) fn frozen_completion(
    expected: &[String],
    observations: &[pg_stats::FrozenWordSummary],
) -> Result<crate::stats_manifest::CompletionCensus, String> {
    if observations.len() != expected.len() {
        return Err(format!(
            "stats manifest missing stats record: expected {} words, received {}",
            expected.len(),
            observations.len()
        ));
    }
    let mut complete = 0;
    let mut incomplete = 0;
    let mut invalid_shape = 0;
    let mut words = Vec::with_capacity(expected.len());
    for (index, (form, observation)) in expected.iter().zip(observations).enumerate() {
        if observation.form != *form {
            return Err(format!(
                "stats manifest word order mismatch at index {index}: expected {form:?}, found {:?}",
                observation.form
            ));
        }
        let status = if observation.invalid_shape {
            invalid_shape += 1;
            "invalid_shape"
        } else if observation.capped || observation.timed_out {
            incomplete += 1;
            "incomplete"
        } else {
            complete += 1;
            "complete"
        };
        words.push(crate::stats_manifest::WordCompletion {
            index,
            form: form.clone(),
            status,
            capped: observation.capped,
            timed_out: observation.timed_out,
            invalid_shape: observation.invalid_shape,
        });
    }
    Ok(crate::stats_manifest::CompletionCensus {
        requested: expected.len(),
        complete,
        incomplete,
        invalid_shape,
        missing: 0,
        words,
    })
}

pub(super) fn validate_frozen_cache(
    snapshot: &pg_stats::FrozenRunSnapshot,
    run_id: i64,
    grammar_hash: &str,
    options_hash: &str,
    options_json: &str,
    completion: &crate::stats_manifest::CompletionCensus,
) -> Result<(), String> {
    if snapshot.run_id != run_id
        || !pg_stats::supported_schema_version(snapshot.schema_version)
        || snapshot.counter_semantics != pg_stats::COUNTER_SEMANTICS_VERSION
        || snapshot.grammar_hash != grammar_hash
        || snapshot.engine != "hc"
        || snapshot.options_hash != options_hash
        || snapshot.options_json != options_json
        || snapshot.word_count as usize != completion.requested
        || snapshot.words.len() != completion.requested
    {
        return Err(
            "frozen stats cache run identity does not match the requested measurement".into(),
        );
    }
    let expected: HashMap<&str, &crate::stats_manifest::WordCompletion> = completion
        .words
        .iter()
        .map(|word| (word.form.as_str(), word))
        .collect();
    for word in &snapshot.words {
        let Some(expected) = expected.get(word.form.as_str()) else {
            return Err(format!(
                "frozen stats cache contains an unexpected word {:?}",
                word.form
            ));
        };
        if word.capped != expected.capped
            || word.timed_out != expected.timed_out
            || word.invalid_shape != expected.invalid_shape
        {
            return Err(format!(
                "frozen stats cache completion flags differ for {:?}",
                word.form
            ));
        }
    }
    Ok(())
}

pub(super) fn refuse_uncheckpointed_wal(cache_path: &Path) -> Result<(), String> {
    let mut wal_name = cache_path.as_os_str().to_os_string();
    wal_name.push("-wal");
    let wal_path = PathBuf::from(wal_name);
    match std::fs::metadata(&wal_path) {
        Ok(metadata) if metadata.len() != 0 => Err(format!(
            "frozen stats cache still has unpublished WAL bytes at {}",
            wal_path.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "inspect frozen stats WAL {}: {error}",
            wal_path.display()
        )),
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn run_batch_stats_hc(
    grammar_path: &str,
    words: &[String],
    stats_words: Vec<BatchStatsWord>,
    work_cap: WorkCap,
    word_timeout_ms: Option<u64>,
    guess: bool,
    always_enforce_final_templates: bool,
    cache_override: Option<&str>,
) -> Result<pg_rules::stats::PruneCounters, String> {
    let xml = std::fs::read(grammar_path).map_err(|e| format!("read {grammar_path}: {e}"))?;
    let mut prepared = prepare_batch_stats_hc(
        grammar_path,
        &sha256_hex(&xml),
        words,
        work_cap,
        Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES),
        word_timeout_ms,
        guess,
        false,
        always_enforce_final_templates,
        cache_override,
        false,
        StatsProfile::Full,
        WordOnlySearchOptions::default(),
    )?;
    for word in stats_words {
        prepared.record(word)?;
    }
    Ok(finish_batch_stats_hc(prepared)?.expect("full profile measures prune counters"))
}
