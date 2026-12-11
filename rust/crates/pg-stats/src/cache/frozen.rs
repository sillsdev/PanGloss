//! Reading a finished run back as a frozen snapshot.

use std::path::Path;

use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::StatsCache;
use crate::error::StatsError;
use crate::model::{FrozenRunSnapshot, FrozenWordSummary};
use crate::schema;

impl StatsCache {
    pub fn read_frozen_run(
        cache_path: &Path,
        expected_run_id: i64,
    ) -> Result<FrozenRunSnapshot, StatsError> {
        let mut conn = crate::pack::open_read(cache_path)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let run_count: i64 = tx.query_row("SELECT COUNT(*) FROM run", [], |row| row.get(0))?;
        if run_count != 1 {
            return Err(StatsError::FrozenRunCount { actual: run_count });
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
        ) = tx
            .query_row(
                "SELECT run_id, schema_version, counter_semantics, build_info, grammar_hash, \
                        engine, options_hash, options_json, word_count, work_cap \
                 FROM run",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, Option<i64>>(9)?,
                    ))
                },
            )
            .optional()?
            .ok_or(StatsError::FrozenRunIdMismatch {
                requested: expected_run_id,
            })?;
        if run_id != expected_run_id {
            return Err(StatsError::FrozenRunIdMismatch {
                requested: expected_run_id,
            });
        }
        if !schema::supported_schema_version(schema_version) {
            return Err(StatsError::SchemaMismatch {
                existing: schema_version,
                requested: schema::SCHEMA_VERSION,
            });
        }
        let Some((_, identity_schema, identity_grammar, identity_engine)) =
            schema::cache_identity(&tx)?
        else {
            return Err(StatsError::CacheIdentityMissing);
        };
        if identity_schema != schema_version {
            return Err(StatsError::SchemaMismatch {
                existing: identity_schema,
                requested: schema_version,
            });
        }
        if identity_grammar != grammar_hash {
            return Err(StatsError::GrammarMismatch {
                existing: identity_grammar,
                requested: grammar_hash,
            });
        }
        if identity_engine.as_deref() != Some(engine.as_str()) {
            return Err(StatsError::EngineMismatch {
                existing: identity_engine.unwrap_or_else(|| "unclaimed".to_string()),
                requested: engine,
            });
        }
        let other_word_owners: i64 = tx.query_row(
            "SELECT COUNT(*) FROM word WHERE run_id <> ?1",
            params![run_id],
            |row| row.get(0),
        )?;
        if other_word_owners != 0 {
            return Err(StatsError::FrozenWordOwnershipMismatch {
                actual: other_word_owners,
            });
        }
        let raw_words = {
            let mut statement = tx.prepare(
                "SELECT form, elapsed_ns, passes, capped, timed_out, invalid_shape \
                 FROM word WHERE run_id = ?1 ORDER BY form",
            )?;
            let rows = statement.query_map(params![run_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        if i64::try_from(raw_words.len()).unwrap_or(i64::MAX) != word_count {
            return Err(StatsError::FrozenWordCountMismatch {
                declared: word_count,
                actual: i64::try_from(raw_words.len()).unwrap_or(i64::MAX),
            });
        }
        let words = raw_words
            .into_iter()
            .map(
                |(form, elapsed_ns, passes, capped, timed_out, invalid_shape)| {
                    Ok(FrozenWordSummary {
                        form,
                        elapsed_ns,
                        passes,
                        capped: read_frozen_bool("capped", capped)?,
                        timed_out: read_frozen_bool("timed_out", timed_out)?,
                        invalid_shape: read_frozen_bool("invalid_shape", invalid_shape)?,
                    })
                },
            )
            .collect::<Result<Vec<_>, StatsError>>()?;
        let word_count =
            u64::try_from(word_count).map_err(|_| StatsError::FrozenWordCountMismatch {
                declared: word_count,
                actual: words.len() as i64,
            })?;
        tx.commit()?;
        drop(conn);
        Ok(FrozenRunSnapshot {
            run_id,
            schema_version,
            counter_semantics,
            build_info,
            grammar_hash,
            engine,
            options_hash,
            options_json,
            word_count,
            work_cap: work_cap.map(crate::WorkCap::from_storage),
            words,
        })
    }
}

fn read_frozen_bool(field: &'static str, value: i64) -> Result<bool, StatsError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(StatsError::InvalidFrozenBoolean { field, value }),
    }
}
