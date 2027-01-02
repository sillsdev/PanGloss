//! CLI wrapper for `pangloss speller-bench`, delegating execution to `pg_cli::speller_bench`.

use pg_cli::speller_bench::{
    run_speller_bench, CorpusMeta, SpellerBenchConfig, SpellerBenchError, DEFAULT_MAX_CANDIDATES,
    DEFAULT_MAX_EDITS, DEFAULT_SAMPLE_SIZE, DEFAULT_SEED, DEFAULT_SUGGEST_BUDGET_MS, DEFAULT_TOP_K,
};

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
        name: "--contextual",
        takes_value: true,
        summary: "optional JSONL file of {sentence, target_idx, typo, gold} contextual suggest cases",
    },
    FlagSpec {
        name: "--dump-cases",
        takes_value: true,
        summary: "optional path to write evaluated isolated-word test cases (far, tier0, d1_kbd, d1_rand, d2, rare_inflected_d1, tier0_diacritic, tier0_case, d1_kbd_alpha) as JSONL",
    },
    FlagSpec {
        name: "--dump-features",
        takes_value: true,
        summary: "optional path to write per-candidate ranking features across isolated, contextual, and --added-word-stress runs as JSONL",
    },
    FlagSpec {
        name: "--suggest-weights",
        takes_value: true,
        summary: "optional pangloss-suggest-weights/v1 TOML file applied to suggest scoring and feature breakdowns",
    },
    FlagSpec {
        name: "--lm-units-per-nat",
        takes_value: true,
        summary: "optional Morph-LM penalty weight in edit units per nat (>= 0.0)",
    },
    FlagSpec {
        name: "--lm-affix-weight",
        takes_value: true,
        summary: "optional Morph-LM affix-factor NLL weight (>= 0.0)",
    },
    FlagSpec {
        name: "--lm-bayes-lift-alpha",
        takes_value: true,
        summary: "optional Morph-LM Bayesian lift blend weight in [0.0, 1.0]",
    },
    FlagSpec {
        name: "--lm-entropy-gate",
        takes_value: true,
        summary: "optional Morph-LM context entropy gate strength in [0.0, 1.0]",
    },
    FlagSpec {
        name: "--lm-temperature",
        takes_value: true,
        summary: "optional Morph-LM softmax temperature (> 0.0, finite reciprocal)",
    },
    FlagSpec {
        name: "--added-word-stress",
        takes_value: false,
        summary: "also evaluate aggregate-only vouched-word and added-stem hijack/recall stress buckets",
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
        name: "--incumbent-licence",
        takes_value: true,
        summary: "public-safe incumbent dictionary licence label (overrides sidecar; default: unknown)",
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

fn parse_u64_flag(flag: &str, value: Option<&str>, default: u64) -> Result<u64, String> {
    let Some(raw) = value else {
        return Ok(default);
    };
    raw.parse::<u64>()
        .map_err(|_| crate::cli_error::usage(format!("{flag} expects an integer, got `{raw}`")))
}

fn parse_f64_flag(flag: &str, value: Option<&str>) -> Result<Option<f64>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let parsed = raw
        .parse::<f64>()
        .map_err(|_| crate::cli_error::usage(format!("{flag} expects a number, got `{raw}`")))?;
    if !parsed.is_finite() || parsed < 0.0 {
        return Err(crate::cli_error::usage(format!(
            "{flag} must be a finite number >= 0, got `{raw}`"
        )));
    }
    Ok(Some(parsed))
}

fn parse_f64_unit_flag(flag: &str, value: Option<&str>) -> Result<Option<f64>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let parsed = raw
        .parse::<f64>()
        .map_err(|_| crate::cli_error::usage(format!("{flag} expects a number, got `{raw}`")))?;
    if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
        return Err(crate::cli_error::usage(format!(
            "{flag} must be a finite number from 0 to 1, got `{raw}`"
        )));
    }
    Ok(Some(parsed))
}

