//! Shapes and annotations (plan §5.2).
//!
//! A **frozen shape** is a contiguous struct-of-arrays block (no node objects, no in-array
//! linked list, no annotation tree) interned per parse to a `ShapeId`. This is the Rust-native
//! form of C#'s flat `Shape`: C# kept a doubly-linked list inside its flat arrays only to
//! preserve `ShapeNode` reference identity and O(1) splice under the existing API; Rust owes
//! nothing to that API, so a shape is just parallel `Box<[_]>` columns.
//!
//! A C# `Shape` is always bracketed by a left and a right anchor node (`LeftSideAnchor` /
//! `RightSideAnchor`), with the segmented interior between them; we mirror that exactly so node
//! indices and counts line up with the managed engine for the §8 layer-1 segmentation gate.
//!
//! ## Scope note
//! M1 implemented the segmentation-relevant core: node kind + char-definition reference + flags,
//! an append `ShapeBuilder`, and the `ShapeId` interner. **M3 (this file) adds** the per-node
//! **feature matrix** (`W` symbolic `u64` lanes per node, plan §5.2/§5.3) and the positional
//! copy-on-write mutation ops (`insert`/`delete`/`modify`) that phonological rewrite rules need.
//!
//! ## Feature lanes (plan §5.2/§5.3)
//! Each node carries `W` inline `u64` lanes, stored SoA in one flat `feat_lanes` block: node `i`'s
//! lanes are `feat_lanes[i*W .. (i+1)*W]`. One lane is one symbolic feature's
//! `pg_featstruct::SymbolBits` set
//! (raw `u64`, so [`node_lanes`](Shape::node_lanes) feeds `pg_featstruct::flat_unifiable` with no
//! newtype friction). `W` (`feat_width`) is fixed per shape.
//!
//! These lanes are **inline-mutable storage, not derived from `char_def`**: feature-change
//! rewrite rules mutate a node's features away from any character definition, so a `char_def`-only
//! representation cannot express post-rule state. After a feature-change (`modify`), `char_def` is
//! deliberately **left stale** (it is the as-segmented character identity used for the display
//! signature); the live phonological state is the lanes, and the two intentionally diverge.
//!
//! Feature lanes are part of a shape's **identity**: two shapes with identical structure but
//! differing lanes intern to different `ShapeId`s.
//!
//! The default lane fill for anchors / no-lane pushes is `u64::MAX` ("unconstrained", matching
//! `flat_unifiable`'s treatment of an absent lane); real segment lanes come from callers. Do not
//! later split the notion of "unconstrained" between `u64::MAX` and `full_mask(count)`.
#![forbid(unsafe_code)]

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use pg_featstruct::Interner;
use smallvec::SmallVec;

/// Sentinel `char_def` for anchor nodes (they reference no character definition).
pub const NO_CHAR_DEF: u32 = u32::MAX;

/// Per-table-sized bitset of character-definition ids (plan §13.1 Tier-1 #3's "char-def-set"
/// dimension, the port's analog of C#'s `StrRep` disjunction). **Not** `pg_featstruct::SymbolBits`:
/// that type is a fixed 8-byte/64-bit set for a different domain (feature-symbol values, verified
/// ≤37 across these grammars) with its own documented size invariant. A char-def table can be much
/// larger — Amharic has 418 `<SegmentDefinition>`s in one table — so this is a variable-length word
/// array, `SmallVec`-inlined for the common (≤64-member) case: Indonesian (30) and Sena (41) never
/// spill to the heap; only Amharic-scale tables (≥65 members) allocate.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CdBits(SmallVec<[u64; 1]>);

impl serde::Serialize for CdBits {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for CdBits {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let words = Vec::<u64>::deserialize(deserializer)?;
        Ok(CdBits(SmallVec::from_vec(words)))
    }
}

impl CdBits {
    pub fn empty() -> Self {
        CdBits(SmallVec::new())
    }

    pub fn insert(&mut self, id: u32) {
        let word = id as usize / 64;
        let bit = id as usize % 64;
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1u64 << bit;
    }

    /// Adds every member of `other`.
    pub fn add(&mut self, other: &CdBits) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }

    pub fn contains(&self, id: u32) -> bool {
        let word = id as usize / 64;
        let bit = id as usize % 64;
        self.0.get(word).is_some_and(|w| w & (1u64 << bit) != 0)
    }

    /// Whether every member id in `self` is also in `other`.
    pub fn is_subset(&self, other: &CdBits) -> bool {
        self.0
            .iter()
            .enumerate()
            .all(|(i, &w)| w & !other.0.get(i).copied().unwrap_or(0) == 0)
    }

    /// Number of member ids in the set.
    pub fn count(&self) -> usize {
        self.0.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Bytes allocated on the heap when this bitset exceeds its inline storage.
    pub fn heap_bytes(&self) -> usize {
        if self.0.spilled() {
            self.0.capacity() * std::mem::size_of::<u64>()
        } else {
            0
        }
    }

    /// Build from an iterator of member ids (order-independent; duplicate ids fold harmlessly).
    pub fn from_ids(ids: impl IntoIterator<Item = u32>) -> Self {
        let mut s = CdBits::empty();
        for id in ids {
            s.insert(id);
        }
        s
    }

    /// The set as a single `u64` word, when every member id is `< 64` — the P10 identity-lane
    /// consumer (`pg_rules::morph::segs_of`), which only engages on tables of ≤ 64 char-defs.
    /// `None` when any id ≥ 64 is present (Amharic-scale tables), telling the caller to fall back
    /// to the unrestricted (pre-P10) behavior rather than silently truncate membership.
    pub fn as_u64(&self) -> Option<u64> {
        if self.0.iter().skip(1).any(|&w| w != 0) {
            return None;
        }
        Some(self.0.first().copied().unwrap_or(0))
    }

    /// Bitwise-AND (set intersection) with `other`. P11 §4.3: the guess matcher's
    /// `MatchNodesWithPattern` port unifies two abstract (`NO_CHAR_DEF`) nodes' `CdSet`s when
    /// both the analysis word's node and the lexical-pattern node are class-derived — the
    /// identity-dimension analog of `FeatureStruct.Unify` narrowing two symbolic lanes to their
    /// common values.
    pub fn intersect(&self, other: &CdBits) -> CdBits {
        let n = self.0.len().max(other.0.len());
        let mut out = SmallVec::with_capacity(n);
        for i in 0..n {
            let a = self.0.get(i).copied().unwrap_or(0);
            let b = other.0.get(i).copied().unwrap_or(0);
            out.push(a & b);
        }
        CdBits(out)
    }
}

