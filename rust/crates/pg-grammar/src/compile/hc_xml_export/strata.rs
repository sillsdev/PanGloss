//! Strata and the rules each one runs.

use std::fmt::Write as _;

use super::Exporter;
use crate::compile::msa_merge::MsaMerge;

impl<'a> Exporter<'a> {
    pub(super) fn strata(&mut self, prule_ids: &[String], merge: &MsaMerge<'a>) -> String {
        let params = &self.s.morphology.parser_parameters;
        let (no_default, not_on_clitics) = (params.no_default_compounding, params.not_on_clitics);
        let mut rule_defs = String::new();
        let mut stratum_rules: Vec<String> = Vec::new();
        if !no_default {
            let (ids, xml) = Self::default_compounding();
            rule_defs.push_str(&xml);
            stratum_rules.extend(ids);
        }
        let lexicon = self.lexicon(merge);
        let (templates, null_rules) = self.templates(&lexicon.rules);
        let mut clitic_defs = String::new();
        let mut clitic_stratum_rules: Vec<String> = Vec::new();
        for rule in &lexicon.rules {
            if rule.clitic && rule.stratum_rule {
                clitic_defs.push_str(&rule.xml);
                clitic_stratum_rules.push(rule.id.clone());
            } else {
                rule_defs.push_str(&rule.xml);
                if rule.stratum_rule {
                    stratum_rules.push(rule.id.clone());
                }
            }
        }
        rule_defs.push_str(&null_rules);
        let table = "characterDefinitionTable=\"table\"";
        let prules = if prule_ids.is_empty() {
            String::new()
        } else {
            format!(" phonologicalRules=\"{}\"", prule_ids.join(" "))
        };
        let (morph_prules, clitic_prules) = if not_on_clitics {
            (prules, String::new())
        } else {
            (String::new(), prules)
        };
        let morphology = stratum_body(&stratum_rules, &rule_defs, &templates, &lexicon.entries);
        let clitics = stratum_body(
            &clitic_stratum_rules,
            &clitic_defs,
            "",
            &lexicon.clitic_entries,
        );
        // An empty stratum closes on the line that names it.
        let clitics_body = if clitics.1.is_empty() {
            String::new()
        } else {
            format!("\n{}", clitics.1)
        };
        format!(
            "<Strata>\n<Stratum {table} morphologicalRuleOrder=\"unordered\"{}{morph_prules}>\n<Name>Morphology</Name>\n{}</Stratum>\n<Stratum {table} morphologicalRuleOrder=\"unordered\"{}{clitic_prules}><Name>Clitics</Name>{}</Stratum>\n<Stratum {table} morphologicalRuleOrder=\"linear\"><Name>Surface</Name></Stratum>\n</Strata>\n",
            morphology.0, morphology.1, clitics.0, clitics_body
        )
    }
}

/// The `morphologicalRules` attribute and the child elements of one stratum.
fn stratum_body(
    rule_ids: &[String],
    rule_defs: &str,
    templates: &str,
    entries: &str,
) -> (String, String) {
    let attr = if rule_ids.is_empty() {
        String::new()
    } else {
        format!(" morphologicalRules=\"{}\"", rule_ids.join(" "))
    };
    let mut body = String::new();
    if !rule_defs.is_empty() {
        let _ = writeln!(
            body,
            "<MorphologicalRuleDefinitions>\n{rule_defs}</MorphologicalRuleDefinitions>"
        );
    }
    body.push_str(templates);
    if !entries.is_empty() {
        let _ = writeln!(body, "<LexicalEntries>\n{entries}</LexicalEntries>");
    }
    (attr, body)
}
