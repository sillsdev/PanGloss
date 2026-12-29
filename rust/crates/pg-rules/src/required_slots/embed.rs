//! Order, edge and window tests of the required-slot look-ahead (machine #576); the argument is in docs/divergences/111.

use pg_fst::Segment;
use rustc_hash::FxHashMap;

use pg_grammar_model::model::TemplateId;

use super::{ConstraintId, SlotSummaryId};

/// Stands for "any number" in the reach of a slot.
pub(super) const UNBOUNDED: usize = usize::MAX / 4;

/// What the slots walked since the shape was taken have established about it.
pub(crate) struct SlotWalk {
    /// Every node the slots still to unapply can match lies after this ordinal.
    lo: isize,
    /// Every node they can match lies before this ordinal.
    hi: isize,
    /// The most nodes the slots walked so far can have removed from the left edge.
    reach_left: usize,
    reach_right: usize,
    /// False once a slot walked so far can reorder the nodes it copies or write back segments.
    ordered: bool,
    /// Bitmask of template slot indices walked so far that can write back bounded segment nodes.
    suppliers: u64,
}

impl SlotWalk {
    pub(crate) fn start() -> Self {
        SlotWalk {
            lo: -1,
            hi: isize::MAX,
            reach_left: 0,
            reach_right: 0,
            ordered: true,
            suppliers: 0,
        }
    }

    pub(super) fn is_ordered(&self) -> bool {
        self.ordered
    }

    pub(super) fn suppliers(&self) -> u64 {
        self.suppliers
    }

    pub(super) fn add_supplier(&mut self, slot_index: usize) {
        debug_assert!(slot_index < 64);
        self.suppliers |= 1u64 << slot_index;
    }

    /// Records that a slot with this reach is the next to unapply, so the slots before it are tested against what it can leave of the shape.
    pub(super) fn advance(&mut self, ordered: bool, reach_left: usize, reach_right: usize) {
        if !self.ordered || !ordered {
            *self = SlotWalk {
                lo: -1,
                hi: isize::MAX,
                reach_left: UNBOUNDED,
                reach_right: UNBOUNDED,
                ordered: false,
                suppliers: self.suppliers,
            };
            return;
        }
        self.reach_left = UNBOUNDED.min(self.reach_left + reach_left);
        self.reach_right = UNBOUNDED.min(self.reach_right + reach_right);
    }

    /// The window the slots before a passing slot are left with.
    pub(super) fn narrow(&mut self, lo: isize, hi: isize) {
        self.lo = lo;
        self.hi = hi;
    }

    pub(super) fn lo(&self) -> isize {
        self.lo
    }

    pub(super) fn hi(&self) -> isize {
        self.hi
    }

    pub(super) fn reach_left(&self) -> usize {
        self.reach_left
    }

    pub(super) fn reach_right(&self) -> usize {
        self.reach_right
    }
}

/// One allomorph's inserted segments (interned constraint ids) and where they sit among its copied parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AllomorphSummary {
    pub(super) sequence: Box<[ConstraintId]>,
    pub(super) pre: usize,
    pub(super) post: usize,
}

/// Call-local key for a required-slot verdict on a single word shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct SlotQueryKey {
    slot: SlotSummaryId,
    lo: isize,
    hi: isize,
    reach_left: usize,
    reach_right: usize,
    ordered: bool,
    suppliers: u64,
    template: u32,
}

impl SlotQueryKey {
    pub(super) fn new(
        tid: TemplateId,
        slot: SlotSummaryId,
        walk: &SlotWalk,
        seg_len: usize,
    ) -> Self {
        let suppliers = walk.suppliers();
        let template = if suppliers == 0 { u32::MAX } else { tid.0 };
        if !walk.is_ordered() {
            SlotQueryKey {
                slot,
                lo: -1,
                hi: isize::MAX,
                reach_left: 0,
                reach_right: 0,
                ordered: false,
                suppliers,
                template,
            }
        } else {
            SlotQueryKey {
                slot,
                lo: walk.lo().max(-1),
                hi: walk.hi().min(seg_len as isize),
                reach_left: walk.reach_left(),
                reach_right: walk.reach_right(),
                ordered: true,
                suppliers,
                template,
            }
        }
    }
}

