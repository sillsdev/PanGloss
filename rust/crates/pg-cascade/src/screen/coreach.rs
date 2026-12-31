//! The pairs of the fused search that can reach two final states whatever the word, one bit each (#1170).

use rustc_hash::FxHashMap;

use super::table::{Table, EPS};
use crate::budget::{BuildMeter, BuildRefused};
use crate::layer::SetOut;

/// A [`CoReach`] with equal rows, then equal columns, stored once.
pub(super) struct DedupedCoReach {
    pub(super) row_ids: Vec<u32>,
    pub(super) col_ids: Vec<u32>,
    pub(super) rows: usize,
    pub(super) cols: usize,
    /// `rows x cols` bits, row by row.
    pub(super) bits: Vec<u64>,
}

fn bit(words: &[u64], i: usize) -> bool {
    words[i >> 6] >> (i & 63) & 1 == 1
}

fn set_bit(words: &mut [u64], i: usize) {
    words[i >> 6] |= 1 << (i & 63);
}

/// The id of `key` among the distinct keys, in order of first appearance.
fn intern(seen: &mut FxHashMap<Vec<u64>, u32>, key: Vec<u64>) -> u32 {
    let next = seen.len() as u32;
    *seen.entry(key).or_insert(next)
}

/// A bitset over `top state x last state`: set when some word lets the pair reach a pair of two final states.
pub(super) struct CoReach {
    n1: usize,
    live: Vec<u64>,
}

impl CoReach {
    #[cfg(test)]
    pub(super) fn from_raw_parts(n1: usize, live: Vec<u64>) -> Self {
        Self { n1, live }
    }

    fn row(&self, q0: usize) -> Vec<u64> {
        let (off, n1) = (q0 * self.n1, self.n1);
        let mut row = vec![0u64; n1.div_ceil(64)];
        let shift = off & 63;
        for (w, out) in row.iter_mut().enumerate() {
            let at = (off >> 6) + w;
            *out = self.live[at] >> shift;
            if shift != 0 && at + 1 < self.live.len() {
                *out |= self.live[at + 1] << (64 - shift);
            }
        }
        if n1 & 63 != 0 {
            if let Some(tail) = row.last_mut() {
                *tail &= (1 << (n1 & 63)) - 1;
            }
        }
        row
    }

    pub(super) fn dedup(&self, n0: usize) -> DedupedCoReach {
        let mut seen_rows = FxHashMap::default();
        let row_ids: Vec<u32> = (0..n0)
            .map(|q0| intern(&mut seen_rows, self.row(q0)))
            .collect();
        let rows = seen_rows.len();
        let mut unique = vec![Vec::new(); rows];
        for (row, id) in seen_rows {
            unique[id as usize] = row;
        }
        let mut seen_cols = FxHashMap::default();
        let col_ids: Vec<u32> = (0..self.n1)
            .map(|c| {
                let mut col = vec![0u64; rows.div_ceil(64)];
                for (r, row) in unique.iter().enumerate() {
                    if bit(row, c) {
                        set_bit(&mut col, r);
                    }
                }
                intern(&mut seen_cols, col)
            })
            .collect();
        let cols = seen_cols.len();
        let mut bits = vec![0u64; (rows * cols).div_ceil(64)];
        for (col, id) in seen_cols {
            for r in 0..rows {
                if bit(&col, r) {
                    set_bit(&mut bits, r * cols + id as usize);
                }
            }
        }
        DedupedCoReach {
            row_ids,
            col_ids,
            rows,
            cols,
            bits,
        }
    }

