//! A word's rule trail as a persistent list whose steps link to their parent.
//!
//! Every analysis step clones a word and appends one entry, so trails of sibling words share their
//! common prefix instead of each owning copies. A step is either a *slot* (one entry of the pair of
//! rule and allomorph sequences) or a *count-only* step, which raises a rule's unapplication count
//! without occupying a slot (generation records realizational rules that way).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::rc::Rc;

use pg_grammar_model::model::{AllomorphId, MRuleId};

/// One step of a trail: rule, allomorph and whether it occupies a slot.
pub(crate) type TrailStep = (Option<MRuleId>, Option<AllomorphId>, bool);

/// The unapplication history; cloning shares every step.
/// A handle into this thread's step slab; 0 is the empty trail.
#[derive(Default)]
pub struct Trail(u32, PhantomData<Rc<()>>);

/// One slab entry: a step and its reference count, 20 bytes. A free entry keeps the next free handle in `parent`.
#[derive(Clone, Copy)]
struct Step {
    parent: u32,
    /// Meaningful only with `HAS_RULE`.
    rule: u32,
    /// Meaningful only with `HAS_ALLOMORPH`.
    allomorph: u32,
    /// The slots up to and including this step, with the three flags above them.
    packed: u32,
    refs: u32,
}

const CHUNK_BITS: u32 = 16;
const CHUNK: usize = 1 << CHUNK_BITS;

struct Chunk {
    steps: Vec<Step>,
    owner: usize,
}

#[derive(Default)]
struct Group {
    key: usize,
    // Retain even an unmetered budget: its identity must not be recycled while trails survive.
    _budget: Option<pg_fst::work::WorkBudget>,
    memory: pg_fst::work::WordMemory,
    chunks: Vec<usize>,
    free: u32,
    live: usize,
}

/// Each budget owns its own chunks and free list, even when another word's trails survive.
struct Slab {
    chunks: Vec<Chunk>,
    groups: Vec<Group>,
    available: Vec<usize>,
    current: Option<usize>,
    live: usize,
}

thread_local! {
    static SLAB: RefCell<Slab> = const { RefCell::new(Slab { chunks: Vec::new(), groups: Vec::new(), available: Vec::new(), current: None, live: 0 }) };
}

impl Slab {
    fn get(&self, handle: u32) -> &Step {
        let at = handle as usize - 1;
        &self.chunks[at >> CHUNK_BITS].steps[at & (CHUNK - 1)]
    }

    fn get_mut(&mut self, handle: u32) -> &mut Step {
        let at = handle as usize - 1;
        &mut self.chunks[at >> CHUNK_BITS].steps[at & (CHUNK - 1)]
    }

    fn active_group(&mut self) -> usize {
        let key = pg_fst::work::active_budget_key();
        if let Some(index) = self
            .current
            .filter(|&index| self.groups[index].live != 0 && self.groups[index].key == key)
        {
            return index;
        }
        let existing = self.groups.iter().position(|g| g.live != 0 && g.key == key);
        let index = existing.unwrap_or_else(|| {
            let index = self
                .groups
                .iter()
                .position(|g| g.live == 0)
                .unwrap_or_else(|| {
                    pg_cost::unmetered(|| self.groups.push(Group::default()));
                    self.groups.len() - 1
                });
            let group = &mut self.groups[index];
            group.key = key;
            group._budget = pg_fst::work::active_budget();
            group.memory = pg_fst::work::WordMemory::active();
            index
        });
        self.current = Some(index);
        index
    }

