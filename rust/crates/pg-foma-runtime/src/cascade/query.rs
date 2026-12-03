//! "May a derivation of this word use X?" answered by the marked screen (see [`super::layer::mark`]).
//!
//! A query names the tags whose arcs count and the layers in which a changed token counts. Each
//! layer that has such an arc is replaced, in a copy of the screen's layer stack, by its marked
//! copy; the stack is reduced and run through the ordinary memoised [`Screen`]. `Maybe` means some
//! accepting path crosses a marked arc; `No` means none does, so no derivation of the word uses
//! any member of the query. One screen per carrier layer, so memory grows with the number of
//! queries held at once: hold one at a time.
//!
//! A phonological `no` assumes each rule layer's tape equals HC's intermediate form at that rule; no
//! gate proves it per layer (#728).

use rustc_hash::FxHashSet;

use super::budget::BuildMeter;
use super::layer::{
    Layer, LayerMark, MarkFault, NfaLayer, ReduceCaps, ScreenLayers, Tag, TagKind, Token,
};
use super::screen::{Screen, ScreenCaps, ScreenReason, ScreenStats, Screened};

/// What a query counts as a use of its members.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkSpec {
    /// An arc carrying one of these tags counts.
    pub tags: FxHashSet<Tag>,
    /// An arc carrying any non-head tag counts.
    pub any_nonhead: bool,
    /// In these layers an arc whose output differs from its input counts.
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

/// Bounds on building and running one query.
#[derive(Clone, Copy, Debug, Default)]
pub struct QueryCaps {
    pub reduce: ReduceCaps,
    pub screen: ScreenCaps,
}

/// The running screens of one query.
pub struct QueryScreen<'a> {
    screens: Vec<Screen<'a>>,
    refused: Option<QueryReason>,
}

impl QueryScreen<'_> {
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
            sum.dstates += t.dstates;
            sum.tuples += t.tuples;
            sum.bytes += t.bytes;
            sum.flushes += t.flushes;
            sum.pruned_tuples += t.pruned_tuples;
        }
        sum
    }

    /// How many layers carry the query; zero means no derivation can use it.
    pub fn carriers(&self) -> usize {
        self.screens.len()
    }
}

/// Builds the marked screens of `spec` over the source `layers` and runs `f` on them.
pub fn with_query_screen<R>(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    f: impl FnOnce(&mut QueryScreen<'_>) -> R,
) -> R {
    with_query_screen_fault(layers, spec, caps, MarkFault::None, f)
}

/// [`with_query_screen`] with a planted defect.
#[doc(hidden)]
pub fn with_query_screen_fault<R>(
    layers: &[NfaLayer],
    spec: &MarkSpec,
    caps: QueryCaps,
    fault: MarkFault,
    f: impl FnOnce(&mut QueryScreen<'_>) -> R,
) -> R {
    let tag = |t: Tag| spec.tag_marks(t);
    let mut meter = BuildMeter::default_limits();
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
            Err(_) => refused = Some(QueryReason::Build),
        }
    }
    // Reduce each whole source stack: composition shortens it, so source indices do not apply.
    let sources: Vec<Vec<NfaLayer>> = marked
        .into_iter()
        .map(|(li, m)| {
            let mut stack = layers.to_vec();
            stack[li] = m;
            stack
        })
        .collect();
    let reduced: Vec<ScreenLayers<'_>> = sources
        .iter()
        .map(|stack| ScreenLayers::build(stack, caps.reduce))
        .collect();
    let stacks: Vec<Vec<&dyn Layer>> = reduced.iter().map(ScreenLayers::refs).collect();
    let screens: Vec<Screen<'_>> = stacks.iter().map(|s| Screen::new(s, caps.screen)).collect();
    let mut qs = QueryScreen { screens, refused };
    f(&mut qs)
}

#[cfg(test)]
mod tests;
