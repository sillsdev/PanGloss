//! Feature structures for the HermitCrab engine.
//!
//! Two representations share this crate:
//! - **Bit-vector symbolic FS** — the primary form for closed-class segment-domain features
//!   (phonetic features on shape nodes, natural-class constraints on FST arcs). One `u64` lane
//!   per symbolic feature; unify = lane-wise AND. This is what C# #446 proved is the hot-path
//!   common case (its `ulong[]` flat-unify fast path), made primary here.
//! - **DAG unifier** — the full port for syntactic/head/foot/realizational feature structures
//!   that can nest, carry string features, and bind variables.
//!
//! Frozen instances are interned to `FsId(u32)` so the analysis state key and all gating comparisons are
//! integer compares.
#![forbid(unsafe_code)]

pub mod bitvec;
pub mod interner;
pub mod ops;
pub mod tree;

pub use bitvec::{flat_unifiable, full_mask, SymbolBits};
pub use interner::Interner;
pub use ops::{
    add, is_unifiable, is_unifiable_with_priority_union, priority_union, remove_paths, subsumes,
    subtract, unify, union,
};
pub use tree::{
    FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue,
    INLINE_BYTES as FEATURE_STRUCT_INLINE_BYTES,
};

/// Stable per-grammar identity of a frozen feature structure.
///
/// Assigned by an `Interner`; equality is a `u32` compare, which is the whole point — it turns
/// the analysis state key and every gating comparison into integer compares.
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct FsId(pub u32);

// Hot-struct size discipline: `SymbolBits`/`FsId` are compared/copied in the traversal hot paths, so a refactor must not silently fatten them.
const _: () = assert!(std::mem::size_of::<SymbolBits>() == 8);
const _: () = assert!(std::mem::size_of::<FsId>() == 4);
