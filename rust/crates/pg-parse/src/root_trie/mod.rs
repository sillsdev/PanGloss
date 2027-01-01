//! Root-allomorph lexical-lookup trie (`RootAllomorphTrie` and `RootAllomorphIndex`).
//!
//! Faithful behavioral port of C# `RootAllomorphTrie` (`RootAllomorphTrie.cs`) and
//! `Morpher.SearchRootAllomorphs` (`Morpher.cs:343-347`) plus per-stratum trie construction
//! (`Morpher.cs:35-48`). Each stratum indexes all of its non-pattern root allomorphs' segment
//! shapes into a trie; `RootAllomorphTrie::search` walks an input shape's segment nodes through
//! the trie by **feature unification** (not string identity) and yields every matching root
//! allomorph.
//!
//! ## Why a direct trie and not `pg-fst`
//! 1. **Multi-accept-id.** The C# trie is one FSA with many accepting states, each carrying its
//!    own allomorph id (`RootAllomorphTrie.cs:31,50-52,59`). `pg_fst::CompileInput` compiles one
//!    pattern to one FSA with a single `accept_id` and cannot express a trie whose leaves carry
//!    distinct root ids.
//! 2. **Segment discrimination without phonological features.** In C# the trie arc condition is a
//!    shape node's full `FeatureStruct`; `CharacterDefinitionTable.Add` attaches `StrRep` only
//!    when a segment authors zero phonological `<FeatureValue>`s. The Rust engine models that
//!    identity with `char_def` (a dense per-table `CharDefId`). For feature-bearing grammars C#
//!    attaches no `StrRep`, so two distinct char-defs whose feature structs unify cross-match via
//!    the build-time `CharDefTable::unif_closure_rows` closure (absent for zero-feature tables).
//!
//! So the match predicate is: **`char_def` equality, OR closure membership when the table has one,
//! AND `pg_featstruct::flat_unifiable` on the phonological lanes.** Build and search both range
//! over `Segment` nodes only (skipping boundaries and anchors), matching C#'s
//! `ann.Type() == HCFeatureSystem.Segment` filter (`Morpher.cs:40`).
//!
//! ## Invariants introduced by the `char_def` key
//! - **Same-table segmentation.** `RootAllomorphTrie::search` requires the input shape to be
//!   segmented against the same stratum's character-definition table the trie was built from.
//! - **Stale `char_def` after feature-change.** `pg_shape::ShapeBuilder::modify` leaves a node's
//!   `char_def` as the as-segmented identity even when a phonological rule mutated its lanes,
//!   matching C#'s `StrRep` behavior during lexical lookup.

use pg_featstruct::flat_unifiable;
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::model::{AllomorphId, Grammar, LexEntryId, StratumId, TableId};
use pg_shape::{CdBits, CdSet, EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};
use std::borrow::Cow;

mod annotations;
mod walk;

pub use annotations::{EligibleNodes, KindNodes};
pub use walk::{
    take_identity_refusals, FuzzyTrieMatch, PrefixRootWalk, PrefixRootWalks, TrieEdit,
    NO_EDGE_CHAR_DEF,
};

#[cfg(test)]
use annotations::{ELIGIBLE_BELOW, ELIGIBLE_HERE};

// Includes row headers and lane payload; oversized tables use on-demand lanes instead.
const LANE_CACHE_BUDGET: usize = 2 * 1024 * 1024;

fn construction_lanes(
    table: &CharDefTable,
    feat_width: usize,
    budget: usize,
) -> Option<Box<[Box<[u64]>]>> {
    if feat_width == 0 {
        return None;
    }
    let bytes = table.iter().try_fold(0usize, |total, (_, cd)| {
        let lanes = cd.feature_lanes().len().checked_add(1)?;
        let payload = lanes.checked_mul(std::mem::size_of::<u64>())?;
        total.checked_add(std::mem::size_of::<Box<[u64]>>().checked_add(payload)?)
    });
    if bytes.is_none_or(|bytes| bytes > budget) {
        return None;
    }
    Some(
        table
            .iter()
            .map(|(_, cd)| cd.matching_lanes().into_boxed_slice())
            .collect(),
    )
}

/// A trie node: outgoing edges (keyed by `char_def`) and the root allomorphs that accept here.
#[derive(Debug, Default)]
struct TrieNode {
    edges: Vec<TrieEdge>,
    /// `(allomorph, owning entry)` pairs accepted at this node; homographs accumulate here.
    accepts: Vec<(AllomorphId, LexEntryId)>,
}

