//! What an HC XML load dropped, kept on the `Grammar` so the drops can be warned about.

use serde::{de, Deserialize, Deserializer, Serialize};

fn parse_rule_kind(s: &str) -> Result<&'static str, String> {
    match s {
        "rewrite" => Ok("rewrite"),
        "metathesis" => Ok("metathesis"),
        other => Err(format!("unknown skipped pattern rule_kind {other:?}")),
    }
}

fn parse_part_kind(s: &str) -> Result<&'static str, String> {
    match s {
        "environment" => Ok("environment"),
        "allomorph" => Ok("allomorph"),
        other => Err(format!("unknown skipped allomorph part kind {other:?}")),
    }
}

/// A natural class dropped whole because the definition of one of its members was skipped for a duplicate representation (HCLoader `TryLoadNaturalClass`); `definition_xml_id` is the first such member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedClassMember {
    pub class_xml_id: String,
    pub definition_xml_id: String,
}

/// A phonological-rule pattern node left out because it names a skipped definition or a dropped natural class; the rule keeps its other nodes (HCLoader `LoadPatternNode` returns false and its callers omit the node).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedPatternNode {
    pub referenced_xml_id: String,
    /// XML id of the rule the node was dropped from.
    pub rule_xml_id: String,
    /// `rewrite` or `metathesis`.
    pub rule_kind: &'static str,
}

impl<'de> Deserialize<'de> for SkippedPatternNode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            referenced_xml_id: String,
            rule_xml_id: String,
            rule_kind: String,
        }
        let wire = Wire::deserialize(d)?;
        Ok(Self {
            referenced_xml_id: wire.referenced_xml_id,
            rule_xml_id: wire.rule_xml_id,
            rule_kind: parse_rule_kind(&wire.rule_kind).map_err(de::Error::custom)?,
        })
    }
}

/// An allomorph environment or an allomorph left out of an HC XML load because it names a skipped definition or a dropped natural class (HCLoader `IsValidEnvironment` 1255-1320 drops the environment; `InvalidAffixProcessException` 1397-1465, caught at 1153, drops the allomorph).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SkippedAllomorphPart {
    /// `environment` or `allomorph`.
    pub kind: &'static str,
    /// XML id of the environment or allomorph that was dropped, when it has one.
    pub xml_id: String,
    pub referenced_xml_id: String,
}

impl<'de> Deserialize<'de> for SkippedAllomorphPart {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            kind: String,
            xml_id: String,
            referenced_xml_id: String,
        }
        let wire = Wire::deserialize(d)?;
        Ok(Self {
            kind: parse_part_kind(&wire.kind).map_err(de::Error::custom)?,
            xml_id: wire.xml_id,
            referenced_xml_id: wire.referenced_xml_id,
        })
    }
}
