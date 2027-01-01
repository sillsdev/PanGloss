use crate::root_trie::{distinct_segments_match, SegmentKind, TrieEdit};
use pg_featstruct::{flat_unifiable, FeatureStruct};
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::model::{Grammar, MprSet, StratumId, TableId};
use pg_rules::morph::compound_head_gate::EdgeRoots;
use pg_rules::shape_feat::segment_with_features;
use pg_rules::word::{SuppliedAuthorityData, SuppliedRootData};
use pg_shape::{NodeKind, Shape, NO_CHAR_DEF};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum RootAuthority {
    Supplied,
    SuppliedOverride { official_entry_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuppliedRoot<Mpr = MprSet> {
    pub entry_id: String,
    pub realization_id: String,
    pub lexical_spelling: String,
    pub gloss: String,
    pub syn_fs: FeatureStruct,
    pub mpr: Mpr,
    pub stratum: StratumId,
    pub authority: RootAuthority,
}

#[derive(Clone, Debug, Default)]
struct OverlayNode {
    edges: Vec<OverlayEdge>,
    accepts: Vec<SuppliedRootData>,
}

#[derive(Clone, Debug)]
struct OverlayEdge {
    char_def: u32,
    lanes: Vec<u64>,
    target: usize,
}

#[derive(Clone, Debug)]
struct OverlayTrie {
    nodes: Vec<OverlayNode>,
    table: TableId,
    feat_width: usize,
}

/// Immutable supplied-root index, built independently of `pg-lexicon`.
#[derive(Clone, Debug)]
pub struct SuppliedRootOverlay {
    parent: Option<Arc<SuppliedRootOverlay>>,
    tries: Vec<OverlayTrie>,
    has_roots: Vec<bool>,
    /// Per stratum, every exception feature any of its supplied roots has.
    mprs: Vec<MprSet>,
    suppressed_official: BTreeSet<String>,
    segments: Option<pg_shape::CdBits>,
    wildcards: Wildcards,
}

/// Request-scoped class payloads that stand for "any stem" and are never looked up by spelling.
/// They are used only by the root guesser (`guess::WildcardGuess`), in the order given, and
/// only on a total miss of the normal parse.
#[derive(Clone, Debug, Default)]
pub(crate) struct Wildcards {
    pub(crate) roots: Vec<SuppliedRootData>,
    /// Most (analysis word, class) syntheses one parse tries; the rest are counted, not tried.
    pub(crate) max_synthesis: usize,
    /// The stems the caller can offer; a reading of any other stem never counts toward `settle`.
    pub(crate) stem_filter: Option<StemFilter>,
    /// Which stem texts that keep a segment an unapplied deletion rule may reinsert are worth trying; without it none is tried.
    pub(crate) hidden_stem: Option<StemFilter>,
}

/// Which wildcard stems the caller offers, as spelled in the reading's root.
#[derive(Clone)]
pub(crate) struct StemFilter(std::sync::Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl StemFilter {
    pub(crate) fn new(accepts: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self(std::sync::Arc::new(accepts))
    }

    pub(crate) fn offers(&self, stem: &str) -> bool {
        (self.0)(stem)
    }
}

impl std::fmt::Debug for StemFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StemFilter")
    }
}

impl SuppliedRootOverlay {
    pub fn empty(grammar: &Grammar) -> Self {
        Self {
            parent: None,
            tries: grammar
                .strata
                .iter()
                .map(|stratum| OverlayTrie {
                    nodes: vec![OverlayNode::default()],
                    table: stratum.table,
                    feat_width: grammar.phon_features.len(),
                })
                .collect(),
            has_roots: vec![false; grammar.strata.len()],
            mprs: vec![MprSet::EMPTY; grammar.strata.len()],
            suppressed_official: BTreeSet::new(),
            segments: Some(pg_shape::CdBits::empty()),
            wildcards: Wildcards::default(),
        }
    }

    /// The segments the supplied roots hold; `None` when one is not a plain segment or a wildcard stands for any stem.
    pub(crate) fn segments(&self) -> Option<pg_shape::CdBits> {
        if self.has_wildcards() {
            return None;
        }
        self.segments.clone()
    }

    /// Adds wildcard roots: each `roots` entry gives a class (syntactic features, MPRs, stratum, realization id) and its
    /// `lexical_spelling` is ignored. They never enter a trie, so a spelling search cannot find them.
    pub fn with_wildcards(
        mut self,
        grammar: &Grammar,
        roots: Vec<SuppliedRoot>,
        max_synthesis: usize,
    ) -> Result<Self, String> {
        for root in &roots {
            if grammar.strata.get(root.stratum.0 as usize).is_none() {
                return Err(format!("invalid wildcard root stratum {}", root.stratum.0));
            }
        }
        self.wildcards = Wildcards {
            roots: roots.iter().map(SuppliedRoot::to_data).collect(),
            max_synthesis,
            stem_filter: None,
            hidden_stem: None,
        };
        Ok(self)
    }

    /// Only a stem `offers` accepts counts toward the early stop (see `ParseRun::settle`), so the stop never rests on
    /// choices the caller then drops. Without it every stem counts.
    #[must_use]
    pub fn offering(mut self, offers: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        self.wildcards.stem_filter = Some(StemFilter::new(offers));
        self
    }

    /// Also tries, for an analysis word with segments an unapplied deletion rule may reinsert, the stems that keep some of them, when `plausible` accepts the stem's text.
    #[must_use]
    pub fn keeping_hidden_when(
        mut self,
        plausible: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.wildcards.hidden_stem = Some(StemFilter::new(plausible));
        self
    }

    /// Whether the overlay carries wildcard roots.
    pub fn has_wildcards(&self) -> bool {
        !self.wildcards.roots.is_empty() || self.parent.as_deref().is_some_and(Self::has_wildcards)
    }

    pub(crate) fn wildcards(&self) -> &Wildcards {
        &self.wildcards
    }

    fn record_shape_segments(&mut self, shape: &Shape) {
        if let Some(segments) = self.segments.as_mut() {
            for i in (0..shape.len()).filter(|&i| shape.kind(i) == NodeKind::Segment) {
                let cd = shape.char_def(i);
                if cd == NO_CHAR_DEF {
                    self.segments = None;
                    break;
                }
                segments.insert(cd);
            }
        }
    }

    fn insert_roots<S>(
        &mut self,
        grammar: &Grammar,
        roots: Vec<SuppliedRoot>,
        mut check_stop: impl FnMut(usize) -> Option<S>,
    ) -> Result<Result<(), S>, String> {
        for (index, root) in roots.into_iter().enumerate() {
            if let Some(stopped) = check_stop(index + 1) {
                return Ok(Err(stopped));
            }
            let stratum = root.stratum.0 as usize;
            let Some(sd) = grammar.strata.get(stratum) else {
                return Err(format!("invalid supplied root stratum {stratum}"));
            };
            let table = &grammar.char_tables[sd.table.0 as usize];
            let shape = segment_with_features(grammar, table, &root.lexical_spelling)
                .map_err(|e| e.to_string())?;
            self.record_shape_segments(&shape);
            if let RootAuthority::SuppliedOverride { official_entry_id } = &root.authority {
                self.suppressed_official.insert(official_entry_id.clone());
            }
            self.mprs[stratum] = self.mprs[stratum].union(&root.mpr);
            self.tries[stratum].insert(grammar, &shape, root.to_data());
            self.has_roots[stratum] = true;
        }
        Ok(Ok(()))
    }

    pub fn build(grammar: &Grammar, roots: Vec<SuppliedRoot>) -> Result<Self, String> {
        let mut overlay = Self::empty(grammar);
        overlay
            .insert_roots(grammar, roots, |_| None::<std::convert::Infallible>)?
            .expect("infallible stop callback never fires");
        Ok(overlay)
    }

    /// Builds an overlay containing `roots` layered over `base` without copying `base`'s tries.
    pub fn with_extra_roots_bounded<S>(
        base: Arc<Self>,
        grammar: &Grammar,
        roots: Vec<SuppliedRoot>,
        check_stop: impl FnMut(usize) -> Option<S>,
    ) -> Result<Result<Self, S>, String> {
        if base.has_wildcards() {
            return Err("cannot extend a wildcard supplied-root overlay".to_string());
        }
        let mut overlay = Self::empty(grammar);
        overlay.segments = base.segments();
        overlay.parent = Some(base);
        match overlay.insert_roots(grammar, roots, check_stop)? {
            Ok(()) => Ok(Ok(overlay)),
            Err(stopped) => Ok(Err(stopped)),
        }
    }

    /// Whether the overlay supplies no root, hides no official one and carries no wildcard.
    pub fn is_empty(&self) -> bool {
        self.suppressed_official.is_empty()
            && self.wildcards.roots.is_empty()
            && self.has_roots.iter().all(|&has| !has)
            && self.parent.as_deref().is_none_or(Self::is_empty)
    }

    pub fn suppresses(&self, authored_id: &str) -> bool {
        self.suppressed_official.contains(authored_id)
            || self
                .parent
                .as_deref()
                .is_some_and(|parent| parent.suppresses(authored_id))
    }

    pub fn has_roots_in(&self, stratum: StratumId) -> bool {
        self.has_roots
            .get(stratum.0 as usize)
            .copied()
            .unwrap_or(false)
            || self
                .parent
                .as_deref()
                .is_some_and(|parent| parent.has_roots_in(stratum))
    }

    /// Walks `prefix` forward from `stratum`'s supplied-root trie root and collects up to `limit`
    /// matching supplied roots in the reached subtrees.
    /// Returns `(matches, complete)` where `complete` is `false` when `limit` or work budget stopped collection.
    pub fn subtree_at_prefix(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        prefix: &Shape,
        mut accept: impl FnMut(&SuppliedRootData) -> bool,
        limit: usize,
    ) -> (Vec<SuppliedRootData>, bool) {
        self.subtree_at_prefix_dyn(grammar, stratum, prefix, &mut accept, limit)
    }

    fn subtree_at_prefix_dyn(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        prefix: &Shape,
        accept: &mut dyn FnMut(&SuppliedRootData) -> bool,
        limit: usize,
    ) -> (Vec<SuppliedRootData>, bool) {
        if limit == 0 {
            return (Vec::new(), true);
        }
        let (mut out, ok) = match &self.parent {
            Some(parent) => parent.subtree_at_prefix_dyn(grammar, stratum, prefix, accept, limit),
            None => (Vec::new(), true),
        };
        if !ok {
            return (out, false);
        }
        let at = stratum.0 as usize;
        if !self.has_roots.get(at).copied().unwrap_or(false) {
            return (out, true);
        }
        if out.len() < limit {
            let (extra, extra_ok) = self.tries[at].subtree_at_prefix(
                grammar,
                prefix,
                |root| accept(root),
                limit - out.len(),
            );
            out.extend(extra);
            return (out, extra_ok);
        }
        let (extra, probe_ok) =
            self.tries[at].subtree_at_prefix(grammar, prefix, |root| accept(root), 1);
        (out, probe_ok && extra.is_empty())
    }

    /// Walks `prefix` forward allowing up to 1 Damerau-Levenshtein edit; exact matches come first.
    pub fn subtree_at_prefix_fuzzy(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        prefix: &Shape,
        mut accept: impl FnMut(&SuppliedRootData) -> bool,
        limit: usize,
    ) -> (Vec<(SuppliedRootData, u8, TrieEdit)>, bool) {
        self.subtree_at_prefix_fuzzy_dyn(grammar, stratum, prefix, &mut accept, limit)
    }

    fn subtree_at_prefix_fuzzy_dyn(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        prefix: &Shape,
        accept: &mut dyn FnMut(&SuppliedRootData) -> bool,
        limit: usize,
    ) -> (Vec<(SuppliedRootData, u8, TrieEdit)>, bool) {
        if limit == 0 {
            return (Vec::new(), true);
        }
        let at = stratum.0 as usize;
        let Some(parent) = &self.parent else {
            if !self.has_roots.get(at).copied().unwrap_or(false) {
                return (Vec::new(), true);
            }
            return self.tries[at].subtree_at_prefix_fuzzy(
                grammar,
                prefix,
                |root| accept(root),
                limit,
            );
        };
        let (parent_hits, p_ok) =
            parent.subtree_at_prefix_fuzzy_dyn(grammar, stratum, prefix, accept, limit);
        if !self.has_roots.get(at).copied().unwrap_or(false) {
            return (parent_hits, p_ok);
        }
        let (self_hits, s_ok) =
            self.tries[at].subtree_at_prefix_fuzzy(grammar, prefix, |root| accept(root), limit);
        let mut merged: Vec<(SuppliedRootData, u8, TrieEdit)> = Vec::new();
        let mut positions: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
        for hit in parent_hits.into_iter().chain(self_hits) {
            match positions.get(&hit.0.entry_id).copied() {
                Some(pos) => {
                    if hit.1 < merged[pos].1 {
                        merged[pos] = hit;
                    }
                }
                None => {
                    positions.insert(hit.0.entry_id.clone(), merged.len());
                    merged.push(hit);
                }
            }
        }
        merged.sort_by_key(|hit| hit.1);
        let complete = p_ok && s_ok && merged.len() <= limit;
        merged.truncate(limit);
        (merged, complete)
    }

    pub(crate) fn search(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        query: &Shape,
    ) -> Vec<SuppliedRootData> {
        let mut out = match &self.parent {
            Some(parent) => parent.search(grammar, stratum, query),
            None => Vec::new(),
        };
        let at = stratum.0 as usize;
        if self.has_roots.get(at).copied().unwrap_or(false) {
            out.extend(self.tries[at].search(grammar, query));
        }
        out
    }

    /// Whether some supplied root of `stratum` has one of `features`.
    pub(crate) fn may_carry(&self, stratum: StratumId, features: &MprSet) -> bool {
        self.mprs
            .get(stratum.0 as usize)
            .is_some_and(|mpr| mpr.overlaps(features))
            || self
                .parent
                .as_deref()
                .is_some_and(|parent| parent.may_carry(stratum, features))
    }

    /// Whether a supplied root that `edge` admits is found by the lookup of some left edge of `query` in `stratum`, or `None`
    /// when the work budget ran out. The walk follows `query` down one trie, however many roots there are.
    pub(crate) fn has_root_at_edge(
        &self,
        grammar: &Grammar,
        stratum: StratumId,
        query: &Shape,
        edge: &EdgeRoots,
    ) -> Option<bool> {
        if let Some(parent) = &self.parent {
            if parent.has_root_at_edge(grammar, stratum, query, edge)? {
                return Some(true);
            }
        }
        let at = stratum.0 as usize;
        if !self.mprs.get(at).is_some_and(|mpr| edge.may_admit_of(mpr)) {
            return Some(false);
        }
        self.tries[at].has_root_at_edge(grammar, query, |root| {
            edge.admits(grammar, &root.syn_fs, &root.mpr)
        })
    }

    pub fn node_count(&self, stratum: StratumId) -> usize {
        self.tries[stratum.0 as usize].nodes.len()
            + self
                .parent
                .as_deref()
                .map_or(0, |parent| parent.node_count(stratum))
    }
}

impl OverlayTrie {
    fn insert(&mut self, grammar: &Grammar, shape: &Shape, root: SuppliedRootData) {
        let table = &grammar.char_tables[self.table.0 as usize];
        let mut current = 0;
        for i in (0..shape.len()).filter(|&i| shape.kind(i) == NodeKind::Segment) {
            let cd = shape.char_def(i);
            let segment_lanes = lanes(shape, i, table, self.feat_width);
            let edge = self.nodes[current]
                .edges
                .iter()
                .position(|edge| edge.char_def == cd && edge.lanes == segment_lanes);
            current = if let Some(edge) = edge {
                self.nodes[current].edges[edge].target
            } else {
                let target = self.nodes.len();
                self.nodes.push(OverlayNode::default());
                self.nodes[current].edges.push(OverlayEdge {
                    char_def: cd,
                    lanes: segment_lanes,
                    target,
                });
                target
            };
        }
        self.nodes[current].accepts.push(root);
    }

    fn search(&self, grammar: &Grammar, query: &Shape) -> Vec<SuppliedRootData> {
        let Some(active) = self.walk(grammar, query, |_| false) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for node in active {
            for root in &self.nodes[node].accepts {
                if !pg_fst::work::consume() {
                    return Vec::new();
                }
                out.push(root.clone());
            }
        }
        out
    }

    fn has_root_at_edge(
        &self,
        grammar: &Grammar,
        query: &Shape,
        mut fits: impl FnMut(&SuppliedRootData) -> bool,
    ) -> Option<bool> {
        let mut found = false;
        self.walk(grammar, query, |nodes| {
            // A budget that runs out here answers yes, which keeps the split.
            found = nodes.iter().any(|&node| {
                let mut roots = self.nodes[node].accepts.iter();
                roots.any(|root| !pg_fst::work::consume() || fits(root))
            });
            found
        })?;
        Some(found)
    }

    /// The nodes all of `query` reaches; `None` out of budget. `ends_at` sees each prefix's nodes and true stops there.
    fn walk(
        &self,
        grammar: &Grammar,
        query: &Shape,
        mut ends_at: impl FnMut(&[usize]) -> bool,
    ) -> Option<Vec<usize>> {
        let table = &grammar.char_tables[self.table.0 as usize];
        let closure = table.unif_closure_rows();
        let segments: Vec<_> = (0..query.len())
            .filter(|&i| query.kind(i) == NodeKind::Segment)
            .map(|i| {
                (
                    query.char_def(i),
                    lanes(query, i, table, self.feat_width),
                    query.flags(i).is_optional(),
                    query.flags(i).is_iterative(),
                )
            })
            .collect();
        let mut active = vec![0usize];
        if ends_at(&active) {
            return Some(active);
        }
        for (cd, query_lanes, optional, iterative) in segments {
            if !pg_fst::work::consume() {
                return None;
            }
            let mut next = Vec::new();
            // An iterative node is consumed again from each node it reached (C# `Advance`).
            let mut frontier = active.clone();
            while !frontier.is_empty() {
                let mut reached = Vec::new();
                for node in &frontier {
                    for edge in &self.nodes[*node].edges {
                        if !pg_fst::work::consume() {
                            return None;
                        }
                        let identity = cd == NO_CHAR_DEF
                            || edge.char_def == cd
                            || closure
                                .is_some_and(|rows| rows[edge.char_def as usize].contains(cd));
                        if identity
                            && edge_lanes_match(
                                table,
                                self.feat_width,
                                edge.char_def,
                                &edge.lanes,
                                cd,
                                &query_lanes,
                            )
                            && !next.contains(&edge.target)
                        {
                            next.push(edge.target);
                            reached.push(edge.target);
                        }
                    }
                }
                frontier = if optional && iterative {
                    reached
                } else {
                    Vec::new()
                };
            }
            if optional {
                for node in &active {
                    if !pg_fst::work::consume() {
                        return None;
                    }
                    if !next.contains(node) {
                        next.push(*node);
                    }
                }
            }
            active = next;
            if active.is_empty() || ends_at(&active) {
                break;
            }
        }
        Some(active)
    }

    fn subtree_at_prefix(
        &self,
        grammar: &Grammar,
        prefix: &Shape,
        mut accept: impl FnMut(&SuppliedRootData) -> bool,
        limit: usize,
    ) -> (Vec<SuppliedRootData>, bool) {
        let table = &grammar.char_tables[self.table.0 as usize];
        let closure = table.unif_closure_rows();
        let segments: Vec<_> = (0..prefix.len())
            .filter(|&i| prefix.kind(i) == NodeKind::Segment)
            .map(|i| (prefix.char_def(i), lanes(prefix, i, table, self.feat_width)))
            .collect();
        let mut active = vec![0usize];
        let mut out = Vec::new();
        let mut push_accepts = |node: usize, out: &mut Vec<SuppliedRootData>| -> bool {
            for root in &self.nodes[node].accepts {
                if !pg_fst::work::consume() {
                    return false;
                }
                if !accept(root) {
                    continue;
                }
                if out.len() >= limit {
                    return false;
                }
                out.push(root.clone());
            }
            true
        };
        let mut dead_branch = false;
        for (cd, query_lanes) in segments {
            if !pg_fst::work::consume() {
                return (out, false);
            }
            // Collect supplied roots shorter than `prefix` so suffixed forms still match.
            for &node in &active {
                if !push_accepts(node, &mut out) {
                    return (out, false);
                }
            }
            let mut next = Vec::new();
            for node in &active {
                for edge in &self.nodes[*node].edges {
                    if !pg_fst::work::consume() {
                        return (out, false);
                    }
                    let identity = cd == NO_CHAR_DEF
                        || edge.char_def == cd
                        || (edge.char_def != NO_CHAR_DEF
                            && closure
                                .is_some_and(|rows| rows[edge.char_def as usize].contains(cd)));
                    if identity
                        && edge_lanes_match(
                            table,
                            self.feat_width,
                            edge.char_def,
                            &edge.lanes,
                            cd,
                            &query_lanes,
                        )
                        && !next.contains(&edge.target)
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

    fn subtree_at_prefix_fuzzy(
        &self,
        grammar: &Grammar,
        prefix: &Shape,
        mut accept: impl FnMut(&SuppliedRootData) -> bool,
        limit: usize,
    ) -> (Vec<(SuppliedRootData, u8, TrieEdit)>, bool) {
        let table = &grammar.char_tables[self.table.0 as usize];
        let closure = table.unif_closure_rows();
        let segments: Vec<_> = (0..prefix.len())
            .filter(|&i| prefix.kind(i) == NodeKind::Segment)
            .map(|i| (prefix.char_def(i), lanes(prefix, i, table, self.feat_width)))
            .collect();
        if segments.is_empty() {
            let (exact, ok) = self.subtree_at_prefix(grammar, prefix, accept, limit);
            return (
                exact.into_iter().map(|r| (r, 0, TrieEdit::None)).collect(),
                ok,
            );
        }
        let mut out: Vec<(SuppliedRootData, u8, TrieEdit)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut push_accepts = |node: usize,
                                edits: u8,
                                edit: TrieEdit,
                                out: &mut Vec<(SuppliedRootData, u8, TrieEdit)>|
         -> bool {
            for root in &self.nodes[node].accepts {
                if !pg_fst::work::consume() {
                    return false;
                }
                if seen.contains(&root.entry_id) || !accept(root) {
                    continue;
                }
                if out.len() >= limit {
                    return false;
                }
                seen.insert(root.entry_id.clone());
                out.push((root.clone(), edits, edit));
            }
            true
        };
        let edge_ok = |edge: &OverlayEdge, cd: u32, query_lanes: &[u64]| -> bool {
            let identity = cd == NO_CHAR_DEF
                || edge.char_def == cd
                || (edge.char_def != NO_CHAR_DEF
                    && closure.is_some_and(|rows| rows[edge.char_def as usize].contains(cd)));
            identity
                && edge_lanes_match(
                    table,
                    self.feat_width,
                    edge.char_def,
                    &edge.lanes,
                    cd,
                    query_lanes,
                )
        };

        let m = segments.len();
        let mut e0_visited: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();
        e0_visited.insert((0, 0));
        let mut e1_queue: std::collections::VecDeque<(usize, usize, TrieEdit)> =
            std::collections::VecDeque::new();
        let mut e1_visited: std::collections::HashSet<(usize, usize)> =
            std::collections::HashSet::new();

        let mut active_e0 = vec![0usize];
        let mut e0_dead = false;
        for (qi, (cd, query_lanes)) in segments.iter().enumerate() {
            if !pg_fst::work::consume() {
                return (out, false);
            }
            for &node in &active_e0 {
                if !push_accepts(node, 0, TrieEdit::None, &mut out) {
                    return (out, false);
                }
            }
            let mut next_e0 = Vec::new();
            for &node in &active_e0 {
                if e1_visited.insert((node, qi + 1)) {
                    e1_queue.push_back((node, qi + 1, TrieEdit::Delete { query_idx: qi }));
                }
                for edge in &self.nodes[node].edges {
                    if !pg_fst::work::consume() {
                        return (out, false);
                    }
                    if edge_ok(edge, *cd, query_lanes) {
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
                    if qi + 1 < m {
                        let (cd1, lanes1) = &segments[qi + 1];
                        if (*cd != *cd1 || query_lanes != lanes1) && edge_ok(edge, *cd1, lanes1) {
                            for e2 in &self.nodes[edge.target].edges {
                                if !pg_fst::work::consume() {
                                    return (out, false);
                                }
                                if edge_ok(e2, *cd, query_lanes)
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
                if !push_accepts(node, 0, TrieEdit::None, &mut out) {
                    return (out, false);
                }
                for edge in self.nodes[node].edges.iter().rev() {
                    if !visited[edge.target] {
                        stack.push(edge.target);
                    }
                }
            }
        }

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
            let (cd, query_lanes) = &segments[qi];
            for edge in &self.nodes[node].edges {
                if !pg_fst::work::consume() {
                    return (out, false);
                }
                if edge_ok(edge, *cd, query_lanes)
                    && !e0_visited.contains(&(edge.target, qi + 1))
                    && e1_visited.insert((edge.target, qi + 1))
                {
                    e1_queue.push_back((edge.target, qi + 1, edit));
                }
            }
        }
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
                if !push_accepts(node, 1, edit, &mut out) {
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
            if !push_accepts(node, 1, edit, &mut out) {
                return (out, false);
            }
        }
        (out, true)
    }
}

impl<Mpr> SuppliedRoot<Mpr> {
    /// Converts the wire representation without duplicating the root payload's field schema.
    pub fn try_map_mpr<E>(
        self,
        map: impl FnOnce(Mpr) -> Result<MprSet, E>,
    ) -> Result<SuppliedRoot, E> {
        Ok(SuppliedRoot {
            entry_id: self.entry_id,
            realization_id: self.realization_id,
            lexical_spelling: self.lexical_spelling,
            gloss: self.gloss,
            syn_fs: self.syn_fs,
            mpr: map(self.mpr)?,
            stratum: self.stratum,
            authority: self.authority,
        })
    }
}

impl SuppliedRoot {
    /// Head-analysis provenance from this canonical root's published authority.
    pub fn provenance(&self) -> crate::AnalysisProvenance {
        match &self.authority {
            RootAuthority::Supplied => crate::AnalysisProvenance::Supplied {
                entry_id: self.entry_id.clone(),
            },
            RootAuthority::SuppliedOverride { official_entry_id } => {
                crate::AnalysisProvenance::SuppliedOverride {
                    entry_id: self.entry_id.clone(),
                    overridden_grammar_entry_id: official_entry_id.clone(),
                }
            }
        }
    }

    pub(crate) fn to_data(&self) -> SuppliedRootData {
        let authority = match &self.authority {
            RootAuthority::Supplied => SuppliedAuthorityData::Supplied,
            RootAuthority::SuppliedOverride { official_entry_id } => {
                SuppliedAuthorityData::Override {
                    official_entry_id: official_entry_id.clone(),
                }
            }
        };
        SuppliedRootData {
            entry_id: self.entry_id.clone(),
            realization_id: self.realization_id.clone(),
            authority,
            lexical_spelling: self.lexical_spelling.clone(),
            gloss: self.gloss.clone(),
            syn_fs: self.syn_fs.clone(),
            mpr: self.mpr.clone(),
            stratum: self.stratum,
        }
    }

    pub(crate) fn from_data(root: &SuppliedRootData) -> Self {
        let authority = match &root.authority {
            SuppliedAuthorityData::Supplied => RootAuthority::Supplied,
            SuppliedAuthorityData::Override { official_entry_id } => {
                RootAuthority::SuppliedOverride {
                    official_entry_id: official_entry_id.clone(),
                }
            }
        };
        Self {
            entry_id: root.entry_id.clone(),
            realization_id: root.realization_id.clone(),
            lexical_spelling: root.lexical_spelling.clone(),
            gloss: root.gloss.clone(),
            syn_fs: root.syn_fs.clone(),
            mpr: root.mpr.clone(),
            stratum: root.stratum,
            authority,
        }
    }
}

fn edge_lanes_match(
    table: &CharDefTable,
    feat_width: usize,
    edge_cd: u32,
    edge_lanes: &[u64],
    query_cd: u32,
    query_lanes: &[u64],
) -> bool {
    let known = |cd: u32| cd != NO_CHAR_DEF && (cd as usize) < table.len();
    if query_cd == edge_cd || !known(query_cd) || !known(edge_cd) {
        return flat_unifiable(query_lanes, edge_lanes);
    }
    let kind = |cd| {
        let def = table.get(CharDefId(cd));
        SegmentKind {
            featureless: def.is_featureless(),
            provisional: def.is_provisional(),
            defined: def.is_defined(),
        }
    };
    distinct_segments_match(
        (kind(query_cd), query_lanes),
        (kind(edge_cd), edge_lanes),
        feat_width,
    )
}

fn lanes(
    shape: &Shape,
    i: usize,
    table: &pg_grammar_model::chardef::CharDefTable,
    width: usize,
) -> Vec<u64> {
    if width > 0
        && (shape.feat_width() as usize == width || shape.feat_width() as usize == width + 1)
    {
        shape.node_lanes(i).to_vec()
    } else if shape.char_def(i) == NO_CHAR_DEF || width == 0 {
        Vec::new()
    } else {
        table.get(CharDefId(shape.char_def(i))).matching_lanes()
    }
}

#[cfg(test)]
mod fuzzy_tests {
    use super::*;

    #[test]
    fn overlay_fuzzy_prefix_walk_finds_edit1_and_puts_exact_first() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OverlayFuzzy</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cX"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name></Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let make = |id: &str, sp: &str| SuppliedRoot {
            entry_id: id.to_string(),
            realization_id: format!("{id}:r"),
            lexical_spelling: sp.to_string(),
            gloss: "g".to_string(),
            syn_fs: FeatureStruct::EMPTY,
            mpr: MprSet::EMPTY,
            stratum: StratumId(0),
            authority: RootAuthority::Supplied,
        };
        let overlay = SuppliedRootOverlay::build(
            &grammar,
            vec![make("pgl_exact", "kxla"), make("pgl_edit", "kola")],
        )
        .unwrap();
        let table = &grammar.char_tables[0];
        let shape = segment_with_features(&grammar, table, "kxla").unwrap();
        let (hits, ok) =
            overlay.subtree_at_prefix_fuzzy(&grammar, StratumId(0), &shape, |_| true, 8);
        assert!(ok);
        assert_eq!(hits[0].0.entry_id, "pgl_exact");
        assert_eq!(hits[0].1, 0);
        assert!(hits
            .iter()
            .any(|(r, e, _)| r.entry_id == "pgl_edit" && *e == 1));
    }
}

#[cfg(test)]
mod head_edge_tests {
    use super::*;
    use pg_grammar_model::model::MprId;

    #[test]
    fn stems_without_a_head_feature_are_not_walked() {
        let grammar = crate::integration::compound_head_gate::gated_grammar();
        let mut head = MprSet::EMPTY;
        head.insert(MprId(1));
        let root = |mpr: MprSet| SuppliedRoot {
            entry_id: "e".into(),
            realization_id: "e:r".into(),
            lexical_spelling: "ba".into(),
            gloss: "g".into(),
            syn_fs: FeatureStruct::EMPTY,
            mpr,
            stratum: StratumId(0),
            authority: RootAuthority::Supplied,
        };
        let edge = EdgeRoots::of_head(head.clone());
        let asked = |mpr: MprSet| {
            let overlay = SuppliedRootOverlay::build(&grammar, vec![root(mpr)]).unwrap();
            let table = &grammar.char_tables[grammar.strata[0].table.0 as usize];
            let shape = segment_with_features(&grammar, table, "ba").unwrap();
            let budget = pg_fst::work::WorkBudget::new(1000);
            let _scope = budget.enter();
            let found = overlay.has_root_at_edge(&grammar, StratumId(0), &shape, &edge);
            (found, budget.used())
        };
        assert_eq!(asked(MprSet::EMPTY), (Some(false), 0));
        let (found, used) = asked(head.clone());
        assert!(found == Some(true) && used > 0, "{found:?} {used}");
    }

    #[test]
    fn extra_roots_overlay_matches_flat_build_for_search_suppress_segments_and_edge_gate() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OverlayLayered</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cC"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name></Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let mut head = MprSet::EMPTY;
        head.insert(MprId(1));
        let make = |id: &str, sp: &str, mpr: MprSet, authority: RootAuthority| SuppliedRoot {
            entry_id: id.to_string(),
            realization_id: format!("{id}:r"),
            lexical_spelling: sp.to_string(),
            gloss: "g".to_string(),
            syn_fs: FeatureStruct::EMPTY,
            mpr,
            stratum: StratumId(0),
            authority,
        };
        let base_roots = vec![
            make(
                "pgl_base_1",
                "ba",
                head.clone(),
                RootAuthority::SuppliedOverride {
                    official_entry_id: "off_1".into(),
                },
            ),
            make("pgl_base_2", "ka", MprSet::EMPTY, RootAuthority::Supplied),
            make("pgl_dup", "kola", MprSet::EMPTY, RootAuthority::Supplied),
        ];
        let extra_roots = vec![
            make("pgl_extra_1", "ca", MprSet::EMPTY, RootAuthority::Supplied),
            make("pgl_dup", "kala", MprSet::EMPTY, RootAuthority::Supplied),
        ];
        let mut all_roots = base_roots.clone();
        all_roots.extend(extra_roots.clone());

        let flat = SuppliedRootOverlay::build(&grammar, all_roots).unwrap();
        let base = Arc::new(SuppliedRootOverlay::build(&grammar, base_roots).unwrap());
        let layered = SuppliedRootOverlay::with_extra_roots_bounded(
            Arc::clone(&base),
            &grammar,
            extra_roots,
            |_| None::<()>,
        )
        .unwrap()
        .unwrap();

        let table = &grammar.char_tables[0];
        assert!(layered.suppresses("off_1"));
        assert!(!layered.suppresses("off_2"));
        assert_eq!(layered.segments(), flat.segments());
        assert_eq!(layered.is_empty(), flat.is_empty());
        assert_eq!(
            layered.has_roots_in(StratumId(0)),
            flat.has_roots_in(StratumId(0))
        );
        assert_eq!(
            layered.may_carry(StratumId(0), &head),
            flat.may_carry(StratumId(0), &head)
        );

        for spelling in ["ba", "ka", "ca", "kala", "kola", "ab"] {
            let shape = segment_with_features(&grammar, table, spelling).unwrap();
            let mut l_ids: Vec<_> = layered
                .search(&grammar, StratumId(0), &shape)
                .into_iter()
                .map(|r| r.entry_id)
                .collect();
            let mut f_ids: Vec<_> = flat
                .search(&grammar, StratumId(0), &shape)
                .into_iter()
                .map(|r| r.entry_id)
                .collect();
            l_ids.sort();
            f_ids.sort();
            assert_eq!(l_ids, f_ids, "search mismatch for {spelling}");
        }

        // Parent root must pass edge gate even when child has empty MPRs.
        let edge = EdgeRoots::of_head(head.clone());
        let ba = segment_with_features(&grammar, table, "ba").unwrap();
        let budget = pg_fst::work::WorkBudget::new(1000);
        let _scope = budget.enter();
        assert_eq!(
            layered.has_root_at_edge(&grammar, StratumId(0), &ba, &edge),
            Some(true)
        );
        assert_eq!(
            flat.has_root_at_edge(&grammar, StratumId(0), &ba, &edge),
            Some(true)
        );
        drop(_scope);

        // Exact-limit completeness probe sees matching roots in child overlay.
        let empty_prefix = segment_with_features(&grammar, table, "").unwrap();
        let (exact, complete) =
            layered.subtree_at_prefix(&grammar, StratumId(0), &empty_prefix, |_| true, 3);
        assert_eq!(exact.len(), 3);
        assert!(!complete);

        let (exact_all, complete_all) =
            layered.subtree_at_prefix(&grammar, StratumId(0), &empty_prefix, |_| true, 5);
        assert_eq!(exact_all.len(), 5);
        assert!(complete_all);

        // Fuzzy merge deduplicates by entry_id keeping lowest edit distance and sorts stably.
        let kala = segment_with_features(&grammar, table, "kala").unwrap();
        let (fuzzy, fuzzy_complete) =
            layered.subtree_at_prefix_fuzzy(&grammar, StratumId(0), &kala, |_| true, 5);
        assert!(fuzzy_complete);
        let dup_hits: Vec<_> = fuzzy
            .iter()
            .filter(|(r, _, _)| r.entry_id == "pgl_dup")
            .collect();
        assert_eq!(dup_hits.len(), 1, "{fuzzy:?}");
        assert_eq!(dup_hits[0].1, 0, "{fuzzy:?}");

        // A NO_CHAR_DEF segment clears cached segments and stays None under child overlays.
        let mut any_shape = pg_shape::ShapeBuilder::new();
        any_shape.push_segment(NO_CHAR_DEF);
        let any_shape = any_shape.finish();
        let mut any_base = SuppliedRootOverlay::build(&grammar, vec![]).unwrap();
        any_base.record_shape_segments(&any_shape);
        assert!(any_base.segments().is_none());
        let under_any = SuppliedRootOverlay::with_extra_roots_bounded(
            Arc::new(any_base),
            &grammar,
            vec![make(
                "pgl_plain",
                "ab",
                MprSet::EMPTY,
                RootAuthority::Supplied,
            )],
            |_| None::<()>,
        )
        .unwrap()
        .unwrap();
        assert!(under_any.segments().is_none());
        let mut child_any = SuppliedRootOverlay::with_extra_roots_bounded(
            Arc::clone(&base),
            &grammar,
            vec![],
            |_| None::<()>,
        )
        .unwrap()
        .unwrap();
        assert!(child_any.segments().is_some());
        child_any.record_shape_segments(&any_shape);
        assert!(child_any.segments().is_none());
    }

    #[test]
    fn extra_roots_rejects_wildcard_base() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OverlayWild</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name></Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let wc = SuppliedRoot {
            entry_id: "wc".into(),
            realization_id: "wc:r".into(),
            lexical_spelling: String::new(),
            gloss: String::new(),
            syn_fs: FeatureStruct::EMPTY,
            mpr: MprSet::EMPTY,
            stratum: StratumId(0),
            authority: RootAuthority::Supplied,
        };
        let base = Arc::new(
            SuppliedRootOverlay::empty(&grammar)
                .with_wildcards(&grammar, vec![wc], 4)
                .unwrap(),
        );
        let err =
            SuppliedRootOverlay::with_extra_roots_bounded(base, &grammar, vec![], |_| None::<()>)
                .unwrap_err();
        assert!(err.contains("wildcard"), "{err}");
    }

    #[test]
    fn extra_roots_stops_when_callback_fires() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OverlayStop</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name></Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let make = |id: &str| SuppliedRoot {
            entry_id: id.into(),
            realization_id: format!("{id}:r"),
            lexical_spelling: "a".into(),
            gloss: String::new(),
            syn_fs: FeatureStruct::EMPTY,
            mpr: MprSet::EMPTY,
            stratum: StratumId(0),
            authority: RootAuthority::Supplied,
        };
        let base = Arc::new(SuppliedRootOverlay::empty(&grammar));
        let stopped = SuppliedRootOverlay::with_extra_roots_bounded(
            base,
            &grammar,
            vec![make("e1"), make("e2")],
            |steps| (steps > 1).then_some("limit"),
        )
        .unwrap();
        assert!(matches!(stopped, Err("limit")));
    }
}
