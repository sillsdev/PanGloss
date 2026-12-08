//! Packed capture registers, live instances and the retained-capture charge.

use super::visited::VisitedRecord;
use super::*;

/// A capture register in one `u32` (bit 0 `has`, bit 1 `start`, the rest the offset): half the bytes of `Register`, which is what the visited set keeps one block of per configuration. Equality is `Register` equality on every register the traversal can build (`unset` is the single zero value).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Packed(pub(super) u32);

impl Packed {
    pub(super) const UNSET: Packed = Packed(0);

    #[inline]
    pub(super) fn at(offset: i32, start: bool) -> Packed {
        assert!(
            (0..1 << 30).contains(&offset),
            "register offset {offset} does not fit the packed form"
        );
        Packed(((offset as u32) << 2) | (u32::from(start) << 1) | 1)
    }

    #[inline]
    pub(super) fn unpack(self) -> Register {
        if self.0 & 1 == 0 {
            Register::unset()
        } else {
            Register::at((self.0 >> 2) as i32, self.0 & 2 != 0)
        }
    }
}

/// A live traversal instance (C# `TraversalInstance`). `registers` is copy-on-write shared (`Rc<[Packed]>`, one allocation): cloning an `Inst` is an O(1) refcount bump, and `writable` deep-copies lazily, only when an arc's non-empty command range actually writes.
/// See `docs/research/pg-fst-traverse-design-notes.md` for why this representation change was needed and why it's purely a representation change.
#[derive(Clone)]
pub(super) struct Inst {
    pub(super) state: usize,
    pub(super) ann_index: usize,
    pub(super) registers: Rc<[Packed]>,
    /// This instance's `Visited` record, the parent of the keys it spawns; `None` until the visited set has switched to its compact form.
    pub(super) record: Option<VisitedRecord>,
}

/// The registers of `rc` for writing: in place when this instance is their only owner, else a private copy first (the copy-on-write step `Rc::make_mut` did for `Rc<Vec<_>>`).
pub(super) fn writable(rc: &mut Rc<[Packed]>) -> &mut [Packed] {
    if Rc::get_mut(rc).is_none() {
        *rc = Rc::from(&**rc);
    }
    Rc::get_mut(rc).expect("a just-created Rc is unique")
}

/// Capture state charged to the active work budget; returns whatever is still charged when the traversal ends, however it ends.
pub(super) struct RetainedCharge(pub(super) usize);

impl RetainedCharge {
    pub(super) fn add(&mut self, bytes: usize) -> bool {
        if !crate::work::charge_retained(bytes) {
            return false;
        }
        self.0 += bytes;
        true
    }
}

impl Drop for RetainedCharge {
    fn drop(&mut self) {
        crate::work::release_retained(self.0);
    }
}
