//! What an HC XML load dropped, kept on the `Grammar` so the drops can be warned about.

/// A natural class dropped whole because the definition of one of its members was skipped for a duplicate representation (HCLoader `TryLoadNaturalClass`); `definition_xml_id` is the first such member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedClassMember {
    pub class_xml_id: String,
    pub definition_xml_id: String,
}

/// A phonological-rule pattern node left out because it names a skipped definition or a dropped natural class; the rule keeps its other nodes (HCLoader `LoadPatternNode` returns false and its callers omit the node).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedPatternNode {
    pub referenced_xml_id: String,
    /// XML id of the rule the node was dropped from.
    pub rule_xml_id: String,
    /// `rewrite` or `metathesis`.
    pub rule_kind: &'static str,
}

/// An allomorph environment or an allomorph left out of an HC XML load because it names a skipped definition or a dropped natural class (HCLoader `IsValidEnvironment` 1255-1320 drops the environment; `InvalidAffixProcessException` 1397-1465, caught at 1153, drops the allomorph).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedAllomorphPart {
    /// `environment` or `allomorph`.
    pub kind: &'static str,
    /// XML id of the environment or allomorph that was dropped, when it has one.
    pub xml_id: String,
    pub referenced_xml_id: String,
}

/// A compound rule's before-compounding option an HC XML load dropped because the engine does not honour it yet (PanGloss #905, docs/divergences/143); the rule loads with it off, as hc.dll would run it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCompoundOption {
    /// XML id of the compound rule.
    pub rule_xml_id: String,
    pub rule_name: Option<String>,
    /// The option attribute(s) that were set, named for the warning.
    pub options: Vec<&'static str>,
}
