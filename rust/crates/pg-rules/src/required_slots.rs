//! The required-slot look-ahead of the analysis affix-template walk (C# `RequiredSlotMaterial`, machine #575).
//!
//! `embed` adds the order, edge and window tests of machine #576.
//!
//! A necessary condition for a required template slot to unapply later in a walk: some allomorph of
//! some rule in the slot must have every inserted segment unify with a segment of the shape.
//!
//! Soundness. The analysis pattern of an allomorph holds one top-level constraint per inserted
//! segment, and the rule can only unapply if each constraint unifies with a segment node of the
//! shape. A rule is pure when every right-hand action copies an input part or inserts material and
//! every left-hand part holding a segment is copied and must capture at least one. Then
//! `generate_shape` only copies input nodes and never untruncates a segment. A constraint that
//! unifies with no node of the shape unifies with none after any number of pure unapplications.
//! Inside one template walk only that template's slot rules run, and the stratum's phonological
//! rules ran before the walk. The test for slot j is therefore used only when every slot still to be
//! walked after j is pure. Optional nodes count as present because the matcher can match them. A
//! null affix, a rule that is not an affix process and an allomorph whose analysis pattern did not
//! build leave the slot unprunable.

mod cover;
mod embed;

use std::cell::Cell;

#[cfg(test)]
use pg_fst::Segment;
use pg_grammar_model::model::{Grammar, MRuleId, MorphRuleDef, TableId, TemplateId};
use rustc_hash::FxHashMap;

pub use self::cover::{hosting_templates, target_unreachable, unfillable_required_slot};
use self::embed::{
    all_present, all_present_masked, embeds, embeds_masked, AllomorphSummary, SlotQueryKey,
    SlotVerdict, UNBOUNDED,
};
pub(crate) use self::embed::{LookaheadScratch, SlotWalk};
use crate::cache::{owning_table_for_morpheme, RuleCache};
use crate::grammar_facts::{is_ordered_allomorph, is_pure_allomorph};
use crate::morph::analysis_affix::build_analysis_lhs_for;

/// Interned flat-constraint lane vector shared across all templates' required slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ConstraintId(u32);

/// Interned summary of a template slot keyed by `slot.rules` (independent of `slot.optional`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SlotSummaryId(u32);

/// How the analysis template walk uses the look-ahead (C# `RequiredSlotLookaheadMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RequiredSlotLookahead {
    /// The look-ahead is not evaluated.
    Off,
    /// It is evaluated and counted (`take_shadow`), never pruning.
    Shadow,
    /// It prunes template partials.
    #[default]
    On,
}

/// Counts of the shadow mode; any `violated` or `completed_under_fired` is a soundness failure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookaheadShadow {
    /// The test was true for a required slot.
    pub fired: u64,
    /// A rule of a fired slot then unapplied under that partial.
    pub violated: u64,
    /// A template walk completed with a fired slot on its path.
    pub completed_under_fired: u64,
}

thread_local! {
    static SHADOW: Cell<LookaheadShadow> = const { Cell::new(LookaheadShadow { fired: 0, violated: 0, completed_under_fired: 0 }) };
}

/// Returns and clears this thread's shadow counts.
pub fn take_shadow() -> LookaheadShadow {
    SHADOW.with(|c| c.replace(LookaheadShadow::default()))
}

pub(crate) fn shadow_fired() {
    SHADOW.with(|c| {
        let mut s = c.get();
        s.fired += 1;
        c.set(s);
    });
}

pub(crate) fn shadow_violated() {
    SHADOW.with(|c| {
        let mut s = c.get();
        s.violated += 1;
        c.set(s);
    });
}

pub(crate) fn shadow_completed_under_fired() {
    SHADOW.with(|c| {
        let mut s = c.get();
        s.completed_under_fired += 1;
        c.set(s);
    });
}