/// A trie edge: the segment's `char_def`, lanes, class set, and target node.
#[derive(Debug)]
struct TrieEdge {
    char_def: u32,
    lanes: Vec<u64>,
    /// Consulted only when `char_def == NO_CHAR_DEF`; concrete edges are implicit singletons.
    cd_set: CdSet,
    target: usize,
}

/// What [`distinct_segments_match`] needs to know about one side's char-def.
#[derive(Clone, Copy)]
pub(crate) struct SegmentKind {
    pub(crate) featureless: bool,
    pub(crate) provisional: bool,
    pub(crate) defined: bool,
}

/// Lane match of two different char-defs: distinct featureless or provisional pairs stay apart, and featureless matches defined on phonological lanes alone.
pub(crate) fn distinct_segments_match(
    (a, a_lanes): (SegmentKind, &[u64]),
    (b, b_lanes): (SegmentKind, &[u64]),
    feat_width: usize,
) -> bool {
    if (a.featureless && b.featureless) || (a.provisional && b.provisional) {
        return false;
    }
    if (a.featureless && b.defined) || (a.defined && b.featureless) {
        return flat_unifiable(
            &a_lanes[..a_lanes.len().min(feat_width)],
            &b_lanes[..b_lanes.len().min(feat_width)],
        );
    }
    flat_unifiable(a_lanes, b_lanes)
}

/// One stratum's root-allomorph trie (C# `RootAllomorphTrie`). Built once and searched many times.
#[derive(Debug)]
pub struct RootAllomorphTrie {
    nodes: Vec<TrieNode>,
    /// The stratum's character-definition table (used to resolve input `char_def`s to lanes).
    table: TableId,
    /// Phonological feature width (`grammar.phon_features.len()`).
    feat_width: usize,
    /// No authored phonological features, so a node's char-def set is its whole identity.
    featureless: bool,
    /// Segments with neither authored features nor provisional status.
    featureless_cds: CdBits,
    /// Compiler-supplied provisional segments.
    provisional_cds: CdBits,
    /// Segments with authored features.
    defined_cds: CdBits,
    /// Number of root allomorphs indexed (C# `_shapeCount`).
    allomorph_count: usize,
}

/// Returns each `Segment` node's concrete char-def id (`None` for pattern/anchor-free segments).
pub fn shape_segment_char_defs(shape: &Shape) -> Vec<Option<u32>> {
    (0..shape.len())
        .filter(|&i| shape.kind(i) == NodeKind::Segment)
        .map(|i| {
            let cd = shape.char_def(i);
            (cd != NO_CHAR_DEF).then_some(cd)
        })
        .collect()
}

impl RootAllomorphTrie {
    /// Build the trie for one stratum: index every non-pattern root allomorph of every lexical
    /// entry the stratum owns (`Morpher.cs:39-47`). `IsPattern` allomorphs are diverted into
    /// `collect_lexical_patterns` instead, mirroring C#'s partition.
    pub fn build(grammar: &Grammar, stratum: StratumId) -> RootAllomorphTrie {
        Self::build_with_lane_budget(grammar, stratum, LANE_CACHE_BUDGET)
    }

    fn build_with_lane_budget(
        grammar: &Grammar,
        stratum: StratumId,
        budget: usize,
    ) -> RootAllomorphTrie {
        let sd = &grammar.strata[stratum.0 as usize];
        let table = sd.table;
        let table_ref = &grammar.char_tables[table.0 as usize];
        let feat_width = grammar.phon_features.len();

        let mut featureless_cds = CdBits::empty();
        let mut provisional_cds = CdBits::empty();
        let mut defined_cds = CdBits::empty();
        for (id, cd) in table_ref.iter() {
            if cd.is_featureless() {
                featureless_cds.insert(id.0);
            }
            if cd.is_provisional() {
                provisional_cds.insert(id.0);
            }
            if cd.is_defined() {
                defined_cds.insert(id.0);
            }
        }
        let mut trie = RootAllomorphTrie {
            nodes: vec![TrieNode::default()], // root = index 0
            table,
            feat_width,
            featureless: grammar.phon_features.is_empty(),
            featureless_cds,
            provisional_cds,
            defined_cds,
            allomorph_count: 0,
        };

        let lanes_by_cd = construction_lanes(table_ref, feat_width, budget);
        for &le_id in &sd.entries {
            let entry = &grammar.entries[le_id.0 as usize];
            for allo in &entry.allomorphs {
                if allo.is_pattern {
                    continue;
                }
                let segs = shape_segments(
                    &allo.shape.shape,
                    table_ref,
                    lanes_by_cd.as_deref(),
                    feat_width,
                );
                trie.add_path(&segs, allo.id, le_id);
            }
        }
        // Edge and accept lists grow by doubling from four slots; most nodes hold one.
        trie.nodes.shrink_to_fit();
        for node in &mut trie.nodes {
            node.edges.shrink_to_fit();
            node.accepts.shrink_to_fit();
        }
        trie
    }

