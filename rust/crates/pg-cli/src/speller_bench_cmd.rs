//! CLI wrapper for `pangloss speller-bench`, delegating execution to `pg_cli::speller_bench`.

use pg_cli::speller_bench::{
    run_speller_bench, CorpusMeta, SpellerBenchConfig, DEFAULT_MAX_CANDIDATES, DEFAULT_MAX_EDITS,
    DEFAULT_SAMPLE_SIZE, DEFAULT_SEED, DEFAULT_SUGGEST_BUDGET_MS, DEFAULT_TOP_K,
};
use pg_service::ops::suggest::{MAX_CANDIDATES, MAX_EDITS, MAX_SUGGESTIONS, MAX_TIMEOUT_MS};

use crate::surface::FlagSpec;

/// CLI flags accepted by `pangloss speller-bench`.
pub(crate) const FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "--grammar",
        takes_value: true,
        summary: "grammar file (.xml, .json, .fwdata, .fwbackup, or .pgpack) to benchmark",
    },
    FlagSpec {
        name: "--corpus",
        takes_value: true,
        summary: "corpus file (word per line, word<TAB>count TSV, or JSON word->count object)",
    },
    FlagSpec {
        name: "--never-forms",
        takes_value: true,
        summary: "optional never-forms file (one word per line or TSV) for false-accept rate",
    },
    FlagSpec {
        name: "--dictionary",
        takes_value: true,
        summary: "optional Hunspell dictionary (<prefix>, .aff, or .dic) for Spellbook incumbent comparison",
    },
    FlagSpec {
        name: "--lang",
        takes_value: true,
        summary: "BCP 47 language tag (default: und); selects CLDR keyboard layout when available",
    },
    FlagSpec {
        name: "--seed",
        takes_value: true,
        summary: "deterministic PRNG seed for suggest perturbations (default: 42)",
    },
    FlagSpec {
        name: "--max-candidates",
        takes_value: true,
        summary: "candidate cap per suggest request (default: 20000)",
    },
    FlagSpec {
        name: "--sample-size",
        takes_value: true,
        summary: "maximum targets evaluated per suggest tier (default: 200)",
    },
    FlagSpec {
        name: "--suggest-budget-ms",
        takes_value: true,
        summary: "wall-clock timeoutMs per suggest request, 0..=10000; 0 disables deadline (default: 0)",
    },
    FlagSpec {
        name: "--max-edits",
        takes_value: true,
        summary: "maximum edit distance for suggest, 0..=2 (default: 2)",
    },
    FlagSpec {
        name: "--top-k",
        takes_value: true,
        summary: "maximum suggestions inspected per target, 1..=50 (default: 5)",
    },
    FlagSpec {
        name: "--corpus-id",
        takes_value: true,
        summary: "public-safe corpus identifier (default: basename stem of --corpus)",
    },
    FlagSpec {
        name: "--corpus-name",
        takes_value: true,
        summary: "public-safe corpus display name (default: basename of --corpus)",
    },
    FlagSpec {
        name: "--corpus-licence",
        takes_value: true,
        summary: "public-safe corpus licence label (default: unknown)",
    },
    FlagSpec {
        name: "--corpus-url",
        takes_value: true,
        summary: "optional public URL for the corpus",
    },
    FlagSpec {
        name: "--corpus-relation",
        takes_value: true,
        summary: "corpus relation to grammar: independent, built, or consulted (default: consulted)",
    },
    FlagSpec {
        name: "--output",
        takes_value: true,
        summary: "write the pangloss.spellerBench/1 JSON report to this path (default: stdout)",
    },
    crate::cli_error::FAILURE_JSON_FLAG,
];

fn default_corpus_meta(corpus_path: &str) -> (String, String) {
    let path = std::path::Path::new(corpus_path);
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "corpus".to_string());
    let id = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.clone());
    (id, name)
}

