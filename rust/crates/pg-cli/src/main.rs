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
//! `N > 1` routes through `pg_parse::run_in_ticket_order` with no `STARTED` lines. Unlike
//! `RunParallel`, each row is written (and flushed) as soon as every earlier row has been, so a
//! killed run leaves an in-order prefix (`batch_stream.rs`, #1263); `--stats`
//! still writes after the last word. This is a deliberate Rust-side
//! choice (C# keys the split on flag presence; we key it on thread count).
//!
//! ## `import` and `.json`/`.fwdata`/`.fwbackup` grammar dispatch
//! `import <project.fwdata/.fwbackup> [--out <out.json>]` loads via `pg_load::read_snapshot_with_options` and writes the resulting
//! `pg_snapshot::Snapshot::to_json()` to `--out <out.json>`. `ImportReport` warnings (dangling refs,
//! unsupported constructs, log-and-skip decisions) and `Snapshot::validate()` warnings (dangling
//! GUID cross-references *within* the snapshot) are printed to stderr, clearly labeled and kept
//! separate since they come from different stages of the pipeline. A fatal provenance issue
//! refuses publication because the resulting snapshot omitted required source data; nonfatal
//! warnings remain visible while import can complete.
//!
//! ## `grammar-health` (see `grammar_health.rs`'s own doc for the full contract)
//! `grammar-health <grammar> [--out <out.json>] [--fw-project <project>] [--log-guids]
//! [--stored-analyses bounded|all|off] [--shadowed [--include-selectable]]` runs the ported
//! `hc-*` HermitCrab grammar-authoring checks
//! (`pg_grammar::grammar_health::check_grammar_health`) and prints/writes a versioned JSON
//! report that asks whether the grammar is well-formed for its author.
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
mod batch;
mod batch_facts;
mod batch_limit;
mod batch_query;
pub(crate) use batch::{
    parse_affecting_env_set_for_cache, parse_batch_in_order, parse_stats_profile, run_batch,
    run_batch_with_counter, BatchParseCounter, BATCH_TSV_VERSION,
};
#[cfg(test)]
pub(crate) use batch::{run_batch_counted, SERIAL_PARSE_ALT_YIELD};
mod batch_result_cache;
mod batch_row;
mod batch_rules;
mod batch_screen;
mod batch_stream;
mod diagnostics_out;
mod formats;
mod grammar_digest;
mod output_paths;
mod retire;
mod rule_diagnostics_cmd;
#[cfg(test)]
#[path = "../tests/scratch_support.rs"]
mod test_scratch;
#[cfg(test)]
mod test_support;
mod translate_diff_cmd;
mod without;
mod worker;
use output_paths::{
    path_key, reject_analysis_path_collisions, reject_tsv_path_collisions, same_path,
};

use std::fs;
use std::process::ExitCode;
use std::time::Duration;

use std::sync::Arc;

use pg_grammar::compile::CompileDetail;
use pg_grammar::model::{Grammar, LexEntryId, MRuleId, MorphRuleDef};
use pg_parse::GenMorpheme;
use pg_service::rich_trace;
use pg_stats::WorkCap;

pub(crate) mod build_info;
mod cli_args;
mod cli_error;
mod compile_failure;
mod cost_compare;
mod diagnostic;
mod engine;
mod export_fwmd_cmd;
mod export_fwmd_project;
mod export_hc_xml_cmd;
mod facts_cmd;
mod generate_batch;
mod generate_target;
pub mod grammar_health;
mod parse_analysis_row;
mod parse_cmd;
mod phonology_examples;
mod rank_readings;
mod readings_histogram;
mod screen_cmd;
mod serve;
mod serve_shadowed;
mod speller_bench_cmd;
mod stats_cmd;
mod stats_manifest;
mod stored_analysis_health;
mod surface;
mod surface_detail;
mod why_not_cmd;
mod why_not_suite;

pub(crate) fn validate_details(
    trace_requested: bool,
    json: bool,
    details: bool,
    has_text_output_flags: bool,
) -> Result<(), String> {
    if details && !trace_requested {
        return Err(crate::cli_error::usage("--trace-details requires --trace"));
    }
    if details && !json {
        return Err(crate::cli_error::usage("--trace-details requires --json"));
    }
    if details && has_text_output_flags {
        return Err(crate::cli_error::usage(
            "--trace-details cannot be combined with --gloss",
        ));
    }
    Ok(())
}

