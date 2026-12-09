//! "May a derivation of this word use X?" answered by the marked screen (see [`super::layer::mark`]).
//!
//! A query names the tags whose arcs count and the layers in which a changed token counts. Each
//! layer that has such an arc is replaced, in a copy of the screen's layer stack, by its marked
//! copy; the stack is reduced and run through the ordinary backward [`Screen`]. `Maybe` means some
//! accepting path crosses a marked arc; `No` means none does, so no derivation of the word uses
//! any member of the query. One screen per carrier layer, so memory grows with the number of
//! queries held at once: hold one at a time.
//!
//! A phonological query marks a word when some accepting path has a site where the rule's layer can
//! fire, whether the path fired it or skipped it (the layer's skip track, see [`super::layer::mark`]):
//! an edit or deletion changes the derivations that fired the old rule and the ones the new rule fires
//! on. A rule the net builds without its environments reads only the inputs where its first site is. Its `no` assumes that where HC fires the rule at a spelled form, the layer can fire there too (#728).

use rustc_hash::FxHashSet;

use super::budget::{BuildMeter, Interrupt, InterruptReason};
use super::layer::{
    Layer, LayerMark, LayerPool, MarkFault, NfaBuilder, NfaLayer, ReduceCaps, Tag, TagKind, Token,
};
use super::screen::{Screen, ScreenCaps, ScreenReason, ScreenStats, Screened};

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
    /// More layers carry the query than [`MAX_CARRIERS`] allows.
    Carriers,
}

