//! Which compounding rules may drop a split whose head no root can start (#1812, #1874), decided from the grammar alone.
//!
//! Under the conditions here, the head shape a split leaves in a word C# accepts starts with a root: the head root, which must have one of the rule's head features, or the left member of a head-last rule, which must fit that rule's restrictions on it.

use pg_featstruct::{FeatureStruct, FsId};
use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, MprSet,
    OutputAction, PartRef, StratumId, TableId,
};

use super::affixed_filter::root_fits;
use super::affixed_non_head::rule_takes_affixed_non_head;
use super::merge_captures::empty_capture_restores_nothing;
use crate::grammar_facts::GrammarFacts;

/// The roots that may start the head shape a gated split leaves.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EdgeRoots {
    /// The gated rule's head features.
    head: MprSet,
    /// What each head-last rule that can come first asks of its left member: required syntactic features and productivity restrictions.
    left: Vec<(FsId, MprSet)>,
}

impl EdgeRoots {
    /// Only roots with one of `head`'s features: a grammar with no head-last rule to add others.
    pub fn of_head(head: MprSet) -> Self {
        Self {
            head,
            left: Vec::new(),
        }
    }

    /// Whether a root with these features may start the head shape.
    pub fn admits(&self, g: &Grammar, syn_fs: &FeatureStruct, mpr: &MprSet) -> bool {
        self.head.overlaps(mpr)
            || self.left.iter().any(|(required, restrictions)| {
                let asked = (g.fs_interner.get(*required), false);
                root_fits(restrictions, asked, syn_fs, mpr)
            })
    }

    /// Whether any root whose exception features are all among `have` could be admitted.
    pub fn may_admit_of(&self, have: &MprSet) -> bool {
        self.head.overlaps(have)
            || self
                .left
                .iter()
                .any(|(_, asked)| asked.is_empty() || asked.overlaps(have))
    }
}

/// Why a compounding rule with head productivity restrictions cannot use `compound_head_gate`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HeadGateRefusal {
    /// An earlier stratum has phonological rules, or strata up to this rule differ in character table.
    NonPlainStratumBelow,
    /// The given rule can add one of the gated rule's head productivity features.
    RuleGivesHeadFeature(MRuleId),
    /// The given compounding rule does not copy every head part once, in order, unchanged, and without a break.
    CompoundChangesHead(MRuleId),
    /// A head-last compounding rule accepts an affixed non-head member.
    HeadLastTakesAffixedNonHead(MRuleId),
    /// A head-last compounding rule places no syntactic or productivity restriction on its non-head member.
    HeadLastUnrestrictedNonHead(MRuleId),
    /// A head-last compounding rule does not begin its output with every non-head part unchanged and in order.
    HeadLastChangesLeftMember(MRuleId),
    /// An affix rule belongs to a different character table or lacks precomputed facts.
    AffixTableMismatch(MRuleId),
    /// An affix rule inserts material before the stem.
    AffixPrependsToHead(MRuleId),
    /// An affix rule does not copy its whole input unchanged.
    AffixChangesStem(MRuleId),
}

impl HeadGateRefusal {
    /// Human-readable reason the gate stays off.
    pub fn reason(self) -> &'static str {
        match self {
            HeadGateRefusal::NonPlainStratumBelow => {
                "an earlier stratum has phonology or strata differ in character table"
            }
            HeadGateRefusal::RuleGivesHeadFeature(_) => {
                "a rule can add one of the gated rule's head productivity features"
            }
            HeadGateRefusal::CompoundChangesHead(_) => {
                "a compounding rule does not copy its head unchanged and in order"
            }
            HeadGateRefusal::HeadLastTakesAffixedNonHead(_) => {
                "a head-last compounding rule accepts an affixed non-head member"
            }
            HeadGateRefusal::HeadLastUnrestrictedNonHead(_) => {
                "a head-last compounding rule does not restrict its non-head member"
            }
            HeadGateRefusal::HeadLastChangesLeftMember(_) => {
                "a head-last compounding rule does not copy its left member unchanged at the start"
            }
            HeadGateRefusal::AffixTableMismatch(_) => {
                "an affix rule uses a different character table or lacks precomputed facts"
            }
            HeadGateRefusal::AffixPrependsToHead(_) => {
                "an affix rule inserts material before the stem"
            }
            HeadGateRefusal::AffixChangesStem(_) => {
                "an affix rule does not copy its whole input unchanged"
            }
        }
    }
}

