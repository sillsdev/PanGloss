use super::deletion::{Ends, Pass, StarSets};
use super::env::{env_input, left_env_ok, right_env_ok, EnvFst};
use super::mut_shape::{full_mask, generated_full, MutNode, MutShape};
use crate::bridge::{AgreementNode, VarOccur};
use pg_fst::{FstResult, Segment, ENTIRE_MATCH};
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::Grammar;
use rustc_hash::FxHashMap as HashMap;

/// Bindings carry symbol bits, their feature index, and full-set matching provenance.
pub(crate) type Bindings = HashMap<u16, (u64, usize, bool)>;

/// Bind or check an alpha variable using synthesis subsumption or analysis unification.
pub(super) fn bind_or_check(
    g: &Grammar,
    bindings: &mut Bindings,
    occ: &VarOccur,
    node_bits: u64,
    pass: Pass,
    permissive_full: bool,
) -> bool {
    let mask = full_mask(g, occ.feature);
    match bindings.get(&occ.var) {
        None => {
            // GetVariableValue(Agree): agree → the node's set; disagree → its negation within mask.
            let bound = if occ.plus {
                node_bits
            } else if pass.several(node_bits) {
                mask // every value differs from one of several
            } else {
                mask & !node_bits
            };
            bindings.insert(occ.var, (bound, occ.feature, !permissive_full));
            true
        }
        // One of several values differs from one of several others unless both sides are the same single value.
        Some(&(b, _, _)) if !occ.plus && (pass.several(b) || pass.several(node_bits)) => {
            b != 0 && node_bits != 0
        }
        Some(&(b, _, _)) => {
            // A disagreeing occurrence uses the complement of the binding.
            let eff = if occ.plus { b } else { mask & !b };
            if pass.is_synthesis() && !permissive_full {
                node_bits & !eff == 0
            } else {
                eff & node_bits != 0
            }
        }
    }
}

/// The pass an environment's own matcher runs.
fn env_pass(env: &EnvFst, sets: StarSets) -> Pass {
    if env.synthesis {
        Pass::Synthesis
    } else {
        Pass::Analysis(sets)
    }
}

pub(super) fn rewrite_variable_bits(g: &Grammar, occ: &VarOccur, node: &MutNode) -> u64 {
    let bits = node.lanes[occ.feature];
    if bits == full_mask(g, occ.feature) && !node.is_explicit_full(occ.feature) {
        g.phon_features
            .default_bits(FlatIndex(occ.feature as u32))
            .unwrap_or(bits)
    } else {
        bits
    }
}

/// Bind the focus nodes' alpha variables in match order (reversed for a right-to-left rule); `None` when a bound variable is violated.
pub(super) fn bind_target_nodes<'a>(
    g: &Grammar,
    target: impl Fn(usize) -> &'a MutNode,
    lhs_vars: &[Vec<VarOccur>],
    pass: Pass,
    reverse_target: bool,
) -> Option<Bindings> {
    let mut bindings: Bindings = HashMap::default();
    for k in (0..lhs_vars.len()).map(|i| {
        if reverse_target {
            lhs_vars.len() - 1 - i
        } else {
            i
        }
    }) {
        let node = target(k);
        for occ in &lhs_vars[k] {
            let bits = rewrite_variable_bits(g, occ, node);
            let permissive_full = bits == full_mask(g, occ.feature)
                && !node.generated_full.contains(&(occ.feature as u32));
            if !bind_or_check(g, &mut bindings, occ, bits, pass, permissive_full) {
                return None;
            }
        }
    }
    Some(bindings)
}