impl QueryReason {
    pub fn code(self) -> &'static str {
        match self {
            QueryReason::Screen(r) => r.code(),
            QueryReason::Build => "budget.query-build",
            QueryReason::Carriers => "budget.query-carriers",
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

/// Most layers one query may mark; more answers `undecided` (`budget.query-carriers`).
pub const MAX_CARRIERS: usize = 16;

/// Accounted table bytes one query may hold across all its carrier screens.
pub const TOTAL_TABLE_BYTES: u64 = 1 << 30;

/// Bounds on building and running one query. Each carrier screen gets the smaller of
/// `screen.max_bytes` and `total_table_bytes` divided by the carrier count, so a query's tables
/// stay within `total_table_bytes`; its reduced stacks are at most [`MAX_CARRIERS`] copies of the cascade.
#[derive(Clone, Copy, Debug)]
pub struct QueryCaps {
    pub reduce: ReduceCaps,
    pub screen: ScreenCaps,
    pub total_table_bytes: u64,
    /// Most layers one query may mark; more refuses the query with [`QueryReason::Carriers`].
    pub max_carriers: usize,
}

impl Default for QueryCaps {
    fn default() -> Self {
        QueryCaps {
            reduce: ReduceCaps::default(),
            screen: ScreenCaps::default(),
            total_table_bytes: TOTAL_TABLE_BYTES,
            max_carriers: MAX_CARRIERS,
        }
    }
}

/// The running screens of one query.
pub struct QueryScreen {
    screens: Vec<Screen>,
    refused: Option<QueryReason>,
}

impl QueryScreen {
    /// Does some derivation of the word use a member? Any screen answering `Maybe` wins, then any `Undecided`.
    pub fn answer(&mut self, word: &[Token]) -> QueryAnswer {
        if let Some(reason) = self.refused {
            return QueryAnswer::Undecided(reason);
        }
        let mut undecided = None;
        for screen in &mut self.screens {
            match screen.screen(word) {
                Screened::Yes => return QueryAnswer::Maybe,
                Screened::No => {}
                Screened::Undecided(r) => undecided = Some(r),
            }
        }
        match undecided {
            Some(r) => QueryAnswer::Undecided(QueryReason::Screen(r)),
            None => QueryAnswer::No,
        }
    }

    /// The summed table counters of this query's screens.
    pub fn stats(&self) -> ScreenStats {
        let mut sum = ScreenStats::default();
        for s in &self.screens {
            let t = s.stats();
            sum.table_bytes += t.table_bytes;
            sum.preimages += t.preimages;
            sum.cycle_skips += t.cycle_skips;
            sum.peak_states = sum.peak_states.max(t.peak_states);
            sum.steps += t.steps;
        }
        sum
    }

    /// Why the whole query is refused: its marked layers did not build, or more layers carry it than the cap allows. Every word is then `Undecided` with this reason.
    pub fn refusal(&self) -> Option<QueryReason> {
        self.refused
    }

    /// How many layers carry the query; zero means no derivation can use it.
    pub fn carriers(&self) -> usize {
        self.screens.len()
    }
}

/// A layer that accepts nothing.
fn empty_layer(universe: u32, meter: &mut BuildMeter) -> Option<NfaLayer> {
    let mut b = NfaBuilder::new("no sites", universe, meter);
    let start = b.add_state(false).ok()?;
    b.set_start(start);
    Some(b.finish())
}

/// Builds the marked screens of `spec` over the source `layers` and runs `f` on them.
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
    build_query_screen(layers, spec, caps, MarkFault::None, interrupt, f)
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
    match build_query_screen(layers, spec, caps, fault, &Interrupt::never(), f) {
        Ok(result) => result,
        Err(reason) => unreachable!("a build that is never interrupted stopped: {reason:?}"),
    }
}

fn build_query_screen<R>(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    fault: MarkFault,
    interrupt: &Interrupt,
    f: impl FnOnce(&mut QueryScreen) -> R,
) -> Result<R, InterruptReason> {
    let tag = |t: Tag| spec.tag_marks(t);
    let mut meter = BuildMeter::default_limits().with_interrupt(interrupt.clone());
    let mut marked: Vec<(usize, NfaLayer)> = Vec::new();
    let mut refused = None;
    for (li, layer) in layers.iter().enumerate() {
        let mark = LayerMark {
            tag: &tag,
            changes: spec.changed_layers.contains(&li),
        };
        match layer.marked_with_fault(&mark, fault, &mut meter) {
            Ok(Some(m)) => marked.push((li, m)),
            Ok(None) => {}
            Err(stop) if stop.dim.is_interrupt() => {
                return Err(interrupt.why().unwrap_or(InterruptReason::Cancelled))
            }
            Err(_) => refused = Some(QueryReason::Build),
        }
    }
    if marked.len() > caps.max_carriers && refused.is_none() {
        refused = Some(QueryReason::Carriers);
    }
    if refused.is_some() {
        marked.clear();
    }
    let mut screen_caps = caps.screen;
    if !marked.is_empty() {
        screen_caps.max_bytes = screen_caps
            .max_bytes
            .min(caps.total_table_bytes / marked.len() as u64);
    }
    // A rule built without its environments fires only where its first site is; the marked copy reads only those inputs.
    let sites: Vec<Option<NfaLayer>> = marked
        .iter()
        .map(|(li, _)| {
            if !spec.changed_layers.contains(li) {
                return None;
            }
            let sites = layers[*li].sites()?;
            let sites = match fault {
                MarkFault::EmptySites => empty_layer(sites.universe(), &mut meter),
                MarkFault::OneSiteLess => sites.without_a_final_arc(),
                _ => Some(sites.clone()),
            };
            Some(sites.expect(
                "a planted sites fault must build: an unbuildable plant is a harness error",
            ))
        })
        .collect();
    // Each distinct layer is reduced once for the whole query: a carrier's stack shares every unmarked layer.
    let mut pool = LayerPool::new(caps.reduce);
    let mut base: Vec<Option<usize>> = vec![None; layers.len()];
    let mut orders: Vec<Vec<usize>> = Vec::with_capacity(marked.len());
    for ((li, m), site) in marked.iter().zip(&sites) {
        let mut order: Vec<usize> = Vec::with_capacity(layers.len() + 1);
        for j in 0..layers.len() {
            if let Some(reason) = interrupt.why() {
                return Err(reason);
            }
            order.push(match (j == *li, base[j]) {
                (true, _) => pool.intern(m),
                (false, Some(id)) => id,
                (false, None) => {
                    let id = pool.intern(&layers[j]);
                    base[j] = Some(id);
                    id
                }
            });
        }
        if let Some(site) = site {
            order.insert(*li, pool.intern(site));
        }
        orders.push(order);
    }
    let stacks: Vec<Vec<&dyn Layer>> = orders
        .iter()
        .map(|o| o.iter().map(|&i| pool.layer(i) as &dyn Layer).collect())
        .collect();
    let screens: Vec<Screen> = stacks.iter().map(|s| Screen::new(s, screen_caps)).collect();
    let mut qs = QueryScreen { screens, refused };
    Ok(f(&mut qs))
}

#[cfg(test)]
mod tests;
