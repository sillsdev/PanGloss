//! `pangloss` — the standalone CLI mirroring C# `hc batch`'s TSV protocol so parity diffs against
//! managed golden runs are line-for-line comparable.
//!
//! `batch <grammar.xml> <words.txt> [--out <out.tsv>] [--work-cap N|unbounded] [--word-mem-cap-mib N] [--capture-cap-mib N|unbounded] [--word-timeout-ms N] [--threads N] [--analyses <path>] [--always-enforce-final-templates[=true|false]]`
//! loads the grammar once and parses every word, writing the `BatchCommand`-compatible TSV.
//! `--analyses` additionally writes one FieldWorks `ParseAnalysis` JSONL row per input case while
//! preserving partial projections when a cap or timeout fires.
//! `--work-cap N` bounds the work of one word: the running total of work steps across analysis,
//! lookup and confirmation. Omitted, it defaults to `DEFAULT_WORK_CAP` (5,000,000,000) so every
//! batch terminates deterministically; `--work-cap unbounded` opts back into no bound at all.
//! See `docs/research/per-word-search-work-cap.md` for its counting contract and evidence.
//! `--word-mem-cap-mib` independently bounds counted retained parser state (100 MiB by default;
//! 0 disables it). A stopped word reports `MEMCAP`, and the batch continues.
//!
//! ## `--word-timeout-ms`
//! A second, independent bound: `--work-cap` bounds the *amount* of work, but work is not a
//! time measure — some pathological words legitimately spend far longer per work step than
//! others (heavier narrowing/expansion analysis), so a work cap alone cannot bound wall-clock
//! time per word. `--word-timeout-ms N` arms a wall-clock deadline on the same shared
//! `pg_rules::stratum::WordBudget` the work cap already uses; whichever bound fires first wins,
//! and each is reported distinctly — a work-cap-exhausted word writes a `CAP` status row (its
//! signature column is the partial, unconfirmed signature reached before the cap fired, kept for
//! inspection, never a result) alongside the same `CAP` marker on stderr, while a timed-out word
//! writes a `TIMEOUT` row with signature `-`. Omitted (the default) is a complete no-op: no clock
//! is ever read, and every existing invocation's output is unchanged.
//!
//! ## `--threads` and the two TSV-writing modes
//! C#'s own `BatchCommand` has two mutually exclusive dispatch modes with genuinely different TSV
//! behavior:
//! - `RunSequential` (no `--parallel` flag): one word at a time, each line written and flushed
//!   immediately, preceded by a `{idx}\t{word}\tSTARTED` sentinel — crash-resumable, needed by an
//!   interruptible, resumable full-corpus run (e.g. an overnight batch that has historically
//!   crashed a host mid-run).
//! - `RunParallel` (`--parallel[:N]`, `Parallel.ForEach`): results are buffered into an
//!   index-ordered array (`rows[i] = ...`) and the whole file is written **once, sequentially, in
//!   original order** only after every word has finished. No `STARTED` line is ever written in
//!   this mode — there is nothing to resume mid-run.
//!
//! `--threads N` here maps onto that split by **value**, not by flag presence: `--threads 1`
//! (the default-shaped case) keeps the exact legacy per-line/`STARTED`/flush loop — preserving
//! crash-resumability for exactly this kind of long-running resumable batch. `--threads N` for
//! `N > 1` routes through `pg_parse::hc_parse_batch` and writes the buffered result in original
//! order with no `STARTED` lines, mirroring `RunParallel` exactly. This is a deliberate Rust-side
//! choice (C# keys the split on flag presence; we key it on thread count).
//!
//! ## `import` and `.json`/`.fwdata`/`.fwbackup` grammar dispatch
//! `import <project.fwdata/.fwbackup> [--out <out.json>]` runs `pg_fwdata::import_file` and writes the resulting
//! `pg_snapshot::Snapshot::to_json()` to `--out <out.json>`. `ImportReport` warnings (dangling refs,
//! unsupported constructs, log-and-skip decisions) and `Snapshot::validate()` warnings (dangling
//! GUID cross-references *within* the snapshot) are printed to stderr, clearly labeled and kept
//! separate since they come from different stages of the pipeline. A fatal provenance issue
//! refuses publication because the resulting snapshot omitted required source data; nonfatal
//! warnings remain visible while import can complete.
//!
//! ## `fst-health` (see `fst_health.rs`'s own doc for the full contract)
//! `fst-health <grammar> [--out <out.json>]` runs the cheap, grammar-only
//! `pg_foma::characterization::characterization_findings` pass and writes one canonical
//! `pg_foma_backend::health::HealthReport`. It never compiles a backend or evaluates a corpus; corpus
//! measurements belong to a separate post-build operation over an explicitly completed artifact.
//! `--out` omitted prints the JSON to stdout.
//!
//! `fst-verify <grammar> <words> [--out <tsv>] [--report-out <path>]` compares complete
//! FST-plus-confirmation and plain HC-Rust analysis sets. See `docs/formats/fst-verify.md`.
//!
//! ## `grammar-health` (see `grammar_health.rs`'s own doc for the full contract)
//! `grammar-health <grammar> [--out <out.json>] [--fw-project <project>] [--log-guids]
//! [--stored-analyses bounded|all|off] [--shadowed [--include-selectable]]` runs the ported
//! `hc-*` HermitCrab grammar-authoring checks
//! (`pg_grammar::grammar_health::check_grammar_health`) and prints/writes a versioned JSON
//! report. A separate report from `fst-health`: this one asks whether the grammar is
//! well-formed for its author, not whether a compiled FST is production-ready.
//!
//! Every other subcommand that takes a grammar path (`parse`, `batch`, `generate`)
//! now dispatches on the path's extension via `load_grammar`: `.xml` (or anything else) is the
//! legacy HC-XML path (`pg_grammar::load`, unchanged, no warnings); `.json` loads a `pg-snapshot`
//! `Snapshot` (`Snapshot::from_json`) and compiles it (`pg_grammar::compile_project`); `.fwdata/.fwbackup`
//! imports the FieldWorks project file directly, in-memory, then compiles it -- no intermediate
//! JSON file is written (run the `import` subcommand first if you want to keep the snapshot
//! around, e.g. to inspect it or reuse it without re-importing every time). Compile/import
//! warnings from `.json`/`.fwdata/.fwbackup` dispatch are always printed to stderr, never stdout --
//! `batch`'s TSV rows are parity-sensitive against C# goldens, so warnings must never be
//! interleaved into that output stream.
// `forbid` relaxes only under `alloc-trace` (dev-only, default off): its counting allocator needs one `unsafe impl GlobalAlloc`.
#![cfg_attr(not(feature = "alloc-trace"), forbid(unsafe_code))]

#[cfg(feature = "alloc-trace")]
mod alloc_trace;
mod analyze_text_cmd;
#[cfg(feature = "old-fst")]
mod batch_prefilter;
mod batch_query;
mod batch_result_cache;
mod batch_rules;
mod batch_spans;
mod diagnostics_out;
mod formats;
mod retire;
#[cfg(test)]
#[path = "../tests/scratch_support.rs"]
mod test_scratch;
#[cfg(test)]
mod test_support;
mod without;

use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[cfg(test)]
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

use pg_grammar::model::{Grammar, LexEntryId, MRuleId, MorphRuleDef};
use pg_parse::{
    hc_parse_batch,
    parse_morph::{
        project_parse_analysis, ParseAnalysis, PARSE_ANALYSIS_PROFILE,
        PARSE_ANALYSIS_SCHEMA_VERSION,
    },
    GenMorpheme, Morpher, WordAnalysis,
};
use pg_stats::{StatsProfile, WorkCap};

#[derive(Clone, Default)]
struct BatchParseCounter {
    #[cfg(test)]
    fires: Arc<AtomicUsize>,
}

impl BatchParseCounter {
    fn record(&self) {
        #[cfg(test)]
        self.fires.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn count(&self) -> usize {
        self.fires.load(Ordering::Relaxed)
    }
}

pub(crate) mod build_info;
mod compile_failure;
#[cfg(feature = "cost-calibration")]
mod cost_calibrate;
mod cost_compare;
mod engine;
mod export_hc_xml_cmd;
mod facts_cmd;
#[cfg(feature = "old-fst")]
mod fst_batch;
#[cfg(feature = "old-fst")]
mod fst_engine;
mod generate_request;
mod readings_histogram;
#[cfg(feature = "foma-tools")]
mod screen_cmd;
#[cfg(feature = "foma-tools")]
mod screen_query;
// `pub` changes nothing for a binary crate; it marks these moved library modules' long docs as interface for comment-hygiene.
#[cfg(feature = "old-fst")]
pub mod backend_report;
#[cfg(feature = "old-fst")]
mod coverage;
#[cfg(feature = "old-fst")]
mod fst_health;
#[cfg(feature = "old-fst")]
mod fst_verify;
// `pub`: see `backend_report`'s note above -- marks this bin module's long docs as interface for comment-hygiene.
mod cli_args;
mod cli_error;
mod diagnostic;
mod generate_batch;
mod generate_target;
pub mod grammar_health;
#[cfg(feature = "old-fst")]
mod make_report;
mod pack;
mod phonology_examples;
#[cfg(feature = "old-fst")]
mod plan_diagram;
#[cfg(feature = "old-fst")]
pub mod readiness_policy;
#[cfg(feature = "old-fst")]
pub mod readiness_verdict;
#[cfg(feature = "old-fst")]
mod recipe_optimize;
mod rich_trace;
mod serve;
mod serve_effects;
mod serve_generate;
mod serve_inventory;
mod serve_match;
mod serve_shadowed;
mod stats_cmd;
mod stats_manifest;
mod stored_analysis_health;
mod surface;
mod surface_detail;
mod trace_render;
mod why_not_cmd;
mod why_not_suite;

/// The result status shared by batch and serve; timeout counts are wall-clock dependent.
fn outcome_status(outcome: &pg_parse::ParseOutcome) -> &'static str {
    if outcome.invalid_shape {
        "SKIPPED"
    } else if outcome.timed_out {
        "TIMEOUT"
    } else if outcome.capture_capped || outcome.word_mem_capped {
        "MEMCAP"
    } else if outcome.capped {
        "CAP"
    } else {
        "ok"
    }
}

#[derive(serde::Serialize)]
struct ParseAnalysisBatchRow {
    schema: &'static str,
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    index: usize,
    word: String,
    #[serde(rename = "elapsedMs")]
    elapsed_ms: u128,
    capped: bool,
    #[serde(rename = "timedOut")]
    timed_out: bool,
    #[serde(rename = "invalidShape")]
    invalid_shape: bool,
    analyses: Vec<ReadingOut>,
    unavailable: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completion: Option<engine::Completion>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    query: Option<batch_query::RowFields>,
}

/// One reading; `morphSpans` is present only under `--morph-spans`, and the flattened `morphs` keep their own key order.
#[derive(serde::Serialize)]
struct ReadingRow {
    #[serde(flatten)]
    analysis: ParseAnalysis,
    #[serde(rename = "morphSpans", skip_serializing_if = "Option::is_none")]
    morph_spans: Option<serde_json::Value>,
    #[serde(rename = "rulesFired", skip_serializing_if = "Option::is_none")]
    rules_fired: Option<serde_json::Value>,
}

/// A reading as written: the plain v1 shape, or the `--query-fields` shape with entry and signature members.
#[derive(serde::Serialize)]
#[serde(untagged)]
enum ReadingOut {
    Plain(ReadingRow),
    Query(batch_query::QueryReading),
}

/// What a row writer needs of the per-reading reports a batch run asked for: which of them to write, and the rule identities `--rules-fired` names rules by.
#[derive(Clone, Copy)]
struct RowReports<'a> {
    reports: &'a pg_parse::morpher::ReadingReports,
    morph_spans: bool,
    rules: Option<&'a batch_rules::RuleReport<'a>>,
}

fn projected_analyses(
    outcome: &pg_parse::ParseOutcome,
    grammar: &Grammar,
    reports: Option<&RowReports<'_>>,
    query: bool,
) -> (Vec<ReadingOut>, Vec<String>) {
    if outcome.invalid_shape {
        return (Vec::new(), Vec::new());
    }
    let mut analyses = Vec::with_capacity(outcome.structured.len());
    let mut unavailable = Vec::new();
    for (index, analysis) in outcome.structured.iter().enumerate() {
        let spans = reports
            .filter(|r| r.morph_spans)
            .map(|r| batch_spans::render(r.reports.spans.get(index).and_then(Option::as_ref)));
        let rules = reports.and_then(|r| {
            r.rules.map(|rules| {
                rules.render(
                    r.reports
                        .rules_fired
                        .get(index)
                        .map_or(&[][..], Vec::as_slice),
                )
            })
        });
        if query {
            match pg_parse::parse_morph::project_parse_analysis_with_morphemes(analysis, grammar) {
                Ok(projected) => analyses.push(ReadingOut::Query(batch_query::reading(
                    analysis, projected, grammar, spans, rules,
                ))),
                Err(error) => unavailable.push(error.to_string()),
            }
            continue;
        }
        match project_parse_analysis(analysis, grammar) {
            Ok(projected) => analyses.push(ReadingOut::Plain(ReadingRow {
                analysis: projected,
                morph_spans: spans,
                rules_fired: rules,
            })),
            Err(error) => unavailable.push(error.to_string()),
        }
    }
    (analyses, unavailable)
}

// Only the fst batch and tests write rows without spans.
#[cfg_attr(not(any(test, feature = "old-fst")), allow(dead_code))]
fn write_parse_analysis_row<W: Write>(
    w: &mut W,
    index: usize,
    word: &str,
    elapsed_ms: u128,
    outcome: &pg_parse::ParseOutcome,
    grammar: &Grammar,
    engine: Option<engine::Engine>,
) -> std::io::Result<()> {
    write_parse_analysis_row_spans(
        w, index, word, elapsed_ms, outcome, grammar, engine, None, None,
    )
}