/// Resolve alpha-variable bindings for a candidate in C#'s `MatchSubrule` order (target, then left env, then right env); `None` means a bound variable was violated and the candidate must be rejected.
#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_bindings(
    g: &Grammar,
    ms: &MutShape,
    node_of: &[usize],
    target_nodes: &[usize],
    segs: &[Segment],
    ends: Ends,
    lhs_vars: &[Vec<VarOccur>],
    left: &Option<EnvFst>,
    left_match: &Option<Vec<FstResult>>,
    right: &Option<EnvFst>,
    right_match: &Option<Vec<FstResult>>,
    pass: Pass,
    reverse_target: bool,
) -> Option<Bindings> {
    // (1) target nodes, in match order.
    let target = |k: usize| &ms.nodes[target_nodes[k]];
    let mut bindings = bind_target_nodes(g, target, lhs_vars, pass, reverse_target)?;

    let right_side = |bindings: Bindings| match right {
        Some(env) => match (&env.binding_nodes, right_match) {
            (Some(nodes), _) => match_binding_environment(
                g,
                env,
                nodes,
                &segs[ends.right..],
                false,
                pass,
                &bindings,
                &mut Some,
            ),
            (None, Some(matches)) => bind_environment(
                g,
                ms,
                node_of,
                env,
                matches,
                (ends.right, false),
                pass,
                &bindings,
            ),
            (None, None) => Some(bindings),
        },
        None => Some(bindings),
    };
    if let Some(env) = left {
        if let Some(nodes) = &env.binding_nodes {
            return left_then(
                g,
                env,
                nodes,
                &segs[..ends.left],
                pass,
                &bindings,
                right_side,
            );
        } else if let Some(matches) = left_match {
            bindings = bind_environment(g, ms, node_of, env, matches, (0, true), pass, &bindings)?;
        }
    }
    right_side(bindings)
}

/// The left environment's binding walk, then the remainder of the subrule match. Synthesis takes the first binding; analysis tries the next distinct one when the remainder rejects it (sillsdev/machine#745).
fn left_then(
    g: &Grammar,
    env: &EnvFst,
    nodes: &[AgreementNode],
    segs: &[Segment],
    pass: Pass,
    bindings: &Bindings,
    rest: impl Fn(Bindings) -> Option<Bindings>,
) -> Option<Bindings> {
    if env.synthesis {
        return match_binding_environment(g, env, nodes, segs, true, pass, bindings, &mut Some)
            .and_then(rest);
    }
    let mut rejected: Vec<Bindings> = Vec::new();
    match_binding_environment(g, env, nodes, segs, true, pass, bindings, &mut |found| {
        if rejected.contains(&found) {
            return None;
        }
        let accepted = rest(found.clone());
        if accepted.is_none() {
            rejected.push(found);
        }
        accepted
    })
}

pub(super) fn environment_bindings(
    g: &Grammar,
    segs: &[Segment],
    ends: Ends,
    pass: Pass,
    left: &Option<EnvFst>,
    right: &Option<EnvFst>,
    bindings: Bindings,
) -> Option<Bindings> {
    let right_side = |bindings: Bindings| match right {
        Some(env) => match &env.binding_nodes {
            Some(nodes) => match_binding_environment(
                g,
                env,
                nodes,
                &segs[ends.right..],
                false,
                pass,
                &bindings,
                &mut Some,
            ),
            None => right_env_ok(right, segs, ends.right).then_some(bindings),
        },
        None => Some(bindings),
    };
    if let Some(env) = left {
        if let Some(nodes) = &env.binding_nodes {
            return left_then(
                g,
                env,
                nodes,
                &segs[..ends.left],
                pass,
                &bindings,
                right_side,
            );
        } else if !left_env_ok(left, segs, ends.left) {
            return None;
        }
    }
    right_side(bindings)
}

/// The alpha-variable bindings with which `env` matches all of `span` and nothing else, found by the walk a rule's environment runs; `None` when no assignment of the variables lets it. A pattern with no variables binds nothing and matches when its constraints hold. The span's own anchors are the caller's concern.
pub(crate) fn bind_exact_span(g: &Grammar, env: &EnvFst, span: &[Segment]) -> Option<Bindings> {
    let nodes = env.binding_nodes.as_ref()?;
    let defaulted = env_input(env, span);
    let input: Vec<&Segment> = defaulted.iter().collect();
    let mut tasks = Vec::new();
    push_binding_nodes(&mut tasks, nodes, false);
    walk_binding_environment(
        g,
        &input,
        false,
        true,
        input.len(),
        env_pass(env, StarSets::OFF),
        tasks,
        0,
        Bindings::default(),
        &mut Some,
    )
    .map(|(_, bindings)| bindings)
}