/// Canonicalized look-ahead tables shared across every template in a grammar.
#[derive(Default)]
pub(crate) struct RequiredSlotTables {
    constraints: Vec<Vec<u64>>,
    slots: Vec<SlotSummary>,
    templates: Vec<Box<[SlotSummaryId]>>,
}

#[derive(Default)]
struct SlotSummary {
    impure: bool,
    /// True when some rule can reorder or repeat the nodes it copies.
    unordered: bool,
    may_always_unapply: bool,
    reach_left: usize,
    reach_right: usize,
    allomorphs: Vec<AllomorphSummary>,
}

impl RequiredSlotTables {
    pub(crate) fn build(g: &Grammar, cache: Option<&RuleCache>) -> Self {
        let mut builder = TablesBuilder::default();
        let templates = (0..g.templates.len())
            .map(|t| builder.intern_template(g, TemplateId(t as u32), cache))
            .collect();
        builder.finish(templates)
    }

    #[cfg(test)]
    pub(crate) fn build_one(g: &Grammar, tid: TemplateId, cache: Option<&RuleCache>) -> Self {
        let mut builder = TablesBuilder::default();
        let template = builder.intern_template(g, tid, cache);
        builder.finish(vec![template])
    }

    pub(crate) fn template_slots(&self, tid: TemplateId) -> &[SlotSummaryId] {
        &self.templates[tid.0 as usize]
    }

    /// Whether every rule of the slot is pure, so unapplying it leaves the segments needed by earlier slots no easier to find.
    pub(crate) fn is_pure(&self, slot: SlotSummaryId) -> bool {
        !self.slots[slot.0 as usize].impure
    }

    /// Records that the slot is the next one to unapply, so the slots before it are tested against what it can leave of the shape.
    pub(crate) fn advance(&self, slot: SlotSummaryId, walk: &mut SlotWalk) {
        let summary = &self.slots[slot.0 as usize];
        walk.advance(!summary.unordered, summary.reach_left, summary.reach_right);
    }

    /// True if no allomorph of the slot can unapply to a word with these segments, provided every slot walked between the word and this one is pure. When the slot can unapply, is ordered, and `has_earlier_slot` is true, narrows the window of `walk` for the slots before it. Each shape node tested costs one work unit; on exhaustion the answer is `false` and nothing is cached.
    pub(crate) fn cannot_unapply(
        &self,
        slot: SlotSummaryId,
        has_earlier_slot: bool,
        scratch: &mut LookaheadScratch,
        walk: &mut SlotWalk,
    ) -> bool {
        let summary = &self.slots[slot.0 as usize];
        if summary.may_always_unapply {
            return false;
        }
        let ordered = walk.is_ordered();
        // Narrowing the window needs every passing allomorph, not the first, and only helps a slot that has slots before it in the walk.
        let narrow = ordered && !summary.unordered && has_earlier_slot;
        let key = SlotQueryKey::new(slot, walk, scratch.segs.len());
        if let Some(&verdict) = scratch.verdicts.get(&key) {
            match verdict {
                SlotVerdict::Fail => return true,
                SlotVerdict::PassAny if !narrow => return false,
                SlotVerdict::Pass { lo, hi } => {
                    if narrow {
                        walk.narrow(lo, hi);
                    }
                    return false;
                }
                SlotVerdict::PassAny => {}
            }
        }
        let segs = &scratch.segs;
        let min_lo = walk.lo().max(-1);
        let max_hi = walk.hi().min(segs.len() as isize);
        let (mut new_lo, mut new_hi) = (isize::MAX, -1);
        let mut any = false;
        for allomorph in &summary.allomorphs {
            let found = if ordered {
                let res = match scratch.index.as_mut() {
                    Some(index) => embeds_masked(allomorph, index, segs, walk, &self.constraints),
                    None => embeds(allomorph, segs, walk, &self.constraints),
                };
                match res {
                    None => return false,
                    Some(embedding) => embedding,
                }
            } else {
                let res = match scratch.index.as_mut() {
                    Some(index) => all_present_masked(allomorph, index, segs, &self.constraints),
                    None => all_present(allomorph, segs, &self.constraints),
                };
                match res {
                    None => return false,
                    Some(true) => Some(embed::Embedding {
                        prefix_end: -1,
                        suffix_start: isize::MAX,
                    }),
                    Some(false) => None,
                }
            };
            let Some(embedding) = found else {
                continue;
            };
            if !narrow {
                scratch.verdicts.insert(key, SlotVerdict::PassAny);
                return false;
            }
            any = true;
            new_lo = new_lo.min(if allomorph.pre > 0 {
                embedding.prefix_end
            } else {
                walk.lo()
            });
            new_hi = new_hi.max(if allomorph.post > 0 {
                embedding.suffix_start
            } else {
                walk.hi()
            });
            // Stop once the effective window cannot widen further.
            if new_lo <= min_lo && new_hi >= max_hi {
                break;
            }
        }
        if !any {
            scratch.verdicts.insert(key, SlotVerdict::Fail);
            return true;
        }
        let lo = new_lo.max(-1);
        let hi = new_hi.min(segs.len() as isize);
        scratch.verdicts.insert(key, SlotVerdict::Pass { lo, hi });
        walk.narrow(lo, hi);
        false
    }
}

