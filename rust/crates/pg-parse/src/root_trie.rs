//! Root-allomorph lexical-lookup trie (plan §5.1 lexical lookup; M5a).
//!
//! Faithful behavioral port of C# `RootAllomorphTrie` (`RootAllomorphTrie.cs`) and
//! `Morpher.SearchRootAllomorphs` (`Morpher.cs:343-347`) + the per-stratum trie construction
//! (`Morpher.cs:35-48`). Each stratum indexes all of its root allomorphs' segment shapes into a
//! trie; `RootAllomorphTrie::search` walks an input shape's segment nodes through the trie by
//! **feature unification** (not string identity) and yields every matching root allomorph.
//!
//! ## Why a direct trie and not `pg-fst`
//! Two independent facts steer the design onto a hand-built trie rather than the frozen `pg-fst`
//! engine:
//!
//! 1. **Multi-accept-id.** The C# trie is one FSA with *many* accepting states, each carrying its
//!    own allomorph id (`RootAllomorphTrie.cs:31,50-52,59`). `pg_fst::CompileInput` compiles one
//!    pattern to one FSA with a *single* `accept_id` (`compile.rs:58`); it cannot express a
//!    1371-path trie whose every leaf carries a distinct root id, and `pg-fst` is a frozen contract
//!    (no edits).
//! 2. **Segment discrimination without phonological features.** In C# the trie arc condition is a
//!    shape node's *full* `FeatureStruct`. `CharacterDefinitionTable.Add` (`CharacterDefinitionTable
//!    .cs:68-81`) attaches `StrRep` **only on the `fs == null` branch** — i.e. only when the segment
//!    authors zero phonological `<FeatureValue>`s (Sena has no `<PhonologicalFeatureSystem>` at all;
//!    `XmlLanguageLoader.cs:670-673` passes a non-null fs whenever the feature system is non-empty).
//!    Sena's every segment lands in that branch, so its phonological lanes are empty and
//!    `pg_featstruct::flat_unifiable` on two empty rows is trivially `true`. A lane-only trie would
//!    therefore merge *all* Sena roots onto one path and return every equal-length root. The Rust
//!    engine does not model `StrRep`; its faithful analog for a zero-feature grammar is the node's
//!    `char_def` (a `pg_grammar_model::chardef::CharDefId`, whose representations are unique per table).
//!    For a feature-bearing grammar (Indonesian, Amharic, the C# test fixtures) C# attaches **no**
//!    `StrRep` at all, so two distinct char-defs whose feature structs unify legitimately cross-match
//!    lexical lookup in C#. `edge_matches`'s build-time
//!    `pg_grammar_model::chardef::CharDefTable::unifiable_cds` closure (Design A) is the equality-miss
//!    fallback that restores this: a bitset probe, consulted only when `char_def` equality itself
//!    misses, and entirely absent (`None`) for a zero-feature table so Sena/en/sp pay nothing and
//!    keep the pre-P5 identity-only behavior bit-for-bit.
//!
//! So the match predicate is the exact port of C#'s full-`FeatureStruct` unification for concrete
//! segments: **`char_def` equality, OR closure membership when the table has one (the `StrRep`
//! analog), AND `pg_featstruct::flat_unifiable` on the phonological lanes.** For a zero-phon-feature
//! grammar (Sena) this reduces to char-def identity (no closure exists); for a phon-feature grammar
//! (Indonesian, Amharic) identity is still the fast path but a closure-eligible cross-table/cross-
//! char-def pair is no longer rejected outright. The trie is keyed on `char_def`, mirroring C#'s
//! `ValueEquals` arc-grouping over the full FS (`RootAllomorphTrie.cs:39-40`).
//!
//! ## Filter
//! Build and search both range over **`Segment` nodes only** (skip boundaries and anchors),
//! matching the C# filter `ann.Type() == HCFeatureSystem.Segment` (`Morpher.cs:40`).
//!
//! ## M5b invariants introduced by the `char_def` key (C#'s `StrRep` did not have these)
//! `char_def` ids are **per-table** (`pg_grammar_model::chardef::CharDefId` is a dense per-table
//! identity), whereas C#'s `StrRep` is a table-independent string. Two consequences the pipeline
//! must uphold:
//! - **Same-table segmentation.** `RootAllomorphTrie::search` requires the input shape to be
//!   segmented against the *same stratum's character-definition table* the trie was built from.
//!   (For Sena and Indonesian all strata share `table1`, so this holds trivially; a
//!   multi-table grammar must route each shape to its stratum's trie.)
//! - **Stale `char_def` after feature-change.** `pg_shape::ShapeBuilder::modify` deliberately leaves
//!   a node's `char_def` as the *as-segmented* identity even when a phonological rule mutated its
//!   lanes. The as-segmented `char_def` is the correct `StrRep` analog for lexical lookup (lookup
//!   happens on the unapplied stem whose segments retain their surface char-defs); this is called
//!   out so M5b does not mistake it for a bug.
//!
//! ## Capability gap flagged (do not hack)
//! `pg-fst` arcs match purely on lane unifiability with no `StrRep`/char-def dimension
//! (`fst.rs` `MatchInput::matches`). It cannot express the root trie's matching for a
//! zero-phon-feature grammar. This is recorded here as the reason the trie is built directly rather
//! than on the frozen FSA engine; `pg-fst` itself is left untouched.

use pg_featstruct::flat_unifiable;
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::model::{AllomorphId, Grammar, LexEntryId, StratumId, TableId};
use pg_shape::{CdBits, CdSet, EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};
use std::borrow::Cow;
use std::rc::Rc;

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

