use rusqlite::params;

use super::StatsProjection;
use crate::FactsError;

const LOGICAL_COUNTERS: [&str; 7] = [
    "attempts",
    "work",
    "outputs",
    "not_applied",
    "no_root",
    "surface_mismatch",
    "uses",
];

pub(crate) fn insert_catalog(
    tx: &rusqlite::Transaction<'_>,
    counter_semantics: i64,
) -> Result<(), FactsError> {
    use pg_rules::stats::{CounterSupport, Direction, ObjectKind};
    for kind in [
        ObjectKind::MorphRule,
        ObjectKind::PhonRule,
        ObjectKind::LexEntry,
        ObjectKind::RootIndex,
        ObjectKind::Guesser,
        ObjectKind::Overlay,
    ] {
        for counter in LOGICAL_COUNTERS {
            let support = match pg_rules::stats::counter_support_for_semantics(
                kind,
                counter,
                counter_semantics,
            )
            .map_err(|version| {
                FactsError::StatsRunUnavailable(format!(
                    "unsupported counter semantics version {version}"
                ))
            })? {
                CounterSupport::Measured => "measured",
                CounterSupport::NotApplicable => "not_applicable",
                CounterSupport::NotWired => "not_wired",
            };
            crate::sql::execute(
                tx,
                "INSERT INTO stats_counter_support(engine, counter_semantics, object_kind, counter, direction, support) VALUES ('hc', ?1, ?2, ?3, 'both', ?4)",
                params![counter_semantics, stats_kind_name(kind), counter, support],
            )?;
        }
        for direction in [Direction::Analysis, Direction::Synthesis] {
            let supported = pg_rules::stats::self_time_supported_in_direction_for_semantics(
                kind,
                direction,
                counter_semantics,
            );
            crate::sql::execute(
                tx,
                "INSERT INTO stats_counter_support(engine, counter_semantics, object_kind, counter, direction, support) VALUES ('hc', ?1, ?2, 'self_time_ns', ?3, ?4)",
                params![
                    counter_semantics,
                    stats_kind_name(kind),
                    direction.as_str(),
                    if supported { "measured" } else { "not_applicable" },
                ],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn insert(
    tx: &rusqlite::Transaction<'_>,
    projection: &StatsProjection,
) -> Result<(), FactsError> {
    crate::sql::execute(
        tx,
        "INSERT INTO stats_cache_identity(singleton, cache_sha256, cache_bytes, schema_version, counter_semantics, engine, grammar_hash) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
        params![projection.cache_sha256, projection.cache_bytes, projection.schema_version, projection.counter_semantics, projection.run.engine, projection.run.grammar_hash],
    )?;
    crate::sql::execute(
        tx,
        "INSERT INTO stats_run(run_id, engine, grammar_hash, options_hash, options_json, created_utc, work_cap, cache_word_count, requested_word_count, batch_options_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![projection.run.run_id, projection.run.engine, projection.run.grammar_hash, projection.run.options_hash, projection.run.options_json, projection.run.created_utc, projection.run.work_cap, projection.run.cache_word_count, projection.run.requested_word_count as i64, projection.run.batch_options_json],
    )?;
    for dim in &projection.morphemes {
        crate::sql::execute(tx, "INSERT INTO stats_morpheme(morpheme_id, key, label, identity_quality) VALUES (?1, ?2, ?3, ?4)", params![dim.id, dim.key, dim.label, dim.identity_quality])?;
    }
    for dim in &projection.strata {
        crate::sql::execute(tx, "INSERT INTO stats_stratum(stratum_id, key, label, identity_quality) VALUES (?1, ?2, ?3, ?4)", params![dim.id, dim.key, dim.label, dim.identity_quality])?;
    }
    for dim in &projection.allomorphs {
        crate::sql::execute(tx, "INSERT INTO stats_allomorph(allomorph_id, key, label, identity_quality) VALUES (?1, ?2, ?3, ?4)", params![dim.id, dim.key, dim.label, dim.identity_quality])?;
    }
    for object in &projection.objects {
        crate::sql::execute(tx, "INSERT INTO stats_object(object_id, key, kind, label, identity_quality, morpheme_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![object.id, object.key, object.kind, object.label, object.identity_quality, object.morpheme_id])?;
    }
    for source in &projection.object_sources {
        crate::sql::execute(tx, "INSERT INTO stats_object_source(object_id, source_kind, source_guid, role) VALUES (?1, ?2, ?3, ?4)", params![source.object_id, source.source_kind, source.source_guid, source.role])?;
    }
    for source in &projection.allomorph_sources {
        crate::sql::execute(tx, "INSERT INTO stats_allomorph_source(allomorph_id, source_ordinal, source_allomorph_guid, role, omitted) VALUES (?1, ?2, ?3, ?4, ?5)", params![source.allomorph_id, source.source_ordinal, source.source_allomorph_guid, source.role, i64::from(source.omitted)])?;
    }
    for word in &projection.words {
        crate::sql::execute(tx, "INSERT INTO stats_word(word_id, run_id, form, status, elapsed_ns, passes, capped, timed_out, invalid_shape) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)", params![word.id, word.run_id, word.form, word.status, word.elapsed_ns, word.passes, word.capped.map(i64::from), word.timed_out.map(i64::from), word.invalid_shape.map(i64::from)])?;
    }
    for fact in &projection.facts {
        crate::sql::execute(tx, "INSERT INTO stats_fact(word_id, object_id, stratum_id, allomorph_id, direction, attempts, work, outputs, not_applied, no_root, surface_mismatch, uses, self_time_ns) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)", params![fact.word_id, fact.object_id, fact.stratum_id, fact.allomorph_id, fact.direction, fact.attempts, fact.work, fact.outputs, fact.not_applied, fact.no_root, fact.surface_mismatch, fact.uses, fact.self_time_ns])?;
    }
    // Stats and compiled outputs share one key, so the join is by key; pseudo-objects match none.
    crate::sql::execute(
        tx,
        "UPDATE stats_object SET output_id = (SELECT output_id FROM compiled_output WHERE compiled_output.key = stats_object.key) WHERE kind IN ('morph_rule', 'phon_rule', 'lex_entry')",
        [],
    )?;
    crate::sql::execute(
        tx,
        "UPDATE stats_allomorph SET output_id = (SELECT output_id FROM compiled_output WHERE compiled_output.key = stats_allomorph.key)",
        [],
    )?;
    crate::sql::execute(
        tx,
        "UPDATE artifact_meta SET run_manifest_sha256=?1 WHERE singleton=1",
        params![projection.manifest_sha256],
    )?;
    Ok(())
}

fn stats_kind_name(kind: pg_rules::stats::ObjectKind) -> &'static str {
    match kind {
        pg_rules::stats::ObjectKind::MorphRule => "morph_rule",
        pg_rules::stats::ObjectKind::PhonRule => "phon_rule",
        pg_rules::stats::ObjectKind::LexEntry => "lex_entry",
        pg_rules::stats::ObjectKind::RootIndex => "root_index",
        pg_rules::stats::ObjectKind::Guesser => "guesser",
        pg_rules::stats::ObjectKind::Overlay => "overlay",
        pg_rules::stats::ObjectKind::Parser => "parser",
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn unknown_frozen_counter_semantics_refuses_catalog() {
        let mut facts = Connection::open_in_memory().unwrap();
        facts.execute_batch(include_str!("../schema.sql")).unwrap();
        let tx = facts.transaction().unwrap();
        let error = insert_catalog(&tx, 999).unwrap_err();
        assert!(
            matches!(error, FactsError::StatsRunUnavailable(ref reason) if reason.contains("999"))
        );
        let count: i64 = tx
            .query_row("SELECT COUNT(*) FROM stats_counter_support", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }
}
