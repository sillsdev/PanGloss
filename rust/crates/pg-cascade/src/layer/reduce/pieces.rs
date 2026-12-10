//! Set-level arcs of a layer (#1025 slice 2): one arc stands for a whole class of token pairs, so a class is never expanded to its members.

use super::{LabelTable, ReduceMutation};

/// The input of an arc that reads nothing.
pub(crate) const NO_INPUT: u32 = u32::MAX;

/// What an arc writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum SetOut {
    /// Nothing.
    Eps,
    /// The token read.
    Same,
    /// Any one token of the label (a token or a set of the table).
    Any(u32),
}

/// An arc standing for the pairs `(x, y)` with `x` a member of `input` (or no input when it is [`NO_INPUT`]) and `y` what `out` writes: `x` itself for `Same`, any member for `Any`, nothing for `Eps`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct SetArc {
    pub(crate) input: u32,
    pub(crate) out: SetOut,
    pub(crate) to: u32,
}

impl LabelTable {
    fn union_of(&mut self, labels: impl Iterator<Item = u32>, work: &mut u64) -> u32 {
        self.acc_clear();
        let mut n = 0u64;
        for l in labels {
            self.acc_add(l);
            n += 1;
        }
        *work += n * self.op_cost();
        self.acc_finish()
    }

    /// Normalises `v[from..]`: arcs with one target and input merge their `Any` outputs into one label, then arcs with one target and output merge their inputs; the result is sorted and without duplicates. The expansion is unchanged.
    pub(crate) fn merge_set_arcs(&mut self, v: &mut Vec<SetArc>, from: usize, work: &mut u64) {
        let ignore_to = self.faulted(ReduceMutation::SetPiecesMergeIgnoresTarget);
        let to = |a: &SetArc| if ignore_to { 0 } else { a.to };
        v[from..].sort_unstable_by_key(|a| (to(a), a.input, a.out));
        let mut w = from;
        let mut r = from;
        while r < v.len() {
            let mut e = r + 1;
            while e < v.len() && to(&v[e]) == to(&v[r]) && v[e].input == v[r].input {
                e += 1;
            }
            // `Any` outputs sort last, so the group's non-`Any` arcs come first
            let k = v[r..e]
                .iter()
                .position(|a| matches!(a.out, SetOut::Any(_)))
                .map_or(e, |p| r + p);
            for i in r..k {
                v[w] = v[i];
                w += 1;
            }
            if k < e {
                let out = if e - k == 1 {
                    v[k].out
                } else {
                    let outs: Vec<u32> = v[k..e]
                        .iter()
                        .filter_map(|a| match a.out {
                            SetOut::Any(l) => Some(l),
                            _ => None,
                        })
                        .collect();
                    SetOut::Any(self.union_of(outs.into_iter(), work))
                };
                v[w] = SetArc { out, ..v[k] };
                w += 1;
            }
            r = e;
        }
        v.truncate(w);
        v[from..].sort_unstable_by_key(|a| (to(a), a.out, a.input));
        let (mut w, mut r) = (from, from);
        while r < v.len() {
            let mut e = r + 1;
            while e < v.len()
                && to(&v[e]) == to(&v[r])
                && v[e].out == v[r].out
                && v[e].input != NO_INPUT
                && v[r].input != NO_INPUT
            {
                e += 1;
            }
            let input = if e - r == 1 {
                v[r].input
            } else {
                let ins: Vec<u32> = v[r..e].iter().map(|a| a.input).collect();
                self.union_of(ins.into_iter(), work)
            };
            v[w] = SetArc { input, ..v[r] };
            w += 1;
            r = e;
        }
        v.truncate(w);
        v[from..].sort_unstable();
        let mut w = from;
        for r in from..v.len() {
            if r == from || v[r] != v[w - 1] {
                v[w] = v[r];
                w += 1;
            }
        }
        v.truncate(w);
    }
}
