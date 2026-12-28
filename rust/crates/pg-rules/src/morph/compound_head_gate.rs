//! Which compounding rules may drop a split whose head no root can start (#1812), decided from the grammar alone.
//!
//! The head root of a word C# accepts must have one of the rule's head features and, under the conditions here, still match the left edge of the head shape the split leaves.

use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, MprSet,
    OutputAction, PartRef, StratumId, TableId,
};

use super::analysis_affix::build_analysis_lhs_for;
use super::merge_captures::{copies_whole_input, empty_capture_restores_nothing};

/// The head features a root must have one of for `rule`'s split in `stratum` to lead to a word, or `None` when the grammar lets the head get there some other way, or lets its root move off the head's left edge.
pub fn head_gate(g: &Grammar, stratum: StratumId, rule: MRuleId) -> Option<MprSet> {
    let MorphRuleDef::Compounding(def) = &g.mrules[rule.0 as usize] else {
        return None;
    };
    let head = &def.head_prod_restrictions_mpr;
    if head.is_empty() {
        return None;
    }
    let below = &g.strata[..=stratum.0 as usize];
    let table = g.strata[stratum.0 as usize].table;
    // An earlier stratum's phonology is undone after the split, and can change the head's left edge.
    let phonology = below[..stratum.0 as usize]
        .iter()
        .any(|s| !s.prules.is_empty());
    if phonology || below.iter().any(|s| s.table != table) {
        return None;
    }
    for sd in below {
        let slots = sd.templates.iter().flat_map(|t| {
            let slots = g.templates[t.0 as usize].slots.iter();
            slots.flat_map(|slot| slot.rules.iter())
        });
        for &id in sd.mrules.iter().chain(slots) {
            let keeps = match &g.mrules[id.0 as usize] {
                MorphRuleDef::Compounding(other) => {
                    compound_keeps(g, table, head, other, id == rule)
                }
                affix => affix_keeps(g, table, head, affix),
            };
            if !keeps {
                return None;
            }
        }
    }
    Some(head.clone())
}

/// Whether an affix rule can neither give a word a head feature nor, undone, change anything left of or inside the stem.
fn affix_keeps(g: &Grammar, table: TableId, head: &MprSet, rule: &MorphRuleDef) -> bool {
    let allomorphs = match rule {
        MorphRuleDef::AffixProcess(def) => &def.allomorphs,
        MorphRuleDef::Realizational(def) => &def.allomorphs,
        MorphRuleDef::Compounding(_) => return false,
    };
    allomorphs.iter().all(|allo| {
        if head.overlaps(&allo.out_mpr) {
            return false;
        }
        // An allomorph whose pattern does not compile is never undone.
        let Ok(lhs) = build_analysis_lhs_for(g, table, allo) else {
            return true;
        };
        let material = lhs.inserted_material();
        material.pre == 0 && copies_whole_input(g, table, &allo.lhs, &allo.rhs)
    })
}

/// Whether a compounding rule gives no head feature, copies its head unchanged, and cannot put a member left of the root of the head the gated rule looks for.
fn compound_keeps(
    g: &Grammar,
    table: TableId,
    head: &MprSet,
    rule: &CompoundingRuleDef,
    gated: bool,
) -> bool {
    // Applied once, the gated rule never meets its own output as a head.
    let once = gated && rule.max_apps <= 1;
    !head.overlaps(&rule.output_prod_restrictions_mpr)
        && rule.subrules.iter().all(|sr| {
            !head.overlaps(&sr.out_mpr) && copies_head(g, table, sr) && (once || head_first(sr))
        })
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

/// Whether nothing comes before the head in the output.
fn head_first(sr: &CompoundingSubruleDef) -> bool {
    sr.rhs.first().is_some_and(is_head)
}
