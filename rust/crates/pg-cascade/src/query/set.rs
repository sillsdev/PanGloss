//! Many queries over one layer stack, answered a word at a time off one plain chain (#1078).

use std::sync::Arc;

use rustc_hash::FxHashSet;

use super::{
    pinned_layers, screen_caps_for, MarkedQuery, QueryAnswer, QueryBase, QueryCaps, QueryReason,
};
use crate::layer::{NfaLayer, ScreenLayers, Token};
use crate::screen::shared::SharedTables;
use crate::screen::trace::UTrace;
use crate::screen::{Scratch, Screen, ScreenStats};

/// The queries of one layer stack and the plain screen that builds each word's chain.
pub struct QuerySet {
    plain: Option<Screen>,
    members: Vec<MarkedQuery>,
    /// Shared scratch arena reused sequentially across every member query on this worker.
    query_scratch: Scratch,
    /// How far down the plain chain any query reads, as a built layer of `plain`.
    depth: usize,
    /// The built layer of each source layer some query carries, which is a layer of its own in `plain`.
    positions: Arc<[Option<usize>]>,
}

impl QuerySet {
    /// The queries `members`, built over `layers`. The chain is only built when some query has a carrier.
    pub fn new(layers: &[NfaLayer], caps: QueryCaps, members: Vec<MarkedQuery>) -> QuerySet {
        Self::assemble(layers.len(), members, |pinned, source_depth| {
            let built = ScreenLayers::build_pinned(layers, caps.reduce, pinned);
            let positions = pinned
                .iter()
                .enumerate()
                .map(|(s, &p)| p.then(|| built.position(s)))
                .collect();
            let depth = built.position(source_depth);
            (
                Screen::new(&built.refs(), screen_caps_for(caps)),
                depth,
                positions,
            )
        })
    }

    /// Builds a [`QuerySet`] reusing pre-reduced plain layers and cached `Table`s from `base`.
    pub(super) fn with_base(base: &QueryBase<'_>, members: Vec<MarkedQuery>) -> QuerySet {
        Self::assemble(base.layers.len(), members, |pinned, source_depth| {
            base.build_plain_screen(pinned, source_depth)
        })
    }

    fn assemble(
        layer_len: usize,
        members: Vec<MarkedQuery>,
        build_plain: impl FnOnce(&[bool], usize) -> (Screen, usize, Arc<[Option<usize>]>),
    ) -> QuerySet {
        let source_depth = members
            .iter()
            .filter_map(MarkedQuery::trace_depth)
            .min()
            .unwrap_or(0);
        let mut depth = source_depth;
        let mut positions: Arc<[Option<usize>]> = Arc::from(Vec::new());
        let plain = members.iter().any(MarkedQuery::needs_trace).then(|| {
            // Runs of layers no query carries compose, as in each query's own chain: the trace is read only at carriers, which stay apart.
            let pinned = pinned_layers(
                layer_len,
                members.iter().flat_map(MarkedQuery::carrier_sources),
            );
            let (screen, built_depth, built_positions) = build_plain(&pinned, source_depth);
            depth = built_depth;
            positions = built_positions;
            screen
        });
        QuerySet {
            plain,
            members,
            query_scratch: Scratch::default(),
            depth,
            positions,
        }
    }

    /// Another set over the same tables with its own counters and scratch, for a second thread.
    pub fn fork(&self) -> QuerySet {
        QuerySet {
            plain: self.plain.as_ref().map(Screen::fork),
            members: self.members.iter().map(MarkedQuery::fork).collect(),
            query_scratch: Scratch::default(),
            depth: self.depth,
            positions: Arc::clone(&self.positions),
        }
    }