/// The char-def-set identity of an underspecified (`char_def == NO_CHAR_DEF`) shape node —
/// the port's analog of C#'s `StrRep` disjunction (plan §13.1 Tier-1 #3). Concrete/segmented nodes
/// never need this stored explicitly: they derive an implicit singleton from their own `char_def`
/// (see `Shape::node_cd_set`), matching the convention `root_trie.rs` already documents for
/// lexical lookup. This type stores the explicit set only for nodes born from a natural-class
/// insertion (`InsertSimpleContext`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum CdSet {
    /// No membership restriction beyond phonological-lane unifiability — matches any table entry whose lanes unify; the safe default, and a fast path avoiding a full-table bitset when a class truly means any segment.
    #[default]
    Unrestricted,
    /// Exactly these char-defs: a `NaturalClassKind::Segments` explicit member list, or a `NaturalClassKind::Feature` class's precomputed unifying set when it is a proper subset.
    Members(CdBits),
}

/// The *effective* char-def-set of a node, resolved at query time: concrete nodes (`char_def !=
/// NO_CHAR_DEF`) are an implicit singleton (their own identity, never stored); underspecified
/// nodes use their stored `CdSet`. Borrowed, not owned — built fresh by `Shape::node_cd_set`.
#[derive(Copy, Clone, Debug)]
pub enum EffectiveCdSet<'a> {
    Singleton(u32),
    Unrestricted,
    Members(&'a CdBits),
}

impl EffectiveCdSet<'_> {
    /// Is char-def `id` a member of this set?
    #[inline]
    pub fn contains(&self, id: u32) -> bool {
        match self {
            EffectiveCdSet::Singleton(s) => *s == id,
            EffectiveCdSet::Unrestricted => true,
            EffectiveCdSet::Members(b) => b.contains(id),
        }
    }
}

/// The kind of a shape node. `repr(u8)` so it packs into the SoA `kinds` column.
///
/// Mirrors the C# node "type" symbols (`HCFeatureSystem.LeftSideAnchor/RightSideAnchor`,
/// `Segment`, `Boundary`). Anchors bracket every shape; the interior is segments and boundaries.
#[derive(
    Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[repr(u8)]
pub enum NodeKind {
    LeftAnchor = 0,
    RightAnchor = 1,
    Segment = 2,
    Boundary = 3,
}

/// Per-node flag bits: `OPTIONAL` on segmented boundaries and `ITERATIVE` on Kleene-star patterns.
#[derive(
    Copy,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Debug,
    Default,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub struct NodeFlags(pub u8);

impl NodeFlags {
    pub const EMPTY: NodeFlags = NodeFlags(0);
    pub const OPTIONAL: u8 = 0b0000_0001;
    pub const ITERATIVE: u8 = 0b0000_0010;
    /// A restored deletion copy whose spelling set stays fixed while its stratum's phonological rules are undone (`Shape::without_flag` clears it when they are done).
    pub const PINNED: u8 = 0b0000_0100;

    #[inline]
    pub const fn is_optional(self) -> bool {
        self.0 & Self::OPTIONAL != 0
    }
    #[inline]
    pub const fn is_iterative(self) -> bool {
        self.0 & Self::ITERATIVE != 0
    }
    #[inline]
    pub const fn is_pinned(self) -> bool {
        self.0 & Self::PINNED != 0
    }
    #[inline]
    pub fn set(&mut self, bit: u8) {
        self.0 |= bit;
    }
}

/// A frozen phonetic shape: parallel SoA columns, bracketed by anchor nodes. The columns are immutable once
/// frozen (every edit goes through [`ShapeBuilder::from_shape`] and a fresh freeze), so `Clone` shares them
/// through one reference count instead of copying each column.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default)]
pub struct Shape {
    data: Arc<ShapeData>,
}

