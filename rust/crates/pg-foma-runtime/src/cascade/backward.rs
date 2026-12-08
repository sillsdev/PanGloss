//! Prototype (#949): a word-driven backward screen over the edit-0 layer product.
//!
//! For a word `w`, the language `A_L = {w}` at the surface is pulled up one layer at a time:
//! `A_{k} = pre_k(A_{k+1}) = { x : (x, y) in layer k, y in A_{k+1} }`, determinised, trimmed and
//! minimised, so each step keeps a canonical automaton of the strings the layers above must write.
//! The word is accepted iff the top layer can write some string of `A_1` (a free input tape).
//! That is the product's language exactly: `w` in range(L_0 . L_1 ... L_n)` iff `range(L_0)`
//! meets `pre_1(... pre_n({w}))`.
//!
//! Identical layers (the copies of an unordered stratum) share one table, and a memo keyed by
//! `(table, canonical A)` returns a step already taken: once a block of copies maps `A` to itself,
//! every further copy of the block is a lookup.

use std::rc::Rc;

use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};

use super::layer::{Layer, LayerScratch, Token};

const EPS: u32 = u32::MAX;

type Moves = Rc<Vec<(u32, u32)>>;
type NMemo = FxHashMap<(usize, u64), Vec<(Rc<Nfa>, Rc<Nfa>)>>;
type RawDfa = (Vec<bool>, Vec<Vec<(u32, u32)>>);
type Memo = FxHashMap<(usize, u64), Vec<(Rc<Dfa>, Rc<Dfa>)>>;

/// One layer as explicit arcs grouped by output, read once through [`Layer`].
#[derive(PartialEq, Eq, Hash)]
struct Table {
    uni: u32,
    start: u32,
    finals: Vec<bool>,
    /// Per state: arcs that write nothing, `(input or EPS, to)`.
    eps_out: Vec<Vec<(u32, u32)>>,
    /// Per state: `(output, input or EPS, to)`, sorted by output.
    by_out: Vec<Vec<(u32, u32, u32)>>,
}

impl Table {
    fn read(layer: &dyn Layer) -> Table {
        let uni = layer.universe();
        let mut scratch = LayerScratch::default();
        let mut ids: FxHashMap<u32, u32> = FxHashMap::default();
        let mut order: Vec<u32> = Vec::new();
        let s0 = layer.start(&mut scratch);
        ids.insert(s0, 0);
        order.push(s0);
        let mut t = Table {
            uni,
            start: 0,
            finals: Vec::new(),
            eps_out: Vec::new(),
            by_out: Vec::new(),
        };
        let mut i = 0;
        while i < order.len() {
            let s = order[i];
            i += 1;
            let mut raw: Vec<(u32, Option<u32>, u32)> = Vec::new();
            for input in std::iter::once(None).chain((0..uni).map(Some)) {
                layer.arcs_from(&mut scratch, s, input, &mut |a| {
                    if a.edits == 0 {
                        raw.push((input.unwrap_or(EPS), a.output, a.to));
                    }
                });
            }
            let mut eps = Vec::new();
            let mut outs = Vec::new();
            for (inp, out, to) in raw {
                let n = ids.len() as u32;
                let to = *ids.entry(to).or_insert_with(|| {
                    order.push(to);
                    n
                });
                match out {
                    None => eps.push((inp, to)),
                    Some(o) => outs.push((o, inp, to)),
                }
            }
            eps.sort_unstable();
            eps.dedup();
            outs.sort_unstable();
            outs.dedup();
            t.finals.push(layer.is_final(&scratch, s));
            t.eps_out.push(eps);
            t.by_out.push(outs);
        }
        t
    }
}

impl Table {
    /// The inverse relation: reads what this table writes and writes what it reads.
    fn transposed(&self) -> Table {
        let n = self.finals.len();
        let mut eps_out = vec![Vec::new(); n];
        let mut by_out = vec![Vec::new(); n];
        for q in 0..n {
            for &(inp, to) in &self.eps_out[q] {
                if inp == EPS {
                    eps_out[q].push((EPS, to));
                } else {
                    by_out[q].push((inp, EPS, to));
                }
            }
            for &(o, inp, to) in &self.by_out[q] {
                if inp == EPS {
                    eps_out[q].push((o, to));
                } else {
                    by_out[q].push((inp, o, to));
                }
            }
            eps_out[q].sort_unstable();
            eps_out[q].dedup();
            by_out[q].sort_unstable();
            by_out[q].dedup();
        }
        Table {
            uni: self.uni,
            start: self.start,
            finals: self.finals.clone(),
            eps_out,
            by_out,
        }
    }
}

/// An NFA with epsilon arcs; state 0 is the start. The empty language has no states.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Nfa {
    finals: Vec<bool>,
    eps: Vec<Vec<u32>>,
    arcs: Vec<Vec<(u32, u32)>>,
}

impl Nfa {
    fn word(w: &[Token]) -> Nfa {
        let d = Dfa::word(w);
        Nfa {
            eps: vec![Vec::new(); d.finals.len()],
            finals: d.finals,
            arcs: d.arcs,
        }
    }

    pub fn states(&self) -> usize {
        self.finals.len()
    }
}