/// Cached outcome of testing a slot against one word shape and walk state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotVerdict {
    Fail,
    PassAny,
    Pass { lo: isize, hi: isize },
}

/// Precomputed bitmask index for shapes with at most 64 segments.
pub(super) struct SegIndex {
    star_mask: u64,
    non_opt_before: [u8; 64],
    non_opt_after: [u8; 64],
    /// `(matched, known)` bitmasks per constraint id; bits in `known` are already evaluated and paid for.
    masks: FxHashMap<ConstraintId, (u64, u64)>,
}

impl SegIndex {
    #[cfg(test)]
    pub(super) fn mask_count(&self) -> usize {
        self.masks.len()
    }

    fn build(segs: &[Segment]) -> Option<Self> {
        if segs.len() > 64 {
            return None;
        }
        let mut star_mask = 0u64;
        let mut non_opt_before = [0u8; 64];
        let mut non_opt_after = [0u8; 64];
        let mut before = 0u8;
        for (ord, seg) in segs.iter().enumerate() {
            non_opt_before[ord] = before;
            if is_star(seg) {
                star_mask |= 1u64 << ord;
            }
            if !seg.optional {
                before += 1;
            }
        }
        let mut after = 0u8;
        for (ord, seg) in segs.iter().enumerate().rev() {
            non_opt_after[ord] = after;
            if !seg.optional {
                after += 1;
            }
        }
        Some(SegIndex {
            star_mask,
            non_opt_before,
            non_opt_after,
            masks: FxHashMap::default(),
        })
    }

    #[inline]
    fn is_star(&self, ord: usize) -> bool {
        (self.star_mask >> ord) & 1 != 0
    }

    /// Lowest matching ordinal in `lo..hi`, lazily evaluating only unknown bits until the first match or `max_before` is exceeded.
    pub(super) fn first_match(
        &mut self,
        cid: ConstraintId,
        lo: usize,
        hi: usize,
        max_before: Option<usize>,
        segs: &[Segment],
        constraints: &[Vec<u64>],
    ) -> Option<Option<usize>> {
        let range = range_mask(lo, hi);
        if range == 0 {
            return Some(None);
        }
        let (mut matched, mut known) = self.masks.get(&cid).copied().unwrap_or((0, 0));
        let prev_known = known;
        let mut remaining = range & !(known & !matched);
        let required = &constraints[cid.0 as usize];
        let mut found = None;
        while remaining != 0 {
            let ord = remaining.trailing_zeros() as usize;
            if max_before.is_some_and(|limit| self.non_opt_before[ord] as usize > limit) {
                break;
            }
            let bit = 1u64 << ord;
            let is_match = if known & bit != 0 {
                true
            } else {
                // On budget exhaustion return `None` without persisting partial mask updates.
                let ok = unifiable(&segs[ord], required)?;
                known |= bit;
                if ok {
                    matched |= bit;
                }
                ok
            };
            if is_match {
                found = Some(ord);
                break;
            }
            remaining &= !bit;
        }
        if known != prev_known {
            self.masks.insert(cid, (matched, known));
        }
        Some(found)
    }

    /// Highest matching ordinal in `lo..hi`, lazily evaluating only unknown bits until the first match or `max_after` is exceeded.
    fn last_match(
        &mut self,
        cid: ConstraintId,
        lo: usize,
        hi: usize,
        max_after: usize,
        segs: &[Segment],
        constraints: &[Vec<u64>],
    ) -> Option<Option<usize>> {
        let range = range_mask(lo, hi);
        if range == 0 {
            return Some(None);
        }
        let (mut matched, mut known) = self.masks.get(&cid).copied().unwrap_or((0, 0));
        let prev_known = known;
        let mut remaining = range & !(known & !matched);
        let required = &constraints[cid.0 as usize];
        let mut found = None;
        while remaining != 0 {
            let ord = 63 - remaining.leading_zeros() as usize;
            if self.non_opt_after[ord] as usize > max_after {
                break;
            }
            let bit = 1u64 << ord;
            let is_match = if known & bit != 0 {
                true
            } else {
                let ok = unifiable(&segs[ord], required)?;
                known |= bit;
                if ok {
                    matched |= bit;
                }
                ok
            };
            if is_match {
                found = Some(ord);
                break;
            }
            remaining &= !bit;
        }
        if known != prev_known {
            self.masks.insert(cid, (matched, known));
        }
        Some(found)
    }
}

