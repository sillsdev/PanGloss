//! The condition a whole grammar must meet before a deletion is undone in fewer places: the shapes for which every reading found without the restriction is still found with it.
//!
//! Undoing a rule of the three kinds below only adds to what a shape accepts, or changes one sound that the rest of the rule does not depend on. Affixes and compounds need no condition here: a candidate they leave is dropped only when one that stays covers it (`morph::duplicates`).
use super::deletion_tail::TailOff;
use super::mut_shape::segment_class_members;
use crate::cache::owning_table_for_prule;
use pg_grammar_model::chardef::{CharDefKind, CharDefTable};
use pg_grammar_model::model::{
    Grammar, PRuleId, Pattern, PatternNode, PhonRuleDef, RewriteMode, RewriteRuleDef,
};

/// Every phonological rule that does not meet the condition. A grammar with phonological features never meets it and is not asked here.
pub(super) fn unproved_rules(g: &Grammar) -> Vec<(String, TailOff)> {
    let mut found = Vec::new();
    for (i, rule) in g.prules.iter().enumerate() {
        let Some(table) = owning_table_for_prule(g, PRuleId(i as u32)) else {
            continue;
        };
        let (name, why) = match rule {
            PhonRuleDef::Metathesis(r) => (&r.name, TailOff::Metathesis),
            PhonRuleDef::Rewrite(r) if proved_kind(g, &g.char_tables[table.0 as usize], r) => {
                continue
            }
            PhonRuleDef::Rewrite(r) => (&r.name, TailOff::ShapeNotProved),
        };
        found.push((name.clone().unwrap_or_else(|| format!("rule {i}")), why));
    }
    found
}

/// Whether a rule changes one sound; or turns several, no two sites of which can share a sound, into one; or inserts one sound at every place at once.
fn proved_kind(g: &Grammar, table: &CharDefTable, rule: &RewriteRuleDef) -> bool {
    let all_make_one = || {
        rule.subrules
            .iter()
            .all(|sr| sounds(table, &sr.rhs) == Some(1))
    };
    match sounds(table, &rule.lhs) {
        Some(0) => rule.mode == RewriteMode::Simultaneous && all_make_one(),
        Some(1) => rule
            .subrules
            .iter()
            .all(|sr| sounds(table, &sr.rhs).is_some()),
        Some(_) => all_make_one() && !can_overlap(g, table, &rule.lhs),
        None => false,
    }
}

/// How many sounds a pattern of nothing but single sounds holds.
fn sounds(table: &CharDefTable, pattern: &Pattern) -> Option<usize> {
    pattern
        .nodes
        .iter()
        .all(|n| match n {
            PatternNode::Context(_) => true,
            PatternNode::CharDef(cd) => table.get(*cd).kind() == CharDefKind::Segment,
            _ => false,
        })
        .then_some(pattern.nodes.len())
}

/// Whether two places where the target stands can share a sound.
fn can_overlap(g: &Grammar, table: &CharDefTable, target: &Pattern) -> bool {
    let nodes = &target.nodes;
    (1..nodes.len()).any(|shift| {
        nodes[shift..]
            .iter()
            .zip(nodes)
            .all(|(a, b)| share_a_sound(g, table, a, b))
    })
}

/// Without features a rule tells sounds apart by spelling, so a class of features stands for every sound.
fn share_a_sound(g: &Grammar, table: &CharDefTable, a: &PatternNode, b: &PatternNode) -> bool {
    let holds = |node: &PatternNode, id| match node {
        PatternNode::CharDef(cd) => *cd == id,
        _ => segment_class_members(g, node).is_none_or(|listed| listed.contains(&id)),
    };
    table
        .iter()
        .any(|(id, cd)| cd.kind() == CharDefKind::Segment && holds(a, id) && holds(b, id))
}