#[derive(Default)]
#[doc(hidden)]
pub struct ShapeData {
    /// Hash of every column below, stored the first time the shape is hashed (0 = not yet). `Hash` feeds only this value, so hashing a shared `Shape` walks the columns once, not once per dedup lookup; shapes that are frozen and never hashed pay nothing. Not part of equality.
    content_hash: AtomicU64,
    kinds: Box<[NodeKind]>,
    /// Index into the grammar's character-definition table, or `NO_CHAR_DEF` for anchors.
    char_defs: Box<[u32]>,
    flags: Box<[NodeFlags]>,
    /// Lanes-per-node (`W`). The `feat_lanes` block is `feat_width * len()` long.
    feat_width: u32,
    /// SoA feature matrix: node `i`'s lanes are `feat_lanes[i*feat_width .. (i+1)*feat_width]`.
    feat_lanes: Box<[u64]>,
    /// Explicit char-def-sets, consulted only when `char_defs[i] == NO_CHAR_DEF`. Sparse: ascending `(node, set)` pairs for the nodes whose producer set a restriction; every other node is `CdSet::Unrestricted` (concrete nodes ignore this column entirely), so the common shape stores nothing here.
    cd_sets: Box<[(u32, CdSet)]>,
    /// Sparse (node, feature) pairs for present full sets created by rewriting.
    generated_full: Box<[(u32, u32)]>,
    /// Features retaining unresolved variables from analysis.
    unresolved_variables: Box<[(u32, u32)]>,
}

/// What a `Shape` weighed while it held its seven columns inline. Byte-budget arithmetic (the root cache's table sizing, `Word` capture estimates) keeps using this figure so eviction, cache hits and capture ceilings do not move now that a `Shape` is one shared pointer.
pub const INLINE_COLUMNS_BYTES: usize = 120;

/// Bytes the stored content hash adds to `ShapeData` beyond [`INLINE_COLUMNS_BYTES`].
const CONTENT_HASH_BYTES: usize = std::mem::size_of::<u64>();

const _: () = assert!(std::mem::size_of::<Shape>() == std::mem::size_of::<usize>());
// The columns now live behind the pointer in `ShapeData`; on 64-bit targets the figure above is exactly their inline size (wasm32 pointers are half as wide, so it only holds there), so adding or widening a column fails the build here instead of silently shifting the budgets.
#[cfg(target_pointer_width = "64")]
const _: () =
    assert!(std::mem::size_of::<ShapeData>() == INLINE_COLUMNS_BYTES + CONTENT_HASH_BYTES);

/// The columns only: the lazily stored hash is not printed, so output does not depend on whether the shape was hashed.
impl std::fmt::Debug for ShapeData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShapeData")
            .field("kinds", &self.kinds)
            .field("char_defs", &self.char_defs)
            .field("flags", &self.flags)
            .field("feat_width", &self.feat_width)
            .field("feat_lanes", &self.feat_lanes)
            .field("cd_sets", &self.dense_cd_sets())
            .field("generated_full", &self.generated_full)
            .field("unresolved_variables", &self.unresolved_variables)
            .finish()
    }
}

impl PartialEq for ShapeData {
    fn eq(&self, other: &Self) -> bool {
        self.feat_width == other.feat_width
            && self.kinds == other.kinds
            && self.char_defs == other.char_defs
            && self.flags == other.flags
            && self.feat_lanes == other.feat_lanes
            && self.cd_sets == other.cd_sets
            && self.generated_full == other.generated_full
            && self.unresolved_variables == other.unresolved_variables
    }
}

impl Eq for ShapeData {}

impl ShapeData {
    /// The per-node view of the sparse set column, for diagnostics.
    fn dense_cd_sets(&self) -> Vec<&CdSet> {
        let mut sparse = self.cd_sets.iter().peekable();
        (0..self.kinds.len())
            .map(
                |node| match sparse.next_if(|(at, _)| *at as usize == node) {
                    Some((_, set)) => set,
                    None => &CdSet::Unrestricted,
                },
            )
            .collect()
    }

    fn column_hash(&self) -> u64 {
        let mut hasher = rustc_hash::FxHasher::default();
        self.kinds.hash(&mut hasher);
        self.char_defs.hash(&mut hasher);
        self.flags.hash(&mut hasher);
        self.feat_width.hash(&mut hasher);
        self.feat_lanes.hash(&mut hasher);
        // Feeds exactly what the dense per-node column fed (length, then every node's set), so the stored hash does not move.
        self.kinds.len().hash(&mut hasher);
        let mut sparse = self.cd_sets.iter().peekable();
        for node in 0..self.kinds.len() {
            match sparse.next_if(|(at, _)| *at as usize == node) {
                Some((_, set)) => set.hash(&mut hasher),
                None => CdSet::Unrestricted.hash(&mut hasher),
            }
        }
        self.generated_full.hash(&mut hasher);
        self.unresolved_variables.hash(&mut hasher);
        // 0 marks "not computed yet".
        hasher.finish().max(1)
    }
}

impl Hash for ShapeData {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut h = self.content_hash.load(Ordering::Relaxed);
        if h == 0 {
            h = self.column_hash();
            self.content_hash.store(h, Ordering::Relaxed);
        }
        state.write_u64(h);
    }
}

impl std::ops::Deref for Shape {
    type Target = ShapeData;
    #[inline]
    fn deref(&self) -> &ShapeData {
        &self.data
    }
}

impl Shape {
    /// Whether the two shapes are one allocation, which equal shapes need not be.
    #[inline]
    pub fn same_allocation(&self, other: &Shape) -> bool {
        Arc::ptr_eq(&self.data, &other.data)
    }

    /// Work units for hashing and comparing every component of this shape.
    pub fn key_work(&self) -> usize {
        self.cd_sets.iter().fold(
            self.len()
                .saturating_mul(3 + self.feat_width as usize)
                .saturating_add(self.generated_full.len())
                .saturating_add(self.unresolved_variables.len()),
            |total, (_, set)| match set {
                CdSet::Members(bits) => total.saturating_add(bits.0.len()),
                CdSet::Unrestricted => total,
            },
        )
    }

