//! Block relation: the proposing fallback for focus shapes the per-site construction refuses.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::meter::Meter;
use foma::{options::FomaOptions, types::Fsm};
use pg_grammar::{
    chardef::{CharDefId, CharDefKind},
    featsys::TYPE_SEGMENT_BITS,
    model::{Grammar, PatternNode, RewriteMode, RewriteRuleDef, TableId},
};
use pg_rules::rewrite::{focus_outputs, BlockNode};

use super::intermediate::modified_row;
use super::IntermediateBundles;
use crate::replace::{chardef_token, has_quantified_target, PhonologyLoweringError, SegAlphabet};

/// Resource containment: focus tuples enumerated per rule before the any-value widening is used.
pub(crate) const MAX_TUPLES: usize = 65536;

/// One focus occurrence and what synthesis leaves in its place; `None` is any boundary.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ExactBlock {
    focus: Vec<Option<CharDefId>>,
    output: Vec<CharDefId>,
}

/// How a block rule's rows and relation are produced.
#[derive(Debug)]
pub(crate) enum BlockPlan {
    /// Every focus tuple was run through synthesis; `tuples` is how many were tried.
    Exact {
        blocks: Vec<ExactBlock>,
        tuples: usize,
    },
    /// Too many tuples: positions are independent and alpha output lanes are any value.
    Widened,
}

fn is_simple_nodes(nodes: &[PatternNode]) -> bool {
    nodes
        .iter()
        .all(|node| matches!(node, PatternNode::CharDef(_) | PatternNode::Context(_)))
}

/// Whether `rule` is a same-length simultaneous multi-token rule with simple nodes and no boundary-creating replacement on an all-segment focus.
pub(crate) fn is_same_length_simultaneous_shape(g: &Grammar, rule: &RewriteRuleDef) -> bool {
    if rule.mode != RewriteMode::Simultaneous
        || rule.lhs.nodes.len() < 2
        || rule.subrules.is_empty()
        || has_quantified_target(rule)
        || !is_simple_nodes(&rule.lhs.nodes)
        || rule.subrules.iter().any(|subrule| {
            subrule.rhs.nodes.len() != rule.lhs.nodes.len() || !is_simple_nodes(&subrule.rhs.nodes)
        })
    {
        return false;
    }
    let Some(table_id) = crate::replace::owning_table_id(g, rule) else {
        return false;
    };
    let table = &g.char_tables[table_id.0 as usize];
    let is_boundary = |node: &PatternNode| matches!(node, PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary);
    rule.lhs.nodes.iter().any(is_boundary)
        || !rule
            .subrules
            .iter()
            .any(|subrule| subrule.rhs.nodes.iter().any(is_boundary))
}

/// Whether `rule` has a multi-token focus the site construction does not take: an iterative one, a non-overlapping simultaneous one, or a same-length overlapping simultaneous one.
pub(crate) fn is_block_rule(g: &Grammar, rule: &RewriteRuleDef) -> bool {
    let focus_shape = match rule.mode {
        RewriteMode::Iterative => rule.lhs.nodes.len() >= 2,
        RewriteMode::Simultaneous => {
            rule.lhs.nodes.len() >= 2
                && (!focus_may_self_overlap(g, rule) || is_same_length_simultaneous_shape(g, rule))
        }
    };
    focus_shape
        && !rule.subrules.is_empty()
        && !has_quantified_target(rule)
        && is_simple_nodes(&rule.lhs.nodes)
        && rule
            .subrules
            .iter()
            .all(|subrule| is_simple_nodes(&subrule.rhs.nodes))
}

/// Whether two sites of the focus may share a segment at a different offset, which HC then rewrites in sequence on the unchanged string; any node it cannot decide counts as sharing.
pub(crate) fn focus_may_self_overlap(g: &Grammar, rule: &RewriteRuleDef) -> bool {
    let nodes = &rule.lhs.nodes;
    let Some(table_id) = crate::replace::owning_table_id(g, rule) else {
        return true;
    };
    let table = &g.char_tables[table_id.0 as usize];
    let created = created_unset_lanes(g, table);
    let may_share = |a: &PatternNode, b: &PatternNode| nodes_may_share(g, table, &created, a, b);
    (1..nodes.len())
        .any(|shift| (0..nodes.len() - shift).all(|i| may_share(&nodes[i], &nodes[i + shift])))
}