/// The look-ahead tables of one template, built once from the grammar.
pub struct RequiredSlotMaterial {
    #[cfg(test)]
    tables: RequiredSlotTables,
}

impl RequiredSlotMaterial {
    #[cfg(test)]
    pub(crate) fn build(g: &Grammar, tid: TemplateId, cache: Option<&RuleCache>) -> Self {
        RequiredSlotMaterial {
            tables: RequiredSlotTables::build_one(g, tid, cache),
        }
    }

    #[cfg(test)]
    pub(crate) fn is_pure(&self, slot: usize) -> bool {
        self.tables.is_pure(self.tables.templates[0][slot])
    }

    #[cfg(test)]
    pub(crate) fn advance(&self, slot: usize, walk: &mut SlotWalk) {
        self.tables.advance(self.tables.templates[0][slot], walk);
    }

    #[cfg(test)]
    pub(crate) fn cannot_unapply(
        &self,
        slot: usize,
        segs: &[Segment],
        walk: &mut SlotWalk,
    ) -> bool {
        let mut scratch = LookaheadScratch::new(segs.to_vec());
        self.tables
            .cannot_unapply(self.tables.templates[0][slot], slot > 0, &mut scratch, walk)
    }
}

#[derive(Default)]
struct TablesBuilder {
    constraints: Vec<Vec<u64>>,
    constraint_ids: FxHashMap<Vec<u64>, ConstraintId>,
    slots: Vec<SlotSummary>,
    slot_ids: FxHashMap<Box<[MRuleId]>, SlotSummaryId>,
}

impl TablesBuilder {
    fn finish(self, templates: Vec<Box<[SlotSummaryId]>>) -> RequiredSlotTables {
        RequiredSlotTables {
            constraints: self.constraints,
            slots: self.slots,
            templates,
        }
    }

    fn intern_constraint(&mut self, lanes: &[u64]) -> ConstraintId {
        if let Some(&id) = self.constraint_ids.get(lanes) {
            return id;
        }
        let id = ConstraintId(self.constraints.len() as u32);
        let owned = lanes.to_vec();
        self.constraints.push(owned.clone());
        self.constraint_ids.insert(owned, id);
        id
    }

    fn intern_template(
        &mut self,
        g: &Grammar,
        tid: TemplateId,
        cache: Option<&RuleCache>,
    ) -> Box<[SlotSummaryId]> {
        g.templates[tid.0 as usize]
            .slots
            .iter()
            .map(|slot| self.intern_slot(g, &slot.rules, cache))
            .collect()
    }