    /// Heap bytes this shape's allocations take: the shared block, each non-empty column and each spilled set, rounded as a 64-bit glibc chunk (8-byte header, 16-byte steps, 32 minimum). Never below the allocator's chunks and at most one 16-byte step per column above them, unlike the loose [`Shape::heap_bytes_upper_bound`]; counts the shared block in full even when other shapes point at it.
    pub fn heap_bytes(&self) -> usize {
        fn chunk(bytes: usize) -> usize {
            if bytes == 0 {
                0
            } else {
                (bytes.saturating_add(8 + 15) & !15).max(32)
            }
        }
        // A column shrunk in place by `into_boxed_slice` can keep up to one 16-byte step more, so each is charged that slack.
        fn column<T>(len: usize) -> usize {
            match chunk(len.saturating_mul(std::mem::size_of::<T>())) {
                0 => 0,
                bytes => bytes + 16,
            }
        }
        let spilled = self.cd_sets.iter().fold(0, |total, (_, set)| match set {
            CdSet::Members(bits) if bits.0.spilled() => {
                total + chunk(bits.0.capacity() * std::mem::size_of::<u64>())
            }
            _ => total,
        });
        chunk(2 * std::mem::size_of::<usize>() + std::mem::size_of::<ShapeData>())
            + column::<NodeKind>(self.kinds.len())
            + column::<u32>(self.char_defs.len())
            + column::<NodeFlags>(self.flags.len())
            + column::<u64>(self.feat_lanes.len())
            + column::<(u32, CdSet)>(self.cd_sets.len())
            + column::<(u32, u32)>(self.generated_full.len())
            + column::<(u32, u32)>(self.unresolved_variables.len())
            + spilled
    }

    /// Conservative heap allocation charge for a cloned shape, including allocator overhead.
    pub fn heap_bytes_upper_bound(&self) -> usize {
        fn allocation(bytes: usize) -> usize {
            if bytes == 0 {
                0
            } else {
                bytes.saturating_mul(2).saturating_add(4096)
            }
        }
        let columns = allocation(self.kinds.len() * std::mem::size_of::<NodeKind>())
            .saturating_add(allocation(
                self.char_defs.len() * std::mem::size_of::<u32>(),
            ))
            .saturating_add(allocation(
                self.flags.len() * std::mem::size_of::<NodeFlags>(),
            ))
            .saturating_add(allocation(
                self.feat_lanes.len() * std::mem::size_of::<u64>(),
            ))
            .saturating_add(allocation(self.kinds.len() * std::mem::size_of::<CdSet>()));
        let columns = columns.saturating_add(allocation(
            self.generated_full.len() * std::mem::size_of::<(u32, u32)>(),
        ));
        let columns = columns.saturating_add(allocation(
            self.unresolved_variables.len() * std::mem::size_of::<(u32, u32)>(),
        ));
        self.cd_sets
            .iter()
            .fold(columns, |total, (_, set)| match set {
                CdSet::Members(bits) if bits.0.spilled() => {
                    total.saturating_add(allocation(bits.0.capacity() * std::mem::size_of::<u64>()))
                }
                _ => total,
            })
    }

    /// Number of nodes, **including the two anchors**.
    #[inline]
    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    #[inline]
    pub fn kind(&self, i: usize) -> NodeKind {
        self.kinds[i]
    }

    #[inline]
    pub fn char_def(&self, i: usize) -> u32 {
        self.char_defs[i]
    }

    #[inline]
    pub fn flags(&self, i: usize) -> NodeFlags {
        self.flags[i]
    }

    /// The same shape with every `PINNED` node released, its spelling set dropped so it matches by features alone; a clone when no node is pinned.
    pub fn unpinned(&self) -> Shape {
        if !self.flags.iter().any(|f| f.is_pinned()) {
            return self.clone();
        }
        let mut b = ShapeBuilder::from_shape(self);
        for i in 0..b.flags.len() {
            if b.flags[i].is_pinned() {
                b.flags[i].0 &= !NodeFlags::PINNED;
                b.set_cd_set(i, CdSet::Unrestricted);
            }
        }
        b.freeze()
    }

    /// Lanes-per-node (`W`). Zero for a shape built without a feature matrix.
    #[inline]
    pub fn feat_width(&self) -> u32 {
        self.feat_width
    }

    /// Node `i`'s feature lanes (`W` `u64`s), ready to pass to `pg_featstruct::flat_unifiable`.
    /// Empty slice when the shape has no feature matrix (`feat_width == 0`).
    #[inline]
    pub fn node_lanes(&self, i: usize) -> &[u64] {
        let w = self.feat_width as usize;
        &self.feat_lanes[i * w..i * w + w]
    }

