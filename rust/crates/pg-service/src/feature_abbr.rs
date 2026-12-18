//! Standard Leipzig Glossing Rules feature abbreviations and per-grammar mapping.

use pg_grammar::model::{Grammar, SynFeatureKind};
use serde::Serialize;

/// Standard Leipzig Glossing Rules abbreviations and lowercase English full forms, sorted by ASCII key.
pub const STANDARD_ABBREVIATIONS: &[(&str, &str)] = &[
    ("1", "first person"),
    ("2", "second person"),
    ("3", "third person"),
    ("A", "agent"),
    ("ABL", "ablative"),
    ("ABS", "absolutive"),
    ("ACC", "accusative"),
    ("ADJ", "adjective"),
    ("ADV", "adverb"),
    ("AGR", "agreement"),
    ("ALL", "allative"),
    ("ANIM", "animate"),
    ("ANTIP", "antipassive"),
    ("APPL", "applicative"),
    ("ART", "article"),
    ("AUX", "auxiliary"),
    ("BEN", "benefactive"),
    ("CAUS", "causative"),
    ("CLF", "classifier"),
    ("COM", "comitative"),
    ("COMP", "complementizer"),
    ("COMPL", "completive"),
    ("COND", "conditional"),
    ("CONT", "continuous"),
    ("COP", "copula"),
    ("CVB", "converb"),
    ("DAT", "dative"),
    ("DECL", "declarative"),
    ("DEF", "definite"),
    ("DEM", "demonstrative"),
    ("DET", "determiner"),
    ("DIST", "distal"),
    ("DISTR", "distributive"),
    ("DU", "dual"),
    ("DUR", "durative"),
    ("ERG", "ergative"),
    ("EVID", "evidential"),
    ("EXCL", "exclusive"),
    ("F", "feminine"),
    ("FOC", "focus"),
    ("FUT", "future"),
    ("GEN", "genitive"),
    ("HAB", "habitual"),
    ("HON", "honorific"),
    ("IMP", "imperative"),
    ("INAN", "inanimate"),
    ("INCL", "inclusive"),
    ("IND", "indicative"),
    ("INDF", "indefinite"),
    ("INF", "infinitive"),
    ("INS", "instrumental"),
    ("INTR", "intransitive"),
    ("IPFV", "imperfective"),
    ("IRR", "irrealis"),
    ("ITER", "iterative"),
    ("LOC", "locative"),
    ("M", "masculine"),
    ("N", "neuter"),
    ("NEG", "negation"),
    ("NMLZ", "nominalizer"),
    ("NOM", "nominative"),
    ("OBJ", "object"),
    ("OBL", "oblique"),
    ("OBV", "obviative"),
    ("OPT", "optative"),
    ("P", "patient"),
    ("PASS", "passive"),
    ("PFV", "perfective"),
    ("PL", "plural"),
    ("POL", "polite"),
    ("POSS", "possessive"),
    ("POT", "potential"),
    ("PRED", "predicative"),
    ("PRF", "perfect"),
    ("PROG", "progressive"),
    ("PROH", "prohibitive"),
    ("PROX", "proximal"),
    ("PRS", "present"),
    ("PST", "past"),
    ("PTCP", "participle"),
    ("PURP", "purposive"),
    ("Q", "question"),
    ("QUOT", "quotative"),
    ("REAL", "realis"),
    ("RECP", "reciprocal"),
    ("REFL", "reflexive"),
    ("REL", "relative"),
    ("RES", "resultative"),
    ("S", "intransitive subject"),
    ("SBJ", "subject"),
    ("SBJV", "subjunctive"),
    ("SG", "singular"),
    ("STAT", "stative"),
    ("TOP", "topic"),
    ("TR", "transitive"),
    ("VOC", "vocative"),
];

/// One standard Leipzig feature abbreviation and its lowercase English full form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct StandardFeatureAbbreviation {
    pub abbreviation: String,
    pub full_form: String,
}

/// One inflectional feature abbreviation used by the grammar, mapped onto the standard Leipzig set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct GrammarFeatureAbbreviation {
    pub abbreviation: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_form: Option<String>,
    pub standard: bool,
}

/// The standard Leipzig feature abbreviations, the grammar's inflectional abbreviations mapped onto them, and any undefined grammar abbreviations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct FeatureAbbreviations {
    pub standard: Vec<StandardFeatureAbbreviation>,
    pub grammar: Vec<GrammarFeatureAbbreviation>,
    pub undefined: Vec<String>,
}