    /// Number of root allomorphs indexed (C# `_shapeCount`).
    #[inline]
    pub fn allomorph_count(&self) -> usize {
        self.allomorph_count
    }

    /// Number of trie nodes (structural introspection for tests/reports).
    #[inline]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Adds one root allomorph path, sharing edges with equal `char_def` (plus `cd_set`/lanes for pattern edges).
    fn add_path<L: AsRef<[u64]>>(
        &mut self,
        segs: &[(u32, L, CdSet)],
        allo: AllomorphId,
        entry: LexEntryId,
    ) {
        let mut cur = 0usize;
        for (cd, lanes, cd_set) in segs {
            let found = self.nodes[cur].edges.iter().position(|e| {
                e.char_def == *cd
                    && (*cd != NO_CHAR_DEF
                        || (e.cd_set == *cd_set && e.lanes.as_slice() == lanes.as_ref()))
            });
            cur = match found {
                Some(ei) => self.nodes[cur].edges[ei].target,
                None => {
                    let target = self.nodes.len();
                    self.nodes.push(TrieNode::default());
                    self.nodes[cur].edges.push(TrieEdge {
                        char_def: *cd,
                        lanes: lanes.as_ref().to_vec(),
                        cd_set: cd_set.clone(),
                        target,
                    });
                    target
                }
            };
        }
        self.nodes[cur].accepts.push((allo, entry));
        self.allomorph_count += 1;
    }

    /// The spellings each query node is limited to: every char-def-less node on a featureless grammar, only pinned copies on a featured one.
    fn query_identities(&self, shape: &Shape) -> Option<Vec<Option<CdBits>>> {
        if self.featureless {
            Some(shape_query_identities(shape))
        } else {
            shape_pinned_identities(shape)
        }
    }

    /// Whether concrete edge `e` lies outside a pinned deletion copy's spellings on a featured grammar (pattern edges are never refused).
    fn pin_refuses(
        &self,
        e: &TrieEdge,
        ident: Option<&CdBits>,
        closure: Option<&[CdBits]>,
    ) -> bool {
        !self.featureless
            && e.char_def != NO_CHAR_DEF
            && ident.is_some_and(|q| !self.edge_in_identity(e, q, closure))
    }

    /// Whether edge `e` accepts query segment `(cd, lanes)` (see docs/research/pg-parse-root-trie-design-notes.md for `NO_CHAR_DEF`).
    fn edge_matches(
        &self,
        e: &TrieEdge,
        cd: u32,
        lanes: &[u64],
        closure: Option<&[CdBits]>,
    ) -> bool {
        let cd_ok = cd == NO_CHAR_DEF
            || e.char_def == cd
            || (e.char_def != NO_CHAR_DEF
                && closure.is_some_and(|c| c[e.char_def as usize].contains(cd)))
            || (e.char_def == NO_CHAR_DEF
                && match &e.cd_set {
                    CdSet::Unrestricted => true,
                    CdSet::Members(b) => b.contains(cd),
                });
        if !cd_ok {
            return false;
        }
        if cd == NO_CHAR_DEF || e.char_def == NO_CHAR_DEF || cd == e.char_def {
            return flat_unifiable(lanes, &e.lanes);
        }
        let kind = |cd| SegmentKind {
            featureless: self.featureless_cds.contains(cd),
            provisional: self.provisional_cds.contains(cd),
            defined: self.defined_cds.contains(cd),
        };
        distinct_segments_match(
            (kind(cd), lanes),
            (kind(e.char_def), &e.lanes),
            self.feat_width,
        )
    }

    /// Whether a query node limited to the char-defs `q` may take edge `e` (C# StrRep set unification).
    fn edge_in_identity(&self, e: &TrieEdge, q: &CdBits, closure: Option<&[CdBits]>) -> bool {
        if e.char_def != NO_CHAR_DEF {
            if q.contains(e.char_def) {
                return true;
            }
            if self.provisional_cds.contains(e.char_def) {
                return false;
            }
            return closure.is_some_and(|c| {
                let shared = c[e.char_def as usize].intersect(q);
                shared.count() > 0 && !shared.is_subset(&self.provisional_cds)
            });
        }
        match &e.cd_set {
            CdSet::Unrestricted => true,
            CdSet::Members(b) => b.intersect(q).count() > 0,
        }
    }
}