    /// Feature indexes whose full values were produced by a rewrite on this node.
    pub fn generated_full_features(&self, i: usize) -> impl Iterator<Item = u32> + '_ {
        self.generated_full
            .iter()
            .filter_map(move |&(node, feature)| (node as usize == i).then_some(feature))
    }

    /// Feature indices whose symbolic values remain unresolved.
    pub fn unresolved_variable_features(&self, i: usize) -> impl Iterator<Item = u32> + '_ {
        self.unresolved_variables
            .iter()
            .filter_map(move |&(node, feature)| (node as usize == i).then_some(feature))
    }

    /// The effective char-def-set identity of node `i` (plan §13.1 Tier-1 #3): a concrete node
    /// (`char_def != NO_CHAR_DEF`) is an implicit singleton of its own identity; an underspecified
    /// node (natural-class insertion) uses its stored `CdSet`. See `EffectiveCdSet`.
    #[inline]
    pub fn node_cd_set(&self, i: usize) -> EffectiveCdSet<'_> {
        let cd = self.char_defs[i];
        if cd != NO_CHAR_DEF {
            return EffectiveCdSet::Singleton(cd);
        }
        let at = i as u32;
        match self.cd_sets.binary_search_by_key(&at, |(node, _)| *node) {
            Ok(k) => match &self.cd_sets[k].1 {
                CdSet::Unrestricted => EffectiveCdSet::Unrestricted,
                CdSet::Members(b) => EffectiveCdSet::Members(b),
            },
            Err(_) => EffectiveCdSet::Unrestricted,
        }
    }

    /// The interior nodes (segments and boundaries), i.e. everything but the two anchors, as
    /// `(index, NodeKind, char_def, NodeFlags)`. This is the projection the segmentation gate
    /// compares against the managed engine.
    pub fn interior(&self) -> impl Iterator<Item = (usize, NodeKind, u32, NodeFlags)> + '_ {
        (0..self.len())
            .map(move |i| (i, self.kinds[i], self.char_defs[i], self.flags[i]))
            .filter(|&(_, k, _, _)| k != NodeKind::LeftAnchor && k != NodeKind::RightAnchor)
    }
}

/// Builds a `Shape`, either by **appending** interior nodes between the anchors then
/// [`finish`](Self::finish)ing, or by **copy-on-write mutation** of a frozen shape
/// ([`from_shape`](Self::from_shape) → `insert`/`delete`/`modify` → [`freeze`](Self::freeze)).
///
/// ## Two entry points, two finishers
/// - **Append path** (segmentation): [`new`](Self::new)/[`with_features`](Self::with_features)
///   start with the left anchor present; `push_*` append interior nodes; [`finish`](Self::finish)
///   appends the right anchor and freezes.
/// - **Mutation path** (rule RHS application, plan §5.2): [`from_shape`](Self::from_shape) memcpys
///   a frozen shape's SoA columns (**including both anchors**) into scratch `Vec`s, positional
///   `insert`/`delete`/`modify` edit them, and [`freeze`](Self::freeze) boxes them as-is. The copy
///   makes the builder fully independent of the source frozen shape (COW).
///
/// Both paths maintain the SoA invariant `feat_lanes.len() == feat_width * node_count`.
///
/// ## Positional-index contract
/// `insert`/`delete`/`modify` operate on the builder's **current** node positions, so indices
/// shift as you mutate (a delete at `i` moves everything after `i` down by one; an insert at `i`
/// moves everything from `i` up by one). A caller performing several deletes must therefore work
/// in descending index order or pre-collect the target positions — exactly as C#
/// `NarrowSynthesisRewriteSubruleSpec` snapshots `GetNodes(range).ToArray()` before deleting.
#[derive(Debug)]
pub struct ShapeBuilder {
    kinds: Vec<NodeKind>,
    char_defs: Vec<u32>,
    flags: Vec<NodeFlags>,
    feat_width: u32,
    feat_lanes: Vec<u64>,
    /// Ascending `(node, set)` pairs, never `Unrestricted`; see `ShapeData::cd_sets`.
    cd_sets: Vec<(u32, CdSet)>,
    generated_full: Vec<(u32, u32)>,
    unresolved_variables: Vec<(u32, u32)>,
}

impl ShapeBuilder {
    /// A new feature-less (`feat_width == 0`) builder containing just the left anchor.
    pub fn new() -> Self {
        Self::with_features(0)
    }

    /// A new feature-less builder with interior capacity reserved (anchors included).
    pub fn with_interior_capacity(cap: usize) -> Self {
        Self::with_features_capacity(0, cap)
    }

    /// A new builder with a `feat_width`-lane feature matrix, containing just the left anchor.
    pub fn with_features(feat_width: u32) -> Self {
        Self::with_features_capacity(feat_width, 0)
    }

    /// A new feature-matrix builder with interior capacity reserved (anchors included).
    pub fn with_features_capacity(feat_width: u32, cap: usize) -> Self {
        let w = feat_width as usize;
        let mut b = ShapeBuilder {
            kinds: Vec::with_capacity(cap + 2),
            char_defs: Vec::with_capacity(cap + 2),
            flags: Vec::with_capacity(cap + 2),
            feat_width,
            feat_lanes: Vec::with_capacity((cap + 2) * w),
            cd_sets: Vec::new(),
            generated_full: Vec::new(),
            unresolved_variables: Vec::new(),
        };
        b.push(NodeKind::LeftAnchor, NO_CHAR_DEF, NodeFlags::EMPTY);
        b
    }

    /// Start a copy-on-write mutation builder from a frozen shape: memcpy its SoA columns and
    /// feature lanes (both anchors included) into scratch. Independent of `src` after this call.
    pub fn from_shape(src: &Shape) -> Self {
        ShapeBuilder {
            kinds: src.kinds.to_vec(),
            char_defs: src.char_defs.to_vec(),
            flags: src.flags.to_vec(),
            feat_width: src.feat_width,
            feat_lanes: src.feat_lanes.to_vec(),
            cd_sets: src.cd_sets.to_vec(),
            generated_full: src.generated_full.to_vec(),
            unresolved_variables: src.unresolved_variables.to_vec(),
        }
    }

    /// Records node `index`'s char-def-set, keeping the column sparse: `Unrestricted` is the absence of an entry.
    fn set_cd_set(&mut self, index: usize, cd_set: CdSet) {
        let at = index as u32;
        match self.cd_sets.binary_search_by_key(&at, |(node, _)| *node) {
            Ok(k) if cd_set == CdSet::Unrestricted => {
                self.cd_sets.remove(k);
            }
            Ok(k) => self.cd_sets[k].1 = cd_set,
            Err(_) if cd_set == CdSet::Unrestricted => {}
            Err(k) => self.cd_sets.insert(k, (at, cd_set)),
        }
    }