/// A trie edge: the segment's `char_def` plus lanes and the target node. A pattern-derived edge (wave-4)
/// stores a class member set instead -- see docs/research/pg-parse-root-trie-design-notes.md.
#[derive(Debug)]
struct TrieEdge {
    char_def: u32,
    lanes: Vec<u64>,
    /// The stored node's char-def-set, consulted only when `char_def == NO_CHAR_DEF`; a concrete edge is an implicit singleton.
    cd_set: CdSet,
    target: usize,
}

/// One stratum's root-allomorph trie (C# `RootAllomorphTrie`). Built once (mirroring C# `Morpher`'s
/// `_allomorphTries` dictionary, `Morpher.cs:35-48`) and searched many times.
#[derive(Debug)]
pub struct RootAllomorphTrie {
    nodes: Vec<TrieNode>,
    /// The stratum's character-definition table (used to resolve input `char_def`s to lanes).
    table: TableId,
    /// Phonological feature width (`grammar.phon_features.len()`).
    feat_width: usize,
    /// No authored phonological features, so a node's char-def set is its whole identity.
    featureless: bool,
    /// Number of root allomorphs indexed (C# `_shapeCount`).
    allomorph_count: usize,
}

/// Sentinel `edge_cd` on [`TrieEdit`] when a fuzzy trie edge carries no concrete char-def.
pub const NO_EDGE_CHAR_DEF: u32 = NO_CHAR_DEF;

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

/// The single edit that aligned a fuzzy prefix query segment with a trie edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrieEdit {
    /// Exact match (`edits == 0`).
    None,
    /// Query segment `query_idx` was replaced by trie edge `edge_cd`.
    Substitute { query_idx: usize, edge_cd: u32 },
    /// Query segment `query_idx` was extra (skipped in the trie).
    Delete { query_idx: usize },
    /// Trie edge `edge_cd` was missing before query segment `query_idx`.
    Insert { query_idx: usize, edge_cd: u32 },
    /// Query segments `query_idx` and `query_idx + 1` were transposed.
    Transpose { query_idx: usize },
}

/// One root match returned by a fuzzy prefix trie walk.
pub type FuzzyTrieMatch = (AllomorphId, LexEntryId, u8, TrieEdit);

impl RootAllomorphTrie {
    /// Build the trie for one stratum: index every **non-pattern** root allomorph of every
    /// lexical entry the stratum owns (`Morpher.cs:39-47`). P11 chunk 2: `IsPattern` allomorphs
    /// (`Morpher.cs:43-44`) are diverted into `Morpher.lexical_patterns`
    /// (`collect_lexical_patterns`) instead — mirroring C#'s partition exactly, rather than the
    /// prior (wrong) "index everything" placeholder this module's doc used to carry. Before this
    /// fix, a lexical-pattern entry (e.g. a bare `[Any]*` root) fell through to a single
    /// mandatory unrestricted trie edge and could match any one-segment word in ordinary
    /// (guess-off) lexical lookup — a real divergence from C#, which never trie-indexes a pattern
    /// allomorph at all.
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