/// Strictly call-local scratch shared while evaluating look-ahead on a single `Word` shape.
pub(crate) struct LookaheadScratch {
    pub(super) segs: Vec<Segment>,
    pub(super) index: Option<SegIndex>,
    pub(super) verdicts: FxHashMap<SlotQueryKey, SlotVerdict>,
}

impl LookaheadScratch {
    pub(crate) fn new(segs: Vec<Segment>) -> Self {
        let index = SegIndex::build(&segs);
        LookaheadScratch {
            segs,
            index,
            verdicts: FxHashMap::default(),
        }
    }
}

#[inline]
fn prefix_mask(n: usize) -> u64 {
    if n >= 64 {
        u64::MAX
    } else {
        (1u64 << n) - 1
    }
}

#[inline]
fn range_mask(lo: usize, hi: usize) -> u64 {
    if lo >= hi {
        0
    } else {
        prefix_mask(hi) & !prefix_mask(lo)
    }
}

/// `None` when the work budget ran out mid-test.
fn unifiable(seg: &Segment, required: &[u64]) -> Option<bool> {
    pg_fst::work::consume().then(|| pg_featstruct::flat_unifiable(&seg.lanes, required))
}

/// The bounds an embedding leaves the slots before it: the last node of its prefix and the first of its suffix, or the node beyond when that one is a star.
pub(super) struct Embedding {
    pub(super) prefix_end: isize,
    pub(super) suffix_start: isize,
}

/// Bitmask equivalent of `embeds` for shapes with at most 64 segments.
pub(super) fn embeds_masked(
    allomorph: &AllomorphSummary,
    index: &mut SegIndex,
    segs: &[Segment],
    walk: &SlotWalk,
    constraints: &[Vec<u64>],
) -> Option<Option<Embedding>> {
    let sequence = &allomorph.sequence;
    let front = sequence.len() - allomorph.post;
    let len = segs.len() as isize;
    let lower = (walk.lo + 1).max(0).min(len) as usize;
    let upper = walk.hi.min(len).max(0) as usize;
    let mut cursor = lower;
    let mut prefix_end = -1;
    let mut forward_end = -1;
    let mut next = 0;
    while next < front {
        let max_before = (next < allomorph.pre).then(|| UNBOUNDED.min(walk.reach_left + next));
        let Some(ord) =
            index.first_match(sequence[next], cursor, upper, max_before, segs, constraints)?
        else {
            return Some(None);
        };
        let star = index.is_star(ord);
        if next + 1 == allomorph.pre {
            prefix_end = ord as isize - isize::from(star);
        }
        forward_end = ord as isize;
        next += 1;
        cursor = if star { ord } else { ord + 1 };
    }
    let mut suffix_start = isize::MAX;
    if allomorph.post > 0 {
        let forward_floor = if forward_end < 0 {
            0
        } else if index.is_star(forward_end as usize) {
            forward_end as usize
        } else {
            forward_end as usize + 1
        };
        let rev_lo = lower.max(forward_floor);
        let mut cursor_end = upper;
        let mut taken = 0;
        while taken < allomorph.post {
            let cid = sequence[sequence.len() - 1 - taken];
            let max_after = UNBOUNDED.min(walk.reach_right + taken);
            let Some(ord) =
                index.last_match(cid, rev_lo, cursor_end, max_after, segs, constraints)?
            else {
                return Some(None);
            };
            let star = index.is_star(ord);
            suffix_start = ord as isize + isize::from(star);
            taken += 1;
            cursor_end = if star { ord + 1 } else { ord };
        }
    }
    Some(Some(Embedding {
        prefix_end,
        suffix_start,
    }))
}

