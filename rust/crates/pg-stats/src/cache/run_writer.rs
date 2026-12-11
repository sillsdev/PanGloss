//! The run writer: one uncommitted run, its word accounting and its run-row insert.

use std::num::NonZeroUsize;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::intern::Interner;
use super::open::validate_identity;
use super::reuse::{conflicting_work_cap, work_cap_mismatch};
use super::rows::{write_word, Replaced};
use super::StatsCache;
use crate::error::StatsError;
use crate::model::{RunMetadata, WordRecord};
use crate::schema;
use crate::util::to_i64;
use crate::work_cap::WorkCap;

/// Owns one uncommitted run. Successful completion returns the cache for its next run.
///
/// Any write failure poisons the writer: it cannot commit a partial word. Dropping it closes
/// the connection and rolls back, including on unwinding.
#[must_use = "finish the stats run to commit its words"]
pub struct StatsRunWriter {
    pub(super) cache: StatsCache,
    run_id: i64,
    interner: Interner,
    words: u64,
    elapsed: u64,
    failed: bool,
}

impl StatsRunWriter {
    /// Writes a word immediately; no reference to its facts survives this call.
    pub fn write_word(&mut self, word: &WordRecord) -> Result<(), StatsError> {
        if self.failed {
            return Err(StatsError::RunWriteFailed);
        }
        self.failed = true;
        let replaced = write_word(
            &self.cache.conn,
            self.cache.schema_version,
            &mut self.interner,
            self.run_id,
            word,
        )?;
        (self.words, self.elapsed) = count_word(self.words, self.elapsed, word, replaced)?;
        self.failed = false;
        Ok(())
    }

    pub(super) fn write_chunked(
        &mut self,
        word: &WordRecord,
        run: &RunMetadata,
        chunk: Option<NonZeroUsize>,
    ) -> Result<(), StatsError> {
        if chunk.is_some_and(|size| self.words == size.get() as u64) {
            self.next_run(run)?;
        }
        self.write_word(word)
    }

    fn next_run(&mut self, run: &RunMetadata) -> Result<(), StatsError> {
        finish_run(&self.cache.conn, self.run_id, self.words, self.elapsed)?;
        self.run_id = insert_run(
            &self.cache.conn,
            self.cache.schema_version,
            &self.cache.grammar_hash,
            run,
        )?;
        self.words = 0;
        self.elapsed = 0;
        Ok(())
    }

    /// Commits the entire run, including its final counts. Errors and abandoned writers roll back.
    pub fn finish(self) -> Result<(StatsCache, i64), StatsError> {
        if self.failed {
            return Err(StatsError::RunWriteFailed);
        }
        finish_run(&self.cache.conn, self.run_id, self.words, self.elapsed)?;
        self.cache.conn.execute_batch("COMMIT")?;
        Ok((self.cache, self.run_id))
    }
}

/// Adds `word` to a run's counts. A form the same run already wrote is replaced, not added twice.
pub(super) fn count_word(
    words: u64,
    elapsed: u64,
    word: &WordRecord,
    replaced: Replaced,
) -> Result<(u64, u64), StatsError> {
    let (words, elapsed) = match replaced {
        Replaced::SameRun { elapsed_ns } => (words, elapsed.saturating_sub(elapsed_ns)),
        Replaced::None | Replaced::OtherRun => {
            (checked_counter_add("word_count", words, 1)?, elapsed)
        }
    };
    Ok((
        words,
        checked_counter_add("total_elapsed_ns", elapsed, word.elapsed_ns)?,
    ))
}

fn checked_counter_add(counter: &'static str, left: u64, right: u64) -> Result<u64, StatsError> {
    let sum = left.checked_add(right).ok_or(StatsError::CounterOverflow {
        counter,
        value: u64::MAX,
    })?;
    to_i64(counter, sum)?;
    Ok(sum)
}

pub(super) fn finish_run(
    conn: &Connection,
    run_id: i64,
    words: u64,
    elapsed: u64,
) -> Result<(), StatsError> {
    conn.execute(
        "UPDATE run SET word_count = ?1, total_elapsed_ns = ?2 WHERE run_id = ?3",
        params![
            to_i64("word_count", words)?,
            to_i64("total_elapsed_ns", elapsed)?,
            run_id
        ],
    )?;
    Ok(())
}