#[allow(clippy::too_many_arguments)]
fn write_parse_analysis_row_spans<W: Write>(
    w: &mut W,
    index: usize,
    word: &str,
    elapsed_ms: u128,
    outcome: &pg_parse::ParseOutcome,
    grammar: &Grammar,
    engine: Option<engine::Engine>,
    reports: Option<&RowReports<'_>>,
    query: Option<batch_query::QueryFields>,
) -> std::io::Result<()> {
    let (analyses, unavailable) = projected_analyses(outcome, grammar, reports, query.is_some());
    let query =
        query.map(|fields| batch_query::row_fields(fields, outcome, &analyses, &unavailable));
    let row = ParseAnalysisBatchRow {
        schema: PARSE_ANALYSIS_PROFILE,
        schema_version: PARSE_ANALYSIS_SCHEMA_VERSION,
        index,
        word: word.to_string(),
        elapsed_ms,
        capped: outcome.capped,
        timed_out: outcome.timed_out,
        invalid_shape: outcome.invalid_shape,
        analyses,
        unavailable,
        completion: engine.map(|engine| engine::Completion::new(engine, outcome)),
        query,
    };
    serde_json::to_writer(&mut *w, &row)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    w.write_all(b"\n")
}

fn path_key(path: &std::path::Path) -> std::path::PathBuf {
    if path.exists() {
        return fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    }
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let parent = if parent.is_absolute() {
        parent.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(parent)
    };
    let parent = fs::canonicalize(&parent).unwrap_or(parent);
    parent.join(path.file_name().unwrap_or_default())
}

fn same_path(left: &std::path::Path, right: &std::path::Path) -> bool {
    if left == right {
        return true;
    }
    // A hard link gives one file two paths, so existing files are compared by identity, not spelling.
    if let (Some(left_id), Some(right_id)) = (
        pg_worker_containment::file_identity(left),
        pg_worker_containment::file_identity(right),
    ) {
        return left_id == right_id;
    }
    #[cfg(windows)]
    {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Refuses a TSV output path that would overwrite the grammar or the word list.
pub(crate) fn reject_tsv_path_collisions(
    grammar_path: &str,
    words_path: &str,
    out_path: &str,
) -> Result<(), String> {
    let out_key = path_key(std::path::Path::new(out_path));
    for (label, path) in [("grammar", grammar_path), ("word list", words_path)] {
        if same_path(&out_key, &path_key(std::path::Path::new(path))) {
            return Err(format!(
                "<out.tsv> path cannot overwrite {label} path: {out_path}"
            ));
        }
    }
    Ok(())
}

fn reject_analysis_path_collisions(
    grammar_path: &str,
    words_path: &str,
    out_path: Option<&str>,
    analyses_path: &str,
    cache_path: Option<&str>,
) -> Result<(), String> {
    let analyses_key = path_key(std::path::Path::new(analyses_path));
    for (label, path) in [
        ("grammar", Some(grammar_path)),
        ("word list", Some(words_path)),
        ("TSV output", out_path),
    ]
    .into_iter()
    .filter_map(|(label, path)| Some((label, path?)))
    {
        let other_key = path_key(std::path::Path::new(path));
        if same_path(&analyses_key, &other_key) {
            return Err(format!(
                "--analyses path cannot overwrite {label} path: {analyses_path}"
            ));
        }
    }
    if let Some(cache_path) = cache_path {
        let cache_key = path_key(std::path::Path::new(cache_path));
        if same_path(&analyses_key, &cache_key) {
            return Err(format!(
                "--analyses path cannot overwrite stats cache path: {analyses_path}"
            ));
        }
    }
    Ok(())
}

fn reject_frozen_stats_path_collisions(
    grammar_path: &str,
    words_path: &str,
    out_path: Option<&str>,
    analyses_path: Option<&str>,
    cache_path: &str,
    manifest_path: &str,
) -> Result<(), String> {
    let mut paths = vec![
        ("grammar", grammar_path),
        ("word list", words_path),
        ("stats cache", cache_path),
        ("stats manifest", manifest_path),
    ];
    if let Some(out_path) = out_path {
        paths.push(("TSV output", out_path));
    }
    if let Some(analyses_path) = analyses_path {
        paths.push(("analyses output", analyses_path));
    }
    for (index, (label, path)) in paths.iter().enumerate() {
        let key = path_key(std::path::Path::new(path));
        for (other_label, other_path) in paths.iter().skip(index + 1) {
            if same_path(&key, &path_key(std::path::Path::new(other_path))) {
                return Err(format!(
                    "stats manifest path collision: {label} and {other_label} resolve to the same path"
                ));
            }
        }
    }
    Ok(())
}

/// A runaway guard, never a tuning knob: 5,000,000,000 work steps, the cap a 50,000,000-attempt limit implied at 100 work steps per attempt.
const DEFAULT_WORK_CAP: WorkCap =
    WorkCap::Finite(std::num::NonZeroU64::new(5_000_000_000).unwrap());

/// The limit on one `generate` run, in work steps and seed choices alike.
const DEFAULT_GENERATION_WORK_CAP: usize = 50_000_000;

fn parse_work_cap(value: &str) -> Result<WorkCap, String> {
    value.parse::<WorkCap>().map_err(cli_error::usage)
}

/// `--capture-cap-mib N|unbounded`: MiB of matcher capture state one word may hold at once, as the byte ceiling `Morpher::with_capture_cap` takes.
fn parse_capture_cap(value: &str) -> Result<Option<usize>, String> {
    if value == "unbounded" {
        return Ok(None);
    }
    value
        .parse::<usize>()
        .ok()
        .and_then(|mib| mib.checked_mul(1024 * 1024))
        .map(Some)
        .ok_or_else(|| {
            crate::cli_error::usage({
                format!("invalid --capture-cap-mib: {value} (expected MiB or \"unbounded\")")
            })
        })
}

fn parse_word_mem_cap(value: &str) -> Result<Option<usize>, String> {
    if value == "unbounded" {
        return Ok(None);
    }
    let mib = value.parse::<usize>().map_err(|_| {
        crate::cli_error::usage(format!(
            "invalid --word-mem-cap-mib: {value} (expected MiB or 0)"
        ))
    })?;
    if mib == 0 {
        return Ok(None);
    }
    mib.checked_mul(1024 * 1024).map(Some).ok_or_else(|| {
        crate::cli_error::usage(format!(
            "invalid --word-mem-cap-mib: {value} (expected MiB or 0)"
        ))
    })
}

/// Allocator-level ground truth for `docs/research/word-memory-trace.md`; off unless built with `--features alloc-trace`.
#[cfg(feature = "alloc-trace")]
#[global_allocator]
static GLOBAL_ALLOC: pg_cost::oom::OomExit<alloc_trace::CountingAlloc> =
    pg_cost::oom::OomExit(alloc_trace::CountingAlloc(std::alloc::System));

/// The allocator under the byte counter: mimalloc, which gives each worker thread its own heap (peak memory grows with `--threads`); wasm32 keeps the system allocator.
#[cfg(all(not(feature = "alloc-trace"), not(target_arch = "wasm32")))]
type BaseAllocator = mimalloc::MiMalloc;
#[cfg(all(not(feature = "alloc-trace"), target_arch = "wasm32"))]
type BaseAllocator = std::alloc::System;

/// Inert until `--cost-column` or `cost-calibrate` turns counting on.
#[cfg(not(feature = "alloc-trace"))]
#[global_allocator]
static GLOBAL_ALLOC: pg_cost::oom::OomExit<pg_cost::CountingAllocator<BaseAllocator>> =
    pg_cost::oom::OomExit(pg_cost::CountingAllocator(BaseAllocator {}));

#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(pg_stats::cache::staged::STAGE_CLEANUP_ARG.as_ref()) {
        let Some(directory) = args.next().filter(|_| args.next().is_none()) else {
            return ExitCode::FAILURE;
        };
        return match pg_stats::cache::staged::clean_up_stage(std::path::Path::new(&directory)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("stats staging cleanup: {error}");
                ExitCode::FAILURE
            }
        };
    }
    // The analysis cascade recurses to the depth of a word's unapplication chain, which on heavy corpus words exceeds the default 8 MiB main-thread stack, so the whole batch runs on a worker thread with a generous stack.
    std::thread::Builder::new()
        .stack_size(1 << 30) // 1 GiB
        .spawn(run)
        .expect("spawn worker")
        .join()
        .expect("worker panicked")
}

fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if let Some(command) = args.get(1) {
        pg_cost::oom::set_command(command);
    }
    force_allocation_failure_for_test();
    match args.get(1).map(String::as_str) {
        Some("--version") | Some("-V") => {
            println!("pangloss {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--describe") => surface::run_describe(&args[2..]),
        Some("describe") => surface::top_usage_error(
            "the `describe` subcommand was removed: run `pangloss --describe`",
        ),
        Some("--help") | Some("-h") => surface::run_top_help(),
        Some(name) => match surface::find_command(name) {
            Some(_) if cli_args::wants_help(&args[2..]) => surface::run_command_help(name),
            Some(spec) => (spec.handler)(&args[2..]),
            None => surface::top_usage_error(&format!("unknown command `{name}`")),
        },
        None => surface::top_usage_error("missing command"),
    }
}

/// Test hook: `PANGLOSS_TEST_FORCE_ALLOC_FAILURE` makes the run request an allocation no allocator can grant, so a test can see the out-of-memory exit.
fn force_allocation_failure_for_test() {
    if std::env::var_os("PANGLOSS_TEST_FORCE_ALLOC_FAILURE").is_some() {
        drop(std::hint::black_box(Vec::<u8>::with_capacity(
            isize::MAX as usize,
        )));
    }
}

/// `import <project.fwdata/.fwbackup> [--out <out.json>]`: runs `pg-fwdata` over a FieldWorks project file and writes the snapshot only when its import provenance has no fatal issue; tolerated warnings and snapshot-validation warnings remain visible under separate headings.
#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn run_import(args: &[String]) -> Result<(), String> {
    let cli = cli_args::parse("import", args)?;
    let [fwdata_path] = cli.positionals() else {
        unreachable!("the parser enforces import's one positional");
    };
    let out_path = cli.value("--out");

    let (snapshot, report) = pg_fwdata::import_file(std::path::Path::new(fwdata_path))
        .map_err(|e| format!("import {fwdata_path}: {e}"))?;

    if compile_failure::CompileFailure::import_has_fatal_issues(&snapshot.conversion_provenance) {
        let failure = compile_failure::CompileFailure::from_import_provenance(
            fwdata_path,
            &snapshot.conversion_provenance,
        );
        return Err(serde_json::to_string(&failure)
            .map_err(|error| format!("serialize import refusal: {error}"))?);
    }

    let validate_warnings = snapshot.validate();
    grammar_health::echo_import_report(&report.warnings, &validate_warnings);
    diagnostics_out::record_load(&report.warnings);
    diagnostics_out::record_load(&validate_warnings);

    match out_path {
        Some(out_path) => {
            fs::write(out_path, snapshot.to_json()).map_err(|e| format!("write {out_path}: {e}"))?
        }
        None => println!("{}", snapshot.to_json()),
    }
    eprintln!(
        "import complete: {} lex entries, {} phonemes -> {}",
        snapshot.lexicon.entries.len(),
        snapshot.phonology.phonemes.len(),
        out_path.unwrap_or("stdout")
    );
    Ok(())
}

