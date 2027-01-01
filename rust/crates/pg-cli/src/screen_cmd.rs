//! `pangloss screen`: FST-only yes/no/undecided over a wordform list (docs/formats/screen.md). An adapter over
//! `pg_service::screen`, which owns the outcome rules; this file reads the files and writes the rows and the summary.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pg_service::screen::{ScreenRun, Word};
use pg_service::{GrammarSource, LoadReport, Session};
use serde_json::{json, Value};

use crate::cli_args::usage;
use crate::cli_error;
use crate::formats::SCREEN;
use crate::surface::{out, FlagSpec, GUESS_SUMMARY, REFUSE_LISTED_STEM_GUESSES_SUMMARY};

/// The flags `screen` declares, read by the shared parser and by `--describe`.
pub(crate) const SCREEN_FLAGS: &[FlagSpec] = &[
    out("write the pangloss.screen-row JSONL rows to this path (default stdout)"),
    FlagSpec {
        name: "--summary-out",
        takes_value: true,
        summary: "write the pangloss.screen summary JSON to this path (required)",
    },
    FlagSpec {
        name: "--morphemes",
        takes_value: true,
        summary: "none (default); sets is refused until it is implemented",
    },
    FlagSpec {
        name: "--threads",
        takes_value: true,
        summary: "screen the word list on this many threads, one screen each; the rows are the same in the same order (default: logical CPUs, at most 8)",
    },
    FlagSpec {
        name: "--deadline-ms",
        takes_value: true,
        summary: "total wall-clock budget in milliseconds for the build and the run, counted from the start of the command (default: none); SIGTERM and SIGINT stop it the same way with stopReason cancelled. A stop during the build writes no rows; a stop during the run keeps the rows already written and the summary says how many words are done; never a no for an unscreened word; exit 0",
    },
    FlagSpec {
        name: "--template-stage",
        takes_value: true,
        summary: "on or off (default off): on builds the template stage for suffix-only template strata, which turns some false yes into no and never a word HermitCrab analyses; it costs start-up and per word on grammars with long templates (break-even in docs/formats/screen.md); off leaves every byte as before. CLI only: serve, the C ABI and wasm build the plain screen",
    },
    FlagSpec {
        name: "--cache-dir",
        takes_value: true,
        summary: "directory in which to cache compiled cascade layers across runs (default: none; omitted runs perform zero disk cache reads or writes)",
    },
    FlagSpec {
        name: "--query",
        takes_value: true,
        summary: "a pangloss.screen-queries JSON file: each named query of objects (kind, id, mayBeAbsent) adds maybe, no or undecided, uses and affected to every row",
    },
    FlagSpec {
        name: "--resource-profile",
        takes_value: true,
        summary: "resource preset (low-memory, balanced, throughput; default balanced): sets the table byte budget of each --query batch (128, 256 or 1024 MiB); memory only, every row and the summary verdicts are the same",
    },
    FlagSpec {
        name: "--guess",
        takes_value: true,
        summary: GUESS_SUMMARY,
    },
    FlagSpec {
        name: "--refuse-listed-stem-guesses",
        takes_value: false,
        summary: REFUSE_LISTED_STEM_GUESSES_SUMMARY,
    },
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "on failure also print one pangloss.error document on stdout (it is always written to --summary-out once the paths are valid)",
    },
];

/// The default for `--threads` is the logical CPUs up to this: each thread's working state adds to the peak memory, as in `batch`.
const DEFAULT_THREAD_CAP: usize = 8;

/// Grammar warnings the summary lists before it only counts them.
const MAX_LISTED_WARNINGS: usize = 20;

#[derive(Debug)]
struct Input {
    entries: Vec<Word>,
    blank_lines: usize,
}

/// Parses `wordform<TAB>count`; a line with no count counts once. Every fault names its line, and nothing is written before the whole file is read.
fn parse_input(text: &str, path: &str) -> Result<Input, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut entries = Vec::new();
    let mut blank_lines: usize = 0;
    for (index, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            blank_lines += 1;
            continue;
        }
        let bad = |why: String| cli_error::bad_request(format!("{path} line {}: {why}", index + 1));
        let mut fields = line.split('\t');
        let wordform = fields.next().unwrap_or("");
        let count = match (fields.next(), fields.next()) {
            (None, _) => 1,
            (Some(count), None) => count.trim().parse::<u64>().map_err(|_| {
                bad(format!(
                    "the count `{}` is not a non-negative integer",
                    count.trim()
                ))
            })?,
            (Some(_), Some(_)) => {
                return Err(bad(
                    "expected `wordform<TAB>count`, found more than two fields".to_string(),
                ))
            }
        };
        if wordform.trim().is_empty() {
            return Err(bad("the wordform is empty".to_string()));
        }
        entries.push(Word {
            index,
            wordform: wordform.to_string(),
            count,
        });
    }
    // `split` yields one final empty piece after the closing newline; it is not a blank line of the file.
    if text.ends_with('\n') {
        blank_lines = blank_lines.saturating_sub(1);
    }
    if entries.is_empty() {
        return Err(cli_error::bad_request(format!(
            "{path} holds no wordforms; expected one `wordform<TAB>count` per line"
        )));
    }
    Ok(Input {
        entries,
        blank_lines,
    })
}

