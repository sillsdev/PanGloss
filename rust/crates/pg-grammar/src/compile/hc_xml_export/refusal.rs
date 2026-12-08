//! The refusals an HC XML export reports, and the codes `--describe` lists.

/// One reason the snapshot cannot be written as HC XML.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HcXmlRefusal {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// What was refused and what to change.
    pub message: String,
}

/// Every refusal found; the export either succeeds whole or fails with all of them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}", .refusals.iter().map(|r| format!("{}: {}", r.code, r.message)).collect::<Vec<_>>().join("\n"))]
pub struct HcXmlExportError {
    pub refusals: Vec<HcXmlRefusal>,
}

/// Every `code` an [`HcXmlRefusal`] can carry, for `--describe`.
pub const HC_XML_REFUSAL_CODES: &[&str] = &[
    "adhoc_prohibitions_unsupported",
    "affix_process_unsupported",
    "affix_without_form",
    "alpha_variables_unsupported",
    "boundary_without_grapheme",
    "complex_features_unsupported",
    "compound_member_features_unsupported",
    "compound_rules_unsupported",
    "context_boundary_unknown",
    "context_class_unknown",
    "context_phoneme_unknown",
    "entry_refs_unsupported",
    "environment_invalid",
    "environment_unknown",
    "export_does_not_load",
    "feature_constraints_unsupported",
    "feature_value_unsupported",
    "form_not_segmentable",
    "grapheme_collision",
    "infl_types_unsupported",
    "inflection_class_unsupported",
    "inflectional_without_slot",
    "metathesis_unsupported",
    "morph_type_unsupported",
    "morpheme_boundary_missing",
    "ms_environment_unsupported",
    "msa_equality_unsupported",
    "msa_merge_unsupported",
    "natural_class_member_unknown",
    "nested_iteration_unsupported",
    "no_parts_of_speech",
    "no_phonemes",
    "parser_parameter_unsupported",
    "pattern_form_unsupported",
    "phoneme_without_grapheme",
    "pos_detail_unsupported",
    "position_unsupported",
    "reduplication_unsupported",
    "rule_without_subrule",
    "slot_unknown",
    "stem_msa_on_affix_forms",
    "stem_name_unsupported",
    "stem_without_category",
    "unclassified_affix_unsupported",
    "unknown_exception_feature",
    "unknown_part_of_speech",
];

#[cfg(test)]
mod tests {
    use super::HC_XML_REFUSAL_CODES;

    /// The codes the source passes to `refuse`, read from its own text.
    fn emitted() -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/compile");
        let mut files = vec![dir.join("hc_xml_export.rs")];
        for entry in std::fs::read_dir(dir.join("hc_xml_export")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "rs") && !path.ends_with("refusal.rs") {
                files.push(path);
            }
        }
        let body = files
            .iter()
            .map(|path| std::fs::read_to_string(path).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        let mut found = Vec::new();
        let lines: Vec<&str> = body.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim();
            let literal = |s: &str| {
                let s = s.trim().trim_end_matches(',');
                let code = s.strip_prefix('"')?.strip_suffix('"')?;
                (!code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
                    .then(|| code.to_string())
            };
            if let Some(rest) = t.split("refuse(").nth(1) {
                let rest = rest.trim();
                if rest.is_empty() {
                    found.extend(lines.get(i + 1).and_then(|l| literal(l)));
                } else if let Some(end) = rest.find("\",") {
                    found.extend(literal(&rest[..end + 1]));
                }
            } else if t.starts_with('"')
                && t.ends_with("\",")
                && t.matches('"').count() == 2
                && t.contains('_')
            {
                found.extend(literal(t));
            }
        }
        found.sort();
        found.dedup();
        found
    }

    #[test]
    fn the_declared_refusal_codes_are_the_emitted_ones() {
        let mut declared: Vec<String> =
            HC_XML_REFUSAL_CODES.iter().map(|c| c.to_string()).collect();
        declared.sort();
        assert_eq!(declared, emitted());
    }
}
