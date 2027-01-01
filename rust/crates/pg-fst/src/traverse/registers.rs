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

/// Number of `Packed` slots kept inline in an `Inst` (4 capture groups, 32 bytes) before spilling to a copy-on-write `Rc<[Packed]>`.
pub(super) const INLINE_REGS: usize = 8;

/// Capture registers of a live traversal instance: inline for small register files (no heap allocation or refcount traffic on clone/write), and copy-on-write `Rc<[Packed]>` for larger ones.
#[derive(Clone)]
pub(super) enum Regs {
    Inline {
        data: [Packed; INLINE_REGS],
        len: u8,
    },
    Shared(Rc<[Packed]>),
}

impl Regs {
    #[inline]
    pub(super) fn from_slice(src: &[Packed]) -> Self {
        if src.len() <= INLINE_REGS {
            let mut data = [Packed::UNSET; INLINE_REGS];
            data[..src.len()].copy_from_slice(src);
            Regs::Inline {
                data,
                len: src.len() as u8,
            }
        } else {
            Regs::Shared(Rc::from(src))
        }
    }

    #[inline]
    pub(super) fn as_slice(&self) -> &[Packed] {
        match self {
            Regs::Inline { data, len } => &data[..*len as usize],
            Regs::Shared(rc) => rc,
        }
    }

    #[inline]
    pub(super) fn is_shared(&self) -> bool {
        matches!(self, Regs::Shared(rc) if Rc::strong_count(rc) > 1)
    }

    /// Bytes this block holds on the heap (zero when inline).
    #[inline]
    pub(super) fn heap_bytes(&self) -> usize {
        match self {
            Regs::Inline { .. } => 0,
            Regs::Shared(rc) => 2 * std::mem::size_of::<usize>() + std::mem::size_of_val(&**rc),
        }
    }

    /// Mutable access to the registers: direct for inline storage, in place for a uniquely owned `Rc`, else a private copy first.
    #[inline]
    pub(super) fn writable(&mut self) -> &mut [Packed] {
        match self {
            Regs::Inline { data, len } => &mut data[..*len as usize],
            Regs::Shared(rc) => {
                if Rc::get_mut(rc).is_none() {
                    *rc = Rc::from(&**rc);
                }
                Rc::get_mut(rc).expect("a just-created Rc is unique")
            }
        }
    }
}

impl std::ops::Deref for Regs {
    type Target = [Packed];

    #[inline]
    fn deref(&self) -> &[Packed] {
        self.as_slice()
    }
}

/// A live traversal instance (C# `TraversalInstance`). `registers` stays inline up to `INLINE_REGS` slots and spills to copy-on-write `Rc<[Packed]>` beyond that.
/// See `docs/research/pg-fst-traverse-design-notes.md` for why this representation avoids eager deep copies.
#[derive(Clone)]
pub(super) struct Inst {
    pub(super) state: usize,
    pub(super) ann_index: usize,
    pub(super) registers: Regs,
    /// This instance's `Visited` record, the parent of the keys it spawns; `None` until the visited set has switched to its compact form.
    pub(super) record: Option<VisitedRecord>,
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
