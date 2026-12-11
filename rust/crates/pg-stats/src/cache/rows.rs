//! Word, fact and gate row inserts, including the compact fact collapse and the batched statements.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use super::intern::{Interner, LocatorTable};
use crate::error::StatsError;
use crate::model::{FactRecord, WordRecord};
use crate::schema;
use crate::util::to_i64;

/// What a word write displaced.
pub(super) enum Replaced {
    None,
    /// The same run had already written this form; its elapsed time leaves that run's total.
    SameRun {
        elapsed_ns: u64,
    },
    /// An earlier run owned this form; that run's counts were reduced.
    OtherRun,
}

/// Moves ownership of `word.form` to `run_id`, taking the form out of the counts of the run that held it.
fn release_previous_owner(
    conn: &Connection,
    run_id: i64,
    form: &str,
) -> Result<Replaced, StatsError> {
    let previous: Option<(i64, i64)> = conn
        .prepare_cached("SELECT run_id, elapsed_ns FROM word WHERE form = ?1")?
        .query_row(params![form], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((owner, elapsed_ns)) = previous else {
        return Ok(Replaced::None);
    };
    if owner == run_id {
        return Ok(Replaced::SameRun {
            elapsed_ns: u64::try_from(elapsed_ns).unwrap_or(0),
        });
    }
    execute_cached(
        conn,
        "UPDATE run SET word_count = MAX(word_count - 1, 0),
                        total_elapsed_ns = MAX(total_elapsed_ns - ?2, 0)
         WHERE run_id = ?1",
        params![owner, elapsed_ns],
    )?;
    Ok(Replaced::OtherRun)
}

pub(super) fn write_word(
    conn: &Connection,
    schema_version: i64,
    interner: &mut Interner,
    run_id: i64,
    word: &WordRecord,
) -> Result<Replaced, StatsError> {
    if schema_version == schema::WORD_ONLY_SCHEMA_VERSION {
        if !word.facts.is_empty() || word.gates.is_some() {
            return Err(StatsError::WordOnlyFactsUnavailable);
        }
        let replaced = release_previous_owner(conn, run_id, &word.form)?;
        upsert_word(conn, run_id, word)?;
        return Ok(replaced);
    }
    let replaced = release_previous_owner(conn, run_id, &word.form)?;
    upsert_word(conn, run_id, word)?;
    let word_id = query_id_cached(
        conn,
        "SELECT word_id FROM word WHERE form = ?1",
        params![word.form],
    )?;
    execute_cached(
        conn,
        "DELETE FROM fact WHERE word_id = ?1",
        params![word_id],
    )?;
    execute_cached(
        conn,
        "UPDATE word SET gates_measured = ?2 WHERE word_id = ?1",
        params![word_id, word.gates.is_some()],
    )?;
    execute_cached(conn, "DELETE FROM gate_fact WHERE word_id = ?1", [word_id])?;

    let compact = schema_version == schema::COMPACT_SCHEMA_VERSION;
    let compacted;
    let facts = if compact {
        compacted = compact_facts(&word.facts)?;
        &compacted
    } else {
        &word.facts
    };
    let inserts = if compact {
        &*COMPACT_INSERT
    } else {
        &*FACT_INSERT
    };
    inserts.write(conn, facts, |stmt, offset, fact| {
        bind_fact(conn, interner, word_id, fact, stmt, offset)
    })?;
    if let Some(gates) = &word.gates {
        GATE_INSERT.write(conn, gates, |stmt, offset, gate| {
            let object_id = interner.object(
                conn,
                &gate.object_key,
                gate.object_kind,
                &gate.object_label,
                gate.identity_quality,
                gate.morpheme.as_ref(),
            )?;
            bind_row(
                stmt,
                offset,
                params![
                    word_id,
                    object_id,
                    interner.feature(conn, gate)?,
                    to_i64("gate.passed", gate.passed)?,
                    to_i64("gate.blocked", gate.blocked)?,
                ],
            )
        })?;
    }
    Ok(replaced)
}

fn upsert_word(tx: &Connection, run_id: i64, word: &WordRecord) -> Result<(), StatsError> {
    execute_cached(
        tx,
        "INSERT INTO word (run_id, form, elapsed_ns, work, passes, capped, timed_out, invalid_shape)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(form) DO UPDATE SET
           run_id = excluded.run_id,
           elapsed_ns = excluded.elapsed_ns,
           work = excluded.work,
           passes = excluded.passes,
           capped = excluded.capped,
           timed_out = excluded.timed_out,
           invalid_shape = excluded.invalid_shape",
        params![
            run_id,
            word.form,
            to_i64("elapsed_ns", word.elapsed_ns)?,
            to_i64("work", word.work)?,
            to_i64("passes", word.passes)?,
            i64::from(word.capped),
            i64::from(word.timed_out),
            i64::from(word.invalid_shape),
        ],
    )
}

/// Runs a statement the write loop repeats once per word, fact or intern, parsing its SQL once per connection instead of once per row.
pub(super) fn execute_cached(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<(), StatsError> {
    conn.prepare_cached(sql)?.execute(params)?;
    Ok(())
}

pub(super) fn query_id_cached(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<i64, StatsError> {
    conn.prepare_cached(sql)?
        .query_row(params, |row| row.get(0))
        .map_err(Into::into)
}

/// Collapse only at the persistence boundary: collection and parse outcomes are unchanged.
fn compact_facts(facts: &[FactRecord]) -> Result<Vec<FactRecord>, StatsError> {
    // Preserve full-writer replacement before summing; pinned by `duplicate_fact_keys_replace_all_counters` and `compact_schema_sums_match_full_replay_and_reject_missing_views`.
    let source_key = |fact: &FactRecord| {
        (
            fact.object_key.clone(),
            fact.object_kind.as_str(),
            fact.stratum.as_ref().map(|s| s.key.clone()),
            fact.allomorph.as_ref().map(|a| a.key.clone()),
            fact.direction.as_str(),
        )
    };
    let latest: HashMap<_, _> = facts
        .iter()
        .enumerate()
        .map(|(index, fact)| (source_key(fact), index))
        .collect();
    let mut groups = HashMap::new();
    let mut result: Vec<FactRecord> = Vec::new();
    for (index, fact) in facts.iter().enumerate() {
        if latest[&source_key(fact)] != index {
            continue;
        }
        let key = (
            &fact.object_key,
            fact.object_kind.as_str(),
            fact.direction.as_str(),
        );
        let target_index = *groups.entry(key).or_insert_with(|| {
            let mut row = fact.clone();
            row.stratum = None;
            row.allomorph = None;
            row.attempts = 0;
            row.work = 0;
            row.work_steps = 0;
            row.outputs = 0;
            row.not_applied = 0;
            row.no_root = 0;
            row.surface_mismatch = 0;
            row.uses = 0;
            row.self_time_ns = 0;
            result.push(row);
            result.len() - 1
        });
        let target = &mut result[target_index];
        macro_rules! add {
            ($field:ident, $value:expr) => {
                target.$field =
                    target
                        .$field
                        .checked_add($value)
                        .ok_or(StatsError::CounterOverflow {
                            counter: stringify!($field),
                            value: u64::MAX,
                        })?;
                to_i64(stringify!($field), target.$field)?;
            };
        }
        add!(attempts, fact.attempts);
        add!(work, fact.work);
        add!(work_steps, fact.work_steps);
        add!(outputs, fact.outputs);
        // Object/kind reports count only rule-level not_applied; pinned by `compact_schema_sums_match_full_replay_and_reject_missing_views`.
        add!(
            not_applied,
            if fact.allomorph.is_none() {
                fact.not_applied
            } else {
                0
            }
        );
        add!(no_root, fact.no_root);
        add!(surface_mismatch, fact.surface_mismatch);
        add!(uses, fact.uses);
        add!(self_time_ns, fact.self_time_ns);
    }
    result.retain(|f| {
        [
            f.attempts,
            f.work,
            f.work_steps,
            f.outputs,
            f.not_applied,
            f.no_root,
            f.surface_mismatch,
            f.uses,
            f.self_time_ns,
        ]
        .iter()
        .any(|v| *v != 0)
    });
    Ok(result)
}

fn bind_fact(
    tx: &Connection,
    interner: &mut Interner,
    word_id: i64,
    fact: &FactRecord,
    insert: &mut rusqlite::Statement<'_>,
    offset: usize,
) -> Result<(), StatsError> {
    let object_id = interner.object(
        tx,
        &fact.object_key,
        fact.object_kind,
        &fact.object_label,
        fact.identity_quality,
        fact.morpheme.as_ref(),
    )?;
    let stratum_id = match &fact.stratum {
        Some(locator) => interner.locator(tx, LocatorTable::Stratum, locator)?,
        None => 0,
    };
    let allomorph_id = match &fact.allomorph {
        Some(locator) => interner.locator(tx, LocatorTable::Allomorph, locator)?,
        None => 0,
    };
    bind_row(
        insert,
        offset,
        params![
            word_id,
            object_id,
            stratum_id,
            allomorph_id,
            fact.direction.as_str(),
            to_i64("attempts", fact.attempts)?,
            to_i64("work", fact.work)?,
            to_i64("outputs", fact.outputs)?,
            to_i64("not_applied", fact.not_applied)?,
            to_i64("no_root", fact.no_root)?,
            to_i64("surface_mismatch", fact.surface_mismatch)?,
            to_i64("uses", fact.uses)?,
            to_i64("self_time_ns", fact.self_time_ns)?,
            to_i64("work_steps", fact.work_steps)?,
        ],
    )
}

fn bind_row(
    stmt: &mut rusqlite::Statement<'_>,
    offset: usize,
    values: &[&dyn rusqlite::ToSql],
) -> Result<(), StatsError> {
    for (column, value) in values.iter().enumerate() {
        stmt.raw_bind_parameter(offset + column + 1, *value)?;
    }
    Ok(())
}

pub(super) const INSERT_ROWS: usize = 32;

struct BatchInsert {
    columns: usize,
    statements: [(usize, String); 3],
}

impl BatchInsert {
    fn new(table: &str, columns: usize, conflict: &str) -> Self {
        let tuple = format!("({})", vec!["?"; columns].join(","));
        let statements = [INSERT_ROWS, 4, 1].map(|size| {
            let values = vec![tuple.as_str(); size].join(",");
            (
                size,
                format!("INSERT INTO {table} VALUES {values} {conflict}"),
            )
        });
        Self {
            columns,
            statements,
        }
    }

    fn write<T>(
        &self,
        conn: &Connection,
        mut rows: &[T],
        mut bind: impl FnMut(&mut rusqlite::Statement<'_>, usize, &T) -> Result<(), StatsError>,
    ) -> Result<(), StatsError> {
        for (size, sql) in &self.statements {
            if rows.len() < *size {
                continue;
            }
            let mut stmt = conn.prepare_cached(sql)?;
            let mut chunks = rows.chunks_exact(*size);
            for chunk in &mut chunks {
                for (index, row) in chunk.iter().enumerate() {
                    bind(&mut stmt, index * self.columns, row)?;
                }
                stmt.raw_execute()?;
            }
            rows = chunks.remainder();
        }
        Ok(())
    }
}

fn fact_insert(key: &str) -> BatchInsert {
    let conflict = format!("ON CONFLICT({key}) DO UPDATE SET
        attempts=excluded.attempts, work=excluded.work, outputs=excluded.outputs,
        not_applied=excluded.not_applied, no_root=excluded.no_root, surface_mismatch=excluded.surface_mismatch,
        uses=excluded.uses, self_time_ns=excluded.self_time_ns, work_steps=excluded.work_steps");
    BatchInsert::new("fact (word_id,object_id,stratum_id,allomorph_id,direction,attempts,work,outputs,not_applied,no_root,surface_mismatch,uses,self_time_ns,work_steps)", 14, &conflict)
}

static FACT_INSERT: std::sync::LazyLock<BatchInsert> =
    std::sync::LazyLock::new(|| fact_insert("word_id,object_id,stratum_id,allomorph_id,direction"));
static COMPACT_INSERT: std::sync::LazyLock<BatchInsert> =
    std::sync::LazyLock::new(|| fact_insert("word_id,object_id,direction"));
static GATE_INSERT: std::sync::LazyLock<BatchInsert> = std::sync::LazyLock::new(|| {
    BatchInsert::new("gate_fact", 5, "ON CONFLICT(word_id,object_id,feature_id) DO UPDATE SET passed=passed+excluded.passed, blocked=blocked+excluded.blocked")
});
