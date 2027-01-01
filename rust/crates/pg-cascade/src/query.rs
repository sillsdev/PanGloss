//! "May a derivation of this word use X?" answered by the marked screen (see [`super::layer::mark`]).
//!
//! A query names the tags whose arcs count and the layers in which a changed token counts. Each
//! layer that has such an arc, a carrier, gets a marked copy; one backward chain over the plain layers
//! carries a plain and a marked automaton up the stack (see [`Screen::query`]). `Maybe` means some
//! accepting path crosses a marked arc; `No` means none does, so no derivation of the word uses
//! any member of the query. There is no carrier limit: the cost is one chain, not one screen per carrier.
//!
//! A phonological query marks a word when some accepting path has a site where the rule's layer can
//! fire, whether the path fired it or skipped it (the layer's skip track, see [`super::layer::mark`]):
//! an edit or deletion changes the derivations that fired the old rule and the ones the new rule fires
//! on. A rule the net builds without its environments reads only the inputs where its first site is. Its `no` assumes that where HC fires the rule at a spelled form, the layer can fire there too (#728).

use std::sync::{Arc, OnceLock};

use rustc_hash::{FxHashMap, FxHashSet};

use super::budget::{BuildMeter, Interrupt, InterruptReason};
use super::layer::mark::{layer_has_changes, LayerMarkIndex};
use super::layer::reduce::PlainLayerCache;
use super::layer::{
    LayerMark, MarkFault, NfaBuilder, NfaLayer, ReduceCaps, ReducedLayer, ScreenLayers, Tag,
    TagKind, Token,
};
use super::screen::chain::CarrierLayers;
use super::screen::shared::{CachedTable, SharedTables, SplitCarrier, TableCache};
use super::screen::table::Table;
use super::screen::trace::UTrace;
use super::screen::{Scratch, Screen, ScreenCaps, ScreenReason, ScreenStats, Screened};

/// What a query counts as a use of its members.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkSpec {
    /// An arc carrying one of these tags counts.
    pub tags: FxHashSet<Tag>,
    /// An arc carrying any non-head tag counts.
    pub any_nonhead: bool,
    /// In these layers an arc whose output differs from its input counts, and so does the identity read of any path that has one.
    pub changed_layers: Vec<usize>,
}

impl MarkSpec {
    fn tag_marks(&self, tag: Tag) -> bool {
        self.tags.contains(&tag)
            || (self.any_nonhead && matches!(tag.kind(), Ok(TagKind::NonHead(_))))
    }
}

/// Why a query could not be decided for a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryReason {
    /// The screen could not decide.
    Screen(ScreenReason),
    /// Building the marked layer passed the build budget.
    Build,
}

impl QueryReason {
    pub fn code(self) -> &'static str {
        match self {
            QueryReason::Screen(r) => r.code(),
            QueryReason::Build => "budget.query-build",
        }
    }
}

/// One word's answer to one query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryAnswer {
    Maybe,
    No,
    Undecided(QueryReason),
}

impl QueryAnswer {
    /// The answer of a query made of two parts: `Maybe` if either is, `No` only if both are,
    /// otherwise `Undecided` with the undecided part's reason (the first one's when both are).
    pub fn or(self, other: QueryAnswer) -> QueryAnswer {
        match (self, other) {
            (QueryAnswer::Maybe, _) | (_, QueryAnswer::Maybe) => QueryAnswer::Maybe,
            (QueryAnswer::Undecided(r), _) | (_, QueryAnswer::Undecided(r)) => {
                QueryAnswer::Undecided(r)
            }
            (QueryAnswer::No, QueryAnswer::No) => QueryAnswer::No,
        }
    }
}

/// Accounted table bytes one query may hold: the plain tables plus one marked table per distinct carrier table.
pub const TOTAL_TABLE_BYTES: u64 = 1 << 30;

/// Bounds on building and running one query. The one chain's tables, plain and marked, stay within the
/// smaller of `screen.max_bytes` and `total_table_bytes`.
#[derive(Clone, Copy, Debug)]
pub struct QueryCaps {
    pub reduce: ReduceCaps,
    pub screen: ScreenCaps,
    pub total_table_bytes: u64,
}

