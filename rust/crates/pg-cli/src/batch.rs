//! `batch <grammar> <words.txt>`: sequential and parallel batch parsing, TSV/JSONL row emission, diagnostics, and optional stats collection.

use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_parse::Morpher;
use pg_stats::{StatsProfile, WorkCap};

#[cfg(feature = "alloc-trace")]
use crate::alloc_trace;
use crate::output_paths::{
    path_key, reject_analysis_path_collisions, reject_frozen_stats_path_collisions, same_path,
};
use crate::parse_analysis_row::{write_not_parsed_row, write_parse_analysis_row_spans, RowReports};
use crate::{
    batch_facts, batch_limit, batch_query, batch_result_cache, batch_rules, batch_screen,
    batch_stream, cli_args, diagnostic, engine, engine_config, grammar_health,
    load_diagnostic_grammar, load_grammar_capturing, parse_capture_cap, parse_word_mem_cap,
    parse_work_cap, retire, stats_cmd, stats_manifest, LoadedGrammar, LoadedStatsIdentity,
    StatsIdentityRequest, DEFAULT_WORK_CAP,
};

#[derive(Clone, Default)]
pub(crate) struct BatchParseCounter {
    #[cfg(test)]
    fires: Arc<AtomicUsize>,
}

impl BatchParseCounter {
    pub(crate) fn record(&self) {
        #[cfg(test)]
        self.fires.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn count(&self) -> usize {
        self.fires.load(Ordering::Relaxed)
    }
}

/// Version 5 removes the `steps` column from `--work-columns`, which now writes only `work_steps`; `--cost-column` writes `work_steps` then `cost`, so the two layouts differ by field count.
pub(crate) const BATCH_TSV_VERSION: u32 = 5;

/// The columns a `batch` result row carries after `signature`.
pub(crate) struct BatchRowTail {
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
    pub(crate) fn new(flags: BatchRowFlags, outcome: &pg_parse::ParseOutcome) -> Self {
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
pub(crate) struct BatchRowFlags {
    pub(crate) engine: Option<engine::Engine>,
    pub(crate) partials: bool,
    pub(crate) guess: bool,
    pub(crate) work_columns: bool,
    pub(crate) cost_column: bool,
    pub(crate) trace_rejections: bool,
}

/// Writes one `idx word elapsed_ms status signature [guessed] [work_steps] [cost]` row; see `docs/formats/batch-tsv.md`.
pub(crate) fn write_batch_row<W: Write>(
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

pub(crate) fn parse_stats_profile(value: &str) -> Result<StatsProfile, String> {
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
    done: &(dyn Fn(usize, &pg_parse::BatchWordOutcome) + Sync),
) -> Vec<pg_parse::BatchWordOutcome> {
    parse_batch_in_order(
        words,
        max_threads,
        |_, word| {
            let start = Instant::now();
            parse_counter.record();
            let outcome = morpher.parse_word_opts(word, opts);
            let elapsed = start.elapsed();
            pg_parse::BatchWordOutcome { outcome, elapsed }
        },
        done,
    )
}

/// `done` runs on the worker that parsed word `index`, as soon as its result exists.
pub(crate) fn parse_batch_in_order<T: Send>(
    words: &[String],
    max_threads: usize,
    parse: impl Fn(usize, &str) -> T + Sync,
    done: &(dyn Fn(usize, &T) + Sync),
) -> Vec<T> {
    let order: Vec<usize> = (0..words.len()).collect();
    pg_parse::run_in_ticket_order(&order, max_threads, |index| {
        let result = parse(index, &words[index]);
        done(index, &result);
        result
    })
}

/// One `--stats` word's outcome and the per-reading reports asked for; `None` for a word the stats cache already holds.
type StatsBatchResult = Option<(
    pg_parse::BatchWordOutcome,
    pg_parse::morpher::options::ReadingReports,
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

/// The per-word diagnostic environment variables. `HC_ALLOC_STATS` counts only in an `alloc-trace` build.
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
    pg_rules::morph::analysis_affix::dedup_profile::reset();
    pg_rules::stratum::frontier_profile::reset();
    pg_rules::word_stats::reset();
    pg_parse::alt_yield::reset();
    pg_rules::branch_census::reset();
    pg_parse::root_trie::take_identity_refusals();
    pg_rules::rewrite::mut_shape::take_class_identity_nodes();
    #[cfg(feature = "alloc-trace")]
    alloc_trace::reset_peak();
}

pub(crate) fn run_batch(args: &[String]) -> Result<(), String> {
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

pub(crate) fn run_batch_with_counter(
    args: &[String],
    parse_counter: &BatchParseCounter,
) -> Result<(), String> {
    let parsed = cli_args::parse("batch", args)?;
    // Before any side effect: a refused combination writes nothing.
    let screen_first = batch_screen::mode(&parsed)?;
    let max_words = batch_limit::max_words(&parsed)?;
    if parsed.has("--result-cache") {
        return batch_result_cache::run(&parsed, parse_counter);
    }
    diagnostic::with_options(&parsed, |parsed, diagnostic| {
        run_batch_impl(parsed, parse_counter, diagnostic, screen_first, max_words)
    })
}

fn run_batch_impl(
    parsed: &cli_args::Parsed,
    parse_counter: &BatchParseCounter,
    diagnostic: Option<diagnostic::Options<'_>>,
    screen_first: Option<batch_screen::Mode>,
    max_words: Option<usize>,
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
    let mut analysis_facts_flag = false;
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
            "--analysis-facts" => analysis_facts_flag = true,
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
    if without_arg.is_some()
        && (retire_arg.is_some()
            || stats_requested
            || partials != 0
            || engine.is_some()
            || diagnostic.is_some()
            || cache_path_arg.is_some()
            || stats_manifest_path_arg.is_some())
    {
        return Err(crate::cli_error::usage("--without cannot be combined with --retire, --stats, --partials, --engine, --cache, --stats-manifest or a diagnostic run"));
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
        if stats_requested
            || stats_profile.is_some()
            || cache_path_arg.is_some()
            || stats_manifest_path_arg.is_some()
        {
            return Err(diagnostic::error(
                "unsupported",
                "rejection trace requires no stats or cache",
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
    if redundant_deletions_arg == Some(false) && stats_requested {
        return Err(crate::cli_error::usage(
            "--remove-redundant-deletion-unapplications=false cannot be combined with --stats: the stats cache does not record it, so the cache could not be told from a default run",
        ));
    }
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
        && (analyses_path_arg.is_none() || stats_requested || partials != 0 || diagnostic.is_some())
    {
        return Err(crate::cli_error::usage("--morph-spans requires --analyses and cannot be combined with --stats, --partials or a diagnostic run"));
    }
    if rules_fired && (analyses_path_arg.is_none() || partials != 0 || diagnostic.is_some()) {
        return Err(crate::cli_error::usage("--rules-fired requires --analyses and cannot be combined with --partials or a diagnostic run"));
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
            || start_idx != 0
            || work_columns
            || cost_column
            || !flush_each_word
            || phase_marks
            || cache_path_arg.is_some())
    {
        return Err(crate::cli_error::usage("--retire cannot be combined with --analyses, --stats, --partials, --engine, --start, --work-columns, --cost-column, --no-flush, --phase-marks, --cache or a diagnostic run"));
    }
    if query_fields_flag && analyses_path_arg.is_none() {
        return Err(crate::cli_error::usage(
            "--query-fields requires --analyses",
        ));
    }
    if analysis_facts_flag && (analyses_path_arg.is_none() || partials != 0 || diagnostic.is_some())
    {
        return Err(crate::cli_error::usage("--analysis-facts requires --analyses and cannot be combined with --partials or a diagnostic run"));
    }
    let query_fields = query_fields_flag.then(|| batch_query::QueryFields::new(&work_cap));
    if cost_column && stats_requested {
        return Err(crate::cli_error::usage(
            "--cost-column cannot be combined with --stats, whose collector would be counted as parse cost"
                ));
    }
    if cost_column && diagnostic.is_none() {
        pg_cost::enable().map_err(|e| e.to_string())?;
    }

    let cache_dir = parsed.value("--cache-dir").map(std::path::PathBuf::from);
    let cache_digest = cache_dir
        .as_ref()
        .and_then(|_| crate::screen_cmd::grammar_file_digest(grammar_path));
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
            wordform_spellings: Default::default(),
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
        let mut digest = None;
        let loaded = load_grammar_capturing(
            grammar_path,
            false,
            stats_request,
            None,
            analyses_path_arg.is_some().then_some(&mut digest),
        )
        .map_err(|error| error.into_command_error())?;
        grammar_health::echo_substrate_report(&loaded.substrate);
        if let Some(digest) = digest {
            grammar_health::echo_note(&format!("GRAMMARDIGEST\t{}", digest.to_json()));
        }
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
    let mut words: Vec<String> = source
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
        grammar_health::echo_note(&format!("RETIRE\t{counts:?}"));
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

    let mut counts = batch_stream::BatchCounts::default();

    let t_morpher = Instant::now();
    let morpher = engine_config(
        work_cap,
        word_mem_cap,
        word_timeout_ms.map(Duration::from_millis),
    )
    .with_redundant_deletions(redundant_deletions_arg)
    .with_guess(Some(guess))
    .with_capture_cap(capture_cap)
    .with_always_enforce_final_templates(Some(always_enforce_final_templates))
    .build(Arc::clone(&grammar));
    let morpher_build_ms = t_morpher.elapsed().as_secs_f64() * 1e3;
    let timing_engine = if engine.is_some() { "hc" } else { "default" };
    grammar_health::echo_note(&format!("LOADTIME\tengine={timing_engine}\tgrammar_load_ms={grammar_load_ms:.3}\tmorpher_build_ms={morpher_build_ms:.3}\ttotal_ms={:.3}",
        grammar_load_ms + morpher_build_ms));
    // After the grammar edits of `--without`, so the screen and the parser read one grammar; the screen is dropped before the parse.
    let prescreen = match screen_first {
        Some(mode) => batch_screen::prescreen(
            mode,
            batch_screen::Build {
                grammar: &grammar,
                grammar_path,
                cache: cache_dir.as_deref().map(|dir| (dir, cache_digest)),
                threads,
            },
            &words,
            start_idx,
            max_words,
        ),
        None => batch_screen::Prescreen::unscreened(words.len(), max_words),
    };
    // Past the limit nothing is parsed; those words get their rows after the parse.
    let past_limit = words.split_off(prescreen.cut());
    let opts = morpher
        .project_parse_options()
        .with_partials(partials)
        .with_morph_spans(morph_spans)
        .with_rules_fired(rules_fired);
    let reports_requested = morph_spans || rules_fired;
    let analysis_facts = analysis_facts_flag.then(|| batch_facts::AnalysisFacts::new(&grammar));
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
                .stack_size(pg_service::WORKER_STACK_BYTES)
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
            let mut row_reports = pg_parse::morpher::options::ReadingReports::default();
            let screened = prescreen.skips(i);
            let (result, stats) = if screened {
                (not_searched(), None)
            } else if let Some(collector) = &stats_collector {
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
                let outcome = if reports_requested {
                    let (outcome, reports) = morpher.parse_word_run(word, &opts, &Default::default());
                    row_reports = reports;
                    outcome
                } else if let Some(trace) = diagnostic_run.as_mut() {
                    let (outcome, row) = trace.parse(&morpher, &opts, i, word);
                    trace.write_row(row)?;
                    outcome
                } else {
                    morpher.parse_word_opts(word, &opts)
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
            prescreen.observe(i, word, &outcome);
            let elapsed_ms = result.elapsed.as_millis();
            let (status, signature, note) =
                batch_stream::classify(&outcome, screened, i, word, &mut counts);
            if let Some(note) = note {
                grammar_health::echo_note(&note);
            }
            // Diagnostic only: raw work total for this word, regardless of whether the cap fired.
            if std::env::var("HC_STEP_STATS").is_ok() {
                grammar_health::echo_note(&format!("WORK_STEPS\t{i}\t{word}\t{}", outcome.work_steps));
                let shadow = pg_rules::required_slots::take_shadow();
                grammar_health::echo_note(&format!("RSL_SHADOW\t{i}\t{word}\t{}\t{}\t{}",
                    shadow.fired, shadow.violated, shadow.completed_under_fired));
                grammar_health::echo_note(&format!("IDENTITY_REFUSALS\t{i}\t{word}\t{}",
                    pg_parse::root_trie::take_identity_refusals()));
                grammar_health::echo_note(&format!("CLASS_IDENTITY_NODES\t{i}\t{word}\t{}",
                    pg_rules::rewrite::mut_shape::take_class_identity_nodes()));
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
                grammar_health::echo_note(&format!("FSTPROF\t{i}\t{word}\trun_calls={run_calls}\trun_ms={:.3}\trun_max_ms={:.3}\t\
                     nondet_calls={nd_calls}\tnondet_ms={:.3}\tnondet_max_traversed={nd_max_traversed}\t\
                     nondet_total_traversed={nd_total_traversed}\tdet_calls={det_calls}\tdet_ms={:.3}\t\
                     distinct_calls={distinct_calls}\tdistinct_ms={:.3}\tdistinct_max_input_len={distinct_max_input_len}\t\
                     distinct_total_input_len={distinct_total_input_len}",
                    run_ns as f64 / 1e6,
                    run_max_ns as f64 / 1e6,
                    nd_ns as f64 / 1e6,
                    det_ns as f64 / 1e6,
                    distinct_ns as f64 / 1e6,));
                let (dedup_calls, dedup_ns, dedup_max_out_len, dedup_total_out_len) =
                    pg_rules::morph::analysis_affix::dedup_profile::snapshot();
                grammar_health::echo_note(&format!("DEDUPPROF\t{i}\t{word}\tcalls={dedup_calls}\tms={:.3}\tmax_out_len={dedup_max_out_len}\ttotal_out_len={dedup_total_out_len}",
                    dedup_ns as f64 / 1e6,));
            }
            // Peak live-search-frontier counters (`docs/research/live-frontier-memory-bound.md`).
            if std::env::var("HC_FRONTIER_STATS").is_ok() {
                let f = pg_rules::stratum::frontier_profile::snapshot();
                grammar_health::echo_note(&format!("FRONTIERPROF\t{i}\t{word}\t\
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
                    f.max_live_bytes,));
            }
            // Field-level byte attribution over the live frontier (docs/research/word-memory-trace.md).
            if std::env::var("HC_WORD_STATS").is_ok() {
                let s = pg_rules::word_stats::snapshot();
                let b = &s.live_peak_breakdown;
                grammar_health::echo_note(&format!("WORDSTATS\t{i}\t{word}\t\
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
                    s.non_head_len_max,));
            }
            // What `Word::alternatives` actually yields once expanded (docs/research/alt-yield.md).
            if std::env::var("HC_ALT_YIELD").is_ok() {
                let s = pg_parse::alt_yield::snapshot();
                let dropped = s.expanded_total.saturating_sub(s.distinct_identities);
                grammar_health::echo_note(&format!("ALTYIELD\t{i}\t{word}\t\
                     canonical_alt_total={}\tcanonical_alt_max={}\t\
                     expanded_total={}\tdistinct_identities={}\tdropped_as_duplicate={}",
                    s.canonical_alt_total,
                    s.canonical_alt_max,
                    s.expanded_total,
                    s.distinct_identities,
                    dropped,));
            }
            // Per-word dead-branch census, printed beside ALTYIELD.
            if pg_rules::branch_census::enabled() {
                let s = pg_rules::branch_census::snapshot();
                grammar_health::echo_note(&format!("BRANCHCENSUS\t{i}\t{word}\t{}", s.to_tsv()));
            }
            // Ground-truth allocator peak/live bytes for this word (docs/research/word-memory-trace.md).
            #[cfg(feature = "alloc-trace")]
            if std::env::var("HC_ALLOC_STATS").is_ok() {
                grammar_health::echo_note(&format!("ALLOC\t{i}\t{word}\tpeak_bytes={}\tlive_at_end={}",
                    alloc_trace::peak_bytes(),
                    alloc_trace::live_bytes(),));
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
                    analysis_facts.as_ref(),
                    screened,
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
        let start = start_idx.min(words.len());
        let remaining = &words[start..];
        let ordered = batch_stream::OrderedRows::new(&mut w, start, flush_each_word);
        // The parse paths below that take this hook write each row as its word finishes; `--stats` finish all words first and write in the loop after.
        let stream = |index: usize, r: &pg_parse::BatchWordOutcome| {
            let at = start + index;
            prescreen.observe(at, &words[at], &r.outcome);
            if let Some(note) =
                batch_stream::record(&ordered, at, &words[at], r, row_flags, prescreen.skips(at))
            {
                grammar_health::echo_note(&note);
            }
        };
        let mut streamed = false;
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
            let results = if let Some(trace) = &diagnostic_run {
                let (results, rows): (Vec<_>, Vec<_>) = parse_batch_in_order(
                    remaining,
                    threads,
                    |index, word| {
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
                    },
                    &|index, (r, _)| stream(index, r),
                )
                .into_iter()
                .unzip();
                streamed = true;
                diagnostic_rows = Some(rows.into_iter());
                results
            } else if reports_requested {
                let (results, spans): (Vec<_>, Vec<_>) = parse_batch_in_order(
                    remaining,
                    threads,
                    |index, word| {
                        if prescreen.skips(start + index) {
                            return (not_searched(), Default::default());
                        }
                        let started = Instant::now();
                        parse_counter.record();
                        let (outcome, spans) =
                            morpher.parse_word_run(word, &opts, &pg_parse::ParseRun::default());
                        (
                            pg_parse::BatchWordOutcome {
                                outcome,
                                elapsed: started.elapsed(),
                            },
                            spans,
                        )
                    },
                    &|index, (r, _)| stream(index, r),
                )
                .into_iter()
                .unzip();
                streamed = true;
                batch_reports_rows = Some(spans.into_iter());
                results
            } else if prescreen.skips_any() {
                // A built screen means the grammar has no lexical pattern, so a plain parse is the whole parse.
                streamed = true;
                parse_batch_in_order(
                    remaining,
                    threads,
                    |index, word| {
                        if prescreen.skips(start + index) {
                            return not_searched();
                        }
                        let started = Instant::now();
                        parse_counter.record();
                        let outcome = morpher.parse_word(word);
                        pg_parse::BatchWordOutcome {
                            outcome,
                            elapsed: started.elapsed(),
                        }
                    },
                    &stream,
                )
            } else if opts.partials != 0
                || (opts.guess_root && !morpher.lexical_patterns().is_empty())
            {
                streamed = true;
                parse_batch_with_opts(&morpher, remaining, threads, &opts, parse_counter, &stream)
            } else {
                streamed = true;
                pg_parse::hc_parse_batch_notify(&morpher, remaining, threads, false, &stream)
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
            if !streamed {
                stream(i - start, &r);
            }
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
                    analysis_facts.as_ref(),
                    prescreen.skips(i),
                )
                .map_err(|e| e.to_string())?;
            }
        }
        counts.add(&batch_stream::OrderedRows::finish(ordered)?);
    }
    let first_past_limit = start_idx.max(words.len());
    for (index, word) in (words.len()..).zip(&past_limit) {
        if index < start_idx {
            continue;
        }
        write_batch_row(
            &mut w,
            index,
            word,
            0,
            batch_stream::NOT_PARSED,
            "-",
            BatchRowTail::new(row_flags, &not_searched().outcome),
        )
        .map_err(|e| e.to_string())?;
        if let Some(analyses_w) = analyses_w.as_mut() {
            write_not_parsed_row(analyses_w, index, word, engine).map_err(|e| e.to_string())?;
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
    grammar_health::echo_note(&format!(
        "PARSEELAPSED\tengine={timing_engine}\telapsed_ms={parse_elapsed_ms:.3}"
    ));
    grammar_health::echo_note(&format!("batch complete: {} words parsed ({} skipped), {} hit a search cap, {} timed out [threads={}]",
        counts.parsed,
        counts.skipped,
        counts.capped,
        counts.timed_out,
        threads,));
    let screen_result = prescreen.finish();
    let max_words_note = max_words.map(|limit| {
        let total = words.len() + past_limit.len();
        let not_parsed = total.saturating_sub(first_past_limit);
        let screened = prescreen.skipped();
        let parsed = total - start_idx - not_parsed - screened;
        format!(
            "MAXWORDS\tlimit={limit}\twords={}\tparsed={parsed}\tscreened={screened}\tnotParsed={not_parsed}",
            total - start_idx
        )
    });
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
    if let Some(note) = max_words_note {
        grammar_health::echo_note(&note);
    }
    screen_result
}

/// The row of a word the screen answered: no analyses, no work and no time.
fn not_searched() -> pg_parse::BatchWordOutcome {
    pg_parse::BatchWordOutcome {
        outcome: pg_parse::ParseOutcome::not_searched(),
        elapsed: Duration::ZERO,
    }
}

/// The serial parse thread's alt-yield snapshot, handed back because its thread-local counters die with it.
#[cfg(test)]
pub(crate) static SERIAL_PARSE_ALT_YIELD: std::sync::Mutex<
    Option<pg_parse::alt_yield::AltYieldSnapshot>,
> = std::sync::Mutex::new(None);
