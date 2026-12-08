//! Strata and the rules each one runs.

use pg_snapshot::*;

use super::affix_rules::RuleOut;
use super::Exporter;

impl<'a> Exporter<'a> {
    pub(super) fn strata(&mut self, prule_ids: &[String]) -> String {
        let params = &self.s.morphology.parser_parameters;
        let (no_default, not_on_clitics, merge_msas) = (
            params.no_default_compounding,
            params.not_on_clitics,
            params.merge_msas,
        );
        let mut rule_defs = String::new();
        let mut stratum_rules: Vec<String> = Vec::new();
        if !no_default {
            let (ids, xml) = Self::default_compounding();
            rule_defs.push_str(&xml);
            stratum_rules.extend(ids);
        }
        let mut entries_xml = String::new();
        let mut built: Vec<RuleOut> = Vec::new();
        let entries: Vec<&LexEntry> = self.s.lexicon.entries.iter().collect();
        for entry in entries {
            let mut stem_allos: Vec<&Allomorph> = Vec::new();
            let mut affix_allos: Vec<&Allomorph> = Vec::new();
            for allo in &entry.allomorphs {
                if allo.is_abstract {
                    continue;
                }
                let blank = allo.forms.iter().all(|f| f.form.trim().is_empty());
                if blank && allo.process.is_none() {
                    continue;
                }
                match allo.morph_type {
                    MorphType::Root
                    | MorphType::Stem
                    | MorphType::BoundRoot
                    | MorphType::BoundStem => stem_allos.push(allo),
                    MorphType::Prefix | MorphType::Suffix => affix_allos.push(allo),
                    other => self.refuse(
                        "morph_type_unsupported",
                        format!(
                            "allomorph {:?}: morph type {other:?} is not written",
                            allo.guid
                        ),
                    ),
                }
            }
            let stem_msas: Vec<&Msa> = entry
                .msas
                .iter()
                .filter(|m| matches!(m, Msa::Stem { .. }))
                .collect();
            let rule_msas: Vec<&Msa> = entry
                .msas
                .iter()
                .filter(|m| !matches!(m, Msa::Stem { .. }))
                .collect();
            if merge_msas && (stem_msas.len() > 1 || rule_msas.len() > 1) {
                self.refuse(
                    "msa_merge_unsupported",
                    format!(
                        "entry {:?} has several MSAs of one kind and mergeMsas is on; set mergeMsas=false so each one is its own morpheme",
                        entry.guid
                    ),
                );
            }
            if !stem_msas.is_empty() && !affix_allos.is_empty() {
                self.refuse(
                    "stem_msa_on_affix_forms",
                    format!("entry {:?} has a stem MSA and affix forms", entry.guid),
                );
            }
            if !stem_allos.is_empty() {
                for msa in &stem_msas {
                    if let Some(x) = self.stem_entry(entry, msa, &stem_allos) {
                        entries_xml.push_str(&x);
                    }
                }
            }
            if !affix_allos.is_empty() {
                for msa in &rule_msas {
                    if let Some(rule) = self.affix_rule(entry, msa, &affix_allos) {
                        built.push(rule);
                    }
                }
            }
        }
        for rule in &built {
            rule_defs.push_str(&rule.xml);
            if rule.stratum_rule {
                stratum_rules.push(rule.id.clone());
            }
        }
        let templates = self.templates(&built);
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
        let mrules = if stratum_rules.is_empty() {
            String::new()
        } else {
            format!(" morphologicalRules=\"{}\"", stratum_rules.join(" "))
        };
        let defs = if rule_defs.is_empty() {
            String::new()
        } else {
            format!("<MorphologicalRuleDefinitions>\n{rule_defs}</MorphologicalRuleDefinitions>\n")
        };
        let lex = if entries_xml.is_empty() {
            String::new()
        } else {
            format!("<LexicalEntries>\n{entries_xml}</LexicalEntries>\n")
        };
        format!(
            "<Strata>\n<Stratum {table} morphologicalRuleOrder=\"unordered\"{mrules}{morph_prules}>\n<Name>Morphology</Name>\n{defs}{templates}{lex}</Stratum>\n<Stratum {table} morphologicalRuleOrder=\"unordered\"{clitic_prules}><Name>Clitics</Name></Stratum>\n<Stratum {table} morphologicalRuleOrder=\"linear\"><Name>Surface</Name></Stratum>\n</Strata>\n"
        )
    }
}