fn parse_bounded_u64(
    flag: &str,
    value: Option<&str>,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    let Some(raw) = value else {
        return Ok(default);
    };
    let parsed = raw
        .parse::<u64>()
        .map_err(|_| crate::cli_error::usage(format!("{flag} expects an integer, got `{raw}`")))?;
    if parsed < min || parsed > max {
        return Err(crate::cli_error::usage(format!(
            "{flag} must be between {min} and {max}, got {parsed}"
        )));
    }
    Ok(parsed)
}

fn parse_args(args: &[String]) -> Result<(SpellerBenchConfig, Option<String>), String> {
    let parsed = crate::cli_args::parse("speller-bench", args)?;
    let grammar_path = parsed
        .value("--grammar")
        .ok_or_else(|| crate::cli_args::usage("--grammar is required"))?
        .to_string();
    let corpus_path = parsed
        .value("--corpus")
        .ok_or_else(|| crate::cli_args::usage("--corpus is required"))?
        .to_string();
    let lang = parsed.value("--lang").unwrap_or("und").to_string();
    let seed = parse_bounded_u64("--seed", parsed.value("--seed"), DEFAULT_SEED, 0, u64::MAX)?;
    let max_candidates = parse_bounded_u64(
        "--max-candidates",
        parsed.value("--max-candidates"),
        DEFAULT_MAX_CANDIDATES,
        1,
        MAX_CANDIDATES,
    )?;
    let sample_size = parse_bounded_u64(
        "--sample-size",
        parsed.value("--sample-size"),
        DEFAULT_SAMPLE_SIZE as u64,
        1,
        100_000,
    )? as usize;
    let suggest_budget_ms = parse_bounded_u64(
        "--suggest-budget-ms",
        parsed.value("--suggest-budget-ms"),
        DEFAULT_SUGGEST_BUDGET_MS,
        0,
        MAX_TIMEOUT_MS,
    )?;
    let max_edits = parse_bounded_u64(
        "--max-edits",
        parsed.value("--max-edits"),
        DEFAULT_MAX_EDITS,
        0,
        MAX_EDITS,
    )?;
    let top_k = parse_bounded_u64(
        "--top-k",
        parsed.value("--top-k"),
        DEFAULT_TOP_K as u64,
        1,
        MAX_SUGGESTIONS,
    )? as usize;
    let relation = parsed
        .value("--corpus-relation")
        .unwrap_or("consulted")
        .to_string();
    if !matches!(relation.as_str(), "independent" | "built" | "consulted") {
        return Err(crate::cli_error::usage(format!(
            "--corpus-relation must be independent, built, or consulted, got `{relation}`"
        )));
    }
    let (default_id, default_name) = default_corpus_meta(&corpus_path);
    let config = SpellerBenchConfig {
        grammar_path,
        corpus_path,
        never_forms_path: parsed.value("--never-forms").map(str::to_owned),
        dictionary_path: parsed.value("--dictionary").map(str::to_owned),
        lang,
        seed,
        max_candidates,
        sample_size,
        suggest_budget_ms,
        max_edits,
        top_k,
        corpus: CorpusMeta {
            id: parsed
                .value("--corpus-id")
                .map_or(default_id, str::to_owned),
            name: parsed
                .value("--corpus-name")
                .map_or(default_name, str::to_owned),
            licence: parsed
                .value("--corpus-licence")
                .unwrap_or("unknown")
                .to_string(),
            url: parsed.value("--corpus-url").map(str::to_owned),
            relation,
        },
    };
    Ok((config, parsed.value("--output").map(str::to_owned)))
}

/// CLI entrypoint for `pangloss speller-bench`.
pub(crate) fn run_speller_bench_cli(args: &[String]) -> Result<(), String> {
    let (config, output_path) = parse_args(args)?;
    let report = run_speller_bench(&config)?;
    let json =
        serde_json::to_string_pretty(&report).map_err(|e| format!("serialize report: {e}"))?;
    match &output_path {
        Some(path) => std::fs::write(path, format!("{json}\n")).map_err(|e| {
            crate::cli_error::typed("output_unwritable", format!("write {path}: {e}"))
        }),
        None => {
            println!("{json}");
            Ok(())
        }
    }
}