/// `{ x : (x, y) in t, y in a }` as a trimmed NFA over `(layer state, a state)`, not determinised.
fn preimage_nfa(t: &Table, a: &Nfa, max_steps: u64, steps: &mut u64) -> Result<Nfa, BackStop> {
    if a.finals.is_empty() {
        return Ok(Nfa {
            finals: Vec::new(),
            eps: Vec::new(),
            arcs: Vec::new(),
        });
    }
    let mut ids: FxHashMap<(u32, u32), u32> = FxHashMap::default();
    let mut nodes: Vec<(u32, u32)> = vec![(t.start, 0)];
    ids.insert((t.start, 0), 0);
    let mut eps: Vec<Vec<u32>> = Vec::new();
    let mut arcs: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut i = 0;
    while i < nodes.len() {
        if *steps > max_steps {
            return Err(BackStop::Steps);
        }
        let (q, s) = nodes[i];
        i += 1;
        let mut r: Vec<(u32, (u32, u32))> = Vec::new();
        for &s2 in &a.eps[s as usize] {
            r.push((EPS, (q, s2)));
        }
        for &(inp, to) in &t.eps_out[q as usize] {
            r.push((inp, (to, s)));
        }
        let row = &t.by_out[q as usize];
        for &(o, s2) in &a.arcs[s as usize] {
            let lo = row.partition_point(|&(k, _, _)| k < o);
            for &(k, inp, to) in &row[lo..] {
                if k != o {
                    break;
                }
                r.push((inp, (to, s2)));
            }
        }
        *steps += r.len() as u64 + 1;
        let mut ev = Vec::new();
        let mut av = Vec::new();
        for (inp, nn) in r {
            let n = nodes.len() as u32;
            let id = *ids.entry(nn).or_insert_with(|| {
                nodes.push(nn);
                n
            });
            if inp == EPS {
                ev.push(id);
            } else {
                av.push((inp, id));
            }
        }
        ev.sort_unstable();
        ev.dedup();
        av.sort_unstable();
        av.dedup();
        eps.push(ev);
        arcs.push(av);
    }
    let n = nodes.len();
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for k in 0..n {
        for &m in &eps[k] {
            rev[m as usize].push(k as u32);
        }
        for &(_, m) in &arcs[k] {
            rev[m as usize].push(k as u32);
        }
    }
    let finals: Vec<bool> = nodes
        .iter()
        .map(|&(q, s)| t.finals[q as usize] && a.finals[s as usize])
        .collect();
    let mut live = finals.clone();
    let mut stack: Vec<u32> = (0..n as u32).filter(|&k| finals[k as usize]).collect();
    while let Some(m) = stack.pop() {
        for &p in &rev[m as usize] {
            if !live[p as usize] {
                live[p as usize] = true;
                stack.push(p);
            }
        }
    }
    if !live[0] {
        return Ok(Nfa {
            finals: Vec::new(),
            eps: Vec::new(),
            arcs: Vec::new(),
        });
    }
    let mut num = vec![u32::MAX; n];
    let mut c = 0u32;
    for k in 0..n {
        if live[k] {
            num[k] = c;
            c += 1;
        }
    }
    let mut out = Nfa {
        finals: Vec::new(),
        eps: Vec::new(),
        arcs: Vec::new(),
    };
    for k in 0..n {
        if !live[k] {
            continue;
        }
        out.finals.push(finals[k]);
        out.eps.push(
            eps[k]
                .iter()
                .filter(|&&m| live[m as usize])
                .map(|&m| num[m as usize])
                .collect(),
        );
        out.arcs.push(
            arcs[k]
                .iter()
                .filter(|&&(_, m)| live[m as usize])
                .map(|&(x, m)| (x, num[m as usize]))
                .collect(),
        );
    }
    Ok(out)
}

/// Whether the languages of `l` and `a` meet.
fn meet(l: &Dfa, a: &Nfa) -> bool {
    if l.is_empty() || a.finals.is_empty() {
        return false;
    }
    let mut seen: rustc_hash::FxHashSet<(u32, u32)> = rustc_hash::FxHashSet::default();
    let mut stack = vec![(0u32, 0u32)];
    seen.insert((0, 0));
    while let Some((d, n)) = stack.pop() {
        if l.finals[d as usize] && a.finals[n as usize] {
            return true;
        }
        for &m in &a.eps[n as usize] {
            if seen.insert((d, m)) {
                stack.push((d, m));
            }
        }
        for &(x, m) in &a.arcs[n as usize] {
            if let Some(d2) = l.step(d, x) {
                if seen.insert((d2, m)) {
                    stack.push((d2, m));
                }
            }
        }
    }
    false
}

impl Nfa {
    fn from_dfa(d: &Dfa) -> Nfa {
        Nfa {
            eps: vec![Vec::new(); d.finals.len()],
            finals: d.finals.clone(),
            arcs: d.arcs.clone(),
        }
    }

    /// The reverse language, with a fresh start (node 0) that steps to every old final.
    fn reversed(&self) -> Nfa {
        let n = self.finals.len();
        let mut eps = vec![Vec::new(); n + 1];
        let mut arcs = vec![Vec::new(); n + 1];
        let mut finals = vec![false; n + 1];
        if n > 0 {
            finals[1] = true;
        }
        for k in 0..n {
            if self.finals[k] {
                eps[0].push(k as u32 + 1);
            }
            for &m in &self.eps[k] {
                eps[m as usize + 1].push(k as u32 + 1);
            }
            for &(x, m) in &self.arcs[k] {
                arcs[m as usize + 1].push((x, k as u32 + 1));
            }
        }
        for a in &mut arcs {
            a.sort_unstable();
        }
        Nfa { finals, eps, arcs }
    }

    /// Subset construction from node 0 (not minimised).
    fn determinised(
        &self,
        max_states: usize,
        steps: &mut u64,
        max_steps: u64,
    ) -> Result<RawDfa, BackStop> {
        let close = |set: &mut Vec<u32>| {
            let mut i = 0;
            while i < set.len() {
                let k = set[i] as usize;
                i += 1;
                for &m in &self.eps[k] {
                    if !set.contains(&m) {
                        set.push(m);
                    }
                }
            }
            set.sort_unstable();
        };
        let mut s0 = vec![0u32];
        close(&mut s0);
        let mut ids: FxHashMap<Vec<u32>, u32> = FxHashMap::default();
        let mut order = vec![s0.clone()];
        ids.insert(s0, 0);
        let mut finals = Vec::new();
        let mut arcs = Vec::new();
        let mut i = 0;
        while i < order.len() {
            if *steps > max_steps {
                return Err(BackStop::Steps);
            }
            let set = order[i].clone();
            i += 1;
            finals.push(set.iter().any(|&k| self.finals[k as usize]));
            let mut moves: Vec<(u32, u32)> = Vec::new();
            for &k in &set {
                moves.extend_from_slice(&self.arcs[k as usize]);
            }
            *steps += moves.len() as u64 + set.len() as u64;
            moves.sort_unstable();
            moves.dedup();
            let mut row = Vec::new();
            let mut j = 0;
            while j < moves.len() {
                let x = moves[j].0;
                let mut tg = Vec::new();
                while j < moves.len() && moves[j].0 == x {
                    tg.push(moves[j].1);
                    j += 1;
                }
                close(&mut tg);
                tg.dedup();
                let nid = match ids.get(&tg) {
                    Some(&v) => v,
                    None => {
                        let v = order.len() as u32;
                        if order.len() >= max_states {
                            return Err(BackStop::States);
                        }
                        ids.insert(tg.clone(), v);
                        order.push(tg);
                        v
                    }
                };
                row.push((x, nid));
            }
            arcs.push(row);
        }
        Ok((finals, arcs))
    }