/// Lanes a rule can leave unset on a segment it creates: a class written where a rule inserts, narrows or expands, and an affix process that inserts a class. A later rule's node matches such a segment on either value of the lane, like a table segment that leaves it unset.
fn created_unset_lanes(g: &Grammar, table: &pg_grammar::chardef::CharDefTable) -> Vec<bool> {
    use pg_grammar::model::{MorphRuleDef, OutputAction, PhonRuleDef};
    let mut created = vec![false; g.phon_features.len()];
    let mut mark = |sc: &pg_grammar::model::SimpleContext| {
        let node = PatternNode::Context(sc.clone());
        let lanes = pg_rules::rewrite::mut_shape::node_full_lanes(g, table, &node);
        for (f, lane) in lanes.iter().enumerate() {
            if f < created.len()
                && *lane
                    == g.phon_features
                        .mask(pg_grammar::featsys::FlatIndex(f as u32))
            {
                created[f] = true;
            }
        }
    };
    for prule in &g.prules {
        let PhonRuleDef::Rewrite(rule) = prule else {
            continue;
        };
        for subrule in &rule.subrules {
            // A one-for-one rule modifies the matched segment, which keeps the lanes the class leaves alone.
            if subrule.rhs.nodes.len() == rule.lhs.nodes.len() {
                continue;
            }
            for node in &subrule.rhs.nodes {
                if let PatternNode::Context(sc) = node {
                    mark(sc);
                }
            }
        }
    }
    let mut actions = |rhs: &[OutputAction]| {
        for action in rhs {
            if let OutputAction::InsertContext(sc) = action {
                mark(sc);
            }
        }
    };
    for mrule in &g.mrules {
        match mrule {
            MorphRuleDef::AffixProcess(rule) => {
                rule.allomorphs.iter().for_each(|a| actions(&a.rhs))
            }
            MorphRuleDef::Compounding(rule) => rule.subrules.iter().for_each(|s| actions(&s.rhs)),
            MorphRuleDef::Realizational(rule) => {
                rule.allomorphs.iter().for_each(|a| actions(&a.rhs))
            }
        }
    }
    created
}

/// Whether one segment may satisfy both nodes: by spelling when the grammar has no phonological features, else by compatible feature lanes.
fn nodes_may_share(
    g: &Grammar,
    table: &pg_grammar::chardef::CharDefTable,
    created: &[bool],
    a: &PatternNode,
    b: &PatternNode,
) -> bool {
    let boundary = |n: &PatternNode| matches!(n, PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary);
    // A segment class may list a boundary member, so a class beside a boundary may share.
    let class_has_boundary = |n: &PatternNode| match n {
        PatternNode::Context(c) => match &g.natural_classes[c.nat_class.0 as usize].kind {
            pg_grammar::model::NaturalClassKind::Segments(m)
            | pg_grammar::model::NaturalClassKind::SharedFeatures { listed: m, .. } => m
                .iter()
                .any(|id| table.get(*id).kind() == CharDefKind::Boundary),
            pg_grammar::model::NaturalClassKind::Feature(_) => false,
        },
        _ => false,
    };
    if class_has_boundary(a) || class_has_boundary(b) {
        return true;
    }
    if boundary(a) || boundary(b) {
        return boundary(a) && boundary(b);
    }
    if g.phon_features.is_empty() {
        let spellings = |n: &PatternNode| -> Option<HashSet<String>> {
            let members: Vec<CharDefId> = match n {
                PatternNode::CharDef(id) => vec![*id],
                PatternNode::Context(c) => match &g.natural_classes[c.nat_class.0 as usize].kind {
                    pg_grammar::model::NaturalClassKind::Segments(m) => m.clone(),
                    pg_grammar::model::NaturalClassKind::SharedFeatures { .. } => return None,
                    pg_grammar::model::NaturalClassKind::Feature(_) => return None,
                },
                _ => return None,
            };
            Some(
                members
                    .iter()
                    .flat_map(|id| table.get(*id).representations_nfd().iter().cloned())
                    .collect(),
            )
        };
        return match (spellings(a), spellings(b)) {
            (Some(x), Some(y)) => x.intersection(&y).next().is_some(),
            _ => true,
        };
    }
    let lanes = |n: &PatternNode| {
        let mut lanes = pg_rules::rewrite::mut_shape::node_full_lanes(g, table, n);
        if let PatternNode::Context(context) = n {
            for var in &context.vars {
                lanes[var.feature.0 as usize] = g.phon_features.mask(var.feature);
            }
        }
        lanes
    };
    let (lanes_a, lanes_b) = (lanes(a), lanes(b));
    // HC matches by unification: a segment that leaves a feature unset (or authors every value) matches either value, so a lane also lets the nodes share when some segment that both nodes match is unconstrained on it. An authored segment counts as before. A provisional letter counts only where the parser's own class-membership lane admits it (`CharDef::membership_bits`, ADR 0008): it never satisfies a class that requires a feature value, so it cannot rescue one. C# agrees with that membership even with AcceptUnspecifiedGraphemes set: it adds undeclared letters featureless, outside every natural class (HCLoader.cs:2764-2772).
    let membership = g.phon_features.len();
    let admits = |lanes: &[u64], def: &pg_grammar::chardef::CharDef| {
        !def.is_provisional()
            || lanes
                .get(membership)
                .is_none_or(|bits| bits & def.membership_bits() != 0)
    };
    let unconstrained = |f: usize| {
        created.get(f) == Some(&true) || {
            let full = g
                .phon_features
                .mask(pg_grammar::featsys::FlatIndex(f as u32));
            table.iter().any(|(_, def)| {
                def.kind() == CharDefKind::Segment
                    && def.feature_lanes().get(f) == Some(&full)
                    && admits(&lanes_a, def)
                    && admits(&lanes_b, def)
            })
        }
    };
    lanes_a
        .iter()
        .zip(lanes_b.iter())
        .enumerate()
        .all(|(f, (x, y))| *x == 0 || *y == 0 || x & y != 0 || unconstrained(f))
}

