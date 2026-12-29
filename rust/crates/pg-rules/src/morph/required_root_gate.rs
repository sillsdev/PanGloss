//! Which affix rules that take nothing off a word may be refused when no root can give the features they require (#1820), decided from the grammar alone.
//!
//! A word built with such a rule needs a root that already has those features: no rule here gives them. Under the conditions here every shape left by further unapplication is a part of the shape the stratum's phonology leaves, so that root can be matched somewhere inside it.

use pg_grammar_model::model::{
    AffixProcessRuleDef, Grammar, MRuleId, MorphRuleDef, MprSet, OutputAction, StratumId, TableId,
};

use super::compound_head_gate::{affix_keeps, compound_keeps_head, plain_below, stratum_rules};

/// The affix rules of `stratum` that may be refused, each with the feature sets its allomorphs require: the rule is refused when no root passing any of them can be in the shape.
pub fn required_root_rules(g: &Grammar, stratum: StratumId) -> Vec<(MRuleId, Vec<MprSet>)> {
    let sd = &g.strata[stratum.0 as usize];
    let candidates: Vec<(MRuleId, &AffixProcessRuleDef)> = stratum_rules(g, sd)
        .filter_map(|id| match &g.mrules[id.0 as usize] {
            MorphRuleDef::AffixProcess(def) if needs_features(def) && takes_nothing(def) => {
                Some((id, def))
            }
            _ => None,
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let Some(table) = plain_below(g, stratum) else {
        return Vec::new();
    };
    let Some(given) = given_features(g, table, stratum) else {
        return Vec::new();
    };
    let mut out: Vec<(MRuleId, Vec<MprSet>)> = Vec::new();
    for (id, def) in candidates {
        let sets: Vec<MprSet> = def
            .allomorphs
            .iter()
            .map(|a| a.required_mpr.clone())
            .collect();
        if sets.iter().all(|set| !set.overlaps(&given)) && out.iter().all(|(known, _)| *known != id)
        {
            out.push((id, sets));
        }
    }
    out
}

fn needs_features(def: &AffixProcessRuleDef) -> bool {
    !def.allomorphs.is_empty() && def.allomorphs.iter().all(|a| !a.required_mpr.is_empty())
}

/// Whether no allomorph puts a segment on the word: the null affixes, boundary markers included.
fn takes_nothing(def: &AffixProcessRuleDef) -> bool {
    def.allomorphs.iter().all(|allo| {
        allo.rhs.iter().all(|action| match action {
            OutputAction::Copy(_) => true,
            OutputAction::InsertSegments { shape, .. } => shape
                .shape
                .interior()
                .all(|(_, kind, _, _)| kind != pg_shape::NodeKind::Segment),
            OutputAction::Modify(..) | OutputAction::InsertContext(_) => false,
        })
    })
}

/// Every feature a rule of `stratum` or an earlier one can give a word, or `None` when one of them can do more than take material off, or a root can be swapped for a relative.
fn given_features(g: &Grammar, table: TableId, stratum: StratumId) -> Option<MprSet> {
    let below = &g.strata[..=stratum.0 as usize];
    let family = below
        .iter()
        .flat_map(|s| s.entries.iter())
        .any(|e| g.entries[e.0 as usize].family.is_some());
    if family {
        return None;
    }
    // Asked of no feature, the helpers answer only for the shape.
    let none = MprSet::EMPTY;
    let mut given = MprSet::EMPTY;
    for sd in below {
        for id in stratum_rules(g, sd) {
            let rule = &g.mrules[id.0 as usize];
            match rule {
                MorphRuleDef::Compounding(def) => {
                    if !compound_keeps_head(g, table, &none, def) {
                        return None;
                    }
                    given = given.union(&def.output_prod_restrictions_mpr);
                    for sr in &def.subrules {
                        given = given.union(&sr.out_mpr);
                    }
                }
                MorphRuleDef::AffixProcess(def) => {
                    if !affix_keeps(g, table, &none, rule, false) {
                        return None;
                    }
                    for allo in &def.allomorphs {
                        given = given.union(&allo.out_mpr);
                    }
                }
                MorphRuleDef::Realizational(def) => {
                    if !affix_keeps(g, table, &none, rule, false) {
                        return None;
                    }
                    for allo in &def.allomorphs {
                        given = given.union(&allo.out_mpr);
                    }
                }
            }
        }
    }
    Some(given)
}
