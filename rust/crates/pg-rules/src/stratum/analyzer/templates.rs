//! Template analysis: the battery of a stratum's templates, the shared slot walk and each slot's batch.

use super::{StratumAnalyzer, WordSink};
use crate::battery::{BatterySet, BatteryWord};
use crate::observations::{Decision, TemplateClause};
use crate::stratum::alt_index::{generalize_syn_fs, widen_syn_fs};
use crate::stratum::slot_trie::SlotTrieNode;
use crate::stratum::slot_trie::{fired_of, SlotTrie, TrieWalk};
use crate::stratum::{frontier_profile, slot_optional};
use crate::stratum::{RuleInvocationRole, RuleRef};
use crate::trace::{TemplateSlotOutcome, TemplateSlotStatus};
use crate::word::Word;
use crate::word_set::{Releasing, WordIndex};
use pg_grammar_model::model::{MRuleId, MorphRuleOrder, SlotDef, TemplateId};

impl StratumAnalyzer<'_, '_, '_, '_, '_, '_> {
    /// Run the template battery, then per stratum order interleave mrules and stream the template output when it changed the word, into `sink` (see `WordSink`) rather than returning an owned subtree.
    pub(super) fn apply_templates(&self, input: &Word, sink: &mut WordSink<'_>) {
        if self.over_budget() {
            self.cut(input);
            return;
        }
        if sink.done() || self.owes_impossible_partial(input) {
            return;
        }
        let _depth = frontier_profile::enabled().then(frontier_profile::DepthGuard::enter);
        // Reject an all-final battery before any template work.
        let owed_impossible = self.policy.owe_partial
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
            && self.policy.all_templates_final
            && !self
                .partial_lookahead()
                .may_unapply(self.g, self.stratum_id, &input.shape);
        if (self.policy.enforce || self.refine_applies(input) || owed_impossible)
            && input.flags.final_template_state == crate::word::FinalTemplateState::NonTemplate
            && self.policy.all_templates_final
        {
            if let Some(stats) = self.stats {
                stats.record_template_battery_skipped(
                    self.stratum_id,
                    crate::stats::Direction::Analysis,
                );
            }
            for &tid in &self.stratum.templates {
                self.record_template_ineligible(tid, input, TemplateClause::FinalPolicy);
            }
            return;
        }
        let in_key = input.dedup_key();
        // The battery's buffer is given back as this loop empties it.
        let (batch, _memory) = self.run_template_batch(input);
        let cooc = self
            .cache
            .and_then(|c| c.facts().exclude_anywhere())
            .filter(|ex| ex.has_allomorph_rules());
        let mut twins = super::twins::Twins::of(&batch, cooc);
        for (at, t) in Releasing::new(batch).enumerate() {
            if self.budget.word_capped() {
                self.cut(&t.into_word(input));
                break;
            }
            if sink.done() {
                break;
            }
            let t = t.into_word(input);
            let changed = t.dedup_key() != in_key;
            if !self.run_battery_word(&mut twins, at, &t, changed, &mut *sink) {
                break;
            }
        }
    }

    /// Search below one battery word: the rules the order applies to it, then the word itself when the templates changed it.
    pub(super) fn run_member(&self, t: &Word, changed: bool, sink: &mut WordSink<'_>) {
        match self.order {
            MorphRuleOrder::Linear => {
                self.apply_mrules(t, &mut *sink);
                if changed && !self.owes_impossible_partial(t) {
                    sink.push(t.clone());
                }
            }
            MorphRuleOrder::Unordered => {
                if changed {
                    self.apply_mrules(t, &mut *sink);
                    if !self.owes_impossible_partial(t) {
                        sink.push(t.clone());
                    }
                }
            }
        }
    }