/// Whether the site construction's one-node focus can be limited to the rows synthesis makes of each focus row.
pub(crate) fn is_pair_rule(g: &Grammar, rule: &RewriteRuleDef) -> bool {
    let Some(table_id) = crate::replace::owning_table_id(g, rule) else {
        return false;
    };
    let table = &g.char_tables[table_id.0 as usize];
    let focus_is_segment = match rule.lhs.nodes.as_slice() {
        [PatternNode::Context(_)] => true,
        [PatternNode::CharDef(id)] => table.get(*id).kind() != CharDefKind::Boundary,
        _ => false,
    };
    focus_is_segment
        && !is_block_rule(g, rule)
        && !rule.subrules.is_empty()
        && !has_quantified_target(rule)
        && rule.subrules.iter().all(|subrule| {
            subrule.rhs.nodes.len() <= 1
                && subrule
                    .rhs
                    .nodes
                    .iter()
                    .all(|node| matches!(node, PatternNode::CharDef(_) | PatternNode::Context(_)))
        })
}

/// Identity on every token plus each focus row to its own images; `None` unless the rule is a pair rule whose pairs are known.
pub(crate) fn pair_filter(
    meter: &Meter,
    opts: &FomaOptions,
    g: &Grammar,
    bundles: &IntermediateBundles,
    rule: &RewriteRuleDef,
) -> Result<Option<Fsm>, PhonologyLoweringError> {
    if !is_pair_rule(g, rule) {
        return Ok(None);
    }
    let token = |id: CharDefId| chardef_token(id);
    let mut pairs: Vec<(CharDefId, Option<CharDefId>)> = Vec::new();
    if g.phon_features.is_empty() {
        // Without features synthesis relates the focus spellings to the replacement spellings.
        let Some(from) = rule
            .lhs
            .nodes
            .first()
            .and_then(|node| bundles.node_members(g, node))
        else {
            return Ok(None);
        };
        for subrule in &rule.subrules {
            let to: Vec<Option<CharDefId>> = match subrule.rhs.nodes.first() {
                None => vec![None],
                Some(node) => match bundles.node_members(g, node) {
                    Some(members) => members.into_iter().map(Some).collect(),
                    None => return Ok(None),
                },
            };
            for from in &from {
                pairs.extend(to.iter().map(|to| (*from, *to)));
            }
        }
    } else if let Some(BlockPlan::Exact { blocks, .. }) = bundles.blocks.get(&rule.xml_id) {
        for block in blocks {
            if let Some(Some(from)) = block.focus.first() {
                pairs.push((*from, block.output.first().copied()));
            }
        }
    } else if let Some(BlockPlan::Widened) = bundles.blocks.get(&rule.xml_id) {
        // No focus tuple was synthesised, so each row's images come from the feature updates that closed the rows.
        let Some(images) = bundles.focus_images(g, rule)? else {
            return Ok(None);
        };
        pairs = images;
    } else {
        return Ok(None);
    }
    let (attested, private) = bundles.row_ids();
    let mut alternatives: Vec<String> = attested
        .iter()
        .chain(&private)
        .chain(&bundles.boundary_ids(g))
        .map(|id| token(*id).to_string())
        .collect();
    let mut seen = HashSet::new();
    for (from, to) in pairs {
        if to == Some(from) || !seen.insert((from, to)) {
            continue;
        }
        alternatives.push(match to {
            Some(to) => format!("{}:{}", token(from), token(to)),
            None => format!("{}:0", token(from)),
        });
    }
    meter
        .regex(opts, &format!("[{}]*", alternatives.join(" | ")))?
        .map(Some)
        .ok_or_else(|| PhonologyLoweringError::UnsupportedRewrite(rule.xml_id.clone()))
}