impl Default for QueryCaps {
    fn default() -> Self {
        QueryCaps {
            reduce: ReduceCaps::default(),
            screen: ScreenCaps::default(),
            total_table_bytes: TOTAL_TABLE_BYTES,
        }
    }
}

/// The marked layers of one query: one screen that carries the marked automaton up the stack (see [`Screen::query`]).
pub struct MarkedQuery {
    screen: Option<Screen>,
    refused: Option<QueryReason>,
    carriers: usize,
    has_skip: bool,
}

impl MarkedQuery {
    /// Another copy over the same tables with its own counters and scratch, for a second thread.
    pub fn fork(&self) -> MarkedQuery {
        MarkedQuery {
            screen: self.screen.as_ref().map(Screen::fork),
            refused: self.refused,
            carriers: self.carriers,
            has_skip: self.has_skip,
        }
    }

    /// Adds a fork's per-word counters to this query's.
    pub fn absorb(&mut self, fork: &MarkedQuery) {
        if let (Some(screen), Some(other)) = (&mut self.screen, &fork.screen) {
            screen.absorb(&other.stats());
        }
    }

    /// Does some derivation of the word use a member? `Undecided` when a cap was hit.
    /// `trace` is the word's plain chain, built to [`QueryScreen::trace_depth`].
    #[allow(dead_code)]
    pub(super) fn answer(&mut self, word: &[Token], trace: &UTrace) -> QueryAnswer {
        if let Some(reason) = self.refused {
            return QueryAnswer::Undecided(reason);
        }
        let Some(screen) = &mut self.screen else {
            return QueryAnswer::No;
        };
        match screen.query(word, trace) {
            Screened::Yes => QueryAnswer::Maybe,
            Screened::No => QueryAnswer::No,
            Screened::Undecided(r) => QueryAnswer::Undecided(QueryReason::Screen(r)),
        }
    }

    /// Like [`Self::answer`], reusing a caller-owned [`Scratch`] arena across queries on one worker.
    pub(super) fn answer_with_scratch(
        &mut self,
        word: &[Token],
        trace: &UTrace,
        scratch: &mut Scratch,
    ) -> QueryAnswer {
        if let Some(reason) = self.refused {
            return QueryAnswer::Undecided(reason);
        }
        let Some(screen) = &mut self.screen else {
            return QueryAnswer::No;
        };
        match screen.query_with_scratch(word, trace, scratch) {
            Screened::Yes => QueryAnswer::Maybe,
            Screened::No => QueryAnswer::No,
            Screened::Undecided(r) => QueryAnswer::Undecided(QueryReason::Screen(r)),
        }
    }

    /// Whether the query needs the word's plain chain: it is neither refused nor without carriers.
    pub(super) fn needs_trace(&self) -> bool {
        self.refused.is_none() && self.screen.as_ref().is_some_and(|s| s.refusal().is_none())
    }

    /// The source layers whose input the query reads from the plain chain.
    pub(super) fn carrier_sources(&self) -> Vec<usize> {
        self.screen
            .as_ref()
            .map(Screen::carrier_sources)
            .unwrap_or_default()
    }

    /// How far down the plain chain the query reads.
    pub(super) fn trace_depth(&self) -> Option<usize> {
        self.screen.as_ref().and_then(Screen::trace_depth)
    }

    /// Accounted bytes of the tables this query holds.
    pub fn table_bytes(&self) -> u64 {
        self.stats().table_bytes
    }

    /// Adds bytes of `Arc<Table>` allocations not yet in `seen` (keyed by `Arc::as_ptr` address).
    pub(crate) fn add_distinct_table_bytes(&self, seen: &mut FxHashSet<usize>) -> u64 {
        self.screen
            .as_ref()
            .map_or(0, |s| s.add_distinct_table_bytes(seen))
    }

    /// The chain's counters: `table_bytes` of the plain and marked tables (each distinct table once), and the
    /// pre-images (plain, marked and sites), cycle skips and steps of the one chain over every word.
    pub fn stats(&self) -> ScreenStats {
        self.screen.as_ref().map(Screen::stats).unwrap_or_default()
    }