pub(super) fn insert_run(
    conn: &Connection,
    schema_version: i64,
    grammar_hash: &str,
    run: &RunMetadata,
) -> Result<i64, StatsError> {
    crate::pack::refuse_packed_writer(conn)?;
    let identity_engine = validate_identity(conn, schema_version, grammar_hash)?;
    if run.grammar_hash != grammar_hash {
        return Err(StatsError::GrammarMismatch {
            existing: grammar_hash.to_string(),
            requested: run.grammar_hash.clone(),
        });
    }

    let incompatible_engine: Option<String> = conn
        .query_row(
            "SELECT engine FROM run WHERE engine <> ?1 LIMIT 1",
            params![&run.engine],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(existing) = incompatible_engine {
        return Err(StatsError::EngineMismatch {
            existing,
            requested: run.engine.clone(),
        });
    }
    if let Some(existing) = identity_engine {
        if existing != run.engine {
            return Err(StatsError::EngineMismatch {
                existing,
                requested: run.engine.clone(),
            });
        }
    } else {
        conn.execute(
            "UPDATE cache_identity SET engine = ?1 WHERE cache_id = 1 AND engine IS NULL",
            params![&run.engine],
        )?;
    }

    let work_cap_storage = run.work_cap.map(WorkCap::to_storage).transpose()?;
    if let Some(requested_storage) = work_cap_storage {
        if let Some(existing_storage) = conflicting_work_cap(conn, requested_storage)? {
            return Err(work_cap_mismatch(
                existing_storage,
                run.work_cap
                    .expect("work_cap_storage is only Some when run.work_cap is Some"),
            ));
        }
    }

    conn.execute(
            "INSERT INTO run (schema_version, counter_semantics, build_info, fwdata_path, grammar_hash, engine, options_hash, options_json, created_utc, word_count, total_elapsed_ns, work_cap)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                schema_version,
                schema::COUNTER_SEMANTICS_VERSION,
                run.build_info,
                run.fwdata_path,
                run.grammar_hash,
                run.engine,
                run.options_hash,
                run.options_json,
                run.created_utc,
                to_i64("word_count", 0)?,
                to_i64("total_elapsed_ns", 0)?,
                work_cap_storage,
            ],
        )?;
    Ok(conn.last_insert_rowid())
}

impl StatsCache {
    /// Writes one run's metadata and every word/fact row it produced, in a single transaction.
    ///
    /// Word rows upsert on `form` (two runs can compute the same word concurrently); fact rows
    /// are replaced as one observation inside the same transaction. Returns the new `run_id`.
    pub fn flush(&mut self, run: &RunMetadata, words: &[WordRecord]) -> Result<i64, StatsError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let run_id = insert_run(&tx, self.schema_version, &self.grammar_hash, run)?;
        let mut interner = Interner::default();
        let mut elapsed = 0u64;
        let mut counted = 0u64;
        for word in words {
            let replaced = write_word(&tx, self.schema_version, &mut interner, run_id, word)?;
            (counted, elapsed) = count_word(counted, elapsed, word, replaced)?;
        }
        finish_run(&tx, run_id, counted, elapsed)?;
        tx.commit()?;
        Ok(run_id)
    }

    /// Starts an owned, atomic run without retaining its word or fact records.
    ///
    /// Dropping the writer rolls back the run. Its interner holds only distinct grammar identities;
    /// SQLite's page cache bounds resident database pages while the transaction journal is on disk.
    pub fn into_run(self, run: &RunMetadata) -> Result<StatsRunWriter, StatsError> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        self.start_run(run)
    }

    pub(super) fn start_run(self, run: &RunMetadata) -> Result<StatsRunWriter, StatsError> {
        let run_id = insert_run(&self.conn, self.schema_version, &self.grammar_hash, run)?;
        self.conn.set_prepared_statement_cache_capacity(32);
        Ok(StatsRunWriter {
            cache: self,
            run_id,
            interner: Interner::default(),
            words: 0,
            elapsed: 0,
            failed: false,
        })
    }
}