/// Interns the rows `rule`'s focus tuples produce, to a fixpoint; `Widened` leaves the generic update to the caller; with `widen_variables` a rule that declares an alpha variable gets it.
pub(super) fn close_rule(
    bundles: &mut IntermediateBundles,
    g: &Grammar,
    table_id: TableId,
    rule: &RewriteRuleDef,
    widen_variables: bool,
) -> Result<BlockPlan, PhonologyLoweringError> {
    // Overlapping simultaneous rules cannot use single-site exact blocks; fall back to closure updates.
    if rule.mode == RewriteMode::Simultaneous && focus_may_self_overlap(g, rule) {
        return Ok(BlockPlan::Widened);
    }
    // Without features a row cannot tell segments apart, so tuples carry no exact outputs.
    if g.phon_features.is_empty() {
        return Ok(BlockPlan::Widened);
    }
    // The joint closure holds "any value" rows, which synthesis reads as a concrete empty value; a variable's lane then yields no exact block.
    if widen_variables && !rule.vars.vars.is_empty() {
        return Ok(BlockPlan::Widened);
    }
    let table = &g.char_tables[table_id.0 as usize];
    let type_lane = g.phon_features.type_flat().0 as usize;
    let boundaries = bundles.boundary_ids(g);
    let (mut blocks, mut seen) = (Vec::new(), HashSet::new());
    let (mut done, mut tuples) = (0, 0);
    loop {
        let limit = bundles.rows.len();
        let slots: Vec<Vec<Option<usize>>> = rule
            .lhs
            .nodes
            .iter()
            .map(|node| match node {
                PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary => {
                    boundaries.first().map(|_| None).into_iter().collect()
                }
                _ => bundles
                    .member_rows(g, table, node, limit)
                    .into_iter()
                    .map(Some)
                    .collect(),
            })
            .collect();
        let product = slots
            .iter()
            .try_fold(1usize, |product, slot| product.checked_mul(slot.len()));
        if product.is_none_or(|product| product > MAX_TUPLES) {
            return Ok(BlockPlan::Widened);
        }
        let mut choice = vec![0usize; slots.len()];
        while !slots.iter().any(Vec::is_empty) {
            let tuple: Vec<Option<usize>> = choice
                .iter()
                .zip(&slots)
                .map(|(&i, slot)| slot[i])
                .collect();
            if tuple.iter().any(|row| row.is_some_and(|row| row >= done)) || done == 0 {
                tuples += 1;
                let focus: Vec<BlockNode> = tuple
                    .iter()
                    .map(|row| match row {
                        Some(row) => {
                            let (id, lanes) = &bundles.rows[*row];
                            let attested = (id.0 as usize) < table.len();
                            BlockNode::Segment {
                                lanes: lanes.clone(),
                                explicit_full: if attested {
                                    table.get(*id).explicit_full_features().to_vec()
                                } else {
                                    Vec::new()
                                },
                            }
                        }
                        None => BlockNode::Boundary(boundaries[0]),
                    })
                    .collect();
                for subrule in 0..rule.subrules.len() {
                    let Some(out) = focus_outputs(g, table_id, rule, subrule, &focus) else {
                        continue;
                    };
                    let mut output = Vec::with_capacity(out.len());
                    let subrule_may_be_empty =
                        super::intermediate::subrule_has_negated_var(rule, &rule.subrules[subrule])
                            || rule.subrules[subrule].rhs.nodes.iter().any(|node| {
                                // `PatternNode::CharDef` carries no alpha vars or `NaturalClassKind::Segments`.
                                matches!(node, PatternNode::Context(context) if super::intermediate::context_may_be_empty(
                                    g,
                                    table,
                                    context,
                                    &pg_rules::rewrite::mut_shape::node_pins(g, table, node),
                                    g.phon_features.len(),
                                    type_lane,
                                ))
                            });
                    let focus_ids: Vec<CharDefId> = tuple
                        .iter()
                        .flatten()
                        .map(|&row| bundles.rows[row].0)
                        .collect();
                    for node in out {
                        output.push(match node {
                            BlockNode::Boundary(id) => id,
                            BlockNode::Segment { mut lanes, .. } => {
                                lanes[type_lane] = TYPE_SEGMENT_BITS;
                                let empty = subrule_may_be_empty && lanes.contains(&0);
                                bundles.intern_derived_from(
                                    &focus_ids,
                                    lanes,
                                    &rule.xml_id,
                                    empty,
                                )?
                            }
                        });
                    }
                    let focus = tuple
                        .iter()
                        .map(|row| row.map(|row| bundles.rows[row].0))
                        .collect();
                    let block = ExactBlock { focus, output };
                    if seen.insert(block.clone()) {
                        blocks.push(block);
                    }
                }
            }
            let Some(position) = (0..choice.len())
                .rev()
                .find(|&position| choice[position] + 1 < slots[position].len())
            else {
                break;
            };
            choice[position] += 1;
            choice[position + 1..].fill(0);
        }
        done = limit;
        if bundles.rows.len() == limit {
            return Ok(BlockPlan::Exact { blocks, tuples });
        }
    }
}

