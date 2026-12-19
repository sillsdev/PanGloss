#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! The HC `batch --stats` cache-writing path and the `stats` subcommand's cache-reading/reporting side of `pg_stats::StatsCache`, including synthetic Foma-cache report semantics.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use pg_grammar::model::{Grammar, LexEntryId, MRuleId, PRuleId};
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_stats::{StatsProfile, WorkCap};
use serde::Serialize;
use serde_json::Value;

mod cache_lifecycle;
mod cell_format;
mod collect;
mod render;
mod view;

#[cfg(test)]
use cache_lifecycle::*;
pub(crate) use cache_lifecycle::{
    finish_batch_stats_hc, finish_frozen_batch_stats_hc, prepare_batch_stats_hc,
    prepare_frozen_batch_stats_hc, BatchStatsCache,
};
use cell_format::{fmt_amp, fmt_ms, fmt_opt_i64, fmt_pct, sum_complete, sum_optional};
use collect::*;
pub(crate) use collect::{BatchStatsCollector, WordOnlySearchOptions, SEARCH_BUDGET_SEMANTICS};
use render::*;
use view::*;

/// Preserves the word grouping of reusable-cache runs independently of row buffering.
const STATS_FLUSH_BATCH: usize = 500;

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A caller-supplied timestamp string, matching `pack.rs`'s own `now_string` shape.
fn now_utc_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix:{secs}")
}

fn canonical_or_raw(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string())
}

pub(crate) fn resolve_cache_path(
    project_path: &str,
    cache_override: Option<&str>,
    profile: StatsProfile,
) -> Result<PathBuf, String> {
    match cache_override {
        Some(p) => Ok(PathBuf::from(p)),
        None => pg_stats::default_cache_path_for_profile(project_path, profile)
            .map_err(|e| e.to_string()),
    }
}

fn to_stats_kind(k: pg_grammar::stats_identity::ObjectKind) -> pg_stats::ObjectKind {
    use pg_grammar::stats_identity::ObjectKind as G;
    match k {
        G::MorphRule => pg_stats::ObjectKind::MorphRule,
        G::PhonRule => pg_stats::ObjectKind::PhonRule,
        G::LexEntry => pg_stats::ObjectKind::LexEntry,
        G::RootIndex => pg_stats::ObjectKind::RootIndex,
        G::Guesser => pg_stats::ObjectKind::Guesser,
        G::Overlay => pg_stats::ObjectKind::Overlay,
        G::Parser => pg_stats::ObjectKind::Parser,
    }
}

fn to_stats_quality(q: pg_grammar::stats_identity::IdentityQuality) -> pg_stats::IdentityQuality {
    use pg_grammar::stats_identity::IdentityQuality as G;
    match q {
        G::Authored => pg_stats::IdentityQuality::Authored,
        G::Structural => pg_stats::IdentityQuality::Structural,
        G::Synthetic => pg_stats::IdentityQuality::Synthetic,
    }
}