    /// Why the whole query is refused: its marked layers did not build. Every word is then `Undecided` with this reason.
    pub fn refusal(&self) -> Option<QueryReason> {
        self.refused
    }

    /// Whether building this query or reading its tables into a screen was refused.
    pub fn is_refused(&self) -> bool {
        self.refused.is_some() || self.screen.as_ref().is_some_and(|s| s.refusal().is_some())
    }

    /// How many layers carry the query; zero means no derivation can use it.
    pub fn carriers(&self) -> usize {
        self.carriers
    }

    /// Whether any carrier has a skip track (`changed_layers`), so a plain-`no` word may still be `Maybe`.
    pub fn has_skip(&self) -> bool {
        self.has_skip
    }
}

fn screen_caps_for(caps: QueryCaps) -> ScreenCaps {
    let mut screen_caps = caps.screen;
    screen_caps.max_bytes = screen_caps.max_bytes.min(caps.total_table_bytes);
    screen_caps
}

/// Sorted, deduplicated source layer indices carrying one exact `Tag`.
enum TagLayers {
    One(u32),
    Many(Vec<u32>),
}

impl TagLayers {
    fn push(&mut self, li: u32) {
        match self {
            TagLayers::One(first) if *first == li => {}
            TagLayers::One(first) => *self = TagLayers::Many(vec![*first, li]),
            TagLayers::Many(v) => {
                if v.last().copied() != Some(li) {
                    v.push(li);
                }
            }
        }
    }

    fn mark_into(&self, dst: &mut [bool]) {
        match self {
            TagLayers::One(li) => dst[*li as usize] = true,
            TagLayers::Many(v) => {
                for &li in v {
                    dst[li as usize] = true;
                }
            }
        }
    }
}

/// Per-`QueryBase` tag-to-layer index and lazily built per-layer mark indices.
struct LayerTagIndex {
    by_tag: FxHashMap<Tag, TagLayers>,
    nonhead_layers: Vec<u32>,
    has_changes: Vec<bool>,
    extra_top_tags: Option<FxHashSet<Tag>>,
    extra_top_has_nonhead: bool,
    mark_indices: Vec<OnceLock<LayerMarkIndex>>,
}

impl LayerTagIndex {
    fn build(layers: &[NfaLayer], extra_top: Option<&NfaLayer>) -> Self {
        let mut by_tag: FxHashMap<Tag, TagLayers> = FxHashMap::default();
        let mut nonhead_layers = Vec::new();
        let mut has_changes = Vec::with_capacity(layers.len());
        for (li, layer) in layers.iter().enumerate() {
            let li_u32 = li as u32;
            let mut layer_has_nonhead = false;
            for a in &layer.arcs {
                for &tag in a.tags.iter() {
                    by_tag
                        .entry(tag)
                        .and_modify(|entry| entry.push(li_u32))
                        .or_insert(TagLayers::One(li_u32));
                    layer_has_nonhead |= matches!(tag.kind(), Ok(TagKind::NonHead(_)));
                }
            }
            if layer_has_nonhead {
                nonhead_layers.push(li_u32);
            }
            has_changes.push(layer_has_changes(layer));
        }
        let (extra_top_tags, extra_top_has_nonhead) = match extra_top {
            Some(et) => {
                let mut set = FxHashSet::default();
                let mut has_nh = false;
                for a in &et.arcs {
                    for &tag in a.tags.iter() {
                        set.insert(tag);
                        has_nh |= matches!(tag.kind(), Ok(TagKind::NonHead(_)));
                    }
                }
                (Some(set), has_nh)
            }
            None => (None, false),
        };
        let mark_indices = (0..layers.len()).map(|_| OnceLock::new()).collect();
        LayerTagIndex {
            by_tag,
            nonhead_layers,
            has_changes,
            extra_top_tags,
            extra_top_has_nonhead,
            mark_indices,
        }
    }

    fn tag_candidates(&self, spec: &MarkSpec, layer_count: usize) -> Vec<bool> {
        let mut hit = vec![false; layer_count];
        for &tag in &spec.tags {
            if let Some(layers) = self.by_tag.get(&tag) {
                layers.mark_into(&mut hit);
            }
        }
        if spec.any_nonhead {
            for &li in &self.nonhead_layers {
                hit[li as usize] = true;
            }
        }
        hit
    }