    /// Append a node with an explicit `feat_width`-long lane row.
    #[inline]
    fn push_with_lanes(&mut self, kind: NodeKind, char_def: u32, flags: NodeFlags, lanes: &[u64]) {
        assert_eq!(
            lanes.len(),
            self.feat_width as usize,
            "lane row width must equal feat_width"
        );
        self.kinds.push(kind);
        self.char_defs.push(char_def);
        self.flags.push(flags);
        self.feat_lanes.extend_from_slice(lanes);
    }

    /// Append a node, defaulting its `feat_width` lanes to `u64::MAX` ("unconstrained").
    #[inline]
    fn push(&mut self, kind: NodeKind, char_def: u32, flags: NodeFlags) {
        self.kinds.push(kind);
        self.char_defs.push(char_def);
        self.flags.push(flags);
        self.feat_lanes
            .resize(self.feat_lanes.len() + self.feat_width as usize, u64::MAX);
    }

    /// Append a segment node referencing character definition `char_def`, with default
    /// (unconstrained) lanes.
    pub fn push_segment(&mut self, char_def: u32) {
        self.push(NodeKind::Segment, char_def, NodeFlags::EMPTY);
    }

    /// Append a segment node with an explicit feature-lane row (`lanes.len()` must be `feat_width`).
    pub fn push_segment_with_lanes(&mut self, char_def: u32, lanes: &[u64]) {
        self.push_with_lanes(NodeKind::Segment, char_def, NodeFlags::EMPTY, lanes);
    }

    /// Append a boundary node. Boundaries are `OPTIONAL` after word segmentation (C#
    /// `node.Annotation.Optional = node.Type() == Boundary`). Lanes default to unconstrained.
    pub fn push_boundary(&mut self, char_def: u32) {
        self.push(NodeKind::Boundary, char_def, NodeFlags(NodeFlags::OPTIONAL));
    }

    /// Append a boundary node with an explicit feature-lane row.
    pub fn push_boundary_with_lanes(&mut self, char_def: u32, lanes: &[u64]) {
        self.push_with_lanes(
            NodeKind::Boundary,
            char_def,
            NodeFlags(NodeFlags::OPTIONAL),
            lanes,
        );
    }

    /// Append a `NO_CHAR_DEF` segment node with explicit lanes **and** an explicit char-def-set
    /// (plan §13.1 Tier-1 #3): the `InsertSimpleContext` insertion path, which must carry the
    /// natural class's real membership instead of the default `CdSet::Unrestricted`.
    pub fn push_segment_with_lanes_and_set(&mut self, lanes: &[u64], cd_set: CdSet) {
        self.push_with_lanes(NodeKind::Segment, NO_CHAR_DEF, NodeFlags::EMPTY, lanes);
        self.set_cd_set(self.kinds.len() - 1, cd_set);
    }

    /// OR `bits` into the most-recently-pushed node's flags (audit C finding N3: the
    /// `PhoneticShape` pattern language's optional-group `([Seg])` and Kleene-star `[Seg]*`
    /// syntax retroactively mark the *already-pushed* natural-class node, mirroring C#
    /// `nodesList[nodesList.Count - 1].Annotation.Optional`/`.SetIterative(true)`
    /// (`CharacterDefinitionTable.GetShapeNodes`, `CharacterDefinitionTable.cs:174-195`). No-op on
    /// an empty builder (defensive; callers only ever invoke this right after a successful push).
    pub fn set_last_flags(&mut self, bits: u8) {
        if let Some(f) = self.flags.last_mut() {
            f.set(bits);
        }
    }

    /// Number of nodes currently in the builder (**including anchors present**).
    #[inline]
    pub fn len(&self) -> usize {
        self.kinds.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.kinds.is_empty()
    }

    /// Number of interior nodes appended so far (excludes the left anchor; append-path helper).
    pub fn interior_len(&self) -> usize {
        self.kinds.len() - 1
    }

    /// Insert a node at position `index`, shifting nodes at `index..` up by one (models C#
    /// `Shape.AddAfter`, the segment-insertion primitive of the epenthesis/narrow rewrite specs).
    ///
    /// `index` must land the new node strictly between the anchors (`1..=len-1`); `lanes.len()`
    /// must equal `feat_width`.
    pub fn insert(
        &mut self,
        index: usize,
        kind: NodeKind,
        char_def: u32,
        flags: NodeFlags,
        lanes: &[u64],
    ) {
        assert_eq!(
            lanes.len(),
            self.feat_width as usize,
            "lane row width must equal feat_width"
        );
        assert!(
            index >= 1 && index < self.kinds.len(),
            "insert index must be interior (between the anchors)"
        );
        for (node, _) in self
            .generated_full
            .iter_mut()
            .chain(&mut self.unresolved_variables)
        {
            if *node as usize >= index {
                *node += 1;
            }
        }
        self.kinds.insert(index, kind);
        self.char_defs.insert(index, char_def);
        self.flags.insert(index, flags);
        let w = self.feat_width as usize;
        // One tail shift for the whole row, not one per lane.
        let at = index * w;
        let old = self.feat_lanes.len();
        self.feat_lanes.resize(old + w, 0);
        self.feat_lanes.copy_within(at..old, at + w);
        self.feat_lanes[at..at + w].copy_from_slice(lanes);
        for (node, _) in &mut self.cd_sets {
            if *node as usize >= index {
                *node += 1;
            }
        }
    }