fn create(path: &str, what: &str) -> Result<File, String> {
    File::create(path)
        .map_err(|e| cli_error::typed("output_unwritable", format!("{what} {path}: {e}")))
}

fn same(left: &str, right: &str) -> bool {
    crate::same_path(
        &crate::path_key(Path::new(left)),
        &crate::path_key(Path::new(right)),
    )
}

fn check_paths(
    grammar: &str,
    wordlist: &str,
    query: Option<&str>,
    out: Option<&str>,
    summary: &str,
    cache_dir: Option<&str>,
) -> Result<(), String> {
    for (label, path) in [
        ("grammar", Some(grammar)),
        ("word list", Some(wordlist)),
        ("--out", out),
    ] {
        if let Some(path) = path {
            if same(path, summary) {
                return Err(usage(format!(
                    "--summary-out cannot overwrite the {label} path: {summary}"
                )));
            }
            if label != "--out" {
                if let Some(out) = out {
                    if same(path, out) {
                        return Err(usage(format!(
                            "--out cannot overwrite the {label} path: {out}"
                        )));
                    }
                }
            }
        }
    }
    if let Some(cache_dir) = cache_dir {
        for (label, path) in [
            ("grammar", Some(grammar)),
            ("word list", Some(wordlist)),
            ("--query", query),
            ("--out", out),
            ("--summary-out", Some(summary)),
        ] {
            if let Some(path) = path {
                if same(path, cache_dir) {
                    return Err(usage(format!(
                        "--cache-dir cannot overwrite the {label} path: {cache_dir}"
                    )));
                }
            }
        }
    }
    Ok(())
}