struct LoadedGrammar {
    grammar: Grammar,
    warnings: Vec<pg_snapshot::Warning>,
    stored_analyses: Vec<pg_fwdata::StoredAnalysis>,
    metadata: Option<rich_trace::TraceMetadata>,
    stats_identity: LoadedStatsIdentity,
    substrate: pg_grammar::compile::issues::SubstrateReport,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StatsIdentityRequest {
    None,
    Reusable,
    Frozen,
}

enum LoadedStatsIdentity {
    None,
    Reusable(String),
    Frozen(stats_manifest::SourceIdentity),
}

/// What a FieldWorks import produced, kept for `grammar-health --snapshot-out`/`--facts-out` so the
/// one import also yields the files `import` and `facts` would. Filled right after the import and
/// before the compile, so a compile refusal still leaves it behind, as `import` alone would.
#[derive(Default)]
pub(crate) struct ImportCapture {
    /// The snapshot JSON; `None` when the import has a fatal issue.
    pub snapshot_json: Option<String>,
    pub import_refused: bool,
    /// Set by the caller that will write facts: keep the compile's results for it, when reusing them is safe.
    pub keep_compile: bool,
    /// The successful compile's results, kept only when the snapshot JSON parses back to an equal Snapshot.
    pub compiled: Option<pg_facts::CompiledParts>,
    reuse_compile: bool,
    capture_diagnostic_slots: bool,
    diagnostic_slots: diagnostic::SlotBindings,
}

fn load_grammar_impl(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    load_grammar_capturing(path, capture_metadata, stats_request, None)
}

pub(crate) fn load_grammar_capturing(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
    capture: Option<&mut ImportCapture>,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    match load_grammar_unrecorded(path, capture_metadata, stats_request, capture) {
        Ok(loaded) => {
            diagnostics_out::record_load(&loaded.warnings);
            Ok(loaded)
        }
        Err(compile_failure::GrammarLoadError::Compile(failure)) => {
            diagnostics_out::record_items(&failure.diagnostics);
            Err(compile_failure::GrammarLoadError::Compile(failure))
        }
        Err(other) => Err(other),
    }
}

fn load_grammar_unrecorded(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
    mut capture: Option<&mut ImportCapture>,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let t_phase = Instant::now();
    match ext {
        "json" => {
            let json = if capture_metadata {
                let bytes = fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
                String::from_utf8(bytes).map_err(|e| format!("read {path}: {e}"))?
            } else {
                fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?
            };
            // Release the fingerprint's generic JSON tree before allocating the typed Snapshot.
            let frozen_hashes = (stats_request == StatsIdentityRequest::Frozen)
                .then(|| stats_manifest::SnapshotSourceHashes::from_source(&json));
            let snapshot = pg_snapshot::Snapshot::from_json(&json)
                .map_err(|e| format!("parse snapshot {path}: {e}"))?;
            drop(json);
            serve::record_ms(&serve::IMPORT_MS, t_phase);
            let stats_identity = match stats_request {
                StatsIdentityRequest::None => LoadedStatsIdentity::None,
                StatsIdentityRequest::Reusable => {
                    LoadedStatsIdentity::Reusable(snapshot.grammar_hash())
                }
                StatsIdentityRequest::Frozen => LoadedStatsIdentity::Frozen(
                    frozen_hashes
                        .expect("frozen stats computed source hashes")?
                        .with_snapshot(&snapshot),
                ),
            };
            let t_compile = Instant::now();
            let output = if capture
                .as_ref()
                .is_some_and(|capture| capture.capture_diagnostic_slots)
            {
                pg_grammar::compile_project_with_options_and_import_warnings(
                    &snapshot,
                    Default::default(),
                    std::iter::empty(),
                )
            } else {
                pg_grammar::compile_project_grammar_only_with_import_warnings(
                    &snapshot,
                    Default::default(),
                    std::iter::empty(),
                )
            }
            .map_err(|error| {
                compile_failure::GrammarLoadError::Compile(Box::new(
                    compile_failure::CompileFailure::new(path, error, Some(&snapshot)),
                ))
            })?;
            serve::record_ms(&serve::COMPILE_MS, t_compile);
            if let Some(capture) = capture.filter(|capture| capture.capture_diagnostic_slots) {
                capture.diagnostic_slots =
                    diagnostic::SlotBindings::from_decisions(&output.load_decisions);
            }
            let metadata =
                capture_metadata.then(|| rich_trace::metadata_from_snapshot(snapshot, "snapshot"));
            Ok(LoadedGrammar {
                grammar: output.grammar,
                warnings: output.warnings,
                stored_analyses: Vec::new(),
                metadata,
                stats_identity,
                substrate: output.substrate,
            })
        }
        _ if ext.eq_ignore_ascii_case("fwdata") || ext.eq_ignore_ascii_case("fwbackup") => {
            let source_bytes = if stats_request == StatsIdentityRequest::Frozen {
                Some(fs::read(path).map_err(|e| format!("read {path}: {e}"))?)
            } else {
                None
            };
            // The facts export (a capture) and frozen stats fingerprint the full snapshot, provenance included, so only a plain load goes lean.
            let imported = if capture
                .as_ref()
                .is_some_and(|capture| !capture.capture_diagnostic_slots)
                || source_bytes.is_some()
            {
                pg_fwdata::import_file(std::path::Path::new(path))
            } else {
                pg_fwdata::import_file_lean(std::path::Path::new(path))
            };
            let (snapshot, report) = imported.map_err(|e| format!("import {path}: {e}"))?;
            serve::record_ms(&serve::IMPORT_MS, t_phase);
            if let Some(capture) = capture
                .as_deref_mut()
                .filter(|capture| !capture.capture_diagnostic_slots)
            {
                capture.import_refused = compile_failure::CompileFailure::import_has_fatal_issues(
                    &snapshot.conversion_provenance,
                );
                if !capture.import_refused {
                    let json = snapshot.to_json();
                    capture.reuse_compile = capture.keep_compile
                        && pg_snapshot::Snapshot::from_json(&json)
                            .is_ok_and(|parsed| parsed == snapshot);
                    capture.snapshot_json = Some(json);
                }
            }
            let stored_analyses = report.stored_analyses;
            if let Some(source_bytes) = source_bytes.as_deref() {
                let bytes_after_import =
                    fs::read(path).map_err(|e| format!("read {path} after import: {e}"))?;
                if bytes_after_import != source_bytes {
                    return Err(format!(
                        "source changed while importing {path}; refusing to identify a different input"
                    )
                    .into());
                }
            }
            let stats_identity = match stats_request {
                StatsIdentityRequest::None => LoadedStatsIdentity::None,
                StatsIdentityRequest::Reusable if ext == "fwdata" => {
                    LoadedStatsIdentity::Reusable(snapshot.grammar_hash())
                }
                StatsIdentityRequest::Reusable => {
                    // Reusable archive and mixed-case project identities hash the original file.
                    let bytes = fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
                    LoadedStatsIdentity::Reusable(stats_manifest::sha256_hex(&bytes))
                }
                StatsIdentityRequest::Frozen => LoadedStatsIdentity::Frozen(
                    stats_manifest::SourceIdentity::from_imported_snapshot(
                        source_bytes
                            .as_deref()
                            .expect("frozen stats read source bytes"),
                        &snapshot,
                    )?,
                ),
            };
            let mut import_warnings = report.warnings;
            import_warnings.extend(snapshot.validate());
            let t_compile = Instant::now();
            let compiled = if capture
                .as_ref()
                .is_some_and(|capture| capture.reuse_compile || capture.capture_diagnostic_slots)
            {
                pg_grammar::compile_project_with_options_and_import_warnings(
                    &snapshot,
                    Default::default(),
                    import_warnings,
                )
            } else {
                pg_grammar::compile_project_grammar_only_with_import_warnings(
                    &snapshot,
                    Default::default(),
                    import_warnings,
                )
            };
            let output = compiled.map_err(|error| {
                compile_failure::GrammarLoadError::Compile(Box::new(
                    compile_failure::CompileFailure::new(path, error, Some(&snapshot)),
                ))
            })?;
            serve::record_ms(&serve::COMPILE_MS, t_compile);
            if let Some(capture) = capture
                .as_deref_mut()
                .filter(|capture| capture.capture_diagnostic_slots)
            {
                capture.diagnostic_slots =
                    diagnostic::SlotBindings::from_decisions(&output.load_decisions);
            }
            if let Some(capture) = capture.filter(|capture| capture.reuse_compile) {
                capture.compiled = Some(pg_facts::CompiledParts {
                    inventory: output.inventory,
                    decisions: output.load_decisions,
                    compile_issues: output.issues,
                    environment_resolutions: output.environment_resolutions,
                    compiled_outputs: output.compiled_outputs,
                    compiled_mappings: output.compiled_mappings,
                    compiled_allomorph_order: output.compiled_allomorph_order,
                    allomorph_gates: output.allomorph_gates,
                    allomorph_output_ids: output.allomorph_output_ids,
                });
            }
            let metadata =
                capture_metadata.then(|| rich_trace::metadata_from_snapshot(snapshot, "fwdata"));
            Ok(LoadedGrammar {
                grammar: output.grammar,
                warnings: output.warnings,
                stored_analyses,
                metadata,
                stats_identity,
                substrate: output.substrate,
            })
        }
        _ => {
            let (xml, hash) = if capture_metadata {
                let bytes = fs::read(path).map_err(|e| format!("read {path}: {e}"))?;
                let hash = stats_manifest::sha256_hex(&bytes);
                let xml = String::from_utf8(bytes).map_err(|e| format!("read {path}: {e}"))?;
                (xml, Some(hash))
            } else {
                (
                    fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?,
                    None,
                )
            };
            let stats_identity = match stats_request {
                StatsIdentityRequest::None => LoadedStatsIdentity::None,
                StatsIdentityRequest::Reusable => {
                    LoadedStatsIdentity::Reusable(stats_manifest::sha256_hex(xml.as_bytes()))
                }
                StatsIdentityRequest::Frozen => {
                    LoadedStatsIdentity::Frozen(stats_manifest::SourceIdentity::from_hc_xml(&xml)?)
                }
            };
            let grammar = pg_grammar::load(&xml).map_err(|error| {
                compile_failure::GrammarLoadError::Compile(Box::new(
                    compile_failure::CompileFailure::new(path, error, None),
                ))
            })?;
            let metadata = hash.map(|hash| rich_trace::metadata_from_xml(&grammar, hash));
            let warnings = pg_grammar::char_def_skip_warnings(&grammar);
            Ok(LoadedGrammar {
                grammar,
                warnings,
                stored_analyses: Vec::new(),
                metadata,
                stats_identity,
                substrate: Default::default(),
            })
        }
    }
}

pub(crate) fn load_grammar(path: &str) -> Result<(Grammar, Vec<pg_snapshot::Warning>), String> {
    let loaded = load_grammar_impl(path, false, StatsIdentityRequest::None)
        .map_err(|error| error.into_command_error())?;
    grammar_health::echo_substrate_report(&loaded.substrate);
    Ok((loaded.grammar, loaded.warnings))
}

pub(crate) fn load_grammar_with_trace_metadata(
    path: &str,
) -> Result<
    (
        Grammar,
        Vec<pg_snapshot::Warning>,
        rich_trace::TraceMetadata,
    ),
    String,
> {
    let (grammar, warnings, metadata) = load_grammar_for_serve(path)?;
    Ok((grammar, warnings, metadata))
}

/// `load_grammar_with_trace_metadata` that also keeps the project's stored analyses, which `serve`'s `health` op compares; empty for a snapshot or grammar XML.
pub(crate) fn load_grammar_for_serve(
    path: &str,
) -> Result<
    (
        Grammar,
        Vec<pg_snapshot::Warning>,
        rich_trace::TraceMetadata,
    ),
    String,
> {
    let loaded = load_grammar_impl(path, true, StatsIdentityRequest::None)
        .map_err(|error| error.into_command_error())?;
    let metadata = loaded
        .metadata
        .ok_or_else(|| "rich trace metadata was not captured".to_string())?;
    grammar_health::echo_substrate_report(&loaded.substrate);
    Ok((loaded.grammar, loaded.warnings, metadata))
}
fn load_diagnostic_grammar(
    path: &str,
) -> Result<(LoadedGrammar, diagnostic::SlotBindings), String> {
    let mut capture = ImportCapture {
        capture_diagnostic_slots: true,
        ..Default::default()
    };
    let loaded = load_grammar_capturing(path, true, StatsIdentityRequest::None, Some(&mut capture))
        .map_err(|error| diagnostic::error("compile", error))?;
    grammar_health::echo_substrate_report(&loaded.substrate);
    Ok((loaded, capture.diagnostic_slots))
}

/// `parse <grammar> <word> [flags...]`: traces, glosses, and/or realizes exactly one word's analyses. Flag semantics are detailed in the top-level usage banner; `--gloss`/`--natural-gloss` never touch the `word\tsignature` parity line, and a missing default-resolved realize-map sidecar degrades to empty while an explicitly named one failing is a hard error.
fn run_parse(args: &[String]) -> Result<(), String> {
    let parsed = cli_args::parse("parse", args)?;
    diagnostic::with_options(&parsed, run_parse_impl)
}

#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn run_parse_impl(
    parsed: &cli_args::Parsed,
    diagnostic: Option<diagnostic::Options<'_>>,
) -> Result<(), String> {
    let mut trace_dest: Option<Option<String>> = None; // None = --trace not given; Some(None) = stdout; Some(Some(path)) = file
    let mut json_trace = false;
    let mut trace_details = false;
    let mut gloss = false;
    let mut natural_gloss: Option<String> = None;
    let mut realize_map_arg: Option<String> = None;
    let mut guess_arg: Option<bool> = None;
    let mut redundant_deletions_arg: Option<bool> = None;
    let mut work_cap = DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    let mut word_timeout = None;
    let mut without_arg: Option<Vec<String>> = None;
    let mut rule_costs: Option<usize> = None;

    for flag in parsed.flags() {
        match flag.name {
            "--rule-costs" => {
                rule_costs = Some(match flag.value.as_deref() {
                    None => rich_trace::DEFAULT_RULE_COSTS,
                    Some(n) => n.parse::<usize>().ok().filter(|n| *n >= 1).ok_or_else(|| {
                        crate::cli_error::usage("--rule-costs must be a positive integer")
                    })?,
                });
            }
            "--without" => {
                retire::merge_ids(
                    &mut without_arg,
                    retire::parse_ids(flag.arg(), "--without")?,
                );
            }
            "--trace" => trace_dest = Some(flag.value.clone()),
            "--json" => json_trace = true,
            "--trace-details" => trace_details = true,
            "--gloss" => gloss = true,
            "--natural-gloss" => natural_gloss = Some(flag.arg().to_string()),
            "--realize-map" => realize_map_arg = Some(flag.arg().to_string()),
            "--guess" => guess_arg = parsed.boolean("--guess"),
            "--remove-redundant-deletion-unapplications" => {
                redundant_deletions_arg =
                    parsed.boolean("--remove-redundant-deletion-unapplications");
            }
            "--work-cap" => work_cap = parse_work_cap(flag.arg())?,
            "--word-mem-cap-mib" => word_mem_cap = parse_word_mem_cap(flag.arg())?,
            "--word-timeout-ms" => {
                word_timeout = Some(Duration::from_millis(flag.arg().parse::<u64>().map_err(
                    |_| crate::cli_error::usage("--word-timeout-ms must be an integer"),
                )?));
            }
            // The rejection-trace flags are read by `diagnostic::with_options`.
            _ => {}
        }
    }
    if diagnostic.is_some() && (trace_dest.is_some() || trace_details) {
        return Err(diagnostic::error(
            "unsupported",
            "legacy trace cannot be combined with rejection trace",
        ));
    }
    if without_arg.is_some() && (diagnostic.is_some() || trace_details) {
        return Err(crate::cli_error::usage(
            "--without cannot be combined with --trace-details or a rejection trace",
        ));
    }
    if rule_costs.is_some()
        && (diagnostic.is_some()
            || (trace_dest.is_some() && !trace_details)
            || without_arg.is_some())
    {
        return Err(crate::cli_error::usage(
            "--rule-costs cannot be combined with --trace without --trace-details, --without or a rejection trace"
                ));
    }
    if json_trace && trace_dest.is_none() {
        return Err(crate::cli_error::usage(
            "--json writes the trace as JSON, so it needs --trace",
        ));
    }
    rich_trace::validate_details(
        trace_dest.is_some(),
        json_trace,
        trace_details,
        gloss || natural_gloss.is_some(),
    )?;
    if let Some(v) = &natural_gloss {
        if v != "eng" {
            return Err(format!(
                "unsupported --natural-gloss value: {v} (supported: eng)"
            ));
        }
    }
    let [grammar_path, word] = parsed.positionals() else {
        unreachable!("the parser enforces parse's two positionals");
    };

    let mut diagnostic_slots = None;
    let (grammar, warnings, trace_metadata) = if let Some(options) = &diagnostic {
        options.distinct_from(
            std::iter::once(grammar_path.as_str()).chain(realize_map_arg.as_deref()),
        )?;
        let (loaded, slots) = load_diagnostic_grammar(grammar_path)?;
        diagnostic_slots = Some(slots);
        (
            loaded.grammar,
            loaded.warnings,
            loaded.metadata.expect("diagnostic grammar identity"),
        )
    } else if trace_details {
        load_grammar_with_trace_metadata(grammar_path)?
    } else if let Some(ids) = &without_arg {
        let (grammar, warnings) = retire::load_without(grammar_path, ids, "--without")?;
        (grammar, warnings, rich_trace::TraceMetadata::default())
    } else {
        let (grammar, warnings) = load_grammar(grammar_path)?;
        (grammar, warnings, rich_trace::TraceMetadata::default())
    };
    grammar_health::echo_load_warnings(&warnings);
    // --natural-gloss=eng setup built once up front, since neither the embedded table nor the sidecar map depends on the word being parsed.
    let natural: Option<(pg_realize::TableRealizer, pg_realize::RealizeMap)> = match &natural_gloss
    {
        None => None,
        Some(_) => {
            let realizer = pg_realize::TableRealizer::new()
                .map_err(|e| format!("load embedded natural-gloss assets: {e}"))?;
            let map = load_realize_map(grammar_path, realize_map_arg.as_deref())?;
            Some((realizer, map))
        }
    };

    let morpher = with_guess_override(
        with_redundant_deletions_override(
            Morpher::new(&grammar, work_cap.as_morpher_cap())
                .with_word_timeout(word_timeout)
                .with_word_mem_cap(word_mem_cap),
            redundant_deletions_arg,
        ),
        guess_arg,
    );
    let opts = morpher.project_parse_options();
    let guess = guess_arg == Some(true);

    if let Some(dest) = trace_dest {
        let sink = if trace_details {
            pg_rules::trace::TreeTraceSink::with_failure_context()
        } else {
            pg_rules::trace::TreeTraceSink::new()
        };
        if trace_details {
            let started = Instant::now();
            let (outcome, rows) = morpher.parse_word_traced_with_stats(word, &opts, &sink);
            let rendered = rich_trace::render(
                &grammar,
                &sink,
                sink.root(),
                word,
                &outcome,
                &rows,
                started.elapsed(),
                &trace_metadata,
                rule_costs,
            )?;
            match dest {
                None => print!("{rendered}"),
                Some(path) => {
                    fs::write(&path, rendered).map_err(|e| format!("write {path}: {e}"))?
                }
            }
            return Ok(());
        }
        let outcome = morpher.parse_word_traced(word, &opts, &sink);
        println!("{}\t{}", word, outcome.signature());
        print_guessed_line(guess, outcome.guessed);
        if !json_trace {
            println!("{}", work_line(outcome.work_steps, work_cap));
        }
        print_realize_lines(&grammar, &outcome.structured, word, gloss, natural.as_ref());

        let rendered = match sink.root() {
            Some(root) if json_trace => trace_render::render_json(&grammar, &sink, root),
            Some(root) => trace_render::render_text(&grammar, &sink, root),
            None => String::new(), // no strata / invalid shape: nothing was ever traced
        };
        match dest {
            None => print!("{rendered}"),
            Some(path) => fs::write(&path, rendered).map_err(|e| format!("write {path}: {e}"))?,
        }
        if let Some(note) = incomplete_parse_note(&outcome) {
            eprintln!("pangloss parse: {note}");
        }
    } else {
        let mut costs_line = None;
        let outcome = if let Some(options) = diagnostic {
            let identity = diagnostic::identity(
                &grammar,
                &trace_metadata,
                diagnostic_slots.as_ref().expect("diagnostic slot bindings"),
            )?;
            let mut trace = diagnostic::Run::begin(
                options,
                identity,
                diagnostic::SearchOptions {
                    guess: opts.guess_root,
                    final_templates: grammar.always_enforce_final_templates,
                    work_cap,
                    timeout_ms: word_timeout.map(|time| time.as_millis() as u64),
                    memory_bytes: word_mem_cap,
                    capture_bytes: None,
                },
                diagnostic::Scope {
                    source: word,
                    row_count: 1,
                    start: 0,
                },
            )?;
            let (outcome, row) = trace.parse(&morpher, &opts, 0, word);
            trace.write_row(row)?;
            trace.finish()?;
            outcome
        } else if let Some(top_n) = rule_costs {
            let (outcome, rows) = morpher.parse_word_with_stats(word, &opts);
            costs_line = Some(rich_trace::rule_costs_json(
                &grammar,
                &pg_grammar::stats_identity::StatsIdentityCatalog::new(&grammar),
                &rows,
                &outcome,
                top_n,
            )?);
            outcome
        } else {
            morpher.parse_word_opts(word, &opts)
        };
        println!("{}\t{}", word, outcome.signature());
        print_guessed_line(guess, outcome.guessed);
        if let Some(costs) = costs_line {
            println!("ruleCosts:\t{costs}");
        }
        print_realize_lines(&grammar, &outcome.structured, word, gloss, natural.as_ref());
        if let Some(note) = incomplete_parse_note(&outcome) {
            eprintln!("pangloss parse: {note}");
        }
    }
    Ok(())
}

