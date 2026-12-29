//! Trie traversal: exact search, lazy prefix walks, and exact/fuzzy prefix subtree scans.

use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use pg_grammar_model::model::{AllomorphId, Grammar, LexEntryId};
use pg_shape::{CdBits, Shape, NO_CHAR_DEF};

use super::{shape_iterative_flags, shape_search_segments, RootAllomorphTrie};

/// Sentinel `edge_cd` on [`TrieEdit`] when a fuzzy trie edge carries no concrete char-def.
pub const NO_EDGE_CHAR_DEF: u32 = NO_CHAR_DEF;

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

/// A shape's encoded query segments, shared by every walk over it.
type QuerySegs = Rc<[(u32, Vec<u64>, bool)]>;

/// The per-segment identities of a featureless trie's query, shared like `QuerySegs`.
type QueryIdents = Rc<[Option<CdBits>]>;

/// Root allomorphs with their entries, in search order.
type RootList = Box<[(AllomorphId, LexEntryId)]>;

thread_local! {
    static IDENTITY_REFUSALS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Trie edges a query node's char-def set refused that its features alone would have taken (on a featured grammar: edges outside a pinned deletion copy's pin, counted when skipped), on this thread since the last call; resets the count.
/// Counts actual trie searches: cache hits do not traverse edges or increment this diagnostic.
pub fn take_identity_refusals() -> u64 {
    IDENTITY_REFUSALS.with(|c| c.replace(0))
}

/// Controls one segment transition in `RootAllomorphTrie::step_segment`.
pub(super) struct StepOptions<'a> {
    pub(super) closure: Option<&'a [CdBits]>,
    pub(super) ident: Option<&'a CdBits>,
    pub(super) iterative: bool,
    pub(super) keep_root_on_opt: bool,
    pub(super) count_refusals: bool,
    pub(super) charge_entry: bool,
}