/// Resolves an owner's local allomorph position to its stable cache locator.
fn stats_row_allomorph_locator(
    grammar: &Grammar,
    identities: &StatsIdentityCatalog,
    row: &pg_rules::stats::StatsRow,
) -> Option<pg_stats::StructuralLocator> {
    if row.allomorph == pg_rules::stats::ALLOMORPH_NONE {
        return None;
    }
    let local_index = (row.allomorph - 1) as usize;
    let id = match row.kind {
        pg_rules::stats::ObjectKind::LexEntry => {
            grammar
                .entries
                .get(row.object_index as usize)
                .unwrap_or_else(|| {
                    panic!("stats row has unknown lexical entry {}", row.object_index)
                })
                .allomorphs
                .get(local_index)
                .unwrap_or_else(|| {
                    panic!(
                        "stats row has unknown allomorph position {} for lexical entry {}",
                        row.allomorph, row.object_index
                    )
                })
                .id
        }
        pg_rules::stats::ObjectKind::MorphRule => {
            let rule_id = MRuleId(row.object_index);
            let rule = grammar
                .mrules
                .get(row.object_index as usize)
                .unwrap_or_else(|| {
                    panic!(
                        "stats row has unknown morphological rule {}",
                        row.object_index
                    )
                });
            if let pg_grammar::model::MorphRuleDef::Compounding(def) = rule {
                let _subrule = def.subrules.get(local_index).unwrap_or_else(|| {
                    panic!(
                        "stats row has unknown subrule position {} for morphological rule {}",
                        row.allomorph, row.object_index
                    )
                });
                let identity = identities.compound_subrule(rule_id, local_index);
                return Some(pg_stats::StructuralLocator::new(
                    identity.key,
                    identity.label,
                ));
            }
            rule.affix_allomorphs()
                .unwrap_or_else(|| {
                    panic!(
                        "stats row has an allomorph position for unsupported morphological rule {}",
                        row.object_index
                    )
                })
                .get(local_index)
                .unwrap_or_else(|| {
                    panic!(
                        "stats row has unknown allomorph position {} for morphological rule {}",
                        row.allomorph, row.object_index
                    )
                })
                .id
        }
        _ => panic!(
            "stats row has an allomorph position for unsupported object kind {:?}",
            row.kind
        ),
    };
    let identity = identities.allomorph(id);
    Some(pg_stats::StructuralLocator::new(
        identity.key,
        identity.label,
    ))
}

/// Maps a collector row's runtime ids and owner-local allomorph position to durable identities.
fn fact_record_from_stats_row(
    grammar: &Grammar,
    identities: &StatsIdentityCatalog,
    row: &pg_rules::stats::StatsRow,
) -> Result<pg_stats::FactRecord, String> {
    let identity = pg_service::rich_trace::stats_row_object_identity(grammar, identities, row)?;
    let stratum = pg_grammar::stats_identity::stratum_identity(grammar, row.stratum);
    let allomorph = stats_row_allomorph_locator(grammar, identities, row);
    // Only a `lex_entry` object realizes a single morpheme; every other kind carries no locator.
    let morpheme = stats_owner_morpheme(grammar, row.kind, row.object_index);
    let direction = match row.direction {
        pg_rules::stats::Direction::Analysis => pg_stats::Direction::Analysis,
        pg_rules::stats::Direction::Synthesis => pg_stats::Direction::Synthesis,
    };
    Ok(pg_stats::FactRecord {
        object_key: identity.key,
        object_kind: to_stats_kind(identity.kind),
        object_label: identity.label,
        identity_quality: to_stats_quality(identity.quality),
        stratum: Some(pg_stats::StructuralLocator::new(stratum.key, stratum.label)),
        allomorph,
        morpheme,
        direction,
        attempts: row.counters.attempts,
        work: row.counters.work,
        work_steps: row.counters.work_steps,
        outputs: row.counters.outputs,
        not_applied: row.counters.not_applied,
        no_root: row.counters.no_root,
        surface_mismatch: row.counters.surface_mismatch,
        uses: row.counters.uses,
        self_time_ns: row.counters.self_time_ns,
    })
}

fn stats_owner_morpheme(
    grammar: &Grammar,
    kind: pg_rules::stats::ObjectKind,
    index: u32,
) -> Option<pg_stats::StructuralLocator> {
    if kind != pg_rules::stats::ObjectKind::LexEntry {
        return None;
    }
    let morpheme_id = grammar.entries[index as usize].morpheme;
    let m = pg_grammar::stats_identity::morpheme_identity(grammar, morpheme_id);
    Some(pg_stats::StructuralLocator::new(m.key, m.label))
}

fn stats_kind_to_rules_kind(k: pg_stats::ObjectKind) -> Option<pg_rules::stats::ObjectKind> {
    use pg_stats::ObjectKind as S;
    Some(match k {
        S::MorphRule => pg_rules::stats::ObjectKind::MorphRule,
        S::PhonRule => pg_rules::stats::ObjectKind::PhonRule,
        S::LexEntry => pg_rules::stats::ObjectKind::LexEntry,
        S::RootIndex => pg_rules::stats::ObjectKind::RootIndex,
        S::Guesser => pg_rules::stats::ObjectKind::Guesser,
        S::Overlay => pg_rules::stats::ObjectKind::Overlay,
        S::Parser => pg_rules::stats::ObjectKind::Parser,
        S::Unattributed => return None,
    })
}

