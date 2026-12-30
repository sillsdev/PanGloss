//! Bounded co-accessibility lookahead and pending suffix-derivation helpers for `constrain`.

use std::collections::{HashMap, HashSet, VecDeque};

use pg_grammar::model::MRuleId;

use crate::bounds::Bounds;
use crate::ops::constrain::surface::{collect_surface_prefix_step, PrefixState};
use crate::ops::constrain::walker::{
    apply_rule_to_state, dedup_states, legal_transitions, run_sequence,
    run_surface_prefix_before_template_suffix_with_cap, state_can_end, stratum_entries,
    GrammarIndex, RulePlacement, SlotRef, WalkState,
};
use crate::StopReason;

/// Maximum lookahead step depth for `pruneDeadEnds` co-accessibility checks.
pub(super) const DEAD_END_LOOKAHEAD_DEPTH: usize = 8;

/// Maximum distinct states expanded per candidate during `pruneDeadEnds` lookahead.
pub(super) const DEAD_END_LOOKAHEAD_MAX_STATES: usize = 128;

/// Maximum derivational suffix depth explored for pending outer-prefix surface states.
pub(super) const PENDING_DERIV_MAX_DEPTH: usize = 3;

/// Maximum distinct derivational states explored for pending outer-prefix surface states.
pub(super) const PENDING_DERIV_MAX_STATES: usize = 64;