    fn alloc(&mut self, step: Step) -> u32 {
        let owner = self.active_group();
        self.charge_owner_work(owner);
        pg_cost::charge_bytes(std::mem::size_of::<Step>());
        self.live += 1;
        self.groups[owner].live += 1;
        if self.groups[owner].free != 0 {
            let handle = self.groups[owner].free;
            self.groups[owner].free = self.get(handle).parent;
            *self.get_mut(handle) = step;
            return handle;
        }
        let last = self.groups[owner].chunks.last().copied();
        let chunk = if last.is_none_or(|index| self.chunks[index].steps.len() == CHUNK) {
            self.charge_owner_work(owner);
            let bytes = CHUNK * std::mem::size_of::<Step>();
            self.groups[owner].memory.charge(bytes);
            let index = if let Some(index) = self.available.pop() {
                index
            } else {
                pg_cost::unmetered(|| {
                    self.chunks.push(Chunk {
                        steps: Vec::new(),
                        owner,
                    })
                });
                self.chunks.len() - 1
            };
            let chunk = &mut self.chunks[index];
            chunk.owner = owner;
            if chunk.steps.capacity() == 0 {
                chunk.steps = pg_cost::unmetered(|| Vec::with_capacity(CHUNK));
            }
            pg_cost::unmetered(|| self.groups[owner].chunks.push(index));
            index
        } else {
            last.expect("group has a chunk")
        };
        let at = chunk * CHUNK + self.chunks[chunk].steps.len() + 1;
        let handle = u32::try_from(at).expect("fewer than 2^32 trail slots");
        self.chunks[chunk].steps.push(step);
        handle
    }

    fn release(&mut self, handle: u32) {
        let owner = self.chunks[(handle as usize - 1) >> CHUNK_BITS].owner;
        self.charge_owner_work(owner);
        let free = self.groups[owner].free;
        let slot = self.get_mut(handle);
        slot.parent = free;
        slot.refs = 0;
        self.groups[owner].free = handle;
        self.groups[owner].live -= 1;
        self.live -= 1;
        if self.groups[owner].live == 0 {
            for _ in 0..self.groups[owner].chunks.len() {
                self.charge_owner_work(owner);
            }
            let group = &mut self.groups[owner];
            group.free = 0;
            group.memory = pg_fst::work::WordMemory::default();
            group._budget = None;
            if self.current == Some(owner) {
                self.current = None;
            }
            if self.live == 0 {
                group.chunks.clear();
                self.chunks.truncate(1);
                if let Some(first) = self.chunks.first_mut() {
                    first.steps.clear();
                }
                self.available.clear();
                if !self.chunks.is_empty() {
                    pg_cost::unmetered(|| self.available.push(0));
                }
            } else {
                for index in group.chunks.drain(..) {
                    self.chunks[index].steps = Vec::new();
                    pg_cost::unmetered(|| self.available.push(index));
                }
            }
        }
    }

    fn charge_owner_work(&self, owner: usize) {
        let key = self.groups[owner].key;
        if key != 0 && key == pg_fst::work::active_budget_key() {
            pg_cost::charge_work();
        }
    }
}

fn step(handle: u32) -> Step {
    SLAB.with(|slab| *slab.borrow().get(handle))
}

const IS_SLOT: u32 = 1 << 31;
const HAS_RULE: u32 = 1 << 30;
const HAS_ALLOMORPH: u32 = 1 << 29;
const SLOTS: u32 = HAS_ALLOMORPH - 1;

impl Step {
    fn new(
        rule: Option<MRuleId>,
        allomorph: Option<AllomorphId>,
        is_slot: bool,
        slots: usize,
    ) -> Self {
        let slots = u32::try_from(slots)
            .ok()
            .filter(|&slots| slots <= SLOTS)
            .expect("a trail holds fewer than 2^29 slots");
        let flag = |on: bool, bit: u32| if on { bit } else { 0 };
        Step {
            parent: 0,
            refs: 1,
            rule: rule.map_or(0, |id| id.0),
            allomorph: allomorph.map_or(0, |id| id.0),
            packed: slots
                | flag(is_slot, IS_SLOT)
                | flag(rule.is_some(), HAS_RULE)
                | flag(allomorph.is_some(), HAS_ALLOMORPH),
        }
    }

    fn rule(&self) -> Option<MRuleId> {
        (self.packed & HAS_RULE != 0).then_some(MRuleId(self.rule))
    }

