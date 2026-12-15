//! Per-scope scratch that remembers which (constraint, segment) pairs matched, so one word state's segments are not re-compared with the same constraint by every allomorph of a rule.

use std::cell::Cell;

/// A tabulated `MatchInput::matches`: two bits per (interned constraint, segment position). The caller owns it for one set of segments and drops it with them; nothing is kept across words or requests.
pub struct MatchTable {
    segments: usize,
    known: Vec<Cell<u64>>,
    value: Vec<Cell<u64>>,
}

impl MatchTable {
    /// A table for `constraints` interned ids over `segments` positions.
    pub fn new(constraints: usize, segments: usize) -> Self {
        let words = (constraints * segments).div_ceil(64);
        MatchTable {
            segments,
            known: vec![Cell::new(0); words],
            value: vec![Cell::new(0); words],
        }
    }

    /// The remembered answer for `(id, segment)`, computing it with `eval` the first time.
    #[inline]
    pub(crate) fn get_or_eval(
        &self,
        id: usize,
        segment: usize,
        eval: impl FnOnce() -> bool,
    ) -> bool {
        let bit = id * self.segments + segment;
        let (w, m) = (bit / 64, 1u64 << (bit % 64));
        if self.known[w].get() & m != 0 {
            return self.value[w].get() & m != 0;
        }
        let v = eval();
        self.known[w].set(self.known[w].get() | m);
        if v {
            self.value[w].set(self.value[w].get() | m);
        }
        v
    }
}
