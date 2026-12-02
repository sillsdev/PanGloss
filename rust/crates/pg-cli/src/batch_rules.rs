//! `batch --analyses --rules-fired`: each reading's rules in firing order, with the template slot each affix filled.

use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_grammar::stats_identity::IdentityQuality;
use pg_grammar::trace_identity::TraceRuleIdentities;
use pg_parse::morpher::FiredRule;
use serde_json::{json, Value};

/// The grammar's rule identities, computed once per run.
pub(crate) struct RuleReport<'g> {
    grammar: &'g Grammar,
    identities: TraceRuleIdentities,
}

impl<'g> RuleReport<'g> {
    pub(crate) fn new(grammar: &'g Grammar) -> Self {
        Self {
            grammar,
            identities: TraceRuleIdentities::build(grammar),
        }
    }

    /// The `rulesFired` array for one reading: one member per rule application, in the order synthesis applied them.
    pub(crate) fn render(&self, fired: &[FiredRule]) -> Value {
        Value::Array(fired.iter().map(|rule| self.member(*rule)).collect())
    }

    fn member(&self, fired: FiredRule) -> Value {
        match fired {
            FiredRule::Phonological { rule } => {
                let identity = self.identities.phon_rule(rule);
                json!({
                    "kind": "phonological",
                    "key": identity.key,
                    "quality": quality(identity.quality),
                    "template": null,
                    "slot": null,
                    "slotIndex": null,
                })
            }
            FiredRule::Morphological { rule, slot } => {
                let identity = self.identities.morph_rule(rule);
                let kind = match &self.grammar.mrules[rule.0 as usize] {
                    MorphRuleDef::AffixProcess(_) => "affixProcess",
                    MorphRuleDef::Realizational(_) => "realizational",
                    MorphRuleDef::Compounding(_) => "compound",
                };
                let (template, slot_guid, slot_index) = match slot {
                    Some((template, index)) => {
                        let template = &self.grammar.templates[template.0 as usize];
                        (
                            json!(template.source_guid),
                            json!(template.slots[index as usize].source_guid),
                            json!(index),
                        )
                    }
                    None => (Value::Null, Value::Null, Value::Null),
                };
                json!({
                    "kind": kind,
                    "key": identity.key,
                    "quality": quality(identity.quality),
                    "template": template,
                    "slot": slot_guid,
                    "slotIndex": slot_index,
                })
            }
        }
    }
}

fn quality(quality: IdentityQuality) -> &'static str {
    match quality {
        IdentityQuality::Authored => "authored",
        IdentityQuality::Structural => "structural",
        IdentityQuality::Synthetic => "synthetic",
    }
}