    fn allomorph(&self) -> Option<AllomorphId> {
        (self.packed & HAS_ALLOMORPH != 0).then_some(AllomorphId(self.allomorph))
    }

    fn is_slot(&self) -> bool {
        self.packed & IS_SLOT != 0
    }

    fn slots(&self) -> u32 {
        self.packed & SLOTS
    }
}

/// The slot entries only, as the dedup key compares them; count-only steps are invisible here.
#[derive(Clone, Debug)]
pub struct SlotView(Trail);

fn skip_count_only(slab: &Slab, mut node: u32) -> u32 {
    while node != 0 {
        let step = slab.get(node);
        if step.is_slot() {
            break;
        }
        node = step.parent;
    }
    node
}

impl Trail {
    /// A trail of slots, oldest first.
    pub fn from_slots(
        slots: impl IntoIterator<Item = (Option<MRuleId>, Option<AllomorphId>)>,
    ) -> Self {
        let mut trail = Trail::default();
        for (rule, allomorph) in slots {
            trail.push(rule, allomorph);
        }
        trail
    }

    /// The number of slots.
    pub fn len(&self) -> usize {
        if self.0 == 0 {
            0
        } else {
            step(self.0).slots() as usize
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Appends one slot and counts `rule` as unapplied when it is known.
    pub fn push(&mut self, rule: Option<MRuleId>, allomorph: Option<AllomorphId>) {
        self.link(Step::new(rule, allomorph, true, self.len() + 1));
    }

    /// Counts `rule` as unapplied without occupying a slot.
    pub fn push_count_only(&mut self, rule: MRuleId) {
        self.link(Step::new(Some(rule), None, false, self.len()));
    }

    fn link(&mut self, mut step: Step) {
        step.parent = self.0;
        self.0 = SLAB.with(|slab| slab.borrow_mut().alloc(step));
    }

    /// How many times `rule` has been unapplied.
    pub fn count_of(&self, rule: MRuleId) -> u32 {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let mut count = 0;
            let mut node = self.0;
            while node != 0 {
                let step = slab.get(node);
                count += u32::from(step.rule() == Some(rule));
                node = step.parent;
            }
            count
        })
    }