    /// [`insert`](Self::insert) with an explicit char-def-set on the new (always `NO_CHAR_DEF`,
    /// `Segment`) node — the counterpart of
    /// [`push_segment_with_lanes_and_set`](Self::push_segment_with_lanes_and_set) for the
    /// positional-mutation path (plan §13.1 Tier-1 #3).
    pub fn insert_with_set(
        &mut self,
        index: usize,
        flags: NodeFlags,
        lanes: &[u64],
        cd_set: CdSet,
    ) {
        self.insert(index, NodeKind::Segment, NO_CHAR_DEF, flags, lanes);
        self.set_cd_set(index, cd_set);
    }

    /// Delete the node at position `index`, shifting nodes after it down by one (models C#
    /// `Shape.Remove` / the narrow rewrite spec's target deletion). `index` must be interior
    /// (not an anchor).
    pub fn delete(&mut self, index: usize) {
        assert!(
            self.kinds[index] != NodeKind::LeftAnchor && self.kinds[index] != NodeKind::RightAnchor,
            "cannot delete an anchor node"
        );
        self.generated_full
            .retain(|(node, _)| *node as usize != index);
        self.unresolved_variables
            .retain(|(node, _)| *node as usize != index);
        for (node, _) in self
            .generated_full
            .iter_mut()
            .chain(&mut self.unresolved_variables)
        {
            if *node as usize > index {
                *node -= 1;
            }
        }
        self.kinds.remove(index);
        self.char_defs.remove(index);
        self.flags.remove(index);
        let w = self.feat_width as usize;
        // One tail shift for the whole row, not one per lane.
        let at = index * w;
        let old = self.feat_lanes.len();
        self.feat_lanes.copy_within(at + w..old, at);
        self.feat_lanes.truncate(old - w);
        self.cd_sets.retain(|(node, _)| *node as usize != index);
        for (node, _) in &mut self.cd_sets {
            if *node as usize > index {
                *node -= 1;
            }
        }
    }

    /// Set the rewrite-produced full feature values for a node.
    pub fn set_generated_full(&mut self, index: usize, features: &[u32]) {
        assert!(index < self.kinds.len());
        self.generated_full
            .retain(|(node, _)| *node as usize != index);
        self.generated_full
            .extend(features.iter().map(|&f| (index as u32, f)));
        self.generated_full.sort_unstable();
    }

    /// Set unresolved symbolic feature indices for a node.
    pub fn set_unresolved_variables(&mut self, index: usize, features: &[u32]) {
        assert!(index < self.kinds.len());
        self.unresolved_variables
            .retain(|(node, _)| *node as usize != index);
        self.unresolved_variables
            .extend(features.iter().map(|&f| (index as u32, f)));
        self.unresolved_variables.sort_unstable();
    }

    /// Feature-change: replace node `index`'s lanes with `lanes` (`lanes.len()` must be
    /// `feat_width`). Models the priority-union RHS of C# `FeatureSynthesisRewriteSubruleSpec`:
    /// pg-shape is pure storage, so the **caller** computes the post-union lanes (reading
    /// `Shape::node_lanes`, unifying with `pg_featstruct` ops + the grammar's per-feature masks)
    /// and hands in the full resulting row. `char_def` is deliberately **left unchanged** — it
    /// remains the as-segmented display identity even though the live features now diverge from it.
    /// The node's `CdSet` (plan §13.1 Tier-1 #3) is likewise **left untouched** by design: a
    /// feature-changing rule narrows which lanes are pinned, not which literal characters/segments
    /// are being talked about (C#'s `StrRep` is a distinct FS slot a plain feature `PriorityUnion`
    /// never touches) — this method simply never writes `cd_sets[index]`, so the caller gets
    /// carry-forward for free.
    pub fn modify(&mut self, index: usize, lanes: &[u64]) {
        let w = self.feat_width as usize;
        assert_eq!(lanes.len(), w, "lane row width must equal feat_width");
        assert!(
            self.kinds[index] != NodeKind::LeftAnchor && self.kinds[index] != NodeKind::RightAnchor,
            "cannot modify features of an anchor node"
        );
        self.feat_lanes[index * w..index * w + w].copy_from_slice(lanes);
    }

    /// Read node `index`'s current lanes (mutation-path inspection helper).
    #[inline]
    pub fn node_lanes(&self, index: usize) -> &[u64] {
        let w = self.feat_width as usize;
        &self.feat_lanes[index * w..index * w + w]
    }

    /// Append the right anchor and freeze into an immutable `Shape` (append path).
    pub fn finish(mut self) -> Shape {
        self.push(NodeKind::RightAnchor, NO_CHAR_DEF, NodeFlags::EMPTY);
        self.into_shape()
    }

    /// Freeze the builder's current nodes as-is into an immutable `Shape` (mutation path — the
    /// anchors are already present from [`from_shape`](Self::from_shape)).
    pub fn freeze(self) -> Shape {
        debug_assert_eq!(self.kinds.first(), Some(&NodeKind::LeftAnchor));
        debug_assert_eq!(self.kinds.last(), Some(&NodeKind::RightAnchor));
        self.into_shape()
    }

    fn into_shape(self) -> Shape {
        debug_assert_eq!(
            self.feat_lanes.len(),
            self.kinds.len() * self.feat_width as usize
        );
        Shape {
            data: Arc::new(ShapeData {
                content_hash: AtomicU64::new(0),
                kinds: self.kinds.into_boxed_slice(),
                char_defs: self.char_defs.into_boxed_slice(),
                flags: self.flags.into_boxed_slice(),
                feat_width: self.feat_width,
                feat_lanes: self.feat_lanes.into_boxed_slice(),
                cd_sets: self.cd_sets.into_boxed_slice(),
                generated_full: self.generated_full.into_boxed_slice(),
                unresolved_variables: self.unresolved_variables.into_boxed_slice(),
            }),
        }
    }
}