/// The relation `[ ? | block ]*`, and how many blocks it holds.
pub(crate) fn compile_block(
    meter: &Meter,
    opts: &FomaOptions,
    g: &Grammar,
    bundles: &IntermediateBundles,
    rule: &RewriteRuleDef,
) -> Result<(Fsm, usize), PhonologyLoweringError> {
    let unsupported = || PhonologyLoweringError::UnsupportedRewrite(rule.xml_id.clone());
    let table = &g.char_tables[bundles.table.0 as usize];
    let alphabet = SegAlphabet::new(table);
    let union = |ids: &[CharDefId]| {
        let tokens: Vec<String> = ids
            .iter()
            .map(|id| alphabet.token(*id).to_string())
            .collect();
        format!("[{}]", tokens.join(" | "))
    };
    let boundaries = bundles.boundary_ids(g);
    // Boundaries are transparent between consecutive focus nodes.
    let skip = if boundaries.is_empty() {
        None
    } else {
        Some(format!("{}*", union(&boundaries)))
    };
    if rule.mode == RewriteMode::Simultaneous && focus_may_self_overlap(g, rule) {
        return compile_overlapping_simultaneous(
            meter,
            opts,
            g,
            bundles,
            rule,
            skip.as_deref(),
            &union,
        );
    }
    let plan = bundles.blocks.get(&rule.xml_id).ok_or_else(unsupported)?;
    let (alternatives, count) = match plan {
        BlockPlan::Exact { blocks, .. } => {
            let entries: Vec<Vec<String>> = blocks
                .iter()
                .map(|block| exact_entry(block, &alphabet, &boundaries, skip.as_deref(), &union))
                .collect();
            let refs: Vec<&[String]> = entries.iter().map(Vec::as_slice).collect();
            (
                if refs.is_empty() {
                    Vec::new()
                } else {
                    vec![trie(&refs)]
                },
                blocks.len(),
            )
        }
        BlockPlan::Widened => {
            let alternatives = widened_alternatives(g, bundles, rule, skip.as_deref(), &union);
            let count = alternatives.len();
            (alternatives, count)
        }
    };
    let mut parts = vec!["?".to_owned()];
    parts.extend(alternatives);
    let net = meter
        .regex(opts, &format!("[{}]*", parts.join(" | ")))?
        .ok_or_else(unsupported)?;
    Ok((net, count))
}

/// One `(subrule, offset)` feature update for `Out*(x)` closure.
struct PosUpdate {
    pins: Vec<(usize, u64)>,
    alpha_lanes: Vec<usize>,
}

