//! Word-initial prefix exploration for `constrain` with `order: "surface"` and no root yet.

use pg_grammar::model::{Grammar, MRuleId, MorphemeId, TemplateSlotZone};

use crate::bounds::Bounds;
use crate::envelope::ErrorBody;
use crate::ops::constrain::lookahead::{
    pending_suffix_derivations_for_prefixes, prefixes_accept_on_states,
};
use crate::ops::constrain::walker::{
    has_anywhere_exclude_conflict, GrammarIndex, RulePlacement, SlotPlacement, SlotRef, WalkState,
};
use crate::StopReason;
use pg_lexicon::ClassCatalog;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PrefixState {
    pub(super) active_template: Option<(usize, usize)>,
    pub(super) used_counts: Vec<(u32, u16)>,
    pub(super) applied_morphemes: Vec<MorphemeId>,
}

impl PrefixState {
    pub(super) fn initial() -> Self {
        Self {
            active_template: None,
            used_counts: Vec::new(),
            applied_morphemes: Vec::new(),
        }
    }

    fn count_of(&self, mrid: MRuleId) -> u16 {
        self.used_counts
            .iter()
            .find_map(|&(id, c)| (id == mrid.0).then_some(c))
            .unwrap_or(0)
    }

    pub(super) fn inc_count(&mut self, mrid: MRuleId) {
        if let Some((_, c)) = self.used_counts.iter_mut().find(|(id, _)| *id == mrid.0) {
            *c = c.saturating_add(1);
        } else {
            self.used_counts.push((mrid.0, 1));
            self.used_counts.sort_unstable_by_key(|&(id, _)| id);
        }
    }
}

pub(super) struct SurfacePrefixStep {
    pub(super) next_states: Vec<PrefixState>,
    pub(super) slots: Vec<SlotRef>,
    pub(super) rules: Vec<RulePlacement>,
    pub(super) can_take_root: bool,
}