/// The text-trace `work:` line: the word's work steps, the same count `--work-cap` bounds and `batch --work-columns` writes.
fn work_line(work_steps: usize, work_cap: WorkCap) -> String {
    match work_cap {
        WorkCap::Finite(cap) => format!("work:\t{work_steps} of {cap}"),
        WorkCap::Unbounded => format!("work:\t{work_steps} of unbounded"),
    }
}

/// The stderr note for a parse the search stopped on: an honest non-answer, so the exit stays 0.
fn incomplete_parse_note(outcome: &pg_parse::ParseOutcome) -> Option<String> {
    let flags: Vec<_> = [
        (outcome.capped, "capped"),
        (outcome.timed_out, "timed_out"),
        (outcome.invalid_shape, "invalid_shape"),
    ]
    .into_iter()
    .filter_map(|(present, flag)| present.then_some(flag))
    .collect();
    (!flags.is_empty()).then(|| {
        format!(
            "parse incomplete: {}; stdout is diagnostic, not a confirmed result",
            flags.join(", ")
        )
    })
}

/// Marks a guessed result so it is never indistinguishable from a confirmed one: a stdout `guessed:` line right after the parity line when `--guess` was passed, otherwise a stderr note, so stdout keeps the layout of a run without `--guess`.
#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn print_guessed_line(guess_requested: bool, guessed: bool) {
    if guess_requested {
        println!("guessed:\t{guessed}");
    } else if guessed {
        eprintln!("{GUESSED_NOTE}");
    }
}

/// The stderr marker for analyses guessed because the project, not the command line, enabled guessing.
pub(crate) const GUESSED_NOTE: &str = "note: these analyses were guessed from a lexical pattern, not found in the lexicon; the project's GuessRoots setting enabled guessing, and --guess=false turns it off";

/// Applies an explicit `--remove-redundant-deletion-unapplications[=false]`; without one the morpher keeps Machine's default, on.
pub(crate) fn with_redundant_deletions_override<'g>(
    morpher: Morpher<'g>,
    arg: Option<bool>,
) -> Morpher<'g> {
    match arg {
        Some(on) => morpher.with_remove_redundant_deletion_unapplications(on),
        None => morpher,
    }
}

/// Applies an explicit `--guess`/`--guess=false`; without one the morpher keeps the project's `GuessRoots`.
pub(crate) fn with_guess_override<'g>(
    morpher: Morpher<'g>,
    guess_arg: Option<bool>,
) -> Morpher<'g> {
    match guess_arg {
        Some(guess) => morpher.with_guess_roots(guess),
        None => morpher,
    }
}

/// For each analysis, optionally prints a `gloss:` line then an `eng:` line, interleaved per analysis (not two separate passes) so a reader can tell which `eng:` line goes with which `gloss:` line; reads `.structured`, not `.analyses`, since `gloss_bundle` needs numeric morpheme ordinals.
fn print_realize_lines(
    grammar: &Grammar,
    structured: &[WordAnalysis],
    word: &str,
    gloss: bool,
    natural: Option<&(pg_realize::TableRealizer, pg_realize::RealizeMap)>,
) {
    for analysis in structured {
        let bundle = pg_realize::gloss_bundle(grammar, analysis);
        if gloss {
            println!("gloss:\t{}", pg_realize::leipzig(&bundle, word));
        }
        if let Some((realizer, map)) = natural {
            let ir = pg_realize::to_ir(&bundle, map, word);
            let realization = pg_realize::Realizer::realize(realizer, &ir);
            if realization.residue.is_empty() {
                println!("eng:\t{}", realization.text);
            } else {
                println!(
                    "eng:\t{} ({})",
                    realization.text,
                    realization.residue.join("-")
                );
            }
        }
    }
}

/// Resolves and loads the `--natural-gloss=eng` sidecar map: an explicit `--realize-map` path wins when given, else the default is derived from the grammar path's stem; an explicit path or a parse failure is a hard error, but a missing default-resolved path degrades to `RealizeMap::empty()`.
fn load_realize_map(
    grammar_path: &str,
    explicit_arg: Option<&str>,
) -> Result<pg_realize::RealizeMap, String> {
    let (path, explicit) = match explicit_arg {
        Some(p) => (std::path::PathBuf::from(p), true),
        None => (default_realize_map_path(grammar_path), false),
    };
    if !path.exists() {
        if explicit {
            return Err(crate::cli_error::usage(format!(
                "--realize-map file not found: {}",
                path.display()
            )));
        }
        return Ok(pg_realize::RealizeMap::empty());
    }
    let text = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    pg_realize::RealizeMap::parse(&text).map_err(|e| format!("parse {}: {e}", path.display()))
}

/// `<grammar-dir>/<grammar-stem-with-"-hc"-suffix-stripped>-realize.toml`.
fn default_realize_map_path(grammar_path: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(grammar_path);
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let stem = stem.strip_suffix("-hc").unwrap_or(stem);
    dir.join(format!("{stem}-realize.toml"))
}

/// Version 5 removes the `steps` column from `--work-columns`, which now writes only `work_steps`; `--cost-column` writes `work_steps` then `cost`, so the two layouts differ by field count.
pub(crate) const BATCH_TSV_VERSION: u32 = 5;

/// The columns a `batch` result row carries after `signature`.
struct BatchRowTail {
    completion: Option<engine::Completion>,
    partials: Option<String>,
    /// `Some(guessed)` only when `--guess` or `--guess=true` was passed, never for a project's own `GuessRoots`.
    guessed: Option<bool>,
    /// `Some(work_steps)` only when `--work-columns` was passed.
    work_steps: Option<usize>,
    cost: Option<BatchCost>,
}

enum BatchCost {
    Measured(u64),
    TraceInstrumented,
}

impl BatchRowTail {
    fn new(flags: BatchRowFlags, outcome: &pg_parse::ParseOutcome) -> Self {
        Self {
            completion: flags
                .engine
                .map(|engine| engine::Completion::new(engine, outcome)),
            partials: flags
                .partials
                .then(|| serde_json::to_string(&outcome.partials).expect("partial serialization")),
            guessed: flags.guess.then_some(outcome.guessed),
            work_steps: (flags.work_columns || flags.cost_column).then_some(outcome.work_steps),
            cost: flags.cost_column.then(|| {
                if flags.trace_rejections {
                    BatchCost::TraceInstrumented
                } else {
                    BatchCost::Measured(
                        outcome
                            .cost
                            .expect("--cost-column turned cost measurement on before parsing")
                            .cost(),
                    )
                }
            }),
        }
    }
}

/// The batch flags that add optional TSV columns.
#[derive(Clone, Copy)]
struct BatchRowFlags {
    engine: Option<engine::Engine>,
    partials: bool,
    guess: bool,
    work_columns: bool,
    cost_column: bool,
    trace_rejections: bool,
}

/// Writes one `idx word elapsed_ms status signature [guessed] [work_steps] [cost]` row; see `docs/formats/batch-tsv.md`.
fn write_batch_row<W: Write>(
    w: &mut W,
    idx: usize,
    word: &str,
    elapsed_ms: u128,
    status: &str,
    signature: &str,
    tail: BatchRowTail,
) -> std::io::Result<()> {
    write!(w, "{idx}\t{word}\t{elapsed_ms}\t{status}\t{signature}")?;
    if let Some(guessed) = tail.guessed {
        write!(w, "\t{guessed}")?;
    }
    if let Some(partials) = tail.partials {
        write!(w, "\t{partials}")?;
    }
    if let Some(completion) = tail.completion {
        write!(w, "\t{}", serde_json::to_string(&completion)?)?;
    }
    if let Some(work_steps) = tail.work_steps {
        write!(w, "\t{work_steps}")?;
    }
    match tail.cost {
        Some(BatchCost::Measured(cost)) => write!(w, "\t{cost}")?,
        Some(BatchCost::TraceInstrumented) => write!(w, "\t-")?,
        None => {}
    }
    writeln!(w)
}

fn parse_stats_profile(value: &str) -> Result<StatsProfile, String> {
    match value {
        "full" => Ok(StatsProfile::Full),
        "word-only" => Ok(StatsProfile::WordOnly),
        _ => Err(crate::cli_error::usage(format!(
            "invalid --stats-profile {value:?} (expected full or word-only)"
        ))),
    }
}

fn parse_partials(value: &str) -> Result<u8, String> {
    match value.parse::<u8>() {
        Ok(limit @ 1..=3) => Ok(limit),
        _ => Err(crate::cli_error::usage(
            "--partials must be between 1 and 3",
        )),
    }
}

/// The parallel batch dispatch for a run that guesses roots, since `hc_parse_batch` has no `ParseOptions` parameter and so cannot express "guess on"; deliberately simpler than that function's longest-surface-first scheduling, using a plain order-preserving `rayon` `par_iter`.
fn parse_batch_with_opts(
    morpher: &Morpher,
    words: &[String],
    max_threads: usize,
    opts: &pg_parse::ParseOptions,
    parse_counter: &BatchParseCounter,
) -> Vec<pg_parse::BatchWordOutcome> {
    parse_batch_in_order(words, max_threads, |_, word| {
        let start = Instant::now();
        parse_counter.record();
        let outcome = morpher.parse_word_opts(word, opts);
        let elapsed = start.elapsed();
        pg_parse::BatchWordOutcome { outcome, elapsed }
    })
}