/// Context-gated optional parallel replace `x (->) Out*(x) || L_k _ R_k` for same-length overlapping simultaneous rules.
fn compile_overlapping_simultaneous(
    meter: &Meter,
    opts: &FomaOptions,
    g: &Grammar,
    bundles: &IntermediateBundles,
    rule: &RewriteRuleDef,
    skip: Option<&str>,
    union: &dyn Fn(&[CharDefId]) -> String,
) -> Result<(Fsm, usize), PhonologyLoweringError> {
    let unsupported = || PhonologyLoweringError::UnsupportedRewrite(rule.xml_id.clone());
    let table = &g.char_tables[bundles.table.0 as usize];
    let is_boundary = |node: &PatternNode| matches!(node, PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary);
    if rule.lhs.nodes.iter().any(is_boundary) {
        let net = meter.regex(opts, "[?]*")?.ok_or_else(unsupported)?;
        return Ok((net, 0));
    }
    let focus_sets: Vec<Vec<CharDefId>> = rule
        .lhs
        .nodes
        .iter()
        .map(|node| bundles.node_members(g, node).ok_or_else(unsupported))
        .collect::<Result<_, _>>()?;
    if focus_sets.iter().any(Vec::is_empty) {
        let net = meter.regex(opts, "[?]*")?.ok_or_else(unsupported)?;
        return Ok((net, 0));
    }

    let m = focus_sets.len();
    let f_exprs: Vec<String> = focus_sets.iter().map(|slot| union(slot)).collect();
    let contexts: Vec<String> = (0..m)
        .map(|k| {
            let mut left = Vec::new();
            for expr in &f_exprs[..k] {
                left.push(expr.as_str());
                if let Some(skip) = skip {
                    left.push(skip);
                }
            }
            let mut right = Vec::new();
            for expr in &f_exprs[k + 1..] {
                if let Some(skip) = skip {
                    right.push(skip);
                }
                right.push(expr.as_str());
            }
            match (left.is_empty(), right.is_empty()) {
                (true, false) => format!("_ {}", right.join(" ")),
                (false, true) => format!("{} _", left.join(" ")),
                (false, false) => format!("{} _ {}", left.join(" "), right.join(" ")),
                (true, true) => unreachable!("focus length is at least 2"),
            }
        })
        .collect();

    let mut offsets_by_id: BTreeMap<CharDefId, Vec<usize>> = BTreeMap::new();
    for (k, slot) in focus_sets.iter().enumerate() {
        for &id in slot {
            offsets_by_id.entry(id).or_default().push(k);
        }
    }

    let featured = !g.phon_features.is_empty();
    let updates_by_pos: Vec<Vec<PosUpdate>> = if featured {
        (0..m)
            .map(|k| {
                rule.subrules
                    .iter()
                    .map(|subrule| {
                        let node = &subrule.rhs.nodes[k];
                        let alpha_lanes = match node {
                            PatternNode::Context(ctx) => {
                                ctx.vars.iter().map(|v| v.feature.0 as usize).collect()
                            }
                            _ => Vec::new(),
                        };
                        PosUpdate {
                            pins: pg_rules::rewrite::mut_shape::node_pins(g, table, node),
                            alpha_lanes,
                        }
                    })
                    .collect()
            })
            .collect()
    } else {
        Vec::new()
    };
    let row_by_id: HashMap<CharDefId, &[u64]> = if featured {
        bundles
            .row_table()
            .iter()
            .map(|(id, row)| (*id, row.as_slice()))
            .collect()
    } else {
        HashMap::new()
    };
    let type_lane = if featured {
        g.phon_features.type_flat().0 as usize
    } else {
        0
    };

    let mut grouped: BTreeMap<(Vec<usize>, Vec<CharDefId>), Vec<CharDefId>> = BTreeMap::new();
    for (x_id, offsets) in offsets_by_id {
        let mut reachable: BTreeSet<CharDefId> = BTreeSet::new();
        if !featured {
            for &k in &offsets {
                for subrule in &rule.subrules {
                    let members = bundles
                        .node_members(g, &subrule.rhs.nodes[k])
                        .ok_or_else(unsupported)?;
                    reachable.extend(members);
                }
            }
            reachable.remove(&x_id);
        } else {
            let x_row = row_by_id.get(&x_id).ok_or_else(unsupported)?;
            reachable.insert(x_id);
            let mut queue: Vec<Vec<u64>> = vec![x_row.to_vec()];
            while let Some(base) = queue.pop() {
                for &k in &offsets {
                    for update in &updates_by_pos[k] {
                        let next =
                            modified_row(&base, &update.pins, &update.alpha_lanes, type_lane);
                        let next_id = bundles.interned_id(&next).ok_or_else(unsupported)?;
                        if reachable.insert(next_id) {
                            queue.push(next);
                        }
                    }
                }
            }
            reachable.remove(&x_id);
        }
        if reachable.is_empty() {
            continue;
        }
        let targets: Vec<CharDefId> = reachable.into_iter().collect();
        grouped.entry((offsets, targets)).or_default().push(x_id);
    }

    if grouped.is_empty() {
        let net = meter.regex(opts, "[?]*")?.ok_or_else(unsupported)?;
        return Ok((net, 0));
    }
    let branches: Vec<String> = grouped
        .into_iter()
        .map(|((offsets, targets), sources)| {
            let ctxs: Vec<&str> = offsets.iter().map(|&k| contexts[k].as_str()).collect();
            format!(
                "{} (->) {} || {}",
                union(&sources),
                union(&targets),
                ctxs.join(" , ")
            )
        })
        .collect();
    let count = branches.len();
    let net = meter
        .regex(opts, &branches.join(" ,, "))?
        .ok_or_else(unsupported)?;
    Ok((net, count))
}

fn exact_entry(
    block: &ExactBlock,
    alphabet: &SegAlphabet,
    boundaries: &[CharDefId],
    skip: Option<&str>,
    union: &dyn Fn(&[CharDefId]) -> String,
) -> Vec<String> {
    let token = |id: CharDefId| alphabet.token(id);
    let in_place = block.focus.len() == block.output.len();
    // The first replacement node rides on the last target's arc so equal tails share one state.
    let carried = |position: usize| {
        if in_place {
            block.output.get(position)
        } else if position + 1 == block.focus.len() {
            block.output.first()
        } else {
            None
        }
    };
    let mut elements = Vec::new();
    for (position, focus) in block.focus.iter().enumerate() {
        if let (true, Some(skip)) = (position > 0, skip) {
            elements.push(skip.to_owned());
        }
        elements.push(match (focus, carried(position)) {
            (Some(id), Some(out)) => format!("{}:{}", token(*id), token(*out)),
            (Some(id), None) => format!("{}:0", token(*id)),
            (None, Some(out)) => format!("[{} .x. {}]", union(boundaries), token(*out)),
            (None, None) => format!("[{} .x. 0]", union(boundaries)),
        });
    }
    if !in_place {
        elements.extend(
            block
                .output
                .iter()
                .skip(1)
                .map(|id| format!("0:{}", token(*id))),
        );
    }
    elements
}

