//! Applies one rewrite subrule to a bare focus with the synthesis code the parser runs.
use super::agreement::{bind_target_nodes, Bindings};
use super::deletion::Pass;
use super::dir_of;
use super::gating::Kind;
use super::mut_shape::{full_mask, MutNode, MutShape};
use super::synthesis::{apply_synthesis_site, prepare_synthesis_subrule, SynthesisSite};
use crate::bridge::{pattern_var_occurrences, VarOccur};
use pg_fst::Direction;
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::model::{Grammar, RewriteMode, RewriteRuleDef, TableId};
use pg_shape::{CdSet, NodeKind};

/// One node of a rule's focus or of its output: a segment's feature lanes or a boundary char-def.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum BlockNode {
    Segment {
        lanes: Vec<u64>,
        explicit_full: Vec<u32>,
    },
    Boundary(CharDefId),
}

/// The nodes `subrule` leaves where its focus matched `focus` (no environment or gate; an alpha lane left at its full set, or one only an environment can bind, returns as zero), or `None` when synthesis would not rewrite.
pub fn focus_outputs(
    g: &Grammar,
    table_id: TableId,
    rule: &RewriteRuleDef,
    subrule: usize,
    focus: &[BlockNode],
) -> Option<Vec<BlockNode>> {
    let table = &g.char_tables[table_id.0 as usize];
    let prepared = prepare_synthesis_subrule(g, table, rule, subrule);
    let is_boundary = |node: &BlockNode| matches!(node, BlockNode::Boundary(_));
    if prepared.kind == Kind::Epenthesis
        || focus.len() != rule.lhs.nodes.len()
        || (prepared.kind == Kind::Feature && focus.iter().any(is_boundary))
    {
        return None;
    }
    let width = pg_grammar_model::membership::width(&g.phon_features);
    let nodes: Vec<MutNode> = focus
        .iter()
        .map(|node| focus_node(table, width, node))
        .collect();
    let lhs_vars = pattern_var_occurrences(&rule.lhs);
    let bindings = bind_target_nodes(
        g,
        |k| &nodes[k],
        &lhs_vars,
        Pass::Synthesis,
        dir_of(rule) == Direction::RightToLeft,
    )?;
    let mut shape = MutShape {
        pass_marks: Vec::new(),
        pass_changed: false,
        w: width,
        nodes,
        strrep: None,
        identity: None,
    };
    let environment =
        rule.subrules[subrule].left_env.is_some() || rule.subrules[subrule].right_env.is_some();
    let focus_bound: Vec<u16> = rule_vars_bound_by(&bindings, &prepared.rhs_vars);
    let site = SynthesisSite {
        nodes: (0..focus.len()).collect(),
        subrule,
        prepared: 0,
        bindings,
    };
    let probe = rule.mode == RewriteMode::Simultaneous;
    // Only the next scan position is `None` (a right-to-left site at the start); the shape is already rewritten.
    let _ = apply_synthesis_site(g, table, rule, &mut shape, &site, &prepared, probe);
    let lanes = g.phon_features.len();
    let outputs = shape.nodes.iter().filter(|node| !node.deleted);
    Some(
        outputs
            .zip(&prepared.rhs_vars)
            .map(|(node, vars)| {
                if node.kind == NodeKind::Boundary {
                    return BlockNode::Boundary(CharDefId(node.char_def));
                }
                let mut row = node.lanes[..lanes].to_vec();
                for occ in vars {
                    if row[occ.feature] == full_mask(g, occ.feature)
                        || (environment && !focus_bound.contains(&occ.var))
                    {
                        row[occ.feature] = 0;
                    }
                }
                BlockNode::Segment {
                    lanes: row,
                    explicit_full: Vec::new(),
                }
            })
            .collect(),
    )
}

fn focus_node(table: &CharDefTable, width: usize, node: &BlockNode) -> MutNode {
    let (kind, char_def, lanes, explicit_full) = match node {
        BlockNode::Segment {
            lanes,
            explicit_full,
        } => (
            NodeKind::Segment,
            pg_shape::NO_CHAR_DEF,
            lanes.clone(),
            explicit_full.clone(),
        ),
        BlockNode::Boundary(cd) => (
            NodeKind::Boundary,
            cd.0,
            table.get(*cd).feature_lanes().to_vec(),
            Vec::new(),
        ),
    };
    let mut lanes = lanes;
    lanes.resize(width, pg_grammar_model::membership::ALL);
    MutNode {
        kind,
        char_def,
        from_input: true,
        cd_set: CdSet::Unrestricted,
        lanes,
        explicit_full,
        generated_full: Vec::new(),
        unresolved_variables: Vec::new(),
        optional: false,
        iterative: false,
        deleted: false,
        dirty: false,
        input_key: None,
        replaced_key: None,
        restored_by: 0,
        pinned: false,
    }
}

/// The output variables the focus itself binds; any other is bound by an environment, so its value is any value.
fn rule_vars_bound_by(bindings: &Bindings, rhs_vars: &[Vec<VarOccur>]) -> Vec<u16> {
    rhs_vars
        .iter()
        .flatten()
        .map(|occ| occ.var)
        .filter(|var| bindings.contains_key(var))
        .collect()
}
