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

//! Supply. An impure slot whose rules only copy, insert, and untruncate finitely many segment
//! nodes with known constraints is walked past as a supplier (matching machine supply-set
//! look-ahead). Each missing required constraint must be covered by a walked supplier whose
//! restored constraint unifies with it, and total missing constraints cannot exceed the summed
//! budget of the covering suppliers. Once a supplier is walked, order, edge window, and reach no
//! longer hold, so only unordered presence with the supplier budget runs.

mod cover;
mod embed;

use std::cell::Cell;

#[cfg(test)]
use pg_fst::Segment;
use pg_grammar_model::chardef::CharDefKind;
use pg_grammar_model::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, OutputAction, PartRef, PatternNode, TableId,
    TemplateId,
};
use rustc_hash::{FxHashMap, FxHashSet};

pub use self::cover::{hosting_templates, target_unreachable, unfillable_required_slot};
use self::embed::{
    all_present, all_present_masked, embeds, embeds_masked, find_first_unmasked, AllomorphSummary,
    SlotQueryKey, SlotVerdict, UNBOUNDED,
};
pub(crate) use self::embed::{LookaheadScratch, SlotWalk};
use crate::cache::{owning_table_for_morpheme, RuleCache};
use crate::grammar_facts::{is_ordered_allomorph, min_segments, restored_segments};
use crate::morph::analysis_affix::build_analysis_lhs_for;

/// Templates with more slots than this cannot record higher-indexed supplier slots in `SlotWalk::suppliers`.
const MAX_SUPPLIER_SLOTS: usize = 64;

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

/// Per-template supplier-coverage lookup; empty when the template has no supplier slots.
#[derive(Default)]
struct TemplateCover {
    /// Supplier slot bits whose supply contains a wildcard constraint covering every required segment.
    wildcard_all: u64,
    /// Per slot index, supplier slot bits whose owning table differs from the slot's table (conservative wildcard).
    wildcard_by_slot: Vec<u64>,
    /// For each constraint in a slot sitting behind a supplier, the supplier slot bits whose supply unifies with it.
    by_constraint: FxHashMap<ConstraintId, u64>,
}

impl TemplateCover {
    fn cover_of(&self, slot_index: usize, cid: ConstraintId) -> u64 {
        self.wildcard_all
            | self.wildcard_by_slot.get(slot_index).copied().unwrap_or(0)
            | self.by_constraint.get(&cid).copied().unwrap_or(0)
    }
}

/// Canonicalized look-ahead tables shared across every template in a grammar.
#[derive(Default)]
pub(crate) struct RequiredSlotTables {
    constraints: Vec<Vec<u64>>,
    slots: Vec<SlotSummary>,
    templates: Vec<Box<[SlotSummaryId]>>,
    template_cover: Vec<TemplateCover>,
}

#[derive(Default)]
struct SlotSummary {
    impure: bool,
    /// True when every rule only copies, inserts, and restores finitely many segment nodes with known constraints.
    suppliable: bool,
    /// Most segment nodes any allomorph of the slot can write back via untruncation.
    budget: usize,
    /// Common owning table of every rule in the slot, or `None` when empty or mixed.
    table: Option<TableId>,
    /// Constraints of the segment nodes untruncation can write back (`None` covers any required constraint).
    supply: Box<[Option<ConstraintId>]>,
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
    #[cfg(test)]
    pub(crate) fn is_pure(&self, slot: SlotSummaryId) -> bool {
        !self.slots[slot.0 as usize].impure
    }

    /// Whether the slot is impure with bounded, known written-back segments and fits in `SlotWalk::suppliers`.
    fn is_supplier(&self, slot: SlotSummaryId, slot_index: usize) -> bool {
        let summary = &self.slots[slot.0 as usize];
        summary.impure && summary.suppliable && slot_index < MAX_SUPPLIER_SLOTS
    }

    /// Whether the walk may continue past the slot: it is pure, or a supplier whose written-back segments are tracked in `walk`.
    pub(crate) fn can_walk_past(&self, slot: SlotSummaryId, slot_index: usize) -> bool {
        !self.slots[slot.0 as usize].impure || self.is_supplier(slot, slot_index)
    }

    /// Records that the slot is the next one to unapply, so the slots before it are tested against what it can leave of the shape.
    pub(crate) fn advance(&self, slot: SlotSummaryId, slot_index: usize, walk: &mut SlotWalk) {
        let summary = &self.slots[slot.0 as usize];
        if self.is_supplier(slot, slot_index) {
            walk.add_supplier(slot_index);
        }
        walk.advance(!summary.unordered, summary.reach_left, summary.reach_right);
    }

