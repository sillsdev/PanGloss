//! Retention: a hard byte cap on a reusable cache, enforced oldest run first.

use super::StatsCache;
use crate::error::StatsError;
use crate::schema;
use rusqlite::Connection;

/// Default hard cap on a reusable cache's live bytes: 512 MiB, about 25,000 words of a full cache.
pub const DEFAULT_MAX_BYTES: u64 = 512 * 1024 * 1024;

/// What one retention pass did. `evicted_runs == 0` means the cache was already within its cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Eviction {
    pub max_bytes: u64,
    pub bytes_before: u64,
    pub bytes_after: u64,
    pub evicted_runs: u64,
    pub evicted_words: u64,
    /// The newest run alone exceeds the cap; it is kept and the cap is not met.
    pub newest_run_exceeds_cap: bool,
}

impl Eviction {
    /// True when the pass changed the cache or could not meet the cap.
    pub fn is_notable(&self) -> bool {
        self.evicted_runs > 0 || self.newest_run_exceeds_cap
    }
}

impl std::fmt::Display for Eviction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "cache cap {} bytes: evicted {} oldest runs ({} words), {} -> {} bytes",
            self.max_bytes,
            self.evicted_runs,
            self.evicted_words,
            self.bytes_before,
            self.bytes_after
        )?;
        if self.newest_run_exceeds_cap {
            write!(
                f,
                "; the newest run alone exceeds the cap and was kept, so the cap is not met"
            )?;
        }
        Ok(())
    }
}

/// Bytes the database actually uses: allocated pages minus the free list.
fn live_bytes(conn: &Connection) -> Result<u64, StatsError> {
    let pragma = |name: &str| -> Result<u64, StatsError> {
        let value: i64 = conn.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))?;
        Ok(u64::try_from(value).unwrap_or(0))
    };
    let pages = pragma("page_count")?.saturating_sub(pragma("freelist_count")?);
    Ok(pages * pragma("page_size")?)
}

impl StatsCache {
    /// Evicts whole runs oldest first until live bytes fit `max_bytes`, then vacuums; never the newest run.
    pub fn enforce_cap(&mut self, max_bytes: u64) -> Result<Eviction, StatsError> {
        crate::pack::refuse_packed_writer(&self.conn)?;
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let outcome = self.evict_oldest(max_bytes);
        match outcome {
            Ok(mut eviction) => {
                self.conn.execute_batch("COMMIT")?;
                if eviction.evicted_runs > 0 {
                    self.conn.execute_batch("VACUUM")?;
                    eviction.bytes_after = live_bytes(&self.conn)?;
                }
                Ok(eviction)
            }
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    fn evict_oldest(&self, max_bytes: u64) -> Result<Eviction, StatsError> {
        let conn = &self.conn;
        let bytes_before = live_bytes(conn)?;
        let mut eviction = Eviction {
            max_bytes,
            bytes_before,
            bytes_after: bytes_before,
            ..Eviction::default()
        };
        if bytes_before <= max_bytes {
            return Ok(eviction);
        }
        let facts = schema::StatsProfile::from_schema_version(self.schema_version)?
            == schema::StatsProfile::Full;
        let newest: Option<i64> =
            conn.query_row("SELECT MAX(run_id) FROM run", [], |r| r.get(0))?;
        let Some(newest) = newest else {
            return Ok(eviction);
        };
        let runs: Vec<i64> = conn
            .prepare("SELECT run_id FROM run WHERE run_id < ?1 ORDER BY run_id")?
            .query_map([newest], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for run_id in runs {
            if facts {
                for table in ["fact", "gate_fact"] {
                    conn.execute(
                        &format!(
                            "DELETE FROM {table} WHERE word_id IN (SELECT word_id FROM word WHERE run_id = ?1)"
                        ),
                        [run_id],
                    )?;
                }
            }
            let words = conn.execute("DELETE FROM word WHERE run_id = ?1", [run_id])?;
            conn.execute("DELETE FROM run WHERE run_id = ?1", [run_id])?;
            eviction.evicted_runs += 1;
            eviction.evicted_words += words as u64;
            eviction.bytes_after = live_bytes(conn)?;
            if eviction.bytes_after <= max_bytes {
                return Ok(eviction);
            }
        }
        eviction.newest_run_exceeds_cap = true;
        Ok(eviction)
    }
}