    fn extra_top_matches(&self, spec: &MarkSpec) -> bool {
        if spec.any_nonhead && self.extra_top_has_nonhead {
            return true;
        }
        let Some(et_tags) = &self.extra_top_tags else {
            return false;
        };
        if spec.tags.len() <= et_tags.len() {
            spec.tags.iter().any(|t| et_tags.contains(t))
        } else {
            et_tags.iter().any(|t| spec.tags.contains(t))
        }
    }

    fn mark_index(&self, li: usize, layer: &NfaLayer) -> &LayerMarkIndex {
        self.mark_indices[li].get_or_init(|| LayerMarkIndex::build(layer))
    }
}

/// Borrowed or fault-modified `sites` layer, avoiding cloning `layer.sites()` on normal queries.
enum SitesRef<'a> {
    Borrowed(&'a NfaLayer),
    Owned(NfaLayer),
}

impl SitesRef<'_> {
    fn as_layer(&self) -> &NfaLayer {
        match self {
            SitesRef::Borrowed(l) => l,
            SitesRef::Owned(l) => l,
        }
    }
}

/// Pre-reduced plain layers and cached `Table`s shared across queries on one layer stack (#739).
pub struct QueryBase<'l> {
    layers: &'l [NfaLayer],
    extra_top: Option<&'l NfaLayer>,
    extra_top_table: Option<Result<CachedTable, ScreenReason>>,
    caps: QueryCaps,
    plain_cache: PlainLayerCache<'l>,
    table_cache: TableCache,
    tag_index: LayerTagIndex,
}

impl<'l> QueryBase<'l> {
    /// Reduces each distinct plain layer once; stops with the reason when `interrupt` fires.
    pub fn new(
        layers: &'l [NfaLayer],
        caps: QueryCaps,
        interrupt: &Interrupt,
    ) -> Result<Self, InterruptReason> {
        Self::new_with_extra(layers, None, caps, interrupt)
    }

    /// Like [`Self::new`], also attaching an optional supplied-root overlay layer `S`.
    pub fn new_with_extra(
        layers: &'l [NfaLayer],
        extra_top: Option<&'l NfaLayer>,
        caps: QueryCaps,
        interrupt: &Interrupt,
    ) -> Result<Self, InterruptReason> {
        Self::new_with_shared(layers, extra_top, None, caps, interrupt)
    }

    /// Like [`Self::new_with_extra`], reusing identical `Arc<Table>` allocations from `shared`.
    pub fn new_with_shared(
        layers: &'l [NfaLayer],
        extra_top: Option<&'l NfaLayer>,
        shared: Option<Arc<SharedTables>>,
        caps: QueryCaps,
        interrupt: &Interrupt,
    ) -> Result<Self, InterruptReason> {
        let screen_caps = screen_caps_for(caps);
        let plain_cache = PlainLayerCache::build(layers, caps.reduce, interrupt)?;
        let extra_top_table = extra_top.map(|layer| {
            let reduced = layer.reduced(caps.reduce);
            CachedTable::read_with_shared(&reduced, screen_caps.max_bytes, shared.as_deref())
        });
        let table_cache = TableCache::with_shared(screen_caps.max_bytes, shared);
        let tag_index = LayerTagIndex::build(layers, extra_top);
        Ok(QueryBase {
            layers,
            extra_top,
            extra_top_table,
            caps,
            plain_cache,
            table_cache,
            tag_index,
        })
    }

    /// Builds one query over the shared plain layers and tables, stopping when `interrupt` fires.
    pub fn build_query(
        &self,
        spec: &MarkSpec,
        interrupt: &Interrupt,
    ) -> Result<MarkedQuery, InterruptReason> {
        query_screen_with(
            self.layers,
            Some(self),
            self.extra_top,
            spec,
            self.caps,
            MarkFault::None,
            interrupt,
        )
    }