/// `stats <project-or-grammar> [options]`: reads the cache via a raw `rusqlite::Connection`, never `StatsCache::open`, so a report-only read can never trip the grammar-hash wipe gate.
#[derive(Debug)]
pub(crate) enum StatsCommandError {
    MissingObjectFacts,
    Other(String),
}

impl std::fmt::Display for StatsCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingObjectFacts => write!(
                f,
                "missing_object_facts: {}",
                pg_stats::StatsError::WordOnlyFactsUnavailable
            ),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl From<String> for StatsCommandError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for StatsCommandError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

impl From<pg_stats::StatsError> for StatsCommandError {
    fn from(error: pg_stats::StatsError) -> Self {
        match error {
            pg_stats::StatsError::WordOnlyFactsUnavailable => Self::MissingObjectFacts,
            other => Self::Other(other.to_string()),
        }
    }
}

pub(crate) fn run_stats(args: &[String]) -> Result<(), StatsCommandError> {
    let cli = crate::cli_args::parse("stats", args)?;
    let mut group: Option<String> = None;
    let mut filters = Filters::default();
    let mut sort_arg: Option<String> = None;
    let mut json = false;
    let mut cache_override: Option<String> = None;
    let mut default_profile = StatsProfile::Full;
    let mut out_path: Option<String> = None;

    for flag in cli.flags() {
        let value = flag.value.clone().unwrap_or_default();
        match flag.name {
            "--group" => group = Some(value),
            "--kind" => filters.kind = Some(value),
            "--object" => filters.object_key = Some(value),
            "--stratum" => filters.stratum_key = Some(value),
            "--direction" => filters.direction = Some(value),
            "--word" => filters.word = Some(value),
            "--top" => {
                filters.top_n = Some(
                    value
                        .parse()
                        .map_err(|_| crate::cli_error::usage(format!("invalid --top: {value}")))?,
                );
            }
            "--sort" => sort_arg = Some(value),
            "--exclude-censored" => filters.exclude_censored = true,
            "--by-kind" => filters.by_kind = true,
            "--wide" => filters.wide = true,
            "--json" => json = true,
            "--stats-profile" => default_profile = crate::parse_stats_profile(&value)?,
            "--cache" => cache_override = Some(value),
            "--out" => out_path = Some(value),
            other => unreachable!("stats declares no flag {other}"),
        }
    }

    let project_path = cli.positionals()[0].as_str();

    let orientation = group.as_deref();
    let group = match orientation {
        None => None,
        Some("word") => Some(ReportGroup::Word),
        Some("object") => Some(ReportGroup::Object),
        Some("allomorph") => Some(ReportGroup::Allomorph),
        Some("morpheme") => Some(ReportGroup::Morpheme),
        Some("group") => Some(ReportGroup::Group),
        Some("never-fires") => Some(ReportGroup::NeverFires),
        Some("gate") => Some(ReportGroup::Gate),
        Some(other) => {
            return Err(crate::cli_error::usage(format!(
            "invalid --group: {other} (expected word|object|allomorph|morpheme|group|never-fires|gate)"
        )).into())
        }
    };
    if let Some(d) = filters.direction.as_deref() {
        if d != "analysis" && d != "synthesis" {
            return Err(crate::cli_error::usage(format!(
                "invalid --direction: {d} (expected analysis|synthesis)"
            ))
            .into());
        }
    }
    if filters.direction.is_some() && matches!(group, Some(ReportGroup::Word)) {
        return Err(crate::cli_error::usage(
            "--direction does not apply to --group word: word rows have no direction dimension",
        )
        .into());
    }
    filters.sort = match sort_arg.as_deref() {
        None => None,
        Some("time") => Some(pg_stats::SortKey::SelfTimeNs),
        Some("no-root") => Some(pg_stats::SortKey::NoRoot),
        Some("amp") => Some(pg_stats::SortKey::Amp),
        Some("uses") => Some(pg_stats::SortKey::Uses),
        Some("attempts") => Some(pg_stats::SortKey::Attempts),
        Some(other) => {
            return Err(crate::cli_error::usage(format!(
                "invalid --sort: {other} (expected time|no-root|amp|uses|attempts)"
            ))
            .into())
        }
    };
    if matches!(group, Some(ReportGroup::Gate)) && (filters.direction.is_some() || filters.wide) {
        return Err(
            crate::cli_error::usage("--group gate has no direction or wide dimensions").into(),
        );
    }
    if filters.sort.is_some() && !matches!(group, None | Some(ReportGroup::Object)) {
        return Err(crate::cli_error::usage(
            "--sort only applies to --group object (or the default view)",
        )
        .into());
    }
    if matches!(group, None | Some(ReportGroup::Object))
        && filters.kind.is_none()
        && !matches!(filters.sort, None | Some(pg_stats::SortKey::SelfTimeNs))
    {
        return Err(crate::cli_error::usage("non-time object sorting requires --kind because counter units are only comparable within a kind").into());
    }
    if filters.stratum_key.is_some() && !matches!(group, None | Some(ReportGroup::Object)) {
        return Err(crate::cli_error::usage(
            "--stratum only applies to --group object (or the default view)",
        )
        .into());
    }
    if filters.object_key.is_some()
        && matches!(
            group,
            Some(ReportGroup::Morpheme)
                | Some(ReportGroup::Group)
                | Some(ReportGroup::Word)
                | Some(ReportGroup::NeverFires)
        )
    {
        return Err(crate::cli_error::usage("--object does not apply to this --group").into());
    }
    if filters.kind.is_some() && matches!(group, Some(ReportGroup::Morpheme)) {
        return Err(crate::cli_error::usage(
            "--kind does not apply to --group morpheme: always scoped to lex_entry",
        )
        .into());
    }
    if filters.by_kind
        && !matches!(
            group,
            Some(ReportGroup::Object) | Some(ReportGroup::Allomorph)
        )
    {
        return Err(crate::cli_error::usage("--by-kind applies to --group object and --group allomorph only: every other orientation is either one row per kind already or carries no kind at all").into());
    }
    if matches!(group, Some(ReportGroup::NeverFires))
        && filters
            .kind
            .as_deref()
            .is_some_and(|k| k != "morph_rule" && k != "phon_rule")
    {
        return Err(crate::cli_error::usage("--group never-fires covers morph_rule and phon_rule only: no other kind wires an `outputs` counter, so \"zero outputs\" would be an artifact there").into());
    }

    let format = if json {
        OutputFormat::Jsonl
    } else {
        OutputFormat::Text
    };
    if out_path.is_some() && group.is_none() {
        return Err(crate::cli_error::usage("--out requires --group (a single file holds one report shape; the default view renders several)").into());
    }
    if matches!(format, OutputFormat::Jsonl) && group.is_none() {
        return Err(crate::cli_error::usage(
            "--json requires --group (the default view has no single row shape)",
        )
        .into());
    }

    let cache_path = resolve_cache_path(project_path, cache_override.as_deref(), default_profile)?;
    if !cache_path.exists() {
        let word_only =
            pg_stats::path::default_cache_path_for_profile(project_path, StatsProfile::WordOnly);
        if cache_override.is_none()
            && default_profile == StatsProfile::Full
            && word_only.as_ref().is_ok_and(|p| p.exists())
        {
            println!(
                "stats: no full cache at {}; a word-only cache exists at {}. Pass --stats-profile word-only to read it",
                cache_path.display(),
                word_only.unwrap().display()
            );
        } else {
            println!("stats: no cache found at {}", cache_path.display());
        }
        return Ok(());
    }
    let conn = pg_stats::pack::open_read(&cache_path)?;
    let conn = conn.unchecked_transaction().map_err(|e| e.to_string())?;
    if !matches!(group, Some(ReportGroup::Word)) || filters.kind.is_some() {
        pg_stats::require_object_facts(&conn)?;
    }
    let run_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM run", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if run_count == 0 {
        let body = match format {
            OutputFormat::Text => format!(
                "stats: cache at {} has no recorded runs yet\n",
                cache_path.display()
            ),
            OutputFormat::Jsonl => {
                let mut meta = serde_json::json!({
                    "meta": true,
                "schema": crate::formats::STATS_ROWS.schema,
                "schemaVersion": crate::formats::STATS_ROWS.schema_version,
                    "orientation": orientation,
                    "filters": filters_json(&filters),
                    "empty_reason": "no_runs",
                });
                add_cache_capabilities(&conn, &mut meta)?;
                format!("{meta}\n")
            }
        };
        return write_stats_report(out_path.as_deref(), &body).map_err(Into::into);
    }

    if pg_stats::is_compact(&conn).map_err(|e| e.to_string())? {
        eprintln!("stats: compact cache; allomorph breakdown and stratum filters are unavailable");
    }
    let mixed = pg_stats::mixed_settings(&conn).map_err(|e| e.to_string())?;
    if mixed.is_mixed() {
        eprintln!(
            "warning: this cache spans {} distinct options_hash and {} distinct counter_semantics value(s); counters may not be directly comparable",
            mixed.distinct_options_hashes, mixed.distinct_counter_semantics
        );
    }
    run_identity(&conn)?;

    let body = match group {
        None => render_default(&conn, &filters)?,
        Some(ReportGroup::Word) => render_word(&conn, &filters, format)?,
        Some(ReportGroup::Object) => render_object(&conn, &filters, format)?,
        Some(ReportGroup::Allomorph) => render_allomorph(&conn, &filters, format)?,
        Some(ReportGroup::Morpheme) => render_morpheme(&conn, &filters, format)?,
        Some(ReportGroup::Group) => render_group(&conn, &filters, format)?,
        Some(ReportGroup::NeverFires) => render_never_fires(&conn, &filters, format)?,
        Some(ReportGroup::Gate) => render_gate(&conn, &filters, format)?,
    };
    write_stats_report(out_path.as_deref(), &body).map_err(Into::into)
}

