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

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    Input, NfaBuilder, NfaLayer, Output, StateId, TableArc, Tag, TagKind, Token, TokenSet,
};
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

/// Zero-allocation stack result of cutting a single arc into one or two parts.
enum Cuts {
    One(Cut),
    Two(Cut, Cut),
}

impl Cuts {
    fn any_marked(&self) -> bool {
        match self {
            Cuts::One(c) => c.marked,
            Cuts::Two(a, b) => a.marked || b.marked,
        }
    }

    fn for_each(self, mut f: impl FnMut(Cut)) {
        match self {
            Cuts::One(c) => f(c),
            Cuts::Two(a, b) => {
                f(a);
                f(b);
            }
        }
    }
}

/// Arc indices carrying one exact tag in a [`LayerMarkIndex`].
enum ArcList {
    One(u32),
    Many(Vec<u32>),
}

impl ArcList {
    fn push(&mut self, ai: u32) {
        match self {
            ArcList::One(first) if *first == ai => {}
            ArcList::One(first) => {
                *self = ArcList::Many(vec![*first, ai]);
            }
            ArcList::Many(v) => {
                if v.last().copied() != Some(ai) {
                    v.push(ai);
                }
            }
        }
    }

    fn extend_into(&self, out: &mut Vec<u32>) {
        match self {
            ArcList::One(ai) => out.push(*ai),
            ArcList::Many(v) => out.extend_from_slice(v),
        }
    }
}

/// A set of source-layer state ids, sparse when small and dense when large.
pub(crate) enum StateSet {
    Empty,
    Sparse(FxHashSet<u32>),
    Dense(Vec<bool>),
}

impl StateSet {
    pub(crate) fn contains(&self, s: u32) -> bool {
        match self {
            StateSet::Empty => false,
            StateSet::Sparse(set) => set.contains(&s),
            StateSet::Dense(bits) => bits.get(s as usize).copied().unwrap_or(false),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        match self {
            StateSet::Empty => true,
            StateSet::Sparse(set) => set.is_empty(),
            StateSet::Dense(bits) => !bits.iter().any(|&b| b),
        }
    }

    fn insert(&mut self, s: u32, total_states: usize) -> bool {
        match self {
            StateSet::Empty => {
                let mut set = FxHashSet::default();
                set.insert(s);
                *self = StateSet::Sparse(set);
                true
            }
            StateSet::Sparse(set) => {
                let inserted = set.insert(s);
                if inserted && set.len().saturating_mul(16) >= total_states {
                    let mut bits = vec![false; total_states];
                    for &id in set.iter() {
                        bits[id as usize] = true;
                    }
                    *self = StateSet::Dense(bits);
                }
                inserted
            }
            StateSet::Dense(bits) => !std::mem::replace(&mut bits[s as usize], true),
        }
    }

    fn for_each(&self, mut f: impl FnMut(u32)) {
        match self {
            StateSet::Empty => {}
            StateSet::Sparse(set) => {
                for &s in set {
                    f(s);
                }
            }
            StateSet::Dense(bits) => {
                for (s, &b) in bits.iter().enumerate() {
                    if b {
                        f(s as u32);
                    }
                }
            }
        }
    }

    fn len_hint(&self) -> usize {
        match self {
            StateSet::Empty => 0,
            StateSet::Sparse(set) => set.len(),
            StateSet::Dense(bits) => bits.len(),
        }
    }
}

/// Fast membership predicate for a sorted slice of marked arc indices.
pub(crate) enum ArcSet<'a> {
    Slice(&'a [u32]),
    Dense(Vec<bool>),
}

impl<'a> ArcSet<'a> {
    pub(crate) fn from_sorted(marked: &'a [u32], total_arcs: usize) -> Self {
        if marked.len().saturating_mul(16) >= total_arcs && total_arcs > 0 {
            let mut bits = vec![false; total_arcs];
            for &ai in marked {
                bits[ai as usize] = true;
            }
            ArcSet::Dense(bits)
        } else {
            ArcSet::Slice(marked)
        }
    }

