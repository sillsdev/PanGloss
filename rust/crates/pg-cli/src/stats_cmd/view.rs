//! Query filters, engine omission policy, `RowView` projection, narrow/table layout, and totals.
use super::*;

// The `stats` subcommand: read-only, no grammar loaded.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReportGroup {
    Word,
    Object,
    Allomorph,
    Morpheme,
    Group,
    NeverFires,
    Gate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputFormat {
    Text,
    Jsonl,
}

#[derive(Default)]
pub(super) struct Filters {
    pub(super) kind: Option<String>,
    pub(super) object_key: Option<String>,
    pub(super) stratum_key: Option<String>,
    /// `"analysis"` or `"synthesis"`; validated at parse time, threaded through unchanged.
    pub(super) direction: Option<String>,
    /// Narrows to one word's own fact rows -- the find-the-bad-word-then-the-bad-rule workflow.
    pub(super) word: Option<String>,
    pub(super) top_n: Option<usize>,
    pub(super) sort: Option<pg_stats::SortKey>,
    pub(super) exclude_censored: bool,
    /// `--wide`: appends `work`/`work_steps` (object group only)/`not_applied`/`no_root`/`surface_mismatch`/`identity_quality`.
    pub(super) wide: bool,
    /// `--by-kind`: one section per kind, each with its share of the run's total time.
    pub(super) by_kind: bool,
}

pub(super) fn per_object_filter(f: &Filters) -> pg_stats::PerObjectFilter {
    pg_stats::PerObjectFilter {
        kind: f.kind.clone(),
        object_key: f.object_key.clone(),
        stratum_key: f.stratum_key.clone(),
        direction: f.direction.clone(),
        word: f.word.clone(),
        exclude_censored_words: f.exclude_censored,
        sort: f.sort.unwrap_or_default(),
    }
}

pub(super) fn per_allomorph_filter(f: &Filters) -> pg_stats::PerAllomorphFilter {
    pg_stats::PerAllomorphFilter {
        kind: f.kind.clone(),
        object_key: f.object_key.clone(),
        direction: f.direction.clone(),
        word: f.word.clone(),
        exclude_censored_words: f.exclude_censored,
    }
}

pub(super) fn per_kind_filter(f: &Filters) -> pg_stats::PerKindFilter {
    pg_stats::PerKindFilter {
        kind: f.kind.clone(),
        direction: f.direction.clone(),
        word: f.word.clone(),
        exclude_censored_words: f.exclude_censored,
    }
}

pub(super) fn per_morpheme_filter(f: &Filters) -> pg_stats::PerMorphemeFilter {
    pg_stats::PerMorphemeFilter {
        direction: f.direction.clone(),
        word: f.word.clone(),
        exclude_censored_words: f.exclude_censored,
    }
}

/// The CLI carries no general `--min-attempts` override; never-fires always uses its own internal default.
pub(super) fn never_fires_filter(f: &Filters) -> pg_stats::NeverFiresFilter {
    pg_stats::NeverFiresFilter {
        kind: f.kind.clone(),
        direction: f.direction.clone(),
        word: f.word.clone(),
        min_attempts: pg_stats::NEVER_FIRES_DEFAULT_MIN_ATTEMPTS,
        exclude_censored_words: f.exclude_censored,
    }
}

/// `None` for any per-kind `CounterSupport` other than `Measured`, both of which render `-` here.
pub(super) fn cell_value(kind: &str, counter: &str, value: i64) -> Option<i64> {
    let stats_kind: pg_stats::ObjectKind = kind.parse().unwrap_or_else(|_| {
        panic!("kind string from the cache must be a known ObjectKind: {kind}")
    });
    match pg_rules::stats::counter_support(stats_kind_to_rules_kind(stats_kind)?, counter) {
        pg_rules::stats::CounterSupport::Measured => Some(value),
        pg_rules::stats::CounterSupport::NotApplicable
        | pg_rules::stats::CounterSupport::NotWired => None,
    }
}

