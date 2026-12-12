//! Partial-morpheme and final-template prune facts derived once from a loaded `Grammar`.

use super::*;

/// Grammar-owned facts used by the final-template interleaving policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalTemplatePruneFacts {
    partial_rule_at_or_below: Vec<bool>,
    all_templates_final: Vec<bool>,
    slot_rules_disjoint_from_mrules: bool,
    default_prune_enabled: Vec<bool>,
    partial_rule_count: usize,
    disabled_strata: Vec<StratumId>,
}

impl FinalTemplatePruneFacts {
    pub fn partial_rule_at_or_below(&self) -> &[bool] {
        &self.partial_rule_at_or_below
    }

    pub fn all_templates_final(&self) -> &[bool] {
        &self.all_templates_final
    }

    pub fn slot_rules_disjoint_from_mrules(&self) -> bool {
        self.slot_rules_disjoint_from_mrules
    }

    pub fn default_prune_enabled(&self) -> &[bool] {
        &self.default_prune_enabled
    }

    pub fn partial_rule_count(&self) -> usize {
        self.partial_rule_count
    }

    pub fn disabled_strata(&self) -> &[StratumId] {
        &self.disabled_strata
    }
}

/// Every partial lexical entry and partial affix-process rule the grammar declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialMorphemeFacts {
    partial_entries: Vec<PartialMorphemeIdentity>,
    partial_rules: Vec<PartialMorphemeIdentity>,
}

impl PartialMorphemeFacts {
    pub fn partial_entry_count(&self) -> usize {
        self.partial_entries.len()
    }

    pub fn partial_rule_count(&self) -> usize {
        self.partial_rules.len()
    }

    pub fn total_count(&self) -> usize {
        self.partial_entries.len() + self.partial_rules.len()
    }

    pub fn has_partials(&self) -> bool {
        self.total_count() != 0
    }

    pub fn authored_ids(&self) -> impl Iterator<Item = &str> {
        self.identities().map(PartialMorphemeIdentity::authored_id)
    }

    pub fn display_names(&self) -> impl Iterator<Item = &str> {
        self.identities().map(PartialMorphemeIdentity::display_name)
    }

    pub fn identities(&self) -> impl Iterator<Item = &PartialMorphemeIdentity> {
        self.partial_entries.iter().chain(&self.partial_rules)
    }

    pub fn partial_entries(&self) -> &[PartialMorphemeIdentity] {
        &self.partial_entries
    }

    pub fn partial_rules(&self) -> &[PartialMorphemeIdentity] {
        &self.partial_rules
    }
}

impl Grammar {
    /// Per-mrule owning stratum; an unknown morpheme or an out-of-range stratum is an error, never a silently skipped rule.
    fn validated_rule_owner_strata(&self) -> Result<Vec<Option<StratumId>>, crate::ModelError> {
        let mut rule_owner = vec![None; self.mrules.len()];
        for (id, rule) in self.mrules.iter().enumerate() {
            let Some(morpheme) = rule.morpheme() else {
                continue;
            };
            let Some(info) = self.morphemes.get(morpheme.0 as usize) else {
                return Err(crate::ModelError::Semantic(format!(
                    "mrule {id} references unknown morpheme {}",
                    morpheme.0
                )));
            };
            if info.stratum.0 as usize >= self.strata.len() {
                return Err(crate::ModelError::Semantic(format!(
                    "mrule {id}'s morpheme {} declares stratum {}, but the grammar has {} strata",
                    morpheme.0,
                    info.stratum.0,
                    self.strata.len()
                )));
            }
            rule_owner[id] = Some(info.stratum);
        }
        Ok(rule_owner)
    }