/// The `(char_def, phon-lanes, cd_set)` sequence of a shape's `Segment` nodes (boundaries/anchors skipped).
fn shape_segments<'a>(
    shape: &Shape,
    table: &CharDefTable,
    lanes_by_cd: Option<&'a [Box<[u64]>]>,
    feat_width: usize,
) -> Vec<(u32, Cow<'a, [u64]>, CdSet)> {
    let mut out = Vec::with_capacity(shape.len());
    for i in 0..shape.len() {
        if shape.kind(i) == NodeKind::Segment {
            let cd = shape.char_def(i);
            let cd_set = match shape.node_cd_set(i) {
                EffectiveCdSet::Members(b) => CdSet::Members(b.clone()),
                EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => CdSet::Unrestricted,
            };
            let lanes = if cd == NO_CHAR_DEF || feat_width == 0 {
                Cow::Borrowed(&[][..])
            } else if let Some(cache) = lanes_by_cd {
                Cow::Borrowed(cache[cd as usize].as_ref())
            } else {
                Cow::Owned(char_def_lanes(table, cd, feat_width))
            };
            out.push((cd, lanes, cd_set));
        }
    }
    out
}

/// The `(char_def, phon-lanes, optional)` sequence of an input shape's `Segment` nodes; prefers shape lanes when width matches.
fn shape_search_segments(
    shape: &Shape,
    table: &CharDefTable,
    feat_width: usize,
) -> Vec<(u32, Vec<u64>, bool)> {
    let use_shape_lanes = feat_width > 0
        && (shape.feat_width() as usize == feat_width
            || shape.feat_width() as usize == feat_width + 1);
    let mut out = Vec::new();
    for i in 0..shape.len() {
        if shape.kind(i) == NodeKind::Segment {
            let cd = shape.char_def(i);
            let lanes = if use_shape_lanes {
                shape.node_lanes(i).to_vec()
            } else {
                char_def_lanes(table, cd, feat_width)
            };
            out.push((cd, lanes, shape.flags(i).is_optional()));
        }
    }
    out
}

/// Per `Segment` node of `shape`, whether it is a Kleene-star node, aligned with `shape_search_segments`.
fn shape_iterative_flags(shape: &Shape) -> Vec<bool> {
    (0..shape.len())
        .filter(|&i| shape.kind(i) == NodeKind::Segment)
        .map(|i| shape.flags(i).is_iterative())
        .collect()
}

/// On a featured grammar, per query segment, the spellings a pinned deletion copy is limited to; `None` when no node is pinned.
fn shape_pinned_identities(shape: &Shape) -> Option<Vec<Option<CdBits>>> {
    let segs = || (0..shape.len()).filter(|&i| shape.kind(i) == NodeKind::Segment);
    if !segs().any(|i| shape.flags(i).is_pinned()) {
        return None;
    }
    Some(
        segs()
            .map(|i| match shape.node_cd_set(i) {
                EffectiveCdSet::Members(b)
                    if shape.flags(i).is_pinned() && shape.char_def(i) == NO_CHAR_DEF =>
                {
                    Some(b.clone())
                }
                _ => None,
            })
            .collect(),
    )
}

/// Per query segment, the char-defs a char-def-less node is limited to, aligned with `shape_search_segments`.
fn shape_query_identities(shape: &Shape) -> Vec<Option<CdBits>> {
    (0..shape.len())
        .filter(|&i| shape.kind(i) == NodeKind::Segment)
        .map(|i| match shape.node_cd_set(i) {
            EffectiveCdSet::Members(b) if shape.char_def(i) == NO_CHAR_DEF => Some(b.clone()),
            _ => None,
        })
        .collect()
}

/// A char-def's phonological feature lanes (empty for anchors / zero-phon-feature grammars).
fn char_def_lanes(table: &CharDefTable, cd: u32, feat_width: usize) -> Vec<u64> {
    if cd == NO_CHAR_DEF || feat_width == 0 {
        return Vec::new();
    }
    table.get(CharDefId(cd)).matching_lanes()
}

/// All strata's root-allomorph tries, built once (C# `Morpher._allomorphTries`, `Morpher.cs:35-48`).
#[derive(Debug)]
pub struct RootAllomorphIndex {
    tries: Vec<RootAllomorphTrie>,
}

