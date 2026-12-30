//! `pangloss translate-diff <before> <after> <words.txt>`: deterministic report of translation reading changes.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use pg_parse::EngineConfig;
use pg_service::session::{GrammarSource, LoadReport, Session};
use pg_service::translation::TranslationMode;
use pg_service::translation_diff::{diff_sessions, format_text_report, DiffOptions};

use crate::surface::{out, FlagSpec};
use crate::{
    cli_args, cli_error, grammar_health, load_grammar_with_wfi_glosses, parse_word_mem_cap,
    parse_work_cap, DEFAULT_WORK_CAP,
};

pub(crate) const FLAGS: &[FlagSpec] = &[
    out("write the report here instead of stdout"),
    FlagSpec {
        name: "--json",
        takes_value: false,
        summary: "emit the full report as `pangloss.translate-diff` JSON",
    },
    FlagSpec {
        name: "--translate",
        takes_value: true,
        summary: "translation mode: omit or bare for basic readings, explain for per-piece provenance, or ir for native IR",
    },
    FlagSpec {
        name: "--name",
        takes_value: false,
        summary: "treat unparsed words as proper names",
    },
    FlagSpec {
        name: "--include-wfi-glosses",
        takes_value: false,
        summary: "include opted-in human-approved FieldWorks WfiGloss entries when loading a project",
    },
    FlagSpec {
        name: "--work-cap",
        takes_value: true,
        summary: "per-word parser work-step cap (default 5000000000; or `unbounded`)",
    },
    FlagSpec {
        name: "--word-mem-cap-mib",
        takes_value: true,
        summary: "counted MiB of retained per-word parser state (default 100; 0 unbounded)",
    },
    FlagSpec {
        name: "--word-timeout-ms",
        takes_value: true,
        summary: "per-word wall-clock timeout in milliseconds",
    },
];

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let parsed = cli_args::parse("translate-diff", args)?;
    let mut out_path: Option<String> = None;
    let mut json = false;
    let mut mode = TranslationMode::Basic;
    let mut name = false;
    let mut include_wfi_glosses = false;
    let mut work_cap = DEFAULT_WORK_CAP;
    let mut word_mem_cap = Some(pg_parse::morpher::DEFAULT_WORD_MEM_CAP_BYTES);
    let mut word_timeout = None;

    for flag in parsed.flags() {
        match flag.name {
            "--out" => out_path = Some(flag.arg().to_string()),
            "--json" => json = true,
            "--translate" => {
                mode = match flag.value.as_deref() {
                    None => TranslationMode::Basic,
                    Some("explain") => TranslationMode::Explain,
                    Some("ir") => TranslationMode::Ir,
                    Some(other) => {
                        return Err(cli_error::usage(format!(
                            "--translate expects explain or ir, got `{other}`"
                        )))
                    }
                };
            }
            "--name" => name = true,
            "--include-wfi-glosses" => include_wfi_glosses = true,
            "--work-cap" => work_cap = parse_work_cap(flag.arg())?,
            "--word-mem-cap-mib" => word_mem_cap = parse_word_mem_cap(flag.arg())?,
            "--word-timeout-ms" => {
                word_timeout =
                    Some(Duration::from_millis(flag.arg().parse::<u64>().map_err(
                        |_| cli_error::usage("--word-timeout-ms must be an integer"),
                    )?));
            }
            _ => {}
        }
    }

    let [before_path, after_path, words_path] = parsed.positionals() else {
        unreachable!("the parser enforces translate-diff's three positionals");
    };
    let words_text = fs::read_to_string(words_path)
        .map_err(|e| cli_error::bad_request(format!("cannot read {words_path}: {e}")))?;
    let words: Vec<String> = words_text
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();

    let config = crate::engine_config(work_cap, word_mem_cap, word_timeout);
    let before = open_grammar(before_path, config, include_wfi_glosses)?;
    let after = open_grammar(after_path, config, include_wfi_glosses)?;
    let options = DiffOptions {
        gloss_language: None,
        mode,
        name,
        include_wfi_glosses,
    };
    let report = diff_sessions(&before, &after, &words, options);
    let rendered = if json {
        let mut text = serde_json::to_string_pretty(&report).map_err(|e| {
            cli_error::typed(
                cli_error::INTERNAL,
                format!("serialize translate-diff report: {e}"),
            )
        })?;
        text.push('\n');
        text
    } else {
        format_text_report(&report)
    };

    if let Some(dest) = out_path {
        fs::write(&dest, rendered.as_bytes()).map_err(|e| {
            cli_error::typed("output_unwritable", format!("cannot write {dest}: {e}"))
        })?;
    } else {
        print!("{rendered}");
    }
    Ok(())
}

fn open_grammar(
    path: &str,
    config: EngineConfig,
    include_wfi_glosses: bool,
) -> Result<Session, String> {
    if crate::serve::is_pgpack_path(path) {
        let limits = pg_pack::PackLimits::untrusted_native();
        let bytes = crate::serve::read_bounded_pack_file(path, limits.version.max_total_bytes)
            .map_err(cli_error::grammar_load_failed)?;
        let read = pg_pack::read_pack_with_limits(&bytes, limits)
            .map_err(|e| cli_error::grammar_load_failed(format!("invalid pack {path}: {e}")))?;
        let bundle = pg_service::decode_pack_bundle(&read, &limits).map_err(|e| {
            cli_error::grammar_load_failed(format!("invalid pack payload {path}: {e}"))
        })?;
        return Ok(Session::open(
            Arc::clone(&bundle.grammar),
            bundle.source,
            config,
            LoadReport::default(),
        ));
    }
    let (grammar, warnings) = load_grammar_with_wfi_glosses(path, include_wfi_glosses)?;
    grammar_health::echo_load_warnings(&warnings);
    let semantic_hash = format!("{:064x}", 0u64);
    Ok(Session::open(
        grammar,
        GrammarSource {
            semantic_hash,
            writing_system_digest: None,
        },
        config,
        LoadReport::default(),
    ))
}