impl Default for ShapeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Per-parse identity of a frozen, interned shape (plan §5.2). Clone = copy this id; memo-key
/// shape equality = integer compare.
#[derive(Copy, Clone, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct ShapeId(pub u32);

/// Hash-cons interner for shapes (per-parse scope; lives in the parse arena, plan §6.2). Reuses
/// the generic `Interner` from `pg-featstruct` but hands back a distinct `ShapeId` type.
#[derive(Debug, Default, Clone)]
pub struct ShapeInterner {
    inner: Interner<Shape>,
}

impl ShapeInterner {
    pub fn new() -> Self {
        ShapeInterner {
            inner: Interner::new(),
        }
    }

    /// Intern a frozen shape; structurally-equal shapes get the same id.
    pub fn intern(&mut self, shape: Shape) -> ShapeId {
        ShapeId(self.inner.intern(shape).0)
    }

    /// The shape behind an id.
    pub fn get(&self, id: ShapeId) -> &Shape {
        self.inner.get(pg_featstruct::FsId(id.0))
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

// Ids are copied/compared in the memo and traversal hot paths; `NodeKind`/`NodeFlags` pack to one byte each so the SoA columns stay cache-dense.
const _: () = assert!(std::mem::size_of::<ShapeId>() == 4);
const _: () = assert!(std::mem::size_of::<NodeKind>() == 1);
const _: () = assert!(std::mem::size_of::<NodeFlags>() == 1);

impl serde::Serialize for Shape {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(serde::Serialize)]
        struct ShapeWire<'a> {
            kinds: &'a [NodeKind],
            char_defs: &'a [u32],
            flags: &'a [NodeFlags],
            feat_width: u32,
            feat_lanes: &'a [u64],
            cd_sets: &'a [(u32, CdSet)],
            generated_full: &'a [(u32, u32)],
            unresolved_variables: &'a [(u32, u32)],
        }
        ShapeWire {
            kinds: &self.data.kinds,
            char_defs: &self.data.char_defs,
            flags: &self.data.flags,
            feat_width: self.data.feat_width,
            feat_lanes: &self.data.feat_lanes,
            cd_sets: &self.data.cd_sets,
            generated_full: &self.data.generated_full,
            unresolved_variables: &self.data.unresolved_variables,
        }
        .serialize(serializer)
    }
}

impl<'de> serde::Deserialize<'de> for Shape {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct ShapeWire {
            kinds: Box<[NodeKind]>,
            char_defs: Box<[u32]>,
            flags: Box<[NodeFlags]>,
            feat_width: u32,
            feat_lanes: Box<[u64]>,
            cd_sets: Box<[(u32, CdSet)]>,
            generated_full: Box<[(u32, u32)]>,
            unresolved_variables: Box<[(u32, u32)]>,
        }
        let wire = ShapeWire::deserialize(deserializer)?;
        let len = wire.kinds.len();
        if wire.char_defs.len() != len || wire.flags.len() != len {
            return Err(serde::de::Error::custom(
                "shape column lengths do not match kinds",
            ));
        }
        let expected_lanes = (wire.feat_width as usize)
            .checked_mul(len)
            .ok_or_else(|| serde::de::Error::custom("shape feat_lanes length overflow"))?;
        if wire.feat_lanes.len() != expected_lanes {
            return Err(serde::de::Error::custom(
                "shape feat_lanes length does not match feat_width * len",
            ));
        }
        let mut prev_node: Option<u32> = None;
        for (node, _) in &wire.cd_sets {
            if *node as usize >= len {
                return Err(serde::de::Error::custom(
                    "shape cd_sets node index out of bounds",
                ));
            }
            if prev_node.is_some_and(|prev| *node <= prev) {
                return Err(serde::de::Error::custom(
                    "shape cd_sets must be strictly sorted by node index",
                ));
            }
            prev_node = Some(*node);
        }
        for (label, pairs) in [
            ("generated_full", &wire.generated_full),
            ("unresolved_variables", &wire.unresolved_variables),
        ] {
            let mut prev: Option<(u32, u32)> = None;
            for &(node, feat) in pairs {
                if node as usize >= len {
                    return Err(serde::de::Error::custom(format!(
                        "shape {label} node index {node} out of bounds for len {len}"
                    )));
                }
                if feat >= wire.feat_width {
                    return Err(serde::de::Error::custom(format!(
                        "shape {label} feature index {feat} out of bounds for feat_width {}",
                        wire.feat_width
                    )));
                }
                if prev.is_some_and(|p| (node, feat) <= p) {
                    return Err(serde::de::Error::custom(format!(
                        "shape {label} must be strictly sorted and unique"
                    )));
                }
                prev = Some((node, feat));
            }
        }
        Ok(Shape {
            data: Arc::new(ShapeData {
                content_hash: AtomicU64::new(0),
                kinds: wire.kinds,
                char_defs: wire.char_defs,
                flags: wire.flags,
                feat_width: wire.feat_width,
                feat_lanes: wire.feat_lanes,
                cd_sets: wire.cd_sets,
                generated_full: wire.generated_full,
                unresolved_variables: wire.unresolved_variables,
            }),
        })
    }
}

#[cfg(test)]
mod tests;
