//! `pangloss rule-diagnostics <grammar> <output.tsv>`: declined-rule report for the conformance suite (PROTOCOL.md section 15).

use std::collections::BTreeSet;
use std::fmt::Write as _;

/// Writes one 4-column TSV line (`rule`, `severity`, `shape`, `message`) per declined `(rule_id, shape)`, and an empty file when none apply.
pub(crate) fn run_rule_diagnostics(args: &[String]) -> Result<(), String> {
    let parsed = crate::cli_args::parse("rule-diagnostics", args)?;
    let [grammar_path, output_path] = parsed.positionals() else {
        unreachable!("the parser enforces rule-diagnostics's two positionals");
    };
    let (grammar, _warnings) = crate::load_grammar(grammar_path)?;
    let mut seen = BTreeSet::new();
    let mut tsv = String::new();
    format_findings(
        &mut tsv,
        &mut seen,
        pg_grammar::unsupported_rules::unsupported_rule_findings(&grammar),
    );
    std::fs::write(output_path, tsv).map_err(|e| format!("write {output_path}: {e}"))
}

fn format_findings(
    out: &mut String,
    seen: &mut BTreeSet<(String, &'static str)>,
    findings: Vec<pg_grammar::unsupported_rules::UnsupportedRuleFinding>,
) {
    for finding in findings {
        if !seen.insert((finding.rule_id.clone(), finding.shape)) {
            continue;
        }
        let rule_id = finding.rule_id.replace(['\t', '\r', '\n'], " ");
        let message = finding.warning.message.replace(['\t', '\r', '\n'], " ");
        let _ = writeln!(out, "{rule_id}\twarning\t{}\t{message}", finding.shape);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_grammar::unsupported_rules::{UnsupportedRuleFinding, REQUEST_URL};
    use pg_snapshot::{ImportWarningCode, Warning};

    #[test]
    fn deduplicates_by_rule_id_and_shape_and_sanitizes_message_whitespace() {
        let finding = |rule_id: &str, shape: &'static str, msg: &str| UnsupportedRuleFinding {
            rule_id: rule_id.to_string(),
            shape,
            warning: Warning::new(ImportWarningCode::UnsupportedMultiSegmentInsertion, msg),
        };
        let mut seen = BTreeSet::new();
        let mut out = String::new();
        format_findings(
            &mut out,
            &mut seen,
            vec![
                finding("prOne", "insert-many", &format!("a\tb\nc\r {REQUEST_URL}")),
                finding("prOne", "insert-many", "duplicate subrule"),
                finding(
                    "pr\tTwo\n",
                    "change-many-overlap",
                    &format!("alt {REQUEST_URL}"),
                ),
            ],
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        let cols: Vec<&str> = lines[0].split('\t').collect();
        assert_eq!(cols.len(), 4);
        assert_eq!(cols[0], "prOne");
        assert_eq!(cols[1], "warning");
        assert_eq!(cols[2], "insert-many");
        assert!(cols[3].contains(REQUEST_URL));
        assert!(!cols[3].contains(['\t', '\r', '\n']));
        let cols2: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(cols2.len(), 4);
        assert_eq!(cols2[0], "pr Two ");
        assert_eq!(cols2[1], "warning");
        assert_eq!(cols2[2], "change-many-overlap");
    }

    #[test]
    fn reports_all_distinct_shapes_for_one_rule() {
        let finding = |rule_id: &str, shape: &'static str, msg: &str| UnsupportedRuleFinding {
            rule_id: rule_id.to_string(),
            shape,
            warning: Warning::new(ImportWarningCode::UnsupportedSelfOverlappingMerge, msg),
        };
        let mut seen = BTreeSet::new();
        let mut out = String::new();
        format_findings(
            &mut out,
            &mut seen,
            vec![
                finding(
                    "prMulti",
                    "change-many-overlap",
                    &format!("first {REQUEST_URL}"),
                ),
                finding("prMulti", "merge-overlap", &format!("second {REQUEST_URL}")),
                finding("prMulti", "merge-overlap", &format!("dup {REQUEST_URL}")),
            ],
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        let cols1: Vec<&str> = lines[0].split('\t').collect();
        let cols2: Vec<&str> = lines[1].split('\t').collect();
        assert_eq!(cols1[0], "prMulti");
        assert_eq!(cols1[2], "change-many-overlap");
        assert_eq!(cols2[0], "prMulti");
        assert_eq!(cols2[2], "merge-overlap");
    }

    #[test]
    fn clean_grammar_produces_empty_output() {
        let mut seen = BTreeSet::new();
        let mut out = String::new();
        format_findings(&mut out, &mut seen, Vec::new());
        assert!(out.is_empty());
    }
}