    /// Adds a fork's per-word counters to this set's, as if it had answered those words too.
    pub fn absorb(&mut self, fork: &QuerySet) {
        if let (Some(plain), Some(other)) = (&mut self.plain, &fork.plain) {
            plain.absorb(&other.stats());
        }
        for (m, f) in self.members.iter_mut().zip(&fork.members) {
            m.absorb(f);
        }
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn member(&self, i: usize) -> &MarkedQuery {
        &self.members[i]
    }

    /// Accounted bytes of every distinct `Arc<Table>` held by the queries and plain screen.
    pub fn table_bytes(&self) -> u64 {
        self.add_distinct_table_bytes(&mut FxHashSet::default())
    }

    /// Accounted bytes of distinct `Arc<Table>` allocations held by this set that are not in `shared`.
    pub fn unique_table_bytes(&self, shared: Option<&SharedTables>) -> u64 {
        Self::unique_table_bytes_across(shared, [self])
    }

    /// Accounted bytes of distinct `Arc<Table>` allocations held across `sets` that are not in `shared`.
    pub fn unique_table_bytes_across<'a>(
        shared: Option<&SharedTables>,
        sets: impl IntoIterator<Item = &'a QuerySet>,
    ) -> u64 {
        let mut seen = FxHashSet::default();
        if let Some(shared) = shared {
            shared.seed_seen(&mut seen);
        }
        sets.into_iter()
            .map(|s| s.add_distinct_table_bytes(&mut seen))
            .fold(0u64, u64::saturating_add)
    }

    /// Adds bytes of distinct `Arc<Table>` allocations not yet in `seen` (keyed by `Arc::as_ptr` address).
    pub fn add_distinct_table_bytes(&self, seen: &mut FxHashSet<usize>) -> u64 {
        let mut total = self
            .plain
            .as_ref()
            .map_or(0, |p| p.add_distinct_table_bytes(seen));
        for member in &self.members {
            total += member.add_distinct_table_bytes(seen);
        }
        total
    }

    /// The counters of the plain chain, over every word.
    pub fn plain_stats(&self) -> ScreenStats {
        self.plain.as_ref().map(Screen::stats).unwrap_or_default()
    }

    /// Each wanted query's answer for `word`, `None` for the rest; the plain chain lives for this call only.
    pub fn answer(
        &mut self,
        word: &[Token],
        wanted: impl Fn(usize) -> bool,
    ) -> Vec<Option<QueryAnswer>> {
        self.answer_masked(word, wanted, false)
    }

    /// Like [`Self::answer`], skipping the marked chain on live queries without a skip track when `plain_no` is true.
    pub fn answer_masked(
        &mut self,
        word: &[Token],
        wanted: impl Fn(usize) -> bool,
        plain_no: bool,
    ) -> Vec<Option<QueryAnswer>> {
        let need = self
            .members
            .iter()
            .enumerate()
            .any(|(i, m)| wanted(i) && m.needs_trace() && !(plain_no && !m.has_skip()));
        let trace = match (&mut self.plain, need) {
            (Some(plain), true) => {
                let mut trace = plain.trace(word, self.depth);
                trace.by_source(Arc::clone(&self.positions));
                Some(trace)
            }
            _ => None,
        };
        let empty = UTrace::unused();
        let query_scratch = &mut self.query_scratch;
        self.members
            .iter_mut()
            .enumerate()
            .map(|(i, m)| {
                wanted(i).then(|| {
                    if plain_no && !m.has_skip() && m.needs_trace() {
                        return QueryAnswer::No;
                    }
                    match &trace {
                        Some(t) => m.answer_with_scratch(word, t, query_scratch),
                        None => m.answer_with_scratch(word, &empty, query_scratch),
                    }
                })
            })
            .collect()
    }
}

/// One query alone: a [`QuerySet`] of one.
pub struct QueryScreen {
    set: QuerySet,
}

impl QueryScreen {
    pub(super) fn of(layers: &[NfaLayer], caps: QueryCaps, member: MarkedQuery) -> QueryScreen {
        QueryScreen {
            set: QuerySet::new(layers, caps, vec![member]),
        }
    }

    pub(super) fn from_set(set: QuerySet) -> QueryScreen {
        QueryScreen { set }
    }

    /// Does some derivation of the word use a member? `Undecided` when a cap was hit.
    pub fn answer(&mut self, word: &[Token]) -> QueryAnswer {
        self.set.answer(word, |_| true)[0].expect("the one query was asked")
    }

    /// The counters of the query's marked chain (the plain chain is the set's).
    pub fn stats(&self) -> ScreenStats {
        self.set.members[0].stats()
    }

    /// Why the whole query is refused: its marked layers did not build.
    pub fn refusal(&self) -> Option<QueryReason> {
        self.set.members[0].refusal()
    }

    /// How many layers carry the query; zero means no derivation can use it.
    pub fn carriers(&self) -> usize {
        self.set.members[0].carriers()
    }
}
