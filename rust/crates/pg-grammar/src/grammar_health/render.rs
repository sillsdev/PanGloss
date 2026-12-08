//! Plain-text, JSON and checked-in documentation renderings of grammar-health findings.

use super::code::{diagnostic_advice, GrammarHealthCode};
use super::import_catalog::DiagnosticAdvice;
use super::report::{GrammarHealthReport, GrammarHealthReportError};
use pg_snapshot::{DiagnosticLevel, ImportWarningCode};

/// Render complete diagnostics as one nonblank plain-text line per diagnostic.
///
/// include_guids is opt-in because the title remains the human identity in the default log.
pub fn render_log(report: &GrammarHealthReport, include_guids: bool) -> String {
    report
        .diagnostics()
        .iter()
        .map(|diagnostic| diagnostic.log_line(include_guids))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render the versioned grammar-health report.
pub fn render_json(report: &GrammarHealthReport) -> Result<String, GrammarHealthReportError> {
    report.to_json()
}

/// Checked-in path, relative to the repository root, of [`render_diagnostics_reference`]'s output.
pub const DIAGNOSTICS_REFERENCE_PATH: &str = "docs/grammar-diagnostics-reference.md";

pub(super) fn registered_diagnostic_codes() -> impl Iterator<Item = GrammarHealthCode> {
    GrammarHealthCode::ALL.iter().cloned().chain(
        ImportWarningCode::ALL
            .iter()
            .map(|code| GrammarHealthCode::ImportWarning(code.wire().to_string())),
    )
}

/// Generate the version-pinnable CommonMark page for each registered code.
pub fn render_diagnostic_pages() -> std::collections::BTreeMap<String, String> {
    registered_diagnostic_codes()
        .map(|code| {
            let advice = diagnostic_advice(&code).expect("registered code has owned advice");
            (
                format!("docs/diagnostics/{}.md", code.wire()),
                render_diagnostic_page(&code, advice),
            )
        })
        .collect()
}

fn render_diagnostic_page(code: &GrammarHealthCode, advice: DiagnosticAdvice) -> String {
    let mut page = format!(
        "# {}\n\n{}\n\nLevel: **{}**\n\n## Explanation\n\n{}\n\n## What to do\n\n{}\n",
        code.wire(),
        advice.title,
        code.level().wire(),
        advice.explanation,
        advice.guidance.replace("{subject}", "the named item")
    );
    if let Some(reason) = code.fst_reason() {
        page.push_str(&format!(
            "\nLabel: **blocks FST**\n\nPresent in the converted Grammar because: {reason}\n"
        ));
    }
    if !advice.fieldworks_places.is_empty() {
        page.push_str("\n## FieldWorks places\n\n| Tool | Field |\n|---|---|\n");
        for place in advice.fieldworks_places {
            page.push_str(&format!(
                "| `{}` | {} |\n",
                place.tool,
                place.field.replace('|', "\\|")
            ));
        }
    }
    if let Some(help) = advice.help_body {
        page.push_str("\n## Background\n\n");
        page.push_str(help.replace("\r\n", "\n").trim());
        page.push('\n');
    }
    page.push_str("\n[All diagnostic codes](../grammar-diagnostics-reference.md) · [Report format](../grammar-diagnostics.md)\n");
    page
}

/// Render the index from the same catalog that supplies runtime explanations and advice.
pub fn render_diagnostics_reference() -> String {
    let mut out = "# Grammar diagnostics reference\n\nEvery registered `pangloss grammar-health` finding has a page generated from PanGloss's runtime advice catalog. The [report format](grammar-diagnostics.md) describes levels and navigation.\n\nPin a page to a release tag: `https://github.com/sillsdev/PanGloss/blob/<tag>/docs/diagnostics/<code>.md`. Each page's first heading is its code; GitHub also renders an anchor from that heading. The file path is stable even for dotted codes.\n".to_string();
    for (level, title) in [
        (DiagnosticLevel::Error, "Errors"),
        (DiagnosticLevel::Warning, "Warnings"),
        (DiagnosticLevel::Info, "Information"),
    ] {
        let codes: Vec<_> = registered_diagnostic_codes()
            .filter(|code| code.level() == level)
            .collect();
        out.push_str(&format!(
            "\n## {title} ({})\n\n| Code | Title | Label | What to do |\n|---|---|---|---|\n",
            codes.len()
        ));
        for code in codes {
            let advice = diagnostic_advice(&code).expect("registered code has advice");
            out.push_str(&format!(
                "| [{}](diagnostics/{}.md) | {} | {} | {} |\n",
                code.wire(),
                code.wire(),
                advice.title.replace('|', "\\|"),
                if code.fst_reason().is_some() {
                    "blocks FST"
                } else {
                    ""
                },
                advice
                    .guidance
                    .replace("{subject}", "the named item")
                    .replace('|', "\\|")
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests;