/// Prefix-shared alternation of element sequences.
fn trie(entries: &[&[String]]) -> String {
    let mut groups: BTreeMap<&str, Vec<&[String]>> = BTreeMap::new();
    let mut ends = false;
    for entry in entries {
        match entry.split_first() {
            Some((head, tail)) => groups.entry(head).or_default().push(tail),
            None => ends = true,
        }
    }
    let mut alternatives: Vec<String> = groups
        .into_iter()
        .map(|(head, tails)| {
            if tails.iter().all(|tail| tail.is_empty()) {
                head.to_owned()
            } else {
                format!("{head} {}", trie(&tails))
            }
        })
        .collect();
    if ends {
        alternatives.push("0".to_owned());
    }
    format!("[{}]", alternatives.join(" | "))
}

fn widened_alternatives(
    g: &Grammar,
    bundles: &IntermediateBundles,
    rule: &RewriteRuleDef,
    skip: Option<&str>,
    union: &dyn Fn(&[CharDefId]) -> String,
) -> Vec<String> {
    let table = &g.char_tables[bundles.table.0 as usize];
    let members = |nodes: &[PatternNode]| -> Option<Vec<Vec<CharDefId>>> {
        let slots: Option<Vec<_>> = nodes
            .iter()
            .map(|node| bundles.node_members(g, node))
            .collect();
        slots.filter(|slots| slots.iter().all(|slot| !slot.is_empty()))
    };
    let is_boundary = |node: &PatternNode| matches!(node, PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary);
    let Some(focus) = members(&rule.lhs.nodes) else {
        return Vec::new();
    };
    let mut alternatives = Vec::new();
    for subrule in &rule.subrules {
        let in_place = rule.lhs.nodes.len() == subrule.rhs.nodes.len();
        if in_place && rule.lhs.nodes.iter().any(is_boundary) {
            continue;
        }
        let Some(output) = members(&subrule.rhs.nodes) else {
            continue;
        };
        let mut elements = Vec::new();
        for (position, slot) in focus.iter().enumerate() {
            if let (true, Some(skip)) = (position > 0, skip) {
                elements.push(skip.to_owned());
            }
            let carried = if in_place {
                output.get(position)
            } else if position + 1 == focus.len() {
                output.first()
            } else {
                None
            };
            elements.push(match carried {
                Some(out) => format!("[{} .x. {}]", union(slot), union(out)),
                None => format!("[{} .x. 0]", union(slot)),
            });
        }
        if !in_place {
            elements.extend(
                output
                    .iter()
                    .skip(1)
                    .map(|slot| format!("[0 .x. {}]", union(slot))),
            );
        }
        alternatives.push(format!("[{}]", elements.join(" ")));
    }
    alternatives
}

/// Whether `rule` inserts into every gap with no target: an iterative rule with an empty focus.
pub(crate) fn is_free_insertion_rule(rule: &RewriteRuleDef) -> bool {
    let simple = |nodes: &[PatternNode]| {
        nodes
            .iter()
            .all(|node| matches!(node, PatternNode::CharDef(_) | PatternNode::Context(_)))
    };
    rule.mode == RewriteMode::Iterative
        && rule.lhs.nodes.is_empty()
        && !rule.subrules.is_empty()
        && rule
            .subrules
            .iter()
            .all(|subrule| simple(&subrule.rhs.nodes))
}

/// The relation `[ ? | 0:T ]*`: any string of replacement rows may be inserted at every gap, with no environment, since synthesis only inserts and an inserted node can itself be the next gap.
pub(crate) fn compile_free_insertion(
    meter: &Meter,
    opts: &FomaOptions,
    g: &Grammar,
    bundles: &IntermediateBundles,
    rule: &RewriteRuleDef,
) -> Result<Fsm, PhonologyLoweringError> {
    let unsupported = || PhonologyLoweringError::UnsupportedRewrite(rule.xml_id.clone());
    let table = &g.char_tables[bundles.table.0 as usize];
    let alphabet = SegAlphabet::new(table);
    let mut rows: Vec<CharDefId> = Vec::new();
    for subrule in &rule.subrules {
        for node in &subrule.rhs.nodes {
            rows.extend(bundles.node_members(g, node).ok_or_else(unsupported)?);
        }
    }
    rows.sort_by_key(|id| id.0);
    rows.dedup();
    let source = if rows.is_empty() {
        "[?]*".to_owned()
    } else {
        let tokens: Vec<String> = rows
            .iter()
            .map(|id| alphabet.token(*id).to_string())
            .collect();
        format!("[? | [0 .x. [{}]]]*", tokens.join(" | "))
    };
    meter.regex(opts, &source)?.ok_or_else(unsupported)
}