pub(super) fn apply_variable_bindings(
    g: &Grammar,
    node: &mut MutNode,
    vars: &[VarOccur],
    bindings: &Bindings,
    pass: Pass,
) {
    for occ in vars {
        if let Some(&(bits, _, present)) = bindings.get(&occ.var) {
            let mask = full_mask(g, occ.feature);
            node.unresolved_variables
                .retain(|&f| f as usize != occ.feature);
            node.lanes[occ.feature] = if occ.plus {
                bits
            } else if pass.several(bits) {
                mask
            } else {
                mask & !bits
            };
            node.generated_full.retain(|&f| f as usize != occ.feature);
            if present && node.lanes[occ.feature] == mask {
                node.generated_full.push(occ.feature as u32);
            }
        } else if pass.is_synthesis() {
            // An unbound output variable leaves the feature open instead of keeping the input value.
            node.lanes[occ.feature] = full_mask(g, occ.feature);
            node.generated_full.retain(|&f| f as usize != occ.feature);
            let f = occ.feature as u32;
            if !node.unresolved_variables.contains(&f) {
                node.unresolved_variables.push(f);
            }
        }
    }
}

#[derive(Clone)]
pub(super) enum BindingTask<'a> {
    Node(&'a AgreementNode),
    Repeat {
        children: &'a [AgreementNode],
        min: u32,
        max: Option<u32>,
        count: u32,
        stalled: bool,
    },
    RepeatAfter {
        children: &'a [AgreementNode],
        min: u32,
        max: Option<u32>,
        count: u32,
        previous: usize,
    },
}

fn push_binding_nodes<'a>(
    tasks: &mut Vec<BindingTask<'a>>,
    nodes: &'a [AgreementNode],
    reverse: bool,
) {
    if reverse {
        tasks.extend(nodes.iter().map(BindingTask::Node));
    } else {
        tasks.extend(nodes.iter().rev().map(BindingTask::Node));
    }
}

pub(in crate::rewrite) fn synthesis_constraint_matches(
    g: &Grammar,
    segment: &Segment,
    lanes: &[u64],
) -> bool {
    pg_featstruct::flat_unifiable(&segment.lanes, lanes)
        && (0..g.phon_features.len()).all(|f| {
            let actual = segment.lanes.get(f).copied().unwrap_or(u64::MAX);
            let wanted = lanes.get(f).copied().unwrap_or(u64::MAX);
            // Absent and legacy authored full values remain permissive.
            (actual == full_mask(g, f) && !generated_full(segment, f)) || actual & wanted == actual
        })
}

