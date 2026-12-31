//! The reduced layers read as [`Layer`]: arcs, set arcs and finals of a minimal table, a quotient and the rung a reduction chose.

use super::{
    mutated, Arc, LabelTable, Layer, LayerScratch, QuotientLayer, ReduceMutation, ReducedLayer,
    SetArc, StateId, TableLayer, Token, NOSYM, NO_TAGS,
};
use crate::layer::{SetOut, NO_INPUT};

fn emit<'a>(f: &mut dyn FnMut(Arc<'a>), to: StateId, output: u32) {
    f(Arc {
        to,
        output: if output == NOSYM { None } else { Some(output) },
        tags: &NO_TAGS,
        weight: 0,
        edits: 0,
    });
}

impl Layer for TableLayer {
    fn universe(&self) -> u32 {
        self.universe
    }

    fn is_eager(&self) -> bool {
        true
    }

    fn start(&self, _: &mut LayerScratch) -> StateId {
        self.start
    }

    fn is_final(&self, _: &LayerScratch, s: StateId) -> bool {
        self.finals[s as usize]
    }

    fn set_arcs(
        &self,
        _: &mut LayerScratch,
        s: StateId,
        labels: &mut LabelTable,
        out: &mut Vec<SetArc>,
    ) {
        self.table_set_arcs(s, labels, out);
    }

    fn arcs_from<'a>(
        &'a self,
        _: &mut LayerScratch,
        s: StateId,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let v = &self.arcs[s as usize];
        let want = input.unwrap_or(NOSYM);
        let lo = v.partition_point(|&(a, _, _)| a < want);
        let mut steps = 0;
        for &(a, b, t) in &v[lo..] {
            if a != want {
                break;
            }
            steps += 1;
            emit(f, t, b);
        }
        steps
    }

    fn arcs_free<'a>(
        &'a self,
        _: &mut LayerScratch,
        s: StateId,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let v = &self.free[s as usize];
        for &(b, t) in v {
            emit(f, t, b);
        }
        v.len() as u64
    }
}

impl TableLayer {
    /// The arcs [`per_token_set_arcs`](crate::layer::per_token_set_arcs) gives for state `s`, in its order, read off the sorted pair arcs rather than asked for every token.
    fn table_set_arcs(&self, s: StateId, labels: &mut LabelTable, out: &mut Vec<SetArc>) {
        let v = &self.arcs[s as usize];
        let written = |y: u32| (y != NOSYM).then_some(y);
        let eps = v.partition_point(|&(x, _, _)| x < NOSYM);
        for &(_, y, to) in &v[eps..] {
            out.push(SetArc {
                input: NO_INPUT,
                out: written(y).map_or(SetOut::Eps, SetOut::Any),
                to,
            });
        }
        // `(to, input, output)`: each target and input's outputs are one run, `None` first
        let mut moves: Vec<(StateId, Token, Option<Token>)> = v[..eps]
            .iter()
            .map(|&(x, y, to)| (to, x, written(y)))
            .collect();
        moves.sort_unstable();
        moves.dedup();
        let mut same: Vec<(StateId, Token)> = Vec::new();
        // `(to, start, len)` of a run of `moves` that is not the identity, then its input
        let mut other: Vec<(StateId, usize, usize)> = Vec::new();
        let mut r = 0;
        while r < moves.len() {
            let (to, x, y) = moves[r];
            let len = moves[r..]
                .iter()
                .take_while(|m| m.0 == to && m.1 == x)
                .count();
            if len == 1 && y == Some(x) {
                same.push((to, x));
            } else {
                other.push((to, r, len));
            }
            r += len;
        }
        let outputs = |start: usize, len: usize| moves[start..start + len].iter().map(|m| m.2);
        other.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| outputs(a.1, a.2).cmp(outputs(b.1, b.2)))
                .then(a.1.cmp(&b.1))
        });
        let mut label = |tokens: &mut dyn Iterator<Item = Token>| {
            labels.acc_clear();
            for t in tokens {
                labels.acc_add(t);
            }
            labels.acc_finish()
        };
        for run in same.chunk_by(|a, b| a.0 == b.0) {
            out.push(SetArc {
                input: label(&mut run.iter().map(|&(_, x)| x)),
                out: SetOut::Same,
                to: run[0].0,
            });
        }
        for run in other.chunk_by(|a, b| a.0 == b.0 && outputs(a.1, a.2).eq(outputs(b.1, b.2))) {
            let (to, start, len) = run[0];
            let input = label(&mut run.iter().map(|&(_, r, _)| moves[r].1));
            for y in outputs(start, len) {
                out.push(SetArc {
                    input,
                    out: y.map_or(SetOut::Eps, SetOut::Any),
                    to,
                });
            }
        }
    }
}