    #[inline]
    pub(crate) fn contains(&self, ai: u32) -> bool {
        match self {
            ArcSet::Slice(s) if s.len() <= 16 => s.contains(&ai),
            ArcSet::Slice(s) => s.binary_search(&ai).is_ok(),
            ArcSet::Dense(bits) => bits.get(ai as usize).copied().unwrap_or(false),
        }
    }
}

/// Per-layer reverse CSR, co-reachability, and tag-to-arc index for fast tag-only marking in a `QueryBase`.
pub(crate) struct LayerMarkIndex {
    coreach: Vec<bool>,
    rev_off: Vec<u32>,
    rev_from: Vec<u32>,
    rev_arc: Vec<u32>,
    arc_from: Vec<u32>,
    by_tag: FxHashMap<Tag, ArcList>,
    nonhead_arcs: Vec<u32>,
}

impl LayerMarkIndex {
    /// Builds the reverse CSR, co-reachability flags, and tag-to-arc index for `layer`.
    pub(crate) fn build(layer: &NfaLayer) -> Self {
        let n = layer.states.len();
        let m = layer.arcs.len();
        let mut rev_off = vec![0u32; n + 1];
        let mut arc_from = vec![0u32; m];
        for s in 0..n as StateId {
            layer.for_each_arc_index(s, |ai| {
                arc_from[ai as usize] = s;
                let to = layer.arcs[ai as usize].to as usize;
                rev_off[to + 1] += 1;
            });
        }
        for i in 0..n {
            rev_off[i + 1] += rev_off[i];
        }
        let mut cursor = rev_off.clone();
        let mut rev_from = vec![0u32; m];
        let mut rev_arc = vec![0u32; m];
        for (ai, a) in layer.arcs.iter().enumerate() {
            let to = a.to as usize;
            let pos = cursor[to] as usize;
            cursor[to] += 1;
            rev_from[pos] = arc_from[ai];
            rev_arc[pos] = ai as u32;
        }
        let mut coreach: Vec<bool> = layer.states.iter().map(|st| st.is_final).collect();
        let mut stack: Vec<u32> = (0..n as u32).filter(|&s| coreach[s as usize]).collect();
        while let Some(v) = stack.pop() {
            let lo = rev_off[v as usize] as usize;
            let hi = rev_off[v as usize + 1] as usize;
            for &u in &rev_from[lo..hi] {
                if !std::mem::replace(&mut coreach[u as usize], true) {
                    stack.push(u);
                }
            }
        }
        let mut by_tag: FxHashMap<Tag, ArcList> = FxHashMap::default();
        let mut nonhead_arcs = Vec::new();
        for (ai, a) in layer.arcs.iter().enumerate() {
            let mut has_nonhead = false;
            for &tag in a.tags.iter() {
                by_tag
                    .entry(tag)
                    .and_modify(|list| list.push(ai as u32))
                    .or_insert(ArcList::One(ai as u32));
                has_nonhead |= matches!(tag.kind(), Ok(TagKind::NonHead(_)));
            }
            if has_nonhead {
                nonhead_arcs.push(ai as u32);
            }
        }
        LayerMarkIndex {
            coreach,
            rev_off,
            rev_from,
            rev_arc,
            arc_from,
            by_tag,
            nonhead_arcs,
        }
    }

    pub(crate) fn coreach(&self) -> &[bool] {
        &self.coreach
    }

    /// Collects the sorted, deduplicated arc indices carrying any tag in `tags` (or any `NonHead` tag when `any_nonhead`).
    pub(crate) fn collect_marked_arcs(
        &self,
        tags: &FxHashSet<Tag>,
        any_nonhead: bool,
        out: &mut Vec<u32>,
    ) {
        out.clear();
        for &tag in tags {
            if let Some(list) = self.by_tag.get(&tag) {
                list.extend_into(out);
            }
        }
        if any_nonhead {
            out.extend_from_slice(&self.nonhead_arcs);
        }
        if out.len() > 1 {
            out.sort_unstable();
            out.dedup();
        }
    }

