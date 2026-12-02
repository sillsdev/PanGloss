#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `pangloss fst-health <grammar> [<out.json>]`: grammar characterization to one
//! `HealthReport`. See `docs/research/pg-cli-make-report-design-notes.md`.

use std::fs;

use pg_foma::characterization::characterization_findings;
use pg_foma_backend::health::HealthReport;
use pg_grammar::model::Grammar;

/// Builds a report from grammar characterization only; no backend compiler or corpus is run.
fn build_health_report(grammar: &Grammar) -> HealthReport {
    HealthReport::new(characterization_findings(grammar))
}

/// The `admission (per-axis breakdown)` fragment of `run_fst_health`'s completion message.
fn render_admission_summary(report: &HealthReport) -> String {
    format!(
        "{:?} ({})",
        report.admission(),
        report.admission_by_class().render()
    )
}

/// `pangloss fst-health <grammar> [--out <out.json>]`; `--out` omitted writes the canonical JSON to stdout instead of a file, matching this crate's stdout/stderr split.
pub fn run_fst_health(args: &[String]) -> Result<(), String> {
    let cli = crate::cli_args::parse("fst-health", args)?;
    let mut config = pg_foma::construction::FstCompileConfig::default();
    let mut compile = false;
    for flag in cli.flags().iter().filter(|flag| flag.name != "--out") {
        config.apply_option(flag.name, flag.arg())?;
        compile = true;
    }
    config.strategies()?;
    let grammar_path = cli.positionals()[0].as_str();
    let out_path = cli.value("--out");

    let (grammar, warnings) = crate::load_grammar(grammar_path)?;
    crate::grammar_health::echo_load_warnings(&warnings);

    let report = build_health_report(&grammar);
    let mut value = serde_json::to_value(&report).map_err(|error| error.to_string())?;
    if compile {
        value["construction"] = compile_report(&grammar, &config)?;
    }
    let json = serde_json::to_string_pretty(&value).map_err(|error| error.to_string())?;

    match out_path {
        Some(path) => {
            fs::write(path, &json).map_err(|e| format!("write {path}: {e}"))?;
        }
        None => println!("{json}"),
    }

    eprintln!(
        "fst-health complete: {} finding(s), admission={} ({})",
        report.findings.len(),
        render_admission_summary(&report),
        if compile {
            "construction attempt recorded"
        } else {
            "characterization only"
        },
    );
    Ok(())
}

/// Runs the same strategy dispatcher used by the compile API, keeping failures in the report.
pub(crate) fn compile_report(
    grammar: &Grammar,
    config: &pg_foma::construction::FstCompileConfig,
) -> Result<serde_json::Value, String> {
    let (result, profile) = pg_foma::analyzer::compile_proposer_with_config(grammar, config);
    Ok(
        serde_json::json!({ "complete": result.is_ok(), "error": result.err().map(|error| error.to_string()), "profile": profile }),
    )
}

#[cfg(test)]
mod tests;