    /// The minimal canonical DFA of this NFA by double reversal (Brzozowski).
    fn minimal(&self, caps: BackCaps, steps: &mut u64) -> Result<Dfa, BackStop> {
        if self.finals.is_empty() {
            return Ok(Dfa::normalise(Vec::new(), Vec::new()));
        }
        let (f1, a1) = self
            .reversed()
            .determinised(caps.max_states, steps, caps.max_steps)?;
        let r = Nfa {
            eps: vec![Vec::new(); f1.len()],
            finals: f1,
            arcs: a1,
        }
        .reversed();
        let (f2, a2) = r.determinised(caps.max_states, steps, caps.max_steps)?;
        Ok(Dfa::normalise(f2, a2))
    }
}

impl Nfa {
    fn key(&self) -> u64 {
        let mut h = FxHasher::default();
        self.hash(&mut h);
        h.finish()
    }

    /// Eps-free, trimmed quotient by the coarsest bisimulation, numbered from invariant signatures.
    fn reduced(&self, steps: &mut u64) -> Nfa {
        if self.finals.is_empty() {
            return self.clone();
        }
        self.eps_free_reduced(steps)
    }

    fn eps_free_reduced(&self, steps: &mut u64) -> Nfa {
        let n = self.finals.len();
        if n == 0 {
            return self.clone();
        }
        let mut finals = vec![false; n];
        let mut arcs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n];
        let mut mark = vec![u32::MAX; n];
        for k in 0..n {
            let mut stack = vec![k as u32];
            mark[k] = k as u32;
            let mut row: Vec<(u32, u32)> = Vec::new();
            while let Some(c) = stack.pop() {
                finals[k] |= self.finals[c as usize];
                row.extend_from_slice(&self.arcs[c as usize]);
                for &m in &self.eps[c as usize] {
                    if mark[m as usize] != k as u32 {
                        mark[m as usize] = k as u32;
                        stack.push(m);
                    }
                }
            }
            *steps += row.len() as u64 + 1;
            row.sort_unstable();
            row.dedup();
            arcs[k] = row;
        }
        // trim: reachable from 0 and co-reachable
        let mut reach = vec![false; n];
        reach[0] = true;
        let mut stack = vec![0u32];
        while let Some(c) = stack.pop() {
            for &(_, m) in &arcs[c as usize] {
                if !reach[m as usize] {
                    reach[m as usize] = true;
                    stack.push(m);
                }
            }
        }
        let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
        for k in 0..n {
            if reach[k] {
                for &(_, m) in &arcs[k] {
                    rev[m as usize].push(k as u32);
                }
            }
        }
        let mut live: Vec<bool> = (0..n).map(|k| reach[k] && finals[k]).collect();
        let mut stack: Vec<u32> = (0..n as u32).filter(|&k| live[k as usize]).collect();
        while let Some(c) = stack.pop() {
            for &p in &rev[c as usize] {
                if !live[p as usize] {
                    live[p as usize] = true;
                    stack.push(p);
                }
            }
        }
        if !live[0] {
            return Nfa {
                finals: Vec::new(),
                eps: Vec::new(),
                arcs: Vec::new(),
            };
        }
        let nodes: Vec<usize> = (0..n).filter(|&k| live[k]).collect();
        for &k in &nodes {
            arcs[k].retain(|&(_, m)| live[m as usize]);
        }
        let eps = vec![Vec::new(); n];
        colour_quotient(&finals, &eps, &arcs, &nodes, steps)
    }
}

/// Quotient of `nodes` (node 0 among them, the start) by the coarsest bisimulation, eps as a label.
fn colour_quotient(
    finals: &[bool],
    eps: &[Vec<u32>],
    arcs: &[Vec<(u32, u32)>],
    nodes: &[usize],
    steps: &mut u64,
) -> Nfa {
    let n = finals.len();
    // Bisimulation by invariant hash colours; a collision merges states, which only grows the language.
    let mix =
        |h: u64, x: u64| -> u64 { (h ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29) };
    let mut color: Vec<u64> = vec![0; n];
    for &k in nodes {
        color[k] = 1 + u64::from(finals[k]);
    }
    let mut count = 0usize;
    let mut buf: Vec<(u32, u64)> = Vec::new();
    loop {
        let mut next = vec![0u64; n];
        for &k in nodes {
            buf.clear();
            buf.extend(arcs[k].iter().map(|&(x, m)| (x, color[m as usize])));
            buf.extend(eps[k].iter().map(|&m| (EPS, color[m as usize])));
            buf.sort_unstable();
            buf.dedup();
            let mut h = mix(0x51, color[k]);
            for &(x, c) in &buf {
                h = mix(mix(h, u64::from(x)), c);
            }
            next[k] = h;
            *steps += buf.len() as u64 + 1;
        }
        let distinct: rustc_hash::FxHashSet<u64> = nodes.iter().map(|&k| next[k]).collect();
        let nc = distinct.len();
        color = next;
        if nc == count {
            break;
        }
        count = nc;
    }
    let mut classes: Vec<u64> = nodes.iter().map(|&k| color[k]).collect();
    classes.sort_unstable();
    classes.dedup();
    let s0 = classes.binary_search(&color[0]).unwrap_or(0) as u32;
    let renum = |c: u64| -> u32 {
        let c = classes.binary_search(&c).unwrap_or(0) as u32;
        if c == s0 {
            0
        } else if c == 0 {
            s0
        } else {
            c
        }
    };
    let count = classes.len();
    let mut out = Nfa {
        finals: vec![false; count],
        eps: vec![Vec::new(); count],
        arcs: vec![Vec::new(); count],
    };
    let mut done = vec![false; count];
    for &k in nodes {
        let c = renum(color[k]) as usize;
        if done[c] {
            continue;
        }
        done[c] = true;
        out.finals[c] = finals[k];
        let mut row: Vec<(u32, u32)> = arcs[k]
            .iter()
            .map(|&(x, m)| (x, renum(color[m as usize])))
            .collect();
        row.sort_unstable();
        row.dedup();
        out.arcs[c] = row;
        let mut e: Vec<u32> = eps[k]
            .iter()
            .map(|&m| renum(color[m as usize]))
            .filter(|&m| m as usize != c)
            .collect();
        e.sort_unstable();
        e.dedup();
        out.eps[c] = e;
    }
    out
}

