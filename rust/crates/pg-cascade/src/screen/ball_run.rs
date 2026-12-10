//! The ball screen: a backward pre-image pass then a forward image pass, giving exactly `ball ∩ Range(L0 .. Ln)`.

use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::ball::Ball;
use super::{ReduceStop, Screen, ScreenReason, Table, EPS};
use crate::layer::TokenNfa;

/// Nodes the forward product visits between two polls of the stop test.
const POLL_NODES: usize = 256;

/// What a ball screen found.
pub enum BallOutcome {
    /// `ball ∩ range`, possibly empty; empty is a proven `no` for every candidate.
    Survivors(Ball),
    /// A cap or a refusal stopped the screen before it proved anything; no candidate is excluded.
    Undecided(ScreenReason),
    /// The caller's stop test ended the run.
    Stopped,
}

/// Why a ball run ended early.
enum Halt {
    Reason(ScreenReason),
    Stopped,
}

impl From<ScreenReason> for Halt {
    fn from(r: ScreenReason) -> Self {
        Halt::Reason(r)
    }
}

impl Screen {
    /// The candidates of `ball` the layers write; a cap gives `Undecided` for the whole ball, `stop(steps)` ends it, nothing is kept.
    pub fn screen_ball(&mut self, ball: &Ball, stop: &mut dyn FnMut(u64) -> bool) -> BallOutcome {
        if let Some(r) = self.refusal {
            self.stats.undecided += 1;
            return BallOutcome::Undecided(r);
        }
        if ball
            .max_token()
            .is_some_and(|t| t as usize >= self.universe)
        {
            self.stats.undecided += 1;
            return BallOutcome::Undecided(ScreenReason::TokenOutsideAlphabet);
        }
        let mut steps = 0u64;
        let out = self.ball_run(&ball.nfa, &mut steps, stop);
        self.stats.steps += steps;
        match out {
            Ok(nfa) => BallOutcome::Survivors(Ball { nfa }),
            Err(Halt::Reason(r)) => {
                self.stats.undecided += 1;
                BallOutcome::Undecided(r)
            }
            Err(Halt::Stopped) => BallOutcome::Stopped,
        }
    }