/// The roots one of which must start the head `rule`'s split in `stratum` leaves for it to lead to a word, or `None` when the grammar lets something else stand there, or lets the head get its feature some other way.
pub fn head_gate(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    rule: MRuleId,
) -> Option<EdgeRoots> {
    head_gate_checked(g, facts, stratum, rule).and_then(Result::ok)
}

/// Result of checking whether `rule` in `stratum` may use `compound_head_gate`; `None` when `rule` is not a compounding rule with head productivity restrictions.
pub fn head_gate_checked(
    g: &Grammar,
    facts: &GrammarFacts,
    stratum: StratumId,
    rule: MRuleId,
) -> Option<Result<EdgeRoots, HeadGateRefusal>> {
    let MorphRuleDef::Compounding(def) = &g.mrules[rule.0 as usize] else {
        return None;
    };
    let head = &def.head_prod_restrictions_mpr;
    if head.is_empty() {
        return None;
    }
    let Some(table) = facts.plain_below(stratum) else {
        return Some(Err(HeadGateRefusal::NonPlainStratumBelow));
    };
    let mut left = Vec::new();
    for s in 0..=stratum.0 as usize {
        for &id in facts.stratum_rules(StratumId(s as u8)) {
            match &g.mrules[id.0 as usize] {
                MorphRuleDef::Compounding(other) => {
                    match compound_refusal(g, table, id, head, other, id == rule) {
                        Ok(Some(asked)) => {
                            if !left.contains(&asked) {
                                left.push(asked);
                            }
                        }
                        Ok(None) => {}
                        Err(why) => return Some(Err(why)),
                    }
                }
                affix => {
                    if let Some(why) = affix_refusal(facts, id, table, head, affix, true) {
                        return Some(Err(why));
                    }
                }
            }
        }
    }
    Some(Ok(EdgeRoots {
        head: head.clone(),
        left,
    }))
}

/// Whether an affix rule can neither give a word a feature of `features` nor, undone, change anything inside the stem, or with `stem_at_start` put anything left of it.
pub(super) fn affix_keeps(
    facts: &GrammarFacts,
    id: MRuleId,
    table: TableId,
    features: &MprSet,
    rule: &MorphRuleDef,
    stem_at_start: bool,
) -> bool {
    affix_refusal(facts, id, table, features, rule, stem_at_start).is_none()
}

fn affix_refusal(
    facts: &GrammarFacts,
    id: MRuleId,
    table: TableId,
    features: &MprSet,
    rule: &MorphRuleDef,
    stem_at_start: bool,
) -> Option<HeadGateRefusal> {
    let allomorphs = match rule {
        MorphRuleDef::AffixProcess(def) => &def.allomorphs,
        MorphRuleDef::Realizational(def) => &def.allomorphs,
        MorphRuleDef::Compounding(_) => return Some(HeadGateRefusal::AffixChangesStem(id)),
    };
    let allo_facts = facts.rule_affixes(id);
    for (idx, allo) in allomorphs.iter().enumerate() {
        if features.overlaps(&allo.out_mpr) {
            return Some(HeadGateRefusal::RuleGivesHeadFeature(id));
        }
        let Some(af) = allo_facts.get(idx) else {
            return Some(HeadGateRefusal::AffixTableMismatch(id));
        };
        if af.table != table {
            return Some(HeadGateRefusal::AffixTableMismatch(id));
        }
        // An allomorph whose pattern does not compile is never undone.
        let Some(material) = af.inserted_material.as_ref() else {
            continue;
        };
        if stem_at_start && material.pre != 0 {
            return Some(HeadGateRefusal::AffixPrependsToHead(id));
        }
        if !af.copies_whole_input {
            return Some(HeadGateRefusal::AffixChangesStem(id));
        }
    }
    None
}