    /// The known rule of every step, newest first, count-only steps included: each item is one unapplication.
    pub fn counted_rules(&self) -> impl Iterator<Item = MRuleId> + '_ {
        let mut node = self.0;
        std::iter::from_fn(move || {
            while node != 0 {
                let step = step(node);
                node = step.parent;
                if step.rule().is_some() {
                    return step.rule();
                }
            }
            None
        })
    }

    /// Whether both trails hold the same rules in the same steps, whatever allomorph each slot chose.
    pub(crate) fn same_rules(&self, other: &Trail) -> bool {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let (mut a, mut b) = (self.0, other.0);
            while a != 0 && b != 0 {
                let (x, y) = (slab.get(a), slab.get(b));
                if x.rule() != y.rule() || x.is_slot() != y.is_slot() {
                    return false;
                }
                a = x.parent;
                b = y.parent;
            }
            a == b
        })
    }

    /// A hash of the steps' rules, equal for trails `same_rules` calls equal.
    pub(crate) fn rules_hash(&self, state: &mut impl Hasher) {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let mut node = self.0;
            while node != 0 {
                let step = slab.get(node);
                (step.rule(), step.is_slot()).hash(state);
                node = step.parent;
            }
        });
    }

    /// Whether both trails hold the same rules in the same steps and agree on every allomorph matching `mentioned`.
    pub(crate) fn same_rules_with_allomorph_filter(
        &self,
        other: &Trail,
        mentioned: impl Fn(AllomorphId) -> bool,
    ) -> bool {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let (mut a, mut b) = (self.0, other.0);
            while a != b {
                if a == 0 || b == 0 {
                    return false;
                }
                let (x, y) = (slab.get(a), slab.get(b));
                if x.rule() != y.rule() || x.is_slot() != y.is_slot() {
                    return false;
                }
                let ma = x.allomorph().filter(|&id| mentioned(id));
                let mb = y.allomorph().filter(|&id| mentioned(id));
                if ma != mb {
                    return false;
                }
                a = x.parent;
                b = y.parent;
            }
            true
        })
    }

    /// A hash of the steps' rules and any allomorph matching `mentioned`, equal for trails `same_rules_with_allomorph_filter` calls equal.
    pub(crate) fn rules_hash_with_allomorph_filter(
        &self,
        state: &mut impl Hasher,
        mentioned: impl Fn(AllomorphId) -> bool,
    ) {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let mut node = self.0;
            while node != 0 {
                let step = slab.get(node);
                (
                    step.rule(),
                    step.is_slot(),
                    step.allomorph().filter(|&id| mentioned(id)),
                )
                    .hash(state);
                node = step.parent;
            }
        });
    }

    /// The steps added after `base`, oldest first as (rule, allomorph, is slot), or `None` when this trail does not extend `base`.
    pub(crate) fn steps_since(&self, base: &Trail) -> Option<Vec<TrailStep>> {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let mut steps = Vec::new();
            let mut node = self.0;
            while node != base.0 {
                if node == 0 {
                    return None;
                }
                let step = slab.get(node);
                steps.push((step.rule(), step.allomorph(), step.is_slot()));
                node = step.parent;
            }
            steps.reverse();
            Some(steps)
        })
    }

    /// Appends steps taken from `steps_since`.
    pub(crate) fn push_steps(&mut self, steps: &[TrailStep]) {
        for &(rule, allomorph, is_slot) in steps {
            match (is_slot, rule) {
                (true, _) => self.push(rule, allomorph),
                (false, Some(rule)) => self.push_count_only(rule),
                (false, None) => unreachable!("a count-only step always names its rule"),
            }
        }
    }

    /// Every rule's unapplication count.
    pub fn rule_counts(&self) -> BTreeMap<MRuleId, u32> {
        let mut counts = BTreeMap::new();
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let mut node = self.0;
            while node != 0 {
                let step = slab.get(node);
                if let Some(rule) = step.rule() {
                    *counts.entry(rule).or_insert(0) += 1;
                }
                node = step.parent;
            }
        });
        counts
    }

    fn slot_step(&self, idx: usize) -> Option<Step> {
        if idx >= self.len() {
            return None;
        }
        let want = idx as u32 + 1;
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let mut node = self.0;
            while node != 0 {
                let step = slab.get(node);
                if step.is_slot() && step.slots() == want {
                    return Some(*step);
                }
                node = step.parent;
            }
            None
        })
    }

    /// The rule of slot `idx`, oldest first; `Some(None)` is a slot with no known rule.
    pub fn rule(&self, idx: usize) -> Option<Option<MRuleId>> {
        self.slot_step(idx).map(|step| step.rule())
    }

    /// The allomorph of slot `idx`, oldest first.
    pub fn allomorph(&self, idx: usize) -> Option<Option<AllomorphId>> {
        self.slot_step(idx).map(|step| step.allomorph())
    }

    /// The rule of the newest slot.
    pub fn last_rule(&self) -> Option<Option<MRuleId>> {
        self.slots_rev().next().map(|(rule, _)| rule)
    }

    /// Slots newest first.
    pub fn slots_rev(&self) -> SlotsRev<'_> {
        SlotsRev(
            SLAB.with(|slab| skip_count_only(&slab.borrow(), self.0)),
            PhantomData,
        )
    }

    /// The slot rules, oldest first.
    pub fn rules(&self) -> Vec<Option<MRuleId>> {
        let mut rules: Vec<_> = self.slots_rev().map(|(rule, _)| rule).collect();
        rules.reverse();
        rules
    }

    /// The slot allomorphs, oldest first.
    pub fn allomorphs(&self) -> Vec<Option<AllomorphId>> {
        let mut allomorphs: Vec<_> = self.slots_rev().map(|(_, allomorph)| allomorph).collect();
        allomorphs.reverse();
        allomorphs
    }

    /// Whether both trails are the same step.
    pub fn same_allocation(&self, other: &Trail) -> bool {
        self.0 == other.0
    }

    /// This trail seen as its slots only.
    pub fn slot_view(&self) -> SlotView {
        SlotView(self.clone())
    }

    /// Whether both trails hold the same slots, ignoring count-only steps.
    pub fn same_slots(&self, other: &Trail) -> bool {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let (mut a, mut b) = (
                skip_count_only(&slab, self.0),
                skip_count_only(&slab, other.0),
            );
            loop {
                if a == b {
                    return true;
                }
                if a == 0 || b == 0 {
                    return false;
                }
                let (x, y) = (slab.get(a), slab.get(b));
                if x.rule() != y.rule() || x.allomorph() != y.allomorph() {
                    return false;
                }
                a = skip_count_only(&slab, x.parent);
                b = skip_count_only(&slab, y.parent);
            }
        })
    }
}