    /// The full bitset of `d`, whose ids the caller has checked against `rows` and `cols`.
    pub(super) fn expand(d: &DedupedCoReach) -> Self {
        let n1 = d.col_ids.len();
        let row_words = n1.div_ceil(64);
        let mut unique = vec![0u64; d.rows * row_words];
        for r in 0..d.rows {
            let row = &mut unique[r * row_words..][..row_words];
            for (c, &id) in d.col_ids.iter().enumerate() {
                if bit(&d.bits, r * d.cols + id as usize) {
                    set_bit(row, c);
                }
            }
        }
        let mut live = vec![0u64; (d.row_ids.len() * n1).div_ceil(64)];
        for (q0, &id) in d.row_ids.iter().enumerate() {
            let off = q0 * n1;
            let shift = off & 63;
            let row = &unique[id as usize * row_words..][..row_words];
            for (w, &word) in row.iter().enumerate() {
                let at = (off >> 6) + w;
                live[at] |= word << shift;
                if shift != 0 && at + 1 < live.len() {
                    live[at + 1] |= word >> (64 - shift);
                }
            }
        }
        Self { n1, live }
    }

    pub(super) fn is_live(&self, q0: u32, q1: u32) -> bool {
        let i = q0 as usize * self.n1 + q1 as usize;
        self.live[i >> 6] >> (i & 63) & 1 == 1
    }

    #[cfg(test)]
    pub(super) fn pairs(&self, n0: usize) -> impl Iterator<Item = (u32, u32, bool)> + '_ {
        let n1 = self.n1;
        (0..n0 as u32).flat_map(move |a| (0..n1 as u32).map(move |b| (a, b, self.is_live(a, b))))
    }

    /// A table that drops every pair: the search must then find nothing, so a comparison with the real table has teeth.
    #[cfg(test)]
    pub(super) fn all_dead(n0: usize, n1: usize) -> CoReach {
        CoReach {
            n1,
            live: vec![0; (n0 * n1).div_ceil(64)],
        }
    }

    /// `Err` once the build passes the meter's limits or is interrupted; nothing is kept then.
    pub(super) fn build(
        top: &Table,
        last: &Table,
        meter: &mut BuildMeter,
    ) -> Result<CoReach, BuildRefused> {
        const WHAT: &str = "the screen's co-reachability table";
        let n0 = top.finals.len();
        let n1 = last.finals.len();
        let total = (n0 as u64).saturating_mul(n1 as u64);
        let arcs = |t: &Table| -> u64 {
            (t.quiet.iter().map(Vec::len).sum::<usize>()
                + t.narrow.iter().map(Vec::len).sum::<usize>()
                + t.wide.iter().map(Vec::len).sum::<usize>()) as u64
        };
        // the bitset, the worklist of one pair per live pair at worst, and the reverse lists (one 8-byte entry per arc and member)
        meter.charge_bytes(
            total / 8 + total.min(u64::from(u32::MAX)) * 8 + (arcs(top) + arcs(last)) * 16,
            WHAT,
        )?;
        meter.charge_steps(arcs(top) + arcs(last) + (n0 + n1) as u64, WHAT)?;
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
                let members = u64::from(top.labels.len_of(set));
                meter.charge_bytes(members * 8, WHAT)?;
                meter.charge_steps(members, WHAT)?;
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
        while let Some((t0, t1)) = work.pop() {
            meter.charge_steps(
                1 + (quiet_rev[t0 as usize].len() + last_rev[t1 as usize].len()) as u64,
                WHAT,
            )?;
            for &f0 in &quiet_rev[t0 as usize] {
                mark(&mut live, &mut work, f0, t1);
            }
            let writers = &write_rev[t0 as usize];
            for &(inp, f1) in &last_rev[t1 as usize] {
                if inp == EPS {
                    mark(&mut live, &mut work, t0, f1);
                } else if !last.labels.is_set(inp) {
                    meter.charge_steps(1, WHAT)?;
                    let lo = writers.partition_point(|&(k, _)| k < inp);
                    for &(k, f0) in &writers[lo..] {
                        if k != inp {
                            break;
                        }
                        mark(&mut live, &mut work, f0, f1);
                    }
                } else {
                    meter.charge_steps(writers.len() as u64, WHAT)?;
                    for &(k, f0) in writers {
                        if last.labels.contains(inp, k) {
                            mark(&mut live, &mut work, f0, f1);
                        }
                    }
                }
            }
        }
        Ok(CoReach { n1, live })
    }
}