/// Returns `true` if any state in `roots` can reach `state_can_end` within the lookahead budget.
pub(super) fn can_reach_end(
    idx: &GrammarIndex<'_>,
    roots: &[WalkState],
    include_derivation: bool,
    include_compounding: bool,
    surface_post_root_only: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<bool, StopReason> {
    let mut visited: HashSet<WalkState> = HashSet::new();
    let mut queue: VecDeque<(WalkState, usize)> = VecDeque::new();

    for st in roots {
        if state_can_end(idx.grammar, st) {
            return Ok(true);
        }
        if visited.insert(st.clone()) {
            if visited.len() > DEAD_END_LOOKAHEAD_MAX_STATES {
                return Ok(true);
            }
            queue.push_back((st.clone(), 0));
        }
    }

    while let Some((cur, depth)) = queue.pop_front() {
        if depth >= DEAD_END_LOOKAHEAD_DEPTH {
            continue;
        }
        *work += 1;
        if let Some(reason) = bounds.stop_now(*work) {
            return Err(reason);
        }
        let (ts, _) = legal_transitions(
            idx,
            &cur,
            include_derivation,
            include_compounding,
            surface_post_root_only,
        );
        for t in ts {
            if state_can_end(idx.grammar, &t.next_state) {
                return Ok(true);
            }
            if visited.insert(t.next_state.clone()) {
                if visited.len() > DEAD_END_LOOKAHEAD_MAX_STATES {
                    return Ok(true);
                }
                queue.push_back((t.next_state, depth + 1));
            }
        }
    }

    Ok(false)
}

/// Filters candidate rule placements by bounded co-accessibility when `pruneDeadEnds` is true.
#[allow(clippy::too_many_arguments)]
pub(super) fn prune_transitions_by_reachability(
    idx: &GrammarIndex<'_>,
    states: &[WalkState],
    include_derivation: bool,
    include_compounding: bool,
    surface_post_root_only: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<(Vec<SlotRef>, Vec<RulePlacement>, bool), StopReason> {
    let mut can_end = false;
    let mut by_rule: HashMap<u32, Vec<WalkState>> = HashMap::new();
    let mut rule_placements: Vec<RulePlacement> = Vec::new();
    let mut all_slots: Vec<SlotRef> = Vec::new();

    for st in states {
        if state_can_end(idx.grammar, st) {
            can_end = true;
        }
        let (ts, sl) = legal_transitions(
            idx,
            st,
            include_derivation,
            include_compounding,
            surface_post_root_only,
        );
        all_slots.extend(sl);
        for t in ts {
            by_rule.entry(t.mrid.0).or_default().push(t.next_state);
            rule_placements.push((t.mrid, t.slot_placement));
        }
    }

    let mut live_rules: HashSet<u32> = HashSet::new();
    let mut rule_ids: Vec<u32> = by_rule.keys().copied().collect();
    rule_ids.sort_unstable();
    for raw_id in rule_ids {
        let post_states = dedup_states(by_rule.remove(&raw_id).unwrap_or_default());
        if can_reach_end(
            idx,
            &post_states,
            include_derivation,
            include_compounding,
            surface_post_root_only,
            bounds,
            work,
        )? {
            live_rules.insert(raw_id);
        }
    }

    let kept_rules: Vec<RulePlacement> = rule_placements
        .into_iter()
        .filter(|(mrid, _)| live_rules.contains(&mrid.0))
        .collect();
    let live_slots: HashSet<SlotRef> = kept_rules
        .iter()
        .filter_map(|(_, sp)| sp.as_ref().map(|p| (p.template_idx, p.slot_idx)))
        .collect();
    let kept_slots: Vec<SlotRef> = all_slots
        .into_iter()
        .filter(|sr| live_slots.contains(sr))
        .collect();

    Ok((kept_slots, kept_rules, can_end))
}

/// Returns `true` if any state in `roots` can complete `prefixes_rev` (after zero or more non-prefix steps) and reach `state_can_end` within the lookahead budget.
#[allow(clippy::too_many_arguments)]
pub(super) fn pending_template_can_reach_end(
    idx: &GrammarIndex<'_>,
    roots: &[WalkState],
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<bool, StopReason> {
    let mut visited: HashSet<WalkState> = HashSet::new();
    let mut queue: VecDeque<(WalkState, usize)> = VecDeque::new();

    for st in roots {
        if visited.insert(st.clone()) {
            if visited.len() > DEAD_END_LOOKAHEAD_MAX_STATES {
                return Ok(true);
            }
            queue.push_back((st.clone(), 0));
        }
    }

    while let Some((cur, depth)) = queue.pop_front() {
        *work += 1;
        if let Some(reason) = bounds.stop_now(*work) {
            return Err(reason);
        }
        if let Some(after_prefixes) = run_sequence(
            idx,
            std::slice::from_ref(&cur),
            prefixes_rev,
            include_derivation,
            include_compounding,
            bounds,
            work,
        )? {
            if can_reach_end(
                idx,
                &after_prefixes,
                include_derivation,
                include_compounding,
                true,
                bounds,
                work,
            )? {
                return Ok(true);
            }
        }
        if depth >= DEAD_END_LOOKAHEAD_DEPTH {
            continue;
        }
        let (ts, _) = legal_transitions(idx, &cur, include_derivation, include_compounding, true);
        for t in ts {
            if visited.insert(t.next_state.clone()) {
                if visited.len() > DEAD_END_LOOKAHEAD_MAX_STATES {
                    return Ok(true);
                }
                queue.push_back((t.next_state, depth + 1));
            }
        }
    }

    Ok(false)
}

/// Filters non-prefix continuations from pre-prefix template states by checking whether `prefixes_rev` can still complete.
#[allow(clippy::too_many_arguments)]
pub(super) fn prune_pending_template_transitions(
    idx: &GrammarIndex<'_>,
    states: &[WalkState],
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<(Vec<SlotRef>, Vec<RulePlacement>), StopReason> {
    let mut by_rule: HashMap<u32, Vec<WalkState>> = HashMap::new();
    let mut rule_placements: Vec<RulePlacement> = Vec::new();
    let mut all_slots: Vec<SlotRef> = Vec::new();

    for st in states {
        let (ts, sl) = legal_transitions(idx, st, include_derivation, include_compounding, true);
        all_slots.extend(sl);
        for t in ts {
            by_rule.entry(t.mrid.0).or_default().push(t.next_state);
            rule_placements.push((t.mrid, t.slot_placement));
        }
    }

    let mut live_rules: HashSet<u32> = HashSet::new();
    let mut rule_ids: Vec<u32> = by_rule.keys().copied().collect();
    rule_ids.sort_unstable();
    for raw_id in rule_ids {
        let post_states = dedup_states(by_rule.remove(&raw_id).unwrap_or_default());
        if pending_template_can_reach_end(
            idx,
            &post_states,
            prefixes_rev,
            include_derivation,
            include_compounding,
            bounds,
            work,
        )? {
            live_rules.insert(raw_id);
        }
    }

    let kept_rules: Vec<RulePlacement> = rule_placements
        .into_iter()
        .filter(|(mrid, _)| live_rules.contains(&mrid.0))
        .collect();
    let live_slots: HashSet<SlotRef> = kept_rules
        .iter()
        .filter_map(|(_, sp)| sp.as_ref().map(|p| (p.template_idx, p.slot_idx)))
        .collect();
    let kept_slots: Vec<SlotRef> = all_slots
        .into_iter()
        .filter(|sr| live_slots.contains(sr))
        .collect();

    Ok((kept_slots, kept_rules))
}

/// Returns `true` if `roots` can reach a prefix state with `can_take_root == true` within the budget.
pub(super) fn prefix_can_reach_root(
    idx: &GrammarIndex<'_>,
    roots: &[PrefixState],
    include_derivation: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<bool, StopReason> {
    let mut visited: HashSet<PrefixState> = HashSet::new();
    let mut queue: VecDeque<(PrefixState, usize)> = VecDeque::new();
    for st in roots {
        if visited.insert(st.clone()) {
            if visited.len() > DEAD_END_LOOKAHEAD_MAX_STATES {
                return Ok(true);
            }
            queue.push_back((st.clone(), 0));
        }
    }

    while let Some((cur, depth)) = queue.pop_front() {
        *work += 1;
        if let Some(reason) = bounds.stop_now(*work) {
            return Err(reason);
        }
        let step =
            collect_surface_prefix_step(idx, std::slice::from_ref(&cur), include_derivation, None);
        if step.can_take_root {
            return Ok(true);
        }
        if depth >= DEAD_END_LOOKAHEAD_DEPTH {
            continue;
        }
        let mut seen_rules: HashSet<u32> = HashSet::new();
        for (mrid, _) in step.rules {
            if !seen_rules.insert(mrid.0) {
                continue;
            }
            let next = collect_surface_prefix_step(
                idx,
                std::slice::from_ref(&cur),
                include_derivation,
                Some(mrid),
            );
            for ns in next.next_states {
                if visited.insert(ns.clone()) {
                    if visited.len() > DEAD_END_LOOKAHEAD_MAX_STATES {
                        return Ok(true);
                    }
                    queue.push_back((ns, depth + 1));
                }
            }
        }
    }

    Ok(false)
}

pub(super) struct PrefixAcceptance {
    pub(super) accepted: Vec<WalkState>,
    pub(super) pending: Vec<WalkState>,
    pub(super) capped: bool,
}

/// Checks whether `prefixes_rev` can attach to `states` directly or inside a template with prefix slots.
pub(super) fn prefixes_accept_on_states(
    idx: &GrammarIndex<'_>,
    states: &[WalkState],
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<PrefixAcceptance, StopReason> {
    let accepted = run_sequence(
        idx,
        states,
        prefixes_rev,
        include_derivation,
        include_compounding,
        bounds,
        work,
    )?
    .unwrap_or_default();
    let before_suf = run_surface_prefix_before_template_suffix_with_cap(
        idx,
        states,
        prefixes_rev,
        include_derivation,
        include_compounding,
        bounds,
        work,
    )?;
    Ok(PrefixAcceptance {
        accepted,
        pending: before_suf.states,
        capped: before_suf.capped,
    })
}

pub(super) struct PendingSuffixDerivations {
    pub(super) rules: Vec<RulePlacement>,
    pub(super) capped: bool,
}

/// Finds first-step non-prefix derivational rules whose suffix chain enables `prefixes_rev`.
#[allow(clippy::too_many_arguments)]
pub(super) fn pending_suffix_derivations_for_prefixes(
    idx: &GrammarIndex<'_>,
    initial: &[WalkState],
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    prune_dead_ends: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<PendingSuffixDerivations, StopReason> {
    if !include_derivation || prefixes_rev.is_empty() {
        return Ok(PendingSuffixDerivations {
            rules: Vec::new(),
            capped: false,
        });
    }
    let g = idx.grammar;
    let mut enabling: HashMap<u32, RulePlacement> = HashMap::new();
    let mut visited: HashSet<WalkState> = HashSet::new();
    let mut queue: VecDeque<(WalkState, usize, MRuleId)> = VecDeque::new();
    let mut capped = false;

    for init in initial {
        if capped {
            break;
        }
        for st in stratum_entries(g, init) {
            if capped {
                break;
            }
            if st.active_template.is_some() {
                continue;
            }
            let Some(sd) = g.strata.get(st.stratum) else {
                continue;
            };
            for &mrid in &sd.mrules {
                if capped {
                    break;
                }
                if idx.rule_is_prefix(mrid) || !idx.is_derivational_or_non_template(mrid) {
                    continue;
                }
                *work += 1;
                if let Some(reason) = bounds.stop_now(*work) {
                    return Err(reason);
                }
                for t in apply_rule_to_state(idx, &st, mrid, None, true, include_compounding) {
                    if visited.contains(&t.next_state) {
                        continue;
                    }
                    if visited.len() >= PENDING_DERIV_MAX_STATES {
                        capped = true;
                        break;
                    }
                    visited.insert(t.next_state.clone());
                    queue.push_back((t.next_state, 1, mrid));
                }
            }
        }
    }

    while let Some((cur, depth, first_mrid)) = queue.pop_front() {
        if let std::collections::hash_map::Entry::Vacant(entry) = enabling.entry(first_mrid.0) {
            let accept = prefixes_accept_on_states(
                idx,
                std::slice::from_ref(&cur),
                prefixes_rev,
                true,
                include_compounding,
                bounds,
                work,
            )?;
            if accept.capped {
                capped = true;
            }
            if !accept.accepted.is_empty() || !accept.pending.is_empty() {
                let live = if prune_dead_ends {
                    let accepted_live = !accept.accepted.is_empty()
                        && can_reach_end(
                            idx,
                            &accept.accepted,
                            true,
                            include_compounding,
                            false,
                            bounds,
                            work,
                        )?;
                    if accepted_live {
                        true
                    } else {
                        !accept.pending.is_empty()
                            && pending_template_can_reach_end(
                                idx,
                                &accept.pending,
                                prefixes_rev,
                                true,
                                include_compounding,
                                bounds,
                                work,
                            )?
                    }
                } else {
                    true
                };
                if live {
                    entry.insert((first_mrid, None));
                    continue;
                }
            }
        } else {
            continue;
        }
        if depth >= PENDING_DERIV_MAX_DEPTH || capped {
            continue;
        }
        for st in stratum_entries(g, &cur) {
            if capped {
                break;
            }
            if st.active_template.is_some() {
                continue;
            }
            let Some(sd) = g.strata.get(st.stratum) else {
                continue;
            };
            for &mrid in &sd.mrules {
                if capped {
                    break;
                }
                if idx.rule_is_prefix(mrid) || !idx.is_derivational_or_non_template(mrid) {
                    continue;
                }
                *work += 1;
                if let Some(reason) = bounds.stop_now(*work) {
                    return Err(reason);
                }
                for t in apply_rule_to_state(idx, &st, mrid, None, true, include_compounding) {
                    if visited.contains(&t.next_state) {
                        continue;
                    }
                    if visited.len() >= PENDING_DERIV_MAX_STATES {
                        capped = true;
                        break;
                    }
                    visited.insert(t.next_state.clone());
                    queue.push_back((t.next_state, depth + 1, first_mrid));
                }
            }
        }
    }

    let mut rules: Vec<RulePlacement> = enabling.into_values().collect();
    rules.sort_unstable_by_key(|(mrid, _)| mrid.0);
    Ok(PendingSuffixDerivations { rules, capped })
}