impl RootAllomorphTrie {
    /// Steps `active` across one query segment, honoring pins, closure, optionality, and Kleene-star repetition; returns `(next_active, work_charged)` or `None` when the work budget runs out.
    pub(super) fn step_segment(
        &self,
        active: &[usize],
        cd: u32,
        lanes: &[u64],
        optional: bool,
        opts: StepOptions<'_>,
        keep: &mut dyn FnMut(usize) -> bool,
    ) -> Option<(Vec<usize>, usize)> {
        let mut work = 0usize;
        if opts.charge_entry {
            work += 1;
            if !pg_fst::work::consume() {
                return None;
            }
        }
        let mut next: Vec<usize> = Vec::new();
        // An iterative node is consumed again from each node it reached (C# `Advance` keeps the annotation).
        let repeat = optional && opts.iterative;
        let mut frontier: Vec<usize> = active.to_vec();
        while !frontier.is_empty() {
            let mut reached: Vec<usize> = Vec::new();
            for &node in &frontier {
                for e in &self.nodes[node].edges {
                    if self.pin_refuses(e, opts.ident, opts.closure) {
                        if opts.count_refusals {
                            IDENTITY_REFUSALS.with(|c| c.set(c.get() + 1));
                        }
                        continue;
                    }
                    work += 1;
                    if !pg_fst::work::consume() {
                        return None;
                    }
                    if !Self::edge_matches(e, cd, lanes, opts.closure) {
                        continue;
                    }
                    if self.featureless
                        && opts
                            .ident
                            .is_some_and(|q| !Self::edge_in_identity(e, q, opts.closure))
                    {
                        if opts.count_refusals {
                            IDENTITY_REFUSALS.with(|c| c.set(c.get() + 1));
                        }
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
        if optional {
            for &node in active {
                work += 1;
                if !pg_fst::work::consume() {
                    return None;
                }
                if (opts.keep_root_on_opt || node != 0) && !next.contains(&node) {
                    next.push(node);
                }
            }
        }
        Some((next, work))
    }

    /// Walks subtrees rooted at `starts` in pre-order DFS, stopping if `visit` or the work budget returns `false`.
    fn collect_subtree(
        &self,
        starts: impl IntoIterator<Item = usize>,
        visited: &mut [bool],
        visit: &mut impl FnMut(usize) -> bool,
    ) -> bool {
        let mut stack: Vec<usize> = starts.into_iter().collect();
        while let Some(node) = stack.pop() {
            if visited[node] {
                continue;
            }
            visited[node] = true;
            if !pg_fst::work::consume() || !visit(node) {
                return false;
            }
            for edge in self.nodes[node].edges.iter().rev() {
                if !visited[edge.target] {
                    stack.push(edge.target);
                }
            }
        }
        true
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
            // Collect shorter roots so suffixed forms (e.g. `kolam` -> `kola`+`ma`) still match.
            for &node in &active {
                if !push_accepts(node, &mut out) {
                    return (out, false);
                }
            }
            let Some((next, _)) = self.step_segment(
                &active,
                *cd,
                lanes,
                false,
                StepOptions {
                    closure,
                    ident: None,
                    iterative: false,
                    keep_root_on_opt: false,
                    count_refusals: false,
                    charge_entry: false,
                },
                &mut |_| true,
            ) else {
                return (out, false);
            };
            if next.is_empty() {
                dead_branch = true;
                break;
            }
            active = next;
        }
        if dead_branch {
            return (out, true);
        }
        let mut visited = vec![false; self.nodes.len()];
        let complete = self.collect_subtree(active.into_iter().rev(), &mut visited, &mut |node| {
            push_accepts(node, &mut out)
        });
        (out, complete)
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
        let mut seen: HashSet<(u32, u32)> = HashSet::new();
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
        let mut e0_visited: HashSet<(usize, usize)> = HashSet::new();
        e0_visited.insert((0, 0));
        let mut e1_queue: VecDeque<(usize, usize, TrieEdit)> = VecDeque::new();
        let mut e1_visited: HashSet<(usize, usize)> = HashSet::new();

        // Phase 1 records edit-1 frontier transitions alongside exact stepping to avoid rescanning edges.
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
            let mut visited = vec![false; self.nodes.len()];
            if !self.collect_subtree(active_e0.into_iter().rev(), &mut visited, &mut |node| {
                push_match(node, 0, TrieEdit::None, &mut out)
            }) {
                return (out, false);
            }
        }

        // Phase 2 expands edit-1 states strictly matching the remaining query segments.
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

        // Full-prefix edit-1 subtrees come first, then shorter intermediate accepts longest-first.
        let mut visited_sub = vec![false; self.nodes.len()];
        for (start_node, edit) in full_e1 {
            if !self.collect_subtree([start_node], &mut visited_sub, &mut |node| {
                push_match(node, 1, edit, &mut out)
            }) {
                return (out, false);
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

    /// Search an input shape for matching root allomorphs, anchored at both start and end
    /// (`RootAllomorphTrie.cs:74`), returning distinct `(allomorph, owning entry)` pairs.
    pub fn search(&self, grammar: &Grammar, shape: &Shape) -> Vec<(AllomorphId, LexEntryId)> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        self.search_segs_ident(
            &segs,
            table_ref.unif_closure_rows(),
            idents.as_deref(),
            Some(&iterative),
        )
    }

    #[cfg(test)]
    pub(super) fn search_segs(&self, segs: &[(u32, Vec<u64>)]) -> Vec<(AllomorphId, LexEntryId)> {
        let with_opt: Vec<(u32, Vec<u64>, bool)> =
            segs.iter().map(|(cd, l)| (*cd, l.clone(), false)).collect();
        self.search_segs_opt(&with_opt, None)
    }

    #[cfg(test)]
    pub(super) fn search_segs_with_closure(
        &self,
        segs: &[(u32, Vec<u64>)],
        closure: Option<&[CdBits]>,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        let with_opt: Vec<(u32, Vec<u64>, bool)> =
            segs.iter().map(|(cd, l)| (*cd, l.clone(), false)).collect();
        self.search_segs_opt(&with_opt, closure)
    }

    #[cfg(test)]
    pub(super) fn search_segs_opt(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        self.search_segs_ident(segs, closure, None, None)
    }

    pub(super) fn search_segs_ident(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
    ) -> Vec<(AllomorphId, LexEntryId)> {
        let mut active: Vec<usize> = vec![0];
        for (qi, (cd, lanes, optional)) in segs.iter().enumerate() {
            let ident = idents.and_then(|ids| ids[qi].as_ref());
            let Some((next, _)) = self.step_segment(
                &active,
                *cd,
                lanes,
                *optional,
                StepOptions {
                    closure,
                    ident,
                    iterative: iterative.is_some_and(|it| it[qi]),
                    keep_root_on_opt: true,
                    count_refusals: true,
                    charge_entry: true,
                },
                &mut |_| true,
            ) else {
                return Vec::new();
            };
            if next.is_empty() {
                return Vec::new();
            }
            active = next;
        }
        self.active_accepts(&active)
            .map_or_else(Vec::new, |(roots, _)| roots.into_vec())
    }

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

    pub(super) fn prefix_root_walk_segs<'t>(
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

    /// Collects distinct accepts across `active` in order with the work reading them charged; `None` if exhausted.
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

/// A lazy left-anchored walk of one shape from segment `start` through the trie, stepped only as far as a caller asks.
/// After segments `start..k` its active list, accepts, and charged work match `search` on a verbatim copy of that slice,
/// except it does not increment the diagnostic `IDENTITY_REFUSALS` counter.
pub struct PrefixRootWalk<'t> {
    trie: &'t RootAllomorphTrie,
    closure: Option<&'t [CdBits]>,
    segs: QuerySegs,
    idents: Option<QueryIdents>,
    iterative: Rc<[bool]>,
    start: usize,
    actives: Vec<Vec<usize>>,
    stepped: Vec<usize>,
    ended: Option<usize>,
    roots: Vec<Option<(RootList, usize)>>,
}

/// The walks of one shape, a lazy `PrefixRootWalk` per first-member start, sharing the shape's encoding.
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
    /// Returns the distinct roots in `search` order after segments `start..end`, plus the work
    /// `search` charges. Returns an empty slice before `start`, past the shape, or past a dead end.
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

    fn step(&mut self) -> Option<()> {
        let qi = self.start + self.actives.len() - 1;
        let (cd, lanes, optional) = &self.segs[qi];
        let ident = self.idents.as_ref().and_then(|ids| ids[qi].as_ref());
        let active = self.actives.last().expect("a walk starts with the root");
        let (next, step_work) = self.trie.step_segment(
            active,
            *cd,
            lanes,
            *optional,
            StepOptions {
                closure: self.closure,
                ident,
                iterative: self.iterative[qi],
                keep_root_on_opt: true,
                count_refusals: false,
                charge_entry: true,
            },
            &mut |_| true,
        )?;
        let work = *self.stepped.last().expect("a walk starts with the root") + step_work;
        if next.is_empty() {
            self.ended = Some(work);
        } else {
            self.actives.push(next);
            self.stepped.push(work);
        }
        Some(())
    }
}