    /// Builds a [`QuerySet`] reusing the shared plain layers and tables.
    pub fn build_set(&self, members: Vec<MarkedQuery>) -> QuerySet {
        QuerySet::with_base(self, members)
    }

    pub(super) fn build_plain_screen(
        &self,
        pinned: &[bool],
        source_depth: usize,
    ) -> (Screen, usize, std::sync::Arc<[Option<usize>]>) {
        let built = self
            .plain_cache
            .compose_pinned(pinned, &Interrupt::never())
            .expect("a plain build that never stops composes to the end");
        let positions = pinned
            .iter()
            .enumerate()
            .map(|(s, &p)| p.then(|| built.position(s)))
            .collect();
        let depth = built.position(source_depth);
        let screen = Screen::from_cached(
            &built.ids,
            &built.refs(),
            &[],
            Vec::new(),
            &self.table_cache,
            screen_caps_for(self.caps),
        );
        (screen, depth, positions)
    }

    #[cfg(test)]
    pub(crate) fn cached_table_count(&self) -> usize {
        self.table_cache.cached_count()
    }
}

/// The source layers a plain chain must keep apart: `carriers`, each read on its own.
pub(super) fn pinned_layers(len: usize, carriers: impl IntoIterator<Item = usize>) -> Vec<bool> {
    let mut pinned = vec![false; len];
    for c in carriers {
        pinned[c] = true;
    }
    pinned
}

/// A layer that accepts nothing.
fn empty_layer(universe: u32, meter: &mut BuildMeter) -> Option<NfaLayer> {
    let mut b = NfaBuilder::new("no sites", universe, meter);
    let start = b.add_state(false).ok()?;
    b.set_start(start);
    Some(b.finish())
}

/// Builds the marked screens of `spec` over the source `layers` and runs `f` on them, one word at a time.
pub fn with_query_screen<R>(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    f: impl FnOnce(&mut QueryScreen) -> R,
) -> R {
    with_query_screen_fault(layers, spec, caps, MarkFault::None, f)
}

/// [`with_query_screen`] that stops with the reason when `interrupt` fires between two construction operations or before a layer is reduced, so a request's cancel or deadline waits for one reduction at most.
pub fn with_query_screen_until<R>(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    interrupt: &Interrupt,
    f: impl FnOnce(&mut QueryScreen) -> R,
) -> Result<R, InterruptReason> {
    let base = QueryBase::new(layers, caps, interrupt)?;
    let marked = base.build_query(spec, interrupt)?;
    Ok(f(&mut QueryScreen::from_set(base.build_set(vec![marked]))))
}

/// [`with_query_screen`] with a planted defect.
#[doc(hidden)]
pub fn with_query_screen_fault<R>(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    fault: MarkFault,
    f: impl FnOnce(&mut QueryScreen) -> R,
) -> R {
    match query_screen_with(layers, None, None, spec, caps, fault, &Interrupt::never()) {
        Ok(marked) => f(&mut QueryScreen::of(layers, caps, marked)),
        Err(reason) => unreachable!("a build that is never interrupted stopped: {reason:?}"),
    }
}

/// The marked layers of `spec` over the source `layers`, ready to join a [`QuerySet`]; stops with the reason when `interrupt` fires.
pub fn build_marked_query(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    interrupt: &Interrupt,
) -> Result<MarkedQuery, InterruptReason> {
    query_screen_with(layers, None, None, spec, caps, MarkFault::None, interrupt)
}