impl Layer for QuotientLayer<'_> {
    fn universe(&self) -> u32 {
        self.inner.universe
    }

    fn set_arcs(
        &self,
        _: &mut LayerScratch,
        s: StateId,
        labels: &mut LabelTable,
        out: &mut Vec<SetArc>,
    ) {
        self.quotient_set_arcs(s, labels, out);
    }

    fn is_eager(&self) -> bool {
        true
    }

    fn has_edits(&self) -> bool {
        self.inner.has_edits
    }

    fn start(&self, _: &mut LayerScratch) -> StateId {
        self.block[self.inner.start as usize]
    }

    fn is_final(&self, _: &LayerScratch, s: StateId) -> bool {
        if mutated(self.mutation, ReduceMutation::QuotientFinalFromBlockId) {
            return self.inner.states[s as usize].is_final;
        }
        self.inner.states[self.rep[s as usize] as usize].is_final
    }

    fn arcs_from<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let block = &self.block;
        self.inner
            .arcs_from(sc, self.rep[s as usize], input, &mut |mut a| {
                a.to = block[a.to as usize];
                f(a)
            })
    }

    fn arcs_free<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        let block = &self.block;
        self.inner
            .arcs_free(sc, self.rep[s as usize], &mut |mut a| {
                a.to = block[a.to as usize];
                f(a)
            })
    }
}

impl QuotientLayer<'_> {
    fn quotient_set_arcs(&self, s: StateId, labels: &mut LabelTable, out: &mut Vec<SetArc>) {
        let from = out.len();
        self.inner
            .state_set_arcs(self.rep[s as usize] as usize, labels, out);
        for a in &mut out[from..] {
            a.to = self.block[a.to as usize];
        }
    }
}

impl Layer for ReducedLayer<'_> {
    fn set_arcs(
        &self,
        sc: &mut LayerScratch,
        s: StateId,
        labels: &mut LabelTable,
        out: &mut Vec<SetArc>,
    ) {
        match self {
            ReducedLayer::Minimal(t) => t.set_arcs(sc, s, labels, out),
            ReducedLayer::Quotient(q) => q.set_arcs(sc, s, labels, out),
            ReducedLayer::Raw(n) => n.set_arcs(sc, s, labels, out),
        }
    }

    fn universe(&self) -> u32 {
        match self {
            ReducedLayer::Minimal(t) => t.universe(),
            ReducedLayer::Quotient(q) => q.universe(),
            ReducedLayer::Raw(n) => n.universe(),
        }
    }

    fn is_eager(&self) -> bool {
        true
    }

    fn has_edits(&self) -> bool {
        match self {
            ReducedLayer::Minimal(_) => false,
            ReducedLayer::Quotient(q) => q.has_edits(),
            ReducedLayer::Raw(n) => n.has_edits(),
        }
    }

    fn start(&self, sc: &mut LayerScratch) -> StateId {
        match self {
            ReducedLayer::Minimal(t) => t.start(sc),
            ReducedLayer::Quotient(q) => q.start(sc),
            ReducedLayer::Raw(n) => n.start(sc),
        }
    }

    fn is_final(&self, sc: &LayerScratch, s: StateId) -> bool {
        match self {
            ReducedLayer::Minimal(t) => t.is_final(sc, s),
            ReducedLayer::Quotient(q) => q.is_final(sc, s),
            ReducedLayer::Raw(n) => n.is_final(sc, s),
        }
    }

    fn arcs_from<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        input: Option<Token>,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        match self {
            ReducedLayer::Minimal(t) => t.arcs_from(sc, s, input, f),
            ReducedLayer::Quotient(q) => q.arcs_from(sc, s, input, f),
            ReducedLayer::Raw(n) => n.arcs_from(sc, s, input, f),
        }
    }

    fn arcs_free<'a>(
        &'a self,
        sc: &mut LayerScratch,
        s: StateId,
        f: &mut dyn FnMut(Arc<'a>),
    ) -> u64 {
        match self {
            ReducedLayer::Minimal(t) => t.arcs_free(sc, s, f),
            ReducedLayer::Quotient(q) => q.arcs_free(sc, s, f),
            ReducedLayer::Raw(n) => n.arcs_free(sc, s, f),
        }
    }
}
