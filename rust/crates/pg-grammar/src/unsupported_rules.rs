//! Rule shapes PanGloss has decided not to support, and the message that says so.
//!
//! A shape is one `UnsupportedShape` in `SHAPES`, under its own [`ImportWarningCode`]. The check reads the compiled [`Grammar`] and changes nothing in it.

use crate::chardef::{CharDefKind, CharDefTable};
use crate::model::{Grammar, PatternNode, PhonRuleDef, RewriteRuleDef, RewriteSubruleDef};
use pg_shape::NodeKind;
use pg_snapshot::{canonical_guid, FwClass, FwObjectRef, ImportWarningCode, Warning};
use std::collections::BTreeSet;

/// Where a linguist asks for a rule shape.
pub const REQUEST_URL: &str =
    "https://github.com/sillsdev/fieldworks-parser-conformance/issues/new?template=declined-rule.yml";

/// One rule shape that is not supported.
pub(crate) struct UnsupportedShape {
    /// Stable shape id matching `fieldworks-parser-conformance`'s `declined-shapes.tsv`.
    pub(crate) id: &'static str,
    code: ImportWarningCode,
    pub(crate) title: &'static str,
    pub(crate) explanation: &'static str,
    /// Why, as the message says it.
    why: &'static str,
    /// What to write instead.
    pub(crate) instead: &'static str,
    matches: fn(&CharDefTable, &RewriteRuleDef, &RewriteSubruleDef) -> bool,
}

/// One unsupported-rule match with the rule id, shape id, and warning (severity comes from the import catalog).
#[derive(Debug, Clone)]
pub struct UnsupportedRuleFinding {
    /// The rule's `id` attribute in `grammar.xml` (or source GUID for FieldWorks imports).
    pub rule_id: String,
    /// Stable shape id matching `fieldworks-parser-conformance`'s `declined-shapes.tsv`.
    pub shape: &'static str,
    /// Structured warning for `pg-load` and grammar-health diagnostics.
    pub warning: Warning,
}

/// A new shape is one entry here, its [`ImportWarningCode`] and that code's arm in the import catalog.
const SHAPES: &[UnsupportedShape] = &[UnsupportedShape {
    id: "insert-many",
    code: ImportWarningCode::UnsupportedMultiSegmentInsertion,
    title: "Rule inserts several sounds",
    explanation: "A phonological rule part with an empty input inserts two or more sounds. PanGloss does not support this shape, and some words may get no reading.",
    why: "it inserts two or more sounds at once",
    instead: "write one rule for each inserted sound, in order, so that each rule inserts one sound next to the one before it (for example, replace \"0 > dd / # _\" with \"0 > d / # _\" followed by \"0 > d / # _ d\")",
    matches: |table, rule, part| {
        rule.lhs.nodes.is_empty() && most_sounds(table, &part.rhs.nodes) >= 2
    },
}];

/// The largest number of sounds `nodes` can stand for; boundaries are not sounds, and an unbounded repeat saturates.
fn most_sounds(table: &CharDefTable, nodes: &[PatternNode]) -> u64 {
    nodes
        .iter()
        .map(|node| match node {
            PatternNode::Context(_) => 1,
            PatternNode::CharDef(id) => u64::from(table.get(*id).kind() == CharDefKind::Segment),
            PatternNode::Segments { shape, .. } => shape
                .shape
                .interior()
                .filter(|(_, kind, _, _)| *kind == NodeKind::Segment)
                .count() as u64,
            PatternNode::Quantifier { max, children, .. } => {
                most_sounds(table, children).saturating_mul(max.map_or(u64::MAX, u64::from))
            }
            PatternNode::Anchor(_) => 0,
        })
        .fold(0, u64::saturating_add)
}

pub(crate) fn shape_for(code: &ImportWarningCode) -> Option<&'static UnsupportedShape> {
    SHAPES.iter().find(|shape| shape.code == *code)
}

/// One finding per matching subrule over active stratum rules; callers that report once per rule (such as `rule-diagnostics` / `compare_declined.py`) must deduplicate by `rule_id`.
pub fn unsupported_rule_findings(grammar: &Grammar) -> Vec<UnsupportedRuleFinding> {
    let mut findings = Vec::new();
    let mut seen = BTreeSet::new();
    for stratum in &grammar.strata {
        let Some(table) = grammar.char_tables.get(stratum.table.0 as usize) else {
            continue;
        };
        for &id in &stratum.prules {
            if !seen.insert(id) {
                continue;
            }
            let Some(PhonRuleDef::Rewrite(rule)) = grammar.prules.get(id.0 as usize) else {
                continue;
            };
            for (index, part) in rule.subrules.iter().enumerate() {
                for shape in SHAPES {
                    if (shape.matches)(table, rule, part) {
                        findings.push(UnsupportedRuleFinding {
                            rule_id: rule.xml_id.clone(),
                            shape: shape.id,
                            warning: warning(shape, rule, index),
                        });
                    }
                }
            }
        }
    }
    findings
}

/// One warning for each rule part of `grammar` that has an unsupported shape, over the rules a stratum runs.
pub fn unsupported_rule_warnings(grammar: &Grammar) -> Vec<Warning> {
    unsupported_rule_findings(grammar)
        .into_iter()
        .map(|finding| finding.warning)
        .collect()
}

fn warning(shape: &UnsupportedShape, rule: &RewriteRuleDef, index: usize) -> Warning {
    let name = rule
        .name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or(&rule.xml_id);
    let part = (rule.subrules.len() > 1)
        .then(|| format!("subrule {} of {}", index + 1, rule.subrules.len()));
    let subrule = part
        .as_ref()
        .map_or_else(String::new, |part| format!(", {part},"));
    let message = format!(
        "Rule \"{name}\"{subrule} is not supported: {}, and some words may get no reading. Do this instead: {}. If your language needs this rule, open an issue at {REQUEST_URL} and say which rule is needed for which language.",
        shape.why, shape.instead
    );
    let mut subject = FwObjectRef::new(FwClass::PhRegularRule).name(name);
    if let Some(guid) = canonical_guid(&rule.xml_id) {
        subject = subject.guid(guid);
    }
    if let Some(part) = part {
        subject = subject.field(part);
    }
    Warning::new(shape.code.clone(), message).with_subject(subject)
}

#[cfg(test)]
mod tests;