fn parse_batch_in_order<T: Send>(
    words: &[String],
    max_threads: usize,
    parse: impl Fn(usize, &str) -> T + Sync,
) -> Vec<T> {
    use rayon::prelude::*;

    if words.is_empty() {
        return Vec::new();
    }
    let mut pool_builder = rayon::ThreadPoolBuilder::new().stack_size(1 << 30);
    if max_threads > 0 {
        pool_builder = pool_builder.num_threads(max_threads);
    }
    let pool = pool_builder
        .build()
        .expect("build rayon pool for ordered batch dispatch");
    pool.install(|| {
        words
            .par_iter()
            .enumerate()
            .map(|(index, word)| parse(index, word))
            .collect()
    })
}

/// One `--stats` word's outcome and the per-reading reports asked for; `None` for a word the stats cache already holds.
type StatsBatchResult = Option<(
    pg_parse::BatchWordOutcome,
    pg_parse::morpher::ReadingReports,
)>;

#[allow(clippy::too_many_arguments)]
fn parse_batch_with_stats(
    morpher: &Morpher,
    collector: &stats_cmd::BatchStatsCollector<'_>,
    words: &[String],
    max_threads: usize,
    opts: &pg_parse::ParseOptions,
    start_idx: usize,
    stats_cache: &mut stats_cmd::BatchStatsCache,
    parse_counter: &BatchParseCounter,
) -> Result<Vec<StatsBatchResult>, String> {
    use rayon::prelude::*;
    if words.is_empty() {
        return Ok(Vec::new());
    }
    let mut pool_builder = rayon::ThreadPoolBuilder::new().stack_size(1 << 30);
    if max_threads > 0 {
        pool_builder = pool_builder.num_threads(max_threads);
    }
    let pool = pool_builder
        .build()
        .expect("build rayon pool for --stats batch dispatch");
    let chunk_size = collector.parse_chunk_size();
    let mut results = Vec::with_capacity(words.len());
    for (chunk_index, chunk) in words.chunks(chunk_size).enumerate() {
        let existing_words = stats_cache.existing_words();
        let chunk_results: Result<Vec<_>, String> = pool.install(|| {
            chunk
                .par_iter()
                .enumerate()
                .map(|(index, word)| {
                    if chunk_index * chunk_size + index < start_idx
                        && existing_words.contains(word.as_str())
                    {
                        return Ok(None);
                    }
                    collector
                        .parse_reports(morpher, word, opts, parse_counter)
                        .map(Some)
                })
                .collect()
        });
        for result in chunk_results? {
            results.push(match result {
                Some((outcome, stats, reports)) => {
                    stats_cache.record(stats)?;
                    Some((outcome, reports))
                }
                None => None,
            });
        }
    }
    Ok(results)
}

/// The per-word diagnostic environment variables; `--prefilter` and `--result-cache` both refuse a run where one is set. `HC_ALLOC_STATS` counts only in an `alloc-trace` build.
const DIAGNOSTIC_ENV: &[&str] = &[
    "HC_STEP_STATS",
    "HC_FST_PROFILE",
    "HC_FRONTIER_STATS",
    "HC_WORD_STATS",
    "HC_ALT_YIELD",
    "HC_BRANCH_CENSUS",
    "HC_ALLOC_STATS",
];

/// `HC_RSL` changes which parses are found, so a cache keyed without it would replay another setting's rows.
const PARSE_SETTING_ENV: &[&str] = &["HC_RSL"];

fn diagnostic_env_set() -> Option<&'static str> {
    DIAGNOSTIC_ENV
        .iter()
        .copied()
        .filter(|name| *name != "HC_ALLOC_STATS" || cfg!(feature = "alloc-trace"))
        .find(|name| std::env::var_os(name).is_some())
}

/// The first parse-affecting or diagnostic variable that is set, whatever the build, for `--result-cache` to refuse.
pub(crate) fn parse_affecting_env_set_for_cache() -> Option<&'static str> {
    DIAGNOSTIC_ENV
        .iter()
        .chain(PARSE_SETTING_ENV)
        .copied()
        .find(|name| std::env::var_os(name).is_some())
}

fn per_word_diagnostics_requested() -> bool {
    diagnostic_env_set().is_some()
}

/// Reset per-word thread-local diagnostic counters before the next parse.
fn reset_per_word_diagnostics() {
    pg_fst::profile::reset();
    pg_fst::profile::enable();
    pg_rules::morph::dedup_profile::reset();
    pg_rules::stratum::frontier_profile::reset();
    pg_rules::word_stats::reset();
    pg_parse::alt_yield::reset();
    pg_rules::branch_census::reset();
    pg_parse::root_trie::take_identity_refusals();
    pg_rules::rewrite::take_class_identity_nodes();
    #[cfg(feature = "alloc-trace")]
    alloc_trace::reset_peak();
}

fn run_batch(args: &[String]) -> Result<(), String> {
    run_batch_with_counter(args, &BatchParseCounter::default())
}

#[cfg(test)]
pub(crate) fn run_batch_counted(args: &[String]) -> Result<usize, String> {
    let parse_counter = BatchParseCounter::default();
    run_batch_with_counter(args, &parse_counter)?;
    Ok(parse_counter.count())
}

/// Iterations of the marker thread's busy loop; its instruction total (about 60M) is how a PMC trace tells a marker thread from the loader and pool threads a process also starts.
const PHASE_MARK_SPIN: u64 = 20_000_000;

/// Starts and joins a thread that only spins: the thread start and the context switches around it are the edge of the parse phase in a PMC trace (rust/tools/instruction_compare_etl.py).
#[inline(never)]
fn phase_mark() {
    let _ = std::thread::spawn(|| {
        let mut x = 0u64;
        for _ in 0..PHASE_MARK_SPIN {
            x = std::hint::black_box(x.wrapping_add(1));
        }
        x
    })
    .join();
}

fn run_batch_with_counter(
    args: &[String],
    parse_counter: &BatchParseCounter,
) -> Result<(), String> {
    let parsed = cli_args::parse("batch", args)?;
    if parsed.has("--result-cache") {
        return batch_result_cache::run(&parsed, parse_counter);
    }
    diagnostic::with_options(&parsed, |parsed, diagnostic| {
        run_batch_impl(parsed, parse_counter, diagnostic)
    })
}