fn query_screen_with(
    layers: &[NfaLayer],
    base: Option<&QueryBase<'_>>,
    extra_top: Option<&NfaLayer>,
    spec: &MarkSpec,
    caps: QueryCaps,
    fault: MarkFault,
    interrupt: &Interrupt,
) -> Result<MarkedQuery, InterruptReason> {
    let tag = |t: Tag| spec.tag_marks(t);
    let screen_caps = screen_caps_for(caps);
    let mut meter = BuildMeter::default_limits().with_interrupt(interrupt.clone());
    let mut marked: Vec<(usize, NfaLayer, Option<SitesRef<'_>>)> = Vec::new();
    let mut split_raw: Vec<(usize, Arc<Table>, usize, CachedTable)> = Vec::new();
    let mut refused = None;
    let mut has_skip = false;
    let mut marked_arcs_buf = Vec::new();
    let tag_hits = base
        .filter(|_| fault == MarkFault::None)
        .map(|b| b.tag_index.tag_candidates(spec, layers.len()));
    for (li, layer) in layers.iter().enumerate() {
        let changes = spec.changed_layers.contains(&li);
        if let (Some(base), Some(hits)) = (base, tag_hits.as_deref()) {
            let tag_hit = hits[li];
            let change_hit = changes && base.tag_index.has_changes[li];
            if !tag_hit && !change_hit {
                continue;
            }
            if tag_hit && !changes {
                if let Some(reason) = interrupt.why() {
                    return Err(reason);
                }
                let index = base.tag_index.mark_index(li, layer);
                index.collect_marked_arcs(&spec.tags, spec.any_nonhead, &mut marked_arcs_buf);
                if marked_arcs_buf.is_empty() {
                    continue;
                }
                let gid = base.plain_cache.layer_id(li);
                let reduced_base = base.plain_cache.base_layer(gid);
                let base_block = match reduced_base {
                    ReducedLayer::Quotient(q) => Some(q.block()),
                    ReducedLayer::Raw(_) => None,
                    ReducedLayer::Minimal(_) => None,
                };
                if !matches!(reduced_base, ReducedLayer::Minimal(_)) && !layer.has_edits {
                    if let Ok(copy1) =
                        base.table_cache
                            .get_base(gid, reduced_base, screen_caps.max_bytes, true)
                    {
                        if let Some(state_map) = copy1.state_map.as_deref() {
                            if let Ok(Some(copy0)) = Table::build_copy0(
                                layer,
                                index,
                                &marked_arcs_buf,
                                tag,
                                base_block,
                                state_map,
                                screen_caps.max_bytes,
                            ) {
                                split_raw.push((li, Arc::new(copy0), gid, copy1));
                                continue;
                            }
                        }
                    }
                }
                match index.build_marked_nfa(layer, &marked_arcs_buf, &mut meter) {
                    Ok(m) => marked.push((li, m, None)),
                    Err(stop) if stop.dim.is_interrupt() => {
                        return Err(interrupt.why().unwrap_or(InterruptReason::Cancelled))
                    }
                    Err(_) => refused = Some(QueryReason::Build),
                }
                continue;
            }
        }
        let mark = LayerMark { tag: &tag, changes };
        match layer.marked_with_fault(&mark, fault, &mut meter) {
            Ok(Some(m)) => {
                // A rule built without its environments fires only where its first site is; the marked copy reads only those inputs.
                let sites = if changes {
                    layer.sites().map(|sites| match fault {
                        MarkFault::EmptySites => SitesRef::Owned(
                            empty_layer(sites.universe(), &mut meter)
                                .expect("a planted sites fault must build: an unbuildable plant is a harness error"),
                        ),
                        MarkFault::OneSiteLess => SitesRef::Owned(
                            sites
                                .without_a_final_arc()
                                .expect("a planted sites fault must build: an unbuildable plant is a harness error"),
                        ),
                        _ => SitesRef::Borrowed(sites),
                    })
                } else {
                    None
                };
                has_skip |= changes;
                marked.push((li, m, sites));
            }
            Ok(None) => {}
            Err(stop) if stop.dim.is_interrupt() => {
                return Err(interrupt.why().unwrap_or(InterruptReason::Cancelled))
            }
            Err(_) => refused = Some(QueryReason::Build),
        }
    }
    let mut extra_marked: Option<NfaLayer> = None;
    if let Some(et) = extra_top {
        let should_check = base
            .filter(|_| fault == MarkFault::None)
            .is_none_or(|b| b.tag_index.extra_top_matches(spec));
        if should_check {
            let mark = LayerMark {
                tag: &tag,
                changes: false,
            };
            match et.marked_with_fault(&mark, fault, &mut meter) {
                Ok(Some(m)) => extra_marked = Some(m),
                Ok(None) => {}
                Err(stop) if stop.dim.is_interrupt() => {
                    return Err(interrupt.why().unwrap_or(InterruptReason::Cancelled))
                }
                Err(_) => refused = Some(QueryReason::Build),
            }
        }
    }
    if refused.is_some() {
        marked.clear();
        split_raw.clear();
        extra_marked = None;
    }
    if let Some(reason) = interrupt.why() {
        return Err(reason);
    }
    let carriers = marked.len() + split_raw.len() + usize::from(extra_marked.is_some());
    if carriers == 0 {
        return Ok(MarkedQuery {
            screen: None,
            refused,
            carriers: 0,
            has_skip: false,
        });
    }
    let pinned = pinned_layers(
        layers.len(),
        marked
            .iter()
            .filter(|_| fault != MarkFault::UnpinnedCarriers)
            .map(|(li, _, _)| *li)
            .chain(split_raw.iter().map(|(li, _, _, _)| *li))
            .chain(extra_marked.as_ref().map(|_| 0)),
    );
    let need_extra_plain = !marked.is_empty() || !split_raw.is_empty();
    let own_refs: Vec<&NfaLayer> = marked
        .iter()
        .flat_map(|(_, m, sites)| std::iter::once(m).chain(sites.as_ref().map(SitesRef::as_layer)))
        .chain(extra_marked.as_ref())
        .collect();
    let reduced = ScreenLayers::build_per_layer_refs(&own_refs, caps.reduce);
    let extra_marked_ref = extra_marked.as_ref().map(|_| {
        reduced
            .refs()
            .last()
            .copied()
            .expect("reduced extra_marked layer present")
    });
    let marked_refs_len = reduced.refs().len() - usize::from(extra_marked.is_some());
    let screen = if let Some(base) = base {
        let plain = base.plain_cache.compose_pinned(&pinned, interrupt)?;
        let carrier_layers = build_carrier_layers(
            &marked,
            fault,
            |li| plain.position(li),
            reduced.refs()[..marked_refs_len].to_vec(),
        );
        let split_carriers: Vec<SplitCarrier> = split_raw
            .into_iter()
            .map(|(li, copy0, copy1_gid, copy1)| SplitCarrier {
                layer: plain.position(li),
                copy0,
                copy1_gid,
                copy1,
            })
            .collect();
        let extra_top_table = if need_extra_plain {
            base.extra_top_table
                .as_ref()
                .map(|res| res.as_ref().map_err(|r| *r))
        } else {
            None
        };
        Screen::from_cached_with_extra(
            &plain.ids,
            &plain.refs(),
            &carrier_layers,
            &split_carriers,
            extra_top_table,
            extra_marked_ref,
            plain.source_layers(),
            &base.table_cache,
            screen_caps,
        )
    } else {
        debug_assert!(extra_top.is_none(), "extra_top queries require QueryBase");
        debug_assert!(split_raw.is_empty(), "split carriers require QueryBase");
        let plain = ScreenLayers::build_pinned(layers, caps.reduce, &pinned);
        let carrier_layers =
            build_carrier_layers(&marked, fault, |li| plain.position(li), reduced.refs());
        Screen::with_carriers(&plain.refs(), &carrier_layers, screen_caps)
            .with_source_layers(plain.source_layers())
    };
    Ok(MarkedQuery {
        screen: Some(screen),
        refused,
        carriers,
        has_skip,
    })
}

fn build_carrier_layers<'r>(
    marked: &[(usize, NfaLayer, Option<SitesRef<'_>>)],
    fault: MarkFault,
    position: impl Fn(usize) -> usize,
    reduced_refs: Vec<&'r dyn crate::layer::Layer>,
) -> Vec<CarrierLayers<'r>> {
    let mut rest = reduced_refs.into_iter();
    marked
        .iter()
        .map(|(li, _, sites)| CarrierLayers {
            layer: match fault {
                MarkFault::SourceCarrierIndex => *li,
                _ => position(*li),
            },
            marked: rest.next().expect("one reduced layer per marked layer"),
            sites: sites
                .as_ref()
                .map(|_| rest.next().expect("one reduced layer per sites layer")),
        })
        .collect()
}

#[cfg(test)]
mod tests;

mod set;
pub use set::{QueryScreen, QuerySet};
