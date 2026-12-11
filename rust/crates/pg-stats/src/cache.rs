//! The stats cache's write side: one `StatsCache` handle and the files that each own a concept of it.
//!
//! `open` opens, wipes on mismatch and closes; `reuse` decides which stored words a run may skip;
//! `intern` maps objects and locators to ids; `run_buffer` and `run_writer` write a run (buffered or
//! streamed); `rows` inserts word, fact and gate rows; `frozen` reads a finished run back;
//! `retention` caps the file size; `spool` encodes the buffer's records; `staged` stages batch writes.
//! Read queries live in `crate::report`; this module only knows how to get bytes in.

use rusqlite::Connection;

pub(crate) mod frozen;
pub(crate) mod intern;
pub(crate) mod open;
mod retention;
pub(crate) mod reuse;
mod rows;
pub mod run_buffer;
pub mod run_writer;
mod spool;
pub mod staged;
pub use retention::{Eviction, DEFAULT_MAX_BYTES};

/// An open stats cache: one SQLite connection, WAL mode, a caller-chosen busy timeout.
pub struct StatsCache {
    conn: Connection,
    grammar_hash: String,
    schema_version: i64,
}

/// Result of `StatsCache::open`: the cache, and whether opening it wiped prior data.
///
/// `wiped` exists so a caller can report the wipe rather than let it look like the accumulation
/// feature silently failing — this repo's rule that "something happened" must never be swallowed.
pub struct OpenOutcome {
    pub cache: StatsCache,
    pub wiped: bool,
}

#[cfg(test)]
mod tests;