/// The seven per-object counters, in the fixed display/JSONL order.
pub(super) const ALL_COUNTERS: [&str; 7] = [
    "attempts",
    "work",
    "outputs",
    "not_applied",
    "no_root",
    "surface_mismatch",
    "uses",
];

/// Counters this cache's engine can never write into a `fact` row at all, uniform across every kind -- unlike `cell_value`'s per-kind masking, this drops the whole column.
pub(super) fn engine_omitted_counters(engine: &str) -> &'static [&'static str] {
    if engine == "foma" {
        &ALL_COUNTERS
    } else {
        &[]
    }
}

/// The text-mode note explaining an engine-level column omission; `None` when nothing is omitted.
pub(super) fn omitted_counters(engine: &str, orientation: &str) -> Vec<&'static str> {
    let mut omitted = engine_omitted_counters(engine).to_vec();
    if orientation == "object" && !omitted.is_empty() {
        omitted.push("work_steps");
    }
    omitted
}

pub(super) fn engine_omission_note(engine: &str, omitted: &[&str]) -> Option<String> {
    if omitted.is_empty() {
        return None;
    }
    Some(format!(
        "note: engine={engine} never records {}; those columns are omitted (this is not \"zero\")\n",
        omitted.join("/")
    ))
}

/// The JSONL meta line's `unmeasured` map: per omitted counter, why -- so a GUI need not guess.
pub(super) fn unmeasured_json(
    engine: &str,
    orientation: &str,
    omitted: &[&str],
) -> serde_json::Value {
    let map: serde_json::Map<String, serde_json::Value> = omitted
        .iter()
        .map(|c| {
            (
                c.to_string(),
                serde_json::Value::String(format!("engine={engine} never records it")),
            )
        })
        .collect();
    let mut map = map;
    if orientation == "allomorph" && engine != "foma" {
        for counter in ["attempts", "uses", "no_root"] {
            map.insert(
                counter.to_string(),
                serde_json::Value::String(format!(
                    "MorphRule named-allomorph rows have rule-level {counter} only"
                )),
            );
        }
    }
    serde_json::Value::Object(map)
}

/// Nulls every `RowView` field this cache's engine or report orientation cannot measure.
pub(super) fn apply_engine_omission(rows: Vec<RowView>, omitted: &[&str]) -> Vec<RowView> {
    if omitted.is_empty() {
        return rows;
    }
    let has = |c: &str| omitted.contains(&c);
    rows.into_iter()
        .map(|mut r| {
            if has("attempts") {
                r.attempts = None;
            }
            if has("work") {
                r.work = None;
            }
            if has("work_steps") {
                r.work_steps = None;
            }
            if has("outputs") {
                r.outputs = None;
            }
            if has("not_applied") {
                r.not_applied = None;
            }
            if has("no_root") {
                r.no_root = None;
            }
            if has("surface_mismatch") {
                r.surface_mismatch = None;
            }
            if has("uses") {
                r.uses = None;
                r.words = None;
            }
            r
        })
        .collect()
}

pub(super) fn render_table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.len());
        }
    }
    let mut out = String::new();
    for (i, h) in headers.iter().enumerate() {
        out.push_str(&format!("{:<width$}  ", h, width = widths[i]));
    }
    out.push('\n');
    for w in &widths {
        out.push_str(&"-".repeat(*w));
        out.push_str("  ");
    }
    out.push('\n');
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            out.push_str(&format!("{:<width$}  ", cell, width = widths[i]));
        }
        out.push('\n');
    }
    out
}

