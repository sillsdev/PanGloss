//! Wire names and serde impls for characteristic kinds, dispositions and evidence provenance.

use super::*;

pub(super) fn kind_wire_name(kind: CharacteristicKind) -> &'static str {
    use CharacteristicKind::*;
    match kind {
        Affixation => "affixation",
        RealizationalMorphology => "realizational_morphology",
        Compounding => "compounding",
        OrderedMorphRuleApplication => "ordered_morph_rule_application",
        UnorderedMorphRuleApplication => "unordered_morph_rule_application",
        MprGroupAppend => "mpr_group_append",
        MprGroupOverwrite => "mpr_group_overwrite",
        IterativeRewrite => "iterative_rewrite",
        SimultaneousRewrite => "simultaneous_rewrite",
        LeftToRightRewrite => "left_to_right_rewrite",
        RightToLeftRewrite => "right_to_left_rewrite",
        Metathesis => "metathesis",
        Epenthesis => "epenthesis",
        SubruleGating => "subrule_gating",
        CircumfixOutputAction => "circumfix_output_action",
        Reduplication => "reduplication",
        CoOccurrenceConstraint => "co_occurrence_constraint",
        NaturalClassDefinition => "natural_class_definition",
        MultiTable => "multi_table",
        CrossTableRespelling => "cross_table_respelling",
        QuantifierPattern => "quantifier_pattern",
        StemName => "stem_name",
        FreeFluctuation => "free_fluctuation",
        ProcessMorphology => "process_morphology",
    }
}

pub(super) fn kind_from_wire_name(s: &str) -> Option<CharacteristicKind> {
    CharacteristicKind::ALL
        .iter()
        .copied()
        .find(|kind| kind_wire_name(*kind) == s)
}

impl Serialize for CharacteristicKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(kind_wire_name(*self))
    }
}

impl<'de> Deserialize<'de> for CharacteristicKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        kind_from_wire_name(&s)
            .ok_or_else(|| D::Error::custom(format!("unknown CharacteristicKind wire name: {s}")))
    }
}

pub(super) fn disposition_wire_name(disposition: Disposition) -> &'static str {
    match disposition {
        Disposition::Proven => "proven",
        Disposition::ConfigPredicate => "config_predicate",
        Disposition::ConfirmOnly => "confirm_only",
    }
}

pub(super) fn disposition_from_wire_name(s: &str) -> Option<Disposition> {
    match s {
        "proven" => Some(Disposition::Proven),
        "config_predicate" => Some(Disposition::ConfigPredicate),
        "confirm_only" => Some(Disposition::ConfirmOnly),
        _ => None,
    }
}

impl Serialize for Disposition {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(disposition_wire_name(*self))
    }
}

impl<'de> Deserialize<'de> for Disposition {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        disposition_from_wire_name(&s)
            .ok_or_else(|| D::Error::custom(format!("unknown Disposition wire name: {s}")))
    }
}

pub(super) fn provenance_wire_name(provenance: EvidenceProvenance) -> &'static str {
    match provenance {
        EvidenceProvenance::Structural => "structural",
    }
}

pub(super) fn provenance_from_wire_name(s: &str) -> Option<EvidenceProvenance> {
    match s {
        "structural" => Some(EvidenceProvenance::Structural),
        _ => None,
    }
}

impl Serialize for EvidenceProvenance {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(provenance_wire_name(*self))
    }
}

impl<'de> Deserialize<'de> for EvidenceProvenance {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        provenance_from_wire_name(&s)
            .ok_or_else(|| D::Error::custom(format!("unknown EvidenceProvenance wire name: {s}")))
    }
}
