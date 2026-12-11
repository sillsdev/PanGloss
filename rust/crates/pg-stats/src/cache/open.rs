//! Opening a cache: identity validation, wipe on mismatch, profile refusal and checkpointed close.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};

use super::staged;
use super::{OpenOutcome, StatsCache};
use crate::error::StatsError;
use crate::schema;

/// Checks a handle against the identity visible inside its current transaction.
pub(super) fn validate_identity(
    conn: &Connection,
    schema_version: i64,
    grammar_hash: &str,
) -> Result<Option<String>, StatsError> {
    let (_, version, hash, engine) =
        schema::cache_identity(conn)?.ok_or(StatsError::CacheIdentityMissing)?;
    if version != schema_version {
        return Err(StatsError::SchemaMismatch {
            existing: version,
            requested: schema_version,
        });
    }
    if hash != grammar_hash {
        return Err(StatsError::GrammarMismatch {
            existing: hash,
            requested: grammar_hash.to_string(),
        });
    }
    Ok(engine)
}

fn refuse_profile_change(existing_version: i64, requested_version: i64) -> Result<(), StatsError> {
    let requested = schema::StatsProfile::from_schema_version(requested_version)?;
    let existing = match schema::StatsProfile::including_legacy(existing_version) {
        Ok(profile) => profile,
        // Full writers historically recreate incompatible cache versions.
        Err(StatsError::UnknownSchemaVersion(_)) => {
            if requested == schema::StatsProfile::Full {
                return Ok(());
            }
            return Err(StatsError::SchemaMismatch {
                existing: existing_version,
                requested: requested_version,
            });
        }
        Err(error) => return Err(error),
    };
    if existing != requested {
        return Err(StatsError::ProfileMismatch {
            existing,
            requested,
        });
    }
    Ok(())
}

impl StatsCache {
    /// Opens (creating if absent) the cache at `cache_path` for the given grammar hash.
    ///
    /// Refuses a different collection profile. Within the profile, grammar or schema mismatches
    /// wipe and recreate the cache.
    /// `cache_path` may be `crate::path::default_cache_path`'s result or a caller-supplied
    /// override; this function does not care which.
    pub fn open(cache_path: &Path, grammar_hash: &str) -> Result<OpenOutcome, StatsError> {
        Self::open_with_version(cache_path, grammar_hash, schema::SCHEMA_VERSION)
    }

    /// Opens compact storage for the full collection profile, wiping a non-compact full cache.
    pub fn open_compact(cache_path: &Path, grammar_hash: &str) -> Result<OpenOutcome, StatsError> {
        Self::open_with_version(cache_path, grammar_hash, schema::COMPACT_SCHEMA_VERSION)
    }

    /// Opens a cache for word measurements. Each collection profile requires its own cache path.
    pub fn open_word_only(
        cache_path: &Path,
        grammar_hash: &str,
    ) -> Result<OpenOutcome, StatsError> {
        Self::open_with_version(cache_path, grammar_hash, schema::WORD_ONLY_SCHEMA_VERSION)
    }

    /// Opens a batch cache, waiting for a publisher that already holds the SQLite write lock;
    /// `on_wait` is called once when the wait begins.
    pub fn open_batch(
        cache_path: &Path,
        grammar_hash: &str,
        profile: schema::StatsProfile,
        compact: bool,
        on_wait: &mut dyn FnMut(),
    ) -> Result<OpenOutcome, StatsError> {
        let version = match (profile, compact) {
            (schema::StatsProfile::Full, false) => schema::SCHEMA_VERSION,
            (schema::StatsProfile::Full, true) => schema::COMPACT_SCHEMA_VERSION,
            (schema::StatsProfile::WordOnly, false) => schema::WORD_ONLY_SCHEMA_VERSION,
            (schema::StatsProfile::WordOnly, true) => {
                return Err(StatsError::WordOnlyFactsUnavailable)
            }
        };
        staged::retry_busy(on_wait, None, || {
            Self::open_with_timeout(cache_path, grammar_hash, version, staged::BUSY_TIMEOUT)
        })
    }

    pub(super) fn open_with_version(
        cache_path: &Path,
        grammar_hash: &str,
        version: i64,
    ) -> Result<OpenOutcome, StatsError> {
        Self::open_with_timeout(cache_path, grammar_hash, version, Duration::from_secs(5))
    }