    /// Computes copy-0 states that are forward-reachable from `layer.start` via unmarked arcs
    /// AND backward-reachable via unmarked arcs from a marked arc whose target is co-reachable.
    pub(crate) fn compute_keep0(
        &self,
        layer: &NfaLayer,
        marked: &ArcSet<'_>,
        marked_arcs: &[u32],
    ) -> StateSet {
        let n = layer.states.len();
        let dense_seed = marked_arcs.len().saturating_mul(64) >= n;
        let mut coreach0 = if dense_seed {
            StateSet::Dense(vec![false; n])
        } else {
            StateSet::Empty
        };
        let mut stack = Vec::new();
        for &ai in marked_arcs {
            let to = layer.arcs[ai as usize].to as usize;
            if self.coreach[to] {
                let from = self.arc_from[ai as usize];
                if coreach0.insert(from, n) {
                    stack.push(from);
                }
            }
        }
        while let Some(v) = stack.pop() {
            let lo = self.rev_off[v as usize] as usize;
            let hi = self.rev_off[v as usize + 1] as usize;
            for idx in lo..hi {
                if marked.contains(self.rev_arc[idx]) {
                    continue;
                }
                let u = self.rev_from[idx];
                if coreach0.insert(u, n) {
                    stack.push(u);
                }
            }
        }
        if !coreach0.contains(layer.start) {
            return StateSet::Empty;
        }
        let mut keep0 = match &coreach0 {
            StateSet::Dense(_) => StateSet::Dense(vec![false; n]),
            _ => StateSet::Empty,
        };
        keep0.insert(layer.start, n);
        stack.push(layer.start);
        while let Some(u) = stack.pop() {
            layer.for_each_arc_index(u, |ai| {
                if marked.contains(ai) {
                    return;
                }
                let v = layer.arcs[ai as usize].to;
                if coreach0.contains(v) && keep0.insert(v, n) {
                    stack.push(v);
                }
            });
        }
        keep0
    }