    fn ball_run(
        &mut self,
        ball: &TokenNfa,
        steps: &mut u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<TokenNfa, Halt> {
        if ball.is_empty() {
            return Ok(TokenNfa::empty());
        }
        let layers = self.ids.len();
        // `kept[j]` is the language the layers below tape `j` may write and the ball still reaches.
        let mut kept: Vec<Option<Rc<TokenNfa>>> = vec![None; layers + 1];
        let top = Rc::new(ball.clone());
        kept[layers] = Some(Rc::clone(&top));
        let mut a = top;
        let mut k = layers - 1;
        let plan = Arc::clone(&self.plan);
        for b in plan.iter() {
            a = self.ball_block(&b.unit, a, b.reps, k, &mut kept, steps, stop)?;
            k -= b.unit.len() * b.reps;
            if a.is_empty() {
                return Ok(TokenNfa::empty());
            }
        }
        let mut f = universal(self.universe as u32);
        for j in 0..layers {
            if stop(*steps) {
                return Err(Halt::Stopped);
            }
            let above = kept[j + 1]
                .as_ref()
                .expect("every tape above layer 0 has a backward language");
            f = self.image(self.ids[j], &f, above, steps, stop)?;
            if f.is_empty() {
                return Ok(f);
            }
        }
        Ok(f)
    }

    /// One block of the backward pass; the language after each layer goes to `kept`. `k` is the top layer index.
    #[allow(clippy::too_many_arguments)]
    fn ball_block(
        &mut self,
        unit: &[usize],
        a: Rc<TokenNfa>,
        reps: usize,
        k: usize,
        kept: &mut [Option<Rc<TokenNfa>>],
        steps: &mut u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<Rc<TokenNfa>, Halt> {
        let u = unit.len();
        let layer_at = |rep: usize, m: usize| k - rep * u - m;
        let mut seen: Vec<Rc<TokenNfa>> = vec![Rc::clone(&a)];
        let mut recs: Vec<Vec<Rc<TokenNfa>>> = Vec::new();
        let mut index: FxHashMap<u64, Vec<usize>> = FxHashMap::default();
        index.entry(super::key(&a)).or_default().push(0);
        let mut bytes = self.stats.table_bytes + a.bytes();
        loop {
            let t = seen.len();
            let mut cur = Rc::clone(&seen[t - 1]);
            let mut inter = Vec::with_capacity(u);
            for (m, &id) in unit.iter().enumerate() {
                if stop(*steps) {
                    return Err(Halt::Stopped);
                }
                let next = Rc::new(self.step(id, &cur, steps)?);
                kept[layer_at(t - 1, m)] = Some(Rc::clone(&next));
                inter.push(Rc::clone(&next));
                cur = next;
                if cur.is_empty() {
                    return Ok(cur);
                }
            }
            recs.push(inter);
            if t == reps {
                return Ok(cur);
            }
            let h = super::key(&cur);
            if let Some(i) = index
                .get(&h)
                .and_then(|v| v.iter().copied().find(|&i| *seen[i] == *cur))
            {
                // the block repeats with period `p` from copy `i`: later copies reuse the recorded languages
                let p = t - i;
                self.stats.cycle_skips += 1;
                for rep in t + 1..=reps {
                    let src = i + 1 + ((rep - 1 - i) % p);
                    for m in 0..u {
                        kept[layer_at(rep - 1, m)] = Some(Rc::clone(&recs[src - 1][m]));
                    }
                }
                return Ok(recs[i + 1 + ((reps - 1 - i) % p) - 1][u - 1].clone());
            }
            bytes += cur.bytes();
            if bytes > self.caps.max_bytes {
                return Err(ScreenReason::ByteCap.into());
            }
            index.entry(h).or_default().push(t);
            seen.push(cur);
        }
    }

    /// `image_t(f) ∩ b`: the strings of `b` that layer table `table` writes from some string of `f`.
    fn image(
        &mut self,
        table: usize,
        f: &TokenNfa,
        b: &TokenNfa,
        steps: &mut u64,
        stop: &mut dyn FnMut(u64) -> bool,
    ) -> Result<TokenNfa, Halt> {
        let t: &Table = &self.tables[table];
        let caps = self.caps;
        let held = self.stats.table_bytes + f.bytes() + b.bytes();
        let reduce = &mut self.scratch.reduce;
        let mut ids: FxHashMap<(u32, u32, u32), u32> = FxHashMap::default();
        let mut nodes: Vec<(u32, u32, u32)> = vec![(t.start, 0, 0)];
        ids.insert((t.start, 0, 0), 0);
        reduce.begin();
        let mut entry_bytes = 0u64;
        let mut i = 0;
        let mut ev: Vec<u32> = Vec::new();
        let mut av: Vec<(u32, u32)> = Vec::new();
        while i < nodes.len() {
            if *steps > caps.max_steps {
                return Err(ScreenReason::StepCap.into());
            }
            if nodes.len() > caps.max_states {
                return Err(ScreenReason::StateCap.into());
            }
            if held + nodes.len() as u64 * 80 + entry_bytes > caps.max_bytes {
                return Err(ScreenReason::ByteCap.into());
            }
            if i.is_multiple_of(POLL_NODES) && stop(*steps) {
                return Err(Halt::Stopped);
            }
            let (q, fs, bq) = nodes[i];
            i += 1;
            ev.clear();
            av.clear();
            let mut intern = |n: (u32, u32, u32), nodes: &mut Vec<(u32, u32, u32)>| -> u32 {
                let len = nodes.len() as u32;
                *ids.entry(n).or_insert_with(|| {
                    nodes.push(n);
                    len
                })
            };
            let frow = f.row(fs);
            let reads = |inp: u32| {
                let lo = frow.partition_point(|&(x, _)| x < inp);
                frow[lo..].iter().take_while(move |&&(x, _)| x == inp)
            };
            for &(inp, to) in &t.eps_out[q as usize] {
                if inp == EPS {
                    ev.push(intern((to, fs, bq), &mut nodes));
                } else {
                    for &(_, f2) in reads(inp) {
                        ev.push(intern((to, f2, bq), &mut nodes));
                    }
                }
            }
            let row = &t.by_out[q as usize];
            for &(o, b2) in b.row(bq) {
                let lo = row.partition_point(|&(k, _, _)| k < o);
                for &(k, inp, to) in &row[lo..] {
                    if k != o {
                        break;
                    }
                    if inp == EPS {
                        av.push((o, intern((to, fs, b2), &mut nodes)));
                    } else {
                        for &(_, f2) in reads(inp) {
                            av.push((o, intern((to, f2, b2), &mut nodes)));
                        }
                    }
                }
            }
            *steps += (ev.len() + av.len()) as u64 + 1;
            let (eps_from, arcs_from) = (reduce.eps.len(), reduce.arcs.len());
            reduce.eps.extend(ev.iter().copied());
            reduce.arcs.extend(av.iter().copied());
            let fin = t.finals[q as usize] && f.finals[fs as usize] && b.finals[bq as usize];
            entry_bytes += reduce.close_node(fin, eps_from, arcs_from);
        }
        reduce
            .reduce(steps, (caps.max_steps, caps.max_bytes), None)
            .map_err(|stop| {
                Halt::Reason(match stop {
                    ReduceStop::Steps => ScreenReason::StepCap,
                    ReduceStop::Bytes => ScreenReason::ByteCap,
                })
            })
    }
}

/// Every string over the alphabet.
fn universal(universe: u32) -> TokenNfa {
    TokenNfa {
        finals: vec![true],
        off: vec![0, universe],
        arcs: (0..universe).map(|t| (t, 0)).collect(),
    }
}
