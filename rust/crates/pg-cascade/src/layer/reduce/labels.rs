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

    /// Clears all interned sets and shrinks backing buffers past `max_elems`.
    pub(crate) fn trim(&mut self, max_elems: usize) {
        self.words.clear();
        if self.words.capacity() > max_elems {
            self.words.shrink_to(max_elems);
        }
        self.heads.clear();
        if self.heads.capacity() > max_elems {
            self.heads.shrink_to(max_elems);
        }
        self.chain.clear();
        if self.chain.capacity() > max_elems {
            self.chain.shrink_to(max_elems);
        }
        self.acc.clear();
        let acc_cap = max_elems.max(self.stride);
        if self.acc.capacity() > acc_cap {
            self.acc.shrink_to(acc_cap);
        }
        self.acc.resize(self.stride, 0);
    }

    #[cfg(test)]
    pub(crate) fn buffer_capacities(&self) -> (usize, usize, usize, usize) {
        (
            self.words.capacity(),
            self.heads.capacity(),
            self.chain.capacity(),
            self.acc.capacity(),
        )
    }

    #[cfg(test)]
    pub(crate) fn grow_for_test(&mut self, elems: usize) {
        self.words.reserve(elems);
        self.chain.reserve(elems);
        self.acc.reserve(elems);
        for i in 0..elems as u64 {
            self.heads.insert(i, i as u32);
        }
    }

    /// The index of set `label` among the table's sets.
    pub(crate) fn set_index(&self, label: u32) -> usize {
        (label & !SET) as usize
    }

    /// How many tokens `label` has.
    pub(crate) fn len_of(&self, label: u32) -> u32 {
        if label & SET == 0 {
            1
        } else {
            self.set_words(label).iter().map(|w| w.count_ones()).sum()
        }
    }

    /// How many sets the table holds.
    pub(crate) fn set_count(&self) -> usize {
        self.chain.len()
    }

    /// Raw bitset stride, set count, and packed words for deterministic serialization.
    pub(crate) fn raw_parts(&self) -> (usize, usize, &[u64]) {
        (self.stride, self.chain.len(), &self.words)
    }

    /// Rebuilds a `LabelTable` and its hash index from serialized bitset words.
    pub(crate) fn from_raw_parts(
        stride: usize,
        set_count: usize,
        words: Vec<u64>,
    ) -> Result<Self, &'static str> {
        if set_count >= SET as usize {
            return Err("label table set count exceeds SET index space");
        }
        if stride == 0 && set_count > 0 {
            return Err("label table cannot contain sets with zero stride");
        }
        let expected = set_count
            .checked_mul(stride)
            .ok_or("label table size overflow")?;
        if words.len() != expected {
            return Err("label table word count does not match stride * set_count");
        }
        let mut heads = FxHashMap::with_capacity_and_hasher(set_count, Default::default());
        let mut chain = Vec::with_capacity(set_count);
        for i in 0..set_count {
            let set = &words[i * stride..(i + 1) * stride];
            let mut h = rustc_hash::FxHasher::default();
            for &w in set {
                h.write_u64(w);
            }
            let h = h.finish();
            chain.push(heads.insert(h, i as u32).unwrap_or(u32::MAX));
        }
        Ok(Self {
            stride,
            words,
            heads,
            chain,
            acc: vec![0; stride],
            fault: None,
        })
    }

    /// The bitset words of set `label`.
    pub(crate) fn set_words(&self, label: u32) -> &[u64] {
        let at = (label & !SET) as usize * self.stride;
        &self.words[at..at + self.stride]
    }

    /// The tokens `label` of this table and `other` of `table` share, as a label of this table, or `None` when none; the caller counts the step.
    pub(crate) fn meet(&mut self, label: u32, table: &LabelTable, other: u32) -> Option<u32> {
        match (label & SET == 0, other & SET == 0) {
            (true, true) => (label == other).then_some(label),
            (true, false) => table.contains(other, label).then_some(label),
            (false, true) => self.contains(label, other).then_some(other),
            (false, false) => {
                let a = &self.words[(label & !SET) as usize * self.stride..][..self.stride];
                let b = table.set_words(other);
                let mut any = false;
                let mut subset = true;
                for (x, y) in a.iter().zip(b) {
                    any |= x & y != 0;
                    subset &= x & !y == 0;
                }
                if !any {
                    return None;
                }
                if subset || self.faulted(ReduceMutation::ProductMeetKeepsWholeSet) {
                    return Some(label);
                }
                let mut and: Vec<u64> = a.iter().zip(b).map(|(x, y)| x & y).collect();
                std::mem::swap(&mut self.acc, &mut and);
                let l = self.acc_finish();
                std::mem::swap(&mut self.acc, &mut and);
                Some(l)
            }
        }
    }

    /// The tokens shared by two labels of this table, or `None` when disjoint.
    pub(crate) fn meet_local(&mut self, a: u32, b: u32) -> Option<u32> {
        match (a & SET == 0, b & SET == 0) {
            (true, true) => (a == b).then_some(a),
            (true, false) => self.contains(b, a).then_some(a),
            (false, true) => self.contains(a, b).then_some(b),
            (false, false) => {
                let aw = (a & !SET) as usize * self.stride;
                let bw = (b & !SET) as usize * self.stride;
                let mut any = false;
                let mut sub_a = true;
                let mut sub_b = true;
                for i in 0..self.stride {
                    let x = self.words[aw + i];
                    let y = self.words[bw + i];
                    any |= x & y != 0;
                    sub_a &= x & !y == 0;
                    sub_b &= y & !x == 0;
                }
                if !any {
                    return None;
                }
                if sub_a {
                    return Some(a);
                }
                if sub_b {
                    return Some(b);
                }
                self.acc_clear();
                for i in 0..self.stride {
                    self.acc[i] = self.words[aw + i] & self.words[bw + i];
                }
                Some(self.acc_finish())
            }
        }
    }

    /// Whether `label` of this table and `other` of `table` share a token.
    pub(crate) fn meets(&self, label: u32, table: &LabelTable, other: u32) -> bool {
        match (label & SET == 0, other & SET == 0) {
            (true, true) => label == other,
            (true, false) => table.contains(other, label),
            (false, true) => self.contains(label, other),
            (false, false) => self
                .set_words(label)
                .iter()
                .zip(table.set_words(other))
                .any(|(x, y)| x & y != 0),
        }
    }

    /// The label of this table for the tokens of `label` of `table`: a token stays, a set is interned.
    pub(crate) fn import(&mut self, table: &LabelTable, label: u32) -> u32 {
        if label & SET == 0 {
            return label;
        }
        self.acc_clear();
        let words = table.set_words(label);
        if self.faulted(ReduceMutation::ProductImportDropsToken) {
            let mut w = words.to_vec();
            if let Some(x) = w.iter_mut().find(|x| **x != 0) {
                *x &= *x - 1;
            }
            self.acc_add_words(&w);
        } else {
            self.acc_add_words(words);
        }
        self.acc_finish()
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
    pub(crate) fn faulted(&self, m: ReduceMutation) -> bool {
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
