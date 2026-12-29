//! Which compounding rules may drop a split whose head no root can start (#1812, #1874), decided from the grammar alone.
//!
//! Under the conditions here, the head shape a split leaves in a word C# accepts starts with a root: the head root, which must have one of the rule's head features, or the left member of a head-last rule, which must fit that rule's restrictions on it.

use pg_featstruct::{FeatureStruct, FsId};
use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, MprSet,
    OutputAction, PartRef, StratumDef, StratumId, TableId,
};

use super::affixed_filter::root_fits;
use super::affixed_non_head::rule_takes_affixed_non_head;
use super::analysis_affix::build_analysis_lhs_for;
use super::merge_captures::{copies_whole_input, empty_capture_restores_nothing};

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

/// The roots one of which must start the head `rule`'s split in `stratum` leaves for it to lead to a word, or `None` when the grammar lets something else stand there, or lets the head get its feature some other way.
pub fn head_gate(g: &Grammar, stratum: StratumId, rule: MRuleId) -> Option<EdgeRoots> {
    let MorphRuleDef::Compounding(def) = &g.mrules[rule.0 as usize] else {
        return None;
    };
    let head = &def.head_prod_restrictions_mpr;
    if head.is_empty() {
        return None;
    }
    let table = plain_below(g, stratum)?;
    let mut left = Vec::new();
    for sd in &g.strata[..=stratum.0 as usize] {
        for id in stratum_rules(g, sd) {
            match &g.mrules[id.0 as usize] {
                MorphRuleDef::Compounding(other) => {
                    if let Some(asked) = compound_keeps(g, table, head, other, id == rule)? {
                        if !left.contains(&asked) {
                            left.push(asked);
                        }
                    }
                }
                affix => {
                    if !affix_keeps(g, table, head, affix, true) {
                        return None;
                    }
                }
            }
        }
    }
    Some(EdgeRoots {
        head: head.clone(),
        left,
    })
}

/// The one table of `stratum` and the strata before it, or `None` when they differ in table or an earlier one has phonology, which is undone later and can change the shape.
pub(super) fn plain_below(g: &Grammar, stratum: StratumId) -> Option<TableId> {
    let below = &g.strata[..=stratum.0 as usize];
    let table = g.strata[stratum.0 as usize].table;
    let phonology = below[..stratum.0 as usize]
        .iter()
        .any(|s| !s.prules.is_empty());
    (!phonology && below.iter().all(|s| s.table == table)).then_some(table)
}

/// Every rule a stratum can apply: its own and those in its templates' slots.
pub(super) fn stratum_rules<'g>(
    g: &'g Grammar,
    sd: &'g StratumDef,
) -> impl Iterator<Item = MRuleId> + 'g {
    let slots = sd.templates.iter().flat_map(|t| {
        let slots = g.templates[t.0 as usize].slots.iter();
        slots.flat_map(|slot| slot.rules.iter())
    });
    sd.mrules.iter().chain(slots).copied()
}

/// Whether an affix rule can neither give a word a feature of `features` nor, undone, change anything inside the stem, or with `stem_at_start` put anything left of it.
pub(super) fn affix_keeps(
    g: &Grammar,
    table: TableId,
    features: &MprSet,
    rule: &MorphRuleDef,
    stem_at_start: bool,
) -> bool {
    let allomorphs = match rule {
        MorphRuleDef::AffixProcess(def) => &def.allomorphs,
        MorphRuleDef::Realizational(def) => &def.allomorphs,
        MorphRuleDef::Compounding(_) => return false,
    };
    allomorphs.iter().all(|allo| {
        if features.overlaps(&allo.out_mpr) {
            return false;
        }
        // An allomorph whose pattern does not compile is never undone.
        let Ok(lhs) = build_analysis_lhs_for(g, table, allo) else {
            return true;
        };
        let material = lhs.inserted_material();
        (!stem_at_start || material.pre == 0) && copies_whole_input(g, table, &allo.lhs, &allo.rhs)
    })
}

/// `None` when `rule` gives a head feature, changes its head, or can put anything but an unchanged bare root of a restricted kind left of the gated head; otherwise what it asks of a left member that can stand there, if it can have one.
fn compound_keeps(
    g: &Grammar,
    table: TableId,
    head: &MprSet,
    rule: &CompoundingRuleDef,
    gated: bool,
) -> Option<Option<(FsId, MprSet)>> {
    if !compound_keeps_head(g, table, head, rule) {
        return None;
    }
    // Applied once, the gated rule never meets its own output as a head.
    let once = gated && rule.max_apps <= 1;
    if once || rule.subrules.iter().all(head_first) {
        return Some(None);
    }
    // An affixed left member is tested after its affixes, which can change both kinds of feature.
    if rule_takes_affixed_non_head(rule) {
        return None;
    }
    let required = rule.non_head_required_syn_fs;
    let restrictions = &rule.non_head_prod_restrictions_mpr;
    // Any root at all: the walk would turn down next to nothing.
    if g.fs_interner.get(required).is_empty() && restrictions.is_empty() {
        return None;
    }
    rule.subrules
        .iter()
        .all(|sr| head_first(sr) || copies_left_member(g, table, sr))
        .then(|| Some((required, restrictions.clone())))
}

/// Whether a compounding rule can neither give a word a feature of `features` nor, undone, change its head.
pub(super) fn compound_keeps_head(
    g: &Grammar,
    table: TableId,
    features: &MprSet,
    rule: &CompoundingRuleDef,
) -> bool {
    !features.overlaps(&rule.output_prod_restrictions_mpr)
        && rule
            .subrules
            .iter()
            .all(|sr| !features.overlaps(&sr.out_mpr) && copies_head(g, table, sr))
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
