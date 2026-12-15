//! Which `(top state, last-layer state)` pairs of the fused search can reach an accepting pair for some word, built once per table pair.

use super::table::{Table, EPS};
use crate::layer::SetOut;

/// A bitset over `top state x last state`: set when some word lets the pair reach a pair of two final states.
pub(super) struct CoReach {
    n1: usize,
    live: Vec<u64>,
    pub(super) live_count: usize,
}

/// Most `top x last` pairs the build considers; a bigger product is left unpruned.
const MAX_PAIRS: usize = 1 << 26;

impl CoReach {
    pub(super) fn is_live(&self, q0: u32, q1: u32) -> bool {
        let i = q0 as usize * self.n1 + q1 as usize;
        self.live[i >> 6] >> (i & 63) & 1 == 1
    }

    pub(super) fn bytes(&self) -> u64 {
        self.live.len() as u64 * 8
    }

    pub(super) fn build(top: &Table, last: &Table) -> Option<CoReach> {
        let n0 = top.finals.len();
        let n1 = last.finals.len();
        if n0 == 0 || n1 == 0 || n0.checked_mul(n1)? > MAX_PAIRS {
            return None;
        }
        // reverse of the top layer: by target, who moves there writing nothing / writing a token
        let mut quiet_rev: Vec<Vec<u32>> = vec![Vec::new(); n0];
        let mut write_rev: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n0];
        for q in 0..n0 {
            for &(_, to) in &top.quiet[q] {
                quiet_rev[to as usize].push(q as u32);
            }
            for &(k, _, to) in &top.narrow[q] {
                write_rev[to as usize].push((k, q as u32));
            }
            for a in &top.wide[q] {
                let set = match a.out {
                    SetOut::Same => a.input,
                    SetOut::Any(r) => r,
                    SetOut::Eps => continue,
                };
                if set == EPS {
                    continue;
                }
                for x in top.labels.members(set) {
                    write_rev[a.to as usize].push((x, q as u32));
                }
            }
        }
        for v in quiet_rev.iter_mut() {
            v.sort_unstable();
            v.dedup();
        }
        for v in write_rev.iter_mut() {
            v.sort_unstable();
            v.dedup();
        }
        // reverse of the last layer: by target, `(input label or EPS, from)` of every arc that writes something or nothing
        let mut last_rev: Vec<Vec<(u32, u32)>> = vec![Vec::new(); n1];
        for q in 0..n1 {
            for &(inp, to) in &last.quiet[q] {
                last_rev[to as usize].push((inp, q as u32));
            }
            for &(_, inp, to) in &last.narrow[q] {
                last_rev[to as usize].push((inp, q as u32));
            }
            for w in &last.wide[q] {
                if !matches!(w.out, SetOut::Eps) {
                    last_rev[w.to as usize].push((w.input, q as u32));
                }
            }
        }
        for v in last_rev.iter_mut() {
            v.sort_unstable();
            v.dedup();
        }
        let total = n0 * n1;
        let mut live = vec![0u64; total.div_ceil(64)];
        let mut work: Vec<(u32, u32)> = Vec::new();
        let mark = |live: &mut Vec<u64>, work: &mut Vec<(u32, u32)>, a: u32, b: u32| {
            let i = a as usize * n1 + b as usize;
            if live[i >> 6] >> (i & 63) & 1 == 0 {
                live[i >> 6] |= 1 << (i & 63);
                work.push((a, b));
            }
        };
        for q0 in 0..n0 {
            if top.finals[q0] {
                for q1 in 0..n1 {
                    if last.finals[q1] {
                        mark(&mut live, &mut work, q0 as u32, q1 as u32);
                    }
                }
            }
        }
        let mut live_count = 0usize;
        while let Some((t0, t1)) = work.pop() {
            live_count += 1;
            for &f0 in &quiet_rev[t0 as usize] {
                mark(&mut live, &mut work, f0, t1);
            }
            let writers = &write_rev[t0 as usize];
            for &(inp, f1) in &last_rev[t1 as usize] {
                if inp == EPS {
                    mark(&mut live, &mut work, t0, f1);
                } else if !last.labels.is_set(inp) {
                    let lo = writers.partition_point(|&(k, _)| k < inp);
                    for &(k, f0) in &writers[lo..] {
                        if k != inp {
                            break;
                        }
                        mark(&mut live, &mut work, f0, f1);
                    }
                } else {
                    for &(k, f0) in writers {
                        if last.labels.contains(inp, k) {
                            mark(&mut live, &mut work, f0, f1);
                        }
                    }
                }
            }
        }
        Some(CoReach {
            n1,
            live,
            live_count,
        })
    }
}
