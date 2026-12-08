//! Group-end masks and tail reach pruning.

use super::*;

/// Drops an instance on the arc that closes `group` when its end is not in `end_ok`; see `Transduce::group_end_mask`.
pub(super) struct GroupEndMask<'f> {
    /// Per arc index: whether the arc writes the group's end, and nothing later in the automaton writes it or its start again.
    pub(super) closing: &'f [bool],
    /// The registers a finisher reports the group's start and end from.
    pub(super) start_reg: usize,
    pub(super) end_reg: usize,
    pub(super) end_ok: &'f [bool],
    /// Segments before this many are all optional.
    pub(super) optional_lead: usize,
}

/// Per position, whether an instance in one tail loop state reaches the end of the input; filled from the right as far as the traversal asks.
pub(super) struct TailReach {
    pub(super) state: usize,
    /// `reach[p]`: the walk from `p` gets to the end by consuming a segment an arc accepts and then moving on, or skipping a run of optional segments.
    reach: Vec<bool>,
    /// Whether the walk gets to the end from `low` just after a segment was consumed before it: `reach[low]`, or `low` is optional, skipped, and the walk goes on.
    onward: bool,
    /// Positions from here to the end are filled.
    low: usize,
}

impl TailReach {
    pub(super) fn new(state: usize, n: usize) -> Self {
        let mut reach = vec![false; n + 1];
        reach[n] = true;
        TailReach {
            state,
            reach,
            onward: true,
            low: n,
        }
    }

    /// One constraint test per position filled: not charged as work, since the plain walk this replaces pays at least one unit for each position it visits.
    pub(super) fn reaches(&mut self, t: &Transduce, p: usize) -> bool {
        let arcs = t.state_arcs(self.state);
        while self.low > p {
            let q = self.low - 1;
            self.reach[q] = self.onward && arcs.iter().any(|arc| t.check_input_match(arc, q));
            self.onward = self.reach[q] || (t.seg(q).optional && self.onward);
            self.low = q;
        }
        self.reach[p]
    }
}