impl RootAllomorphIndex {
    /// Build one trie per stratum (document order).
    pub fn build(grammar: &Grammar) -> RootAllomorphIndex {
        let tries = (0..grammar.strata.len())
            .map(|s| RootAllomorphTrie::build(grammar, StratumId(s as u8)))
            .collect();
        RootAllomorphIndex { tries }
    }

    /// Search `stratum`'s trie for root allomorphs matching `shape` (C# `Morpher.SearchRootAllomorphs`).
    pub fn search(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        shape: &Shape,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        self.tries[stratum.0 as usize].search(grammar, shape)
    }

    /// Per-prefix eligibility ends for `shape` in `stratum`'s trie; see `RootAllomorphTrie::eligible_prefix_ends`.
    pub fn eligible_prefix_ends(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        shape: &Shape,
        eligible: &EligibleNodes,
    ) -> Option<Vec<bool>> {
        self.tries[stratum.0 as usize].eligible_prefix_ends(grammar, shape, eligible)
    }

    /// Whether any prefix of `shape` matches an eligible root in `stratum`'s trie, stopping at the first match.
    pub fn has_eligible_prefix(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        shape: &Shape,
        eligible: &EligibleNodes,
    ) -> Option<bool> {
        self.tries[stratum.0 as usize].has_eligible_prefix(grammar, shape, eligible)
    }

    /// The `wanted` kinds of roots of `stratum` starting at any segment of `shape`; see `RootAllomorphTrie::kinds_present`.
    pub fn kinds_present(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        shape: &Shape,
        kinds: &KindNodes,
        wanted: u64,
    ) -> Option<u64> {
        self.tries[stratum.0 as usize].kinds_present(grammar, shape, kinds, wanted)
    }

    /// Where roots of `stratum` that start at segment `start` of `shape` can end; see `RootAllomorphTrie::root_ends`.
    pub fn root_ends(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        shape: &Shape,
        start: usize,
        kinds: &KindNodes,
        wanted: u64,
    ) -> Option<Vec<u64>> {
        self.tries[stratum.0 as usize].root_ends(grammar, shape, start, kinds, wanted)
    }

    /// The lazy first-member walks of `shape` in `stratum`'s trie; see `PrefixRootWalks`.
    pub fn prefix_root_walks<'t>(
        &'t self,
        grammar: &'t Grammar,
        stratum: StratumId,
        shape: &Shape,
    ) -> PrefixRootWalks<'t> {
        self.tries[stratum.0 as usize].prefix_root_walks(grammar, shape)
    }

    /// Walks `prefix` forward from `stratum`'s trie root and collects up to `limit` distinct
    /// matching `(allomorph, entry)` pairs in the reached subtrees.
    pub fn subtree_at_prefix(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        prefix: &Shape,
        accept: impl FnMut(AllomorphId, LexEntryId) -> bool,
        limit: usize,
    ) -> (Vec<(AllomorphId, LexEntryId)>, bool) {
        self.tries[stratum.0 as usize].subtree_at_prefix(grammar, prefix, accept, limit)
    }

    /// Walks `prefix` forward allowing up to 1 Damerau-Levenshtein edit; exact matches come first.
    pub fn subtree_at_prefix_fuzzy(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        prefix: &Shape,
        accept: impl FnMut(AllomorphId, LexEntryId) -> bool,
        limit: usize,
    ) -> (Vec<FuzzyTrieMatch>, bool) {
        self.tries[stratum.0 as usize].subtree_at_prefix_fuzzy(grammar, prefix, accept, limit)
    }

    /// The per-stratum trie (introspection for reports/tests).
    #[inline]
    pub fn trie(&self, stratum: StratumId) -> &RootAllomorphTrie {
        &self.tries[stratum.0 as usize]
    }

    /// Number of strata indexed.
    #[inline]
    pub fn stratum_count(&self) -> usize {
        self.tries.len()
    }
}

/// All lexical-pattern root allomorphs, flat across every stratum, in document order, mirroring
/// C#'s single `_lexicalPatterns` list (`Morpher.cs:74-85`).
pub fn collect_lexical_patterns(grammar: &Grammar) -> Vec<(AllomorphId, LexEntryId)> {
    let mut out = Vec::new();
    for sd in &grammar.strata {
        for &le_id in &sd.entries {
            let entry = &grammar.entries[le_id.0 as usize];
            for allo in &entry.allomorphs {
                if allo.is_pattern {
                    out.push((allo.id, le_id));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
