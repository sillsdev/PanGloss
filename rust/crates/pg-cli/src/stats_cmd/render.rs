//! Report renderers for object, allomorph, morpheme, group, word, never-fires, default, and gate views.
use super::*;

pub(super) fn sort_key_name(s: pg_stats::SortKey) -> &'static str {
    match s {
        pg_stats::SortKey::SelfTimeNs => "time",
        pg_stats::SortKey::NoRoot => "no-root",
        pg_stats::SortKey::Amp => "amp",
        pg_stats::SortKey::Uses => "uses",
        pg_stats::SortKey::Attempts => "attempts",
    }
}

pub(super) fn filters_json(f: &Filters) -> serde_json::Value {
    serde_json::json!({
        "kind": f.kind,
        "object": f.object_key,
        "stratum": f.stratum_key,
        "direction": f.direction,
        "word": f.word,
        "top": f.top_n,
        "sort": f.sort.map(sort_key_name),
        "exclude_censored": f.exclude_censored,
        "by_kind": f.by_kind,
    })
}

pub(super) fn run_identity(conn: &rusqlite::Connection) -> Result<(String, String), String> {
    let distinct_grammars: i64 = conn
        .query_row("SELECT COUNT(DISTINCT grammar_hash) FROM run", [], |row| {
            row.get(0)
        })
        .map_err(|e| e.to_string())?;
    if distinct_grammars > 1 {
        return Err(
            "stats: cache spans more than one grammar hash; report refused because rows are not comparable"
                .to_string(),
        );
    }
    let distinct_engines: i64 = conn
        .query_row("SELECT COUNT(DISTINCT engine) FROM run", [], |row| {
            row.get(0)
        })
        .map_err(|e| e.to_string())?;
    if distinct_engines > 1 {
        return Err(
            "stats: cache spans more than one engine; report refused because counters are not comparable"
                .to_string(),
        );
    }
    conn.query_row(
        "SELECT grammar_hash, engine FROM run ORDER BY run_id DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .map_err(|e| e.to_string())
}

pub(super) fn jsonl_meta_value(
    conn: &rusqlite::Connection,
    orientation: &str,
    filters: &Filters,
    totals: &TotalsSummary,
) -> Result<serde_json::Value, String> {
    let (grammar_hash, engine) = run_identity(conn)?;
    let omitted = omitted_counters(&engine, orientation);
    let mut meta = serde_json::json!({
        "meta": true,
    "schema": crate::formats::STATS_ROWS.schema,
    "schemaVersion": crate::formats::STATS_ROWS.schema_version,
        "orientation": orientation,
        "grammar_hash": grammar_hash,
        "engine": engine,
        "filters": filters_json(filters),
        "totals": totals.to_json(),
        "unmeasured": unmeasured_json(&engine, orientation, &omitted),
    });
    add_cache_capabilities(conn, &mut meta)?;
    Ok(meta)
}

pub(super) fn add_cache_capabilities(
    conn: &rusqlite::Connection,
    meta: &mut serde_json::Value,
) -> Result<(), String> {
    if pg_stats::collection_profile(conn).map_err(|e| e.to_string())?
        == pg_stats::StatsProfile::WordOnly
    {
        meta["profile"] = serde_json::json!(pg_stats::StatsProfile::WordOnly);
        meta["unavailable_views"] = serde_json::json!([
            "object",
            "allomorph",
            "morpheme",
            "group",
            "never-fires",
            "gate",
            "stratum"
        ]);
    } else if pg_stats::is_compact(conn).map_err(|e| e.to_string())? {
        meta["cache_mode"] = serde_json::json!("compact");
        meta["unavailable_views"] = serde_json::json!(["allomorph", "stratum"]);
    }
    Ok(())
}

pub(super) fn jsonl_meta_line(
    conn: &rusqlite::Connection,
    orientation: &str,
    filters: &Filters,
    totals: &TotalsSummary,
) -> Result<String, String> {
    let meta = jsonl_meta_value(conn, orientation, filters, totals)?;
    serde_json::to_string(&meta).map_err(|e| e.to_string())
}

/// An empty result still has to be machine-readable: prose on stdout would break a strict JSONL parser.
pub(super) fn empty_output(
    conn: &rusqlite::Connection,
    orientation: &str,
    filters: &Filters,
    reason: String,
    format: OutputFormat,
) -> Result<String, String> {
    match format {
        OutputFormat::Text => Ok(reason),
        OutputFormat::Jsonl => {
            if orientation == "word"
                && pg_stats::collection_profile(conn).map_err(|e| e.to_string())?
                    == pg_stats::StatsProfile::WordOnly
            {
                let mut meta = word_report_meta(conn, filters, 0, 0, 0, Some(0))?;
                meta["empty_reason"] = reason.trim().into();
                return Ok(format!("{meta}\n"));
            }
            let comparison_elapsed_ns =
                pg_stats::word_elapsed_ns_total(conn, filters.word.as_deref())
                    .map_err(|e| e.to_string())?;
            let totals =
                TotalsSummary::from_rows(&[], 0, comparison_elapsed_ns, filters.word.is_some());
            let mut meta = jsonl_meta_value(conn, orientation, filters, &totals)?;
            meta["empty_reason"] = serde_json::Value::String(reason.trim().to_string());
            Ok(format!(
                "{}\n",
                serde_json::to_string(&meta).map_err(|e| e.to_string())?
            ))
        }
    }
}

/// Distinguishes "never recorded in this cache" from "exists but matched nothing" for an empty result.
pub(super) fn empty_explanation(
    conn: &rusqlite::Connection,
    kind_scope: Option<&str>,
) -> Result<String, String> {
    let exists = match kind_scope {
        Some(k) => pg_stats::kind_has_any_recorded_object(conn, k).map_err(|e| e.to_string())?,
        None => {
            let n: i64 = conn
                .query_row("SELECT COUNT(*) FROM object", [], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            n > 0
        }
    };
    let scope_desc = kind_scope.map(|k| format!("{k} ")).unwrap_or_default();
    Ok(if exists {
        format!(
            "stats: {scope_desc}objects exist in this cache, but none match this filter (0 rows \
             recorded) -- try loosening --word/--direction/--object/--stratum\n"
        )
    } else {
        format!(
            "stats: no {scope_desc}objects have ever been recorded in this cache -- this grammar \
             may have none of this kind, or they have never fired\n"
        )
    })
}

/// Applies top-N per kind after totals so crowded kinds cannot hide others or narrow denominators.
pub(super) fn truncate_per_kind(rows: Vec<RowView>, top_n: Option<usize>) -> Vec<RowView> {
    let Some(n) = top_n else { return rows };
    let mut taken: HashMap<Option<String>, usize> = HashMap::new();
    rows.into_iter()
        .filter(|r| {
            let count = taken.entry(r.kind.clone()).or_insert(0);
            *count += 1;
            *count <= n
        })
        .collect()
}

pub(super) fn render_rowview_body(
    conn: &rusqlite::Connection,
    orientation: &str,
    filters: &Filters,
    rows: Vec<RowView>,
    kind_scope: Option<&str>,
    format: OutputFormat,
) -> Result<String, String> {
    let (_, engine) = run_identity(conn)?;
    let omitted = omitted_counters(&engine, orientation);
    let rows = apply_engine_omission(rows, &omitted);
    let note = if orientation == "allomorph" && engine != "foma" {
        Some(
            "note: MorphRule named-allomorph rows show - for rule-level attempts, uses, and no_root; these are not zero\n"
                .to_string(),
        )
    } else {
        engine_omission_note(&engine, &omitted)
    };

    if rows.is_empty() {
        let reason = empty_explanation(conn, kind_scope)?;
        let out = empty_output(conn, orientation, filters, reason, format)?;
        return Ok(match (format, &note) {
            (OutputFormat::Text, Some(n)) => format!("{n}{out}"),
            _ => out,
        });
    }
    let comparison_elapsed_ns = pg_stats::word_elapsed_ns_total(conn, filters.word.as_deref())
        .map_err(|e| e.to_string())?;
    let shown = truncate_per_kind(rows.clone(), filters.top_n);
    let totals = TotalsSummary::from_rows(
        &rows,
        shown.len(),
        comparison_elapsed_ns,
        filters.word.is_some(),
    );
    let denoms = Denominators::of(&rows);
    match format {
        OutputFormat::Text if filters.by_kind || orientation == "object" => {
            let mut out = String::new();
            if let Some(n) = &note {
                out.push_str(n);
            }
            for kind in kinds_in_row_order(&shown) {
                let section: Vec<RowView> =
                    shown.iter().filter(|r| r.kind == kind).cloned().collect();
                let (headers, table_rows) =
                    render_narrow(&section, filters.wide, &denoms, &omitted);
                out.push_str(&format!("== {} ==\n", kind.as_deref().unwrap_or("-")));
                out.push_str(&render_table(&headers, &table_rows));
                out.push_str(&subtotal_line(&section, &kind, &denoms));
                out.push('\n');
            }
            out.push_str(&totals.text_line());
            Ok(out)
        }
        OutputFormat::Text => {
            let (headers, table_rows) = render_narrow(&shown, filters.wide, &denoms, &omitted);
            let mut out = String::new();
            if let Some(n) = &note {
                out.push_str(n);
            }
            out.push_str(&render_table(&headers, &table_rows));
            out.push_str(&totals.text_line());
            Ok(out)
        }
        OutputFormat::Jsonl => {
            let mut lines = vec![jsonl_meta_line(conn, orientation, filters, &totals)?];
            for r in &shown {
                lines.push(serde_json::to_string(&row_view_to_json(r)).map_err(|e| e.to_string())?);
            }
            if filters.by_kind {
                for kind in kinds_in_row_order(&shown) {
                    let section: Vec<RowView> =
                        shown.iter().filter(|r| r.kind == kind).cloned().collect();
                    lines.push(
                        serde_json::to_string(&subtotal_json(&section, &kind, &denoms))
                            .map_err(|e| e.to_string())?,
                    );
                }
            }
            lines.push(String::new());
            Ok(lines.join("\n"))
        }
    }
}

/// The percentage is the group's share of the run's total time, never a within-group 100% that would say nothing about what this kind cost.
pub(super) fn subtotal_line(
    section: &[RowView],
    kind: &Option<String>,
    denoms: &Denominators,
) -> String {
    let time = sum_complete(section.iter().map(|r| r.self_time_ns));
    let attempts = sum_complete(section.iter().map(|r| r.attempts));
    format!(
        "SUBTOTAL {}  {} row(s)  time {} ({} of total time)  attempts {}\n",
        kind.as_deref().unwrap_or("-"),
        section.len(),
        time.map(|value| format!("{:.3}ms", value as f64 / 1e6))
            .unwrap_or_else(|| "-".to_string()),
        fmt_pct(time, denoms.total_time_ns),
        fmt_opt_i64(attempts),
    )
}

pub(super) fn subtotal_json(
    section: &[RowView],
    kind: &Option<String>,
    denoms: &Denominators,
) -> serde_json::Value {
    let time = sum_complete(section.iter().map(|r| r.self_time_ns));
    let attempts = sum_complete(section.iter().map(|r| r.attempts));
    serde_json::json!({
        "subtotal": true,
        "kind": kind,
        "rows": section.len(),
        "time_ns": time,
        "share_of_total_time_pct": match (time, denoms.total_time_ns) {
            (Some(time), Some(total)) if total > 0 => {
                Some(time as f64 / total as f64 * 100.0)
            }
            _ => None,
        },
        "attempts": attempts,
    })
}

pub(super) fn render_object(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let rows = pg_stats::per_object_report(conn, &per_object_filter(filters))
        .map_err(|e| e.to_string())?;
    let views: Vec<RowView> = rows
        .iter()
        .map(|row| direction_time_view(object_row_view(row), filters.direction.as_deref()))
        .collect();
    render_rowview_body(
        conn,
        "object",
        filters,
        views,
        filters.kind.as_deref(),
        format,
    )
}

pub(super) fn render_allomorph(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let rows = pg_stats::per_allomorph_report(conn, &per_allomorph_filter(filters))
        .map_err(|e| e.to_string())?;
    let views: Vec<RowView> = rows
        .iter()
        .map(|row| direction_time_view(allomorph_row_view(row), filters.direction.as_deref()))
        .collect();
    render_rowview_body(
        conn,
        "allomorph",
        filters,
        views,
        filters.kind.as_deref(),
        format,
    )
}

pub(super) fn render_morpheme(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let rows = pg_stats::per_morpheme_report(conn, &per_morpheme_filter(filters))
        .map_err(|e| e.to_string())?;
    let views: Vec<RowView> = rows
        .iter()
        .map(|row| direction_time_view(morpheme_row_view(row), filters.direction.as_deref()))
        .collect();
    render_rowview_body(conn, "morpheme", filters, views, Some("lex_entry"), format)
}

pub(super) fn render_group(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let rows =
        pg_stats::per_kind_report(conn, &per_kind_filter(filters)).map_err(|e| e.to_string())?;
    let views: Vec<RowView> = rows
        .iter()
        .map(|row| direction_time_view(kind_row_view(row), filters.direction.as_deref()))
        .collect();
    render_rowview_body(
        conn,
        "group",
        filters,
        views,
        filters.kind.as_deref(),
        format,
    )
}

pub(super) fn word_report_meta(
    conn: &rusqlite::Connection,
    filters: &Filters,
    rows: usize,
    shown: usize,
    time_ns: i64,
    work: Option<i64>,
) -> Result<serde_json::Value, String> {
    let (grammar_hash, engine) = run_identity(conn)?;
    let mut meta = serde_json::json!({
        "meta": true,
    "schema": crate::formats::STATS_ROWS.schema,
    "schemaVersion": crate::formats::STATS_ROWS.schema_version,
        "orientation": "word",
        "grammar_hash": grammar_hash,
        "engine": engine,
        "filters": filters_json(filters),
        "totals": {"rows": rows, "rows_shown": shown, "time_ns": time_ns, "work": work},
        "unmeasured": if work.is_some() { serde_json::json!({}) } else { serde_json::json!({"work": "engine=foma never records it"}) },
    });
    add_cache_capabilities(conn, &mut meta)?;
    Ok(meta)
}

pub(super) fn render_word(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let mut rows = pg_stats::per_word_report(conn).map_err(|e| e.to_string())?;
    let cache_has_words = !rows.is_empty();
    if let Some(w) = filters.word.as_deref() {
        rows.retain(|r| r.form == w);
    }
    if rows.is_empty() {
        let reason = match (filters.word.as_deref(), cache_has_words) {
            (Some(w), true) => format!("stats: no word named {w} found in this cache\n"),
            (_, false) => "stats: cache has no recorded words\n".to_string(),
            (None, true) => unreachable!("unfiltered rows are nonempty when the cache has words"),
        };
        return empty_output(conn, "word", filters, reason, format);
    }
    if filters.exclude_censored {
        rows.retain(|r| !r.capped && !r.timed_out);
    }
    if rows.is_empty() {
        let reason = match filters.word.as_deref() {
            Some(w) => format!("stats: word {w} is censored and excluded\n"),
            None => "stats: no uncensored words match this filter\n".to_string(),
        };
        return empty_output(conn, "word", filters, reason, format);
    }
    let (_, engine) = run_identity(conn)?;
    let work_measured = engine != "foma";
    let total_elapsed: i64 = rows.iter().map(|r| r.elapsed_ns).sum();
    let total_work: i64 = rows.iter().map(|r| r.work).sum();
    let shown_rows = filters.top_n.map_or(rows.len(), |n| n.min(rows.len()));
    let shown = rows.iter().take(shown_rows);
    match format {
        OutputFormat::Text => {
            let mut headers = vec!["form", "time_ms", "time%"];
            if work_measured {
                headers.extend(["work", "work%"]);
            }
            headers.extend(["passes", "capped", "timed_out", "invalid_shape"]);
            let table_rows: Vec<Vec<String>> = shown
                .map(|r| {
                    let mut row = vec![
                        r.form.clone(),
                        format!("{:.3}", r.elapsed_ns as f64 / 1e6),
                        fmt_pct(Some(r.elapsed_ns), Some(total_elapsed)),
                    ];
                    if work_measured {
                        row.push(r.work.to_string());
                        row.push(fmt_pct(Some(r.work), Some(total_work)));
                    }
                    row.extend([
                        r.passes.to_string(),
                        r.capped.to_string(),
                        r.timed_out.to_string(),
                        r.invalid_shape.to_string(),
                    ]);
                    row
                })
                .collect();
            let mut out = render_table(&headers, &table_rows);
            if !work_measured {
                out.insert_str(0, "note: engine=foma never records work; work and work% are omitted (this is not \"zero\")\n");
            }
            out.push_str(&format!(
                "TOTAL  {} word(s){}   time {:.3}ms (100.0% of matched word elapsed){}\n",
                rows.len(),
                if shown_rows < rows.len() {
                    format!(" ({shown_rows} shown)")
                } else {
                    String::new()
                },
                total_elapsed as f64 / 1e6,
                if work_measured {
                    format!("   work {total_work}")
                } else {
                    String::new()
                },
            ));
            Ok(out)
        }
        OutputFormat::Jsonl => {
            let meta = word_report_meta(
                conn,
                filters,
                rows.len(),
                shown_rows,
                total_elapsed,
                work_measured.then_some(total_work),
            )?;
            let mut lines = vec![serde_json::to_string(&meta).map_err(|e| e.to_string())?];
            for r in shown {
                let v = serde_json::json!({
                    "form": r.form,
                    "elapsed_ns": r.elapsed_ns,
                    "work": if work_measured { serde_json::json!(r.work) } else { serde_json::Value::Null },
                    "passes": r.passes,
                    "capped": r.capped,
                    "timed_out": r.timed_out,
                    "invalid_shape": r.invalid_shape,
                });
                lines.push(serde_json::to_string(&v).map_err(|e| e.to_string())?);
            }
            lines.push(String::new());
            Ok(lines.join("\n"))
        }
    }
}

pub(super) fn render_never_fires(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let (grammar_hash, engine) = run_identity(conn)?;
    if engine == "foma" {
        return match format {
            OutputFormat::Text => Ok(
                "engine=foma cannot measure never-fires; no object facts are recorded\n"
                    .to_string(),
            ),
            OutputFormat::Jsonl => {
                let mut value = serde_json::json!({
                    "meta": true,
                "schema": crate::formats::STATS_ROWS.schema,
                "schemaVersion": crate::formats::STATS_ROWS.schema_version,
                    "orientation": "never-fires",
                    "grammar_hash": grammar_hash,
                    "engine": engine,
                    "filters": filters_json(filters),
                    "totals": {"rows": 0, "attempts_by_kind": {}},
                    "unmeasured": {"never_fires": "engine=foma cannot measure it"},
                });
                add_cache_capabilities(conn, &mut value)?;
                Ok(format!(
                    "{}\n",
                    serde_json::to_string(&value).map_err(|e| e.to_string())?
                ))
            }
        };
    }
    let rows = pg_stats::never_fires_report(conn, &never_fires_filter(filters))
        .map_err(|e| e.to_string())?;
    if rows.is_empty() {
        let reason = empty_explanation(conn, filters.kind.as_deref())?;
        return empty_output(conn, "never-fires", filters, reason, format);
    }
    let mut attempts_by_kind: BTreeMap<String, i64> = BTreeMap::new();
    for row in &rows {
        *attempts_by_kind.entry(row.kind.clone()).or_insert(0) += row.attempts;
    }
    match format {
        OutputFormat::Text => {
            let headers = [
                "kind",
                "label",
                "identity_quality",
                "direction",
                "attempts",
                "attempts%",
            ];
            let table_rows: Vec<Vec<String>> = rows
                .iter()
                .map(|r| {
                    vec![
                        r.kind.clone(),
                        r.label.clone(),
                        r.identity_quality.clone(),
                        r.direction.clone(),
                        r.attempts.to_string(),
                        fmt_pct(
                            Some(r.attempts),
                            attempts_by_kind
                                .get(&r.kind)
                                .copied()
                                .map(Some)
                                .unwrap_or(None),
                        ),
                    ]
                })
                .collect();
            let mut out = format!(
                "# never-fires: attempted >= {} time(s) with zero outputs\n",
                pg_stats::NEVER_FIRES_DEFAULT_MIN_ATTEMPTS
            );
            out.push_str(&render_table(&headers, &table_rows));
            out.push_str(&format!(
                "TOTAL  {} object(s) never fired   attempts wasted {}\n",
                rows.len(),
                attempts_by_kind
                    .iter()
                    .map(|(kind, attempts)| format!("{kind} {attempts}"))
                    .collect::<Vec<_>>()
                    .join("  ")
            ));
            Ok(out)
        }
        OutputFormat::Jsonl => {
            let (grammar_hash, engine) = run_identity(conn)?;
            let mut meta = serde_json::json!({
                "meta": true,
            "schema": crate::formats::STATS_ROWS.schema,
            "schemaVersion": crate::formats::STATS_ROWS.schema_version,
                "orientation": "never-fires",
                "grammar_hash": grammar_hash,
                "engine": engine,
                "filters": filters_json(filters),
                "totals": {"rows": rows.len(), "attempts_by_kind": attempts_by_kind},
            });
            add_cache_capabilities(conn, &mut meta)?;
            let mut lines = vec![serde_json::to_string(&meta).map_err(|e| e.to_string())?];
            for r in &rows {
                let v = serde_json::json!({
                    "kind": r.kind,
                    "label": r.label,
                    "identity_quality": r.identity_quality,
                    "direction": r.direction,
                    "attempts": r.attempts,
                });
                lines.push(serde_json::to_string(&v).map_err(|e| e.to_string())?);
            }
            lines.push(String::new());
            Ok(lines.join("\n"))
        }
    }
}

pub(super) fn render_default(
    conn: &rusqlite::Connection,
    filters: &Filters,
) -> Result<String, String> {
    let mut out = render_word(conn, filters, OutputFormat::Text)?;
    out.push('\n');
    out.push_str(&render_object(conn, filters, OutputFormat::Text)?);

    let (_, engine) = run_identity(conn)?;
    let never_fires_rows =
        pg_stats::never_fires_report(conn, &pg_stats::NeverFiresFilter::default())
            .map_err(|e| e.to_string())?;
    if engine == "foma" || !never_fires_rows.is_empty() {
        out.push('\n');
        out.push_str(&render_never_fires(conn, filters, OutputFormat::Text)?);
    }
    Ok(out)
}

pub(super) fn render_gate(
    conn: &rusqlite::Connection,
    filters: &Filters,
    format: OutputFormat,
) -> Result<String, String> {
    let version: i64 = conn
        .query_row(
            "SELECT schema_version FROM cache_identity WHERE cache_id=1",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !pg_stats::supported_schema_version(version) {
        return Err(
            "gate statistics unmeasured in this legacy cache; record a new HC batch --stats".into(),
        );
    }
    let (measured, unmeasured, censored): (i64,i64,i64) = conn.query_row(
        "SELECT COALESCE(SUM(gates_measured),0), COALESCE(SUM(1-gates_measured),0), COALESCE(SUM(capped OR timed_out OR invalid_shape),0) FROM word WHERE (?1 IS NULL OR form=?1) AND (NOT ?2 OR NOT (capped OR timed_out OR invalid_shape))",
        rusqlite::params![filters.word, filters.exclude_censored], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).map_err(|e| e.to_string())?;
    let mut out = match format {
        OutputFormat::Text => format!("gate statistics: measured_words={measured}, unmeasured_words={unmeasured}, censored_words={censored}\n"),
        OutputFormat::Jsonl => {
            let (grammar_hash, engine) = run_identity(conn)?;
            let mut meta = serde_json::json!({"meta":true,"schema":crate::formats::STATS_ROWS.schema,"schemaVersion":crate::formats::STATS_ROWS.schema_version,"orientation":"gate","grammar_hash":grammar_hash,"engine":engine,"filters":filters_json(filters),"cache_schema_version":version,"measured_words":measured,"unmeasured_words":unmeasured,"censored_words":censored});
            add_cache_capabilities(conn, &mut meta)?;
            format!("{meta}\n")
        },
    };
    let mut stmt = conn.prepare(
        "SELECT o.key,o.kind,f.key,f.kind,f.label,f.mode,SUM(g.passed),SUM(g.blocked) FROM gate_fact g JOIN word w USING(word_id) JOIN object o USING(object_id) JOIN feature f USING(feature_id)
         WHERE w.gates_measured=1 AND (?1 IS NULL OR w.form=?1) AND (?2 IS NULL OR o.key=?2) AND (?3 IS NULL OR o.kind=?3) AND (NOT ?4 OR NOT (w.capped OR w.timed_out OR w.invalid_shape))
         GROUP BY g.object_id,g.feature_id ORDER BY SUM(g.blocked) DESC,o.kind,o.key,f.kind,f.key,f.mode LIMIT ?5"
    ).map_err(|e|e.to_string())?;
    let rows = stmt
        .query_map(
            rusqlite::params![
                filters.word,
                filters.object_key,
                filters.kind,
                filters.exclude_censored,
                filters.top_n.map(|n| n as i64).unwrap_or(-1)
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    let mut table = Vec::new();
    for row in rows {
        let (object, kind, feature, feature_kind, label, mode, passed, blocked) =
            row.map_err(|e| e.to_string())?;
        match format {
            OutputFormat::Text => table.push(vec![object,kind,feature,feature_kind,label,mode,passed.to_string(),blocked.to_string()]),
            OutputFormat::Jsonl => out.push_str(&format!("{}\n",serde_json::json!({"type":"row","object_key":object,"kind":kind,"feature_key":feature,"feature_kind":feature_kind,"label":label,"mode":mode,"passed":passed,"blocked":blocked}))),
        }
    }
    if matches!(format, OutputFormat::Text) {
        out.push_str(&render_table(
            &[
                "object",
                "kind",
                "feature",
                "feature_kind",
                "label",
                "mode",
                "passed",
                "blocked",
            ],
            &table,
        ));
    }
    Ok(out)
}