        let mut trie = RootAllomorphTrie {
            nodes: vec![TrieNode::default()], // root = index 0
            table,
            feat_width,
            featureless: grammar.phon_features.is_empty(),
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

    /// Walks `prefix` forward from the trie root (exact segment match, honoring phonological
    /// closure and `flat_unifiable`) and collects up to `limit` distinct `(allomorph, entry)` pairs
    /// from the reached subtrees for which `accept` returns `true`.
    /// Returns `(matches, complete)` where `complete` is `false` when `limit` or work budget stopped collection.
    pub fn subtree_at_prefix(
        &self,
        grammar: &Grammar,
        prefix: &Shape,
        mut accept: impl FnMut(AllomorphId, LexEntryId) -> bool,
        limit: usize,
    ) -> (Vec<(AllomorphId, LexEntryId)>, bool) {
        if limit == 0 {
            return (Vec::new(), true);
        }
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(prefix, table_ref, self.feat_width);
        let closure = table_ref.unif_closure_rows();
        let mut active: Vec<usize> = vec![0];
        let mut out: Vec<(AllomorphId, LexEntryId)> = Vec::new();
        let mut push_accepts = |node: usize, out: &mut Vec<(AllomorphId, LexEntryId)>| -> bool {
            for &(allo, entry) in &self.nodes[node].accepts {
                if !pg_fst::work::consume() {
                    return false;
                }
                if !accept(allo, entry) || out.contains(&(allo, entry)) {
                    continue;
                }
                if out.len() >= limit {
                    return false;
                }
                out.push((allo, entry));
            }
            true
        };
        let mut dead_branch = false;
        for (cd, lanes, _) in &segs {
            if !pg_fst::work::consume() {
                return (out, false);
            }
            // Collect roots shorter than the full prefix so suffixed forms (e.g. `kolam` -> `kola`+`ma`) still match.
            for &node in &active {
                if !push_accepts(node, &mut out) {
                    return (out, false);
                }
            }
            let mut next = Vec::new();
            for &node in &active {
                for edge in &self.nodes[node].edges {
                    if !pg_fst::work::consume() {
                        return (out, false);
                    }
                    if Self::edge_matches(edge, *cd, lanes, closure) && !next.contains(&edge.target)
                    {
                        next.push(edge.target);
                    }
                }
            }
            if next.is_empty() {
                dead_branch = true;
                break;
            }
            active = next;
        }
        if dead_branch {
            return (out, true);
        }
        let mut stack: Vec<usize> = active.into_iter().rev().collect();
        let mut visited = vec![false; self.nodes.len()];
        while let Some(node) = stack.pop() {
            if visited[node] {
                continue;
            }
            visited[node] = true;
            if !pg_fst::work::consume() {
                return (out, false);
            }
            if !push_accepts(node, &mut out) {
                return (out, false);
            }
            for edge in self.nodes[node].edges.iter().rev() {
                if !visited[edge.target] {
                    stack.push(edge.target);
                }
            }
        }
        (out, true)
    }

    /// Walks `prefix` forward allowing up to 1 Damerau-Levenshtein edit (substitution, insertion,
    /// deletion, adjacent transposition). Exact (`edits == 0`) matches are always emitted ahead of
    /// `edits == 1` matches, and full-prefix subtrees ahead of shorter intermediate accepts.
    pub fn subtree_at_prefix_fuzzy(
        &self,
        grammar: &Grammar,
        prefix: &Shape,
        mut accept: impl FnMut(AllomorphId, LexEntryId) -> bool,
        limit: usize,
    ) -> (Vec<FuzzyTrieMatch>, bool) {
        if limit == 0 {
            return (Vec::new(), true);
        }
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(prefix, table_ref, self.feat_width);
        if segs.is_empty() {
            let (exact, ok) = self.subtree_at_prefix(grammar, prefix, accept, limit);
            return (
                exact
                    .into_iter()
                    .map(|(a, e)| (a, e, 0, TrieEdit::None))
                    .collect(),
                ok,
            );
        }

        let closure = table_ref.unif_closure_rows();
        let mut out: Vec<FuzzyTrieMatch> = Vec::new();
        let mut seen: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
        let mut push_match =
            |node: usize, edits: u8, edit: TrieEdit, out: &mut Vec<FuzzyTrieMatch>| -> bool {
                for &(allo, entry) in &self.nodes[node].accepts {
                    if !pg_fst::work::consume() {
                        return false;
                    }
                    if seen.contains(&(allo.0, entry.0)) || !accept(allo, entry) {
                        continue;
                    }
                    if out.len() >= limit {
                        return false;
                    }
                    seen.insert((allo.0, entry.0));
                    out.push((allo, entry, edits, edit));
                }
                true
            };

        let m = segs.len();
        let mut e0_visited: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        e0_visited.insert((0, 0));
        let mut e1_queue: std::collections::VecDeque<(usize, usize, TrieEdit)> =
            std::collections::VecDeque::new();
        let mut e1_visited: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();

        // Phase 1: exact walk (`edits == 0`), recording every reachable edit-1 frontier step.
        let mut active_e0: Vec<usize> = vec![0];
        let mut e0_dead = false;
        for (qi, (cd, lanes, _)) in segs.iter().enumerate() {
            if !pg_fst::work::consume() {
                return (out, false);
            }
            for &node in &active_e0 {
                if !push_match(node, 0, TrieEdit::None, &mut out) {
                    return (out, false);
                }
            }
            let mut next_e0 = Vec::new();
            for &node in &active_e0 {
                // Delete query segment qi (extra char typed).
                if e1_visited.insert((node, qi + 1)) {
                    e1_queue.push_back((node, qi + 1, TrieEdit::Delete { query_idx: qi }));
                }
                for edge in &self.nodes[node].edges {
                    if !pg_fst::work::consume() {
                        return (out, false);
                    }
                    if Self::edge_matches(edge, *cd, lanes, closure) {
                        if e0_visited.insert((edge.target, qi + 1)) {
                            next_e0.push(edge.target);
                        }
                    } else if e1_visited.insert((edge.target, qi + 1)) {
                        e1_queue.push_back((
                            edge.target,
                            qi + 1,
                            TrieEdit::Substitute {
                                query_idx: qi,
                                edge_cd: edge.char_def,
                            },
                        ));
                    }
                    // Insert trie edge before qi (missing char typed).
                    if e1_visited.insert((edge.target, qi)) {
                        e1_queue.push_back((
                            edge.target,
                            qi,
                            TrieEdit::Insert {
                                query_idx: qi,
                                edge_cd: edge.char_def,
                            },
                        ));
                    }
                    // Transpose adjacent query segments qi and qi + 1.
                    if qi + 1 < m {
                        let (cd1, lanes1, _) = &segs[qi + 1];
                        if (*cd != *cd1 || lanes != lanes1)
                            && Self::edge_matches(edge, *cd1, lanes1, closure)
                        {
                            for e2 in &self.nodes[edge.target].edges {
                                if !pg_fst::work::consume() {
                                    return (out, false);
                                }
                                if Self::edge_matches(e2, *cd, lanes, closure)
                                    && e1_visited.insert((e2.target, qi + 2))
                                {
                                    e1_queue.push_back((
                                        e2.target,
                                        qi + 2,
                                        TrieEdit::Transpose { query_idx: qi },
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            if next_e0.is_empty() {
                e0_dead = true;
                break;
            }
            active_e0 = next_e0;
        }
        if !e0_dead {
            let mut stack: Vec<usize> = active_e0.into_iter().rev().collect();
            let mut visited = vec![false; self.nodes.len()];
            while let Some(node) = stack.pop() {
                if visited[node] {
                    continue;
                }
                visited[node] = true;
                if !pg_fst::work::consume() {
                    return (out, false);
                }
                if !push_match(node, 0, TrieEdit::None, &mut out) {
                    return (out, false);
                }
                for edge in self.nodes[node].edges.iter().rev() {
                    if !visited[edge.target] {
                        stack.push(edge.target);
                    }
                }
            }
        }

        // Phase 2: expand edit-1 states strictly matching remaining query segments.
        let mut full_e1: Vec<(usize, TrieEdit)> = Vec::new();
        let mut short_e1: Vec<(usize, usize, TrieEdit)> = Vec::new();
        while let Some((node, qi, edit)) = e1_queue.pop_front() {
            if !pg_fst::work::consume() {
                return (out, false);
            }
            if e0_visited.contains(&(node, qi)) {
                continue;
            }
            if qi == m {
                full_e1.push((node, edit));
                continue;
            }
            if qi > 0 && !self.nodes[node].accepts.is_empty() {
                short_e1.push((qi, node, edit));
            }
            let (cd, lanes, _) = &segs[qi];
            for edge in &self.nodes[node].edges {
                if !pg_fst::work::consume() {
                    return (out, false);
                }
                if Self::edge_matches(edge, *cd, lanes, closure)
                    && !e0_visited.contains(&(edge.target, qi + 1))
                    && e1_visited.insert((edge.target, qi + 1))
                {
                    e1_queue.push_back((edge.target, qi + 1, edit));
                }
            }
        }

        // Collect full-prefix edit-1 subtrees first, then shorter intermediate accepts longest-first.
        let mut visited_sub = vec![false; self.nodes.len()];
        for (start_node, edit) in full_e1 {
            let mut stack = vec![start_node];
            while let Some(node) = stack.pop() {
                if visited_sub[node] {
                    continue;
                }
                visited_sub[node] = true;
                if !pg_fst::work::consume() {
                    return (out, false);
                }
                if !push_match(node, 1, edit, &mut out) {
                    return (out, false);
                }
                for edge in self.nodes[node].edges.iter().rev() {
                    if !visited_sub[edge.target] {
                        stack.push(edge.target);
                    }
                }
            }
        }
        short_e1.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        for (_, node, edit) in short_e1 {
            if !push_match(node, 1, edit, &mut out) {
                return (out, false);
            }
        }
        (out, true)
    }

    /// Adds one root allomorph path, grouping edges by `char_def` so shared prefixes share a path; a pattern-derived edge also requires matching `cd_set`/lanes to reuse an edge.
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

    /// Search an input shape for matching root allomorphs (C# `RootAllomorphTrie.Search` +
    /// `Morpher.SearchRootAllomorphs`, anchored to start *and* end so the whole segment sequence is
    /// consumed — `Transduce(.., startAnchor: true, endAnchor: true, ..)`, `RootAllomorphTrie.cs:74`).
    /// Returns the distinct `(allomorph, owning entry)` pairs (C# `.Distinct()`, `Morpher.cs:346`).
    pub fn search(&self, grammar: &Grammar, shape: &Shape) -> Vec<(AllomorphId, LexEntryId)> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        // Only a featureless segment has a StrRep in C# (`CharacterDefinitionTable.cs`), so only there does a node's char-def set constrain unification; a pinned deletion copy (ours, not C#'s) is limited to its pin on a featured grammar too.
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        self.search_segs_ident(
            &segs,
            table_ref.unif_closure_rows(),
            idents.as_deref(),
            Some(&iterative),
        )
    }

    /// The spellings each query node is limited to: every char-def-less node on a featureless grammar, only a pinned deletion copy on a featured one. `None`: no node is limited.
    fn query_identities(&self, shape: &Shape) -> Option<Vec<Option<CdBits>>> {
        if self.featureless {
            Some(shape_query_identities(shape))
        } else {
            shape_pinned_identities(shape)
        }
    }

    /// Test-only entry point: all segments mandatory, delegates to `Self::search_segs_opt` with `closure = None`.
    #[cfg(test)]
    fn search_segs(&self, segs: &[(u32, Vec<u64>)]) -> Vec<(AllomorphId, LexEntryId)> {
        let with_opt: Vec<(u32, Vec<u64>, bool)> =
            segs.iter().map(|(cd, l)| (*cd, l.clone(), false)).collect();
        self.search_segs_opt(&with_opt, None)
    }

    /// Same as `Self::search_segs`, but threading an explicit closure to exercise the equality-miss fallback without a real `CharDefTable`.
    #[cfg(test)]
    fn search_segs_with_closure(
        &self,
        segs: &[(u32, Vec<u64>)],
        closure: Option<&[CdBits]>,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        let with_opt: Vec<(u32, Vec<u64>, bool)> =
            segs.iter().map(|(cd, l)| (*cd, l.clone(), false)).collect();
        self.search_segs_opt(&with_opt, closure)
    }

    /// Whether concrete edge `e` lies outside the spellings a pinned deletion copy is limited to, on a featured grammar. A pattern edge (a natural class, `NO_CHAR_DEF`) is never refused: it can unify with the copy by features although no table spelling lies in both its class and the pin. Such an edge is skipped before it is charged or matched: the copy could not take it, and a featureless grammar keeps C#'s order of checks.
    fn pin_refuses(
        &self,
        e: &TrieEdge,
        ident: Option<&CdBits>,
        closure: Option<&[CdBits]>,
    ) -> bool {
        !self.featureless
            && e.char_def != NO_CHAR_DEF
            && ident.is_some_and(|q| !Self::edge_in_identity(e, q, closure))
    }

    /// Does this edge accept a query segment `(cd, lanes)`? Concrete edges match by `char_def` equality or build-time closure
    /// membership; pattern edges by `CdSet` membership. See docs/research/pg-parse-root-trie-design-notes.md for the `NO_CHAR_DEF` case.
    fn edge_matches(e: &TrieEdge, cd: u32, lanes: &[u64], closure: Option<&[CdBits]>) -> bool {
        let cd_ok = cd == NO_CHAR_DEF
            || e.char_def == cd
            || (e.char_def != NO_CHAR_DEF
                && closure.is_some_and(|c| c[e.char_def as usize].contains(cd)))
            || (e.char_def == NO_CHAR_DEF
                && match &e.cd_set {
                    CdSet::Unrestricted => true,
                    CdSet::Members(b) => b.contains(cd),
                });
        cd_ok && flat_unifiable(lanes, &e.lanes)
    }

    /// Can a query node limited to the char-defs `q` take edge `e`? C# unifies the node's StrRep set with the edge's.
    fn edge_in_identity(e: &TrieEdge, q: &CdBits, closure: Option<&[CdBits]>) -> bool {
        if e.char_def != NO_CHAR_DEF {
            return q.contains(e.char_def)
                || closure.is_some_and(|c| c[e.char_def as usize].intersect(q).count() > 0);
        }
        match &e.cd_set {
            CdSet::Unrestricted => true,
            CdSet::Members(b) => b.intersect(q).count() > 0,
        }
    }

    /// Follows every edge that matches an input segment (preserving C#'s nondeterministic traversal) and skips optional segments.
    /// See docs/research/pg-parse-root-trie-design-notes.md for why a `NO_CHAR_DEF` query is a wildcard and optional segments skippable.
    #[cfg(test)]
    fn search_segs_opt(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        self.search_segs_ident(segs, closure, None, None)
    }

    /// `search_segs_opt` with, per query segment, an optional char-def set that a `NO_CHAR_DEF` query node is limited to.
    fn search_segs_ident(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        let mut active: Vec<usize> = vec![0];
        for (qi, (cd, lanes, optional)) in segs.iter().enumerate() {
            let ident = idents.and_then(|ids| ids[qi].as_ref());
            if !pg_fst::work::consume() {
                return Vec::new();
            }
            let mut next: Vec<usize> = Vec::new();
            // Consume branch: follow every matching edge (see `Self::edge_matches`); an iterative node is consumed again from each node it reached (C# `Advance` keeps the annotation after an arc to another state).
            let mut frontier: Vec<usize> = active.clone();
            // A trailing star repeats too; C# `Advance` re-adds the annotation only when another annotation follows it, so a word-final restored deletion would get one copy.
            let repeat = *optional && iterative.is_some_and(|it| it[qi]);
            while !frontier.is_empty() {
                let mut reached: Vec<usize> = Vec::new();
                for &node in &frontier {
                    for e in &self.nodes[node].edges {
                        if self.pin_refuses(e, ident, closure) {
                            IDENTITY_REFUSALS.with(|c| c.set(c.get() + 1));
                            continue;
                        }
                        if !pg_fst::work::consume() {
                            return Vec::new();
                        }
                        if !Self::edge_matches(e, *cd, lanes, closure) {
                            continue;
                        }
                        if self.featureless
                            && ident.is_some_and(|q| !Self::edge_in_identity(e, q, closure))
                        {
                            IDENTITY_REFUSALS.with(|c| c.set(c.get() + 1));
                            continue;
                        }
                        if !next.contains(&e.target) {
                            next.push(e.target);
                            reached.push(e.target);
                        }
                    }
                }
                frontier = if repeat { reached } else { Vec::new() };
            }
            // Skip branch (optional only): the trie position carries forward unchanged.
            if *optional {
                for &node in &active {
                    if !pg_fst::work::consume() {
                        return Vec::new();
                    }
                    if !next.contains(&node) {
                        next.push(node);
                    }
                }
            }
            if next.is_empty() {
                return Vec::new(); // no continuation consumes this segment ⇒ end-anchored fail
            }
            active = next;
        }
        // Whole input consumed; collect accepts at the reached nodes (end anchor).
        let mut out: Vec<(AllomorphId, LexEntryId)> = Vec::new();
        for &node in &active {
            for &pair in &self.nodes[node].accepts {
                if !pg_fst::work::consume() {
                    return Vec::new();
                }
                if !out.contains(&pair) {
                    out.push(pair);
                }
            }
        }
        out
    }
}

/// Per trie node of one stratum, for one compounding rule's non-head requirement: whether an eligible allomorph accepts there, and whether one accepts there or anywhere below.
/// An allomorph is eligible when its entry's syntactic feature structure unifies with the requirement, the same test `resolve_non_head_roots` applies to every root the search returns, before the productivity-restriction gate (which is left out, so a superset).
#[derive(Debug)]
pub struct EligibleNodes {
    /// Bit 0: an eligible accept at this node. Bit 1: an eligible accept at this node or below.
    bits: Vec<u8>,
}

/// `RootAllomorphTrie::kind_nodes`'s answer; nodes share the few distinct ones.
#[derive(Debug)]
pub struct KindNodes {
    of_node: Vec<u32>,
    /// The kinds of root that accept at the node, and at it or below it.
    pool: Vec<(u64, u64)>,
}

const ELIGIBLE_HERE: u8 = 1;
const ELIGIBLE_BELOW: u8 = 2;

impl KindNodes {
    pub(crate) fn bytes(&self) -> usize {
        self.of_node.len() * std::mem::size_of::<u32>()
            + self.pool.len() * std::mem::size_of::<(u64, u64)>()
    }
}

impl EligibleNodes {
    /// Whether any root allomorph in the stratum is eligible at all.
    pub fn any(&self) -> bool {
        self.bits.first().is_some_and(|b| b & ELIGIBLE_BELOW != 0)
    }

    /// Heap bytes of the node bits.
    pub(crate) fn bytes(&self) -> usize {
        self.bits.len()
    }
}

impl RootAllomorphTrie {
    /// Marks every node with the eligibility bits for `eligible_entry` (one call per distinct lexical entry owning an allomorph).
    pub fn eligible_nodes(
        &self,
        eligible_entry: &mut dyn FnMut(LexEntryId) -> bool,
    ) -> EligibleNodes {
        let mut bits = vec![0u8; self.nodes.len()];
        // A child's index is always above its parent's (`add_path` appends), so one reverse pass sees every child first.
        for n in (0..self.nodes.len()).rev() {
            let node = &self.nodes[n];
            let mut b = 0u8;
            if node.accepts.iter().any(|&(_, le)| eligible_entry(le)) {
                b |= ELIGIBLE_HERE | ELIGIBLE_BELOW;
            }
            if b & ELIGIBLE_BELOW == 0
                && node
                    .edges
                    .iter()
                    .any(|e| bits[e.target] & ELIGIBLE_BELOW != 0)
            {
                b |= ELIGIBLE_BELOW;
            }
            bits[n] = b;
        }
        EligibleNodes { bits }
    }

    /// Walks `shape`'s segments left to right through the trie exactly as `search` does (same arc conditions, optional-segment skipping and char-def-set identities), without requiring the whole shape to be consumed.
    /// Returns, for each prefix length `k` (`k` segments consumed, `0..=segments`), whether an eligible allomorph accepts at some trie position reached after `k` segments.
    /// Any prefix `search` could be asked about is a prefix of `shape`, so a `false` at `k` means no root of the requirement can match a verbatim copy of the first `k` segments.
    /// `None` when the work budget ran out part-way: the caller must then not rely on the answer.
    pub fn eligible_prefix_ends(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        eligible: &EligibleNodes,
    ) -> Option<Vec<bool>> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        self.eligible_prefix_ends_segs(
            &segs,
            table_ref.unif_closure_rows(),
            idents.as_deref(),
            Some(&iterative),
            eligible,
        )
    }

    /// Marks every node with the kinds of root `kinds` gives the entries that accept there and below.
    pub fn kind_nodes(&self, kinds: &mut dyn FnMut(LexEntryId) -> u64) -> KindNodes {
        let mut pool: Vec<(u64, u64)> = Vec::new();
        let mut of_node = vec![0u32; self.nodes.len()];
        // As in `eligible_nodes`, one reverse pass sees every child first.
        for (n, node) in self.nodes.iter().enumerate().rev() {
            let here = node
                .accepts
                .iter()
                .fold(0, |mask, &(_, entry)| mask | kinds(entry));
            let below = node
                .edges
                .iter()
                .fold(here, |mask, e| mask | pool[of_node[e.target] as usize].1);
            let at = pool.iter().position(|pair| *pair == (here, below));
            of_node[n] = at.unwrap_or_else(|| {
                pool.push((here, below));
                pool.len() - 1
            }) as u32;
        }
        KindNodes { of_node, pool }
    }

    /// The `wanted` kinds of roots starting at any segment of `shape`, encoding it once in a single pass.
    pub fn kinds_present(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        kinds: &KindNodes,
        wanted: u64,
    ) -> Option<u64> {
        let kinds_at = |n: usize| kinds.pool[kinds.of_node[n] as usize];
        let (here0, below0) = kinds_at(0);
        let (mut found, mut need) = (here0 & wanted, wanted & !here0);
        if need == 0 || (below0 & need) == 0 {
            return Some(found);
        }
        let table = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table, self.feat_width);
        let (idents, iter) = (self.query_identities(shape), shape_iterative_flags(shape));
        let closure = table.unif_closure_rows();
        let mut active = Vec::new();
        for (qi, seg) in segs.iter().enumerate() {
            if !active.contains(&0) {
                active.push(0);
            }
            let ident = idents.as_deref().and_then(|ids| ids[qi].as_ref());
            active = self.step_kinds(&active, seg, closure, ident, iter[qi], false, &mut |n| {
                let (here, below) = kinds_at(n);
                found |= here & need;
                need = wanted & !found;
                below & need != 0
            })?;
            if need == 0 {
                return Some(found);
            }
        }
        Some(found)
    }

    /// The `wanted` kinds of the roots that start at segment `start` of `shape`, by where they end: the walk of `eligible_prefix_ends` from there, for many requirements at once. Elements count from the shape's first segment and are 0 before `start`.
    pub fn root_ends(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        start: usize,
        kinds: &KindNodes,
        wanted: u64,
    ) -> Option<Vec<u64>> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        let ends = self.prefix_ends_segs(
            segs.get(start..)?,
            table_ref.unif_closure_rows(),
            idents.as_deref().map(|ids| &ids[start..]),
            Some(&iterative[start..]),
            &|node| {
                let (here, below) = kinds.pool[kinds.of_node[node] as usize];
                (here & wanted, below & wanted)
            },
        )?;
        let mut out = vec![0; start];
        out.extend(ends);
        Some(out)
    }

    /// `eligible_prefix_ends` over already-encoded query segments, as `search_segs_ident` takes them.
    fn eligible_prefix_ends_segs(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
        eligible: &EligibleNodes,
    ) -> Option<Vec<bool>> {
        let ends = self.prefix_ends_segs(segs, closure, idents, iterative, &|node| {
            let bits = eligible.bits[node];
            (
                u64::from(bits & ELIGIBLE_HERE != 0),
                u64::from(bits & ELIGIBLE_BELOW != 0),
            )
        })?;
        Some(ends.into_iter().map(|mask| mask != 0).collect())
    }

    /// Steps `active` across one query segment, keeping every reached node `keep` selects; returns `None` if the work budget runs out.
    #[allow(clippy::too_many_arguments)]
    fn step_kinds(
        &self,
        active: &[usize],
        seg: &(u32, Vec<u64>, bool),
        closure: Option<&[CdBits]>,
        ident: Option<&CdBits>,
        iterative: bool,
        keep_root_on_opt: bool,
        keep: &mut dyn FnMut(usize) -> bool,
    ) -> Option<Vec<usize>> {
        let (cd, lanes, optional) = seg;
        if !pg_fst::work::consume() {
            return None;
        }
        let mut next: Vec<usize> = Vec::new();
        // A Kleene-star node is consumed again from each node it reached, as in `search_segs_ident`.
        let repeat = *optional && iterative;
        let mut frontier: Vec<usize> = active.to_vec();
        while !frontier.is_empty() {
            let mut reached: Vec<usize> = Vec::new();
            for &node in &frontier {
                for e in &self.nodes[node].edges {
                    if self.pin_refuses(e, ident, closure) {
                        continue;
                    }
                    if !pg_fst::work::consume() {
                        return None;
                    }
                    if !Self::edge_matches(e, *cd, lanes, closure) {
                        continue;
                    }
                    if self.featureless
                        && ident.is_some_and(|q| !Self::edge_in_identity(e, q, closure))
                    {
                        continue;
                    }
                    if keep(e.target) && !next.contains(&e.target) {
                        next.push(e.target);
                        reached.push(e.target);
                    }
                }
            }
            frontier = if repeat { reached } else { Vec::new() };
        }
        if *optional {
            for &node in active {
                if !pg_fst::work::consume() {
                    return None;
                }
                if (keep_root_on_opt || node != 0) && !next.contains(&node) {
                    next.push(node);
                }
            }
        }
        Some(next)
    }

    /// The walk behind both. `kinds` gives the kinds of root that accept at a node, and at it or below; a branch is left as soon as the second is empty.
    fn prefix_ends_segs(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
        kinds: &dyn Fn(usize) -> (u64, u64),
    ) -> Option<Vec<u64>> {
        let mut ends = vec![0u64; segs.len() + 1];
        let mut active: Vec<usize> = vec![0];
        let (here, below) = kinds(0);
        ends[0] = here;
        if below == 0 {
            return Some(ends);
        }
        for (qi, seg) in segs.iter().enumerate() {
            let ident = idents.and_then(|ids| ids[qi].as_ref());
            let iter = iterative.is_some_and(|it| it[qi]);
            let next = self.step_kinds(&active, seg, closure, ident, iter, true, &mut |n| {
                kinds(n).1 != 0
            })?;
            if next.is_empty() {
                return Some(ends);
            }
            ends[qi + 1] = next.iter().fold(0, |mask, &n| mask | kinds(n).0);
            active = next;
        }
        Some(ends)
    }
}

/// A lazy left-anchored walk of one shape from segment `start` through the trie, stepped only as far as a caller asks.
/// It is `search` itself, stepped once for every end: after segments `start..k` its active list, accepts and charged work are those of `search` on a verbatim copy of that slice.
/// So asking for the roots of several ends costs at most one search to the farthest of them plus the accepts read.
/// Unlike `search_segs_ident`, it does not bump `IDENTITY_REFUSALS`: that counter is a diagnostic and never affects results or charged work, so the walk (which only runs on cache misses, like the search) leaves it lower.
pub struct PrefixRootWalk<'t> {
    trie: &'t RootAllomorphTrie,
    closure: Option<&'t [CdBits]>,
    segs: QuerySegs,
    idents: Option<QueryIdents>,
    /// Per segment, whether it is a Kleene-star node.
    iterative: Rc<[bool]>,
    start: usize,
    /// Element `i`: the active nodes after segments `start..start + i`.
    actives: Vec<Vec<usize>>,
    /// Element `i`: the work charged to step from `start` to `actives[i]`.
    stepped: Vec<usize>,
    /// The work charged through the step that left no active node, after which no later end has a root.
    ended: Option<usize>,
    /// Element `i`: the accepts read at `actives[i]` and the work reading them charged, once asked for.
    roots: Vec<Option<(RootList, usize)>>,
}

/// A shape's encoded query segments, shared by every walk over it.
type QuerySegs = Rc<[(u32, Vec<u64>, bool)]>;

/// The per-segment identities of a featureless trie's query, shared like `QuerySegs`.
type QueryIdents = Rc<[Option<CdBits>]>;

/// Root allomorphs with their entries, in search order.
type RootList = Box<[(AllomorphId, LexEntryId)]>;

/// The walks of one shape, a lazy `PrefixRootWalk` per first-member start, made on first use and sharing the shape's one encoding.
pub struct PrefixRootWalks<'t> {
    trie: &'t RootAllomorphTrie,
    closure: Option<&'t [CdBits]>,
    segs: QuerySegs,
    idents: Option<QueryIdents>,
    iterative: Rc<[bool]>,
    walks: Vec<Option<PrefixRootWalk<'t>>>,
}

impl PrefixRootWalks<'_> {
    /// `PrefixRootWalk::roots_and_work_at` for the walk from `start`.
    pub fn roots_and_work_at(
        &mut self,
        start: usize,
        end: usize,
    ) -> Option<(&[(AllomorphId, LexEntryId)], usize)> {
        if self.walks.len() <= start {
            self.walks.resize_with(start + 1, || None);
        }
        let walk = self.walks[start].get_or_insert_with(|| {
            self.trie.prefix_root_walk_segs(
                Rc::clone(&self.segs),
                self.closure,
                self.idents.clone(),
                Rc::clone(&self.iterative),
                start,
            )
        });
        walk.roots_and_work_at(end)
    }
}

impl PrefixRootWalk<'_> {
    /// The roots, without repeats and in `search` order, of the active nodes after segments `start..end`: exactly what `search` on that verbatim slice returns; empty before `start`, past the shape, or past where no node is active. With the work `search` charges, which is the work the root search cache weighs an entry by.
    pub fn roots_and_work_at(
        &mut self,
        end: usize,
    ) -> Option<(&[(AllomorphId, LexEntryId)], usize)> {
        if end < self.start || end > self.segs.len() {
            return Some((&[], 0));
        }
        let i = end - self.start;
        while self.actives.len() <= i && self.ended.is_none() {
            self.step()?;
        }
        if i >= self.actives.len() {
            return Some((&[], self.ended.unwrap_or(0)));
        }
        if self.roots.len() <= i {
            self.roots.resize(i + 1, None);
        }
        if self.roots[i].is_none() {
            self.roots[i] = Some(self.trie.active_accepts(&self.actives[i])?);
        }
        let (roots, read) = self.roots[i].as_ref().expect("read above");
        Some((roots, self.stepped[i] + read))
    }

    /// One more segment: `search`'s step; `None` when the work budget ran out.
    fn step(&mut self) -> Option<()> {
        let qi = self.start + self.actives.len() - 1;
        let (cd, lanes, optional) = &self.segs[qi];
        let ident = self.idents.as_ref().and_then(|ids| ids[qi].as_ref());
        let mut work = *self.stepped.last().expect("a walk starts with the root") + 1;
        if !pg_fst::work::consume() {
            return None;
        }
        let active = self.actives.last().expect("a walk starts with the root");
        let mut next: Vec<usize> = Vec::new();
        // A Kleene-star node is consumed again from each node it reached, as in `search_segs_ident`.
        let repeat = *optional && self.iterative[qi];
        let mut frontier: Vec<usize> = active.clone();
        while !frontier.is_empty() {
            let mut reached: Vec<usize> = Vec::new();
            for &node in &frontier {
                for e in &self.trie.nodes[node].edges {
                    if self.trie.pin_refuses(e, ident, self.closure) {
                        continue;
                    }
                    work += 1;
                    if !pg_fst::work::consume() {
                        return None;
                    }
                    if !RootAllomorphTrie::edge_matches(e, *cd, lanes, self.closure) {
                        continue;
                    }
                    if self.trie.featureless
                        && ident.is_some_and(|q| {
                            !RootAllomorphTrie::edge_in_identity(e, q, self.closure)
                        })
                    {
                        continue;
                    }
                    if !next.contains(&e.target) {
                        next.push(e.target);
                        reached.push(e.target);
                    }
                }
            }
            frontier = if repeat { reached } else { Vec::new() };
        }
        if *optional {
            for &node in active {
                work += 1;
                if !pg_fst::work::consume() {
                    return None;
                }
                if !next.contains(&node) {
                    next.push(node);
                }
            }
        }
        if next.is_empty() {
            self.ended = Some(work);
        } else {
            self.actives.push(next);
            self.stepped.push(work);
        }
        Some(())
    }
}

impl RootAllomorphTrie {
    /// The lazy walks of `shape`, one per start, over a single encoding of it; see `PrefixRootWalk`.
    pub fn prefix_root_walks<'t>(
        &'t self,
        grammar: &'t Grammar,
        shape: &Shape,
    ) -> PrefixRootWalks<'t> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        PrefixRootWalks {
            trie: self,
            closure: table_ref.unif_closure_rows(),
            segs: shape_search_segments(shape, table_ref, self.feat_width).into(),
            idents: self.query_identities(shape).map(Into::into),
            iterative: shape_iterative_flags(shape).into(),
            walks: Vec::new(),
        }
    }

    /// `prefix_root_walk` over already-encoded query segments, as `search_segs_ident` takes them.
    fn prefix_root_walk_segs<'t>(
        &'t self,
        segs: QuerySegs,
        closure: Option<&'t [CdBits]>,
        idents: Option<QueryIdents>,
        iterative: Rc<[bool]>,
        start: usize,
    ) -> PrefixRootWalk<'t> {
        let dead = start > segs.len();
        PrefixRootWalk {
            trie: self,
            closure,
            segs,
            idents,
            iterative,
            start,
            actives: if dead { Vec::new() } else { vec![vec![0]] },
            stepped: vec![0],
            ended: dead.then_some(0),
            roots: Vec::new(),
        }
    }

    /// The accepts, without repeats and in active order, of the active nodes, with the work reading them charged; `None` when the work budget ran out.
    fn active_accepts(&self, active: &[usize]) -> Option<(RootList, usize)> {
        let mut roots: Vec<(AllomorphId, LexEntryId)> = Vec::new();
        let mut work = 0;
        for &node in active {
            for &pair in &self.nodes[node].accepts {
                work += 1;
                if !pg_fst::work::consume() {
                    return None;
                }
                if !roots.contains(&pair) {
                    roots.push(pair);
                }
            }
        }
        Some((roots.into_boxed_slice(), work))
    }
}