#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn run_batch_impl(
    parsed: &cli_args::Parsed,
    parse_counter: &BatchParseCounter,
    diagnostic: Option<diagnostic::Options<'_>>,
) -> Result<(), String> {
    let mut engine = None;
    let mut work_cap: WorkCap = DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    // --capture-cap-mib: ceiling on matcher capture state one word may hold at once; None = unbounded.
    let mut capture_cap: Option<usize> = Some(pg_fst::work::DEFAULT_RETAINED_CAP_BYTES);
    // --word-timeout-ms: an optional wall-clock deadline per word, independent of --work-cap; None (omitted) is a complete no-op.
    let mut word_timeout_ms: Option<u64> = None;
    // Default (unspecified --threads only) is logical CPUs capped at 8, since per-word memory on a pathological grammar multiplies by thread count and an uncapped default can exhaust machine memory.
    const DEFAULT_THREAD_CAP: usize = 8;
    let mut threads: usize = std::thread::available_parallelism()
        .map(|n| n.get().min(DEFAULT_THREAD_CAP))
        .unwrap_or(1);
    // 0-based resume index: skip the first N words (already-completed rows from a prior crashed/killed run) and append rather than truncate out.tsv, so a watchdog wrapper can kill+relaunch a stalled word and continue where it left off.
    let mut start_idx: usize = 0;
    let mut analyses_path_arg: Option<String> = None;
    // None defers to the project's own `<HC><GuessRoots>`; only an explicit force-on adds the `guessed` column.
    let mut guess_arg: Option<bool> = None;
    let mut redundant_deletions_arg: Option<bool> = None;
    // Default-off so the 5/6-column contract external adapters require stays byte-identical.
    let mut work_columns = false;
    let mut partials: u8 = 0;
    let mut morph_spans = false;
    let mut rules_fired = false;
    let mut retire_arg: Option<Vec<String>> = None;
    let mut retire_out_arg: Option<String> = None;
    let mut without_arg: Option<Vec<String>> = None;
    let mut query_fields_flag = false;
    let mut cost_column = false;
    // Measurement only: skips the per-word flushes of the `--threads 1` path, whose write syscalls add kernel instructions to the run.
    let mut flush_each_word = true;
    // Measurement only: a thread starts and ends at each edge of the `--threads 1` parse loop, so a PMC trace can count the parse apart from the grammar load.
    let mut phase_marks = false;
    #[cfg(feature = "cost-calibration")]
    let mut word_phase_marks = false;
    // --stats: additionally drives the `pg_stats` cache (`stats_cmd.rs`); never touches the TSV rows above.
    let mut stats_requested = false;
    let mut stats_profile = None;
    let mut stats_compact = false;
    let mut cache_pack = false;
    // None defers to the project's own `<HC><MakePartialsFinal>` once the grammar is loaded.
    let mut always_enforce_final_templates_arg: Option<bool> = None;
    let mut cache_path_arg: Option<String> = None;
    let mut stats_manifest_path_arg: Option<String> = None;
    #[cfg(feature = "old-fst")]
    let mut prefilter_mode = batch_prefilter::PrefilterMode::Off;
    for flag in parsed.flags() {
        let value = || flag.arg();
        let number = |what: &str| -> Result<usize, String> {
            value()
                .parse()
                .map_err(|_| format!("invalid {what}: {}", value()))
        };
        match flag.name {
            "--engine" => engine = Some(engine::Engine::parse(value())?),
            "--partials" => partials = parse_partials(value())?,
            "--work-cap" => work_cap = parse_work_cap(value())?,
            "--word-mem-cap-mib" => word_mem_cap = parse_word_mem_cap(value())?,
            "--capture-cap-mib" => capture_cap = parse_capture_cap(value())?,
            "--word-timeout-ms" => {
                word_timeout_ms = Some(value().parse().map_err(|_| {
                    crate::cli_error::usage(format!("invalid --word-timeout-ms: {}", value()))
                })?);
            }
            "--threads" => threads = number("--threads")?,
            "--start" => start_idx = number("--start")?,
            "--analyses" => analyses_path_arg = Some(value().to_string()),
            "--guess" => guess_arg = parsed.boolean("--guess"),
            "--remove-redundant-deletion-unapplications" => {
                redundant_deletions_arg =
                    parsed.boolean("--remove-redundant-deletion-unapplications");
            }
            "--morph-spans" => morph_spans = true,
            "--rules-fired" => rules_fired = true,
            "--retire" => {
                retire::merge_ids(&mut retire_arg, retire::parse_ids(value(), "--retire")?);
            }
            "--retire-out" => retire_out_arg = Some(value().to_string()),
            "--without" => {
                retire::merge_ids(&mut without_arg, retire::parse_ids(value(), "--without")?);
            }
            "--query-fields" => query_fields_flag = true,
            "--work-columns" => work_columns = true,
            "--cost-column" => cost_column = true,
            "--no-flush" => flush_each_word = false,
            "--phase-marks" => phase_marks = true,
            #[cfg(feature = "cost-calibration")]
            "--word-phase-marks" => word_phase_marks = true,
            "--stats" => stats_requested = true,
            "--stats-profile" => stats_profile = Some(parse_stats_profile(value())?),
            "--stats-compact" => stats_compact = true,
            "--cache-pack" => cache_pack = true,
            #[cfg(feature = "old-fst")]
            "--prefilter" => prefilter_mode = batch_prefilter::PrefilterMode::parse(value())?,
            "--always-enforce-final-templates" => {
                always_enforce_final_templates_arg =
                    parsed.boolean("--always-enforce-final-templates");
            }
            "--cache" => cache_path_arg = Some(value().to_string()),
            "--stats-manifest" => stats_manifest_path_arg = Some(value().to_string()),
            // The rejection-trace flags are read by `diagnostic::with_options`; `--result-cache` by its own path.
            _ => {}
        }
    }
    if threads == 0 {
        return Err(crate::cli_error::usage("--threads must be >= 1"));
    }
    #[cfg(feature = "old-fst")]
    let prefilter_requested = prefilter_mode != batch_prefilter::PrefilterMode::Off;
    #[cfg(not(feature = "old-fst"))]
    let prefilter_requested = false;
    if without_arg.is_some()
        && (retire_arg.is_some()
            || stats_requested
            || partials != 0
            || engine.is_some()
            || diagnostic.is_some()
            || prefilter_requested
            || cache_path_arg.is_some()
            || stats_manifest_path_arg.is_some())
    {
        return Err(crate::cli_error::usage("--without cannot be combined with --retire, --stats, --partials, --engine, --prefilter, --cache, --stats-manifest or a diagnostic run"));
    }
    let per_word_diagnostics = per_word_diagnostics_requested();
    if per_word_diagnostics && threads != 1 {
        return Err(crate::cli_error::usage(format!(
            "per-word profiling diagnostics require --threads 1 (received --threads {threads})"
        )));
    }
    let [grammar_path, words_path] = parsed.positionals() else {
        unreachable!("the parser enforces batch's two positionals");
    };
    let out_path = parsed.value("--out");
    if start_idx > 0 && out_path.is_none() {
        return Err(crate::cli_error::usage(
            "--start resumes by appending to the TSV, so it needs --out <path>",
        ));
    }
    if let Some(options) = &diagnostic {
        if prefilter_requested
            || stats_requested
            || stats_profile.is_some()
            || cache_path_arg.is_some()
            || stats_manifest_path_arg.is_some()
        {
            return Err(diagnostic::error(
                "unsupported",
                "rejection trace requires prefilter off and no stats or cache",
            ));
        }
        options.distinct_from(
            [grammar_path, words_path]
                .into_iter()
                .map(String::as_str)
                .chain(out_path)
                .chain(analyses_path_arg.as_deref()),
        )?;
    }
    if redundant_deletions_arg.is_some() && engine::is_fst(engine) {
        return Err(crate::cli_error::usage(
            "--remove-redundant-deletion-unapplications applies to the HC parser only; drop it or use --engine=hc",
        ));
    }
    if redundant_deletions_arg == Some(false) && stats_requested {
        return Err(crate::cli_error::usage(
            "--remove-redundant-deletion-unapplications=false cannot be combined with --stats: the stats cache does not record it, so the cache could not be told from a default run",
        ));
    }
    if engine::is_fst(engine) {
        #[cfg(feature = "old-fst")]
        {
            fst_batch::validate(parsed, work_cap, word_mem_cap, capture_cap, threads)?;
            if prefilter_requested {
                return Err(crate::cli_error::usage(
                    "--engine=fst requires --prefilter off",
                ));
            }
            if guess_arg == Some(true) {
                return Err(crate::cli_error::usage(
                    "--engine=fst cannot honour --guess; pass --guess=false",
                ));
            }
            return fst_batch::run(fst_batch::Args {
                grammar_path,
                words_path,
                out_path,
                analyses_path: analyses_path_arg.as_deref(),
                start_idx,
                flush_each_word,
                phase_marks,
                guess_arg,
            });
        }
        #[cfg(not(feature = "old-fst"))]
        unreachable!("engine parsing rejects feature-off FST requests");
    }
    #[cfg(feature = "old-fst")]
    batch_prefilter::check(
        prefilter_mode,
        &batch_prefilter::SearchDependent {
            stats: stats_requested,
            word_timeout: word_timeout_ms.is_some(),
            per_word_diagnostics,
        },
    )?;
    if stats_profile.is_some() && !stats_requested {
        return Err(crate::cli_error::usage("--stats-profile requires --stats"));
    }
    let stats_profile = stats_profile.unwrap_or(StatsProfile::Full);
    if stats_profile == StatsProfile::WordOnly && (stats_compact || cache_pack) {
        return Err(crate::cli_error::usage(
            "--stats-compact and --cache-pack require full stats",
        ));
    }
    if cache_pack && !stats_requested {
        return Err(crate::cli_error::usage("--cache-pack requires --stats"));
    }
    if stats_compact && !stats_requested {
        return Err(crate::cli_error::usage("--stats-compact requires --stats"));
    }
    if stats_manifest_path_arg.is_some() && !stats_requested {
        return Err(crate::cli_error::usage("--stats-manifest requires --stats"));
    }
    if stats_manifest_path_arg.is_some() && cache_path_arg.is_none() {
        return Err(crate::cli_error::usage(
            "--stats-manifest requires an explicit --cache path",
        ));
    }
    if stats_manifest_path_arg.is_some() && start_idx != 0 {
        return Err(crate::cli_error::usage(
            "--stats-manifest cannot be combined with --start",
        ));
    }
    if analyses_path_arg.is_some() && start_idx > 0 {
        return Err(crate::cli_error::usage(
            "--start cannot be combined with --analyses",
        ));
    }
    if morph_spans
        && (analyses_path_arg.is_none()
            || stats_requested
            || partials != 0
            || engine::is_fst(engine)
            || diagnostic.is_some()
            || prefilter_requested)
    {
        return Err(crate::cli_error::usage("--morph-spans requires --analyses and cannot be combined with --stats, --partials, --engine fst, a diagnostic run or --prefilter"));
    }
    if rules_fired
        && (analyses_path_arg.is_none()
            || partials != 0
            || engine::is_fst(engine)
            || diagnostic.is_some()
            || prefilter_requested)
    {
        return Err(crate::cli_error::usage("--rules-fired requires --analyses and cannot be combined with --partials, --engine fst, a diagnostic run or --prefilter"));
    }
    if retire_arg.is_some() != retire_out_arg.is_some() {
        return Err(crate::cli_error::usage(
            "--retire and --retire-out go together",
        ));
    }
    if retire_arg.is_some()
        && (analyses_path_arg.is_some()
            || stats_requested
            || partials != 0
            || engine.is_some()
            || diagnostic.is_some()
            || prefilter_requested
            || start_idx != 0
            || work_columns
            || cost_column
            || !flush_each_word
            || phase_marks
            || cache_path_arg.is_some())
    {
        return Err(crate::cli_error::usage("--retire cannot be combined with --analyses, --stats, --partials, --engine, --start, --prefilter, --work-columns, --cost-column, --no-flush, --phase-marks, --cache or a diagnostic run"));
    }
    if query_fields_flag && (analyses_path_arg.is_none() || engine::is_fst(engine)) {
        return Err(crate::cli_error::usage(
            "--query-fields requires --analyses and cannot be combined with --engine fst",
        ));
    }
    let query_fields = query_fields_flag.then(|| batch_query::QueryFields::new(&work_cap));
    if cost_column && stats_requested {
        return Err(crate::cli_error::usage(
            "--cost-column cannot be combined with --stats, whose collector would be counted as parse cost"
                ));
    }
    if partials != 0 && prefilter_requested {
        return Err(crate::cli_error::usage("--partials requires --prefilter off: prefilter rejection skips the parser's diagnostic gates"));
    }
    // The gate prices parses in full parser work, so `--prefilter auto` and `on` meter the batch with or without the column.
    if (cost_column && diagnostic.is_none()) || prefilter_requested {
        #[cfg(feature = "old-fst")]
        let enabled = pg_cost::enable().map_err(|e| match prefilter_mode {
            batch_prefilter::PrefilterMode::Off => e.to_string(),
            mode if !cost_column => format!("--prefilter {} cannot run: {e}", mode.name()),
            _ => e.to_string(),
        });
        #[cfg(not(feature = "old-fst"))]
        let enabled = pg_cost::enable().map_err(|e| e.to_string());
        enabled?;
    }

    // LOADTIME always prints unconditionally, since one line per invocation costs nothing.
    let t_load = Instant::now();
    let mut diagnostic_slots = None;
    let loaded = if diagnostic.is_some() {
        let (loaded, slots) = load_diagnostic_grammar(grammar_path)?;
        diagnostic_slots = Some(slots);
        loaded
    } else if let Some(ids) = &without_arg {
        let (grammar, warnings) = retire::load_without(grammar_path, ids, "--without")?;
        LoadedGrammar {
            grammar,
            warnings,
            stored_analyses: Vec::new(),
            metadata: None,
            stats_identity: LoadedStatsIdentity::None,
            substrate: Default::default(),
        }
    } else {
        let stats_request = if stats_manifest_path_arg.is_some() {
            StatsIdentityRequest::Frozen
        } else if stats_requested {
            StatsIdentityRequest::Reusable
        } else {
            StatsIdentityRequest::None
        };
        let loaded = load_grammar_impl(grammar_path, false, stats_request)
            .map_err(|error| error.into_command_error())?;
        grammar_health::echo_substrate_report(&loaded.substrate);
        loaded
    };
    let LoadedGrammar {
        grammar,
        warnings,
        stats_identity,
        metadata,
        ..
    } = loaded;
    let diagnostic_metadata = metadata;
    let stats_collector =
        stats_requested.then(|| stats_cmd::BatchStatsCollector::new(stats_profile, &grammar));
    grammar_health::echo_load_warnings(&warnings);
    let always_enforce_final_templates =
        always_enforce_final_templates_arg.unwrap_or(grammar.always_enforce_final_templates);
    let guess = guess_arg.unwrap_or(grammar.guess_roots);
    let grammar_load_ms = t_load.elapsed().as_secs_f64() * 1e3;
    let stats_cache_path = if stats_requested {
        Some(
            stats_cmd::resolve_cache_path(grammar_path, cache_path_arg.as_deref(), stats_profile)?
                .to_string_lossy()
                .into_owned(),
        )
    } else {
        None
    };
    if let Some(analyses_path) = analyses_path_arg.as_deref() {
        reject_analysis_path_collisions(
            grammar_path,
            words_path,
            out_path,
            analyses_path,
            stats_cache_path.as_deref(),
        )?;
    }
    let stats_manifest_path = stats_manifest_path_arg.as_deref();
    if let Some(manifest_path) = stats_manifest_path {
        let cache_path = stats_cache_path
            .as_deref()
            .expect("--stats-manifest requires --stats and --cache");
        reject_frozen_stats_path_collisions(
            grammar_path,
            words_path,
            out_path,
            analyses_path_arg.as_deref(),
            cache_path,
            manifest_path,
        )?;
        if std::path::Path::new(manifest_path).exists() {
            return Err(format!(
                "output_exists: stats manifest already exists at {manifest_path}"
            ));
        }
    }
    let source = fs::read_to_string(words_path).map_err(|e| {
        if diagnostic.is_some() {
            diagnostic::io_error(e)
        } else {
            format!("read {words_path}: {e}")
        }
    })?;
    let words: Vec<String> = source
        .lines()
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if start_idx > words.len() {
        return Err(crate::cli_error::usage(format!(
            "--start {start_idx} exceeds word count {}",
            words.len()
        )));
    }
    if let (Some(ids), Some(retire_out)) = (&retire_arg, &retire_out_arg) {
        let out_key = path_key(std::path::Path::new(retire_out));
        for (label, path) in [
            ("grammar", Some(grammar_path.as_str())),
            ("word list", Some(words_path.as_str())),
            ("TSV output", out_path),
        ]
        .into_iter()
        .filter_map(|(label, path)| Some((label, path?)))
        {
            if same_path(&out_key, &path_key(std::path::Path::new(path))) {
                return Err(format!(
                    "--retire-out path cannot overwrite {label} path: {retire_out}"
                ));
            }
        }
        let settings = retire::Settings {
            words: &words,
            threads,
            work_cap: work_cap.as_morpher_cap(),
            capture_cap,
            word_mem_cap,
            word_timeout: word_timeout_ms.map(Duration::from_millis),
            always_enforce_final_templates,
            guess,
            redundant_deletions: redundant_deletions_arg,
        };
        let counts = retire::run(grammar_path, &grammar, ids, &settings, retire_out)?;
        eprintln!("RETIRE\t{counts:?}");
        return Ok(());
    }
    let mut diagnostic_run = if let Some(options) = diagnostic {
        let identity = diagnostic::identity(
            &grammar,
            diagnostic_metadata
                .as_ref()
                .expect("diagnostic grammar identity"),
            diagnostic_slots.as_ref().expect("diagnostic slot bindings"),
        )?;
        Some(diagnostic::Run::begin(
            options,
            identity,
            diagnostic::SearchOptions {
                guess,
                final_templates: always_enforce_final_templates,
                work_cap,
                timeout_ms: word_timeout_ms,
                memory_bytes: word_mem_cap,
                capture_bytes: Some(capture_cap),
            },
            diagnostic::Scope {
                source: &source,
                row_count: words.len(),
                start: start_idx,
            },
        )?)
    } else {
        None
    };
    drop(source);

    let stats_word_search = stats_cmd::WordOnlySearchOptions {
        capture_cap_bytes: capture_cap,
        partials,
    };
    // A cache refusal must fire before the TSV below is truncated.
    let mut stats_cache = match &stats_identity {
        LoadedStatsIdentity::Frozen(source) => Some((
            stats_cmd::prepare_frozen_batch_stats_hc(
                grammar_path,
                &words,
                work_cap,
                word_mem_cap,
                word_timeout_ms,
                guess,
                always_enforce_final_templates,
                stats_cache_path
                    .as_deref()
                    .expect("--stats-manifest requires --stats and --cache"),
                &source.grammar_hash,
                stats_compact,
                stats_profile,
                stats_word_search,
            )?,
            stats_manifest_path,
        )),
        LoadedStatsIdentity::Reusable(grammar_hash) => Some((
            stats_cmd::prepare_batch_stats_hc(
                grammar_path,
                grammar_hash,
                &words,
                work_cap,
                word_mem_cap,
                word_timeout_ms,
                guess,
                always_enforce_final_templates,
                cache_path_arg.as_deref(),
                stats_compact,
                stats_profile,
                stats_word_search,
            )?,
            None,
        )),
        LoadedStatsIdentity::None => None,
    };

    if cache_pack {
        stats_cache
            .as_mut()
            .expect("--cache-pack requires --stats")
            .0
            .pack_on_finish();
    }

    // start_idx=0 is a fresh run (truncate); >0 is a resume (append to the prior partial TSV).
    let sink: Box<dyn Write + Send> = match out_path {
        None => Box::new(std::io::stdout()),
        Some(out_path) if start_idx == 0 => {
            Box::new(fs::File::create(out_path).map_err(|e| format!("create {out_path}: {e}"))?)
        }
        Some(out_path) => Box::new(
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(out_path)
                .map_err(|e| format!("open {out_path} for append: {e}"))?,
        ),
    };
    let mut w = BufWriter::new(sink);
    let mut analyses_w = analyses_path_arg
        .as_deref()
        .map(|path| {
            fs::File::create(path)
                .map(BufWriter::new)
                .map_err(|e| format!("create {path}: {e}"))
        })
        .transpose()?;

    let mut parsed = 0u64;
    let mut skipped = 0u64;
    let mut capped_words = 0u64;
    let mut timed_out_words = 0u64;

    let t_morpher = Instant::now();
    let morpher = with_redundant_deletions_override(
        Morpher::new(&grammar, work_cap.as_morpher_cap())
            .with_capture_cap(capture_cap)
            .with_word_mem_cap(word_mem_cap)
            .with_word_timeout(word_timeout_ms.map(Duration::from_millis))
            .with_always_enforce_final_templates(always_enforce_final_templates)
            .with_guess_roots(guess),
        redundant_deletions_arg,
    );
    let morpher_build_ms = t_morpher.elapsed().as_secs_f64() * 1e3;
    let timing_engine = if engine.is_some() { "hc" } else { "default" };
    eprintln!(
        "LOADTIME\tengine={timing_engine}\tgrammar_load_ms={grammar_load_ms:.3}\tmorpher_build_ms={morpher_build_ms:.3}\ttotal_ms={:.3}",
        grammar_load_ms + morpher_build_ms
    );
    let opts = morpher
        .project_parse_options()
        .with_partials(partials)
        .with_morph_spans(morph_spans)
        .with_rules_fired(rules_fired);
    let reports_requested = morph_spans || rules_fired;
    let rule_report = rules_fired.then(|| batch_rules::RuleReport::new(&grammar));
    let row_flags = BatchRowFlags {
        engine,
        partials: partials != 0,
        guess: guess_arg == Some(true),
        work_columns,
        cost_column,
        trace_rejections: diagnostic_run.is_some(),
    };

    // Printed unconditionally (not just under --stats) so `--stats`'s own overhead is measurable: without this, disabling --stats leaves no elapsed figure to compare against.
    let t_parse = Instant::now();
    #[cfg(feature = "old-fst")]
    let mut prefilter = match prefilter_mode {
        batch_prefilter::PrefilterMode::Off => None,
        mode => Some(batch_prefilter::BatchPrefilter::prepare(
            mode,
            &grammar,
            &morpher,
            &opts,
            &words,
            start_idx.min(words.len()),
        )?),
    };
    // Under `auto` the meter priced the calibration parses only; the batch itself needs it just for the cost column.
    #[cfg(feature = "old-fst")]
    if prefilter_mode == batch_prefilter::PrefilterMode::Auto && !cost_column {
        pg_cost::disable();
    }
    if phase_marks && threads != 1 {
        return Err(crate::cli_error::usage("--phase-marks needs --threads 1"));
    }
    #[cfg(feature = "cost-calibration")]
    if word_phase_marks && (!phase_marks || stats_requested || start_idx != 0) {
        return Err(crate::cli_error::usage(
            "--word-phase-marks needs --phase-marks, no --stats, and --start 0",
        ));
    }
    #[cfg(not(feature = "cost-calibration"))]
    let word_phase_marks = false;
    if threads == 1 {
        // Parse on a fresh thread: the batch worker's glibc arena holds the fragmented grammar-load heap, which made `--threads 1` burn ~2x the CPU of `--threads 2` on a large grammar (#620). A new thread gets an empty arena, as rayon workers do. Same 1 GiB stack as the batch worker; a panic is re-raised below.
        let serial = std::thread::scope(|scope| -> std::thread::Result<Result<(), String>> {
            std::thread::Builder::new()
                .stack_size(1 << 30)
                .spawn_scoped(scope, || -> Result<(), String> {
        // Legacy sequential path: STARTED sentinel + per-line flush, crash-resumable.
        if phase_marks && !word_phase_marks {
            phase_mark();
        }
        for (i, word) in words.iter().enumerate() {
            if i < start_idx {
                if let Some((cache, _)) = &mut stats_cache {
                    if !cache.contains(word) {
                        if per_word_diagnostics {
                            reset_per_word_diagnostics();
                        }
                        let (_, stats) = stats_collector
                            .as_ref()
                            .expect("--stats creates a collector")
                            .parse(&morpher, word, &opts, parse_counter)?;
                        cache.record(stats)?;
                    }
                }
                continue;
            }
            writeln!(w, "{i}\t{word}\tSTARTED").map_err(|e| e.to_string())?;
            // Flush the STARTED sentinel immediately, before starting this word's parse, or it would only reach disk alongside the result line, defeating its purpose as a live in-flight signal for an external watchdog.
            if flush_each_word {
                w.flush().map_err(|e| e.to_string())?;
            }
            if per_word_diagnostics {
                reset_per_word_diagnostics();
            }
            let mut row_reports = pg_parse::morpher::ReadingReports::default();
            let (result, stats) = if let Some(collector) = &stats_collector {
                let (result, stats, reports) =
                    collector.parse_reports(&morpher, word, &opts, parse_counter)?;
                row_reports = reports;
                (result, Some(stats))
            } else {
                let start = Instant::now();
                parse_counter.record();
                if word_phase_marks {
                    phase_mark();
                }
                #[cfg(feature = "old-fst")]
                let prefiltered = prefilter
                    .as_mut()
                    .map(|prefilter| prefilter.parse(i, &morpher, word, &opts));
                #[cfg(not(feature = "old-fst"))]
                let prefiltered: Option<pg_parse::ParseOutcome> = None;
                let outcome = match prefiltered {
                    Some(outcome) => outcome,
                    None if reports_requested => {
                        let (outcome, reports) = morpher.parse_word_reports(word, &opts);
                        row_reports = reports;
                        outcome
                    }
                    None => {
                        if let Some(trace) = diagnostic_run.as_mut() {
                            let (outcome, row) = trace.parse(&morpher, &opts, i, word);
                            trace.write_row(row)?;
                            outcome
                        } else {
                            morpher.parse_word_opts(word, &opts)
                        }
                    }
                };
                if word_phase_marks {
                    phase_mark();
                }
                (
                    pg_parse::BatchWordOutcome {
                        outcome,
                        elapsed: start.elapsed(),
                    },
                    None,
                )
            };
            if let Some(stats) = stats {
                stats_cache.as_mut().expect("stats cache").0.record(stats)?;
            }
            let outcome = result.outcome;
            let elapsed_ms = result.elapsed.as_millis();
            let status = outcome_status(&outcome);
            let signature = match status {
                "SKIPPED" => {
                    skipped += 1;
                    "-".to_string()
                }
                "TIMEOUT" => {
                    timed_out_words += 1;
                    eprintln!("TIMEOUT\t{i}\t{word}");
                    "-".to_string()
                }
                "CAP" | "MEMCAP" => {
                    parsed += 1;
                    capped_words += 1;
                    eprintln!("{status}\t{i}\t{word}");
                    outcome.signature()
                }
                _ => {
                    parsed += 1;
                    outcome.signature()
                }
            };
            // Diagnostic only: raw work total for this word, regardless of whether the cap fired.
            if std::env::var("HC_STEP_STATS").is_ok() {
                eprintln!("WORK_STEPS\t{i}\t{word}\t{}", outcome.work_steps);
                let shadow = pg_rules::required_slots::take_shadow();
                eprintln!(
                    "RSL_SHADOW\t{i}\t{word}\t{}\t{}\t{}",
                    shadow.fired, shadow.violated, shadow.completed_under_fired
                );
                eprintln!(
                    "IDENTITY_REFUSALS\t{i}\t{word}\t{}",
                    pg_parse::root_trie::take_identity_refusals()
                );
                eprintln!(
                    "CLASS_IDENTITY_NODES\t{i}\t{word}\t{}",
                    pg_rules::rewrite::take_class_identity_nodes()
                );
            }
            // Permanent profiling diagnostic dumping pg_fst::traverse and pg_rules::morph timing/size stats accumulated over this word's whole parse.
            // See docs/o2-profile-findings.md for what this found.
            if std::env::var("HC_FST_PROFILE").is_ok() {
                let (
                    run_calls,
                    run_ns,
                    run_max_ns,
                    nd_calls,
                    nd_ns,
                    nd_max_traversed,
                    nd_total_traversed,
                    det_calls,
                    det_ns,
                    distinct_calls,
                    distinct_ns,
                    distinct_max_input_len,
                    distinct_total_input_len,
                ) = pg_fst::profile::snapshot();
                eprintln!(
                    "FSTPROF\t{i}\t{word}\trun_calls={run_calls}\trun_ms={:.3}\trun_max_ms={:.3}\t\
                     nondet_calls={nd_calls}\tnondet_ms={:.3}\tnondet_max_traversed={nd_max_traversed}\t\
                     nondet_total_traversed={nd_total_traversed}\tdet_calls={det_calls}\tdet_ms={:.3}\t\
                     distinct_calls={distinct_calls}\tdistinct_ms={:.3}\tdistinct_max_input_len={distinct_max_input_len}\t\
                     distinct_total_input_len={distinct_total_input_len}",
                    run_ns as f64 / 1e6,
                    run_max_ns as f64 / 1e6,
                    nd_ns as f64 / 1e6,
                    det_ns as f64 / 1e6,
                    distinct_ns as f64 / 1e6,
                );
                let (dedup_calls, dedup_ns, dedup_max_out_len, dedup_total_out_len) =
                    pg_rules::morph::dedup_profile::snapshot();
                eprintln!(
                    "DEDUPPROF\t{i}\t{word}\tcalls={dedup_calls}\tms={:.3}\tmax_out_len={dedup_max_out_len}\ttotal_out_len={dedup_total_out_len}",
                    dedup_ns as f64 / 1e6,
                );
            }
            // Peak live-search-frontier counters (`docs/research/live-frontier-memory-bound.md`).
            if std::env::var("HC_FRONTIER_STATS").is_ok() {
                let f = pg_rules::stratum::frontier_profile::snapshot();
                eprintln!(
                    "FRONTIERPROF\t{i}\t{word}\t\
                     max_depth={}\t\
                     max_local_len={}\tmax_local_bytes={}\t\
                     max_dedup_len={}\tmax_dedup_bytes={}\t\
                     max_raw_cascade_len={}\tmax_raw_cascade_bytes={}\t\
                     max_template_len={}\tmax_template_bytes={}\t\
                     max_apply_mrules_len={}\tmax_apply_mrules_bytes={}\t\
                     max_apply_templates_len={}\tmax_apply_templates_bytes={}\t\
                     max_live_words={}\tmax_live_bytes={}",
                    f.max_depth,
                    f.max_local_len,
                    f.max_local_bytes,
                    f.max_dedup_len,
                    f.max_dedup_bytes,
                    f.max_raw_cascade_len,
                    f.max_raw_cascade_bytes,
                    f.max_template_len,
                    f.max_template_bytes,
                    f.max_apply_mrules_len,
                    f.max_apply_mrules_bytes,
                    f.max_apply_templates_len,
                    f.max_apply_templates_bytes,
                    f.max_live_words,
                    f.max_live_bytes,
                );
            }
            // Field-level byte attribution over the live frontier (docs/research/word-memory-trace.md).
            if std::env::var("HC_WORD_STATS").is_ok() {
                let s = pg_rules::word_stats::snapshot();
                let b = &s.live_peak_breakdown;
                eprintln!(
                    "WORDSTATS\t{i}\t{word}\t\
                     live_peak_count={}\tlive_peak_total={}\t\
                     live_base={}\tlive_shape={}\tlive_syn_fs={}\tlive_real_fs={}\tlive_mpr={}\tlive_morphs={}\t\
                     live_mrule_apps={}\tlive_obligatory={}\tlive_unapplied_rule_counts={}\t\
                     live_root_runtime_id={}\tlive_non_heads={}\tlive_alternatives={}\t\
                     max_single_word_bytes={}\t\
                     alt_len_p50={}\talt_len_p90={}\talt_len_max={}\t\
                     non_head_len_p50={}	non_head_len_p90={}	non_head_len_max={}",
                    s.live_peak_count,
                    s.live_peak_total,
                    b.base,
                    b.shape,
                    b.syn_fs,
                    b.real_fs,
                    b.mpr,
                    b.morphs,
                    b.mrule_apps,
                    b.obligatory,
                    b.unapplied_rule_counts,
                    b.root_runtime_id,
                    b.non_heads,
                    b.alternatives,
                    s.max_single_word_bytes,
                    s.alt_len_p50,
                    s.alt_len_p90,
                    s.alt_len_max,
                    s.non_head_len_p50,
                    s.non_head_len_p90,
                    s.non_head_len_max,
                );
            }
            // What `Word::alternatives` actually yields once expanded (docs/research/alt-yield.md).
            if std::env::var("HC_ALT_YIELD").is_ok() {
                let s = pg_parse::alt_yield::snapshot();
                let dropped = s.expanded_total.saturating_sub(s.distinct_identities);
                eprintln!(
                    "ALTYIELD\t{i}\t{word}\t\
                     canonical_alt_total={}\tcanonical_alt_max={}\t\
                     expanded_total={}\tdistinct_identities={}\tdropped_as_duplicate={}",
                    s.canonical_alt_total,
                    s.canonical_alt_max,
                    s.expanded_total,
                    s.distinct_identities,
                    dropped,
                );
            }
            // Per-word dead-branch census, printed beside ALTYIELD.
            if pg_rules::branch_census::enabled() {
                let s = pg_rules::branch_census::snapshot();
                eprintln!("BRANCHCENSUS\t{i}\t{word}\t{}", s.to_tsv());
            }
            // Ground-truth allocator peak/live bytes for this word (docs/research/word-memory-trace.md).
            #[cfg(feature = "alloc-trace")]
            if std::env::var("HC_ALLOC_STATS").is_ok() {
                eprintln!(
                    "ALLOC\t{i}\t{word}\tpeak_bytes={}\tlive_at_end={}",
                    alloc_trace::peak_bytes(),
                    alloc_trace::live_bytes(),
                );
                alloc_trace::reset_peak();
            }
            write_batch_row(
                &mut w,
                i,
                word,
                elapsed_ms,
                status,
                &signature,
                BatchRowTail::new(row_flags, &outcome),
            )
            .map_err(|e| e.to_string())?;
            if let Some(analyses_w) = analyses_w.as_mut() {
                write_parse_analysis_row_spans(
                    analyses_w,
                    i,
                    word,
                    elapsed_ms,
                    &outcome,
                    &grammar,
                    engine,
                    reports_requested
                        .then_some(RowReports {
                            reports: &row_reports,
                            morph_spans,
                            rules: rule_report.as_ref(),
                        })
                        .as_ref(),
                    query_fields,
                )
                .map_err(|e| e.to_string())?;
            }
            if flush_each_word {
                w.flush().map_err(|e| e.to_string())?; // per-line flush (AutoFlush), crash/monitor resumable
                if let Some(analyses_w) = analyses_w.as_mut() {
                    analyses_w.flush().map_err(|e| e.to_string())?;
                }
            }
        }
        if phase_marks && !word_phase_marks {
            phase_mark();
        }
        #[cfg(test)]
        {
            *SERIAL_PARSE_ALT_YIELD.lock().unwrap() = Some(pg_parse::alt_yield::snapshot());
        }
        Ok(())
                })
                .expect("spawn serial parse thread")
                .join()
        });
        match serial {
            Ok(result) => result?,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    } else {
        // Parallel path: hc_parse_batch parallelizes internally and returns results already reindexed to original word order; buffered and written once, no STARTED lines, so --start only skips work with no per-word crash-resume in this mode.
        let start = if diagnostic_run.is_some() {
            start_idx.min(words.len())
        } else {
            start_idx
        };
        let remaining = &words[start..];
        let mut diagnostic_rows = None;
        let mut batch_reports_rows = None;
        let (results, result_start) = if let Some(collector) = &stats_collector {
            let cache = stats_cache
                .as_mut()
                .expect("--stats initializes the batch stats cache before parsing");
            let mut stats_reports = Vec::new();
            let stats_results = parse_batch_with_stats(
                &morpher,
                collector,
                &words,
                threads,
                &opts,
                start_idx,
                &mut cache.0,
                parse_counter,
            )?
            .into_iter()
            .map(|slot| {
                slot.map(|(outcome, reports)| {
                    if reports_requested {
                        stats_reports.push(reports);
                    }
                    outcome
                })
            })
            .collect::<Vec<_>>();
            if reports_requested {
                batch_reports_rows = Some(stats_reports.into_iter());
            }
            (stats_results, 0)
        } else {
            // Without a lexical pattern the guess branch never runs, so `hc_parse_batch` returns the same rows.
            #[cfg(feature = "old-fst")]
            let prefiltered = prefilter.as_mut().map(|prefilter| {
                prefilter.parse_batch(&morpher, remaining, threads, &opts, parse_counter)
            });
            #[cfg(not(feature = "old-fst"))]
            let prefiltered: Option<Vec<pg_parse::BatchWordOutcome>> = None;
            let results = if let Some(results) = prefiltered {
                results
            } else if let Some(trace) = &diagnostic_run {
                let (results, rows): (Vec<_>, Vec<_>) =
                    parse_batch_in_order(remaining, threads, |index, word| {
                        let started = Instant::now();
                        parse_counter.record();
                        let (outcome, row) = trace.parse(&morpher, &opts, start + index, word);
                        (
                            pg_parse::BatchWordOutcome {
                                outcome,
                                elapsed: started.elapsed(),
                            },
                            row,
                        )
                    })
                    .into_iter()
                    .unzip();
                diagnostic_rows = Some(rows.into_iter());
                results
            } else if reports_requested {
                let (results, spans): (Vec<_>, Vec<_>) =
                    parse_batch_in_order(remaining, threads, |_, word| {
                        let started = Instant::now();
                        parse_counter.record();
                        let (outcome, spans) = morpher.parse_word_reports(word, &opts);
                        (
                            pg_parse::BatchWordOutcome {
                                outcome,
                                elapsed: started.elapsed(),
                            },
                            spans,
                        )
                    })
                    .into_iter()
                    .unzip();
                batch_reports_rows = Some(spans.into_iter());
                results
            } else if opts.partials != 0
                || (opts.guess_root && !morpher.lexical_patterns().is_empty())
            {
                parse_batch_with_opts(&morpher, remaining, threads, &opts, parse_counter)
            } else {
                hc_parse_batch(&morpher, remaining, threads)
            };
            (results.into_iter().map(Some).collect(), start)
        };
        for (j, result) in results.into_iter().enumerate() {
            let i = result_start + j;
            let Some(r) = result else {
                continue;
            };
            if i < start_idx {
                continue;
            }
            if let (Some(trace), Some(rows)) = (&mut diagnostic_run, &mut diagnostic_rows) {
                trace.write_row(rows.next().expect("diagnostic row for each parse"))?;
            }
            let word = &words[i];
            let elapsed_ms = r.elapsed.as_millis();
            let status = outcome_status(&r.outcome);
            let signature = match status {
                "SKIPPED" => {
                    skipped += 1;
                    "-".to_string()
                }
                "TIMEOUT" => {
                    timed_out_words += 1;
                    eprintln!("TIMEOUT\t{i}\t{word}");
                    "-".to_string()
                }
                "CAP" | "MEMCAP" => {
                    parsed += 1;
                    capped_words += 1;
                    eprintln!("{status}\t{i}\t{word}");
                    r.outcome.signature()
                }
                _ => {
                    parsed += 1;
                    r.outcome.signature()
                }
            };
            write_batch_row(
                &mut w,
                i,
                word,
                elapsed_ms,
                status,
                &signature,
                BatchRowTail::new(row_flags, &r.outcome),
            )
            .map_err(|e| e.to_string())?;
            if let Some(analyses_w) = analyses_w.as_mut() {
                let word_reports = batch_reports_rows.as_mut().and_then(|rows| rows.next());
                write_parse_analysis_row_spans(
                    analyses_w,
                    i,
                    word,
                    elapsed_ms,
                    &r.outcome,
                    &grammar,
                    engine,
                    word_reports
                        .as_ref()
                        .map(|reports| RowReports {
                            reports,
                            morph_spans,
                            rules: rule_report.as_ref(),
                        })
                        .as_ref(),
                    query_fields,
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    let parse_elapsed_ms = t_parse.elapsed().as_secs_f64() * 1e3;
    w.flush().map_err(|e| e.to_string())?;
    if let Some(analyses_w) = analyses_w.as_mut() {
        analyses_w.flush().map_err(|e| e.to_string())?;
    }

    if let Some(trace) = diagnostic_run {
        trace.finish()?;
    }
    eprintln!("PARSEELAPSED\tengine={timing_engine}\telapsed_ms={parse_elapsed_ms:.3}");
    #[cfg(feature = "old-fst")]
    if let Some(prefilter) = &prefilter {
        eprintln!("PREFILTER-TOTAL\t{}", prefilter.total_line());
    }
    eprintln!(
        "batch complete: {} words parsed ({} skipped), {} hit a search cap, {} timed out [threads={}]",
        parsed,
        skipped,
        capped_words,
        timed_out_words,
        threads,
    );
    if let Some((stats_cache, manifest_path)) = stats_cache {
        if let Some(manifest_path) = manifest_path {
            let LoadedStatsIdentity::Frozen(source) = stats_identity else {
                return Err("missing grammar identity for frozen stats manifest".into());
            };
            let batch_options = stats_manifest::BatchOptions {
                engine: "hc",
                threads,
                work_cap,
                word_mem_cap,
                search_budget_semantics: stats_cmd::SEARCH_BUDGET_SEMANTICS,
                word_timeout_ms,
                guess,
                always_enforce_final_templates,
                start: start_idx,
                analyses_requested: analyses_path_arg.is_some(),
            };
            let _ = stats_cmd::finish_frozen_batch_stats_hc(
                stats_cache,
                std::path::Path::new(manifest_path),
                source,
                batch_options,
            )?;
        } else {
            let _ = stats_cmd::finish_batch_stats_hc(stats_cache)?;
        }
    }
    Ok(())
}

/// `generate <grammar> <root-morpheme-id> [other-morpheme-id ...]` keeps the positional HC-XML `<MorphemeId>` mode; `generate <grammar> --request <request.json>` resolves exact FieldWorks entry/MSA identities from an imported snapshot; `generate <grammar> --requests <file.jsonl|-> [--attested <words.txt>]` answers a JSONL batch of `serve` `generate` requests, marking each surface attested or not against the word list.
fn run_generate(args: &[String]) -> Result<(), String> {
    let cli = cli_args::parse("generate", args)?;
    let grammar_path = &cli.positionals()[0];
    let ids = &cli.positionals()[1..];

    if cli.has("--request") && cli.has("--requests") {
        return Err(cli_error::usage(
            generate_request::GenerateRequestError::MixedSelectors,
        ));
    }
    if cli.has("--requests") {
        if !ids.is_empty() {
            return Err(cli_error::usage(
                generate_request::GenerateRequestError::MixedSelectors,
            ));
        }
        return run_generate_requests(grammar_path, &cli);
    }
    if let Some(flag) = cli.flags().iter().find(|g| {
        [
            "--attested",
            "--out",
            "--append",
            "--trace-all",
            "--max-rows",
            "--start-line",
        ]
        .contains(&g.name)
    }) {
        return Err(crate::cli_error::usage(format!(
            "{} applies only to generate --requests",
            flag.name
        )));
    }

    if let Some(request_path) = cli.value("--request") {
        if !ids.is_empty() {
            return Err(cli_error::usage(
                generate_request::GenerateRequestError::MixedSelectors,
            ));
        }
        let request =
            generate_request::read_request_file(request_path).map_err(|error| error.to_string())?;
        let (grammar, warnings) = load_grammar(grammar_path)?;
        grammar_health::echo_load_warnings(&warnings);
        let words = generate_request::generate_request_words(&grammar, &request)
            .map_err(|error| error.to_string())?;
        for word in words {
            println!("{word}");
        }
        return Ok(());
    }

    let [root_id, other_ids @ ..] = ids else {
        return Err(cli_args::usage(
            "give a <root-morpheme-id>, or --request, or --requests",
        ));
    };

    let (grammar, warnings) = load_grammar(grammar_path)?;
    grammar_health::echo_load_warnings(&warnings);
    // The shared Morpher generation allowance covers seed selection and synthesis.
    let morpher = Morpher::new(&grammar, DEFAULT_GENERATION_WORK_CAP)
        .with_generation_cap(DEFAULT_GENERATION_WORK_CAP);

    let root = lex_entry_by_morpheme_id(&grammar, root_id)
        .ok_or_else(|| format!("no LexicalEntry with <MorphemeId>{root_id}</MorphemeId>"))?;
    let mut others = Vec::with_capacity(other_ids.len());
    for id in other_ids {
        others.push(
            gen_morpheme_by_morpheme_id(&grammar, id)
                .ok_or_else(|| format!("no morpheme with <MorphemeId>{id}</MorphemeId>"))?,
        );
    }

    let outcome =
        morpher.generate_words_bounded(root, &others, pg_featstruct::FeatureStruct::EMPTY);
    if let Some(reason) = outcome.stop_reason {
        return Err(format!("GenerateResourceLimit: {reason}"));
    }
    for w in &outcome.surfaces {
        println!("{w}");
    }
    Ok(())
}

/// `generate <grammar> --requests <file.jsonl|->`: one `serve` `generate` request per input line, one `serve` response per output line on stdout, in input order. A bad line is an error row and the batch goes on; the exit status is 0 once every line is answered, and 1 only for a bad argument, an unreadable input, a grammar that fails to load or a failed write.
#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn run_generate_requests(grammar_path: &str, cli: &cli_args::Parsed) -> Result<(), String> {
    let source = cli
        .value("--requests")
        .expect("run_generate dispatches here on --requests");
    let attested_path = cli.value("--attested");
    let out_path = cli.value("--out");
    let (trace_all, append) = (cli.has("--trace-all"), cli.has("--append"));
    let count = |flag: &str| -> Result<Option<usize>, String> {
        cli.value(flag)
            .map(|v| {
                v.parse::<usize>()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or_else(|| cli_error::usage(format!("{flag} requires a positive integer")))
            })
            .transpose()
    };
    let max_rows = count("--max-rows")?;
    let start_line = count("--start-line")?.unwrap_or(1);
    if append && out_path.is_none() {
        return Err(crate::cli_error::usage("--append applies only with --out"));
    }
    let attested = attested_path
        .map(serve_generate::load_attested_file)
        .transpose()?;
    // Open the input before loading, so a missing file fails fast.
    let input: Box<dyn std::io::BufRead> = if source == "-" {
        Box::new(std::io::BufReader::new(std::io::stdin()))
    } else {
        Box::new(std::io::BufReader::new(
            std::fs::File::open(source).map_err(|e| format!("cannot read {source}: {e}"))?,
        ))
    };
    let (grammar, warnings) = load_grammar(grammar_path)?;
    grammar_health::echo_load_warnings(&warnings);
    // The defaults `pangloss serve` starts with, so a row equals the serve op's answer.
    let morpher = with_guess_override(
        Morpher::new(&grammar, DEFAULT_WORK_CAP.as_morpher_cap())
            .with_word_mem_cap(Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES))
            .with_word_timeout(None),
        None,
    );
    let config = generate_batch::BatchConfig {
        attested: attested.as_ref(),
        trace_all,
        start_line,
        max_rows,
    };
    // Opened last: a run that fails before generating must not truncate an existing --out file.
    let out_file = out_path
        .map(|path| {
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(append)
                .truncate(!append)
                .open(path)
                .map_err(|e| format!("cannot write {path}: {e}"))
        })
        .transpose()?;
    let summary = match out_file {
        Some(file) => {
            let mut writer = std::io::BufWriter::new(file);
            let summary =
                generate_batch::run_requests(&grammar, &morpher, &config, input, &mut writer)
                    .map_err(|e| format!("generate --requests: {e}"))?;
            std::io::Write::flush(&mut writer).map_err(|e| format!("generate --requests: {e}"))?;
            println!("{}", summary.render(out_path));
            summary
        }
        None => {
            let stdout = std::io::stdout();
            generate_batch::run_requests(&grammar, &morpher, &config, input, stdout.lock())
                .map_err(|e| format!("generate --requests: {e}"))?
        }
    };
    if summary.errors > 0 {
        eprintln!(
            "generate --requests: {} of {} rows were refused; see the error rows",
            summary.errors, summary.rows
        );
    }
    Ok(())
}

/// The `LexEntryId` of the `LexicalEntry` whose `<MorphemeId>` text is `id`.
fn lex_entry_by_morpheme_id(g: &Grammar, id: &str) -> Option<LexEntryId> {
    g.entries
        .iter()
        .position(|e| g.morphemes[e.morpheme.0 as usize].morph_id.as_deref() == Some(id))
        .map(|idx| LexEntryId(idx as u32))
}

/// A `GenMorpheme` for the "other morpheme" whose `<MorphemeId>` text is `id`: either a `NonHead` lexical entry or a `Rule` (an affix-process/realizational rule; a `CompoundingRule` never has a `<MorphemeId>` of its own).
fn gen_morpheme_by_morpheme_id(g: &Grammar, id: &str) -> Option<GenMorpheme> {
    if let Some(le) = lex_entry_by_morpheme_id(g, id) {
        return Some(GenMorpheme::NonHead(le));
    }
    g.mrules.iter().enumerate().find_map(|(idx, r)| {
        let m = match r {
            MorphRuleDef::AffixProcess(d) => Some(d.morpheme),
            MorphRuleDef::Realizational(d) => Some(d.morpheme),
            MorphRuleDef::Compounding(_) => None,
        };
        m.filter(|&mid| g.morphemes[mid.0 as usize].morph_id.as_deref() == Some(id))
            .map(|_| GenMorpheme::Rule(MRuleId(idx as u32)))
    })
}

/// The serial parse thread's alt-yield snapshot, handed back because its thread-local counters die with it.
#[cfg(test)]
static SERIAL_PARSE_ALT_YIELD: std::sync::Mutex<Option<pg_parse::alt_yield::AltYieldSnapshot>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
mod tests;