    /// True if no allomorph of the slot can unapply to a word with these segments, provided every slot walked between the word and this one is pure or a tracked supplier. When the slot can unapply, is ordered, and `has_earlier_slot` is true, narrows the window of `walk` for the slots before it. Each shape node tested costs one work unit; on exhaustion the answer is `false` and nothing is cached.
    pub(crate) fn cannot_unapply(
        &self,
        tid: TemplateId,
        slot_index: usize,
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
        let suppliers = walk.suppliers();
        // Narrowing the window needs every passing allomorph, not the first, and only helps a slot that has slots before it in the walk.
        let narrow = ordered && !summary.unordered && has_earlier_slot;
        let key = SlotQueryKey::new(tid, slot, walk, scratch.segs.len());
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
        let min_lo = walk.lo().max(-1);
        let max_hi = walk.hi().min(scratch.segs.len() as isize);
        let (mut new_lo, mut new_hi) = (isize::MAX, -1);
        let mut any = false;
        for allomorph in &summary.allomorphs {
            let found = if ordered {
                let segs = &scratch.segs;
                let res = match scratch.index.as_mut() {
                    Some(index) => embeds_masked(allomorph, index, segs, walk, &self.constraints),
                    None => embeds(allomorph, segs, walk, &self.constraints),
                };
                match res {
                    None => return false,
                    Some(embedding) => embedding,
                }
            } else if suppliers == 0 {
                let segs = &scratch.segs;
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
            } else {
                match self.all_present_with_supply(tid, slot_index, allomorph, scratch, suppliers) {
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
        let hi = new_hi.min(scratch.segs.len() as isize);
        scratch.verdicts.insert(key, SlotVerdict::Pass { lo, hi });
        walk.narrow(lo, hi);
        false
    }

    fn all_present_with_supply(
        &self,
        tid: TemplateId,
        slot_index: usize,
        allomorph: &AllomorphSummary,
        scratch: &mut LookaheadScratch,
        suppliers: u64,
    ) -> Option<bool> {
        let cover = &self.template_cover[tid.0 as usize];
        let segs = &scratch.segs;
        let mut missing = 0usize;
        let mut covering = 0u64;
        for &cid in &*allomorph.sequence {
            let found = match scratch.index.as_mut() {
                Some(index) => {
                    index.first_match(cid, 0, segs.len(), None, segs, &self.constraints)?
                }
                None => find_first_unmasked(cid, segs, &self.constraints)?,
            };
            if found.is_some() {
                continue;
            }
            let coverable = cover.cover_of(slot_index, cid) & suppliers;
            if coverable == 0 {
                return Some(false);
            }
            missing += 1;
            covering |= coverable;
        }
        if missing == 0 {
            return Some(true);
        }
        Some(missing <= self.supplier_budget(tid, covering))
    }

    fn supplier_budget(&self, tid: TemplateId, mut covering: u64) -> usize {
        let slots = self.template_slots(tid);
        let mut budget = 0usize;
        while covering != 0 {
            let idx = covering.trailing_zeros() as usize;
            budget = budget.saturating_add(self.slots[slots[idx].0 as usize].budget);
            covering &= covering - 1;
        }
        budget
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
    pub(crate) fn can_walk_past(&self, slot: usize) -> bool {
        self.tables
            .can_walk_past(self.tables.templates[0][slot], slot)
    }

    #[cfg(test)]
    pub(crate) fn advance(&self, slot: usize, walk: &mut SlotWalk) {
        self.tables
            .advance(self.tables.templates[0][slot], slot, walk);
    }

    #[cfg(test)]
    pub(crate) fn cannot_unapply(
        &self,
        slot: usize,
        segs: &[Segment],
        walk: &mut SlotWalk,
    ) -> bool {
        let mut scratch = LookaheadScratch::new(segs.to_vec());
        self.tables.cannot_unapply(
            TemplateId(0),
            slot,
            self.tables.templates[0][slot],
            slot > 0,
            &mut scratch,
            walk,
        )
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
        let template_cover = templates
            .iter()
            .map(|slots| self.build_cover(slots))
            .collect();
        RequiredSlotTables {
            constraints: self.constraints,
            slots: self.slots,
            templates,
            template_cover,
        }
    }

    fn build_cover(&self, template_slots: &[SlotSummaryId]) -> TemplateCover {
        let suppliers: Vec<usize> = template_slots
            .iter()
            .enumerate()
            .take(MAX_SUPPLIER_SLOTS)
            .filter_map(|(idx, &sid)| {
                let s = &self.slots[sid.0 as usize];
                (s.impure && s.suppliable).then_some(idx)
            })
            .collect();
        let Some(&max_supplier) = suppliers.last() else {
            return TemplateCover::default();
        };
        let mut cover = TemplateCover::default();
        for &s in &suppliers {
            if self.slots[template_slots[s].0 as usize]
                .supply
                .contains(&None)
            {
                cover.wildcard_all |= 1u64 << s;
            }
        }
        let mut seen: FxHashSet<ConstraintId> = FxHashSet::default();
        for (j, &slot_id) in template_slots.iter().enumerate().take(max_supplier) {
            let slot = &self.slots[slot_id.0 as usize];
            if slot.may_always_unapply {
                continue;
            }
            for &s in &suppliers {
                if s <= j {
                    continue;
                }
                let bit = 1u64 << s;
                if cover.wildcard_all & bit != 0 {
                    continue;
                }
                let sup = &self.slots[template_slots[s].0 as usize];
                if sup.table.is_none() || slot.table.is_none() || sup.table != slot.table {
                    if cover.wildcard_by_slot.len() < max_supplier {
                        cover.wildcard_by_slot.resize(max_supplier, 0);
                    }
                    cover.wildcard_by_slot[j] |= bit;
                }
            }
            for allo in &slot.allomorphs {
                for &cid in &*allo.sequence {
                    if !seen.insert(cid) {
                        continue;
                    }
                    let required = &self.constraints[cid.0 as usize];
                    for &s in &suppliers {
                        let bit = 1u64 << s;
                        if cover.wildcard_all & bit != 0 {
                            continue;
                        }
                        let sup = &self.slots[template_slots[s].0 as usize];
                        if sup.supply.iter().any(|sc| {
                            matches!(sc, Some(sc) if pg_featstruct::flat_unifiable(&self.constraints[sc.0 as usize], required))
                        }) {
                            *cover.by_constraint.entry(cid).or_insert(0) |= bit;
                        }
                    }
                }
            }
        }
        cover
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
        let mut summary = SlotSummary {
            suppliable: true,
            ..SlotSummary::default()
        };
        let mut common_table: Option<Option<TableId>> = None;
        let mut supply: Vec<Option<ConstraintId>> = Vec::new();
        for &rid in rules {
            let (morpheme, allos) = match &g.mrules[rid.0 as usize] {
                MorphRuleDef::AffixProcess(def) => (def.morpheme, &def.allomorphs),
                MorphRuleDef::Realizational(def) => (def.morpheme, &def.allomorphs),
                MorphRuleDef::Compounding(_) => {
                    summary.may_always_unapply = true;
                    summary.impure = true;
                    summary.suppliable = false;
                    summary.unordered = true;
                    summary.reach_left = UNBOUNDED;
                    summary.reach_right = UNBOUNDED;
                    continue;
                }
            };
            let table = owning_table_for_morpheme(g, morpheme).unwrap_or(TableId(0));
            common_table = match common_table {
                None => Some(Some(table)),
                Some(Some(prev)) if prev == table => Some(Some(prev)),
                _ => Some(None),
            };
            let cached_allos = cache.map(|c| c.facts().rule_affixes(rid));
            for (allo_idx, allo) in allos.iter().enumerate() {
                let (ordered, owned_inserted);
                let inserted = match cached_allos {
                    Some(facts_allos) => match facts_allos.get(allo_idx) {
                        Some(af) => {
                            ordered = af.is_ordered;
                            af.inserted_material.as_ref()
                        }
                        None => {
                            ordered = false;
                            None
                        }
                    },
                    None => {
                        ordered = is_ordered_allomorph(allo);
                        owned_inserted = build_analysis_lhs_for(g, table, allo)
                            .ok()
                            .map(|lhs| lhs.inserted_material());
                        owned_inserted.as_ref()
                    }
                };
                // Derive purity and supply from one walk so they never drift apart.
                let restored = restored_supply(self, g, table, allo, &mut supply);
                let pure = restored == Some(0);
                if let Some(af) = cached_allos.and_then(|allos| allos.get(allo_idx)) {
                    debug_assert_eq!(pure, af.is_pure);
                }
                match restored.and_then(|n| usize::try_from(n).ok()) {
                    Some(budget) => summary.budget = summary.budget.max(budget),
                    None => summary.suppliable = false,
                }
                summary.impure |= !pure;
                summary.unordered |= !pure || !ordered;
                let Some(inserted) = inserted else {
                    // The analysis pattern did not build, so the rule is never applied; stay conservative.
                    summary.may_always_unapply = true;
                    summary.impure = true;
                    summary.suppliable = false;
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
        summary.table = common_table.flatten();
        if summary.impure && summary.suppliable {
            if supply.contains(&None) {
                summary.supply = Box::new([None]);
            } else {
                supply.sort_unstable();
                supply.dedup();
                summary.supply = supply.into_boxed_slice();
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

/// Returns the most segment nodes `allo` can write back by untruncation, appending their constraints to `supply`; `Some(0)` iff pure, `None` if an action does more than copy and insert or a constraint cannot be resolved.
fn restored_supply(
    builder: &mut TablesBuilder,
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
    supply: &mut Vec<Option<ConstraintId>>,
) -> Option<u64> {
    let mut copied: Vec<u16> = Vec::new();
    for action in &allo.rhs {
        match action {
            OutputAction::Copy(PartRef::Input(i)) => copied.push(*i),
            OutputAction::InsertSegments { .. } | OutputAction::InsertContext(_) => {}
            _ => return None,
        }
    }
    let mut total = 0u64;
    for (i, part) in allo.lhs.iter().enumerate() {
        let restored = restored_segments(g, table, &part.nodes);
        if restored == 0 || (copied.contains(&(i as u16)) && min_segments(g, table, part) > 0) {
            continue;
        }
        total = total.checked_add(restored)?;
        if !add_restored_constraints(builder, g, table, &part.nodes, supply) {
            return None;
        }
    }
    Some(total)
}

/// Appends the lane constraint of every segment node `untruncate` can emit for `nodes`; returns `false` on an invalid class reference.
fn add_restored_constraints(
    builder: &mut TablesBuilder,
    g: &Grammar,
    table: TableId,
    nodes: &[PatternNode],
    supply: &mut Vec<Option<ConstraintId>>,
) -> bool {
    let Some(char_table) = g.char_tables.get(table.0 as usize) else {
        return false;
    };
    let id_width = crate::bridge::id_lane_width(g, table);
    let wide_strrep = id_width
        .is_none()
        .then(|| crate::bridge::StrRepMatcher::identity(g, char_table));
    for node in nodes {
        match node {
            PatternNode::Context(ctx) => {
                if (ctx.nat_class.0 as usize) >= g.natural_classes.len() {
                    return false;
                }
                let mut lanes =
                    crate::morph::lanes::to_fst(g, &crate::morph::lanes::ctx_lanes(g, table, ctx));
                let cd_set = crate::morph::lanes::ctx_cd_set(g, table, ctx);
                if let Some(w) = id_width {
                    if let pg_shape::CdSet::Members(bits) = &cd_set {
                        if let Some(mask) = bits.as_u64() {
                            crate::bridge::push_id_lane(&mut lanes, w, mask);
                        }
                    }
                } else if let Some(strrep) = wide_strrep {
                    strrep.input(&mut lanes, pg_shape::NO_CHAR_DEF, &cd_set);
                }
                supply.push(Some(builder.intern_constraint(&lanes)));
            }
            PatternNode::CharDef(cd) => {
                if (cd.0 as usize) < char_table.len()
                    && char_table.get(*cd).kind() == CharDefKind::Segment
                {
                    let mut lanes = crate::morph::lanes::to_fst(
                        g,
                        &crate::morph::lanes::cd_lanes(g, table, cd.0),
                    );
                    if let Some(w) = id_width {
                        crate::bridge::push_id_lane(&mut lanes, w, 1u64 << cd.0);
                    } else if let Some(strrep) = wide_strrep {
                        strrep.input(&mut lanes, cd.0, &pg_shape::CdSet::Unrestricted);
                    }
                    supply.push(Some(builder.intern_constraint(&lanes)));
                }
            }
            PatternNode::Quantifier {
                max: Some(max),
                children,
                ..
            } if *max > 0 => {
                if !add_restored_constraints(builder, g, table, children, supply) {
                    return false;
                }
            }
            PatternNode::Quantifier { .. }
            | PatternNode::Segments { .. }
            | PatternNode::Anchor(_) => {}
        }
    }
    true
}

#[cfg(test)]
mod c1_tests;
