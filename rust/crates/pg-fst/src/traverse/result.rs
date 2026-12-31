//! The input segment and traversal result types.

use super::*;

/// One input segment: its symbolic-feature lanes and whether it is optional (C# `Annotation.Optional`, e.g. a boundary node).
#[derive(Clone, Debug)]
pub struct Segment {
    pub lanes: Vec<u64>,
    pub optional: bool,
    /// C# `Annotation.IsIterative`: an optional segment that a later arc may consume again (a Kleene star).
    pub iterative: bool,
    /// Features whose full-mask lane was authored with every symbol, not left absent; `UseDefaults` must not replace them. Empty for nearly every segment.
    pub explicit_full: Vec<u32>,
}

impl Segment {
    pub fn new(lanes: Vec<u64>) -> Self {
        Segment {
            lanes,
            optional: false,
            iterative: false,
            explicit_full: Vec::new(),
        }
    }
    pub fn optional(lanes: Vec<u64>) -> Self {
        Segment {
            lanes,
            optional: true,
            iterative: false,
            explicit_full: Vec::new(),
        }
    }
    /// Marks the segment a Kleene star: it must already be optional.
    pub fn with_iterative(mut self, iterative: bool) -> Self {
        self.iterative = iterative;
        self
    }
    pub fn with_explicit_full(mut self, explicit_full: Vec<u32>) -> Self {
        self.explicit_full = explicit_full;
        self
    }
    /// Whether this segment is an optional Kleene-star node.
    #[inline]
    pub fn is_star(&self) -> bool {
        self.iterative && self.optional
    }
}

/// A match result (C# `FstResult`, acceptor projection). `registers` is the flat `register_count * 2` scaffold; use `Fst::get_offsets` to read a group span.
#[derive(Clone, Debug)]
pub struct FstResult {
    pub id: Option<String>,
    pub registers: Vec<Register>,
    /// Accept priority (`AcceptInfo.Priority`); `-1` when the state had no accept info.
    pub priority: i32,
    pub is_lazy: bool,
    /// Position of `NextAnnotation` (the not-yet-consumed segment index, or `n` at end).
    pub next_ann: i32,
    /// Insertion order within a start position (`FstResult.Order`).
    pub order: usize,
}

impl FstResult {
    /// C# `FstResult.Equals` (acceptor): same id and value-equal registers (output is unchanged).
    pub(super) fn result_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.registers.len() == other.registers.len()
            && self
                .registers
                .iter()
                .zip(&other.registers)
                .all(|(a, b)| a.value_eq(b))
    }
}