impl FeatureAbbreviations {
    /// Collects and maps every inflectional feature value abbreviation from `grammar.syn_features`.
    pub fn for_grammar(grammar: &Grammar) -> Self {
        let standard = STANDARD_ABBREVIATIONS
            .iter()
            .map(|&(abbreviation, full_form)| StandardFeatureAbbreviation {
                abbreviation: abbreviation.to_string(),
                full_form: full_form.to_string(),
            })
            .collect();

        let mut abbrs = Vec::new();
        for (idx, feature) in grammar.syn_features.features.iter().enumerate() {
            if idx == grammar.syn_features.pos.0 as usize {
                continue;
            }
            if let SynFeatureKind::Symbolic { symbols, .. } = &feature.kind {
                for (_, symbol) in symbols {
                    let trimmed = symbol.trim();
                    if !trimmed.is_empty() {
                        abbrs.push(trimmed.to_string());
                    }
                }
            }
        }
        abbrs.sort_by(|a, b| {
            a.to_ascii_lowercase()
                .cmp(&b.to_ascii_lowercase())
                .then_with(|| a.cmp(b))
        });
        abbrs.dedup();

        let mut mapped = Vec::with_capacity(abbrs.len());
        let mut undefined = Vec::new();
        for abbreviation in abbrs {
            let full_form = lookup_feature_abbreviation(&abbreviation);
            let is_standard = full_form.is_some();
            if !is_standard {
                undefined.push(abbreviation.clone());
            }
            mapped.push(GrammarFeatureAbbreviation {
                abbreviation,
                full_form,
                standard: is_standard,
            });
        }

        Self {
            standard,
            grammar: mapped,
            undefined,
        }
    }
}

/// Resolves an ASCII-uppercased, trimmed atomic or fused person+number token.
fn lookup_single(token: &str) -> Option<String> {
    if let Ok(idx) = STANDARD_ABBREVIATIONS.binary_search_by_key(&token, |&(abbr, _)| abbr) {
        return Some(STANDARD_ABBREVIATIONS[idx].1.to_string());
    }
    if token.len() == 3 {
        let person = match token.as_bytes()[0] {
            b'1' => Some("first person"),
            b'2' => Some("second person"),
            b'3' => Some("third person"),
            _ => None,
        };
        if let Some(person) = person {
            let number = match &token[1..] {
                "SG" => Some("singular"),
                "PL" => Some("plural"),
                "DU" => Some("dual"),
                _ => None,
            };
            if let Some(number) = number {
                return Some(format!("{person} {number}"));
            }
        }
    }
    None
}

/// Looks up a feature abbreviation against the standard Leipzig set (case-insensitive ASCII, including `1SG`–`3DU` and dot-separated compounds).
pub fn lookup_feature_abbreviation(abbr: &str) -> Option<String> {
    let trimmed = abbr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if let Some(single) = lookup_single(&upper) {
        return Some(single);
    }
    if !upper.contains('.') {
        return None;
    }
    let mut parts = Vec::new();
    for segment in upper.split('.') {
        if segment.is_empty() {
            return None;
        }
        parts.push(lookup_single(segment)?);
    }
    Some(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_table_is_sorted_unique_and_nonempty_lowercase() {
        assert!((80..=120).contains(&STANDARD_ABBREVIATIONS.len()));
        for pair in STANDARD_ABBREVIATIONS {
            assert!(!pair.0.is_empty());
            assert_eq!(pair.0, pair.0.trim());
            assert_eq!(pair.0, pair.0.to_ascii_uppercase());
            assert!(!pair.1.is_empty());
            assert_eq!(pair.1, pair.1.trim());
            assert_eq!(pair.1, pair.1.to_ascii_lowercase());
        }
        for window in STANDARD_ABBREVIATIONS.windows(2) {
            assert!(
                window[0].0 < window[1].0,
                "STANDARD_ABBREVIATIONS not strictly sorted/deduplicated at {:?} vs {:?}",
                window[0].0,
                window[1].0
            );
        }
    }

    #[test]
    fn lookup_covers_standard_case_person_number_and_compounds() {
        assert_eq!(
            lookup_feature_abbreviation("SG").as_deref(),
            Some("singular")
        );
        assert_eq!(
            lookup_feature_abbreviation("sg").as_deref(),
            Some("singular")
        );
        assert_eq!(
            lookup_feature_abbreviation(" pl ").as_deref(),
            Some("plural")
        );
        assert_eq!(lookup_feature_abbreviation("PST").as_deref(), Some("past"));
        assert_eq!(
            lookup_feature_abbreviation("NEG").as_deref(),
            Some("negation")
        );
        assert_eq!(
            lookup_feature_abbreviation("1SG").as_deref(),
            Some("first person singular")
        );
        assert_eq!(
            lookup_feature_abbreviation("2sg").as_deref(),
            Some("second person singular")
        );
        assert_eq!(
            lookup_feature_abbreviation("3PL").as_deref(),
            Some("third person plural")
        );
        assert_eq!(
            lookup_feature_abbreviation("1DU").as_deref(),
            Some("first person dual")
        );
        assert_eq!(
            lookup_feature_abbreviation("1.SG").as_deref(),
            Some("first person singular")
        );
        assert_eq!(
            lookup_feature_abbreviation("PST.PFV").as_deref(),
            Some("past perfective")
        );
        assert_eq!(
            lookup_feature_abbreviation("3SG.F").as_deref(),
            Some("third person singular feminine")
        );
        assert_eq!(lookup_feature_abbreviation(""), None);
        assert_eq!(lookup_feature_abbreviation("  "), None);
        assert_eq!(lookup_feature_abbreviation("XYZ"), None);
        assert_eq!(lookup_feature_abbreviation("1SG.XYZ"), None);
        assert_eq!(lookup_feature_abbreviation(".SG"), None);
        assert_eq!(lookup_feature_abbreviation("SG."), None);
        assert_eq!(lookup_feature_abbreviation("1..SG"), None);
    }
}