/// A shape-normalized row for the six counter-bearing orientations; `None` renders as `-`, whether that means "not applicable" or "unmeasured".
#[derive(Clone)]
pub(super) struct RowView {
    pub(super) label: String,
    pub(super) kind: Option<String>,
    pub(super) identity_quality: Option<String>,
    pub(super) self_time_ns: Option<i64>,
    pub(super) attempts: Option<i64>,
    pub(super) outputs: Option<i64>,
    pub(super) uses: Option<i64>,
    pub(super) work: Option<i64>,
    /// Parser work reservations: only the object orientation reports them, so every other orientation leaves this `None` and omits the field.
    pub(super) work_steps: Option<i64>,
    pub(super) not_applied: Option<i64>,
    pub(super) no_root: Option<i64>,
    pub(super) surface_mismatch: Option<i64>,
    /// Distinct words with at least one use of this object or allomorph: only the object and allomorph orientations report it, and it is `-` wherever `uses` is.
    pub(super) words: Option<i64>,
}

pub(super) fn object_row_view(r: &pg_stats::PerObjectRow) -> RowView {
    RowView {
        label: format!("{}: {}", r.kind, r.label),
        kind: Some(r.kind.clone()),
        identity_quality: Some(r.identity_quality.clone()),
        self_time_ns: self_time_value(&r.kind, r.self_time_ns),
        attempts: cell_value(&r.kind, "attempts", r.attempts),
        outputs: cell_value(&r.kind, "outputs", r.outputs),
        uses: cell_value(&r.kind, "uses", r.uses),
        work: cell_value(&r.kind, "work", r.work),
        work_steps: Some(r.work_steps),
        not_applied: cell_value(&r.kind, "not_applied", r.not_applied),
        no_root: cell_value(&r.kind, "no_root", r.no_root),
        surface_mismatch: cell_value(&r.kind, "surface_mismatch", r.surface_mismatch),
        words: cell_value(&r.kind, "uses", r.uses).map(|_| r.words),
    }
}

pub(super) fn allomorph_row_view(r: &pg_stats::PerAllomorphRow) -> RowView {
    RowView {
        label: format!(
            "{}: {} [{}]",
            r.object_kind, r.object_label, r.allomorph_label
        ),
        kind: Some(r.object_kind.clone()),
        identity_quality: None,
        self_time_ns: self_time_value(&r.object_kind, r.self_time_ns),
        attempts: if r.allomorph_key.is_some() && r.object_kind == "morph_rule" {
            None
        } else {
            cell_value(&r.object_kind, "attempts", r.attempts)
        },
        outputs: cell_value(&r.object_kind, "outputs", r.outputs),
        uses: if r.allomorph_key.is_some() && r.object_kind == "morph_rule" {
            None
        } else {
            cell_value(&r.object_kind, "uses", r.uses)
        },
        work: cell_value(&r.object_kind, "work", r.work),
        work_steps: None,
        not_applied: cell_value(&r.object_kind, "not_applied", r.not_applied),
        no_root: if r.allomorph_key.is_some() && r.object_kind == "morph_rule" {
            None
        } else {
            cell_value(&r.object_kind, "no_root", r.no_root)
        },
        surface_mismatch: cell_value(&r.object_kind, "surface_mismatch", r.surface_mismatch),
        words: if r.allomorph_key.is_some() && r.object_kind == "morph_rule" {
            None
        } else {
            cell_value(&r.object_kind, "uses", r.uses).map(|_| r.words)
        },
    }
}

pub(super) fn morpheme_row_view(r: &pg_stats::PerMorphemeRow) -> RowView {
    const KIND: &str = "lex_entry";
    RowView {
        label: r.morpheme_label.clone(),
        kind: Some(KIND.to_string()),
        identity_quality: None,
        self_time_ns: self_time_value(KIND, r.self_time_ns),
        attempts: cell_value(KIND, "attempts", r.attempts),
        outputs: cell_value(KIND, "outputs", r.outputs),
        uses: cell_value(KIND, "uses", r.uses),
        work: cell_value(KIND, "work", r.work),
        work_steps: None,
        not_applied: cell_value(KIND, "not_applied", r.not_applied),
        no_root: cell_value(KIND, "no_root", r.no_root),
        surface_mismatch: cell_value(KIND, "surface_mismatch", r.surface_mismatch),
        words: None,
    }
}