fn parse_f64_pos_flag(flag: &str, value: Option<&str>) -> Result<Option<f64>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let parsed = raw
        .parse::<f64>()
        .map_err(|_| crate::cli_error::usage(format!("{flag} expects a number, got `{raw}`")))?;
    if !parsed.is_finite() || parsed <= 0.0 || !(1.0 / parsed).is_finite() {
        return Err(crate::cli_error::usage(format!(
            "{flag} must be a finite positive number with a finite reciprocal, got `{raw}`"
        )));
    }
    Ok(Some(parsed))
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
    let seed = parse_u64_flag("--seed", parsed.value("--seed"), DEFAULT_SEED)?;
    let max_candidates = parse_u64_flag(
        "--max-candidates",
        parsed.value("--max-candidates"),
        DEFAULT_MAX_CANDIDATES,
    )?;
    let sample_size = parse_u64_flag(
        "--sample-size",
        parsed.value("--sample-size"),
        DEFAULT_SAMPLE_SIZE as u64,
    )? as usize;
    let suggest_budget_ms = parse_u64_flag(
        "--suggest-budget-ms",
        parsed.value("--suggest-budget-ms"),
        DEFAULT_SUGGEST_BUDGET_MS,
    )?;
    let max_edits = parse_u64_flag(
        "--max-edits",
        parsed.value("--max-edits"),
        DEFAULT_MAX_EDITS,
    )?;
    let top_k = parse_u64_flag("--top-k", parsed.value("--top-k"), DEFAULT_TOP_K as u64)? as usize;
    let lm_units_per_nat =
        parse_f64_flag("--lm-units-per-nat", parsed.value("--lm-units-per-nat"))?;
    let lm_affix_weight = parse_f64_flag("--lm-affix-weight", parsed.value("--lm-affix-weight"))?;
    let lm_bayes_lift_alpha = parse_f64_unit_flag(
        "--lm-bayes-lift-alpha",
        parsed.value("--lm-bayes-lift-alpha"),
    )?;
    let lm_entropy_gate_strength =
        parse_f64_unit_flag("--lm-entropy-gate", parsed.value("--lm-entropy-gate"))?;
    let lm_temperature = parse_f64_pos_flag("--lm-temperature", parsed.value("--lm-temperature"))?;
    let relation = parsed
        .value("--corpus-relation")
        .unwrap_or("consulted")
        .to_string();
    let (default_id, default_name) = default_corpus_meta(&corpus_path);
    let config = SpellerBenchConfig {
        grammar_path,
        corpus_path,
        never_forms_path: parsed.value("--never-forms").map(str::to_owned),
        dictionary_path: parsed.value("--dictionary").map(str::to_owned),
        incumbent_licence: parsed.value("--incumbent-licence").map(str::to_owned),
        contextual_path: parsed.value("--contextual").map(str::to_owned),
        dump_cases_path: parsed.value("--dump-cases").map(str::to_owned),
        dump_features_path: parsed.value("--dump-features").map(str::to_owned),
        suggest_weights_path: parsed.value("--suggest-weights").map(str::to_owned),
        lm_units_per_nat,
        lm_affix_weight,
        lm_bayes_lift_alpha,
        lm_entropy_gate_strength,
        lm_temperature,
        added_word_stress: parsed.has("--added-word-stress"),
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

fn map_bench_error(err: SpellerBenchError) -> String {
    match err {
        SpellerBenchError::BadRequest(msg) => crate::cli_error::bad_request(msg),
        SpellerBenchError::GrammarLoadFailed(msg) => crate::cli_error::grammar_load_failed(msg),
        SpellerBenchError::Internal(msg) => {
            crate::cli_error::typed(crate::cli_error::INTERNAL, msg)
        }
        SpellerBenchError::OutputUnwritable(msg) => {
            crate::cli_error::typed("output_unwritable", msg)
        }
    }
}

/// CLI entrypoint for `pangloss speller-bench`.
pub(crate) fn run_speller_bench_cli(args: &[String]) -> Result<(), String> {
    let (config, output_path) = parse_args(args)?;
    let report = run_speller_bench(&config).map_err(map_bench_error)?;
    if config.lm_units_per_nat.is_some_and(|w| w > 0.0) || config.contextual_path.is_some() {
        match &report.morphlm {
            Some(m) => {
                let status = match m.status {
                    pg_service::ranking::MorphLmStatus::Loaded => "loaded",
                    pg_service::ranking::MorphLmStatus::Mismatch => "mismatch",
                    pg_service::ranking::MorphLmStatus::Ignored => "ignored",
                };
                crate::surface::notice(&format!(
                    "morphlm: status={status} reason={} message={}",
                    m.reason.as_deref().unwrap_or("-"),
                    m.message.as_deref().unwrap_or("-")
                ));
            }
            None => crate::surface::notice("morphlm: status=absent"),
        }
    }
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