    /// The template battery: non-disjunctive union of every affix template's output, deduped by key, each output stored against `input`.
    pub(super) fn run_template_batch<'i>(
        &self,
        input: &'i Word,
    ) -> (Vec<BatteryWord>, pg_fst::work::WordMemory) {
        if let Some(stats) = self.stats {
            stats.record_template_battery(self.stratum_id, crate::stats::Direction::Analysis);
        }
        // Tracing and final-template debt marking keep the per-template walk so shared slots never conflate owing and non-owing outputs.
        let may_owe = self
            .stratum
            .templates
            .iter()
            .any(|&tid| self.is_after_non_template(tid, input));
        let per_template: Vec<BatterySet<'i>> = if self.trace_mode.is_tree() || may_owe {
            let outputs: Vec<_> = self
                .stratum
                .templates
                .iter()
                .map(|&tid| self.analyze_template(tid, input))
                .collect();
            pg_cost::discount_bytes(
                outputs.capacity() * std::mem::size_of::<pg_fst::work::WordMemory>(),
            );
            outputs
        } else {
            self.shared_slot_battery(input)
        };
        // Each template's words are already distinct by key, so the first template with any is the union so far and the rest merge into it; copying it into a second set would hold every word twice.
        let mut per_template = per_template.into_iter();
        let mut union = per_template
            .find(|words| !words.is_empty())
            .unwrap_or_else(|| BatterySet::new(input));
        for template_out in per_template {
            // Each template's set shrinks as the union grows, and is gone once merged.
            let (template_words, _template_memory) = template_out.into_stored();
            for w in Releasing::new(template_words) {
                if self.budget.word_capped() {
                    self.cut(&w.into_word(input));
                    break;
                }
                let key = w.dedup_key(input);
                match union.position(&key) {
                    // WordKey ignores syntactic features, so a collision retains their existing generalization.
                    Some(idx) => {
                        let retained = union.get_mut(idx);
                        widen_syn_fs(retained.syn_fs_mut(), w.syn_fs(), &|f| {
                            self.g.syn_features.mask(f)
                        });
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.merged(&w.into_word(input), retained.trace(input), true);
                        }
                    }
                    None => union.push_new(&key, w),
                }
            }
        }
        let (out, memory) = union.into_stored();
        if frontier_profile::enabled() {
            let bytes = out.iter().map(|w| w.estimated_bytes(input)).sum();
            frontier_profile::record_template(out.len(), bytes);
        }
        (out, memory)
    }

    /// Required syntactic features gate admission; only slot analysis changes output features.
    pub(super) fn analyze_template<'i>(&self, tid: TemplateId, input: &'i Word) -> BatterySet<'i> {
        if !self.template_admits(tid, input) {
            return BatterySet::new(input);
        }
        let tmpl = &self.g.templates[tid.0 as usize];
        // Fires once per `Apply`, right after the required-syn-FS gate and before the slot walk.
        let node_parent = input.trace.unwrap_or(self.parent);
        if self.trace_mode.is_tree() {
            self.trace.begin_unapply_template(node_parent, tid, input);
        }
        let mut out = BatterySet::new(input);
        let slot_outcomes =
            (self.trace_mode.is_tree() && self.trace.captures_details()).then(Vec::new);
        let last_slot = tmpl.slots.len() as isize - 1;
        let mut fired = Vec::new();
        if self.required_slot_cannot_unapply(tid, input, last_slot, &mut fired, &mut None) {
            self.end_unapply_template(tid, input, false, None);
            return BatterySet::new(input);
        }
        // Descend from the last slot; a final template after a non-template rule marks outputs that applied at least one slot.
        if self.is_after_non_template(tid, input) && !input.flags.needs_partial() {
            let mut owing = input.clone();
            owing.flags.set_needs_partial(true);
            self.template_unapply_slots(
                tid,
                &owing,
                last_slot,
                &mut out,
                slot_outcomes,
                fired,
                Some(input),
            );
        } else {
            self.template_unapply_slots(
                tid,
                input,
                last_slot,
                &mut out,
                slot_outcomes,
                fired,
                None,
            );
        }
        out
    }

    /// Per-template `analyze_template` outputs, running each shared slot batch once (divergence 095).
    pub(super) fn shared_slot_battery<'i>(&self, input: &'i Word) -> Vec<BatterySet<'i>> {
        let trie = match self.cache {
            Some(cache) => cache.slot_trie(self.stratum_id),
            None => self
                .fallback_slot_trie
                .get_or_init(|| SlotTrie::build(self.g, &self.stratum.templates)),
        };
        let admitted: Vec<bool> = self
            .stratum
            .templates
            .iter()
            .map(|&tid| self.template_admits(tid, input))
            .collect();
        let outs: Vec<_> = (0..admitted.len())
            .map(|_| BatterySet::new(input))
            .collect();
        pg_cost::discount_bytes(outs.capacity() * std::mem::size_of::<pg_fst::work::WordMemory>());
        let mut walk = TrieWalk {
            dead: vec![false; admitted.len()],
            outs,
            admitted,
        };
        if walk.admitted.iter().any(|&a| a) {
            self.walk_slot_trie(trie, SlotTrie::ROOT, input, &mut walk, &[], true, &mut None);
        }
        walk.outs
    }

    /// `template_unapply_slots` for every live template below `node`; `entered` is false on an optional skip. A template that fails the look-ahead on `w` is dead below this node while its siblings go on (divergence 110).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn walk_slot_trie(
        &self,
        trie: &SlotTrie,
        node: usize,
        w: &Word,
        walk: &mut TrieWalk<'_>,
        fired: &[Vec<usize>],
        entered: bool,
        scratch: &mut Option<crate::required_slots::LookaheadScratch>,
    ) {
        if entered && self.over_budget() {
            self.cut(w);
            return;
        }
        let here = &trie.nodes[node];
        let (marked, fired_here) = self.shared_look_ahead(here, w, walk, fired, scratch);
        let fired = fired_here.as_deref().unwrap_or(fired);
        for &pos in &here.terminal {
            if walk.admitted[pos] && !walk.dead[pos] {
                self.shadow_completed(fired_of(fired, pos));
                walk.outs[pos].insert(w, self.trace_mode.recorder());
            }
        }
        for &child in &here.children {
            let served = trie.nodes[child]
                .below
                .iter()
                .filter(|&&pos| walk.live(pos))
                .count();
            if served == 0 {
                continue;
            }
            let slot = trie.slot(self.g, child);
            if self.slot_fully_excluded(slot) {
                // The batch would be empty; an optional slot is passed over, a required one ends the path.
                let optional = slot_optional(slot);
                self.observe_shared_slot(&trie.nodes[child], walk, w, optional);
                if optional {
                    self.walk_slot_trie(trie, child, w, walk, fired, false, scratch);
                }
                continue;
            }
            if self.slot_fully_dead(slot) {
                if let Some(recorder) = self.trace_mode.recorder() {
                    if !self.over_budget() {
                        if recorder.is_saturated() {
                            recorder.note_skipped_replay();
                        } else {
                            self.replay_dead_slot_batch(slot, w);
                        }
                    }
                }
                let optional = slot_optional(slot);
                self.observe_shared_slot(&trie.nodes[child], walk, w, optional);
                if optional {
                    self.walk_slot_trie(trie, child, w, walk, fired, false, scratch);
                }
                continue;
            }
            if !pg_fst::work::consume() {
                self.cut(w);
                break;
            }
            if crate::branch_census::enabled() {
                crate::branch_census::record_template_work(1);
            }
            if served > 1 {
                if let Some(stats) = self.stats {
                    stats.record_shared_slot_batch(
                        self.stratum_id,
                        crate::stats::Direction::Analysis,
                        served as u64 - 1,
                    );
                }
            }
            for (ow, _) in self.apply_slot_batch(slot, w) {
                for &pos in &trie.nodes[child].below {
                    let slot_index = self.g.templates[self.stratum.templates[pos].0 as usize]
                        .slots
                        .len()
                        - trie.nodes[child].depth;
                    self.shadow_violated(fired_of(fired, pos), slot_index);
                }
                self.walk_slot_trie(trie, child, &ow, walk, fired, true, &mut None);
            }
            if slot_optional(slot) {
                self.observe_shared_slot(&trie.nodes[child], walk, w, true);
                self.walk_slot_trie(trie, child, w, walk, fired, false, scratch);
            } else {
                self.observe_shared_slot(&trie.nodes[child], walk, w, false);
            }
        }
        for pos in marked {
            walk.dead[pos] = false;
        }
    }

    pub(super) fn observe_shared_slot(
        &self,
        node: &SlotTrieNode,
        walk: &TrieWalk<'_>,
        word: &Word,
        optional: bool,
    ) {
        if let Some(recorder) = self.trace_mode.recorder() {
            if self.budget.search_stopped() {
                self.cut(word);
                return;
            }
            for &pos in &node.below {
                if !walk.live(pos) {
                    continue;
                }
                let template = self.stratum.templates[pos];
                let slot = self.g.templates[template.0 as usize].slots.len() - node.depth;
                recorder.record_at(
                    word,
                    if optional {
                        Decision::OptionalSlotSkipped {
                            template,
                            slot,
                            analysis: true,
                        }
                    } else {
                        Decision::RequiredSlotUnfilled {
                            template,
                            slot,
                            analysis: true,
                        }
                    },
                );
            }
        }
    }

    /// Fires `EndUnapplyTemplate` against `w`'s own resolved cursor, if tracing is on at all.
    pub(super) fn end_unapply_template(
        &self,
        tid: TemplateId,
        w: &Word,
        unapplied: bool,
        slot_outcomes: Option<&[TemplateSlotOutcome]>,
    ) {
        if self.trace_mode.is_tree() {
            let node_parent = w.trace.unwrap_or(self.parent);
            if let Some(slot_outcomes) = slot_outcomes.filter(|_| self.trace.captures_details()) {
                self.trace.end_unapply_template_with_slots(
                    node_parent,
                    tid,
                    w,
                    unapplied,
                    slot_outcomes,
                );
            } else {
                self.trace
                    .end_unapply_template(node_parent, tid, w, unapplied);
            }
        }
    }

    /// From `index` down, unapply each slot's rule batch and recurse into earlier slots; a non-optional slot forces a return, since its material had to be consumed here.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn template_unapply_slots(
        &self,
        tid: TemplateId,
        in_word: &Word,
        index: isize,
        out: &mut BatterySet<'_>,
        mut slot_outcomes: Option<Vec<TemplateSlotOutcome>>,
        fired: Vec<usize>,
        unchanged: Option<&Word>,
    ) {
        if self.over_budget() {
            self.cut(in_word);
            return;
        }
        let tmpl = &self.g.templates[tid.0 as usize];
        let mut i = index;
        while i >= 0 {
            if !pg_fst::work::consume() {
                self.cut(in_word);
                return;
            }
            if crate::branch_census::enabled() {
                crate::branch_census::record_template_work(1);
            }
            let slot = &tmpl.slots[i as usize];
            let slot_index = i as usize;
            for (ow, rid) in self.apply_slot_batch(slot, in_word) {
                let mut applied_outcomes = slot_outcomes.clone();
                if let Some(outcomes) = &mut applied_outcomes {
                    outcomes.push(TemplateSlotOutcome {
                        slot_index,
                        status: TemplateSlotStatus::Applied,
                        selected_rule: Some(rid),
                    });
                }
                self.shadow_violated(&fired, slot_index);
                let mut ow_fired = fired.clone();
                if self.required_slot_cannot_unapply(tid, &ow, i - 1, &mut ow_fired, &mut None) {
                    self.end_unapply_template(tid, &ow, false, None);
                    continue;
                }
                self.template_unapply_slots(tid, &ow, i - 1, out, applied_outcomes, ow_fired, None);
            }
            if !slot_optional(slot) {
                // This level's `in_word` could not get past a non-optional slot.
                if let Some(recorder) = self.trace_mode.recorder() {
                    if self.budget.search_stopped() {
                        self.cut(in_word);
                    } else {
                        recorder.record_at(
                            in_word,
                            Decision::RequiredSlotUnfilled {
                                template: tid,
                                slot: slot_index,
                                analysis: true,
                            },
                        );
                    }
                }
                if let Some(outcomes) = &mut slot_outcomes {
                    outcomes.push(TemplateSlotOutcome {
                        slot_index,
                        status: TemplateSlotStatus::RequiredUnfilled,
                        selected_rule: None,
                    });
                    outcomes.extend((0..slot_index).map(|not_reached| TemplateSlotOutcome {
                        slot_index: not_reached,
                        status: TemplateSlotStatus::NotReached,
                        selected_rule: None,
                    }));
                    outcomes.sort_by_key(|outcome| outcome.slot_index);
                }
                self.end_unapply_template(tid, in_word, false, slot_outcomes.as_deref());
                return;
            }
            if let Some(outcomes) = &mut slot_outcomes {
                outcomes.push(TemplateSlotOutcome {
                    slot_index,
                    status: TemplateSlotStatus::OptionalSkipped,
                    selected_rule: None,
                });
            }
            i -= 1;
        }
        // Fell through every slot: all optional, or consumed.
        if let Some(outcomes) = &mut slot_outcomes {
            outcomes.sort_by_key(|outcome| outcome.slot_index);
        }
        let emit = unchanged.unwrap_or(in_word);
        self.end_unapply_template(tid, emit, true, slot_outcomes.as_deref());
        self.shadow_completed(&fired);
        out.insert(emit, self.trace_mode.recorder());
    }

    /// Replays all admitted dead rules in `slot` for rejection-observer events without work charges or stats.
    fn replay_dead_slot_batch(&self, slot: &SlotDef, in_word: &Word) {
        let dead_dispatch = self.dispatch_shape(in_word);
        for &rid in &slot.rules {
            if self.rule_admitted(RuleRef::MRule(rid)) && self.is_rule_dead(rid) {
                self.replay_dead_rule(
                    rid,
                    in_word,
                    RuleInvocationRole::TemplateSlot,
                    dead_dispatch.as_ref(),
                );
            }
        }
    }

    /// One slot's non-disjunctive `RuleBatch`: the deduped union of its alternative rules' outputs.
    pub(super) fn apply_slot_batch(&self, slot: &SlotDef, in_word: &Word) -> Vec<(Word, MRuleId)> {
        let mut seen = WordIndex::default();
        let mut out: Vec<(Word, MRuleId)> = Vec::new();
        let rules: Vec<MRuleId> = slot
            .rules
            .iter()
            .copied()
            .filter(|&id| self.rule_admitted(RuleRef::MRule(id)))
            .collect();
        let live_count = rules.iter().filter(|&&id| !self.is_rule_dead(id)).count();
        if let Some(stats) = self.stats {
            stats.record_slot_batch(
                self.stratum_id,
                crate::stats::Direction::Analysis,
                live_count as u64,
            );
        }
        let dispatch = self.dispatch_shape(in_word);
        let dead_dispatch = (self
            .trace_mode
            .recorder()
            .is_some_and(|r| !r.is_saturated())
            && live_count < rules.len())
        .then(|| self.dispatch_shape(in_word));
        let mut skipped_saturated = false;
        for &rid in &rules {
            if self.is_rule_dead(rid) {
                if let Some(recorder) = self.trace_mode.recorder() {
                    if !self.over_budget() {
                        if recorder.is_saturated() {
                            if !skipped_saturated {
                                skipped_saturated = true;
                                recorder.note_skipped_replay();
                            }
                        } else {
                            self.replay_dead_rule(
                                rid,
                                in_word,
                                RuleInvocationRole::TemplateSlot,
                                dead_dispatch.as_ref().and_then(Option::as_ref),
                            );
                        }
                    }
                }
                continue;
            }
            for w in self.apply_one_mrule(
                rid,
                in_word,
                RuleInvocationRole::TemplateSlot,
                dispatch.as_ref(),
            ) {
                let key = w.dedup_key();
                match seen.find(&key, |at| &out[at].0) {
                    // Same FS-blind collapse as `run_template_batch_raw`, one slot rule down: widen rather than drop.
                    Some(idx) => {
                        if let Some(recorder) = self.trace_mode.recorder() {
                            recorder.merged(&w, out[idx].0.trace, true);
                        }
                        generalize_syn_fs(&mut out[idx].0, &w, &|f| self.g.syn_features.mask(f))
                    }
                    None => {
                        seen.insert(&key, out.len());
                        // Retain the first dedup representative's producer, without asserting unique provenance.
                        out.push((w, rid));
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod template_analysis_tests;
#[cfg(test)]
mod template_slot_sharing_tests;
