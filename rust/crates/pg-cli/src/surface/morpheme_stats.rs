//! `morpheme-stats`: counts of the morphemes and groups of text files, as `pangloss.morpheme-stats` (#1338).

use pg_service::morpheme_stats::{Weighting, DEFAULT_EM_ROUNDS, MAX_EM_ROUNDS};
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
    let weighting = parse_weighting(cli.value("--weighting"), cli.value("--em-rounds"))?;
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
    let started = std::time::Instant::now();
    let (stats, report) =
        pg_service::morpheme_stats::count_texts_weighted(&session, files, threads, weighting)
            .map_err(|e| crate::cli_error::typed("bad_request", e))?;
    if let Some(report) = report {
        crate::surface::notice(&format!(
            "morpheme-stats: em weighting ran {} round(s), {} ({:.2}s counting in all)",
            report.rounds,
            if report.converged {
                "settled"
            } else {
                "stopped at the round cap"
            },
            started.elapsed().as_secs_f64()
        ));
    }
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

fn parse_weighting(weighting: Option<&str>, rounds: Option<&str>) -> Result<Weighting, String> {
    match (weighting.unwrap_or("uniform"), rounds) {
        ("uniform", None) => Ok(Weighting::Uniform),
        ("uniform", Some(_)) => Err(crate::cli_error::usage("--em-rounds needs --weighting em")),
        ("em", rounds) => {
            let max_rounds = match rounds {
                None => DEFAULT_EM_ROUNDS,
                Some(text) => match text.parse::<u32>() {
                    Ok(n) if (1..=MAX_EM_ROUNDS).contains(&n) => n,
                    _ => {
                        return Err(crate::cli_error::usage(format!(
                            "--em-rounds must be a whole number from 1 to {MAX_EM_ROUNDS}"
                        )))
                    }
                },
            };
            Ok(Weighting::Em { max_rounds })
        }
        _ => Err(crate::cli_error::usage("--weighting must be uniform or em")),
    }
}
