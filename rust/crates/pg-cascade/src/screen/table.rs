//! One layer read once as set-level arcs (#1025 slice 2): a class of tokens is one label, never one arc per member.

use rustc_hash::FxHashMap;

use crate::layer::mark::{ArcSet, LayerMarkIndex};
use crate::layer::{LabelTable, Layer, LayerScratch, NfaLayer, SetArc, SetOut, Tag, NO_INPUT};

use super::ScreenReason;

/// The input of an arc that reads nothing.
pub(super) const EPS: u32 = NO_INPUT;

/// A layer as arcs grouped by what they write. Equal tables compare and hash equal by the CONTENT of their sets, never by a set's id alone.
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct Table {
    pub(super) start: u32,
    pub(super) finals: Vec<bool>,
    /// The sets the arcs name; ids are numbered in the order the read first meets a set, so equal layers number alike.
    pub(super) labels: LabelTable,
    /// Per state: arcs that write nothing, `(input label or EPS, to)`.
    pub(super) quiet: Vec<Vec<(u32, u32)>>,
    /// Per state: arcs that write one fixed token, `(output, input label or EPS, to)`, sorted.
    pub(super) narrow: Vec<Vec<(u32, u32, u32)>>,
    /// Per state: arcs that write one token of a set (`SetOut::Any`) or the token read from a set of inputs (`SetOut::Same`).
    pub(super) wide: Vec<Vec<SetArc>>,
}

impl Table {
    /// A one-state table that accepts nothing.
    pub(crate) fn empty() -> Table {
        let mut labels = LabelTable::default();
        labels.begin_word(0, None);
        Table {
            start: 0,
            finals: vec![false],
            labels,
            quiet: vec![Vec::new()],
            narrow: vec![Vec::new()],
            wide: vec![Vec::new()],
        }
    }

    /// `Err` once this one table passes `budget` accounted bytes, before the rest of it is built.
    pub(super) fn read(layer: &dyn Layer, budget: u64) -> Result<Table, ScreenReason> {
        Self::read_with_map(layer, budget, false).map(|(t, _)| t)
    }

    /// Like [`Self::read`], optionally returning the BFS `layer_state -> table_state` mapping.
    pub(super) fn read_with_map(
        layer: &dyn Layer,
        budget: u64,
        keep_map: bool,
    ) -> Result<(Table, Option<FxHashMap<u32, u32>>), ScreenReason> {
        let mut scratch = LayerScratch::default();
        let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
        let mut order: Vec<u32> = Vec::new();
        let s0 = layer.start(&mut scratch);
        ids.insert(s0, 0);
        order.push(s0);
        let mut labels = LabelTable::default();
        labels.begin_word(layer.universe(), None);
        let mut t = Table {
            start: 0,
            finals: Vec::new(),
            labels,
            quiet: Vec::new(),
            narrow: Vec::new(),
            wide: Vec::new(),
        };
        let mut i = 0;
        let mut kept = 0u64;
        let mut raw: Vec<SetArc> = Vec::new();
        while i < order.len() {
            let s = order[i];
            i += 1;
            raw.clear();
            layer.set_arcs(&mut scratch, s, &mut t.labels, &mut raw);
            for a in raw.iter_mut() {
                let n = ids.len() as u32;
                a.to = *ids.entry(a.to).or_insert_with(|| {
                    order.push(a.to);
                    n
                });
            }
            t.labels.merge_set_arcs(&mut raw, 0, &mut 0);
            let (mut quiet, mut narrow, mut wide) = (Vec::new(), Vec::new(), Vec::new());
            for a in raw.iter().copied() {
                // an arc that reads from or writes into a class with no member never fires
                let empty = |l: u32| l != EPS && t.labels.len_of(l) == 0;
                let dead = match a.out {
                    SetOut::Any(o) => empty(a.input) || empty(o),
                    _ => empty(a.input),
                };
                if dead {
                    continue;
                }
                match a.out {
                    SetOut::Eps => quiet.push((a.input, a.to)),
                    SetOut::Any(o) if !t.labels.is_set(o) => narrow.push((o, a.input, a.to)),
                    SetOut::Same if !t.labels.is_set(a.input) && a.input != EPS => {
                        narrow.push((a.input, a.input, a.to))
                    }
                    _ => wide.push(a),
                }
            }
            quiet.sort_unstable();
            narrow.sort_unstable();
            t.finals.push(layer.is_final(&scratch, s));
            kept += quiet.len() as u64 * 8 + narrow.len() as u64 * 12 + wide.len() as u64 * 16 + 49;
            t.quiet.push(quiet);
            t.narrow.push(narrow);
            t.wide.push(wide);
            if kept + t.labels.bytes() > budget {
                return Err(ScreenReason::ByteCap);
            }
        }
        Ok((t, keep_map.then_some(ids)))
    }

