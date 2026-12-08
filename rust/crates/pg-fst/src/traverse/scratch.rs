//! The work lists one run reuses across start positions.

use super::visited::Seen;
use super::*;

/// Work lists one `run` reuses for every start position instead of allocating them anew.
pub(super) struct Scratch {
    pub(super) stack: Vec<Inst>,
    /// Drained after all optional successors of one arc have been evaluated.
    pub(super) continuations: Vec<Inst>,
    pub(super) seen: Seen,
}

impl Default for Scratch {
    fn default() -> Self {
        Scratch {
            stack: Vec::new(),
            continuations: Vec::new(),
            seen: Seen::new(),
        }
    }
}
