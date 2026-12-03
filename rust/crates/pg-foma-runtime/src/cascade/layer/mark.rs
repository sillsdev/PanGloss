//! The marked copy of a layer: "does some accepting path use a marked arc?" as a plain language.
//!
//! The layer is copied twice. A marked arc leaves copy 0 for copy 1, every other arc of copy 0
//! stays in copy 0, copy 1 repeats every arc, and only copy 1 is final. A word is accepted exactly
//! when it has an accepting path through the layer that crosses at least one marked arc, so the
//! marked layer, reduced and screened like any other, answers "may a derivation of this word use X".
//!
//! An arc is marked by a queried tag, or, in a phonological layer, by a non-identity pair: the
//! rule changed the word. A class arc is split into the members that change and the members that
//! do not, so a symbolic arc stays symbolic.

use super::{Input, NfaBuilder, NfaLayer, Output, StateId, TableArc, Tag, Token, TokenSet};
use crate::cascade::budget::{BuildMeter, BuildRefused};

/// What marks an arc of one layer.
pub struct LayerMark<'a> {
    /// An arc carrying a tag this accepts is marked.
    pub tag: &'a dyn Fn(Tag) -> bool,
    /// An arc whose output differs from its input is marked.
    pub changes: bool,
}

/// A planted defect for the mutation tests; [`MarkFault::None`] is the only value a build uses.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkFault {
    #[default]
    None,
    /// Copy 0 is final as well.
    FinalCopy0,
    /// A marked arc is dropped from copy 0.
    DroppedMarkedArc,
    /// A marked arc leaves copy 1, which nothing enters.
    MarkedOnWrongCopy,
    /// An identity pair counts as a change.
    IdentityIsChange,
}

/// One arc cut into the part that is marked and the part that is not.
struct Cut {
    input: Input,
    /// The members a split class arc keeps on this side.
    members: Option<TokenSet>,
    marked: bool,
}

impl NfaLayer {
    /// The two-copy marked layer, or `None` when no arc of this layer is marked.
    pub fn marked(
        &self,
        mark: &LayerMark<'_>,
        meter: &mut BuildMeter,
    ) -> Result<Option<NfaLayer>, BuildRefused> {
        self.marked_with_fault(mark, MarkFault::None, meter)
    }

    /// [`NfaLayer::marked`] with a planted defect.
    #[doc(hidden)]
    pub fn marked_with_fault(
        &self,
        mark: &LayerMark<'_>,
        fault: MarkFault,
        meter: &mut BuildMeter,
    ) -> Result<Option<NfaLayer>, BuildRefused> {
        let any = self
            .arcs
            .iter()
            .any(|a| self.cut_arc(a, mark, fault).iter().any(|c| c.marked));
        if !any {
            return Ok(None);
        }
        let n = self.states.len() as StateId;
        let mut b = NfaBuilder::new("marked", self.universe, meter);
        for copy in 0..2 {
            for st in &self.states {
                b.add_state(st.is_final && (copy == 1 || fault == MarkFault::FinalCopy0))?;
            }
        }
        b.set_start(self.start);
        for set in &self.sets {
            b.add_set(set.clone())?;
        }
        for image in &self.images {
            b.add_image(image.clone())?;
        }
        for s in 0..n {
            for ai in self.arc_indices(s) {
                let a = &self.arcs[ai as usize];
                for cut in self.cut_arc(a, mark, fault) {
                    let input = match cut.members {
                        Some(set) => Input::Class(b.add_set(set)?),
                        None => cut.input,
                    };
                    let dropped = cut.marked && fault == MarkFault::DroppedMarkedArc;
                    let (from, to) = match (cut.marked, fault) {
                        (true, MarkFault::MarkedOnWrongCopy) => (n + s, n + a.to),
                        (true, _) => (s, n + a.to),
                        (false, _) => (s, a.to),
                    };
                    if !dropped {
                        b.add_arc(from, input, a.output, to, &[], a.weight, a.edits)?;
                        b.add_arc(n + s, input, a.output, n + a.to, &[], a.weight, a.edits)?;
                    }
                }
            }
        }
        Ok(Some(b.finish()))
    }

    fn arc_indices(&self, s: StateId) -> Vec<u32> {
        let st = &self.states[s as usize];
        let mut v: Vec<u32> = st.eps.clone();
        v.extend(st.toks.iter().map(|&(_, i)| i));
        v.extend(st.classes.iter().copied());
        v
    }

    fn changes_at(&self, a: &TableArc, t: Token, fault: MarkFault) -> bool {
        fault == MarkFault::IdentityIsChange || self.output_for(a, t) != Some(t)
    }

    fn cut_arc(&self, a: &TableArc, mark: &LayerMark<'_>, fault: MarkFault) -> Vec<Cut> {
        let whole = |marked| {
            vec![Cut {
                input: a.input,
                members: None,
                marked,
            }]
        };
        if a.tags.iter().any(|&t| (mark.tag)(t)) {
            return whole(true);
        }
        if !mark.changes {
            return whole(false);
        }
        match a.input {
            Input::Eps => whole(a.output != Output::Eps || fault == MarkFault::IdentityIsChange),
            Input::Tok(t) => whole(self.changes_at(a, t, fault)),
            Input::Class(c) => {
                let set = &self.sets[c as usize];
                let mut changed = TokenSet::new(self.universe);
                let mut same = TokenSet::new(self.universe);
                for t in set.iter() {
                    if self.changes_at(a, t, fault) {
                        changed.insert(t);
                    } else {
                        same.insert(t);
                    }
                }
                let part = |members: TokenSet, marked| Cut {
                    input: a.input,
                    members: Some(members),
                    marked,
                };
                let has_changed = changed.iter().next().is_some();
                let has_same = same.iter().next().is_some();
                match (has_changed, has_same) {
                    (true, true) => vec![part(changed, true), part(same, false)],
                    (true, false) => whole(true),
                    _ => whole(false),
                }
            }
        }
    }
}