/// Bitmask equivalent of `all_present` for shapes with at most 64 segments.
pub(super) fn all_present_masked(
    allomorph: &AllomorphSummary,
    index: &mut SegIndex,
    segs: &[Segment],
    constraints: &[Vec<u64>],
) -> Option<bool> {
    for &cid in &*allomorph.sequence {
        if index
            .first_match(cid, 0, segs.len(), None, segs, constraints)?
            .is_none()
        {
            return Some(false);
        }
    }
    Some(true)
}

/// The earliest embedding of the inserted segments, in order, into segment nodes inside the window with the prefix and suffix within reach of their edge; `Some(None)` if there is none, `None` if the budget ran out. A node takes one segment, except a Kleene star, which stands for any number of them, also across slots: a star this embedding used stays inside the window left for the next. A node counts against the reach only when it cannot be skipped, because the matcher may skip an optional node.
pub(super) fn embeds(
    allomorph: &AllomorphSummary,
    segs: &[Segment],
    walk: &SlotWalk,
    constraints: &[Vec<u64>],
) -> Option<Option<Embedding>> {
    let sequence = &allomorph.sequence;
    let front = sequence.len() - allomorph.post;
    let mut prefix_end = -1;
    let mut forward_end = -1;
    let mut next = 0;
    let mut before = 0;
    for (ordinal, seg) in segs.iter().enumerate() {
        if next == front || ordinal as isize >= walk.hi {
            break;
        }
        if ordinal as isize > walk.lo {
            if next < allomorph.pre && before > UNBOUNDED.min(walk.reach_left + next) {
                return Some(None);
            }
            while next < front && unifiable(seg, &constraints[sequence[next].0 as usize])? {
                if next + 1 == allomorph.pre {
                    prefix_end = ordinal as isize - isize::from(is_star(seg));
                }
                forward_end = ordinal as isize;
                next += 1;
                if !is_star(seg) {
                    break;
                }
            }
        }
        if !seg.optional {
            before += 1;
        }
    }
    if next < front {
        return Some(None);
    }
    let mut suffix_start = isize::MAX;
    let mut taken = 0;
    let mut after = 0;
    for ordinal in (0..segs.len()).rev() {
        let seg = &segs[ordinal];
        let used = (ordinal as isize) < forward_end + isize::from(!is_star(seg));
        if taken >= allomorph.post || ordinal as isize <= walk.lo || used {
            break;
        }
        if (ordinal as isize) < walk.hi {
            if after > UNBOUNDED.min(walk.reach_right + taken) {
                return Some(None);
            }
            while taken < allomorph.post
                && unifiable(
                    seg,
                    &constraints[sequence[sequence.len() - 1 - taken].0 as usize],
                )?
            {
                suffix_start = ordinal as isize + isize::from(is_star(seg));
                taken += 1;
                if !is_star(seg) {
                    break;
                }
            }
        }
        if !seg.optional {
            after += 1;
        }
    }
    Some((taken == allomorph.post).then_some(Embedding {
        prefix_end,
        suffix_start,
    }))
}

/// Whether the matcher may read this node again (divergence 141).
fn is_star(seg: &Segment) -> bool {
    seg.iterative && seg.optional
}

/// Lowest segment ordinal matching `cid`, or `Some(None)` if none matches, or `None` on budget exhaustion.
pub(super) fn find_first_unmasked(
    cid: ConstraintId,
    segs: &[Segment],
    constraints: &[Vec<u64>],
) -> Option<Option<usize>> {
    let required = &constraints[cid.0 as usize];
    for (ord, seg) in segs.iter().enumerate() {
        if unifiable(seg, required)? {
            return Some(Some(ord));
        }
    }
    Some(None)
}

/// Each inserted segment found somewhere among the segment nodes, in no order: all that holds once a slot that can reorder has been walked.
pub(super) fn all_present(
    allomorph: &AllomorphSummary,
    segs: &[Segment],
    constraints: &[Vec<u64>],
) -> Option<bool> {
    for &cid in &*allomorph.sequence {
        if find_first_unmasked(cid, segs, constraints)?.is_none() {
            return Some(false);
        }
    }
    Some(true)
}
