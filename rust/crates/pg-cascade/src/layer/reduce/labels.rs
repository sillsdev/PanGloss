//! Interned set labels for the arcs of the screen's token automaton (#1025): one arc per target state carries the union of its tokens.

use rustc_hash::FxHashMap;
use std::hash::Hasher;

use super::{mutated, Mutation, ReduceMutation};

/// Marks a label that indexes the table; a label without it is a token.
pub(crate) const SET: u32 = 1 << 31;

/// The interned sets of one word, plus the union being built.
#[derive(Default, Clone)]
pub struct LabelTable {
    /// Bitset words per set: `ceil(universe / 64)`.
    stride: usize,
    /// The sets, `stride` words each.
    words: Vec<u64>,
    /// Hash of a set to the first index with it; `chain` links the rest.
    heads: FxHashMap<u64, u32>,
    chain: Vec<u32>,
    /// The union under construction.
    acc: Vec<u64>,
    fault: Mutation,
}

/// The tokens of one label, in increasing order.
pub(crate) struct Members<'a> {
    single: Option<u32>,
    words: &'a [u64],
    next: usize,
    cur: u64,
}

impl Iterator for Members<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if let Some(t) = self.single.take() {
            return Some(t);
        }
        while self.cur == 0 {
            if self.next >= self.words.len() {
                return None;
            }
            self.cur = self.words[self.next];
            self.next += 1;
        }
        let bit = self.cur.trailing_zeros();
        self.cur &= self.cur - 1;
        Some((self.next as u32 - 1) * 64 + bit)
    }
}

impl LabelTable {
    /// Empties the table for a word over `universe` tokens; `fault` is a test mutation.
    pub(crate) fn begin_word(&mut self, universe: u32, fault: Mutation) {
        self.stride = (universe as usize).div_ceil(64);
        self.words.clear();
        self.heads.clear();
        self.chain.clear();
        self.acc.clear();
        self.acc.resize(self.stride, 0);
        self.fault = fault;
    }

    /// Steps one set operation costs.
    pub(crate) fn op_cost(&self) -> u64 {
        1 + (self.stride as u64).div_ceil(8)
    }

    /// Accounted bytes of the interned sets.
    pub(crate) fn bytes(&self) -> u64 {
        (self.words.len() * 8 + self.chain.len() * 4 + self.heads.len() * 16) as u64
    }

    pub(crate) fn is_set(&self, label: u32) -> bool {
        label & SET != 0
    }

    /// Whether `tok` is a member of `label`.
    pub(crate) fn contains(&self, label: u32, tok: u32) -> bool {
        if label & SET == 0 {
            return label == tok;
        }
        let at = (label & !SET) as usize * self.stride;
        self.words[at + (tok / 64) as usize] >> (tok % 64) & 1 == 1
    }

    pub(crate) fn members(&self, label: u32) -> Members<'_> {
        if label & SET == 0 {
            Members {
                single: Some(label),
                words: &[],
                next: 0,
                cur: 0,
            }
        } else {
            let at = (label & !SET) as usize * self.stride;
            Members {
                single: None,
                words: &self.words[at..at + self.stride],
                next: 0,
                cur: 0,
            }
        }
    }

    /// Starts a union.
    pub(crate) fn acc_clear(&mut self) {
        self.acc.fill(0);
    }

    /// Adds the tokens of a bitset of `stride` words to the union.
    pub(crate) fn acc_add_words(&mut self, words: &[u64]) {
        for (a, w) in self.acc.iter_mut().zip(words) {
            *a |= w;
        }
    }

    /// Whether the planted `m` is on.
    pub(super) fn faulted(&self, m: ReduceMutation) -> bool {
        mutated(self.fault, m)
    }

    /// Adds the members of `label` to the union.
    pub(crate) fn acc_add(&mut self, label: u32) {
        if label & SET == 0 {
            self.acc[(label / 64) as usize] |= 1u64 << (label % 64);
        } else {
            let at = (label & !SET) as usize * self.stride;
            for (a, w) in self.acc.iter_mut().zip(&self.words[at..at + self.stride]) {
                *a |= w;
            }
        }
    }

    /// The label of the union built so far: a token when it has one member, else its interned set.
    pub(crate) fn acc_finish(&mut self) -> u32 {
        let mut count: u32 = self.acc.iter().map(|w| w.count_ones()).sum();
        if count >= 2 && mutated(self.fault, ReduceMutation::SetUnionDropsToken) {
            let k = self.acc.iter().position(|&w| w != 0).unwrap_or(0);
            self.acc[k] &= self.acc[k] - 1;
            count -= 1;
        }
        if count == 1 {
            let k = self.acc.iter().position(|&w| w != 0).unwrap_or(0);
            return k as u32 * 64 + self.acc[k].trailing_zeros();
        }
        let collide = mutated(self.fault, ReduceMutation::SetInternCollision);
        let mut h = rustc_hash::FxHasher::default();
        if collide {
            h.write_u32(count);
        } else {
            for &w in &self.acc {
                h.write_u64(w);
            }
        }
        let h = h.finish();
        let mut at = self.heads.get(&h).copied();
        while let Some(i) = at {
            let set = &self.words[i as usize * self.stride..(i as usize + 1) * self.stride];
            let same = if collide {
                set.iter().map(|w| w.count_ones()).sum::<u32>() == count
            } else {
                set == self.acc.as_slice()
            };
            if same {
                return SET | i;
            }
            at = match self.chain[i as usize] {
                u32::MAX => None,
                next => Some(next),
            };
        }
        let i = self.chain.len() as u32;
        self.words.extend_from_slice(&self.acc);
        self.chain.push(self.heads.insert(h, i).unwrap_or(u32::MAX));
        SET | i
    }

    /// Merges the arcs of `v[from..]` to one target into one arc labelled with the union, sorted by `(target, label)`.
    pub(crate) fn merge_arcs(&mut self, v: &mut Vec<(u32, u32)>, from: usize, work: &mut u64) {
        v[from..].sort_unstable_by_key(|&(l, t)| (t, l));
        let ignore_target = mutated(self.fault, ReduceMutation::SetMergeIgnoresTarget);
        let (mut r, mut w) = (from, from);
        while r < v.len() {
            let to = v[r].1;
            let mut e = r + 1;
            while e < v.len() && (v[e].1 == to || ignore_target) {
                e += 1;
            }
            let first = v[r].0;
            let label = if v[r..e].iter().all(|a| a.0 == first) {
                first
            } else {
                self.acc_clear();
                for a in &v[r..e] {
                    self.acc_add(a.0);
                }
                *work += (e - r) as u64 * self.op_cost();
                self.acc_finish()
            };
            v[w] = (label, to);
            w += 1;
            r = e;
        }
        v.truncate(w);
    }
}

/// Tables compare and hash by the CONTENT of their sets, never by their ids alone.
impl PartialEq for LabelTable {
    fn eq(&self, other: &Self) -> bool {
        self.stride == other.stride && self.words == other.words
    }
}

impl Eq for LabelTable {}

impl std::hash::Hash for LabelTable {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.stride, state);
        std::hash::Hash::hash(&self.words, state);
    }
}