    /// Builds a trimmed copy-0 prefix for a tag-only `Quotient`/`Raw` carrier sharing its base table as copy 1 (`Ok(None)` falls back).
    pub(crate) fn build_copy0(
        layer: &NfaLayer,
        index: &LayerMarkIndex,
        marked_arcs: &[u32],
        is_marked_tag: impl Fn(Tag) -> bool,
        base_block: Option<&[u32]>,
        base_state_map: &FxHashMap<u32, u32>,
        budget: u64,
    ) -> Result<Option<Table>, ScreenReason> {
        if layer.has_edits() {
            return Ok(None);
        }
        let marked = ArcSet::from_sorted(marked_arcs, layer.arc_count());
        let keep0 = index.compute_keep0(layer, &marked, marked_arcs);
        if keep0.is_empty() {
            return Ok(Some(Table::empty()));
        }
        let start = layer.start(&mut LayerScratch::default());
        let mut id0: FxHashMap<u32, u32> = FxHashMap::default();
        let mut order: Vec<u32> = Vec::new();
        id0.insert(start, 0);
        order.push(start);
        let mut cursor = 0;
        while cursor < order.len() {
            let u = order[cursor];
            cursor += 1;
            layer.for_each_arc_index(u, |ai| {
                if marked.contains(ai) {
                    return;
                }
                let v = layer.arcs[ai as usize].to;
                if keep0.contains(v) && !id0.contains_key(&v) {
                    let next = order.len() as u32;
                    id0.insert(v, next);
                    order.push(v);
                }
            });
        }
        let n0 = order.len() as u32;
        let coreach = index.coreach();
        let mut labels = LabelTable::default();
        labels.begin_word(layer.universe(), None);
        let mut t = Table {
            start: 0,
            finals: vec![false; order.len()],
            labels,
            quiet: Vec::with_capacity(order.len()),
            narrow: Vec::with_capacity(order.len()),
            wide: Vec::with_capacity(order.len()),
        };
        let mut kept = 0u64;
        let mut emitted_bridge = false;
        let mut raw: Vec<SetArc> = Vec::new();
        let mut missing_target = false;
        for &u in &order {
            raw.clear();
            let mapped = layer.each_state_set_arc(u as usize, &mut t.labels, |arc, tags| {
                if missing_target {
                    return;
                }
                if tags.iter().any(|&tag| is_marked_tag(tag)) {
                    if !coreach[arc.to as usize] {
                        return;
                    }
                    let base_s = base_block.map_or(arc.to, |b| b[arc.to as usize]);
                    let Some(&t1) = base_state_map.get(&base_s) else {
                        missing_target = true;
                        return;
                    };
                    raw.push(SetArc { to: n0 + t1, ..arc });
                } else if let Some(&to0) = id0.get(&arc.to) {
                    raw.push(SetArc { to: to0, ..arc });
                }
            });
            if !mapped || missing_target {
                return Ok(None);
            }
            raw.retain(|arc| {
                let empty = |l: u32| l != EPS && t.labels.len_of(l) == 0;
                let dead = match arc.out {
                    SetOut::Any(o) => empty(arc.input) || empty(o),
                    _ => empty(arc.input),
                };
                if !dead && arc.to >= n0 {
                    emitted_bridge = true;
                }
                !dead
            });
            t.labels.merge_set_arcs(&mut raw, 0, &mut 0);
            let (mut quiet, mut narrow, mut wide) = (Vec::new(), Vec::new(), Vec::new());
            for a in raw.iter().copied() {
                match a.out {
                    SetOut::Eps => quiet.push((a.input, a.to)),
                    SetOut::Any(o) if !t.labels.is_set(o) => narrow.push((o, a.input, a.to)),
                    SetOut::Same if !t.labels.is_set(a.input) && a.input != EPS => {
                        narrow.push((a.input, a.input, a.to))
                    }
                    _ => wide.push(a),
                }
            }
            quiet.sort_unstable();
            narrow.sort_unstable();
            kept += quiet.len() as u64 * 8 + narrow.len() as u64 * 12 + wide.len() as u64 * 16 + 49;
            t.quiet.push(quiet);
            t.narrow.push(narrow);
            t.wide.push(wide);
            if kept + t.labels.bytes() > budget {
                return Err(ScreenReason::ByteCap);
            }
        }
        if !emitted_bridge {
            return Ok(Some(Table::empty()));
        }
        Ok(Some(t))
    }

    pub(super) fn bytes(&self) -> u64 {
        let arcs: usize = self.quiet.iter().map(Vec::len).sum::<usize>() * 8
            + self.narrow.iter().map(Vec::len).sum::<usize>() * 12
            + self.wide.iter().map(Vec::len).sum::<usize>() * 16;
        (arcs + self.finals.len() * 49) as u64 + self.labels.bytes()
    }