fn binding_constraint_can_match(
    g: &Grammar,
    nodes: &[AgreementNode],
    segment: &Segment,
    bindings: &Bindings,
    pass: Pass,
) -> bool {
    nodes.iter().any(|node| {
        if !pg_fst::work::consume() {
            return false;
        }
        match node {
            AgreementNode::Constraint { .. } | AgreementNode::AnyOf { .. } => {
                let (rows, vars) = node.segment_test().expect("a segment node");
                let mut candidate = bindings.clone();
                rows.iter().any(|lanes| {
                    if pass.is_synthesis() {
                        synthesis_constraint_matches(g, segment, lanes)
                    } else {
                        pg_featstruct::flat_unifiable(&segment.lanes, lanes)
                    }
                }) && vars.iter().all(|occ| {
                    bind_or_check(
                        g,
                        &mut candidate,
                        occ,
                        segment.lanes[occ.feature],
                        pass,
                        segment.lanes[occ.feature] == full_mask(g, occ.feature)
                            && !generated_full(segment, occ.feature),
                    )
                })
            }
            AgreementNode::Alternation(branches) => {
                binding_constraint_can_match(g, branches, segment, bindings, pass)
            }
            AgreementNode::Group(children) | AgreementNode::Repeat { children, .. } => {
                binding_constraint_can_match(g, children, segment, bindings, pass)
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn match_binding_environment(
    g: &Grammar,
    env: &EnvFst,
    nodes: &[AgreementNode],
    segs: &[Segment],
    reverse: bool,
    caller: Pass,
    bindings: &Bindings,
    accept: Accept<'_, '_>,
) -> Option<Bindings> {
    let pass = match caller {
        Pass::Analysis(sets) => env_pass(env, sets),
        Pass::Synthesis => env_pass(env, StarSets::OFF),
    };
    let defaulted = env_input(env, segs);
    let input: Vec<&Segment> = if reverse {
        defaulted.iter().rev().collect()
    } else {
        defaulted.iter().collect()
    };
    let mut tasks = Vec::new();
    push_binding_nodes(&mut tasks, nodes, reverse);
    let anchored = if reverse {
        env.anchor_start
    } else {
        env.anchor_end
    };
    // A mandatory segment no constraint can match bounds the endpoint.
    let furthest = input
        .iter()
        .position(|segment| {
            !segment.optional && !binding_constraint_can_match(g, nodes, segment, bindings, pass)
        })
        .unwrap_or(input.len());
    if pg_fst::work::stopped() {
        return None;
    }
    walk_binding_environment(
        g,
        &input,
        reverse,
        anchored,
        furthest,
        pass,
        tasks,
        0,
        bindings.clone(),
        accept,
    )
    .map(|(_, bindings)| bindings)
}

/// The rest of a match after an environment walk reaches its end: the bindings it keeps, or `None` to make the walk go on to its next way through.
pub(super) type Accept<'a, 'f> = &'a mut (dyn FnMut(Bindings) -> Option<Bindings> + 'f);

#[allow(clippy::too_many_arguments)]
pub(super) fn walk_binding_environment<'a>(
    g: &Grammar,
    input: &[&Segment],
    reverse: bool,
    anchored: bool,
    furthest: usize,
    pass: Pass,
    mut tasks: Vec<BindingTask<'a>>,
    pos: usize,
    bindings: Bindings,
    accept: Accept<'_, '_>,
) -> Option<(usize, Bindings)> {
    if !pg_fst::work::consume() {
        return None;
    }
    let Some(task) = tasks.pop() else {
        if anchored && !input[pos..].iter().all(|segment| segment.optional) {
            return None;
        }
        return accept(bindings).map(|kept| (pos, kept));
    };
    match task {
        BindingTask::Node(
            node @ (AgreementNode::Constraint { .. } | AgreementNode::AnyOf { .. }),
        ) => {
            let (rows, vars) = node.segment_test().expect("a segment node");
            let mut candidate = pos;
            let mut best: Option<(usize, Bindings)> = None;
            while let Some(segment) = input.get(candidate) {
                if !pg_fst::work::consume() {
                    return None;
                }
                let mut next = bindings.clone();
                if rows.iter().any(|lanes| {
                    if pass.is_synthesis() {
                        synthesis_constraint_matches(g, segment, lanes)
                    } else {
                        pg_featstruct::flat_unifiable(&segment.lanes, lanes)
                    }
                }) && vars.iter().all(|occ| {
                    bind_or_check(
                        g,
                        &mut next,
                        occ,
                        segment.lanes[occ.feature],
                        pass,
                        segment.lanes[occ.feature] == full_mask(g, occ.feature)
                            && !generated_full(segment, occ.feature),
                    )
                }) {
                    if let Some(found) = walk_binding_environment(
                        g,
                        input,
                        reverse,
                        anchored,
                        furthest,
                        pass,
                        tasks.clone(),
                        // A set can be read again by the next constraint.
                        candidate + usize::from(!pass.rereads(segment)),
                        next,
                        accept,
                    ) {
                        if found.0 == furthest {
                            return Some(found);
                        }
                        if best.as_ref().is_none_or(|current| found.0 > current.0) {
                            best = Some(found);
                        }
                    }
                }
                if !segment.optional {
                    break;
                }
                candidate += 1;
            }
            if pg_fst::work::stopped() {
                None
            } else {
                best
            }
        }
        BindingTask::Node(AgreementNode::Alternation(branches)) => {
            let mut best: Option<(usize, Bindings)> = None;
            for branch in branches {
                let mut next = tasks.clone();
                next.push(BindingTask::Node(branch));
                if let Some(found) = walk_binding_environment(
                    g,
                    input,
                    reverse,
                    anchored,
                    furthest,
                    pass,
                    next,
                    pos,
                    bindings.clone(),
                    accept,
                ) {
                    if found.0 == furthest {
                        return Some(found);
                    }
                    if best.as_ref().is_none_or(|current| found.0 > current.0) {
                        best = Some(found);
                    }
                }
            }
            if pg_fst::work::stopped() {
                None
            } else {
                best
            }
        }
        BindingTask::Node(AgreementNode::Group(children)) => {
            push_binding_nodes(&mut tasks, children, reverse);
            walk_binding_environment(
                g, input, reverse, anchored, furthest, pass, tasks, pos, bindings, accept,
            )
        }
        BindingTask::Node(AgreementNode::Repeat { min, max, children }) => {
            tasks.push(BindingTask::Repeat {
                children,
                min: *min,
                max: *max,
                count: 0,
                stalled: false,
            });
            walk_binding_environment(
                g, input, reverse, anchored, furthest, pass, tasks, pos, bindings, accept,
            )
        }
        BindingTask::Repeat {
            children,
            min,
            max,
            count,
            stalled,
        } => {
            let mut best: Option<(usize, Bindings)> = None;
            if max.is_none_or(|max| count < max) && (!stalled || count < min) {
                let mut next = tasks.clone();
                next.push(BindingTask::RepeatAfter {
                    children,
                    min,
                    max,
                    count: count + 1,
                    previous: pos,
                });
                push_binding_nodes(&mut next, children, reverse);
                if let Some(found) = walk_binding_environment(
                    g,
                    input,
                    reverse,
                    anchored,
                    furthest,
                    pass,
                    next,
                    pos,
                    bindings.clone(),
                    accept,
                ) {
                    if found.0 == furthest {
                        return Some(found);
                    }
                    best = Some(found);
                }
            }
            if count >= min {
                if let Some(found) = walk_binding_environment(
                    g, input, reverse, anchored, furthest, pass, tasks, pos, bindings, accept,
                ) {
                    if found.0 == furthest {
                        return Some(found);
                    }
                    if best.as_ref().is_none_or(|current| found.0 > current.0) {
                        best = Some(found);
                    }
                }
            }
            if pg_fst::work::stopped() {
                None
            } else {
                best
            }
        }
        BindingTask::RepeatAfter {
            children,
            min,
            max,
            count,
            previous,
        } => {
            tasks.push(BindingTask::Repeat {
                children,
                min,
                max,
                count,
                stalled: previous == pos,
            });
            walk_binding_environment(
                g, input, reverse, anchored, furthest, pass, tasks, pos, bindings, accept,
            )
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_environment(
    g: &Grammar,
    ms: &MutShape,
    node_of: &[usize],
    env: &EnvFst,
    matches: &[FstResult],
    location: (usize, bool),
    pass: Pass,
    bindings: &Bindings,
) -> Option<Bindings> {
    let (offset, reverse) = location;
    if matches.is_empty() {
        return Some(bindings.clone()); // The nullable environment consumed no variable occurrences.
    }
    for result in matches {
        if let Some(nodes) = &env.agreement {
            let (a, b) = env.fst.get_offsets(ENTIRE_MATCH, &result.registers)?;
            let start = offset + a as usize;
            let end = offset + b as usize;
            let mut input: Vec<&MutNode> = node_of
                .get(start..end)?
                .iter()
                .map(|&i| &ms.nodes[i])
                .collect();
            if reverse {
                input.reverse();
            }
            if let Some((_, found)) =
                agreement_sequence(g, nodes, &input, reverse, pass, vec![(0, bindings.clone())])
                    .into_iter()
                    .find(|(pos, _)| input[*pos..].iter().all(|n| n.optional))
            {
                return Some(found);
            }
        } else {
            let mut found = bindings.clone();
            for (i, occs) in env.node_vars.iter().enumerate() {
                if occs.is_empty() {
                    continue;
                }
                let name = env.group_names[i]
                    .as_deref()
                    .expect("variable capture installed");
                let Some((a, _)) = env.fst.get_offsets(name, &result.registers) else {
                    continue;
                };
                let Some(&node) = node_of.get(offset + a as usize) else {
                    continue;
                };
                for occ in occs {
                    if !bind_or_check(
                        g,
                        &mut found,
                        occ,
                        ms.nodes[node].lanes[occ.feature],
                        pass,
                        ms.nodes[node].lanes[occ.feature] == full_mask(g, occ.feature)
                            && !ms.nodes[node]
                                .generated_full
                                .contains(&(occ.feature as u32)),
                    ) {
                        return None;
                    }
                }
            }
            return Some(found);
        }
    }
    None
}

type AgreementState = (usize, Bindings);

fn agreement_sequence(
    g: &Grammar,
    nodes: &[AgreementNode],
    input: &[&MutNode],
    reverse: bool,
    pass: Pass,
    mut states: Vec<AgreementState>,
) -> Vec<AgreementState> {
    for i in 0..nodes.len() {
        let node = &nodes[if reverse { nodes.len() - 1 - i } else { i }];
        states = states
            .into_iter()
            .flat_map(|state| agreement_node(g, node, input, reverse, pass, state))
            .collect();
        if pg_fst::work::stopped() {
            return Vec::new();
        }
    }
    states
}

fn agreement_node(
    g: &Grammar,
    node: &AgreementNode,
    input: &[&MutNode],
    reverse: bool,
    pass: Pass,
    state: AgreementState,
) -> Vec<AgreementState> {
    if !pg_fst::work::consume() {
        return Vec::new();
    }
    match node {
        AgreementNode::Group(children) => {
            agreement_sequence(g, children, input, reverse, pass, vec![state])
        }
        AgreementNode::Alternation(branches) => branches
            .iter()
            .flat_map(|branch| agreement_node(g, branch, input, reverse, pass, state.clone()))
            .collect(),
        AgreementNode::Constraint { .. } | AgreementNode::AnyOf { .. } => {
            let (rows, vars) = node.segment_test().expect("a segment node");
            let (mut pos, bindings) = state;
            let mut matched = Vec::new();
            while let Some(segment) = input.get(pos) {
                let mut found = bindings.clone();
                if rows
                    .iter()
                    .any(|lanes| pg_featstruct::flat_unifiable(&segment.lanes, lanes))
                    && vars.iter().all(|occ| {
                        bind_or_check(
                            g,
                            &mut found,
                            occ,
                            segment.lanes[occ.feature],
                            pass,
                            segment.lanes[occ.feature] == full_mask(g, occ.feature)
                                && !segment.generated_full.contains(&(occ.feature as u32)),
                        )
                    })
                {
                    // A set can be read again by the next constraint.
                    matched.push((pos + usize::from(!pass.rereads_node(segment)), found));
                }
                if !segment.optional {
                    break;
                }
                pos += 1;
            }
            matched
        }
        AgreementNode::Repeat { min, max, children } => {
            let limit =
                max.map_or_else(|| input.len().saturating_add(*min as usize), |m| m as usize);
            let mut layers = vec![vec![state]];
            for count in 1..=limit {
                let previous = layers.last().expect("initial repetition layer");
                let next = agreement_sequence(g, children, input, reverse, pass, previous.clone());
                if pg_fst::work::stopped() {
                    return Vec::new();
                }
                if next.is_empty() {
                    break;
                }
                let unchanged = next.iter().all(|s| previous.contains(s));
                layers.push(next);
                if unchanged && count >= *min as usize {
                    break;
                }
            }
            layers
                .into_iter()
                .enumerate()
                .rev()
                .filter(|(count, _)| *count >= *min as usize)
                .flat_map(|(_, states)| states)
                .collect()
        }
    }
}

/// docs/research/rewrite-usedefaults-confirm.md
/// Confirm C#'s `UseDefaults` matcher flag on a matched target.
pub(super) fn pattern_defaults_ok(
    g: &Grammar,
    ms: &MutShape,
    target_nodes: &[usize],
    pattern_lanes: &[Vec<u64>],
) -> bool {
    for (k, row) in pattern_lanes.iter().enumerate() {
        let node = target_nodes[k];
        for (f, &bits) in row.iter().take(g.phon_features.len()).enumerate() {
            let mask = full_mask(g, f);
            if bits == mask {
                continue; // unpinned at this position -- nothing for UseDefaults to confirm
            }
            if f < g.phon_features.len()
                && ms.nodes[node].lanes[f] == mask
                && !ms.nodes[node].is_explicit_full(f)
            {
                if let Some(default_bits) = g.phon_features.default_bits(FlatIndex(f as u32)) {
                    if default_bits & bits == 0 {
                        return false;
                    }
                }
            }
        }
    }
    true
}

// Subrule dispatch (C# LHS-vs-RHS child-count rule).