    /// Builds the trimmed tag-only two-copy `NfaLayer` for `marked_arcs` without scanning dead parts of `layer`.
    pub(crate) fn build_marked_nfa(
        &self,
        layer: &NfaLayer,
        marked_arcs: &[u32],
        meter: &mut BuildMeter,
    ) -> Result<NfaLayer, BuildRefused> {
        let marked = ArcSet::from_sorted(marked_arcs, layer.arcs.len());
        let keep0 = self.compute_keep0(layer, &marked, marked_arcs);
        if keep0.is_empty() {
            let mut b = NfaBuilder::new("marked", layer.universe, meter);
            let start = b.add_state(false)?;
            b.set_start(start);
            return Ok(b.finish());
        }
        let n = layer.states.len();
        let mut keep1 = match &keep0 {
            StateSet::Dense(_) => StateSet::Dense(vec![false; n]),
            _ => StateSet::Empty,
        };
        let mut stack = Vec::new();
        for &ai in marked_arcs {
            let from = self.arc_from[ai as usize];
            let to = layer.arcs[ai as usize].to;
            if keep0.contains(from) && self.coreach[to as usize] && keep1.insert(to, n) {
                stack.push(to);
            }
        }
        while let Some(u) = stack.pop() {
            layer.for_each_arc_index(u, |ai| {
                let v = layer.arcs[ai as usize].to;
                if self.coreach[v as usize] && keep1.insert(v, n) {
                    stack.push(v);
                }
            });
        }
        emit_tag_only_nfa(layer, &marked, &keep0, &keep1, meter)
    }
}

/// Whether any arc in `layer.arcs` changes its input (matching `cut_arc`'s definition).
pub(crate) fn layer_has_changes(layer: &NfaLayer) -> bool {
    layer.arcs.iter().any(|a| match a.input {
        Input::Eps => a.output != Output::Eps,
        Input::Tok(t) => layer.output_for(a, t) != Some(t),
        Input::Class(c) => {
            if matches!(a.output, Output::Same) {
                false
            } else {
                layer.sets[c as usize]
                    .iter()
                    .any(|t| layer.output_for(a, t) != Some(t))
            }
        }
    })
}

/// Emits a trimmed tag-only two-copy `NfaLayer` keeping only `keep0`/`keep1` states and referenced sets/images.
fn emit_tag_only_nfa(
    layer: &NfaLayer,
    marked: &ArcSet<'_>,
    keep0: &StateSet,
    keep1: &StateSet,
    meter: &mut BuildMeter,
) -> Result<NfaLayer, BuildRefused> {
    enum IdMap {
        Sparse(FxHashMap<u32, StateId>),
        Dense(Vec<StateId>),
    }
    impl IdMap {
        fn get(&self, s: u32) -> Option<StateId> {
            match self {
                IdMap::Sparse(map) => map.get(&s).copied(),
                IdMap::Dense(v) => {
                    let id = v[s as usize];
                    (id != u32::MAX).then_some(id)
                }
            }
        }
        fn set(&mut self, s: u32, id: StateId) {
            match self {
                IdMap::Sparse(map) => {
                    map.insert(s, id);
                }
                IdMap::Dense(v) => {
                    v[s as usize] = id;
                }
            }
        }
    }
    let n = layer.states.len();
    let mut b = NfaBuilder::new("marked", layer.universe, meter);
    let mut ids0 = match keep0 {
        StateSet::Dense(_) => IdMap::Dense(vec![u32::MAX; n]),
        _ => IdMap::Sparse(FxHashMap::with_capacity_and_hasher(
            keep0.len_hint(),
            Default::default(),
        )),
    };
    let mut ids1 = match keep1 {
        StateSet::Dense(_) => IdMap::Dense(vec![u32::MAX; n]),
        _ => IdMap::Sparse(FxHashMap::with_capacity_and_hasher(
            keep1.len_hint(),
            Default::default(),
        )),
    };
    let mut copy0_states = Vec::with_capacity(keep0.len_hint().min(n));
    let mut copy1_states = Vec::with_capacity(keep1.len_hint().min(n));
    keep0.for_each(|s| copy0_states.push(s));
    keep1.for_each(|s| copy1_states.push(s));
    copy0_states.sort_unstable();
    copy1_states.sort_unstable();
    for &s in &copy0_states {
        ids0.set(s, b.add_state(false)?);
    }
    let start_id = match ids0.get(layer.start) {
        Some(id) => id,
        None => {
            let id = b.add_state(false)?;
            ids0.set(layer.start, id);
            id
        }
    };
    b.set_start(start_id);
    for &s in &copy1_states {
        ids1.set(s, b.add_state(layer.states[s as usize].is_final)?);
    }
    let mut set_map = vec![u32::MAX; layer.sets.len()];
    let mut image_map = vec![u32::MAX; layer.images.len()];
    let mut map_input_output = |input: Input,
                                output: Output,
                                b: &mut NfaBuilder<'_>|
     -> Result<(Input, Output), BuildRefused> {
        let inp = match input {
            Input::Class(c) => {
                let mapped = &mut set_map[c as usize];
                if *mapped == u32::MAX {
                    *mapped = b.add_set(layer.sets[c as usize].clone())?;
                }
                Input::Class(*mapped)
            }
            other => other,
        };
        let out = match output {
            Output::Image(i) => {
                let mapped = &mut image_map[i as usize];
                if *mapped == u32::MAX {
                    *mapped = b.add_image(layer.images[i as usize].clone())?;
                }
                Output::Image(*mapped)
            }
            other => other,
        };
        Ok((inp, out))
    };
    let mut err = None;
    for &s in &copy0_states {
        let from = ids0.get(s).expect("copy-0 state assigned");
        layer.for_each_arc_index(s, |ai| {
            if err.is_some() {
                return;
            }
            let a = &layer.arcs[ai as usize];
            let to = if marked.contains(ai) {
                ids1.get(a.to)
            } else {
                ids0.get(a.to)
            };
            let Some(to) = to else { return };
            match map_input_output(a.input, a.output, &mut b) {
                Ok((inp, out)) => {
                    if let Err(e) = b.add_arc_unique(from, inp, out, to, a.weight, a.edits) {
                        err = Some(e);
                    }
                }
                Err(e) => err = Some(e),
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
    }
    for &s in &copy1_states {
        let from = ids1.get(s).expect("copy-1 state assigned");
        layer.for_each_arc_index(s, |ai| {
            if err.is_some() {
                return;
            }
            let a = &layer.arcs[ai as usize];
            let Some(to) = ids1.get(a.to) else { return };
            match map_input_output(a.input, a.output, &mut b) {
                Ok((inp, out)) => {
                    if let Err(e) = b.add_arc_unique(from, inp, out, to, a.weight, a.edits) {
                        err = Some(e);
                    }
                }
                Err(e) => err = Some(e),
            }
        });
        if let Some(e) = err {
            return Err(e);
        }
    }
    Ok(b.finish())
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
        if !mark.changes && fault == MarkFault::None && !only_skip {
            return self.build_marked_tag_only(mark, meter);
        }
        let any = if !mark.changes {
            self.arcs
                .iter()
                .any(|a| a.tags.iter().any(|&t| (mark.tag)(t)))
        } else {
            self.arcs.iter().any(|a| self.cut_arc(a, mark).any_marked())
        };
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
        let mut build_err: Option<BuildRefused> = None;
        for t in 0..tracks {
            let base = 2 * t * n;
            for s in 0..n {
                self.for_each_arc_index(s, |ai| {
                    if build_err.is_some() {
                        return;
                    }
                    let a = &self.arcs[ai as usize];
                    self.cut_arc(a, mark).for_each(|cut| {
                        if build_err.is_some() {
                            return;
                        }
                        let skip_range = t == 1 && fault == MarkFault::OutputSideSkip;
                        let (input, output) = if skip_range {
                            // Faulty skip track: id(range N) instead of id(dom N).
                            match a.output {
                                Output::Eps => (Input::Eps, Output::Eps),
                                Output::Tok(y) => (Input::Tok(y), Output::Same),
                                Output::Same => {
                                    let inp = match cut.members {
                                        Some(set) => match b.add_set(set) {
                                            Ok(id) => Input::Class(id),
                                            Err(e) => {
                                                build_err = Some(e);
                                                return;
                                            }
                                        },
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
                                        return;
                                    }
                                    match b.add_set(range) {
                                        Ok(id) => (Input::Class(id), Output::Same),
                                        Err(e) => {
                                            build_err = Some(e);
                                            return;
                                        }
                                    }
                                }
                            }
                        } else {
                            let inp = match cut.members {
                                Some(set) => match b.add_set(set) {
                                    Ok(id) => Input::Class(id),
                                    Err(e) => {
                                        build_err = Some(e);
                                        return;
                                    }
                                },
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
                                if let Err(e) =
                                    b.add_arc(from, input, output, to, &[], a.weight, a.edits)
                                {
                                    build_err = Some(e);
                                    return;
                                }
                            }
                        }
                    });
                });
                if let Some(e) = build_err {
                    return Err(e);
                }
            }
        }
        Ok(Some(b.finish()))
    }

    /// Zero-churn fast path for normal tag-only marking (`!mark.changes`, `MarkFault::None`).
    fn build_marked_tag_only(
        &self,
        mark: &LayerMark<'_>,
        meter: &mut BuildMeter,
    ) -> Result<Option<NfaLayer>, BuildRefused> {
        let mut marked_arcs = Vec::new();
        for (ai, a) in self.arcs.iter().enumerate() {
            if a.tags.iter().any(|&t| (mark.tag)(t)) {
                marked_arcs.push(ai as u32);
            }
        }
        if marked_arcs.is_empty() {
            return Ok(None);
        }
        let n = self.states.len();
        let m = self.arcs.len();
        let marked = ArcSet::from_sorted(&marked_arcs, m);
        // Flat reverse CSR for co-reachability (copy 1) and copy-0 backward walk.
        let mut rev_off = vec![0u32; n + 1];
        let mut arc_from = vec![0u32; m];
        for s in 0..n as StateId {
            self.for_each_arc_index(s, |ai| {
                arc_from[ai as usize] = s;
                rev_off[self.arcs[ai as usize].to as usize + 1] += 1;
            });
        }
        for i in 0..n {
            rev_off[i + 1] += rev_off[i];
        }
        let mut cursor = rev_off.clone();
        let mut rev_from = vec![0u32; m];
        let mut rev_arc = vec![0u32; m];
        for (ai, a) in self.arcs.iter().enumerate() {
            let to = a.to as usize;
            let pos = cursor[to] as usize;
            cursor[to] += 1;
            rev_from[pos] = arc_from[ai];
            rev_arc[pos] = ai as u32;
        }
        let mut coreach: Vec<bool> = self.states.iter().map(|st| st.is_final).collect();
        let mut stack: Vec<u32> = (0..n as u32).filter(|&s| coreach[s as usize]).collect();
        while let Some(v) = stack.pop() {
            let lo = rev_off[v as usize] as usize;
            let hi = rev_off[v as usize + 1] as usize;
            for &u in &rev_from[lo..hi] {
                if !std::mem::replace(&mut coreach[u as usize], true) {
                    stack.push(u);
                }
            }
        }
        let mut coreach0 = StateSet::Empty;
        for &ai in &marked_arcs {
            if coreach[self.arcs[ai as usize].to as usize] {
                let from = arc_from[ai as usize];
                if coreach0.insert(from, n) {
                    stack.push(from);
                }
            }
        }
        while let Some(v) = stack.pop() {
            let lo = rev_off[v as usize] as usize;
            let hi = rev_off[v as usize + 1] as usize;
            for idx in lo..hi {
                if marked.contains(rev_arc[idx]) {
                    continue;
                }
                let u = rev_from[idx];
                if coreach0.insert(u, n) {
                    stack.push(u);
                }
            }
        }
        let mut keep0 = StateSet::Empty;
        if coreach0.contains(self.start) {
            keep0.insert(self.start, n);
            stack.push(self.start);
            while let Some(u) = stack.pop() {
                self.for_each_arc_index(u, |ai| {
                    if marked.contains(ai) {
                        return;
                    }
                    let v = self.arcs[ai as usize].to;
                    if coreach0.contains(v) && keep0.insert(v, n) {
                        stack.push(v);
                    }
                });
            }
        }
        let mut keep1 = StateSet::Empty;
        if !keep0.is_empty() {
            for &ai in &marked_arcs {
                let from = arc_from[ai as usize];
                let to = self.arcs[ai as usize].to;
                if keep0.contains(from) && coreach[to as usize] && keep1.insert(to, n) {
                    stack.push(to);
                }
            }
            while let Some(u) = stack.pop() {
                self.for_each_arc_index(u, |ai| {
                    let v = self.arcs[ai as usize].to;
                    if coreach[v as usize] && keep1.insert(v, n) {
                        stack.push(v);
                    }
                });
            }
        }
        emit_tag_only_nfa(self, &marked, &keep0, &keep1, meter).map(Some)
    }

    /// Per node of the two-copy graph (copy 1 at `n + s`), whether it is on a path from the start to a final; the start is always kept.
    fn useful_marked_states(&self, mark: &LayerMark<'_>, fault: MarkFault) -> Vec<bool> {
        let n = self.states.len();
        let total = 2 * n;
        // Flat CSR forward and backward adjacency for the faulted two-copy graph.
        let mut edges: Vec<(u32, u32)> = Vec::with_capacity(self.arcs.len() * 2);
        let mut next_off = vec![0u32; total + 1];
        let mut prev_off = vec![0u32; total + 1];
        for s in 0..n {
            self.for_each_arc_index(s as StateId, |ai| {
                let a = &self.arcs[ai as usize];
                let to = a.to as usize;
                let is_marked = a.tags.iter().any(|&t| (mark.tag)(t));
                let (from, to) = match (is_marked, fault) {
                    (true, MarkFault::DroppedMarkedArc) => {
                        let (f1, t1) = ((n + s) as u32, (n + to) as u32);
                        edges.push((f1, t1));
                        next_off[f1 as usize + 1] += 1;
                        prev_off[t1 as usize + 1] += 1;
                        return;
                    }
                    (true, MarkFault::MarkedOnWrongCopy) => (n + s, n + to),
                    (true, _) => (s, n + to),
                    (false, _) => (s, to),
                };
                for (f, t) in [
                    (from as u32, to as u32),
                    ((n + s) as u32, (n + a.to as usize) as u32),
                ] {
                    edges.push((f, t));
                    next_off[f as usize + 1] += 1;
                    prev_off[t as usize + 1] += 1;
                }
            });
        }
        for i in 0..total {
            next_off[i + 1] += next_off[i];
            prev_off[i + 1] += prev_off[i];
        }
        let mut next_cur = next_off.clone();
        let mut prev_cur = prev_off.clone();
        let mut next_to = vec![0u32; edges.len()];
        let mut prev_from = vec![0u32; edges.len()];
        for (f, t) in edges {
            let ni = next_cur[f as usize] as usize;
            next_cur[f as usize] += 1;
            next_to[ni] = t;
            let pi = prev_cur[t as usize] as usize;
            prev_cur[t as usize] += 1;
            prev_from[pi] = f;
        }
        let closure = |seeds: Vec<usize>, off: &[u32], adj: &[u32]| {
            let mut seen = vec![false; total];
            let mut stack = seeds;
            for &s in &stack {
                seen[s] = true;
            }
            while let Some(s) = stack.pop() {
                let lo = off[s] as usize;
                let hi = off[s + 1] as usize;
                for &t in &adj[lo..hi] {
                    if !std::mem::replace(&mut seen[t as usize], true) {
                        stack.push(t as usize);
                    }
                }
            }
            seen
        };
        let start = self.start as usize;
        let finals: Vec<usize> = (0..total)
            .filter(|&x| self.states[x % n].is_final && (x >= n || fault == MarkFault::FinalCopy0))
            .collect();
        let forward = closure(vec![start], &next_off, &next_to);
        let backward = closure(finals, &prev_off, &prev_from);
        let mut keep: Vec<bool> = forward
            .iter()
            .zip(&backward)
            .map(|(&f, &b)| f && b)
            .collect();
        keep[start] = true;
        keep
    }

    pub(crate) fn for_each_arc_index(&self, s: StateId, mut f: impl FnMut(u32)) {
        let st = &self.states[s as usize];
        for &ai in &st.eps {
            f(ai);
        }
        for &(_, ai) in &st.toks {
            f(ai);
        }
        for &ai in &st.classes {
            f(ai);
        }
    }

    fn changes_at(&self, a: &TableArc, t: Token) -> bool {
        self.output_for(a, t) != Some(t)
    }

    fn cut_arc(&self, a: &TableArc, mark: &LayerMark<'_>) -> Cuts {
        let whole = |marked| {
            Cuts::One(Cut {
                input: a.input,
                members: None,
                marked,
            })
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
                    (true, true) => Cuts::Two(part(changed, true), part(same, false)),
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

    #[test]
    fn mark_index_matches_untrimmed_on_random_cyclic_layers_with_classes_and_tags() {
        let mut rng = crate::tests::Rng(0x5EED_1555_CAFE_BABE);
        let mut compared = 0usize;
        let mut hit_sparse = 0usize;
        let mut hit_dense = 0usize;
        for _ in 0..300 {
            let states = 2 + rng.below(10) as u32;
            let uni = 4u32;
            let mut meter = BuildMeter::default_limits();
            let mut b = NfaBuilder::new("rand_idx", uni, &mut meter);
            for _ in 0..states {
                b.add_state(rng.chance(30)).unwrap();
            }
            b.set_start(rng.below(states.into()) as u32);
            let mut cls = TokenSet::new(uni);
            cls.insert(0);
            cls.insert(2);
            let cls_id = b.add_set(cls).unwrap();
            let img_id = b.add_image(vec![1, 0, 3, 2]).unwrap();
            for _ in 0..rng.below(3 * u64::from(states)) {
                let (input, output) = match rng.below(5) {
                    0 => (Input::Eps, Output::Eps),
                    1 => (Input::Tok(rng.below(uni.into()) as u32), Output::Same),
                    2 => (
                        Input::Tok(rng.below(uni.into()) as u32),
                        Output::Tok(rng.below(uni.into()) as u32),
                    ),
                    3 => (Input::Class(cls_id), Output::Same),
                    _ => (Input::Class(cls_id), Output::Image(img_id)),
                };
                let tag_choice = rng.below(10);
                let tag_buf = [match tag_choice {
                    0 => Tag::root(0),
                    1 => Tag::root(1),
                    2 => Tag::nonhead(7),
                    _ => Tag::rule(3),
                }];
                let tags: &[Tag] = if tag_choice <= 3 { &tag_buf } else { &[] };
                let (from, to) = (rng.below(states.into()), rng.below(states.into()));
                b.add_arc(from as u32, input, output, to as u32, tags, 0, 0)
                    .unwrap();
            }
            let layer = b.finish();
            let index = LayerMarkIndex::build(&layer);
            for any_nh in [false, true] {
                let mut tag_set = FxHashSet::default();
                if rng.chance(70) {
                    tag_set.insert(Tag::root(0));
                }
                if rng.chance(40) {
                    tag_set.insert(Tag::rule(3));
                }
                let mut marked_arcs = Vec::new();
                index.collect_marked_arcs(&tag_set, any_nh, &mut marked_arcs);
                let tag_fn = |t: Tag| {
                    tag_set.contains(&t) || (any_nh && matches!(t.kind(), Ok(TagKind::NonHead(_))))
                };
                let mark = LayerMark {
                    tag: &tag_fn,
                    changes: false,
                };
                let whole = layer
                    .marked_with_fault(
                        &mark,
                        MarkFault::Untrimmed,
                        &mut BuildMeter::default_limits(),
                    )
                    .unwrap();
                let fast = layer
                    .marked_with_fault(&mark, MarkFault::None, &mut BuildMeter::default_limits())
                    .unwrap();
                if marked_arcs.is_empty() {
                    assert!(whole.is_none() && fast.is_none());
                    continue;
                }
                let indexed = index
                    .build_marked_nfa(&layer, &marked_arcs, &mut BuildMeter::default_limits())
                    .unwrap();
                let want = whole.as_ref().unwrap().reduced(ReduceCaps::default());
                let got_fast = fast.as_ref().unwrap().reduced(ReduceCaps::default());
                let got_idx = indexed.reduced(ReduceCaps::default());
                match (&want, &got_fast, &got_idx) {
                    (
                        ReducedLayer::Minimal(w),
                        ReducedLayer::Minimal(f),
                        ReducedLayer::Minimal(i),
                    ) => {
                        assert_eq!(format!("{f:?}"), format!("{w:?}"));
                        assert_eq!(format!("{i:?}"), format!("{w:?}"));
                    }
                    _ => {
                        let w_ps = want.pair_strings(5);
                        assert_eq!(got_fast.pair_strings(5), w_ps);
                        assert_eq!(got_idx.pair_strings(5), w_ps);
                    }
                }
                if marked_arcs.len().saturating_mul(64) < layer.state_count() {
                    hit_sparse += 1;
                } else {
                    hit_dense += 1;
                }
                compared += 1;
            }
        }
        assert!(compared > 200, "compared={compared}");
        assert!(
            hit_dense > 0,
            "hit_dense={hit_dense} hit_sparse={hit_sparse}"
        );
    }

    #[test]
    fn sparse_mark_index_matches_untrimmed_on_large_trie_with_nonhead_and_multi_tags() {
        let roots: Vec<Vec<Token>> = (0..500u32)
            .map(|i| (0..4).map(|d| i / 5u32.pow(d) % 5).collect())
            .collect();
        let mut meter = BuildMeter::default_limits();
        let mut b = NfaBuilder::new("LexNH", 5, &mut meter);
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
            let tags = if i % 200 == 0 {
                vec![Tag::root(i as u32), Tag::nonhead(i as u32)]
            } else {
                vec![Tag::root(i as u32)]
            };
            b.add_arc(at, Input::Eps, Output::Eps, end, &tags, 0, 0)
                .unwrap();
        }
        let layer = b.finish();
        let index = LayerMarkIndex::build(&layer);

        // Single sparse root (1 * 64 < state_count).
        let mut single = FxHashSet::default();
        single.insert(Tag::root(321));
        let mut marked_arcs = Vec::new();
        index.collect_marked_arcs(&single, false, &mut marked_arcs);
        assert_eq!(marked_arcs.len(), 1);
        assert!(marked_arcs.len() * 64 < layer.state_count());
        let indexed = index
            .build_marked_nfa(&layer, &marked_arcs, &mut BuildMeter::default_limits())
            .unwrap();
        let tag_fn = |t: Tag| single.contains(&t);
        let whole = layer
            .marked_with_fault(
                &LayerMark {
                    tag: &tag_fn,
                    changes: false,
                },
                MarkFault::Untrimmed,
                &mut BuildMeter::default_limits(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(reduced(&indexed), reduced(&whole));
        assert_eq!(indexed.state_count(), 6);

        // any_nonhead matches only the 3 non-head roots.
        index.collect_marked_arcs(&FxHashSet::default(), true, &mut marked_arcs);
        assert_eq!(marked_arcs.len(), 3);
        let nh_indexed = index
            .build_marked_nfa(&layer, &marked_arcs, &mut BuildMeter::default_limits())
            .unwrap();
        let nh_fn = |t: Tag| matches!(t.kind(), Ok(TagKind::NonHead(_)));
        let nh_whole = layer
            .marked_with_fault(
                &LayerMark {
                    tag: &nh_fn,
                    changes: false,
                },
                MarkFault::Untrimmed,
                &mut BuildMeter::default_limits(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(reduced(&nh_indexed), reduced(&nh_whole));
    }
}