pub(super) fn kind_row_view(r: &pg_stats::PerKindRow) -> RowView {
    RowView {
        label: r.kind.clone(),
        kind: Some(r.kind.clone()),
        identity_quality: None,
        self_time_ns: self_time_value(&r.kind, r.self_time_ns),
        attempts: cell_value(&r.kind, "attempts", r.attempts),
        outputs: cell_value(&r.kind, "outputs", r.outputs),
        uses: cell_value(&r.kind, "uses", r.uses),
        work: cell_value(&r.kind, "work", r.work),
        work_steps: None,
        not_applied: cell_value(&r.kind, "not_applied", r.not_applied),
        no_root: cell_value(&r.kind, "no_root", r.no_root),
        surface_mismatch: cell_value(&r.kind, "surface_mismatch", r.surface_mismatch),
        words: None,
    }
}

pub(super) fn direction_time_view(mut view: RowView, direction: Option<&str>) -> RowView {
    let direction = match direction {
        Some("analysis") => Some(pg_rules::stats::Direction::Analysis),
        Some("synthesis") => Some(pg_rules::stats::Direction::Synthesis),
        _ => None,
    };
    if let (Some(kind), Some(direction)) = (view.kind.as_deref(), direction) {
        let stats_kind: pg_stats::ObjectKind = kind.parse().unwrap_or_else(|_| {
            panic!("kind string from the cache must be a known ObjectKind: {kind}")
        });
        if !stats_kind_to_rules_kind(stats_kind)
            .is_some_and(|kind| pg_rules::stats::self_time_supported_in_direction(kind, direction))
        {
            view.self_time_ns = None;
        }
    }
    view
}

