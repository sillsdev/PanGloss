//! `morpheme-stats`: counts of the morphemes and groups of text files, as `pangloss.morpheme-stats` (#1338).

use pg_service::{GrammarSource, LoadReport, Session};
use std::time::Duration;

/// The most threads used when `--threads` names none: each parse thread holds a large stack and its own working state.
const DEFAULT_THREAD_CAP: usize = 8;

pub(crate) fn run_morpheme_stats(args: &[String]) -> Result<(), String> {
    let cli = crate::cli_args::parse("morpheme-stats", args)?;
    let mut work_cap = crate::DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    let mut timeout = None;
    for flag in cli.flags() {
        let v = flag.value.as_deref().unwrap_or_default();
        match flag.name {
            "--work-cap" => work_cap = crate::parse_work_cap(v)?,
            "--word-mem-cap-mib" => word_mem_cap = crate::parse_word_mem_cap(v)?,
            "--word-timeout-ms" => {
                timeout = Some(Duration::from_millis(v.parse().map_err(|_| {
                    crate::cli_error::usage("--word-timeout-ms must be an integer")
                })?));
            }
            _ => {}
        }
    }
    let threads = match cli.value("--threads") {
        Some(text) => match text.parse::<usize>() {
            Ok(0) | Err(_) => {
                return Err(crate::cli_error::usage(
                    "--threads must be a whole number >= 1",
                ))
            }
            Ok(n) => n,
        },
        None => std::thread::available_parallelism().map_or(1, |n| n.get().min(DEFAULT_THREAD_CAP)),
    };
    let positionals = cli.positionals();
    let (grammar_path, text_paths) = match positionals.split_first() {
        Some((grammar, texts)) if !texts.is_empty() => (grammar, texts),
        _ => {
            return Err(crate::cli_error::usage(
                "give a grammar and at least one text file",
            ))
        }
    };
    let bytes = std::fs::read(grammar_path).map_err(|e| format!("read {grammar_path}: {e}"))?;
    let (grammar, warnings) = crate::load_grammar(grammar_path)?;
    crate::grammar_health::echo_load_warnings(&warnings);
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: crate::stats_manifest::sha256_hex(&bytes),
            writing_system_digest: None,
        },
        crate::engine_config(work_cap, word_mem_cap, timeout),
        LoadReport::default(),
    );
    drop(bytes);
    let files: Vec<std::io::BufReader<std::fs::File>> = text_paths
        .iter()
        .map(|p| {
            std::fs::File::open(p)
                .map(std::io::BufReader::new)
                .map_err(|e| format!("read {p}: {e}"))
        })
        .collect::<Result<_, _>>()?;
    let stats = pg_service::morpheme_stats::count_texts(&session, files, threads)
        .map_err(|e| crate::cli_error::typed("bad_request", e))?;
    let mut json = serde_json::to_string(&stats).map_err(|e| e.to_string())?;
    json.push('\n');
    match cli.value("--out") {
        Some(path) => std::fs::write(path, json).map_err(|e| {
            crate::cli_error::typed("output_unwritable", format!("write {path}: {e}"))
        }),
        None => {
            use std::io::Write;
            std::io::stdout()
                .lock()
                .write_all(json.as_bytes())
                .map_err(|e| e.to_string())
        }
    }
}
