//! The required-slot look-ahead as the analyzer applies it (see `crate::required_slots`).

use super::*;
use crate::required_slots::{self, LookaheadScratch, SlotWalk};
use crate::stratum::slot_trie::SlotTrieNode;

impl StratumAnalyzer<'_, '_, '_, '_, '_, '_> {
    pub(super) fn slot_tables(&self) -> &RequiredSlotTables {
        match self.cache {
            Some(cache) => cache.template_tables(),
            None => self
                .fallback_material
                .get_or_init(|| RequiredSlotTables::build(self.g, None)),
        }
    }

    /// True if `w` can no longer complete template `tid`: some required slot among `last_slot` and the slots before it cannot find its inserted material. Testing runs from the next slot to unapply and stops after an impure slot whose written-back segments cannot be bounded. Shadow mode prunes nothing: it counts and records the fired slots in `fired`.
    pub(super) fn required_slot_cannot_unapply(
        &self,
        tid: TemplateId,
        w: &Word,
        last_slot: isize,
        fired: &mut Vec<usize>,
        scratch: &mut Option<LookaheadScratch>,
    ) -> bool {
        let mode = self.cfg.switches.required_slot_lookahead;
        if mode == RequiredSlotLookahead::Off {
            return false;
        }
        let census_start = crate::branch_census::enabled()
            .then(|| (self.budget.work_steps(), web_time::Instant::now()));
        let mut refused = false;
        let tables = self.slot_tables();
        let template_slots = tables.template_slots(tid);
        let tmpl = &self.g.templates[tid.0 as usize];
        let mut walk = SlotWalk::start();
        for j in (0..=last_slot).rev() {
            let j = j as usize;
            let slot_id = template_slots[j];
            if !slot_optional(&tmpl.slots[j]) && !fired.contains(&j) {
                let state = scratch.get_or_insert_with(|| {
                    LookaheadScratch::new(
                        crate::morph::transfer::segs_of(
                            self.g,
                            self.stratum.table,
                            &w.shape,
                            false,
                        )
                        .0,
                    )
                });
                if tables.cannot_unapply(tid, j, slot_id, j > 0, state, &mut walk) {
                    if mode == RequiredSlotLookahead::On {
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.record_at(
                                w,
                                Decision::RequiredSlotUnfilled {
                                    template: tid,
                                    slot: j,
                                    analysis: true,
                                },
                            );
                        }
                        refused = true;
                        break;
                    }
                    fired.push(j);
                    required_slots::shadow_fired();
                }
            }
            tables.advance(slot_id, j, &mut walk);
            if !tables.can_walk_past(slot_id, j) {
                break;
            }
        }
        if let Some((work0, t0)) = census_start {
            crate::branch_census::record_required_slot(
                (self.budget.work_steps() - work0) as u64,
                t0.elapsed().as_nanos() as u64,
                refused,
            );
        }
        refused
    }

    /// Shadow: a rule of slot `slot` unapplied under a partial for which that slot had fired.
    pub(super) fn shadow_violated(&self, fired: &[usize], slot: usize) {
        if fired.contains(&slot) {
            required_slots::shadow_violated();
        }
    }

    /// Shadow: a template walk completed with `fired` slots on its path.
    pub(super) fn shadow_completed(&self, fired: &[usize]) {
        for _ in fired {
            required_slots::shadow_completed_under_fired();
        }
    }

    /// The look-ahead for every live template passing through `node`, on the word `w` that reached it: a failing template is marked dead (returned, to be undone on leaving the node), and in shadow mode a template's newly fired slots are returned as the fired sets below this node.
    pub(super) fn shared_look_ahead(
        &self,
        node: &SlotTrieNode,
        w: &Word,
        walk: &mut TrieWalk,
        fired: &[Vec<usize>],
        scratch: &mut Option<LookaheadScratch>,
    ) -> (Vec<usize>, Option<Vec<Vec<usize>>>) {
        let mut marked = Vec::new();
        if self.cfg.switches.required_slot_lookahead == RequiredSlotLookahead::Off {
            return (marked, None);
        }
        let mut fired_here: Option<Vec<Vec<usize>>> = None;
        for &pos in &node.below {
            if !walk.live(pos) {
                continue;
            }
            let tid = self.stratum.templates[pos];
            let last_slot =
                self.g.templates[tid.0 as usize].slots.len() as isize - 1 - node.depth as isize;
            let mut template_fired = fired_of(fired, pos).to_vec();
            if self.required_slot_cannot_unapply(tid, w, last_slot, &mut template_fired, scratch) {
                walk.dead[pos] = true;
                marked.push(pos);
            } else if template_fired.len() != fired_of(fired, pos).len() {
                let all = fired_here.get_or_insert_with(|| {
                    let mut all = fired.to_vec();
                    all.resize(walk.admitted.len(), Vec::new());
                    all
                });
                all[pos] = template_fired;
            }
        }
        (marked, fired_here)
    }
}

#[cfg(test)]
mod required_slot_lookahead_tests;
#[cfg(test)]
mod required_slot_order_tests;
#[cfg(test)]
mod required_slot_review_tests;