    /// Whether the layer contains the identity on every string over `universe`, by the sufficient test in the `screen` module header.
    pub(super) fn identity_complete(&self, universe: u32) -> bool {
        let n = self.finals.len();
        let mut in_f = self.finals.clone();
        let ident: Vec<Vec<(u32, u32)>> = (0..n)
            .map(|q| {
                let mut v: Vec<(u32, u32)> = self.narrow[q]
                    .iter()
                    .filter(|&&(out, inp, _)| out == inp)
                    .map(|&(out, _, to)| (out, to))
                    .collect();
                for a in &self.wide[q] {
                    if matches!(a.out, SetOut::Same) && a.input != EPS {
                        v.extend(self.labels.members(a.input).map(|x| (x, a.to)));
                    }
                }
                v
            })
            .collect();
        let mut covered = vec![false; universe as usize];
        loop {
            let mut changed = false;
            for q in 0..n {
                if !in_f[q] {
                    continue;
                }
                covered.fill(false);
                for &(t, to) in &ident[q] {
                    if in_f[to as usize] && (t as usize) < covered.len() {
                        covered[t as usize] = true;
                    }
                }
                if covered.iter().any(|c| !c) {
                    in_f[q] = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        in_f.get(self.start as usize).copied().unwrap_or(false)
    }

    /// Calls `f(to)` once per quiet arc, whatever tokens it reads.
    pub(super) fn each_quiet_to(&self, q: u32, mut f: impl FnMut(u32)) {
        for &(_, to) in &self.quiet[q as usize] {
            f(to);
        }
    }

    /// Calls `f(input token or EPS, to)` for every move of `q` that writes nothing, one call per token of a set.
    #[cfg(test)]
    pub(super) fn each_quiet(&self, q: u32, mut f: impl FnMut(u32, u32)) {
        for &(inp, to) in &self.quiet[q as usize] {
            self.each_input(inp, |x| f(x, to));
        }
    }

    /// Calls `f(input token or EPS, to)` for every move of `q` that writes token `o`, one call per token of a set.
    #[cfg(test)]
    pub(super) fn each_writing(&self, q: u32, o: u32, mut f: impl FnMut(u32, u32)) {
        let row = &self.narrow[q as usize];
        let lo = row.partition_point(|&(k, _, _)| k < o);
        for &(k, inp, to) in &row[lo..] {
            if k != o {
                break;
            }
            self.each_input(inp, |x| f(x, to));
        }
        for a in &self.wide[q as usize] {
            let writes = match a.out {
                SetOut::Same => self.labels.contains(a.input, o),
                SetOut::Any(r) => self.labels.contains(r, o),
                SetOut::Eps => false,
            };
            if !writes {
                continue;
            }
            match a.out {
                SetOut::Same => f(o, a.to),
                _ => self.each_input(a.input, |x| f(x, a.to)),
            }
        }
    }

    #[cfg(test)]
    fn each_input(&self, inp: u32, mut f: impl FnMut(u32)) {
        if inp == EPS {
            f(EPS);
        } else {
            for x in self.labels.members(inp) {
                f(x);
            }
        }
    }
}

impl Table {
    /// Calls `f(output, input_or_eps, to)` for every narrow arc of `q` whose output is in `word`'s `label`, returning arcs visited plus one per missing set probe.
    pub(super) fn each_narrow_matching(
        &self,
        q: u32,
        word: &LabelTable,
        label: u32,
        mut f: impl FnMut(u32, u32, u32),
    ) -> u64 {
        let row = &self.narrow[q as usize];
        let mut visited = 0;
        if !word.is_set(label) {
            let lo = row.partition_point(|&(k, _, _)| k < label);
            for &(k, inp, to) in &row[lo..] {
                if k != label {
                    break;
                }
                visited += 1;
                f(k, inp, to);
            }
        } else if !row.is_empty() {
            if row.len() <= word.len_of(label) as usize {
                for &(k, inp, to) in row {
                    visited += 1;
                    if word.contains(label, k) {
                        f(k, inp, to);
                    }
                }
            } else {
                let mut rest = row.as_slice();
                for o in word.members(label) {
                    let lo = rest.partition_point(|&(k, _, _)| k < o);
                    rest = &rest[lo..];
                    let mut end = 0;
                    while end < rest.len() && rest[end].0 == o {
                        visited += 1;
                        f(rest[end].0, rest[end].1, rest[end].2);
                        end += 1;
                    }
                    if end == 0 {
                        visited += 1;
                    }
                    rest = &rest[end..];
                    if rest.is_empty() {
                        break;
                    }
                }
            }
        }
        visited
    }

    /// Calls `f(to)` for every move of `q` that writes some token of `label`, returning arcs visited plus one per missing set probe.
    pub(super) fn each_target(
        &self,
        q: u32,
        word: &LabelTable,
        label: u32,
        mut f: impl FnMut(u32),
    ) -> u64 {
        let mut visited = self.each_narrow_matching(q, word, label, |_, _, to| f(to));
        for a in &self.wide[q as usize] {
            visited += 1;
            let reaches = match a.out {
                SetOut::Same => word.meets(label, &self.labels, a.input),
                SetOut::Any(r) => word.meets(label, &self.labels, r),
                SetOut::Eps => false,
            };
            if reaches {
                f(a.to);
            }
        }
        visited
    }
}