fn write_stats_report(out_path: Option<&str>, body: &str) -> Result<(), String> {
    match out_path {
        Some(path) => std::fs::write(path, body).map_err(|e| format!("write {path}: {e}")),
        None => {
            print!("{body}");
            Ok(())
        }
    }
}

fn self_time_value(kind: &str, value: i64) -> Option<i64> {
    // A cache written by a newer binary may hold a kind this one does not know; show no self time rather than abort the report.
    let stats_kind: pg_stats::ObjectKind = kind.parse().ok()?;
    stats_kind_to_rules_kind(stats_kind)
        .filter(|kind| pg_rules::stats::self_time_supported(*kind))
        .map(|_| value)
}

pub(crate) fn run_stats_cache(args: &[String]) -> Result<(), String> {
    let cli = crate::cli_args::parse("stats-cache", args)?;
    let action = cli.positionals()[0].as_str();
    if !matches!(action, "pack" | "unpack") {
        return Err(crate::cli_args::usage(format!(
            "the action is `pack` or `unpack`, not `{action}`"
        )));
    }
    let cache = cli
        .value("--cache")
        .ok_or_else(|| crate::cli_args::usage("--cache is required"))?;
    let out = cli.value("--out");
    let path = Path::new(cache);
    if let Some(out) = out {
        if action != "unpack" {
            return Err(crate::cli_error::usage("--out requires unpack"));
        }
        if Path::new(out).exists() {
            return Err(format!("output_exists: {out}"));
        }
        let source = pg_stats::pack::open_read(path).map_err(|e| e.to_string())?;
        source
            .execute("VACUUM INTO ?1", [out])
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    if action == "pack" {
        pg_stats::pack::pack(path)
    } else {
        pg_stats::pack::unpack(path)
    }
    .map_err(|e| e.to_string())?;
    eprintln!("stats-cache: storage changed; exact file digests must be recorded again (use batch --cache-pack before publishing a frozen manifest)");
    Ok(())
}

#[cfg(test)]
mod tests;
