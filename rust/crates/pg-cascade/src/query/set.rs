//! Many queries over one layer stack, answered one word at a time off one plain chain (#1078).
//!
//! The plain pre-image chain of a word does not depend on the query, so [`QuerySet::answer`] builds it once and each
//! query adds only its marked automaton. The chain is dropped when the word is done: nothing survives past a word.

use super::{MarkedQuery, QueryAnswer, QueryCaps, QueryReason};
use crate::layer::{NfaLayer, ScreenLayers, Token};
use crate::screen::trace::UTrace;
use crate::screen::{Screen, ScreenStats};

/// The queries of one layer stack and the plain screen that builds each word's chain.
pub struct QuerySet {
    plain: Option<Screen>,
    members: Vec<MarkedQuery>,
    /// How far down the plain chain any query reads.
    depth: usize,
}

impl QuerySet {
    /// The queries `members`, built over `layers`. The chain is only built when some query has a carrier.
    pub fn new(layers: &[NfaLayer], caps: QueryCaps, members: Vec<MarkedQuery>) -> QuerySet {
        let depth = members
            .iter()
            .filter_map(MarkedQuery::trace_depth)
            .min()
            .unwrap_or(0);
        let plain = members.iter().any(MarkedQuery::needs_trace).then(|| {
            let mut screen_caps = caps.screen;
            screen_caps.max_bytes = screen_caps.max_bytes.min(caps.total_table_bytes);
            let built = ScreenLayers::build_per_layer(layers, caps.reduce);
            Screen::new(&built.refs(), screen_caps)
        });
        QuerySet {
            plain,
            members,
            depth,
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

    /// Accounted bytes of every query's tables and of the plain screen's.
    pub fn table_bytes(&self) -> u64 {
        self.members
            .iter()
            .map(MarkedQuery::table_bytes)
            .sum::<u64>()
            + self.plain.as_ref().map_or(0, |p| p.stats().table_bytes)
    }

    /// The counters of the plain chain, over every word.
    pub fn plain_stats(&self) -> ScreenStats {
        self.plain.as_ref().map(Screen::stats).unwrap_or_default()
    }

    /// Each wanted query's answer for `word`; the others stay `None`. The word's plain chain is built once, for the
    /// queries that need it, and dropped on return.
    pub fn answer(
        &mut self,
        word: &[Token],
        wanted: impl Fn(usize) -> bool,
    ) -> Vec<Option<QueryAnswer>> {
        let need = self
            .members
            .iter()
            .enumerate()
            .any(|(i, m)| wanted(i) && m.needs_trace());
        let trace = match (&mut self.plain, need) {
            (Some(plain), true) => Some(plain.trace(word, self.depth)),
            _ => None,
        };
        let empty = UTrace::unused();
        self.members
            .iter_mut()
            .enumerate()
            .map(|(i, m)| {
                wanted(i).then(|| match &trace {
                    Some(t) => m.answer(word, t),
                    None => m.answer(word, &empty),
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