/// Kinds paired with their summed `attempts`, heaviest first, ties broken by name for determinism.
pub(super) fn attempts_by_kind_desc(rows: &[RowView]) -> Vec<(Option<String>, Option<i64>)> {
    let mut totals: HashMap<Option<String>, (i64, bool)> = HashMap::new();
    for r in rows {
        let entry = totals.entry(r.kind.clone()).or_insert((0, false));
        if let Some(value) = r.attempts {
            entry.0 += value;
            entry.1 = true;
        }
    }
    let mut out: Vec<(Option<String>, Option<i64>)> = totals
        .into_iter()
        .map(|(kind, (total, any))| (kind, any.then_some(total)))
        .collect();
    out.sort_by(|a, b| {
        b.1.is_some()
            .cmp(&a.1.is_some())
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    out
}

/// Kinds in the order they first appear in `rows`, which is already the caller's sort order.
pub(super) fn kinds_in_row_order(rows: &[RowView]) -> Vec<Option<String>> {
    let mut seen: Vec<Option<String>> = Vec::new();
    for r in rows {
        if !seen.contains(&r.kind) {
            seen.push(r.kind.clone());
        }
    }
    seen
}

/// Percentage denominators, taken from every matched row rather than from a `--top` excerpt.
pub(super) struct Denominators {
    /// Global: measured self time means the same thing whatever kind produced it.
    pub(super) total_time_ns: Option<i64>,
    /// Per kind, because a rule's `attempts` is an invocation while a lexical entry's is a candidate materialization: one cross-kind share compares different units.
    pub(super) attempts_by_kind: HashMap<Option<String>, Option<i64>>,
}

impl Denominators {
    pub(super) fn of(rows: &[RowView]) -> Self {
        Denominators {
            total_time_ns: sum_optional(rows.iter().map(|r| r.self_time_ns)),
            attempts_by_kind: attempts_by_kind_desc(rows).into_iter().collect(),
        }
    }

    pub(super) fn attempts_of(&self, kind: &Option<String>) -> Option<i64> {
        self.attempts_by_kind.get(kind).copied().flatten()
    }
}

/// Denominators are arguments, never sums of `rows`: `rows` may be a `--top` excerpt, and a share of an excerpt is not the share a reader reads it as. `omitted` drops a counter's column (and its derived `%`/`amp` columns) entirely, rather than merely masking its cells -- see `engine_omitted_counters`.
pub(super) fn render_narrow(
    rows: &[RowView],
    wide: bool,
    denoms: &Denominators,
    omitted: &[&str],
) -> (Vec<&'static str>, Vec<Vec<String>>) {
    let show = |c: &str| !omitted.contains(&c);
    let show_attempts = show("attempts");
    let show_amp = show_attempts && show("outputs");
    let show_uses = show("uses");
    let show_work = show("work");
    let show_work_steps = show("work_steps") && rows.iter().any(|r| r.work_steps.is_some());
    let show_words = show_uses && rows.iter().any(|r| r.words.is_some());
    let show_not_applied = show("not_applied");
    let show_no_root = show("no_root");
    let show_surface_mismatch = show("surface_mismatch");

    let mut headers: Vec<&'static str> = vec!["label", "time_ms", "time%"];
    if show_attempts {
        headers.push("attempts");
        headers.push("attempts%");
    }
    if show_amp {
        headers.push("amp");
    }
    if show_uses {
        headers.push("uses");
    }
    if wide {
        if show_work {
            headers.push("work");
        }
        if show_work_steps {
            headers.push("work_steps");
        }
        if show_not_applied {
            headers.push("not_applied");
        }
        if show_no_root {
            headers.push("no_root");
        }
        if show_surface_mismatch {
            headers.push("surface_mismatch");
        }
        headers.push("identity_quality");
    }
    if show_words {
        headers.push("words");
    }
    let table_rows = rows
        .iter()
        .map(|r| {
            let mut cells = vec![
                r.label.clone(),
                fmt_ms(r.self_time_ns),
                fmt_pct(r.self_time_ns, denoms.total_time_ns),
            ];
            if show_attempts {
                cells.push(fmt_opt_i64(r.attempts));
                cells.push(fmt_pct(r.attempts, denoms.attempts_of(&r.kind)));
            }
            if show_amp {
                cells.push(fmt_amp(r.attempts, r.outputs));
            }
            if show_uses {
                cells.push(fmt_opt_i64(r.uses));
            }
            if wide {
                if show_work {
                    cells.push(fmt_opt_i64(r.work));
                }
                if show_work_steps {
                    cells.push(fmt_opt_i64(r.work_steps));
                }
                if show_not_applied {
                    cells.push(fmt_opt_i64(r.not_applied));
                }
                if show_no_root {
                    cells.push(fmt_opt_i64(r.no_root));
                }
                if show_surface_mismatch {
                    cells.push(fmt_opt_i64(r.surface_mismatch));
                }
                cells.push(
                    r.identity_quality
                        .clone()
                        .unwrap_or_else(|| "-".to_string()),
                );
            }
            if show_words {
                cells.push(fmt_opt_i64(r.words));
            }
            cells
        })
        .collect();
    (headers, table_rows)
}

pub(super) fn row_view_to_json(r: &RowView) -> serde_json::Value {
    let amp = match (r.attempts, r.outputs) {
        (Some(a), Some(o)) if a > 0 => Some(o as f64 / a as f64),
        _ => None,
    };
    let mut row = serde_json::json!({
        "label": r.label,
        "kind": r.kind,
        "identity_quality": r.identity_quality,
        "time_ns": r.self_time_ns,
        "attempts": r.attempts,
        "outputs": r.outputs,
        "amp": amp,
        "uses": r.uses,
        "work": r.work,
        "not_applied": r.not_applied,
        "no_root": r.no_root,
        "surface_mismatch": r.surface_mismatch,
    });
    if let Some(work_steps) = r.work_steps {
        row["work_steps"] = work_steps.into();
    }
    if let Some(words) = r.words {
        row["words"] = words.into();
    }
    row
}

/// The totals/attribution line printed under every orientation: row count, row-time sum, and its "N% attributed" check against cached word elapsed time, narrowed by `--word` when selected.
pub(super) struct TotalsSummary {
    /// Every row the filters matched, whether or not `--top` displayed it.
    pub(super) matched_rows: usize,
    pub(super) shown_rows: usize,
    pub(super) total_time_ns: Option<i64>,
    /// Per kind, in descending count order: one cross-kind `attempts` sum adds different units.
    pub(super) attempts_by_kind: Vec<(Option<String>, Option<i64>)>,
    pub(super) total_uses: Option<i64>,
    pub(super) comparison_elapsed_ns: i64,
    pub(super) comparison_is_word: bool,
}

impl TotalsSummary {
    /// `rows` must be the full matched set; `shown_rows` only narrows what the table displayed.
    pub(super) fn from_rows(
        rows: &[RowView],
        shown_rows: usize,
        comparison_elapsed_ns: i64,
        comparison_is_word: bool,
    ) -> Self {
        TotalsSummary {
            matched_rows: rows.len(),
            shown_rows,
            total_time_ns: sum_optional(rows.iter().map(|r| r.self_time_ns)),
            attempts_by_kind: attempts_by_kind_desc(rows),
            total_uses: sum_optional(rows.iter().map(|r| r.uses)),
            comparison_elapsed_ns,
            comparison_is_word,
        }
    }

    pub(super) fn attributed_pct(&self) -> Option<f64> {
        self.total_time_ns.and_then(|total| {
            (self.comparison_elapsed_ns > 0)
                .then_some(total as f64 / self.comparison_elapsed_ns as f64 * 100.0)
        })
    }

    /// `attempts a  b  c` across kinds, or a bare count when every row shares one kind.
    pub(super) fn attempts_text(&self) -> String {
        match self.attempts_by_kind.as_slice() {
            [] => "-".to_string(),
            [(_, Some(n))] => n.to_string(),
            [(_, None)] => "-".to_string(),
            many => many
                .iter()
                .map(|(kind, n)| format!("{} {}", kind.as_deref().unwrap_or("-"), fmt_opt_i64(*n)))
                .collect::<Vec<_>>()
                .join("  "),
        }
    }

    /// Named so a truncated table can never read as the whole of what matched.
    pub(super) fn shown_note(&self) -> String {
        if self.shown_rows < self.matched_rows {
            format!(" ({} shown)", self.shown_rows)
        } else {
            String::new()
        }
    }

    pub(super) fn text_line(&self) -> String {
        format!(
            "TOTAL  {} row(s){}   time {} ({} attributed of {:.3}ms comparison elapsed {})   attempts {}   uses {}\n",
            self.matched_rows,
            self.shown_note(),
            self.total_time_ns
                .map(|value| format!("{:.3}ms", value as f64 / 1e6))
                .unwrap_or_else(|| "-".to_string()),
            self.attributed_pct()
                .map(|value| format!("{value:.1}%"))
                .unwrap_or_else(|| "-".to_string()),
            self.comparison_elapsed_ns as f64 / 1e6,
            if self.comparison_is_word {
                "for selected word"
            } else {
                "across cached words"
            },
            self.attempts_text(),
            fmt_opt_i64(self.total_uses),
        )
    }

    pub(super) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "rows": self.matched_rows,
            "rows_shown": self.shown_rows,
            "time_ns": self.total_time_ns,
            "attempts_by_kind": self
                .attempts_by_kind
                .iter()
                .map(|(k, n)| {
                    (
                        k.clone().unwrap_or_else(|| "-".to_string()),
                        serde_json::json!(n),
                    )
                })
                .collect::<serde_json::Map<String, serde_json::Value>>(),
            "uses": self.total_uses,
            "comparisonElapsedNs": self.comparison_elapsed_ns,
            "comparisonScope": if self.comparison_is_word {
                "selected_word"
            } else {
                "cached_words"
            },
            "attributed_pct": self.attributed_pct(),
        })
    }
}