    fn intern_slot(
        &mut self,
        g: &Grammar,
        rules: &[MRuleId],
        cache: Option<&RuleCache>,
    ) -> SlotSummaryId {
        if let Some(&id) = self.slot_ids.get(rules) {
            return id;
        }
        let summary = self.summarize(g, rules, cache);
        let id = SlotSummaryId(self.slots.len() as u32);
        self.slots.push(summary);
        self.slot_ids.insert(rules.into(), id);
        id
    }

    fn summarize(
        &mut self,
        g: &Grammar,
        rules: &[MRuleId],
        cache: Option<&RuleCache>,
    ) -> SlotSummary {
        let mut summary = SlotSummary::default();
        for &rid in rules {
            let (morpheme, allos) = match &g.mrules[rid.0 as usize] {
                MorphRuleDef::AffixProcess(def) => (def.morpheme, &def.allomorphs),
                MorphRuleDef::Realizational(def) => (def.morpheme, &def.allomorphs),
                MorphRuleDef::Compounding(_) => {
                    summary.may_always_unapply = true;
                    summary.impure = true;
                    summary.unordered = true;
                    summary.reach_left = UNBOUNDED;
                    summary.reach_right = UNBOUNDED;
                    continue;
                }
            };
            let table = owning_table_for_morpheme(g, morpheme).unwrap_or(TableId(0));
            let cached_allos = cache.map(|c| c.facts().rule_affixes(rid));
            for (allo_idx, allo) in allos.iter().enumerate() {
                let (pure, ordered, owned_inserted);
                let inserted = match cached_allos {
                    Some(facts_allos) => match facts_allos.get(allo_idx) {
                        Some(af) => {
                            pure = af.is_pure;
                            ordered = af.is_ordered;
                            af.inserted_material.as_ref()
                        }
                        None => {
                            pure = false;
                            ordered = false;
                            None
                        }
                    },
                    None => {
                        pure = is_pure_allomorph(g, table, allo);
                        ordered = is_ordered_allomorph(allo);
                        owned_inserted = build_analysis_lhs_for(g, table, allo)
                            .ok()
                            .map(|lhs| lhs.inserted_material());
                        owned_inserted.as_ref()
                    }
                };
                summary.impure |= !pure;
                summary.unordered |= !pure || !ordered;
                let Some(inserted) = inserted else {
                    // The analysis pattern did not build, so the rule is never applied; stay conservative.
                    summary.may_always_unapply = true;
                    summary.impure = true;
                    summary.unordered = true;
                    summary.reach_left = UNBOUNDED;
                    summary.reach_right = UNBOUNDED;
                    continue;
                };
                let (reach_left, reach_right) = if inserted.infix {
                    (UNBOUNDED, UNBOUNDED)
                } else {
                    (inserted.pre, inserted.post)
                };
                summary.reach_left = summary.reach_left.max(reach_left);
                summary.reach_right = summary.reach_right.max(reach_right);
                if inserted.sequence.is_empty() {
                    // A null affix inserts nothing to look for.
                    summary.may_always_unapply = true;
                } else {
                    let sequence = inserted
                        .sequence
                        .iter()
                        .map(|lanes| self.intern_constraint(lanes))
                        .collect();
                    summary.allomorphs.push(AllomorphSummary {
                        sequence,
                        pre: if inserted.infix { 0 } else { inserted.pre },
                        post: if inserted.infix { 0 } else { inserted.post },
                    });
                }
            }
        }
        // Order maximally-widening (pre == 0 && post == 0) first, then shortest sequences, and deduplicate.
        summary.allomorphs.sort_unstable_by(|a, b| {
            let a_full = a.pre == 0 && a.post == 0;
            let b_full = b.pre == 0 && b.post == 0;
            b_full
                .cmp(&a_full)
                .then_with(|| a.sequence.len().cmp(&b.sequence.len()))
                .then_with(|| a.pre.cmp(&b.pre))
                .then_with(|| a.post.cmp(&b.post))
                .then_with(|| a.sequence.cmp(&b.sequence))
        });
        summary.allomorphs.dedup();
        summary
    }
}

#[cfg(test)]
mod c1_tests;