    fn open_with_timeout(
        cache_path: &Path,
        grammar_hash: &str,
        version: i64,
        timeout: Duration,
    ) -> Result<OpenOutcome, StatsError> {
        if let Some(parent) = cache_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(cache_path)?;
        conn.busy_timeout(timeout)?;
        if crate::pack::is_packed(&conn)? {
            if let Some((_, stored_version, _, _)) = schema::cache_identity(&conn)? {
                refuse_profile_change(stored_version, version)?;
            }
            if let Some(run_version) = schema::legacy_run_version(&conn)? {
                refuse_profile_change(run_version, version)?;
            }
            crate::pack::unpack_on(&mut conn)?;
        }
        let outcome = Self::open_on_version(conn, grammar_hash, version)?;
        let mode: String =
            outcome
                .cache
                .conn
                .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(StatsError::PackedCache(format!(
                "stats cache could not enter WAL journal mode (got {mode})"
            )));
        }
        Ok(outcome)
    }

    /// Opens an in-memory cache. Test-only: a real cache is always file-backed so it survives
    /// across `batch --stats` invocations.
    #[cfg(test)]
    pub(crate) fn open_in_memory(grammar_hash: &str) -> Result<OpenOutcome, StatsError> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(Duration::from_secs(5))?;
        Self::open_on(conn, grammar_hash)
    }

    #[cfg(test)]
    fn open_on(conn: Connection, grammar_hash: &str) -> Result<OpenOutcome, StatsError> {
        Self::open_on_version(conn, grammar_hash, schema::SCHEMA_VERSION)
    }

    pub(super) fn open_on_version(
        mut conn: Connection,
        grammar_hash: &str,
        version: i64,
    ) -> Result<OpenOutcome, StatsError> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::pack::refuse_packed_writer(&tx)?;
        let identity = schema::cache_identity(&tx)?;
        let run_table_exists = schema::has_run_table(&tx)?;
        let wiped = match identity {
            None if !run_table_exists => {
                if version == schema::SCHEMA_VERSION {
                    schema::create(&tx, Some(grammar_hash))?;
                } else {
                    schema::create_version(&tx, Some(grammar_hash), version)?;
                };
                false
            }
            None => {
                if let Some(run_version) = schema::legacy_run_version(&tx)? {
                    refuse_profile_change(run_version, version)?;
                }
                if version == schema::SCHEMA_VERSION {
                    schema::wipe_and_recreate(&tx, grammar_hash)?;
                } else {
                    schema::wipe_and_recreate_version(&tx, grammar_hash, version)?;
                }
                true
            }
            Some((_, stored_schema_version, stored_grammar_hash, _)) => {
                refuse_profile_change(stored_schema_version, version)?;
                let latest = schema::latest_run_signature(&tx)?;
                if let Some((run_version, _)) = &latest {
                    refuse_profile_change(*run_version, version)?;
                }
                let run_mismatch = latest.is_some_and(|(run_version, hash)| {
                    run_version != version || hash != grammar_hash
                });
                if !run_table_exists
                    || stored_schema_version != version
                    || stored_grammar_hash != grammar_hash
                    || run_mismatch
                {
                    if version == schema::SCHEMA_VERSION {
                        schema::wipe_and_recreate(&tx, grammar_hash)?;
                    } else {
                        schema::wipe_and_recreate_version(&tx, grammar_hash, version)?;
                    }
                    true
                } else {
                    false
                }
            }
        };
        tx.commit()?;
        Ok(OpenOutcome {
            cache: StatsCache {
                conn,
                grammar_hash: grammar_hash.to_string(),
                schema_version: version,
            },
            wiped,
        })
    }

    /// Direct access to the underlying connection, for `crate::report`'s read queries.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub(super) fn with_identity<T>(
        &self,
        behavior: TransactionBehavior,
        action: impl FnOnce(&Connection) -> Result<T, StatsError>,
    ) -> Result<T, StatsError> {
        let checked = |conn: &Connection| {
            validate_identity(conn, self.schema_version, &self.grammar_hash)?;
            action(conn)
        };
        if !self.conn.is_autocommit() {
            return checked(&self.conn);
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, behavior)?;
        let result = checked(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn checkpoint_and_close(self) -> Result<(), StatsError> {
        let Self { conn, .. } = self;
        // A reader's snapshot must not fail a batch whose words are already committed.
        conn.busy_timeout(Duration::from_secs(5))?;
        let (busy, log_frames, checkpointed_frames) =
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        if busy != 0 || log_frames > 0 || (log_frames >= 0 && checkpointed_frames != log_frames) {
            return Err(StatsError::CheckpointIncomplete {
                busy,
                log_frames,
                checkpointed_frames,
            });
        }
        conn.close().map_err(|(_, error)| error.into())
    }
}