/// The `(char_def, phon-lanes, cd_set)` sequence of a shape's `Segment` nodes (boundaries/anchors skipped); a pattern-derived node's `CdSet` is its class member set, a concrete node's is `Unrestricted`.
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

/// The `(char_def, phon-lanes)` sequence of an input shape's `Segment` nodes; prefers the shape's own lanes when width matches (post feature-change), else resolves from the char-def table.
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

thread_local! {
    static IDENTITY_REFUSALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Trie edges a query node's char-def set refused that its features alone would have taken (on a featured grammar: edges outside a pinned deletion copy's pin, counted when skipped), on this thread since the last call; resets the count.
/// Counts actual trie searches: cache hits do not traverse edges or increment this diagnostic.
pub fn take_identity_refusals() -> u64 {
    IDENTITY_REFUSALS.with(|c| c.replace(0))
}

/// Per `Segment` node of `shape`, whether it is a Kleene-star node, aligned with `shape_search_segments`.
fn shape_iterative_flags(shape: &Shape) -> Vec<bool> {
    (0..shape.len())
        .filter(|&i| shape.kind(i) == NodeKind::Segment)
        .map(|i| shape.flags(i).is_iterative())
        .collect()
}

/// On a featured grammar, per query segment, the spellings a restored deletion copy is pinned to (`NodeFlags::PINNED`: a segment that entered the stratum and was deleted there is one of them, and a root segment enters with its own spelling); `None` when no node is pinned. Aligned with `shape_search_segments`.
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
/// `RootAllomorphIndex::search` is the M5b pipeline entry — the Rust analog of
/// `Morpher.SearchRootAllomorphs(stratum, shape)` (`Morpher.cs:343-347`).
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

    /// The M5b entry: search `stratum`'s trie for root allomorphs matching `shape`
    /// (C# `Morpher.SearchRootAllomorphs`). Each returned `LexEntryId` feeds lexical lookup.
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

/// All lexical-pattern root allomorphs, flat across every stratum, in document order — the exact
/// counterpart of the exclusion `RootAllomorphTrie::build` now applies, mirroring C#'s single
/// `_lexicalPatterns` list built across all strata (`Morpher.cs:74-85`). Consumed by the guess
/// subsystem (P11 chunks 3-5, `Morpher.lexical_patterns`); inert until then.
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