/// Slots newest first.
pub struct SlotsRev<'a>(u32, PhantomData<&'a Trail>);

impl Iterator for SlotsRev<'_> {
    type Item = (Option<MRuleId>, Option<AllomorphId>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.0 == 0 {
            return None;
        }
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let step = slab.get(self.0);
            self.0 = skip_count_only(&slab, step.parent);
            Some((step.rule(), step.allomorph()))
        })
    }
}

impl PartialEq for Trail {
    fn eq(&self, other: &Trail) -> bool {
        SLAB.with(|slab| {
            let slab = slab.borrow();
            let (mut a, mut b) = (self.0, other.0);
            loop {
                if a == b {
                    return true;
                }
                if a == 0 || b == 0 {
                    return false;
                }
                let (x, y) = (slab.get(a), slab.get(b));
                if x.rule() != y.rule()
                    || x.allomorph() != y.allomorph()
                    || x.is_slot() != y.is_slot()
                {
                    return false;
                }
                a = x.parent;
                b = y.parent;
            }
        })
    }
}

impl Eq for Trail {}

impl std::fmt::Debug for Trail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trail")
            .field("rules", &self.rules())
            .field("allomorphs", &self.allomorphs())
            .field("counts", &self.rule_counts())
            .finish()
    }
}

impl Clone for Trail {
    fn clone(&self) -> Self {
        if self.0 != 0 {
            SLAB.with(|slab| {
                let mut slab = slab.borrow_mut();
                let owner = slab.chunks[(self.0 as usize - 1) >> CHUNK_BITS].owner;
                slab.charge_owner_work(owner);
                let step = slab.get_mut(self.0);
                step.refs = step
                    .refs
                    .checked_add(1)
                    .expect("fewer than 2^32 clones of one step");
            });
        }
        Trail(self.0, PhantomData)
    }
}

// Iterative so a trail of any depth drops without recursing through its parents.
impl Drop for Trail {
    fn drop(&mut self) {
        if self.0 == 0 {
            return;
        }
        let handle = self.0;
        // A drop during thread teardown has no slab left to update.
        let _ = SLAB.try_with(|slab| {
            let mut slab = slab.borrow_mut();
            let mut next = handle;
            while next != 0 {
                let owner = slab.chunks[(next as usize - 1) >> CHUNK_BITS].owner;
                slab.charge_owner_work(owner);
                let step = slab.get_mut(next);
                step.refs -= 1;
                if step.refs > 0 {
                    break;
                }
                let parent = step.parent;
                slab.release(next);
                next = parent;
            }
        });
    }
}

impl SlotView {
    /// Whether `trail` holds the slots this view holds.
    pub fn matches(&self, trail: &Trail) -> bool {
        self.0.same_slots(trail)
    }
}

impl PartialEq for SlotView {
    fn eq(&self, other: &SlotView) -> bool {
        self.0.same_slots(&other.0)
    }
}

impl Eq for SlotView {}

impl Hash for SlotView {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_usize(self.0.len());
        for slot in self.0.slots_rev() {
            slot.hash(state);
        }
    }
}

#[cfg(test)]
mod tests;
