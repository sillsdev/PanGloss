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
//! A tag-only mark (no `changes`, so no skip track) keeps only the states of the two copies that lie
//! on an accepting path, so marking a few roots of a large trie costs their paths and not two copies
//! of the trie; the language is the same.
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
    /// A phonological layer's skip track reads the arc's output (`id(range N)`) instead of its input (`id(dom N)`).
    OutputSideSkip,
    /// A phonological layer's wrapped start omits the epsilon arc into the skip track.
    SkipNotFromStart,
    /// A phonological layer's sites layer accepts nothing, so its marked copy reads no input.
    EmptySites,
    /// A phonological layer's sites layer loses one arc into a final state, so some sites are missed.
    OneSiteLess,
    /// A carrier is handed to the screen at its source index, not its index in the composed stack.
    SourceCarrierIndex,
    /// Carrier layers may join a composed run.
    UnpinnedCarriers,
    /// Not a defect: the whole two-copy graph, the reference the trimmed build is compared against.
    Untrimmed,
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
        let trim = !mark.changes && fault != MarkFault::Untrimmed;
        let keep = trim.then(|| self.useful_marked_states(mark, fault));
        // The id each node of the marked graph gets, `None` when the node is on no accepting path.
        let mut ids: Vec<Option<StateId>> = Vec::with_capacity((2 * tracks * n) as usize);
        let mut b = NfaBuilder::new("marked", self.universe, meter);
        for _ in 0..tracks {
            for copy in 0..2 {
                for st in &self.states {
                    let node = ids.len();
                    ids.push(if keep.as_ref().is_none_or(|k| k[node]) {
                        Some(b.add_state(
                            st.is_final && (copy == 1 || fault == MarkFault::FinalCopy0),
                        )?)
                    } else {
                        None
                    });
                }
            }
        }
        if skip {
            let start = b.add_state(false)?;
            b.set_start(start);
            for t in 0..tracks {
                if t == 1 && fault == MarkFault::SkipNotFromStart {
                    continue;
                }
                b.add_arc(
                    start,
                    Input::Eps,
                    Output::Eps,
                    ids[(2 * t * n + self.start) as usize].expect("skip tracks are never trimmed"),
                    &[],
                    0,
                    0,
                )?;
            }
        } else {
            b.set_start(ids[self.start as usize].expect("the start state is always kept"));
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
                        let skip_range = t == 1 && fault == MarkFault::OutputSideSkip;
                        let (input, output) = if skip_range {
                            // Faulty skip track: id(range N) instead of id(dom N).
                            match a.output {
                                Output::Eps => (Input::Eps, Output::Eps),
                                Output::Tok(y) => (Input::Tok(y), Output::Same),
                                Output::Same => {
                                    let inp = match cut.members {
                                        Some(set) => Input::Class(b.add_set(set)?),
                                        None => cut.input,
                                    };
                                    (inp, Output::Same)
                                }
                                Output::Image(i) => {
                                    let members = match (&cut.members, cut.input) {
                                        (Some(set), _) => set,
                                        (None, Input::Class(c)) => &self.sets[c as usize],
                                        (None, _) => {
                                            unreachable!("image output requires class input")
                                        }
                                    };
                                    let mut range = TokenSet::new(self.universe);
                                    for tok in members.iter() {
                                        let img = self.images[i as usize][tok as usize];
                                        if img != super::NO_IMAGE {
                                            range.insert(img);
                                        }
                                    }
                                    if range.iter().next().is_none() {
                                        continue;
                                    }
                                    (Input::Class(b.add_set(range)?), Output::Same)
                                }
                            }
                        } else {
                            let inp = match cut.members {
                                Some(set) => Input::Class(b.add_set(set)?),
                                None => cut.input,
                            };
                            let out = match (t, inp) {
                                (0, _) if !only_skip => a.output,
                                (_, Input::Eps) => Output::Eps,
                                _ => Output::Same,
                            };
                            (inp, out)
                        };
                        let dropped = cut.marked && fault == MarkFault::DroppedMarkedArc;
                        let (from, to) = match (cut.marked, fault) {
                            (true, MarkFault::MarkedOnWrongCopy) => (base + n + s, base + n + a.to),
                            (true, _) => (base + s, base + n + a.to),
                            (false, _) => (base + s, base + a.to),
                        };
                        if !dropped {
                            for (from, to) in [(from, to), (base + n + s, base + n + a.to)] {
                                let (Some(from), Some(to)) = (ids[from as usize], ids[to as usize])
                                else {
                                    continue;
                                };
                                b.add_arc(from, input, output, to, &[], a.weight, a.edits)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(Some(b.finish()))
    }

    /// Per node of the two-copy graph (copy 1 at `n + s`), whether it is on a path from the start to a final; the start is always kept.
    fn useful_marked_states(&self, mark: &LayerMark<'_>, fault: MarkFault) -> Vec<bool> {
        let n = self.states.len();
        let mut next: Vec<Vec<u32>> = vec![Vec::new(); 2 * n];
        let mut prev: Vec<Vec<u32>> = vec![Vec::new(); 2 * n];
        for s in 0..n {
            for ai in self.arc_indices(s as StateId) {
                let a = &self.arcs[ai as usize];
                let to = a.to as usize;
                for cut in self.cut_arc(a, mark) {
                    let (from, to) = match (cut.marked, fault) {
                        (true, MarkFault::DroppedMarkedArc) => continue,
                        (true, MarkFault::MarkedOnWrongCopy) => (n + s, n + to),
                        (true, _) => (s, n + to),
                        (false, _) => (s, to),
                    };
                    for (from, to) in [(from, to), (n + s, n + a.to as usize)] {
                        next[from].push(to as u32);
                        prev[to].push(from as u32);
                    }
                }
            }
        }
        let closure = |seeds: Vec<usize>, edges: &[Vec<u32>]| {
            let mut seen = vec![false; 2 * n];
            let mut stack = seeds;
            for &s in &stack {
                seen[s] = true;
            }
            while let Some(s) = stack.pop() {
                for &t in &edges[s] {
                    if !std::mem::replace(&mut seen[t as usize], true) {
                        stack.push(t as usize);
                    }
                }
            }
            seen
        };
        let start = self.start as usize;
        let finals: Vec<usize> = (0..2 * n)
            .filter(|&x| self.states[x % n].is_final && (x >= n || fault == MarkFault::FinalCopy0))
            .collect();
        let forward = closure(vec![start], &next);
        let backward = closure(finals, &prev);
        let mut keep: Vec<bool> = forward
            .iter()
            .zip(&backward)
            .map(|(&f, &b)| f && b)
            .collect();
        keep[start] = true;
        keep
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer::{ReduceCaps, ReducedLayer};

    /// A `Lex`-shaped trie over `0..universe`, `roots[i]` tagged `Tag::root(i)`.
    fn lex(universe: u32, roots: &[Vec<Token>]) -> NfaLayer {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("Lex", universe, &mut meter);
        let start = b.add_state(false).unwrap();
        b.set_start(start);
        let end = b.add_state(true).unwrap();
        let mut children = std::collections::HashMap::new();
        for (i, root) in roots.iter().enumerate() {
            let mut at = start;
            for &t in root {
                at = *children.entry((at, t)).or_insert_with(|| {
                    let next = b.add_state(false).unwrap();
                    b.add_arc(at, Input::Eps, Output::Tok(t), next, &[], 0, 0)
                        .unwrap();
                    next
                });
            }
            let tags = [Tag::root(i as u32)];
            b.add_arc(at, Input::Eps, Output::Eps, end, &tags, 0, 0)
                .unwrap();
        }
        b.finish()
    }

    fn marked(layer: &NfaLayer, roots: &[u32], fault: MarkFault) -> Option<NfaLayer> {
        let tag = |t: Tag| roots.iter().any(|&r| Tag::root(r) == t);
        let mark = LayerMark {
            tag: &tag,
            changes: false,
        };
        layer
            .marked_with_fault(&mark, fault, &mut BuildMeter::default_limits())
            .unwrap()
    }

    fn reduced(layer: &NfaLayer) -> String {
        match layer.reduced(ReduceCaps::default()) {
            ReducedLayer::Minimal(t) => format!("{t:?}"),
            other => panic!("a small layer minimises, got {:?}", other.reduction()),
        }
    }

    /// The trimmed and the whole marked layer reduce to the same minimal table.
    fn assert_same(layer: &NfaLayer, roots: &[u32]) -> (usize, usize) {
        let slice = marked(layer, roots, MarkFault::None).expect("a marked arc");
        let whole = marked(layer, roots, MarkFault::Untrimmed).expect("a marked arc");
        assert_eq!(reduced(&slice), reduced(&whole), "roots {roots:?}");
        (slice.state_count(), whole.state_count())
    }

    #[test]
    fn a_sliced_lex_reduces_as_the_whole_marked_copy_does() {
        // shared prefixes, a root that is a prefix of another, an empty root and a homograph
        let roots = vec![
            vec![0, 1, 2],
            vec![0, 1, 3],
            vec![0, 1],
            vec![2],
            vec![],
            vec![0, 1, 2],
        ];
        let layer = lex(4, &roots);
        for chosen in 1u32..1 << roots.len() {
            let set: Vec<u32> = (0..roots.len() as u32)
                .filter(|i| chosen >> i & 1 == 1)
                .collect();
            let (slice, whole) = assert_same(&layer, &set);
            assert!(slice < whole, "{set:?}: {slice} of {whole}");
        }
        assert!(marked(&layer, &[99], MarkFault::None).is_none());
    }

    #[test]
    fn a_marked_arc_on_no_accepting_path_leaves_an_empty_language() {
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("dead", 2, &mut meter);
        let start = b.add_state(true).unwrap();
        b.set_start(start);
        let dead = b.add_state(false).unwrap();
        b.add_arc(
            start,
            Input::Eps,
            Output::Tok(0),
            dead,
            &[Tag::root(0)],
            0,
            0,
        )
        .unwrap();
        let layer = b.finish();
        let (slice, _) = assert_same(&layer, &[0]);
        assert_eq!(slice, 1);
    }

    #[test]
    fn a_random_cyclic_layer_reduces_the_same_trimmed_or_whole() {
        let mut rng = crate::tests::Rng(0x2112_7819);
        let (mut compared, mut smaller) = (0, 0);
        for _ in 0..400 {
            let states = 2 + rng.below(6) as u32;
            let mut meter = BuildMeter::default_limits();
            let mut b = NfaBuilder::new("random", 2, &mut meter);
            for _ in 0..states {
                b.add_state(rng.chance(30)).unwrap();
            }
            b.set_start(0);
            for _ in 0..rng.below(2 * u64::from(states)) {
                let input = if rng.chance(20) {
                    Input::Eps
                } else {
                    Input::Tok(rng.below(2) as u32)
                };
                let output = if rng.chance(20) {
                    Output::Eps
                } else {
                    Output::Tok(rng.below(2) as u32)
                };
                let tags = [Tag::root(0)];
                let tags: &[Tag] = if rng.chance(25) { &tags } else { &[] };
                let (from, to) = (rng.below(states.into()), rng.below(states.into()));
                b.add_arc(from as u32, input, output, to as u32, tags, 0, 0)
                    .unwrap();
            }
            let layer = b.finish();
            if marked(&layer, &[0], MarkFault::None).is_some() {
                let (slice, whole) = assert_same(&layer, &[0]);
                compared += 1;
                smaller += usize::from(slice < whole);
            }
        }
        assert!(compared > 150 && smaller > 100, "{compared} {smaller}");
    }

    #[test]
    fn marking_one_root_of_a_large_lexicon_keeps_only_its_path() {
        let roots: Vec<Vec<Token>> = (0..20_000u32)
            .map(|i| (0..5).map(|d| i / 8u32.pow(d) % 8).collect())
            .collect();
        let layer = lex(8, &roots);
        assert!(layer.state_count() > 20_000);
        let slice = marked(&layer, &[12_345], MarkFault::None).unwrap();
        // the five letters' path and its start in copy 0, the end in copy 1
        assert_eq!(slice.state_count(), 7);
    }
}