/// Whether the top layer (free input) can write some string of the eps-free NFA `a`.
fn writes_into_nfa(t: &Table, a: &Nfa) -> bool {
    if a.finals.is_empty() {
        return false;
    }
    let mut seen: rustc_hash::FxHashSet<(u32, u32)> = rustc_hash::FxHashSet::default();
    let mut stack = vec![(t.start, 0u32)];
    seen.insert((t.start, 0));
    while let Some((q, s)) = stack.pop() {
        if t.finals[q as usize] && a.finals[s as usize] {
            return true;
        }
        let mut next: Vec<(u32, u32)> = Vec::new();
        for &(_, to) in &t.eps_out[q as usize] {
            next.push((to, s));
        }
        for &s2 in &a.eps[s as usize] {
            next.push((q, s2));
        }
        let row = &t.by_out[q as usize];
        for &(o, s2) in &a.arcs[s as usize] {
            let lo = row.partition_point(|&(k, _, _)| k < o);
            for &(k, _, to) in &row[lo..] {
                if k != o {
                    break;
                }
                next.push((to, s2));
            }
        }
        for nn in next {
            if seen.insert(nn) {
                stack.push(nn);
            }
        }
    }
    false
}

/// A trimmed, minimal DFA in canonical (BFS by token) numbering. The empty language has no states.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Dfa {
    finals: Vec<bool>,
    /// Per state, `(token, to)` sorted by token.
    arcs: Vec<Vec<(u32, u32)>>,
}

impl Dfa {
    fn word(w: &[Token]) -> Dfa {
        let n = w.len() + 1;
        let mut arcs = vec![Vec::new(); n];
        for (i, &t) in w.iter().enumerate() {
            arcs[i].push((t, i as u32 + 1));
        }
        let mut finals = vec![false; n];
        finals[n - 1] = true;
        Dfa { finals, arcs }
    }

    fn is_empty(&self) -> bool {
        self.finals.is_empty()
    }

    pub fn states(&self) -> usize {
        self.finals.len()
    }

    fn step(&self, s: u32, t: u32) -> Option<u32> {
        let a = &self.arcs[s as usize];
        a.binary_search_by_key(&t, |&(k, _)| k).ok().map(|i| a[i].1)
    }

    fn key(&self) -> u64 {
        let mut h = FxHasher::default();
        self.hash(&mut h);
        h.finish()
    }

    /// Trim to co-reachable states, minimise (Moore refinement), and number canonically.
    fn normalise(finals: Vec<bool>, arcs: Vec<Vec<(u32, u32)>>) -> Dfa {
        let n = finals.len();
        // co-reachable
        let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
        for (s, a) in arcs.iter().enumerate() {
            for &(_, to) in a {
                rev[to as usize].push(s as u32);
            }
        }
        let mut live = finals.clone();
        let mut stack: Vec<u32> = (0..n as u32).filter(|&s| finals[s as usize]).collect();
        while let Some(s) = stack.pop() {
            for &p in &rev[s as usize] {
                if !live[p as usize] {
                    live[p as usize] = true;
                    stack.push(p);
                }
            }
        }
        if n == 0 || !live[0] {
            return Dfa {
                finals: Vec::new(),
                arcs: Vec::new(),
            };
        }
        let arcs: Vec<Vec<(u32, u32)>> = arcs
            .into_iter()
            .map(|a| a.into_iter().filter(|&(_, to)| live[to as usize]).collect())
            .collect();
        // Moore refinement over live states; dead states get class u32::MAX and are never targets.
        let mut class: Vec<u32> = (0..n)
            .map(|s| {
                if !live[s] {
                    u32::MAX
                } else {
                    u32::from(finals[s])
                }
            })
            .collect();
        let mut count = {
            let mut c: Vec<u32> = class.iter().copied().filter(|&c| c != u32::MAX).collect();
            c.sort_unstable();
            c.dedup();
            c.len()
        };
        loop {
            let mut sigs: FxHashMap<(u32, Vec<(u32, u32)>), u32> = FxHashMap::default();
            let mut next = vec![u32::MAX; n];
            for s in 0..n {
                if !live[s] {
                    continue;
                }
                let sig: Vec<(u32, u32)> = arcs[s]
                    .iter()
                    .map(|&(t, to)| (t, class[to as usize]))
                    .collect();
                let k = sigs.len() as u32;
                next[s] = *sigs.entry((class[s], sig)).or_insert(k);
            }
            let nc = sigs.len();
            class = next;
            if nc == count {
                break;
            }
            count = nc;
        }
        // canonical BFS numbering from the start's class
        let mut num: FxHashMap<u32, u32> = FxHashMap::default();
        let mut rep: Vec<usize> = Vec::new();
        num.insert(class[0], 0);
        rep.push(0);
        let mut out_f = Vec::new();
        let mut out_a = Vec::new();
        let mut i = 0;
        while i < rep.len() {
            let s = rep[i];
            i += 1;
            out_f.push(finals[s]);
            let mut a = Vec::with_capacity(arcs[s].len());
            for &(t, to) in &arcs[s] {
                let c = class[to as usize];
                let nn = num.len() as u32;
                let id = *num.entry(c).or_insert_with(|| {
                    rep.push(to as usize);
                    nn
                });
                a.push((t, id));
            }
            out_a.push(a);
        }
        Dfa {
            finals: out_f,
            arcs: out_a,
        }
    }
}

