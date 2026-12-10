//! The edit ball: every spelling within `k` unit-level edits of a word, as a finite automaton on the surface tape.

use rustc_hash::FxHashMap;

use crate::layer::{ReduceScratch, Token, TokenNfa};

/// A finite language on the surface tape: a candidate ball, or the survivors of one.
pub struct Ball {
    pub(super) nfa: TokenNfa,
}

impl Ball {
    pub fn states(&self) -> usize {
        self.nfa.states()
    }

    /// The largest token on any arc, if there is one.
    pub(super) fn max_token(&self) -> Option<Token> {
        self.nfa.arcs.iter().map(|&(t, _)| t).max()
    }

    /// Every string in token order, or `None` past `limit` strings or `max_len` tokens.
    pub fn strings(&self, limit: usize, max_len: usize) -> Option<Vec<Vec<Token>>> {
        let mut out = Vec::new();
        if self.nfa.is_empty() {
            return Some(out);
        }
        let mut cur = Vec::new();
        let ok = walk(&self.nfa, &[0], &mut cur, &mut out, limit, max_len);
        ok.then_some(out)
    }
}

fn walk(
    n: &TokenNfa,
    set: &[u32],
    cur: &mut Vec<Token>,
    out: &mut Vec<Vec<Token>>,
    limit: usize,
    max_len: usize,
) -> bool {
    if set.iter().any(|&s| n.finals[s as usize]) {
        if out.len() >= limit {
            return false;
        }
        out.push(cur.clone());
    }
    if cur.len() >= max_len {
        return set.iter().all(|&s| n.row(s).is_empty());
    }
    let mut syms: Vec<u32> = set
        .iter()
        .flat_map(|&s| n.row(s).iter().map(|&(x, _)| x))
        .collect();
    syms.sort_unstable();
    syms.dedup();
    for x in syms {
        let mut next: Vec<u32> = set
            .iter()
            .flat_map(|&s| {
                n.row(s)
                    .iter()
                    .filter(move |&&(y, _)| y == x)
                    .map(|&(_, t)| t)
            })
            .collect();
        next.sort_unstable();
        next.dedup();
        cur.push(x);
        let ok = walk(n, &next, cur, out, limit, max_len);
        cur.pop();
        if !ok {
            return false;
        }
    }
    true
}

/// Edit ball construction over units (a unit is a base letter and its marks, as a token string).
pub mod build {
    use super::*;

    struct UnitNfa {
        /// `arcs[s]` = `(unit index, to)`
        arcs: Vec<Vec<(u32, u32)>>,
        finals: Vec<bool>,
    }

    /// The words within `k` edits of `word`.
    pub fn edit_ball(word: &[Vec<Token>], alphabet: &[Vec<Token>], k: u8) -> Ball {
        let mut table: Vec<Vec<Token>> = Vec::new();
        let mut index: FxHashMap<Vec<Token>, u32> = FxHashMap::default();
        let mut id_of = |u: &Vec<Token>, table: &mut Vec<Vec<Token>>| -> u32 {
            *index.entry(u.clone()).or_insert_with(|| {
                table.push(u.clone());
                table.len() as u32 - 1
            })
        };
        let alpha: Vec<u32> = alphabet.iter().map(|u| id_of(u, &mut table)).collect();
        let mut nfa = UnitNfa {
            arcs: Vec::new(),
            finals: Vec::new(),
        };
        for (i, u) in word.iter().enumerate() {
            let id = id_of(u, &mut table);
            nfa.arcs.push(vec![(id, i as u32 + 1)]);
            nfa.finals.push(false);
        }
        nfa.arcs.push(Vec::new());
        nfa.finals.push(true);
        for _ in 0..k {
            nfa = edit1(&nfa, &alpha, &table);
        }
        expand(&nfa, &table)
    }

    fn edit1(n: &UnitNfa, alpha: &[u32], table: &[Vec<Token>]) -> UnitNfa {
        let ns = n.arcs.len();
        let id = |s: usize, c: usize| (s * 2 + c) as u32;
        let mut arcs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); ns * 2];
        let mut finals: Vec<bool> = (0..ns * 2).map(|i| n.finals[i / 2]).collect();
        let mut eps1: Vec<Vec<u32>> = vec![Vec::new(); ns * 2];
        let base = |u: u32| table[u as usize][0];
        let mut mid: FxHashMap<(u32, u32), u32> = FxHashMap::default();
        for s in 0..ns {
            for c in 0..2 {
                for &(u, t) in &n.arcs[s] {
                    arcs[id(s, c) as usize].push((u, id(t as usize, c)));
                }
            }
            for &v in alpha {
                arcs[id(s, 0) as usize].push((v, id(s, 1)));
            }
            for &(u, t) in &n.arcs[s] {
                eps1[id(s, 0) as usize].push(id(t as usize, 1));
                for &v in alpha {
                    if base(v) != base(u) {
                        arcs[id(s, 0) as usize].push((v, id(t as usize, 1)));
                    }
                }
                for &(u2, t2) in &n.arcs[t as usize] {
                    if table[u as usize] != table[u2 as usize] {
                        let key = (u, t2);
                        let m = *mid.entry(key).or_insert_with(|| {
                            arcs.push(vec![(u, id(t2 as usize, 1))]);
                            finals.push(false);
                            eps1.push(Vec::new());
                            arcs.len() as u32 - 1
                        });
                        arcs[id(s, 0) as usize].push((u2, m));
                    }
                }
            }
        }
        for s in 0..ns * 2 {
            let es = eps1[s].clone();
            for e in es {
                let add = arcs[e as usize].clone();
                arcs[s].extend(add);
                if finals[e as usize] {
                    finals[s] = true;
                }
            }
        }
        for row in &mut arcs {
            row.sort_unstable();
            row.dedup();
        }
        UnitNfa { arcs, finals }
    }

    fn expand(n: &UnitNfa, table: &[Vec<Token>]) -> Ball {
        let mut arcs: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n.arcs.len()];
        let mut finals = n.finals.clone();
        for s in 0..n.arcs.len() {
            for &(u, t) in &n.arcs[s] {
                let toks = &table[u as usize];
                let mut from = s as u32;
                for (i, &tok) in toks.iter().enumerate() {
                    let to = if i + 1 == toks.len() {
                        t
                    } else {
                        arcs.push(Vec::new());
                        finals.push(false);
                        arcs.len() as u32 - 1
                    };
                    arcs[from as usize].push((tok, to));
                    from = to;
                }
            }
        }
        let mut sc = ReduceScratch::default();
        sc.begin();
        for s in 0..arcs.len() {
            let from = sc.arcs.len();
            sc.arcs.extend(arcs[s].iter().copied());
            sc.close_node(finals[s], sc.eps.len(), from);
        }
        let mut work = 0u64;
        let nfa = sc
            .reduce(&mut work, (u64::MAX, u64::MAX), None)
            .unwrap_or_else(|_| TokenNfa::empty());
        Ball { nfa }
    }
}
