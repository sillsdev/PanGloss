#![allow(clippy::print_stderr, clippy::disallowed_methods)]
//! `pangloss plan-diagram <grammar> [--json] [--full] [--threshold=N] [--out <path>]` renders `pg_foma::plan_diagram`'s JSON projection of a grammar's reified `Plan`, and/or the mermaid diagram from it (default: mermaid; `--json` prints the always-complete JSON instead, ignoring the mermaid-only `--full`/`--threshold`; `--out` writes to a file instead of stdout).

use std::fs;

use pg_foma_backend::plan_diagram::{build_plan_document, render_mermaid, NodeVerdict, RenderMode};

pub fn run_plan_diagram(args: &[String]) -> Result<(), String> {
    let cli = crate::cli_args::parse("plan-diagram", args)?;
    let json = cli.has("--json");
    let full = cli.has("--full");
    let threshold: Option<usize> = cli
        .value("--threshold")
        .map(|v| {
            v.parse()
                .map_err(|_| crate::cli_error::usage(format!("invalid --threshold: {v}")))
        })
        .transpose()?;

    if full && threshold.is_some() {
        return Err(crate::cli_error::usage(
            "--full and --threshold are mutually exclusive (--full already means \"no \
             collapsing at all\")",
        ));
    }

    let grammar_path = cli.positionals()[0].as_str();
    let out_path = cli.value("--out");

    let (grammar, warnings) = crate::load_grammar(grammar_path)?;
    crate::grammar_health::echo_load_warnings(&warnings);

    let doc = build_plan_document(&grammar);

    let mode = if full {
        RenderMode::Full
    } else {
        match threshold {
            Some(t) => RenderMode::Summarized { threshold: t },
            None => RenderMode::default(),
        }
    };

    let output = if json {
        doc.to_json()
            .map_err(|e| format!("serialize plan document: {e}"))?
    } else {
        render_mermaid(&doc, mode).mermaid
    };

    match out_path {
        Some(path) => fs::write(path, &output).map_err(|e| format!("write {path}: {e}"))?,
        None => print!("{output}"),
    }

    let overall = match &doc.overall_verdict {
        NodeVerdict::Admit => "Admit".to_string(),
        NodeVerdict::ConfirmOnly => "ConfirmOnly".to_string(),
        NodeVerdict::Refuse { diagnostics } => {
            format!("Refuse ({} diagnostic(s))", diagnostics.len())
        }
    };
    eprintln!(
        "plan-diagram complete: {} node(s), overall capability verdict={overall}.",
        doc.nodes.len()
    );

    Ok(())
}

#[cfg(test)]
mod tests;
