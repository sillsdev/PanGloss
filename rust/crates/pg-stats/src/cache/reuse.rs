//! Which stored words and work caps a new run may reuse or must refuse.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use super::StatsCache;
use crate::error::StatsError;
use crate::schema;
use crate::work_cap::WorkCap;

impl StatsCache {
    /// Which of `forms` already have a `word` row, so a caller can skip recomputing them.
    pub fn existing_words(&self, forms: &[&str]) -> Result<HashSet<String>, StatsError> {
        self.with_identity(TransactionBehavior::Deferred, |conn| {
            if forms.is_empty() {
                return Ok(HashSet::new());
            }
            let placeholders = vec!["?"; forms.len()].join(",");
            let sql = format!("SELECT form FROM word WHERE form IN ({placeholders})");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(rusqlite::params_from_iter(forms.iter()), |row| {
                row.get::<_, String>(0)
            })?;
            rows.collect::<Result<HashSet<_>, _>>().map_err(Into::into)
        })
    }

    /// Which requested words are still reusable under the owning run's measurement identity.
    ///
    /// A cache can accumulate words measured under different options. Reuse is therefore decided
    /// per word by joining its current owner run, never by comparing against a cache-global latest
    /// run. Reuse requires matching schema, options and counter semantics. Full HC measurements
    /// additionally require feature-gate coverage.
    pub fn reusable_words(
        &self,
        forms: &[&str],
        options_hash: &str,
    ) -> Result<HashSet<String>, StatsError> {
        self.with_identity(TransactionBehavior::Deferred, |conn| {
            const QUERY_FORM_LIMIT: usize = 500;
            let mut reusable = HashSet::new();
            for chunk in forms.chunks(QUERY_FORM_LIMIT) {
                let placeholders = vec!["?"; chunk.len()].join(",");
                let sql = format!(
                    "SELECT w.form FROM word AS w \
                     JOIN run AS r ON r.run_id = w.run_id \
                     WHERE w.form IN ({placeholders}) \
                       AND r.schema_version = ? \
                       AND r.options_hash = ? \
                       AND r.counter_semantics = ? \
                       AND (r.schema_version = {} OR r.engine <> 'hc' OR w.gates_measured = 1)",
                    schema::WORD_ONLY_SCHEMA_VERSION
                );
                let mut values = chunk
                    .iter()
                    .map(|form| rusqlite::types::Value::Text((*form).to_string()))
                    .collect::<Vec<_>>();
                values.push(rusqlite::types::Value::Integer(self.schema_version));
                values.push(rusqlite::types::Value::Text(options_hash.to_string()));
                values.push(rusqlite::types::Value::Integer(
                    schema::COUNTER_SEMANTICS_VERSION,
                ));
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |row| {
                    row.get::<_, String>(0)
                })?;
                reusable.extend(rows.collect::<Result<HashSet<_>, _>>()?);
            }
            Ok(reusable)
        })
    }

    /// Errors when this cache already holds a run recorded under a work cap other than
    /// `requested`. Unlike engine or grammar hash, an absent recorded work cap imposes no
    /// constraint by itself (a run that recorded none, e.g. `foma`, cannot conflict with anything)
    /// -- only two differing recorded values conflict. Call this before deciding which words to
    /// skip (`existing_words`): a cache hit produced under a different cap is not interchangeable
    /// with one produced under `requested`, since a word that hit the old cap might complete under
    /// a larger one, or vice versa.
    pub fn refuse_if_work_cap_differs(&self, requested: WorkCap) -> Result<(), StatsError> {
        let requested_storage = requested.to_storage()?;
        match conflicting_work_cap(&self.conn, requested_storage)? {
            Some(existing_storage) => Err(work_cap_mismatch(existing_storage, requested)),
            None => Ok(()),
        }
    }
}

/// The stored work cap of any run in `run` that differs from `requested_storage`, if any.
pub(super) fn conflicting_work_cap(
    conn: &Connection,
    requested_storage: i64,
) -> Result<Option<i64>, StatsError> {
    conn.query_row(
        "SELECT work_cap FROM run WHERE work_cap IS NOT NULL AND work_cap <> ?1 LIMIT 1",
        params![requested_storage],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

pub(super) fn work_cap_mismatch(existing_storage: i64, requested: WorkCap) -> StatsError {
    StatsError::WorkCapMismatch {
        existing: WorkCap::from_storage(existing_storage).to_string(),
        requested: requested.to_string(),
    }
}
