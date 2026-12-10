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
//!
//! A phonological layer also gets a skip track: the same paths read as the identity. A word is then
//! marked when its rule layer could have fired on it, whether it fired or not. Editing or deleting a
//! rule changes the derivations that fired it (firing pairs) and the ones whose old or new rule would
//! fire (skip images), so the Baseline and after runs together cover every changed word (#728).

use super::{Input, NfaBuilder, NfaLayer, Output, StateId, TableArc, Tag, Token, TokenSet};
use crate::budget::{BuildMeter, BuildRefused};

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
    /// A phonological layer keeps only its firing pairs, not the skip track.
    NoSkipTrack,
    /// A phonological layer's sites layer accepts nothing, so its marked copy reads no input.
    EmptySites,
    /// A phonological layer's sites layer loses one arc into a final state, so some sites are missed.
    OneSiteLess,
    /// A carrier is handed to the screen at its source index, not its index in the composed stack.
    SourceCarrierIndex,
    /// Carrier layers may join a composed run.
    UnpinnedCarriers,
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
        self.build_marked(mark, fault, false, meter)
    }

    /// The identity on the inputs of the paths that cross a changing arc, or `None` when no arc changes: the strings this layer could fire on.
    pub fn firing_inputs(&self, meter: &mut BuildMeter) -> Result<Option<NfaLayer>, BuildRefused> {
        let mark = LayerMark {
            tag: &|_| false,
            changes: true,
        };
        self.build_marked(&mark, MarkFault::None, true, meter)
    }

    fn build_marked(
        &self,
        mark: &LayerMark<'_>,
        fault: MarkFault,
        only_skip: bool,
        meter: &mut BuildMeter,
    ) -> Result<Option<NfaLayer>, BuildRefused> {
        let any = self
            .arcs
            .iter()
            .any(|a| self.cut_arc(a, mark).iter().any(|c| c.marked));
        if !any {
            return Ok(None);
        }
        let n = self.states.len() as StateId;
        // Track 0 fires, track 1 (phonological layers) skips; copy `c` of track `t` starts at `(2 * t + c) * n`.
        let skip = mark.changes && fault != MarkFault::NoSkipTrack && !only_skip;
        let tracks: u32 = if skip { 2 } else { 1 };
        let mut b = NfaBuilder::new("marked", self.universe, meter);
        for _ in 0..tracks {
            for copy in 0..2 {
                for st in &self.states {
                    b.add_state(st.is_final && (copy == 1 || fault == MarkFault::FinalCopy0))?;
                }
            }
        }
        if skip {
            let start = b.add_state(false)?;
            b.set_start(start);
            for t in 0..tracks {
                b.add_arc(
                    start,
                    Input::Eps,
                    Output::Eps,
                    2 * t * n + self.start,
                    &[],
                    0,
                    0,
                )?;
            }
        } else {
            b.set_start(self.start);
        }
        for set in &self.sets {
            b.add_set(set.clone())?;
        }
        for image in &self.images {
            b.add_image(image.clone())?;
        }
        for t in 0..tracks {
            let base = 2 * t * n;
            for s in 0..n {
                for ai in self.arc_indices(s) {
                    let a = &self.arcs[ai as usize];
                    for cut in self.cut_arc(a, mark) {
                        let input = match cut.members {
                            Some(set) => Input::Class(b.add_set(set)?),
                            None => cut.input,
                        };
                        let output = match (t, input) {
                            (0, _) if !only_skip => a.output,
                            (_, Input::Eps) => Output::Eps,
                            _ => Output::Same,
                        };
                        let dropped = cut.marked && fault == MarkFault::DroppedMarkedArc;
                        let (from, to) = match (cut.marked, fault) {
                            (true, MarkFault::MarkedOnWrongCopy) => (base + n + s, base + n + a.to),
                            (true, _) => (base + s, base + n + a.to),
                            (false, _) => (base + s, base + a.to),
                        };
                        if !dropped {
                            b.add_arc(from, input, output, to, &[], a.weight, a.edits)?;
                            b.add_arc(
                                base + n + s,
                                input,
                                output,
                                base + n + a.to,
                                &[],
                                a.weight,
                                a.edits,
                            )?;
                        }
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

    fn changes_at(&self, a: &TableArc, t: Token) -> bool {
        self.output_for(a, t) != Some(t)
    }

    fn cut_arc(&self, a: &TableArc, mark: &LayerMark<'_>) -> Vec<Cut> {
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
            Input::Eps => whole(a.output != Output::Eps),
            Input::Tok(t) => whole(self.changes_at(a, t)),
            Input::Class(c) => {
                let set = &self.sets[c as usize];
                let mut changed = TokenSet::new(self.universe);
                let mut same = TokenSet::new(self.universe);
                for t in set.iter() {
                    if self.changes_at(a, t) {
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