/// Refusal reason when `rule` gives a head feature, changes its head, or can put anything but an unchanged bare root of a restricted kind left of the gated head; otherwise what it asks of a left member that can stand there, if it can have one.
fn compound_refusal(
    g: &Grammar,
    table: TableId,
    id: MRuleId,
    head: &MprSet,
    rule: &CompoundingRuleDef,
    gated: bool,
) -> Result<Option<(FsId, MprSet)>, HeadGateRefusal> {
    if let Some(why) = compound_head_refusal(g, table, id, head, rule) {
        return Err(why);
    }
    // Applied once, the gated rule never meets its own output as a head.
    let once = gated && rule.max_apps <= 1;
    if once || rule.subrules.iter().all(head_first) {
        return Ok(None);
    }
    // An affixed left member is tested after its affixes, which can change both kinds of feature.
    if rule_takes_affixed_non_head(rule) {
        return Err(HeadGateRefusal::HeadLastTakesAffixedNonHead(id));
    }
    let required = rule.non_head_required_syn_fs;
    let restrictions = &rule.non_head_prod_restrictions_mpr;
    // Any root at all: the walk would turn down next to nothing.
    if g.fs_interner.get(required).is_empty() && restrictions.is_empty() {
        return Err(HeadGateRefusal::HeadLastUnrestrictedNonHead(id));
    }
    if rule
        .subrules
        .iter()
        .all(|sr| head_first(sr) || copies_left_member(g, table, sr))
    {
        Ok(Some((required, restrictions.clone())))
    } else {
        Err(HeadGateRefusal::HeadLastChangesLeftMember(id))
    }
}

/// Whether a compounding rule can neither give a word a feature of `features` nor, undone, change its head.
pub(super) fn compound_keeps_head(
    g: &Grammar,
    table: TableId,
    features: &MprSet,
    rule: &CompoundingRuleDef,
) -> bool {
    compound_head_refusal(g, table, MRuleId(0), features, rule).is_none()
}

fn compound_head_refusal(
    g: &Grammar,
    table: TableId,
    id: MRuleId,
    features: &MprSet,
    rule: &CompoundingRuleDef,
) -> Option<HeadGateRefusal> {
    if features.overlaps(&rule.output_prod_restrictions_mpr) {
        return Some(HeadGateRefusal::RuleGivesHeadFeature(id));
    }
    for sr in &rule.subrules {
        if features.overlaps(&sr.out_mpr) {
            return Some(HeadGateRefusal::RuleGivesHeadFeature(id));
        }
        if !copies_head(g, table, sr) {
            return Some(HeadGateRefusal::CompoundChangesHead(id));
        }
    }
    None
}

fn is_head(action: &OutputAction) -> bool {
    matches!(
        action,
        OutputAction::Copy(PartRef::Head(_)) | OutputAction::Modify(PartRef::Head(_), _)
    )
}

/// Whether the output holds every head part once, in order, unchanged and without a break.
fn copies_head(g: &Grammar, table: TableId, sr: &CompoundingSubruleDef) -> bool {
    let Some(first) = sr.rhs.iter().position(is_head) else {
        return false;
    };
    sr.rhs.iter().filter(|a| is_head(a)).count() == sr.head_lhs.len()
        && sr.head_lhs.iter().enumerate().all(|(i, part)| {
            matches!(sr.rhs.get(first + i), Some(OutputAction::Copy(PartRef::Head(at))) if *at as usize == i)
                && empty_capture_restores_nothing(g, table, part)
        })
}

/// Whether the output begins with every non-head part, once, in order, unchanged and without a break.
fn copies_left_member(g: &Grammar, table: TableId, sr: &CompoundingSubruleDef) -> bool {
    let of_non_head = |a: &&OutputAction| {
        matches!(
            a,
            OutputAction::Copy(PartRef::NonHead(_)) | OutputAction::Modify(PartRef::NonHead(_), _)
        )
    };
    !sr.non_head_lhs.is_empty()
        && sr.rhs.iter().filter(of_non_head).count() == sr.non_head_lhs.len()
        && sr.non_head_lhs.iter().enumerate().all(|(i, part)| {
            matches!(sr.rhs.get(i), Some(OutputAction::Copy(PartRef::NonHead(at))) if *at as usize == i)
                && empty_capture_restores_nothing(g, table, part)
        })
}

/// Whether nothing comes before the head in the output.
fn head_first(sr: &CompoundingSubruleDef) -> bool {
    sr.rhs.first().is_some_and(is_head)
}