/// Why the backward screen could not decide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackStop {
    States,
    Steps,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackAnswer {
    Yes,
    No,
    Undecided(BackStop),
}

#[derive(Clone, Copy, Debug)]
pub struct BackCaps {
    /// Most subset states one pre-image may build.
    pub max_states: usize,
    /// Most NFA arcs one word may visit.
    pub max_steps: u64,
}

impl Default for BackCaps {
    fn default() -> Self {
        BackCaps {
            max_states: 200_000,
            max_steps: 50_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BackStats {
    pub preimages: u64,
    pub memo_hits: u64,
    pub max_states: usize,
    pub steps: u64,
    pub last_nodes: usize,
    pub last_subsets: usize,
}

pub struct BackScreen {
    tables: Vec<Rc<Table>>,
    /// Table id per layer (identical layers share an id).
    ids: Vec<usize>,
    caps: BackCaps,
    memo: Memo,
    pub stats: BackStats,
    /// Prototype: print each layer's pre-image size and time to stderr.
    pub trace: bool,
    /// `(m, L)`: words are pulled up to layer `m+1` as NFAs and met with `L`, what layers `0..=m` write.
    top: Option<(usize, Rc<Dfa>)>,
    /// Layers at or below this index are pulled up as NFAs; the result is minimised by double reversal.
    pub nfa_from: usize,
    /// Minimise each pre-image by double reversal instead of subset construction plus Moore.
    pub brz: bool,
    /// Keep every pre-image an NFA reduced by bisimulation; never determinise.
    pub bisim: bool,
    nmemo: NMemo,
    nmemo_arcs: usize,
}

impl BackScreen {
    pub fn new(layers: &[&dyn Layer], caps: BackCaps) -> BackScreen {
        let mut tables: Vec<Rc<Table>> = Vec::new();
        let mut by_key: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        let mut ids = Vec::new();
        for l in layers {
            let t = Table::read(*l);
            let mut h = FxHasher::default();
            t.hash(&mut h);
            let k = h.finish();
            let slot = by_key.entry(k).or_default();
            let found = slot.iter().copied().find(|&i| *tables[i] == t);
            let id = match found {
                Some(i) => i,
                None => {
                    tables.push(Rc::new(t));
                    slot.push(tables.len() - 1);
                    tables.len() - 1
                }
            };
            ids.push(id);
        }
        BackScreen {
            tables,
            ids,
            caps,
            memo: FxHashMap::default(),
            stats: BackStats::default(),
            trace: false,
            top: None,
            nfa_from: usize::MAX,
            brz: false,
            bisim: false,
            nmemo: FxHashMap::default(),
            nmemo_arcs: 0,
        }
    }

    /// Computes the language layers `0..=m` can write (word-independent) and switches each word to
    /// the meet. Returns `(layer, states, ms)` per layer.
    pub fn precompute_top(
        &mut self,
        m: usize,
        caps: BackCaps,
    ) -> Result<Vec<(usize, usize, f64)>, BackStop> {
        let uni = self.tables[self.ids[0]].uni;
        let mut l = Rc::new(Dfa {
            finals: vec![true],
            arcs: vec![(0..uni).map(|t| (t, 0)).collect()],
        });
        let mut trans: FxHashMap<usize, Table> = FxHashMap::default();
        let mut memo: FxHashMap<(usize, Rc<Dfa>), Rc<Dfa>> = FxHashMap::default();
        let mut log = Vec::new();
        for k in 0..=m.min(self.ids.len() - 1) {
            let id = self.ids[k];
            let t0 = std::time::Instant::now();
            if l.is_empty() {
                break;
            }
            if let Some(h) = memo.get(&(id, l.clone())) {
                l = h.clone();
            } else {
                let tt = trans
                    .entry(id)
                    .or_insert_with(|| self.tables[id].transposed());
                let mut steps = 0u64;
                let next = Rc::new(preimage(tt, &l, caps, &mut steps, &mut self.stats)?);
                memo.insert((id, l.clone()), next.clone());
                l = next;
            }
            log.push((k, l.states(), t0.elapsed().as_secs_f64() * 1e3));
            if self.trace {
                #[allow(clippy::print_stderr)]
                {
                    eprintln!(
                        "  F{k} t{id} states {} ms {:.2}",
                        l.states(),
                        t0.elapsed().as_secs_f64() * 1e3
                    );
                }
            }
        }
        self.top = Some((m, l));
        Ok(log)
    }

    /// Per layer: (table id, states, write-nothing arcs, writing arcs).
    pub fn describe(&self) -> Vec<(usize, usize, usize, usize)> {
        self.ids
            .iter()
            .map(|&id| {
                let t = &self.tables[id];
                (
                    id,
                    t.finals.len(),
                    t.eps_out.iter().map(Vec::len).sum(),
                    t.by_out.iter().map(Vec::len).sum(),
                )
            })
            .collect()
    }

    /// Distinct layer tables (identical copies counted once).
    pub fn distinct_tables(&self) -> usize {
        self.tables.len()
    }

    pub fn screen(&mut self, word: &[Token]) -> BackAnswer {
        let mut steps = 0u64;
        match self.run(word, &mut steps) {
            Ok(b) => {
                if b {
                    BackAnswer::Yes
                } else {
                    BackAnswer::No
                }
            }
            Err(e) => BackAnswer::Undecided(e),
        }
    }

    fn run(&mut self, word: &[Token], steps: &mut u64) -> Result<bool, BackStop> {
        if self.ids.is_empty() {
            return Ok(false);
        }
        if let Some((m, l)) = &self.top {
            let mut a = Nfa::word(word);
            for k in (m + 1..self.ids.len()).rev() {
                a = preimage_nfa(&self.tables[self.ids[k]], &a, self.caps.max_steps, steps)?;
                self.stats.max_states = self.stats.max_states.max(a.states());
                if a.finals.is_empty() {
                    return Ok(false);
                }
            }
            return Ok(meet(l, &a));
        }
        if self.memo.len() > 100_000 {
            self.memo.clear();
        }
        let n = self.ids.len();
        if self.bisim {
            if self.nmemo_arcs > 20_000_000 {
                self.nmemo.clear();
                self.nmemo_arcs = 0;
            }
            let mut a = Rc::new(Nfa::word(word));
            for k in (1..n).rev() {
                let id = self.ids[k];
                let key = (id, a.key());
                if let Some(hit) = self
                    .nmemo
                    .get(&key)
                    .and_then(|v| v.iter().find(|(f, _)| **f == *a))
                {
                    self.stats.memo_hits += 1;
                    a = hit.1.clone();
                } else {
                    let t0 = std::time::Instant::now();
                    let raw = preimage_nfa(&self.tables[id], &a, self.caps.max_steps, steps)?;
                    let raw_n = raw.states();
                    if raw_n > self.caps.max_states {
                        return Err(BackStop::States);
                    }
                    let pre_ms = t0.elapsed().as_secs_f64() * 1e3;
                    let next = Rc::new(raw.reduced(steps));
                    if *steps > self.caps.max_steps {
                        return Err(BackStop::Steps);
                    }
                    self.stats.preimages += 1;
                    self.stats.max_states = self.stats.max_states.max(next.states());
                    if self.trace {
                        #[allow(clippy::print_stderr)]
                        {
                            eprintln!(
                                "  B{k} t{id} in {} raw {raw_n} out {} arcs {} pre {pre_ms:.2} ms {:.2}",
                                a.states(),
                                next.states(),
                                next.arcs.iter().map(Vec::len).sum::<usize>(),
                                t0.elapsed().as_secs_f64() * 1e3
                            );
                        }
                    }
                    self.nmemo_arcs += next.arcs.iter().map(Vec::len).sum::<usize>()
                        + a.arcs.iter().map(Vec::len).sum::<usize>();
                    self.nmemo.entry(key).or_default().push((a, next.clone()));
                    a = next;
                }
                if a.finals.is_empty() {
                    return Ok(false);
                }
            }
            return Ok(writes_into_nfa(&self.tables[self.ids[0]], &a));
        }
        let mut top = n - 1;
        let mut a = if self.nfa_from < n {
            let mut na = Nfa::word(word);
            for k in (self.nfa_from.max(1)..n).rev() {
                na = preimage_nfa(&self.tables[self.ids[k]], &na, self.caps.max_steps, steps)?;
                if self.trace {
                    #[allow(clippy::print_stderr)]
                    {
                        eprintln!(
                            "  N{k} nodes {} eps {} arcs {} steps {}",
                            na.states(),
                            na.eps.iter().map(Vec::len).sum::<usize>(),
                            na.arcs.iter().map(Vec::len).sum::<usize>(),
                            *steps
                        );
                    }
                }
                if na.finals.is_empty() {
                    return Ok(false);
                }
            }
            top = self.nfa_from.max(1) - 1;
            let t0 = std::time::Instant::now();
            let nodes = na.states();
            let d = na.minimal(self.caps, steps)?;
            if self.trace {
                #[allow(clippy::print_stderr)]
                {
                    eprintln!(
                        "  NFA nodes {nodes} -> min {} ms {:.2}",
                        d.states(),
                        t0.elapsed().as_secs_f64() * 1e3
                    );
                }
            }
            if d.is_empty() {
                return Ok(false);
            }
            Rc::new(d)
        } else {
            Rc::new(Dfa::word(word))
        };
        for k in (1..=top).rev() {
            let id = self.ids[k];
            let key = (id, a.key());
            if let Some(hit) = self
                .memo
                .get(&key)
                .and_then(|v| v.iter().find(|(from, _)| **from == *a))
            {
                self.stats.memo_hits += 1;
                a = hit.1.clone();
            } else {
                let t0 = std::time::Instant::now();
                let r = if self.brz {
                    preimage_nfa(
                        &self.tables[id],
                        &Nfa::from_dfa(&a),
                        self.caps.max_steps,
                        steps,
                    )
                    .and_then(|na| na.minimal(self.caps, steps))
                } else {
                    preimage(&self.tables[id], &a, self.caps, steps, &mut self.stats)
                };
                if self.trace {
                    #[allow(clippy::print_stderr)]
                    {
                        eprintln!(
                            "  L{k} t{id} in {} nodes {} subsets {} steps {} ms {:.2} ok {}",
                            a.states(),
                            self.stats.last_nodes,
                            self.stats.last_subsets,
                            *steps,
                            t0.elapsed().as_secs_f64() * 1e3,
                            r.is_ok()
                        );
                    }
                }
                let next = Rc::new(r?);
                if self.trace {
                    #[allow(clippy::print_stderr)]
                    {
                        eprintln!(
                            "  L{k} t{id} in {} out {} ms {:.2}",
                            a.states(),
                            next.states(),
                            t0.elapsed().as_secs_f64() * 1e3
                        );
                    }
                }
                self.memo.entry(key).or_default().push((a, next.clone()));
                a = next;
            }
            if a.is_empty() {
                return Ok(false);
            }
        }
        Ok(writes_into(&self.tables[self.ids[0]], &a))
    }
}

/// Whether the top layer (free input) can write some string of `a`.
fn writes_into(t: &Table, a: &Dfa) -> bool {
    let mut seen: FxHashMap<(u32, u32), ()> = FxHashMap::default();
    let mut stack = vec![(t.start, 0u32)];
    seen.insert((t.start, 0), ());
    while let Some((q, s)) = stack.pop() {
        if t.finals[q as usize] && a.finals[s as usize] {
            return true;
        }
        let mut push = |n: (u32, u32), stack: &mut Vec<(u32, u32)>| {
            if seen.insert(n, ()).is_none() {
                stack.push(n);
            }
        };
        for &(_, to) in &t.eps_out[q as usize] {
            push((to, s), &mut stack);
        }
        for &(o, _, to) in &t.by_out[q as usize] {
            if let Some(s2) = a.step(s, o) {
                push((to, s2), &mut stack);
            }
        }
    }
    false
}

/// The pre-image NFA: nodes `(layer state, A state)`, interned lazily with cached successors.
struct Pre<'t> {
    t: &'t Table,
    a: &'t Dfa,
    ids: FxHashMap<(u32, u32), u32>,
    nodes: Vec<(u32, u32)>,
    succ: Vec<Option<Moves>>,
    eclo: Vec<Option<Moves>>,
    /// Nodes from which a final node is reachable (filled by [`Pre::trim`]).
    live: Vec<bool>,
    steps: u64,
}

impl Pre<'_> {
    fn intern(&mut self, n: (u32, u32)) -> u32 {
        if let Some(&i) = self.ids.get(&n) {
            return i;
        }
        let i = self.nodes.len() as u32;
        self.ids.insert(n, i);
        self.nodes.push(n);
        self.succ.push(None);
        self.eclo.push(None);
        i
    }

    /// `(input or EPS, node)` moves of node `n`.
    fn successors(&mut self, n: u32) -> Moves {
        if let Some(s) = &self.succ[n as usize] {
            return s.clone();
        }
        let (q, s) = self.nodes[n as usize];
        let (t, a) = (self.t, self.a);
        let mut out = Vec::new();
        for &(inp, to) in &t.eps_out[q as usize] {
            out.push((inp, (to, s)));
        }
        let row = &t.by_out[q as usize];
        for &(o, s2) in &a.arcs[s as usize] {
            let lo = row.partition_point(|&(k, _, _)| k < o);
            for &(k, inp, to) in &row[lo..] {
                if k != o {
                    break;
                }
                out.push((inp, (to, s2)));
            }
        }
        self.steps += out.len() as u64 + 1;
        let v: Vec<(u32, u32)> = out
            .into_iter()
            .map(|(inp, nn)| (inp, self.intern(nn)))
            .collect();
        let rc = Rc::new(v);
        self.succ[n as usize] = Some(rc.clone());
        rc
    }

    /// Explores every node reachable from `start` and marks the co-reachable ones live.
    fn trim(&mut self, start: u32, max_steps: u64) -> Result<(), BackStop> {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = vec![start];
        seen[start as usize] = true;
        let mut rev: Vec<Vec<u32>> = Vec::new();
        while let Some(n) = stack.pop() {
            if self.steps > max_steps {
                return Err(BackStop::Steps);
            }
            let sv = self.successors(n);
            if seen.len() < self.nodes.len() {
                seen.resize(self.nodes.len(), false);
            }
            if rev.len() < self.nodes.len() {
                rev.resize(self.nodes.len(), Vec::new());
            }
            for &(_, m) in sv.iter() {
                rev[m as usize].push(n);
                if !seen[m as usize] {
                    seen[m as usize] = true;
                    stack.push(m);
                }
            }
        }
        let n = self.nodes.len();
        rev.resize(n, Vec::new());
        let mut live = vec![false; n];
        let mut stack: Vec<u32> = Vec::new();
        for (k, &(q, s)) in self.nodes.iter().enumerate() {
            if self.t.finals[q as usize] && self.a.finals[s as usize] {
                live[k] = true;
                stack.push(k as u32);
            }
        }
        while let Some(m) = stack.pop() {
            self.steps += 1;
            for &p in &rev[m as usize] {
                if !live[p as usize] {
                    live[p as usize] = true;
                    stack.push(p);
                }
            }
        }
        self.live = live;
        Ok(())
    }

    /// The epsilon closure of one node, cached.
    fn eclose(&mut self, n: u32) -> Moves {
        if let Some(c) = &self.eclo[n as usize] {
            return c.clone();
        }
        let mut seen: rustc_hash::FxHashSet<u32> = rustc_hash::FxHashSet::default();
        seen.insert(n);
        let mut stack = vec![n];
        let mut all = Vec::new();
        while let Some(m) = stack.pop() {
            all.push((m, 0));
            self.steps += 1;
            for &(inp, k) in self.successors(m).iter() {
                if inp == EPS && self.live[k as usize] && seen.insert(k) {
                    stack.push(k);
                }
            }
        }
        all.sort_unstable();
        let rc = Rc::new(all);
        self.eclo[n as usize] = Some(rc.clone());
        rc
    }

    fn close(&mut self, set: Vec<u32>) -> Vec<u32> {
        let mut all: Vec<u32> = Vec::new();
        for n in set {
            let c = self.eclose(n);
            self.steps += c.len() as u64;
            all.extend(c.iter().map(|&(m, _)| m));
        }
        all.sort_unstable();
        all.dedup();
        all
    }
}

/// `{ x : (x, y) in t, y in a }` as a canonical DFA.
fn preimage(
    t: &Table,
    a: &Dfa,
    caps: BackCaps,
    steps: &mut u64,
    stats: &mut BackStats,
) -> Result<Dfa, BackStop> {
    stats.preimages += 1;
    let mut p = Pre {
        t,
        a,
        ids: FxHashMap::default(),
        nodes: Vec::new(),
        succ: Vec::new(),
        eclo: Vec::new(),
        live: Vec::new(),
        steps: 0,
    };
    let start = p.intern((t.start, 0));
    if let Err(e) = p.trim(start, caps.max_steps.saturating_sub(*steps)) {
        *steps += p.steps;
        return Err(e);
    }
    if !p.live[start as usize] {
        *steps += p.steps;
        return Ok(Dfa::normalise(Vec::new(), Vec::new()));
    }
    let s0 = p.close(vec![start]);
    let mut subsets: FxHashMap<Vec<u32>, u32> = FxHashMap::default();
    let mut order: Vec<Vec<u32>> = vec![s0.clone()];
    subsets.insert(s0, 0);
    let mut finals: Vec<bool> = Vec::new();
    let mut arcs: Vec<Vec<(u32, u32)>> = Vec::new();
    let mut i = 0;
    while i < order.len() {
        if *steps + p.steps > caps.max_steps {
            *steps += p.steps;
            stats.last_nodes = p.nodes.len();
            stats.last_subsets = order.len();
            return Err(BackStop::Steps);
        }
        let set = order[i].clone();
        i += 1;
        let fin = set.iter().any(|&n| {
            let (q, s) = p.nodes[n as usize];
            t.finals[q as usize] && a.finals[s as usize]
        });
        let mut moves: Vec<(u32, u32)> = Vec::new();
        for &n in &set {
            for &(inp, m) in p.successors(n).iter() {
                if inp != EPS && p.live[m as usize] {
                    moves.push((inp, m));
                }
            }
        }
        p.steps += moves.len() as u64;
        moves.sort_unstable();
        moves.dedup();
        let mut row = Vec::new();
        let mut j = 0;
        while j < moves.len() {
            let tok = moves[j].0;
            let mut targets = Vec::new();
            while j < moves.len() && moves[j].0 == tok {
                targets.push(moves[j].1);
                j += 1;
            }
            let closed = p.close(targets);
            let nid = match subsets.get(&closed) {
                Some(&d) => d,
                None => {
                    if order.len() >= caps.max_states {
                        *steps += p.steps;
                        stats.last_nodes = p.nodes.len();
                        stats.last_subsets = order.len();
                        return Err(BackStop::States);
                    }
                    let d = order.len() as u32;
                    subsets.insert(closed.clone(), d);
                    order.push(closed);
                    d
                }
            };
            row.push((tok, nid));
        }
        finals.push(fin);
        arcs.push(row);
    }
    *steps += p.steps;
    stats.last_nodes = p.nodes.len();
    stats.last_subsets = order.len();
    stats.max_states = stats.max_states.max(order.len());
    stats.steps += p.steps;
    Ok(Dfa::normalise(finals, arcs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cascade::product::{Outcome, Product, ProductScratch, Request};
    use crate::cascade::tests::{gen_instance, Rng};
    use crate::cascade::NfaLayer;

    fn probe(refs: &[&dyn Layer], word: &[Token]) -> bool {
        let product = Product::new(refs).unwrap();
        let mut scratch = ProductScratch::new(refs.len());
        match product.run(&mut scratch, &Request::new(word, 0)) {
            Outcome::Complete { graph, .. } => graph.start.is_some(),
            Outcome::Incomplete { stop, .. } => panic!("probe incomplete: {stop:?}"),
        }
    }

    #[test]
    fn backward_equals_probe_on_random_stacks_with_repeated_layers() {
        let mut rng = Rng(0x0949_0949_5eed_0001);
        let (mut compared, mut yes, mut hits, mut undecided) = (0u64, 0u64, 0u64, 0u64);
        let (mut met, mut met_undecided) = (0u64, 0u64);
        let (mut alts, mut alt_undecided) = (0u64, 0u64);
        for inst in 0..600 {
            let uni = 3 + rng.below(3) as u32;
            let mut layers = gen_instance(&mut rng, uni);
            for l in &mut layers {
                for a in &mut l.arcs {
                    a.e = 0;
                }
            }
            let mut built: Vec<NfaLayer> = layers.iter().map(|l| l.build(uni)).collect();
            // repeat a block of middle layers, like the copies of an unordered stratum
            if inst % 2 == 0 && built.len() >= 3 {
                let block: Vec<NfaLayer> = built[1..3].to_vec();
                for _ in 0..3 {
                    for (o, l) in block.iter().enumerate() {
                        built.insert(1 + o, l.clone());
                    }
                }
            }
            let refs: Vec<&dyn Layer> = built.iter().map(|b| b as &dyn Layer).collect();
            let mut back = BackScreen::new(
                &refs,
                BackCaps {
                    max_states: 20_000,
                    max_steps: 5_000_000,
                },
            );
            let mut meet = BackScreen::new(
                &refs,
                BackCaps {
                    max_states: 20_000,
                    max_steps: 5_000_000,
                },
            );
            let mut alt = BackScreen::new(
                &refs,
                BackCaps {
                    max_states: 20_000,
                    max_steps: 5_000_000,
                },
            );
            alt.brz = inst % 3 != 0;
            alt.bisim = inst % 3 == 2;
            alt.nfa_from = if inst % 3 == 2 {
                usize::MAX
            } else {
                rng.below(refs.len() as u64 + 1) as usize
            };
            let m = rng.below(refs.len() as u64) as usize;
            let top_ok = meet
                .precompute_top(
                    m,
                    BackCaps {
                        max_states: 20_000,
                        max_steps: 50_000_000,
                    },
                )
                .is_ok();
            let mut words: Vec<Vec<Token>> = vec![Vec::new()];
            for _ in 0..40 {
                let n = rng.below(6) as usize;
                words.push((0..n).map(|_| rng.below(uni as u64) as u32).collect());
            }
            for w in words {
                let expect = probe(&refs, &w);
                for _ in 0..2 {
                    compared += 1;
                    match back.screen(&w) {
                        BackAnswer::Yes => {
                            yes += 1;
                            assert!(expect, "backward yes, probe no: inst {inst} word {w:?}");
                        }
                        BackAnswer::No => {
                            assert!(!expect, "backward no, probe yes: inst {inst} word {w:?}")
                        }
                        BackAnswer::Undecided(_) => undecided += 1,
                    }
                }
                alts += 1;
                match alt.screen(&w) {
                    BackAnswer::Yes => assert!(expect, "alt yes, probe no: inst {inst} word {w:?}"),
                    BackAnswer::No => assert!(!expect, "alt no, probe yes: inst {inst} word {w:?}"),
                    BackAnswer::Undecided(_) => alt_undecided += 1,
                }
                if top_ok {
                    met += 1;
                    match meet.screen(&w) {
                        BackAnswer::Yes => {
                            assert!(expect, "meet yes, probe no: inst {inst} m {m} word {w:?}")
                        }
                        BackAnswer::No => {
                            assert!(!expect, "meet no, probe yes: inst {inst} m {m} word {w:?}")
                        }
                        BackAnswer::Undecided(_) => met_undecided += 1,
                    }
                }
            }
            hits += back.stats.memo_hits;
        }
        eprintln!("compared {compared} yes {yes} undecided {undecided} memo hits {hits}");
        eprintln!("met {met} undecided {met_undecided}");
        assert!(
            alt_undecided * 50 < alts,
            "alt undecided {alt_undecided} of {alts}"
        );
        assert!(met > 10_000, "too few meet comparisons: {met}");
        assert!(
            met_undecided * 50 < met,
            "meet undecided {met_undecided} of {met}"
        );
        assert!(
            undecided * 50 < compared,
            "undecided {undecided} of {compared}"
        );
        assert!(yes > 1000, "too few accepted: {yes} of {compared}");
        assert!(hits > 1000, "memo never hit: {hits}");
    }
}