/// Whether `rule` is a single-token, context-free rewrite rule still over `MAX_SUBRULES_BEFORE_WIDEN` after deduplication.
pub(crate) fn is_oversized_context_free_rule(rule: &RewriteRuleDef) -> bool {
    let simple = |nodes: &[PatternNode]| {
        nodes
            .iter()
            .all(|node| matches!(node, PatternNode::CharDef(_) | PatternNode::Context(_)))
    };
    rule.lhs.nodes.len() == 1
        && rule.subrules.len() > crate::cascade_intersect::phon::MAX_SUBRULES_BEFORE_WIDEN
        && simple(&rule.lhs.nodes)
        && rule
            .subrules
            .iter()
            .all(|s| s.left_env.is_none() && s.right_env.is_none() && simple(&s.rhs.nodes))
}

/// Single optional cross-product `[? | [L .x. R]]*` over all focus and replacement alternatives; avoids parallel `,,` blow-up while keeping 100% recall.
pub(crate) fn compile_context_free_optional(
    meter: &Meter,
    opts: &FomaOptions,
    g: &Grammar,
    bundles: &IntermediateBundles,
    rule: &RewriteRuleDef,
) -> Result<Fsm, PhonologyLoweringError> {
    let unsupported = || PhonologyLoweringError::UnsupportedRewrite(rule.xml_id.clone());
    let table = &g.char_tables[bundles.table.0 as usize];
    let alphabet = SegAlphabet::new(table);
    let mut lhs_rows = bundles
        .node_members(g, &rule.lhs.nodes[0])
        .ok_or_else(unsupported)?;
    lhs_rows.sort_by_key(|id| id.0);
    lhs_rows.dedup();
    if lhs_rows.is_empty() {
        return meter.regex(opts, "[?]*")?.ok_or_else(unsupported);
    }
    let mut has_empty = false;
    let mut single_rows: Vec<CharDefId> = Vec::new();
    let mut seq_alts: Vec<String> = Vec::new();
    for subrule in &rule.subrules {
        match subrule.rhs.nodes.as_slice() {
            [] => has_empty = true,
            [node] => single_rows.extend(bundles.node_members(g, node).ok_or_else(unsupported)?),
            nodes => {
                let mut parts = Vec::with_capacity(nodes.len());
                let mut possible = true;
                for node in nodes {
                    let mut members = bundles.node_members(g, node).ok_or_else(unsupported)?;
                    if members.is_empty() {
                        possible = false;
                        break;
                    }
                    members.sort_by_key(|id| id.0);
                    members.dedup();
                    let tokens: Vec<String> = members
                        .iter()
                        .map(|id| alphabet.token(*id).to_string())
                        .collect();
                    parts.push(if tokens.len() == 1 {
                        tokens[0].clone()
                    } else {
                        format!("[{}]", tokens.join(" | "))
                    });
                }
                if possible {
                    seq_alts.push(format!("[{}]", parts.join(" ")));
                }
            }
        }
    }
    single_rows.sort_by_key(|id| id.0);
    single_rows.dedup();
    seq_alts.sort();
    seq_alts.dedup();
    let mut rhs_alts: Vec<String> = Vec::new();
    if has_empty {
        rhs_alts.push("0".to_owned());
    }
    if !single_rows.is_empty() {
        rhs_alts.extend(single_rows.iter().map(|id| alphabet.token(*id).to_string()));
    }
    rhs_alts.extend(seq_alts);
    let source = if rhs_alts.is_empty() {
        "[?]*".to_owned()
    } else {
        let lhs_tokens: Vec<String> = lhs_rows
            .iter()
            .map(|id| alphabet.token(*id).to_string())
            .collect();
        format!(
            "[? | [[{}] .x. [{}]]]*",
            lhs_tokens.join(" | "),
            rhs_alts.join(" | ")
        )
    };
    let net = meter.regex(opts, &source)?.ok_or_else(unsupported)?;
    match pair_filter(meter, opts, g, bundles, rule)? {
        Some(filter) => Ok(meter.intersect(opts, net, filter)?),
        None => Ok(net),
    }
}