#[cfg(test)]
use parse_analysis_row::write_parse_analysis_row;
use parse_analysis_row::ReadingOut;

/// A runaway guard, never a tuning knob: 5,000,000,000 work steps, the cap a 50,000,000-attempt limit implied at 100 work steps per attempt.
const DEFAULT_WORK_CAP: WorkCap = WorkCap::Finite(
    std::num::NonZeroU64::new(pg_parse::EngineConfig::cli().work_cap as u64).unwrap(),
);

fn parse_work_cap(value: &str) -> Result<WorkCap, String> {
    value.parse::<WorkCap>().map_err(cli_error::usage)
}

/// `--capture-cap-mib N|unbounded`: MiB of matcher capture state one word may hold at once, as the byte ceiling `EngineConfig::capture_cap` takes.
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

/// Inert until `--cost-column` turns counting on.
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
    worker::run_on_worker(run)
}

fn run() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if let Some(command) = args.get(1) {
        pg_cost::oom::set_command(command);
    }
    force_allocation_failure_for_test();
    match args.get(1).map(String::as_str) {
        Some("--version") | Some("-V") => build_info::print_version(),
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

/// `import <project.fwdata/.fwbackup> [--out <out.json> [--no-provenance | --full-provenance] [--compact] | --digest]`: runs `pg-fwdata` over a FieldWorks project file and writes the snapshot only when its import provenance has no fatal issue; tolerated warnings and snapshot-validation warnings remain visible under separate headings.
#[allow(clippy::print_stderr, clippy::disallowed_methods)]
fn run_import(args: &[String]) -> Result<(), String> {
    let cli = cli_args::parse("import", args)?;
    let [fwdata_path] = cli.positionals() else {
        unreachable!("the parser enforces import's one positional");
    };
    let out_path = cli.value("--out");
    let digest_only = cli.has("--digest");
    let no_provenance = cli.has("--no-provenance");
    let compact = cli.has("--compact");
    let explicit_full_provenance = cli.has("--full-provenance");
    if digest_only && out_path.is_some() {
        return Err(cli_error::usage(
            "--digest writes no snapshot, so it cannot be combined with --out",
        ));
    }
    if digest_only && no_provenance {
        return Err(cli_error::usage(
            "--digest writes no snapshot, so it cannot be combined with --no-provenance",
        ));
    }
    if digest_only && compact {
        return Err(cli_error::usage(
            "--digest writes no snapshot, so it cannot be combined with --compact",
        ));
    }
    if digest_only && explicit_full_provenance {
        return Err(cli_error::usage(
            "--digest writes no snapshot, so it cannot be combined with --full-provenance",
        ));
    }
    if explicit_full_provenance && no_provenance {
        return Err(cli_error::usage(
            "--full-provenance cannot be combined with --no-provenance",
        ));
    }

    let kind = pg_load::SourceKind::sniff(std::path::Path::new(fwdata_path));
    let digests_snapshot = digest_only && kind == pg_load::SourceKind::SnapshotJson;
    if !kind.is_fieldworks() && !digests_snapshot {
        return Err(format!(
            "import {fwdata_path}: expected a FieldWorks project (.fwdata or .fwbackup)"
        ));
    }
    let full_provenance = !digest_only && !no_provenance;
    let read_options = pg_load::LoadOptions {
        // Neither --digest nor --no-provenance emits full conversionProvenance, so a lean import suffices.
        import: if full_provenance {
            pg_load::ImportDetail::Full
        } else {
            pg_load::ImportDetail::Lean
        },
        include_stored_analyses: full_provenance,
        include_wfi_glosses: full_provenance,
        ..Default::default()
    };
    let read =
        pg_load::read_snapshot_with_options(std::path::Path::new(fwdata_path), &read_options)
            .map_err(|e| e.to_string())?;
    let snapshot = read.snapshot;

    if pg_load::import_has_fatal_issues(&snapshot.conversion_provenance) {
        let failure = compile_failure::CompileFailure::from_import_provenance(
            fwdata_path,
            &snapshot.conversion_provenance,
        );
        return Err(serde_json::to_string(&failure)
            .map_err(|error| format!("serialize import refusal: {error}"))?);
    }

    let validate_warnings = snapshot.validate();
    grammar_health::echo_import_report(&read.warnings, &validate_warnings);
    diagnostics_out::record_load(&read.warnings);
    diagnostics_out::record_load(&validate_warnings);

    if digest_only {
        println!("{}", grammar_digest::DigestReport::new(&snapshot).to_json());
        return Ok(());
    }
    let json = match (no_provenance, compact) {
        (true, _) => snapshot.to_compact_json_minimal_provenance(),
        (false, true) => snapshot.to_compact_json(),
        (false, false) => snapshot.to_json(),
    };
    match out_path {
        Some(out_path) => {
            fs::write(out_path, json).map_err(|e| format!("write {out_path}: {e}"))?
        }
        None => println!("{json}"),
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
    grammar: Arc<Grammar>,
    warnings: Vec<pg_snapshot::Warning>,
    stored_analyses: Vec<pg_fwdata::StoredAnalysis>,
    /// The wordforms a person marked correct or incorrect in a FieldWorks project; empty for any other input.
    wordform_spellings: pg_fwdata::WordformSpellings,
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
    pub compiled: Option<pg_load::CompileRecord>,
    capture_diagnostic_slots: bool,
    diagnostic_slots: diagnostic::SlotBindings,
}

impl ImportCapture {
    /// Keeps what the import produced: whether it is refused and, if not, its snapshot JSON. Returns whether the compile's results may be kept for facts, which they may only when that JSON parses back to an equal snapshot.
    fn record_import(&mut self, snapshot: &pg_snapshot::Snapshot) -> bool {
        self.import_refused = pg_load::import_has_fatal_issues(&snapshot.conversion_provenance);
        if self.import_refused {
            return false;
        }
        let json = snapshot.to_json();
        let reusable = self.keep_compile
            && pg_snapshot::Snapshot::from_json(&json).is_ok_and(|parsed| &parsed == snapshot);
        self.snapshot_json = Some(json);
        reusable
    }
}

fn load_grammar_impl(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    load_grammar_capturing_with(
        path,
        capture_metadata,
        stats_request,
        None,
        None,
        false,
        true,
    )
}

pub(crate) fn load_grammar_impl_with_wfi_glosses(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
    include_wfi_glosses: bool,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    load_grammar_capturing_with(
        path,
        capture_metadata,
        stats_request,
        None,
        None,
        include_wfi_glosses,
        false,
    )
}

pub(crate) fn load_grammar_capturing(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
    capture: Option<&mut ImportCapture>,
    digest: Option<&mut Option<grammar_digest::DigestReport>>,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    load_grammar_capturing_with(
        path,
        capture_metadata,
        stats_request,
        capture,
        digest,
        false,
        true,
    )
}

pub(crate) fn load_grammar_capturing_with(
    path: &str,
    capture_metadata: bool,
    stats_request: StatsIdentityRequest,
    mut capture: Option<&mut ImportCapture>,
    digest: Option<&mut Option<grammar_digest::DigestReport>>,
    include_wfi_glosses: bool,
    include_stored_analyses: bool,
) -> Result<LoadedGrammar, compile_failure::GrammarLoadError> {
    let kind = pg_load::SourceKind::sniff(std::path::Path::new(path));
    let frozen = stats_request == StatsIdentityRequest::Frozen;
    let diagnostic_slots = capture
        .as_ref()
        .is_some_and(|capture| capture.capture_diagnostic_slots);
    let import_capture = !diagnostic_slots && kind.is_fieldworks() && capture.is_some();
    let keep_compile =
        import_capture && capture.as_ref().is_some_and(|capture| capture.keep_compile);
    let capture_source_bytes = frozen
        || (capture_metadata && kind == pg_load::SourceKind::HcXml)
        || (stats_request == StatsIdentityRequest::Reusable
            && matches!(
                kind,
                pg_load::SourceKind::HcXml | pg_load::SourceKind::FwBackup
            ));
    let options = pg_load::LoadOptions {
        detail: if diagnostic_slots || keep_compile {
            CompileDetail::Full
        } else {
            CompileDetail::GrammarOnly
        },
        import: if import_capture || frozen {
            pg_load::ImportDetail::Full
        } else {
            pg_load::ImportDetail::Lean
        },
        capture_source_bytes,
        include_wfi_glosses,
        include_stored_analyses,
        ..Default::default()
    };
    let loaded = match pg_load::load(pg_load::Source::Path(std::path::Path::new(path)), &options) {
        Ok(loaded) => loaded,
        Err(pg_load::LoadRefusal::Compile { error, snapshot }) => {
            if let (true, Some(capture), Some(snapshot)) =
                (import_capture, capture.as_deref_mut(), snapshot.as_deref())
            {
                capture.record_import(snapshot);
            }
            return Err(map_compile_refusal(path, error, snapshot.as_deref()));
        }
        Err(other) => return Err(other.to_string().into()),
    };
    let pg_load::Loaded {
        grammar,
        diagnostics: warnings,
        substrate,
        snapshot,
        stored_analyses,
        wordform_spellings,
        compile,
        import_elapsed,
        compile_elapsed,
        source_bytes,
    } = loaded;
    if snapshot.is_some() {
        serve::record_ms(&serve::IMPORT_MS, import_elapsed);
        serve::record_ms(&serve::COMPILE_MS, compile_elapsed);
    }
    if let (Some(capture), Some(snapshot), Some(compile)) = (capture, snapshot.as_ref(), compile) {
        if diagnostic_slots {
            capture.diagnostic_slots =
                diagnostic::SlotBindings::from_decisions(&compile.load_decisions);
        } else if import_capture {
            let reusable = capture.record_import(snapshot);
            if keep_compile && reusable {
                capture.compiled = Some(compile);
            }
        }
    }
    if let Some(digest) = digest {
        *digest = snapshot.as_ref().map(grammar_digest::DigestReport::new);
    }
    let stats_identity = stats_identity_of(
        stats_request,
        kind,
        snapshot.as_ref(),
        source_bytes.as_deref(),
    )?;
    let metadata = capture_metadata
        .then(|| trace_metadata_of(&grammar, kind, snapshot, source_bytes.as_deref()));
    drop(source_bytes);
    diagnostics_out::record_load(&warnings);
    Ok(LoadedGrammar {
        grammar,
        warnings,
        stored_analyses,
        wordform_spellings,
        metadata,
        stats_identity,
        substrate,
    })
}

fn stats_identity_of(
    stats_request: StatsIdentityRequest,
    kind: pg_load::SourceKind,
    snapshot: Option<&pg_snapshot::Snapshot>,
    source_bytes: Option<&[u8]>,
) -> Result<LoadedStatsIdentity, String> {
    let bytes = || source_bytes.expect("capture_source_bytes read the source file");
    let snap = || snapshot.expect("a snapshot load returns its snapshot");
    Ok(match (stats_request, kind) {
        (StatsIdentityRequest::None, _) => LoadedStatsIdentity::None,
        (
            StatsIdentityRequest::Reusable,
            pg_load::SourceKind::HcXml | pg_load::SourceKind::FwBackup,
        ) => LoadedStatsIdentity::Reusable(stats_manifest::sha256_hex(bytes())),
        (StatsIdentityRequest::Reusable, _) => LoadedStatsIdentity::Reusable(snap().grammar_hash()),
        (StatsIdentityRequest::Frozen, pg_load::SourceKind::HcXml) => {
            let xml = std::str::from_utf8(bytes()).expect("pg-load validated UTF-8");
            LoadedStatsIdentity::Frozen(stats_manifest::SourceIdentity::from_hc_xml(xml)?)
        }
        (StatsIdentityRequest::Frozen, pg_load::SourceKind::SnapshotJson) => {
            let json = std::str::from_utf8(bytes()).expect("pg-load validated UTF-8");
            LoadedStatsIdentity::Frozen(
                stats_manifest::SnapshotSourceHashes::from_source(json)?.with_snapshot(snap()),
            )
        }
        (StatsIdentityRequest::Frozen, _) => LoadedStatsIdentity::Frozen(
            stats_manifest::SourceIdentity::from_imported_snapshot(bytes(), snap())?,
        ),
    })
}

fn trace_metadata_of(
    grammar: &Grammar,
    kind: pg_load::SourceKind,
    snapshot: Option<pg_snapshot::Snapshot>,
    source_bytes: Option<&[u8]>,
) -> rich_trace::TraceMetadata {
    match (snapshot, kind) {
        (Some(snapshot), pg_load::SourceKind::SnapshotJson) => {
            rich_trace::metadata_from_snapshot(snapshot, "snapshot")
        }
        (Some(snapshot), _) => rich_trace::metadata_from_snapshot(snapshot, "fwdata"),
        (None, _) => rich_trace::metadata_from_xml(
            grammar,
            stats_manifest::sha256_hex(
                source_bytes.expect("an HC XML load with metadata captured its bytes"),
            ),
        ),
    }
}

pub(crate) fn map_compile_refusal(
    path: &str,
    error: pg_grammar::GrammarError,
    snapshot: Option<&pg_snapshot::Snapshot>,
) -> compile_failure::GrammarLoadError {
    let failure = Box::new(compile_failure::CompileFailure::new(path, error, snapshot));
    diagnostics_out::record_items(&failure.diagnostics);
    compile_failure::GrammarLoadError::Compile(failure)
}

pub(crate) fn compile_observed_fwdata(
    path: &str,
    snapshot: pg_snapshot::Snapshot,
    warnings: Vec<pg_snapshot::Warning>,
) -> Result<Arc<Grammar>, String> {
    let options = pg_load::LoadOptions {
        detail: CompileDetail::GrammarOnly,
        import: pg_load::ImportDetail::Lean,
        ..Default::default()
    };
    let loaded = match pg_load::compile_snapshot(&snapshot, warnings, &options) {
        Ok(loaded) => loaded,
        Err(pg_load::LoadRefusal::Compile { error, .. }) => {
            return Err(map_compile_refusal(path, error, Some(&snapshot)).into_command_error());
        }
        Err(other) => return Err(crate::cli_error::grammar_load_failed(other.to_string())),
    };
    diagnostics_out::record_load(&loaded.diagnostics);
    grammar_health::echo_substrate_report(&loaded.substrate);
    Ok(loaded.grammar)
}

pub(crate) fn load_grammar(
    path: &str,
) -> Result<(Arc<Grammar>, Vec<pg_snapshot::Warning>), String> {
    load_grammar_with_wfi_glosses(path, false)
}

pub(crate) fn load_grammar_with_wfi_glosses(
    path: &str,
    include_wfi_glosses: bool,
) -> Result<(Arc<Grammar>, Vec<pg_snapshot::Warning>), String> {
    let loaded = load_grammar_impl_with_wfi_glosses(
        path,
        false,
        StatsIdentityRequest::None,
        include_wfi_glosses,
    )
    .map_err(|error| error.into_command_error())?;
    grammar_health::echo_substrate_report(&loaded.substrate);
    Ok((loaded.grammar, loaded.warnings))
}

fn load_diagnostic_grammar(
    path: &str,
) -> Result<(LoadedGrammar, diagnostic::SlotBindings), String> {
    let mut capture = ImportCapture {
        capture_diagnostic_slots: true,
        ..Default::default()
    };
    let loaded = load_grammar_capturing(
        path,
        true,
        StatsIdentityRequest::None,
        Some(&mut capture),
        None,
    )
    .map_err(|error| diagnostic::error("compile", error))?;
    grammar_health::echo_substrate_report(&loaded.substrate);
    Ok((loaded, capture.diagnostic_slots))
}

/// The command line's engine configuration: the runaway-guard defaults with the flags that bound a word.
pub(crate) fn engine_config(
    work_cap: WorkCap,
    word_mem_cap: Option<usize>,
    word_timeout: Option<Duration>,
) -> pg_parse::EngineConfig {
    pg_parse::EngineConfig::cli()
        .with_work_cap(work_cap.as_morpher_cap())
        .with_word_mem_cap(word_mem_cap)
        .with_word_timeout(word_timeout)
}

/// `generate <grammar> <root-morpheme-id> [other-morpheme-id ...]` keeps the positional HC-XML `<MorphemeId>` mode; `generate <grammar> --request <request.json>` resolves exact FieldWorks entry/MSA identities from an imported snapshot; `generate <grammar> --requests <file.jsonl|-> [--attested <words.txt>]` answers a JSONL batch of `serve` `generate` requests, marking each surface attested or not against the word list.
fn run_generate(args: &[String]) -> Result<(), String> {
    let cli = cli_args::parse("generate", args)?;
    let grammar_path = &cli.positionals()[0];
    let ids = &cli.positionals()[1..];

    if cli.has("--request") && cli.has("--requests") {
        return Err(cli_error::usage(
            pg_service::ops::generate::request::GenerateRequestError::MixedSelectors,
        ));
    }
    if cli.has("--requests") {
        if !ids.is_empty() {
            return Err(cli_error::usage(
                pg_service::ops::generate::request::GenerateRequestError::MixedSelectors,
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
            "--lexicon",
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
                pg_service::ops::generate::request::GenerateRequestError::MixedSelectors,
            ));
        }
        let request = pg_service::ops::generate::request::read_request_file(request_path)
            .map_err(|error| error.to_string())?;
        let (grammar, warnings) = load_grammar(grammar_path)?;
        grammar_health::echo_load_warnings(&warnings);
        let words = pg_service::ops::generate::request::generate_request_words(
            &grammar,
            &pg_parse::EngineConfig::cli(),
            &request,
        )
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
    let morpher = pg_parse::EngineConfig::cli()
        .for_generation()
        .build(Arc::clone(&grammar));
    grammar_health::echo_unbuilt_checks(&morpher);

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
        .map(pg_service::ops::generate::load_attested_file)
        .transpose()?;
    // Open the input before loading, so a missing file fails fast.
    let input: Box<dyn std::io::BufRead> = if source == "-" {
        Box::new(std::io::BufReader::new(std::io::stdin()))
    } else {
        Box::new(std::io::BufReader::new(
            std::fs::File::open(source).map_err(|e| format!("cannot read {source}: {e}"))?,
        ))
    };
    let lexicon_path = cli.value("--lexicon");
    let loaded = load_grammar_impl(
        grammar_path,
        lexicon_path.is_some(),
        StatsIdentityRequest::None,
    )
    .map_err(|error| error.into_command_error())?;
    grammar_health::echo_substrate_report(&loaded.substrate);
    grammar_health::echo_load_warnings(&loaded.warnings);
    let grammar = loaded.grammar;
    let lexicon_grammar_hash = loaded
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.grammar_hash.clone());
    // The defaults `pangloss serve` starts with, so a row equals the serve op's answer.
    let engine_config = pg_parse::EngineConfig::cli();
    let morpher = Arc::new(engine_config.build(Arc::clone(&grammar)));
    grammar_health::echo_unbuilt_checks(&morpher);
    let supplied = match lexicon_path {
        Some(path) => {
            let loaded_lex = pg_service::ops::lexicon::supplied_morpher(
                path,
                Arc::clone(&grammar),
                lexicon_grammar_hash.as_deref().unwrap_or_default(),
                engine_config,
                &morpher,
            )
            .map_err(|error| {
                crate::cli_error::bad_request(format!(
                    "--lexicon {path}: {} ({})",
                    error.message,
                    error.code.wire()
                ))
            })?;
            if !loaded_lex.report.inactive_entries.is_empty() {
                grammar_health::echo_note(&format!(
                    "pangloss generate: --lexicon {path}: {} entries are inactive and add no root",
                    loaded_lex.report.inactive_entries.len()
                ));
            }
            Some((loaded_lex.morpher, loaded_lex.snapshot))
        }
        None => None,
    };
    let config = generate_batch::BatchConfig {
        attested: attested.as_ref(),
        trace_all,
        start_line,
        max_rows,
        supplied,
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

#[cfg(test)]
mod tests;