    /// C# PORT NOTE: partial affix rules use dense mrule ids and owning morphemes; Realizational rules have no `IsPartial` field.
    fn partial_affix_process_rules(
        &self,
    ) -> impl Iterator<Item = (usize, MorphemeId, PartialMorphemeReason)> + '_ {
        self.mrules.iter().enumerate().filter_map(|(id, rule)| {
            let MorphRuleDef::AffixProcess(def) = rule else {
                return None;
            };
            def.partial_reason.map(|reason| (id, def.morpheme, reason))
        })
    }

    /// The one validated inventory of partial morphemes; every FST production-admission decision reads this.
    pub fn partial_morpheme_facts(&self) -> Result<PartialMorphemeFacts, crate::ModelError> {
        self.validated_rule_owner_strata()?;
        let partial_entries = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.is_partial())
            .map(|(id, entry)| {
                let id = LexEntryId(id as u32);
                Ok(PartialMorphemeIdentity::LexicalEntry {
                    id,
                    reason: entry.partial_reason.expect("partial entries have a reason"),
                    authored_id: entry.authored_id.clone(),
                    display_name: self.lex_entry_display_name(id)?,
                    internal_id: self.lex_entry_internal_id(id)?,
                })
            })
            .collect::<Result<Vec<_>, crate::ModelError>>()?;
        let partial_rules = self
            .partial_affix_process_rules()
            .map(|(id, morpheme, reason)| {
                let id = MRuleId(id as u32);
                Ok(PartialMorphemeIdentity::MorphologicalRule {
                    id,
                    reason,
                    authored_id: self.morphemes[morpheme.0 as usize].xml_key.clone(),
                    display_name: self.morph_rule_display_name(id)?,
                    internal_id: self.morph_rule_internal_id(id)?,
                    rule_kind: self.mrules[id.0 as usize].health_kind_label(),
                })
            })
            .collect::<Result<Vec<_>, crate::ModelError>>()?;
        Ok(PartialMorphemeFacts {
            partial_entries,
            partial_rules,
        })
    }

    /// Compute and validate the single grammar-wide source of final-template prune facts.
    pub fn final_template_prune_facts(&self) -> Result<FinalTemplatePruneFacts, crate::ModelError> {
        let strata_len = self.strata.len();
        let rule_owner = self.validated_rule_owner_strata()?;

        let mut ordinary_ids = std::collections::HashSet::new();
        let mut slot_rules_disjoint_from_mrules = true;
        for (si, sd) in self.strata.iter().enumerate() {
            for &id in &sd.mrules {
                if id.0 as usize >= self.mrules.len() {
                    return Err(crate::ModelError::Semantic(format!(
                        "stratum {si} ordinary mrule id {} is out of range",
                        id.0
                    )));
                }
                ordinary_ids.insert(id);
                if let Some(owner) = rule_owner[id.0 as usize] {
                    if owner.0 as usize != si {
                        return Err(crate::ModelError::Semantic(format!(
                            "ordinary mrule {} uses morpheme-owned stratum {} from stratum {}",
                            id.0, owner.0, si
                        )));
                    }
                }
            }
        }

        for (si, sd) in self.strata.iter().enumerate() {
            for &tid in &sd.templates {
                let Some(template) = self.templates.get(tid.0 as usize) else {
                    return Err(crate::ModelError::Semantic(format!(
                        "stratum {si} template id {} is out of range",
                        tid.0
                    )));
                };
                for slot in &template.slots {
                    for &id in &slot.rules {
                        if id.0 as usize >= self.mrules.len() {
                            return Err(crate::ModelError::Semantic(format!(
                                "template slot rule id {} is out of range",
                                id.0
                            )));
                        }
                        slot_rules_disjoint_from_mrules &= !ordinary_ids.contains(&id);
                        if let Some(owner) = rule_owner[id.0 as usize] {
                            if owner.0 as usize != si {
                                return Err(crate::ModelError::Semantic(format!(
                                    "template slot mrule {} uses morpheme-owned stratum {} from stratum {}",
                                    id.0, owner.0, si
                                )));
                            }
                        }
                    }
                }
            }
        }

        let mut first_partial = None;
        let partial_rule_count = self.partial_morpheme_facts()?.partial_rule_count();
        for (id, _, _) in self.partial_affix_process_rules() {
            let Some(owner) = rule_owner[id] else {
                continue;
            };
            first_partial =
                Some(first_partial.map_or(owner.0 as usize, |p: usize| p.min(owner.0 as usize)));
        }
        let partial_rule_at_or_below = (0..strata_len)
            .map(|i| first_partial.is_some_and(|p| i >= p))
            .collect::<Vec<_>>();
        let default_prune_enabled = partial_rule_at_or_below
            .iter()
            .map(|partial_rule| !partial_rule && slot_rules_disjoint_from_mrules)
            .collect::<Vec<_>>();
        let disabled_strata = default_prune_enabled
            .iter()
            .enumerate()
            .filter_map(|(i, enabled)| (!enabled).then_some(StratumId(i as u8)))
            .collect();
        let all_templates_final = self
            .strata
            .iter()
            .map(|sd| {
                !sd.templates.is_empty()
                    && sd
                        .templates
                        .iter()
                        .all(|&tid| self.templates[tid.0 as usize].is_final)
            })
            .collect::<Vec<_>>();
        Ok(FinalTemplatePruneFacts {
            disabled_strata,
            partial_rule_at_or_below,
            all_templates_final,
            slot_rules_disjoint_from_mrules,
            default_prune_enabled,
            partial_rule_count,
        })
    }
}
