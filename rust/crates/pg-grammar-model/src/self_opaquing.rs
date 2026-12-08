//! The one `RewriteSubruleDef::self_opaquing` computation, called by both `pg_grammar::load` and `pg_grammar::compile`.

use std::collections::HashSet;

use crate::chardef::CharDefTable;
use crate::featsys::{FlatIndex, PhonFeatureSystem};
use crate::model::{NaturalClass, NaturalClassKind, Pattern, PatternNode, RewriteMode};

/// C# `AnalysisRewriteRule`'s self-opaquing precheck. See `RewriteSubruleDef::self_opaquing`'s doc for the per-kind dispatch this implements.
#[allow(clippy::too_many_arguments)]
pub fn compute_self_opaquing(
    phon: &PhonFeatureSystem,
    table: &CharDefTable,
    natural_classes: &[NaturalClass],
    mode: RewriteMode,
    lhs: &Pattern,
    rhs: &Pattern,
    left_env: Option<&Pattern>,
    right_env: Option<&Pattern>,
) -> bool {
    if mode != RewriteMode::Simultaneous {
        return false;
    }
    // C# tests the equal count first (AnalysisRewriteRule.cs:47, before 78), so an empty lhs and rhs is a feature rule with no constraint, not an epenthesis.
    if lhs.nodes.len() != rhs.nodes.len() {
        // Epenthesis: unconditional whenever Simultaneous, no unifiability precheck. Narrow/Expansion: irrelevant field, this kind's analysis is always unconditionally Simultaneous+Deletion regardless of rule.mode.
        return lhs.nodes.is_empty();
    }
    // Feature: self-opaquing iff some RHS constraint is not feature-unifiable with every Segment-typed node of either environment.
    rhs.nodes.iter().any(|rhs_node| {
        let rhs_pins = pattern_node_pin_bits(phon, table, natural_classes, rhs_node);
        !env_unifiable(phon, table, natural_classes, &rhs_pins, left_env)
            || !env_unifiable(phon, table, natural_classes, &rhs_pins, right_env)
    })
}

/// `IsUnifiable(rhsConstraint, environment)`: every Segment-typed node inside `environment`'s pattern (recursing into quantifiers) must be feature-unifiable with `rhs_pins`, i.e. for every phonological feature both sides pin, their symbol-bit sets must overlap. No environment, or one with no Segment-typed nodes, is vacuously unifiable.
fn env_unifiable(
    phon: &PhonFeatureSystem,
    table: &CharDefTable,
    natural_classes: &[NaturalClass],
    rhs_pins: &[(usize, u64)],
    env: Option<&Pattern>,
) -> bool {
    let Some(env) = env else { return true };
    env_nodes_unifiable(phon, table, natural_classes, rhs_pins, &env.nodes)
}

fn env_nodes_unifiable(
    phon: &PhonFeatureSystem,
    table: &CharDefTable,
    natural_classes: &[NaturalClass],
    rhs_pins: &[(usize, u64)],
    nodes: &[PatternNode],
) -> bool {
    nodes.iter().all(|n| match n {
        PatternNode::Quantifier { children, .. } => {
            env_nodes_unifiable(phon, table, natural_classes, rhs_pins, children)
        }
        PatternNode::Context(_) | PatternNode::CharDef(_) => {
            let node_pins = pattern_node_pin_bits(phon, table, natural_classes, n);
            rhs_pins.iter().all(
                |&(f, bits)| match node_pins.iter().find(|&&(nf, _)| nf == f) {
                    Some(&(_, nbits)) => bits & nbits != 0,
                    None => true,
                },
            )
        }
        // Anchor/Segments: no phonological feature pin to violate.
        _ => true,
    })
}

/// The phonological feature pins one pattern node places on a segment, as C# `IsUnifiable` reads them off the node's feature struct. Pinned by `self_opaquing/tests.rs`.
fn pattern_node_pin_bits(
    phon: &PhonFeatureSystem,
    table: &CharDefTable,
    natural_classes: &[NaturalClass],
    node: &PatternNode,
) -> Vec<(usize, u64)> {
    let w = phon.len();
    match node {
        PatternNode::Context(sc) => {
            let alpha: HashSet<usize> = sc.vars.iter().map(|v| v.feature.0 as usize).collect();
            match &natural_classes[sc.nat_class.0 as usize].kind {
                NaturalClassKind::Feature(pairs) => pairs
                    .iter()
                    .filter(|(f, _)| !alpha.contains(&(f.0 as usize)))
                    .map(|(f, b)| (f.0 as usize, b.0))
                    .collect(),
                NaturalClassKind::Segments(segs) => (0..w)
                    .filter_map(|f| {
                        let bits = segs
                            .iter()
                            .fold(0u64, |acc, cd| acc | table.get(*cd).feature_lanes()[f]);
                        (bits != phon.mask(FlatIndex(f as u32))).then_some((f, bits))
                    })
                    .collect(),
            }
        }
        PatternNode::CharDef(cd) => {
            let lanes = table.get(*cd).feature_lanes();
            (0..w)
                .filter(|&f| lanes[f] != phon.mask(FlatIndex(f as u32)))
                .map(|f| (f, lanes[f]))
                .collect()
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