fn prefix_slot_order(grammar: &Grammar, tmpl_idx: usize) -> Vec<usize> {
    grammar
        .templates
        .get(tmpl_idx)
        .map(|t| {
            t.slots
                .iter()
                .enumerate()
                .rev()
                .filter_map(|(i, s)| (s.zone == TemplateSlotZone::Prefix).then_some(i))
                .collect()
        })
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn visit_prefix_slot(
    idx: &GrammarIndex<'_>,
    st: &PrefixState,
    t_idx: usize,
    slot_idx: usize,
    next_pos: usize,
    include_derivation: bool,
    step_rule: Option<MRuleId>,
    next_prefix_states: &mut Vec<PrefixState>,
    slots_out: &mut Vec<SlotRef>,
    rules_out: &mut Vec<RulePlacement>,
) -> bool {
    let g = idx.grammar;
    let slot = &g.templates[t_idx].slots[slot_idx];
    slots_out.push((t_idx, slot_idx));
    let sp = SlotPlacement {
        template_idx: t_idx,
        slot_idx,
        zone: slot.zone,
    };
    for &mrid in &slot.rules {
        if !idx.rule_allowed_by_flags(mrid, include_derivation, false) {
            continue;
        }
        let Some(def) = g.mrules.get(mrid.0 as usize) else {
            continue;
        };
        if st.count_of(mrid) >= def.max_apps() {
            continue;
        }
        if let Some(m) = def.morpheme() {
            let mut seq = st.applied_morphemes.clone();
            seq.push(m);
            if has_anywhere_exclude_conflict(g, &seq) {
                continue;
            }
        }
        if step_rule == Some(mrid) {
            let mut next = PrefixState {
                active_template: Some((t_idx, next_pos)),
                used_counts: st.used_counts.clone(),
                applied_morphemes: st.applied_morphemes.clone(),
            };
            if let Some(m) = def.morpheme() {
                next.applied_morphemes.push(m);
            }
            next.inc_count(mrid);
            next_prefix_states.push(next);
        } else if step_rule.is_none() {
            rules_out.push((mrid, Some(sp.clone())));
        }
    }
    slot.optional
}

pub(super) fn collect_surface_prefix_step(
    idx: &GrammarIndex<'_>,
    states: &[PrefixState],
    include_derivation: bool,
    step_rule: Option<MRuleId>,
) -> SurfacePrefixStep {
    let g = idx.grammar;
    let mut next_prefix_states = Vec::new();
    let mut slots_out = Vec::new();
    let mut rules_out = Vec::new();
    let mut can_take_root = false;

    for st in states {
        if let Some((t_idx, pos)) = st.active_template {
            let p_slots = prefix_slot_order(g, t_idx);
            let mut all_remaining_optional = true;
            for (offset, &slot_idx) in p_slots[pos..].iter().enumerate() {
                let optional = visit_prefix_slot(
                    idx,
                    st,
                    t_idx,
                    slot_idx,
                    pos + offset + 1,
                    include_derivation,
                    step_rule,
                    &mut next_prefix_states,
                    &mut slots_out,
                    &mut rules_out,
                );
                if !optional {
                    all_remaining_optional = false;
                    break;
                }
            }
            if all_remaining_optional {
                can_take_root = true;
            }
        } else {
            can_take_root = true;
            for t_idx in 0..g.templates.len() {
                let p_slots = prefix_slot_order(g, t_idx);
                for (pos, &slot_idx) in p_slots.iter().enumerate() {
                    let optional = visit_prefix_slot(
                        idx,
                        st,
                        t_idx,
                        slot_idx,
                        pos + 1,
                        include_derivation,
                        step_rule,
                        &mut next_prefix_states,
                        &mut slots_out,
                        &mut rules_out,
                    );
                    if !optional {
                        break;
                    }
                }
            }
            if include_derivation {
                for (r_idx, def) in g.mrules.iter().enumerate() {
                    let mrid = MRuleId(r_idx as u32);
                    if idx.rule_in_any_slot(mrid) || !idx.rule_is_prefix(mrid) {
                        continue;
                    }
                    if !idx.rule_allowed_by_flags(mrid, true, false) {
                        continue;
                    }
                    if st.count_of(mrid) >= def.max_apps() {
                        continue;
                    }
                    if let Some(m) = def.morpheme() {
                        let mut seq = st.applied_morphemes.clone();
                        seq.push(m);
                        if has_anywhere_exclude_conflict(g, &seq) {
                            continue;
                        }
                    }
                    if step_rule == Some(mrid) {
                        let mut next = PrefixState {
                            active_template: None,
                            used_counts: st.used_counts.clone(),
                            applied_morphemes: st.applied_morphemes.clone(),
                        };
                        if let Some(m) = def.morpheme() {
                            next.applied_morphemes.push(m);
                        }
                        next.inc_count(mrid);
                        next_prefix_states.push(next);
                    } else if step_rule.is_none() {
                        rules_out.push((mrid, None));
                    }
                }
            }
        }
    }

    SurfacePrefixStep {
        next_states: next_prefix_states,
        slots: slots_out,
        rules: rules_out,
        can_take_root,
    }
}

pub(super) struct CompatibleStemClasses {
    pub(super) classes: Vec<String>,
    pub(super) capped: bool,
}

/// Returns sorted `sig_...` stem classes compatible with a surface prefix chain (including pending suffix derivations when enabled).
pub(super) fn compatible_stem_classes_for_prefixes(
    idx: &GrammarIndex<'_>,
    catalog: &ClassCatalog,
    prefixes_rev: &[MRuleId],
    include_derivation: bool,
    include_compounding: bool,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<Result<CompatibleStemClasses, StopReason>, ErrorBody> {
    let g = idx.grammar;
    let mut classes = Vec::new();
    let mut capped = false;
    for resolved in catalog.resolved_all() {
        if prefixes_rev.is_empty() {
            classes.push(resolved.signature.id.as_str().to_string());
            continue;
        }
        let state = WalkState::from_root(
            resolved.stratum.0 as usize,
            g.fs_interner.get(resolved.syn_fs).clone(),
            resolved.mpr.clone(),
            None,
            false,
        );
        let (accepted, class_capped) = match prefixes_accept_on_states(
            idx,
            std::slice::from_ref(&state),
            prefixes_rev,
            include_derivation,
            include_compounding,
            bounds,
            work,
        ) {
            Ok(accept) if !accept.accepted.is_empty() || !accept.pending.is_empty() => {
                (true, accept.capped)
            }
            Ok(accept) => match pending_suffix_derivations_for_prefixes(
                idx,
                std::slice::from_ref(&state),
                prefixes_rev,
                include_derivation,
                include_compounding,
                false,
                bounds,
                work,
            ) {
                Ok(pending) if pending.capped && pending.rules.is_empty() => (true, true),
                Ok(pending) => (!pending.rules.is_empty(), accept.capped || pending.capped),
                Err(reason) => return Ok(Err(reason)),
            },
            Err(reason) => return Ok(Err(reason)),
        };
        if class_capped {
            capped = true;
        }
        if accepted {
            classes.push(resolved.signature.id.as_str().to_string());
        }
    }
    classes.sort_unstable();
    classes.dedup();
    Ok(Ok(CompatibleStemClasses { classes, capped }))
}