/// Hashes `grammar_bytes` plus `.fwdata` sibling `WritingSystemStore/*.ldml` side inputs when applicable.
fn cache_grammar_digest(grammar_path: &str, grammar_bytes: &[u8]) -> Option<String> {
    use sha2::{Digest, Sha256};

    let path = Path::new(grammar_path);
    if pg_load::SourceKind::sniff(path) != pg_load::SourceKind::FwData {
        return Some(crate::stats_manifest::sha256_hex(grammar_bytes));
    }
    let side = pg_fwdata::import_side_inputs(path).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(Sha256::digest(grammar_bytes));
    for (name, content) in side {
        hasher.update(b"\nside:");
        hasher.update(name.len().to_string());
        hasher.update(b":");
        hasher.update(name);
        hasher.update(Sha256::digest(&content));
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some(hex)
}

/// [`cache_grammar_digest`] of the grammar file as it is now; `None` when it cannot be read.
pub(crate) fn grammar_file_digest(grammar_path: &str) -> Option<String> {
    cache_grammar_digest(grammar_path, &fs::read(grammar_path).ok()?)
}

/// Turns the session's screen cache on, and says so when it stays off because this engine cannot be told from another.
pub(crate) fn use_screen_cache(session: &pg_service::Session, dir: &Path, grammar_sha256: String) {
    if pg_service::engine_identity().is_none() {
        crate::grammar_health::echo_note(
            "warning: --cache-dir: not used: this program's own hash could not be read",
        );
    }
    session.use_cascade_cache(pg_service::screen::CascadeCacheConfig::new(
        dir.to_path_buf(),
        grammar_sha256,
    ));
}

/// The one line a damaged `--cache-dir` entry earns, for every command that reads the cache.
pub(crate) fn warn_damaged_cache(screen: &pg_service::screen::ScreenSession) {
    if screen.rebuilt_damaged_cache() {
        crate::grammar_health::echo_note(
            "warning: --cache-dir: a damaged or outdated cache entry was rebuilt",
        );
    }
}

pub(crate) fn run_screen(args: &[String]) -> Result<(), String> {
    pg_worker_containment::stop_signal::install();
    let mut error_path = None;
    let result = screen_inner(
        args,
        &mut error_path,
        pg_worker_containment::stop_signal::requested,
    );
    if let (Err(text), Some(path)) = (&result, &error_path) {
        let document = cli_error::CliError::from_text(text).document("screen");
        let _ = fs::write(path, format!("{document}\n"));
    }
    result
}

/// `error_path` is set once the output paths are known safe to write; a failure after that point leaves a `pangloss.error` document there instead of a summary.
fn screen_inner(
    args: &[String],
    error_path: &mut Option<String>,
    stop_requested: fn() -> bool,
) -> Result<(), String> {
    let cli = crate::cli_args::parse("screen", args)?;
    let grammar_path = cli.positionals()[0].as_str();
    let wordlist_path = cli.positionals()[1].as_str();
    let out_path = cli.value("--out");
    let cache_dir = cli.value("--cache-dir").map(PathBuf::from);
    let morphemes = cli.value("--morphemes").unwrap_or("none");
    let Some(summary_path) = cli.value("--summary-out") else {
        return Err(usage(
            "--summary-out <path> is required: the summary is a separate document from the rows",
        ));
    };
    check_paths(
        grammar_path,
        wordlist_path,
        cli.value("--query"),
        out_path,
        summary_path,
        cli.value("--cache-dir"),
    )?;
    *error_path = Some(summary_path.to_string());
    if morphemes == "sets" {
        return Err(cli_error::typed(
            "not_implemented",
            "--morphemes sets is not implemented yet: this slice answers yes, no or undecided per wordform with no morpheme sets; pass --morphemes none (the default)",
        ));
    }

    // the shared parser has already refused any value but `on` or `off`
    let template_stage = cli.value("--template-stage") == Some("on");
    let guess_arg = cli.boolean("--guess");
    let refuse_listed_stem_guesses = cli.boolean("--refuse-listed-stem-guesses") == Some(true);
    if refuse_listed_stem_guesses && guess_arg == Some(false) {
        return Err(usage(
            "--refuse-listed-stem-guesses requires guessing to be enabled (remove --guess=false)",
        ));
    }

    let resource_profile = match cli.value("--resource-profile") {
        Some(text) => text.parse::<pg_service::ResourceProfile>().map_err(usage)?,
        None => pg_service::ResourceProfile::default(),
    };

    let threads = match cli.value("--threads") {
        Some(text) => match text.parse::<usize>() {
            Ok(0) | Err(_) => return Err(usage("--threads must be a whole number >= 1")),
            Ok(n) => n,
        },
        None => std::thread::available_parallelism().map_or(1, |n| n.get().min(DEFAULT_THREAD_CAP)),
    };

    let started = Instant::now();
    let deadline = match cli.value("--deadline-ms") {
        Some(text) => match text.parse::<u64>() {
            Ok(0) | Err(_) => return Err(usage("--deadline-ms must be a whole number >= 1")),
            Ok(ms) => Some(started + Duration::from_millis(ms)),
        },
        None => None,
    };
    let interrupt = pg_cascade::Interrupt::from_poll(move || {
        if stop_requested() {
            Some(pg_cascade::InterruptReason::Cancelled)
        } else if deadline.is_some_and(|at| Instant::now() >= at) {
            Some(pg_cascade::InterruptReason::Deadline)
        } else {
            None
        }
    });

    let specs = match cli.value("--query") {
        Some(path) => {
            let text = fs::read_to_string(path)
                .map_err(|e| cli_error::bad_request(format!("read {path}: {e}")))?;
            pg_service::screen::parse_queries_text(&text, path).map_err(cli_error::bad_request)?
        }
        None => Vec::new(),
    };

    let bytes = fs::read(wordlist_path)
        .map_err(|e| cli_error::bad_request(format!("read {wordlist_path}: {e}")))?;
    let text = String::from_utf8(bytes)
        .map_err(|e| cli_error::bad_request(format!("{wordlist_path} is not UTF-8: {e}")))?;
    let input = parse_input(&text, wordlist_path)?;
    drop(text);

    if let Some(dir) = &cache_dir {
        fs::create_dir_all(dir).map_err(|e| {
            cli_error::typed(
                "output_unwritable",
                format!("create --cache-dir {}: {e}", dir.display()),
            )
        })?;
    }

    let load_started = Instant::now();
    let grammar_bytes = fs::read(grammar_path)
        .map_err(|e| cli_error::grammar_load_failed(format!("read {grammar_path}: {e}")))?;
    let fingerprint = crate::stats_manifest::sha256_hex(&grammar_bytes);
    let before_cache_digest = cache_dir
        .as_ref()
        .and_then(|_| cache_grammar_digest(grammar_path, &grammar_bytes));
    drop(grammar_bytes);
    let loaded = crate::load_grammar_capturing_with(
        grammar_path,
        false,
        crate::StatsIdentityRequest::None,
        None,
        None,
        false,
        false,
    )
    .map_err(|error| error.into_command_error())?;
    let warnings: Vec<String> = loaded.warnings.iter().map(|w| w.to_string()).collect();
    if refuse_listed_stem_guesses && !guess_arg.unwrap_or(loaded.grammar.guess_roots) {
        return Err(usage(
            "--refuse-listed-stem-guesses requires guessing to be enabled (pass --guess)",
        ));
    }
    // Refusing listed-stem guesses strictly shrinks the accepted language, so the plain screen stays sound without FST changes.
    let session = Session::open(
        Arc::clone(&loaded.grammar),
        GrammarSource {
            semantic_hash: fingerprint.clone(),
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli()
            .with_guess(guess_arg)
            .with_refuse_listed_stem_guesses(refuse_listed_stem_guesses),
        LoadReport::default(),
    );
    if template_stage {
        session.use_template_stage(pg_service::screen::StageChoice::On);
    }
    let mut cache_config = None;
    if let (Some(dir), Some(before)) = (cache_dir, before_cache_digest) {
        let current = fs::read(grammar_path)
            .map_err(|e| cli_error::grammar_load_failed(format!("read {grammar_path}: {e}")))?;
        if cache_grammar_digest(grammar_path, &current).as_ref() == Some(&before) {
            use_screen_cache(&session, dir.as_ref(), before.clone());
            cache_config = Some(pg_service::screen::CascadeCacheConfig::new(dir, before));
        }
    }
    let load_seconds = load_started.elapsed().as_secs_f64();

    let build_started = Instant::now();
    // a stop asked for during the load, the word-list read or the query file is acted on here, before any build work
    let built = match interrupt.why() {
        Some(reason) => Err(pg_service::screen::ScreenWaitError::Interrupted(reason)),
        None => session.screen(&interrupt),
    };
    let build_seconds = build_started.elapsed().as_secs_f64();
    if let Ok(screen) = &built {
        warn_damaged_cache(screen);
    }
    let sink: Box<dyn Write> = match out_path {
        Some(path) => Box::new(create(path, "write")?),
        None => Box::new(io::stdout().lock()),
    };
    let mut rows = BufWriter::with_capacity(1 << 16, sink);
    let run_started = Instant::now();
    let mut build_stop = None;
    let (screen_session, run) = match built {
        Ok(screen) => {
            screen.use_resource_profile(resource_profile);
            let run: ScreenRun = screen.run_until(
                &input.entries,
                &specs,
                threads,
                None,
                &interrupt,
                |_| interrupt.why().is_some(),
                |row| {
                    serde_json::to_writer(&mut rows, &row).map_err(|e| e.to_string())?;
                    rows.write_all(b"\n").map_err(|e| {
                        cli_error::typed("output_unwritable", format!("write rows: {e}"))
                    })
                },
            )?;
            (Some(screen), Some(run))
        }
        Err(pg_service::screen::ScreenWaitError::BuildFailed(why)) => {
            return Err(cli_error::typed("internal", why));
        }
        Err(pg_service::screen::ScreenWaitError::Interrupted(reason)) => {
            build_stop = Some(pg_service::StopReason::from(reason));
            let stopped = ScreenRun::stopped_in_build(&specs, &input.entries, reason);
            (None, Some(stopped))
        }
    };
    rows.flush()
        .map_err(|e| cli_error::typed("output_unwritable", format!("write rows: {e}")))?;
    drop(rows);
    let run_seconds = run_started.elapsed().as_secs_f64();
    // a stop never reads as `no`: the build says `stopped`, or the words after the last row were not screened
    let stop_reason = build_stop.or_else(|| {
        let ran_out = run.as_ref().is_some_and(|run| run.stopped);
        ran_out
            .then(|| interrupt.why().map(pg_service::StopReason::from))
            .flatten()
    });
    let run = run.expect("a run, or the stopped build's");
    let (build_bytes, build_steps) = screen_session.map_or_else(
        || pg_cascade::BuildMeter::default_limits().limits(),
        |screen| screen.build_limits(),
    );
    let caps = screen_session.map_or_else(pg_cascade::screen::ScreenCaps::default, |s| s.caps());
    let build_json = match (screen_session, stop_reason) {
        (Some(screen), _) => screen.build_json(),
        (None, reason) => json!({
            "status": "stopped",
            "reason": reason.map_or("cancelled", |r| r.code()),
        }),
    };

    let tally = &run.tally;
    if let (Some(cache), Some(screen), None) = (cache_config.as_ref(), screen_session, stop_reason)
    {
        // Only plain, complete, non-query, non-guessed runs record counts for skip-zero-reject caching.
        if !run.stopped
            && specs.is_empty()
            && guess_arg != Some(true)
            && screen.refusal().is_none()
            && !screen.uses_guess_overlay()
            && screen.template_stage() != &pg_service::screen::StageStatus::Built
        {
            let invalid = tally
                .no_reasons
                .get("shape.invalid")
                .map_or(0, |(rows, _)| *rows);
            let words_rejected = tally.rows[1].saturating_sub(invalid);
            let words_screened = tally.rows[0].saturating_add(words_rejected);
            pg_service::screen::record_plain_screen_stats(
                cache,
                screen.build_limits(),
                words_screened,
                words_rejected,
            );
        }
    }
    let by_code = |map: &std::collections::BTreeMap<String, (u64, u64)>, tokens: bool| {
        map.iter()
            .map(|(code, (rows, count))| (code.clone(), json!(if tokens { *count } else { *rows })))
            .collect::<serde_json::Map<String, Value>>()
    };
    let counts = |slots: &[u64; 3]| json!({"yes": slots[0], "no": slots[1], "undecided": slots[2]});
    let token_total = tally.tokens.iter().fold(0u64, |a, t| a.saturating_add(*t));
    let mut body = json!({
        "pangloss": env!("CARGO_PKG_VERSION"),
        "fstBuildId": crate::build_info::embedded_build_info(),
        "grammar": {"fingerprint": format!("sha256:{fingerprint}")},
        "morphemes": morphemes,
        "budgets": {
            "build": {"bytes": build_bytes, "steps": build_steps},
            "screen": {
                "maxStates": caps.max_states,
                "maxBytes": caps.max_bytes,
                "maxSteps": caps.max_steps,
            },
        },
        "build": build_json,
        "grammarWarnings": {
            "count": warnings.len(),
            "listed": warnings.iter().take(MAX_LISTED_WARNINGS).collect::<Vec<_>>(),
            "truncated": warnings.len() > MAX_LISTED_WARNINGS,
        },
        "loadSeconds": load_seconds,
        "buildSeconds": build_seconds,
        "runSeconds": run_seconds,
        "wordforms": {
            "rows": input.entries.len(),
            "distinct": run.distinct,
            "blankLinesSkipped": input.blank_lines,
            "done": run.tally.rows.iter().sum::<u64>(),
        },
        "counts": counts(&tally.rows),
        "tokenCounts": {
            "yes": tally.tokens[0],
            "no": tally.tokens[1],
            "undecided": tally.tokens[2],
            "total": token_total,
        },
        "noByReason": by_code(&tally.no_reasons, false),
        "noTokensByReason": by_code(&tally.no_reasons, true),
        "undecidedByReason": by_code(&tally.reasons, false),
        "undecidedTokensByReason": by_code(&tally.reasons, true),
        "screen": run.stats.map(|s| json!({
            "tableBytes": s.table_bytes,
            "preimages": s.preimages,
            "cycleSkips": s.cycle_skips,
            "peakStates": s.peak_states,
            "steps": s.steps,
        })),
    });
    if let (Some(reason), Some(object)) = (stop_reason, body.as_object_mut()) {
        object.insert("stopReason".to_string(), json!(reason.code()));
    }
    if let (Some(queries), Some(object)) = (run.queries, body.as_object_mut()) {
        object.insert("queries".to_string(), queries);
        object.insert("queriesRefused".to_string(), json!(run.queries_refused));
        object.insert("wholeCorpus".to_string(), json!(run.whole_corpus));
    }
    let summary = crate::formats::stamp(body, SCREEN, &[]);
    let mut file = create(summary_path, "write summary")?;
    serde_json::to_writer_pretty(&mut file, &summary).map_err(|e| e.to_string())?;
    file.write_all(b"\n")
        .map_err(|e| cli_error::typed("output_unwritable", format!("write summary: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_lines_parse_counts_blank_lines_and_a_bom() {
        let text = "\u{feff}kat\t3\n\nmbwa\nkati\t0\r\n";
        let input = parse_input(text, "w.tsv").unwrap();
        let got: Vec<(usize, &str, u64)> = input
            .entries
            .iter()
            .map(|e| (e.index, e.wordform.as_str(), e.count))
            .collect();
        assert_eq!(got, vec![(0, "kat", 3), (2, "mbwa", 1), (3, "kati", 0)]);
        assert_eq!(input.blank_lines, 1);
    }

    #[test]
    fn a_bad_count_names_its_line() {
        let error = parse_input("kat\t3\nmbwa\tmany\n", "w.tsv").unwrap_err();
        assert!(error.contains("w.tsv line 2"), "{error}");
        assert!(parse_input("a\t1\t2\n", "w.tsv").is_err());
        assert!(parse_input("\n\n", "w.tsv").is_err());
    }

    const GRAMMAR: &str =
        include_str!("../../pg-service/tests/data/screen-guess-roots-grammar.xml");

    /// Runs the command with the stop signal already set, so the stop lands at the same phase every time.
    fn stopped_before_the_build(extra: &[&str]) -> (Value, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
        fs::write(path("g.xml"), GRAMMAR).unwrap();
        fs::write(path("w.tsv"), "kat\t2\ntak\n").unwrap();
        fs::write(
            path("q.json"),
            r#"{"schema":"pangloss.screen-queries","schemaVersion":1,"queries":[{"name":"q","objects":[{"kind":"root","id":"le1"}]}]}"#,
        )
        .unwrap();
        let mut args: Vec<String> = vec![
            "screen".into(),
            path("g.xml"),
            path("w.tsv"),
            "--out".into(),
            path("rows.jsonl"),
            "--summary-out".into(),
            path("summary.json"),
        ];
        args.extend(extra.iter().map(|a| a.replace("{q}", &path("q.json"))));
        let mut error_path = None;
        screen_inner(&args[1..], &mut error_path, || true).unwrap();
        let rows = fs::read_to_string(path("rows.jsonl")).unwrap();
        let summary =
            serde_json::from_str(&fs::read_to_string(path("summary.json")).unwrap()).unwrap();
        (summary, rows)
    }

    #[test]
    fn a_stop_already_asked_for_ends_the_command_at_the_build_with_both_files_and_no_rows() {
        let (summary, rows) = stopped_before_the_build(&[]);
        assert_eq!(rows, "");
        assert_eq!(summary["build"]["status"], "stopped");
        assert_eq!(summary["build"]["reason"], "cancelled");
        assert_eq!(summary["stopReason"], "cancelled");
        assert_eq!(summary["wordforms"]["rows"], 2);
        assert_eq!(summary["wordforms"]["done"], 0);
        assert_eq!(summary["counts"]["no"], 0);
    }

    #[test]
    fn a_stop_already_asked_for_refuses_the_queries_as_stopped() {
        let (summary, rows) = stopped_before_the_build(&["--query", "{q}"]);
        assert_eq!(rows, "");
        assert_eq!(summary["stopReason"], "cancelled");
        let q = &summary["queries"]["q"];
        assert_eq!(q["status"], "refused");
        assert_eq!(q["code"], "stopped.cancelled");
        assert_eq!(q["counts"]["no"], 0);
        assert_eq!(summary["wholeCorpus"], true);
    }

    #[test]
    fn a_stop_already_asked_for_wins_over_a_deadline() {
        let (summary, rows) = stopped_before_the_build(&["--deadline-ms", "600000"]);
        assert_eq!(rows, "");
        assert_eq!(summary["build"]["status"], "stopped");
        assert_eq!(summary["stopReason"], "cancelled");
    }

    /// `--describe` panics on a flag without a detail row.
    #[test]
    fn describe_succeeds_and_every_flag_of_every_command_has_a_detail_row() {
        let missing: Vec<String> = crate::surface::COMMANDS
            .iter()
            .flat_map(|c| c.flags.iter().map(move |f| (c.name, f.name)))
            .filter(|(c, f)| crate::surface_detail::flag_detail(c, f).is_none())
            .map(|(c, f)| format!("{c} {f}"))
            .collect();
        assert!(missing.is_empty(), "no surface_detail row for: {missing:?}");
        assert!(crate::surface::COMMANDS.iter().any(|c| c.name == "screen"));
        for c in crate::surface::COMMANDS {
            assert!(
                crate::surface_detail::command_level(c.name).is_some(),
                "no level for {}",
                c.name
            );
        }
    }
}
