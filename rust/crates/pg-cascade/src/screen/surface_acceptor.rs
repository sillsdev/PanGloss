//! Compiled epsilon-free single-tape NFA over the surface word tape for Tier-1 screening.

mod build;

use rustc_hash::FxHashMap;

use super::ball::Ball;
use crate::codec::{CodecError, DecodeLimits};
use crate::layer::Token;

/// Phase of a Tier-1 [`SurfaceNfa`] edit-ball survivor walk where a cap or stop occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceBallPhase {
    Forward,
    Strings,
}

/// Outcome and optional stop/cap phase of a Tier-1 [`SurfaceNfa`] edit-ball survivor walk.
pub type SurfaceSurvivorsWithPhase = (
    Result<Vec<Vec<Token>>, SurfaceBallStop>,
    Option<SurfaceBallPhase>,
);

/// Reason a Tier-1 [`SurfaceNfa`] edit-ball survivor walk halted before finishing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceBallStop {
    /// Exceeded the caller's step budget.
    StepCap,
    /// Exceeded the caller's byte budget.
    ByteCap,
    /// Exceeded the survivor count, length, or index cap.
    Capped,
    /// The cooperative stop callback returned `true`.
    Stopped,
}

/// Bitmask controlling how often recursive survivor enumeration polls the caller's stop callback.
const WALK_POLL_MASK: u32 = 255;

/// Default maximum serialized bytes for a compiled [`SurfaceNfa`] (48 MiB, within the WASM pack `SCRN` limit).
pub const SURFACE_NFA_MAX_BYTES: u64 = 48 * 1024 * 1024;

/// Default maximum layer count allowed when compiling a [`SurfaceNfa`].
pub const SURFACE_NFA_MAX_LAYERS: usize = 128;

/// Budgets controlling when [`SurfaceNfa`] is built or skipped in favor of Tier-2 screening.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceBuildCaps {
    /// Maximum serialized byte size of the finished NFA.
    pub max_bytes: u64,
    /// Maximum number of layers in the cascade stack.
    pub max_layers: usize,
    /// Maximum raw states allowed in any intermediate composed transducer.
    pub max_compose_states: usize,
    /// Maximum raw arcs allowed in any intermediate composed transducer.
    pub max_compose_arcs: usize,
    /// Maximum arcs allowed after epsilon removal before bisimulation.
    pub max_eps_free_arcs: usize,
    /// Maximum states allowed entering intermediate or final bisimulation.
    pub max_bisim_states: usize,
}

impl Default for SurfaceBuildCaps {
    fn default() -> Self {
        Self {
            max_bytes: SURFACE_NFA_MAX_BYTES,
            max_layers: SURFACE_NFA_MAX_LAYERS,
            max_compose_states: 4_000_000,
            max_compose_arcs: 40_000_000,
            max_eps_free_arcs: 32_000_000,
            max_bisim_states: 1_500_000,
        }
    }
}

/// Flat CSR epsilon-free single-tape NFA accepting the surface NFD language of a base stack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceNfa {
    universe: u32,
    start: u32,
    finals: Vec<bool>,
    row: Vec<u32>,
    tok: Vec<u32>,
    to: Vec<u32>,
    alpha: u32,
    min_len_to_final: Vec<u32>,
}

/// Reusable per-word scratch buffers for zero-allocation `SurfaceNfa` queries.
pub(crate) struct NfaScratch {
    cur: Vec<u32>,
    next: Vec<u32>,
    seen: Vec<u32>,
    gen: u32,
    p_ids: FxHashMap<u64, u32>,
    p_nodes: Vec<(u32, u32)>,
    p_finals: Vec<bool>,
    p_row: Vec<u32>,
    p_tok: Vec<u32>,
    p_to: Vec<u32>,
    b_row: Vec<u32>,
    b_sorted: Vec<(u32, u32)>,
    rev_row: Vec<u32>,
    rev_to: Vec<u32>,
    rev_cur: Vec<u32>,
    co: Vec<bool>,
    stack: Vec<u32>,
    moves: Vec<(u32, u32)>,
    set_buf: Vec<u32>,
    cur_str: Vec<Token>,
}

impl NfaScratch {
    pub(crate) fn new(states: usize) -> Self {
        Self {
            cur: Vec::with_capacity(64),
            next: Vec::with_capacity(64),
            seen: vec![0; states],
            gen: 0,
            p_ids: FxHashMap::default(),
            p_nodes: Vec::new(),
            p_finals: Vec::new(),
            p_row: Vec::new(),
            p_tok: Vec::new(),
            p_to: Vec::new(),
            b_row: Vec::new(),
            b_sorted: Vec::new(),
            rev_row: Vec::new(),
            rev_to: Vec::new(),
            rev_cur: Vec::new(),
            co: Vec::new(),
            stack: Vec::new(),
            moves: Vec::new(),
            set_buf: Vec::new(),
            cur_str: Vec::new(),
        }
    }

    pub(crate) fn ensure_states(&mut self, states: usize) {
        if self.seen.len() < states {
            self.seen.resize(states, 0);
        }
    }

    pub(crate) fn trim(&mut self, max_elems: usize) {
        super::trim_vec(&mut self.cur, max_elems);
        super::trim_vec(&mut self.next, max_elems);
        self.p_ids.clear();
        if self.p_ids.capacity() > max_elems {
            self.p_ids.shrink_to(max_elems);
        }
        super::trim_vec(&mut self.p_nodes, max_elems);
        super::trim_vec(&mut self.p_finals, max_elems);
        super::trim_vec(&mut self.p_row, max_elems);
        super::trim_vec(&mut self.p_tok, max_elems);
        super::trim_vec(&mut self.p_to, max_elems);
        super::trim_vec(&mut self.b_row, max_elems);
        super::trim_vec(&mut self.b_sorted, max_elems);
        super::trim_vec(&mut self.rev_row, max_elems);
        super::trim_vec(&mut self.rev_to, max_elems);
        super::trim_vec(&mut self.rev_cur, max_elems);
        super::trim_vec(&mut self.co, max_elems);
        super::trim_vec(&mut self.stack, max_elems);
        super::trim_vec(&mut self.moves, max_elems);
        super::trim_vec(&mut self.set_buf, max_elems);
        super::trim_vec(&mut self.cur_str, max_elems);
    }

    #[inline]
    fn bump(&mut self) -> u32 {
        self.gen = self.gen.wrapping_add(1);
        if self.gen == 0 {
            self.seen.fill(0);
            self.gen = 1;
        }
        self.gen
    }
}

impl SurfaceNfa {
    /// Number of states in this NFA.
    pub fn states(&self) -> usize {
        self.finals.len()
    }

    /// Number of transitions in this NFA.
    pub fn arcs(&self) -> usize {
        self.tok.len()
    }

    /// Tape alphabet universe size validated against callers' tokens.
    pub fn universe(&self) -> u32 {
        self.universe
    }

    /// Exact serialized payload size in bytes.
    pub fn serialized_bytes(&self) -> u64 {
        let s = self.states() as u64;
        let a = self.arcs() as u64;
        16 + s.div_ceil(8) + 4 * (s + 1) + 8 * a
    }

    #[inline]
    pub(super) fn start_state(&self) -> u32 {
        self.start
    }

    #[inline]
    pub(super) fn is_final(&self, state: u32) -> bool {
        self.finals[state as usize]
    }

    #[inline]
    pub(super) fn min_len_to_final(&self, state: u32) -> u32 {
        self.min_len_to_final[state as usize]
    }

    #[inline]
    pub(super) fn is_live(&self, state: u32) -> bool {
        self.min_len_to_final[state as usize] != u32::MAX
    }

    #[inline]
    pub(super) fn row_arcs(&self, state: u32) -> (&[Token], &[u32]) {
        let lo = self.row[state as usize] as usize;
        let hi = self.row[state as usize + 1] as usize;
        (&self.tok[lo..hi], &self.to[lo..hi])
    }

    #[inline]
    pub(super) fn targets_for(&self, state: u32, token: Token) -> &[u32] {
        if token >= self.alpha {
            return &[];
        }
        let (toks, tos) = self.row_arcs(state);
        let start = toks.partition_point(|&x| x < token);
        let mut end = start;
        while end < toks.len() && toks[end] == token {
            end += 1;
        }
        &tos[start..end]
    }

    #[cfg(test)]
    pub(super) fn from_raw_for_test(
        universe: u32,
        start: u32,
        finals: Vec<bool>,
        arcs: &[(u32, Token, u32)],
    ) -> Self {
        let n = finals.len();
        let mut by_state: Vec<Vec<(Token, u32)>> = vec![Vec::new(); n];
        let mut max_tok = 0u32;
        for &(from, tok, to) in arcs {
            by_state[from as usize].push((tok, to));
            max_tok = max_tok.max(tok.checked_add(1).expect("test token overflow"));
        }
        let mut row = Vec::with_capacity(n + 1);
        let mut tok_vec = Vec::with_capacity(arcs.len());
        let mut to_vec = Vec::with_capacity(arcs.len());
        row.push(0);
        for mut list in by_state {
            list.sort_unstable();
            list.dedup();
            for (t, dst) in list {
                tok_vec.push(t);
                to_vec.push(dst);
            }
            row.push(tok_vec.len() as u32);
        }
        let min_len_to_final = compute_min_len_to_final(&finals, &row, &to_vec);
        Self {
            universe,
            start,
            finals,
            row,
            tok: tok_vec,
            to: to_vec,
            alpha: max_tok.min(universe),
            min_len_to_final,
        }
    }

    /// Returns whether `word` is accepted while enforcing `max_steps` and cooperative `stop`.
    pub(super) fn accepts_bounded(
        &self,
        word: &[Token],
        sc: &mut NfaScratch,
        max_steps: u64,
        mut stop: super::StopCb<'_, '_>,
    ) -> Result<(bool, u64), super::Halt> {
        if word.is_empty() {
            return Ok((self.finals[self.start as usize], 0));
        }
        sc.ensure_states(self.states());
        sc.cur.clear();
        sc.cur.push(self.start);
        let mut steps = 0u64;
        for &c in word {
            if c >= self.alpha {
                return Ok((false, steps));
            }
            let g = sc.bump();
            sc.next.clear();
            for &q in &sc.cur {
                if (steps & u64::from(WALK_POLL_MASK)) == 0 {
                    if let Some(cb) = stop.as_mut() {
                        if cb(steps) {
                            return Err(super::Halt::Stopped);
                        }
                    }
                }
                steps += 1;
                if steps > max_steps {
                    return Err(super::Halt::Reason(super::ScreenReason::StepCap));
                }
                let (lo, hi) = (
                    self.row[q as usize] as usize,
                    self.row[q as usize + 1] as usize,
                );
                let toks = &self.tok[lo..hi];
                let start = toks.partition_point(|&x| x < c);
                for (offset, &tok) in toks[start..].iter().enumerate() {
                    if tok != c {
                        break;
                    }
                    let t = self.to[lo + start + offset];
                    if sc.seen[t as usize] != g {
                        sc.seen[t as usize] = g;
                        sc.next.push(t);
                    }
                }
            }
            if sc.next.is_empty() {
                return Ok((false, steps));
            }
            std::mem::swap(&mut sc.cur, &mut sc.next);
        }
        Ok((sc.cur.iter().any(|&q| self.finals[q as usize]), steps))
    }

    /// Enumerates every string in `self ∩ ball` in token order while enforcing step and byte budgets, returning the phase on cap or stop.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn survivors_stoppable_with_phase(
        &self,
        ball: &Ball,
        limit: usize,
        max_len: usize,
        max_steps: u64,
        max_bytes: u64,
        sc: &mut NfaScratch,
        stop: &mut dyn FnMut() -> bool,
    ) -> (
        Result<Vec<Vec<Token>>, SurfaceBallStop>,
        Option<SurfaceBallPhase>,
    ) {
        let mut steps = 0u64;
        self.survivors_stoppable_with_steps(
            ball, limit, max_len, max_steps, max_bytes, sc, &mut steps, stop,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn survivors_stoppable_with_steps(
        &self,
        ball: &Ball,
        limit: usize,
        max_len: usize,
        max_steps: u64,
        max_bytes: u64,
        sc: &mut NfaScratch,
        steps: &mut u64,
        stop: &mut dyn FnMut() -> bool,
    ) -> (
        Result<Vec<Vec<Token>>, SurfaceBallStop>,
        Option<SurfaceBallPhase>,
    ) {
        let mut phase = None;
        let res = self.survivors_stoppable_inner(
            ball, limit, max_len, max_steps, max_bytes, sc, &mut phase, steps, stop,
        );
        let stopped_phase = res.is_err().then_some(phase).flatten();
        (res, stopped_phase)
    }

    #[allow(clippy::too_many_arguments)]
    fn survivors_stoppable_inner(
        &self,
        ball: &Ball,
        limit: usize,
        max_len: usize,
        max_steps: u64,
        max_bytes: u64,
        sc: &mut NfaScratch,
        phase: &mut Option<SurfaceBallPhase>,
        steps: &mut u64,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<Vec<Token>>, SurfaceBallStop> {
        *steps = 0;
        *phase = Some(SurfaceBallPhase::Forward);
        let base_bytes = self.serialized_bytes();
        if base_bytes > max_bytes {
            return Err(SurfaceBallStop::ByteCap);
        }
        if ball.finals.is_empty() {
            return Ok(Vec::new());
        }
        // `ball.arcs` is ordered by unit ID rather than token ID; pre-sort once before BFS.
        let mut visits = 0u32;
        let mut ball_bytes = base_bytes.saturating_add(
            (ball.arcs.len() as u64)
                .saturating_add(1)
                .saturating_mul(std::mem::size_of::<u32>() as u64),
        );
        if ball_bytes > max_bytes {
            return Err(SurfaceBallStop::ByteCap);
        }
        sc.b_row.clear();
        sc.b_sorted.clear();
        sc.b_row.push(0);
        for arcs in &ball.arcs {
            if (visits & WALK_POLL_MASK) == 0 && stop() {
                return Err(SurfaceBallStop::Stopped);
            }
            visits = visits.wrapping_add(1);
            ball_bytes = ball_bytes.saturating_add(
                (arcs.len() as u64).saturating_mul(std::mem::size_of::<(u32, u32)>() as u64),
            );
            if ball_bytes > max_bytes {
                return Err(SurfaceBallStop::ByteCap);
            }
            let lo = sc.b_sorted.len();
            sc.b_sorted.extend_from_slice(arcs);
            if arcs.len() > 1 {
                sc.b_sorted[lo..].sort_unstable();
            }
            sc.b_row
                .push(u32::try_from(sc.b_sorted.len()).map_err(|_| SurfaceBallStop::Capped)?);
        }
        sc.p_ids.clear();
        sc.p_nodes.clear();
        sc.p_finals.clear();
        sc.p_row.clear();
        sc.p_tok.clear();
        sc.p_to.clear();
        sc.p_row.push(0);
        sc.p_ids.insert(u64::from(self.start) << 32, 0);
        sc.p_nodes.push((self.start, 0));
        sc.p_finals
            .push(self.finals[self.start as usize] && ball.finals[0]);
        let mut i = 0usize;
        while i < sc.p_nodes.len() {
            if (visits & WALK_POLL_MASK) == 0 && stop() {
                return Err(SurfaceBallStop::Stopped);
            }
            visits = visits.wrapping_add(1);
            *steps += 1;
            if *steps > max_steps {
                return Err(SurfaceBallStop::StepCap);
            }
            let (q, b) = sc.p_nodes[i];
            let (lo, hi) = (
                self.row[q as usize] as usize,
                self.row[q as usize + 1] as usize,
            );
            let n_tok = &self.tok[lo..hi];
            let n_to = &self.to[lo..hi];
            let (blo, bhi) = (
                sc.b_row[b as usize] as usize,
                sc.b_row[b as usize + 1] as usize,
            );
            let b_arcs = &sc.b_sorted[blo..bhi];
            let mut ni = 0usize;
            let mut bi = 0usize;
            while ni < n_tok.len() && bi < b_arcs.len() {
                let nc = n_tok[ni];
                let bc = b_arcs[bi].0;
                if nc < bc {
                    ni += 1;
                } else if bc < nc {
                    bi += 1;
                } else {
                    let mut n_end = ni;
                    while n_end < n_tok.len() && n_tok[n_end] == nc {
                        n_end += 1;
                    }
                    let mut b_end = bi;
                    while b_end < b_arcs.len() && b_arcs[b_end].0 == bc {
                        b_end += 1;
                    }
                    for &nt in &n_to[ni..n_end] {
                        for &(_, bt) in &b_arcs[bi..b_end] {
                            let key = (u64::from(nt) << 32) | u64::from(bt);
                            let id = match sc.p_ids.get(&key) {
                                Some(&id) => id,
                                None => {
                                    let id = u32::try_from(sc.p_nodes.len())
                                        .map_err(|_| SurfaceBallStop::Capped)?;
                                    sc.p_ids.insert(key, id);
                                    sc.p_nodes.push((nt, bt));
                                    sc.p_finals
                                        .push(self.finals[nt as usize] && ball.finals[bt as usize]);
                                    id
                                }
                            };
                            sc.p_tok.push(nc);
                            sc.p_to.push(id);
                        }
                    }
                    ni = n_end;
                    bi = b_end;
                }
            }
            let used = ball_bytes
                .saturating_add((sc.p_nodes.len() as u64).saturating_mul(48))
                .saturating_add((sc.p_tok.len() as u64).saturating_mul(8));
            if used > max_bytes {
                return Err(SurfaceBallStop::ByteCap);
            }
            sc.p_row
                .push(u32::try_from(sc.p_tok.len()).map_err(|_| SurfaceBallStop::Capped)?);
            i += 1;
        }
        // Build flat CSR reverse graph to mark co-reachable product states.
        let n = sc.p_nodes.len();
        sc.rev_row.clear();
        sc.rev_row.resize(n + 1, 0);
        for &v in &sc.p_to {
            sc.rev_row[v as usize + 1] += 1;
        }
        for k in 0..n {
            sc.rev_row[k + 1] += sc.rev_row[k];
        }
        sc.rev_cur.clear();
        sc.rev_cur.extend_from_slice(&sc.rev_row[..n]);
        sc.rev_to.clear();
        sc.rev_to.resize(sc.p_to.len(), 0);
        for u in 0..n {
            let (lo, hi) = (sc.p_row[u] as usize, sc.p_row[u + 1] as usize);
            for &v in &sc.p_to[lo..hi] {
                let p = sc.rev_cur[v as usize] as usize;
                sc.rev_to[p] = u as u32;
                sc.rev_cur[v as usize] += 1;
            }
        }
        sc.co.clear();
        sc.co.extend_from_slice(&sc.p_finals);
        sc.stack.clear();
        for u in 0..n {
            if sc.co[u] {
                sc.stack.push(u as u32);
            }
        }
        while let Some(v) = sc.stack.pop() {
            if (visits & WALK_POLL_MASK) == 0 && stop() {
                return Err(SurfaceBallStop::Stopped);
            }
            visits = visits.wrapping_add(1);
            *steps += 1;
            if *steps > max_steps {
                return Err(SurfaceBallStop::StepCap);
            }
            let (lo, hi) = (
                sc.rev_row[v as usize] as usize,
                sc.rev_row[v as usize + 1] as usize,
            );
            for &u in &sc.rev_to[lo..hi] {
                if !sc.co[u as usize] {
                    sc.co[u as usize] = true;
                    sc.stack.push(u);
                }
            }
        }
        if !sc.co[0] {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        sc.cur_str.clear();
        sc.moves.clear();
        sc.set_buf.clear();
        sc.set_buf.push(0);
        *phase = Some(SurfaceBallPhase::Strings);
        enum_flat(0, 1, sc, &mut out, limit, max_len, &mut visits, stop)?;
        Ok(out)
    }

    /// Appends the binary encoding of this NFA to `out`.
    pub(super) fn encode_into(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.universe.to_le_bytes());
        out.extend_from_slice(&self.start.to_le_bytes());
        out.extend_from_slice(&(self.finals.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.tok.len() as u32).to_le_bytes());
        let mut byte = 0u8;
        for (i, &is_final) in self.finals.iter().enumerate() {
            if is_final {
                byte |= 1 << (i & 7);
            }
            if (i & 7) == 7 {
                out.push(byte);
                byte = 0;
            }
        }
        if (self.finals.len() & 7) != 0 {
            out.push(byte);
        }
        for &r in &self.row {
            out.extend_from_slice(&r.to_le_bytes());
        }
        for &t in &self.tok {
            out.extend_from_slice(&t.to_le_bytes());
        }
        for &x in &self.to {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }

    /// Decodes a `SurfaceNfa` from `bytes`, returning the decoded value and bytes consumed.
    pub(super) fn decode_from(
        bytes: &[u8],
        expected_universe: usize,
        limits: DecodeLimits,
        max_bytes: u64,
    ) -> Result<(Self, usize), CodecError> {
        let mut pos = 0usize;
        let mut take = |len: usize| -> Result<&[u8], CodecError> {
            let end = pos.checked_add(len).ok_or(CodecError::Truncated)?;
            if end > bytes.len() {
                return Err(CodecError::Truncated);
            }
            let slice = &bytes[pos..end];
            pos = end;
            Ok(slice)
        };
        let hdr = take(16)?;
        let universe = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let start = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
        let state_count = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
        let arc_count = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]);
        if universe as usize != expected_universe {
            return Err(CodecError::InvalidLayer(
                "surface NFA universe does not match screen universe",
            ));
        }
        let n = usize::try_from(state_count).map_err(|_| CodecError::Truncated)?;
        let m = usize::try_from(arc_count).map_err(|_| CodecError::Truncated)?;
        if n == 0 {
            return Err(CodecError::InvalidLayer("surface NFA has no states"));
        }
        if n > limits.max_states {
            return Err(CodecError::LimitExceeded {
                kind: "states",
                value: n,
                limit: limits.max_states,
            });
        }
        if (start as usize) >= n {
            return Err(CodecError::InvalidState {
                state: start,
                state_count: n,
            });
        }
        let finals_len = n.div_ceil(8);
        let row_bytes = n
            .checked_add(1)
            .and_then(|x| x.checked_mul(4))
            .ok_or(CodecError::Truncated)?;
        let arc_bytes = m.checked_mul(8).ok_or(CodecError::Truncated)?;
        let total = 16usize
            .checked_add(finals_len)
            .and_then(|x| x.checked_add(row_bytes))
            .and_then(|x| x.checked_add(arc_bytes))
            .ok_or(CodecError::Truncated)?;
        if total > limits.max_bytes {
            return Err(CodecError::LimitExceeded {
                kind: "bytes",
                value: total,
                limit: limits.max_bytes,
            });
        }
        if (total as u64) > max_bytes {
            return Err(CodecError::LimitExceeded {
                kind: "bytes",
                value: total,
                limit: usize::try_from(max_bytes).unwrap_or(usize::MAX),
            });
        }
        let fin_raw = take(finals_len)?;
        let mut finals = Vec::with_capacity(n);
        for i in 0..n {
            finals.push((fin_raw[i >> 3] & (1 << (i & 7))) != 0);
        }
        let row_raw = take(row_bytes)?;
        let mut row = Vec::with_capacity(n + 1);
        for chunk in row_raw.as_chunks::<4>().0 {
            row.push(u32::from_le_bytes(*chunk));
        }
        if row[0] != 0 || row[n] != arc_count {
            return Err(CodecError::InvalidLayer(
                "surface NFA row offsets out of bounds",
            ));
        }
        for w in row.windows(2) {
            if w[0] > w[1] {
                return Err(CodecError::InvalidLayer(
                    "surface NFA row offsets not monotonic",
                ));
            }
        }
        let tok_raw = take(m.checked_mul(4).ok_or(CodecError::Truncated)?)?;
        let mut tok = Vec::with_capacity(m);
        for chunk in tok_raw.as_chunks::<4>().0 {
            let t = u32::from_le_bytes(*chunk);
            if t >= universe {
                return Err(CodecError::InvalidToken { token: t, universe });
            }
            tok.push(t);
        }
        let to_raw = take(m.checked_mul(4).ok_or(CodecError::Truncated)?)?;
        let mut to = Vec::with_capacity(m);
        for chunk in to_raw.as_chunks::<4>().0 {
            let x = u32::from_le_bytes(*chunk);
            if (x as usize) >= n {
                return Err(CodecError::InvalidState {
                    state: x,
                    state_count: n,
                });
            }
            to.push(x);
        }
        for q in 0..n {
            let (lo, hi) = (row[q] as usize, row[q + 1] as usize);
            for k in lo + 1..hi {
                if (tok[k - 1], to[k - 1]) >= (tok[k], to[k]) {
                    return Err(CodecError::UnsortedKeys);
                }
            }
        }
        let alpha = tok.iter().copied().max().map_or(0, |m| m + 1);
        let min_len_to_final = compute_min_len_to_final(&finals, &row, &to);
        Ok((
            Self {
                universe,
                start,
                finals,
                row,
                tok,
                to,
                alpha,
                min_len_to_final,
            },
            pos,
        ))
    }
}

/// Computes exact shortest path length from every state to any final state (`u32::MAX` if dead).
fn compute_min_len_to_final(finals: &[bool], row: &[u32], to: &[u32]) -> Vec<u32> {
    let n = finals.len();
    let mut min_len = vec![u32::MAX; n];
    if n == 0 {
        return min_len;
    }
    let mut rev_row = vec![0u32; n + 1];
    for &dst in to {
        rev_row[dst as usize + 1] += 1;
    }
    for i in 0..n {
        rev_row[i + 1] += rev_row[i];
    }
    let mut rev_cur = rev_row[..n].to_vec();
    let mut rev_to = vec![0u32; to.len()];
    for (u, win) in row.windows(2).enumerate() {
        let u_u32 = u as u32;
        for &dst in &to[win[0] as usize..win[1] as usize] {
            let p = rev_cur[dst as usize] as usize;
            rev_to[p] = u_u32;
            rev_cur[dst as usize] += 1;
        }
    }
    let mut queue = std::collections::VecDeque::new();
    for (s, &is_fin) in finals.iter().enumerate() {
        if is_fin {
            min_len[s] = 0;
            queue.push_back(s as u32);
        }
    }
    while let Some(v) = queue.pop_front() {
        let next_d = min_len[v as usize].saturating_add(1);
        let lo = rev_row[v as usize] as usize;
        let hi = rev_row[v as usize + 1] as usize;
        for &u in &rev_to[lo..hi] {
            if min_len[u as usize] == u32::MAX {
                min_len[u as usize] = next_d;
                queue.push_back(u);
            }
        }
    }
    min_len
}

#[allow(clippy::too_many_arguments)]
fn enum_flat(
    set_lo: usize,
    set_hi: usize,
    sc: &mut NfaScratch,
    out: &mut Vec<Vec<Token>>,
    limit: usize,
    max_len: usize,
    visits: &mut u32,
    stop: &mut dyn FnMut() -> bool,
) -> Result<(), SurfaceBallStop> {
    if (*visits & WALK_POLL_MASK) == 0 && stop() {
        return Err(SurfaceBallStop::Stopped);
    }
    *visits = visits.wrapping_add(1);
    if (set_lo..set_hi).any(|idx| sc.p_finals[sc.set_buf[idx] as usize]) {
        if out.len() >= limit {
            return Err(SurfaceBallStop::Capped);
        }
        out.push(sc.cur_str.clone());
    }
    if sc.cur_str.len() >= max_len {
        let has_more = (set_lo..set_hi).any(|idx| {
            let u = sc.set_buf[idx] as usize;
            let (lo, hi) = (sc.p_row[u] as usize, sc.p_row[u + 1] as usize);
            (lo..hi).any(|a| sc.co[sc.p_to[a] as usize])
        });
        return if has_more {
            Err(SurfaceBallStop::Capped)
        } else {
            Ok(())
        };
    }
    let mv_base = sc.moves.len();
    for idx in set_lo..set_hi {
        let u = sc.set_buf[idx] as usize;
        let (lo, hi) = (sc.p_row[u] as usize, sc.p_row[u + 1] as usize);
        for a in lo..hi {
            let v = sc.p_to[a];
            if sc.co[v as usize] {
                sc.moves.push((sc.p_tok[a], v));
            }
        }
    }
    let mv_end = sc.moves.len();
    sc.moves[mv_base..mv_end].sort_unstable();
    let mut k = mv_base;
    while k < mv_end {
        let c = sc.moves[k].0;
        let nlo = sc.set_buf.len();
        let mut prev_v = u32::MAX;
        while k < mv_end && sc.moves[k].0 == c {
            let v = sc.moves[k].1;
            if v != prev_v {
                sc.set_buf.push(v);
                prev_v = v;
            }
            k += 1;
        }
        let nhi = sc.set_buf.len();
        sc.cur_str.push(c);
        let res = enum_flat(nlo, nhi, sc, out, limit, max_len, visits, stop);
        sc.cur_str.pop();
        sc.set_buf.truncate(nlo);
        if res.is_err() {
            sc.moves.truncate(mv_base);
            return res;
        }
    }
    sc.moves.truncate(mv_base);
    Ok(())
}

impl super::Screen {
    pub(super) fn surface_overlay_ok(&self) -> bool {
        self.guess_top.is_none()
            && self.marks.is_empty()
            && self.extra_top.is_none()
            && self.extra_mark.is_none()
    }

    fn surface_eligible(&self) -> bool {
        self.top_mode.is_base() && self.surface_overlay_ok()
    }

    /// Builds and attaches a Tier-1 [`SurfaceNfa`] for the base stack when within `caps`.
    pub fn add_surface_nfa(
        &mut self,
        caps: SurfaceBuildCaps,
        interrupt: &crate::Interrupt,
    ) -> Result<bool, crate::InterruptReason> {
        if self.refusal.is_some() || !self.surface_eligible() {
            return Ok(false);
        }
        let built =
            SurfaceNfa::build_from_tables(&self.tables, &self.ids, self.universe, caps, interrupt)?;
        let attached = built.is_some();
        self.surface = std::sync::Arc::new(built);
        Ok(attached)
    }

    /// Whether a compiled Tier-1 [`SurfaceNfa`] is attached to this screen.
    pub fn has_surface_nfa(&self) -> bool {
        self.surface.is_some()
    }

    /// Serialized byte size of the attached Tier-1 [`SurfaceNfa`], if present.
    pub fn surface_nfa_bytes(&self) -> Option<u64> {
        (*self.surface).as_ref().map(SurfaceNfa::serialized_bytes)
    }

    /// Removes any attached Tier-1 [`SurfaceNfa`] and overlay acceptor, leaving the base Tier-2 tables intact.
    pub fn drop_surface_nfa(&mut self) {
        self.surface = std::sync::Arc::new(None);
        self.overlay_surface = None;
    }

    /// Runs the Tier-1 surface NFA for plain yes/no when active on the base stack or matching overlay.
    pub(super) fn try_surface_screen(
        &mut self,
        word: &[Token],
        max_steps: u64,
        mut stop: super::StopCb<'_, '_>,
    ) -> Option<Option<super::Screened>> {
        #[cfg(test)]
        if self.mutation.is_some() {
            return None;
        }
        if !self.surface_overlay_ok() {
            return None;
        }
        let overlay_matches = match (&self.top_mode, &self.overlay_surface) {
            (super::TopMode::Base, _) => true,
            (super::TopMode::Union(extra) | super::TopMode::Replace(extra), Some(es)) => {
                es.matches(self, &extra.table)
            }
            _ => false,
        };
        if !overlay_matches {
            return None;
        }
        enum Active<'a> {
            One(&'a SurfaceNfa, u64),
            Union(&'a SurfaceNfa, &'a SurfaceNfa, u64),
        }
        let active = match &self.top_mode {
            super::TopMode::Base => {
                let nfa = (*self.surface).as_ref()?;
                Active::One(nfa, 0)
            }
            super::TopMode::Union(extra) => {
                let base = (*self.surface).as_ref()?;
                let es = self.overlay_surface.as_ref()?;
                Active::Union(base, &es.nfa, extra.bytes())
            }
            super::TopMode::Replace(extra) => {
                let es = self.overlay_surface.as_ref()?;
                Active::One(&es.nfa, extra.bytes())
            }
        };
        let (init_states, total_bytes) = match active {
            Active::One(nfa, extra_bytes) => (
                nfa.states(),
                nfa.serialized_bytes().saturating_add(extra_bytes),
            ),
            Active::Union(base, extra_nfa, extra_bytes) => (
                base.states().max(extra_nfa.states()),
                base.serialized_bytes()
                    .saturating_add(extra_nfa.serialized_bytes())
                    .saturating_add(extra_bytes),
            ),
        };
        if total_bytes > self.caps.max_bytes {
            self.stats.undecided += 1;
            return Some(Some(super::Screened::Undecided(
                super::ScreenReason::ByteCap,
            )));
        }
        let sc = self
            .scratch
            .nfa
            .get_or_insert_with(|| NfaScratch::new(init_states));
        match active {
            Active::One(nfa, _) => match nfa.accepts_bounded(word, sc, max_steps, stop) {
                Ok((accepted, steps)) => {
                    self.stats.steps += steps;
                    if accepted {
                        self.stats.yes += 1;
                        Some(Some(super::Screened::Yes))
                    } else {
                        self.stats.no += 1;
                        Some(Some(super::Screened::No))
                    }
                }
                Err(super::Halt::Reason(r)) => {
                    self.stats.undecided += 1;
                    Some(Some(super::Screened::Undecided(r)))
                }
                Err(super::Halt::Stopped) => Some(None),
            },
            Active::Union(base, extra_nfa, _) => {
                match base.accepts_bounded(word, sc, max_steps, stop.as_deref_mut()) {
                    Ok((true, steps1)) => {
                        self.stats.steps += steps1;
                        self.stats.yes += 1;
                        Some(Some(super::Screened::Yes))
                    }
                    Ok((false, steps1)) => match extra_nfa.accepts_bounded(
                        word,
                        sc,
                        max_steps.saturating_sub(steps1),
                        stop,
                    ) {
                        Ok((accepted, steps2)) => {
                            self.stats.steps += steps1 + steps2;
                            if accepted {
                                self.stats.yes += 1;
                                Some(Some(super::Screened::Yes))
                            } else {
                                self.stats.no += 1;
                                Some(Some(super::Screened::No))
                            }
                        }
                        Err(super::Halt::Reason(r)) => {
                            self.stats.steps += steps1;
                            self.stats.undecided += 1;
                            Some(Some(super::Screened::Undecided(r)))
                        }
                        Err(super::Halt::Stopped) => {
                            self.stats.steps += steps1;
                            Some(None)
                        }
                    },
                    Err(super::Halt::Reason(r)) => {
                        self.stats.undecided += 1;
                        Some(Some(super::Screened::Undecided(r)))
                    }
                    Err(super::Halt::Stopped) => Some(None),
                }
            }
        }
    }

    /// Enumerates survivors of `ball` directly via the Tier-1 [`SurfaceNfa`] when active.
    #[cfg(test)]
    pub fn surface_survivors_stoppable(
        &mut self,
        ball: &Ball,
        limit: usize,
        max_len: usize,
        stop: &mut dyn FnMut() -> bool,
    ) -> Option<Result<Vec<Vec<Token>>, SurfaceBallStop>> {
        self.surface_survivors_stoppable_with_phase(ball, limit, max_len, stop)
            .map(|(res, _)| res)
    }

    /// Enumerates survivors of `ball` via Tier-1 [`SurfaceNfa`], returning the phase on cap or stop.
    pub fn surface_survivors_stoppable_with_phase(
        &mut self,
        ball: &Ball,
        limit: usize,
        max_len: usize,
        stop: &mut dyn FnMut() -> bool,
    ) -> Option<SurfaceSurvivorsWithPhase> {
        #[cfg(test)]
        if self.mutation.is_some() {
            return None;
        }
        if self.refusal.is_some() || !self.surface_overlay_ok() {
            return None;
        }
        if ball
            .max_token()
            .is_some_and(|t| t as usize >= self.universe)
        {
            return None;
        }
        let overlay_matches = match (&self.top_mode, &self.overlay_surface) {
            (super::TopMode::Base, _) => true,
            (super::TopMode::Union(extra) | super::TopMode::Replace(extra), Some(es)) => {
                es.matches(self, &extra.table)
            }
            _ => false,
        };
        if !overlay_matches {
            return None;
        }
        match &self.top_mode {
            super::TopMode::Base => {
                let nfa = (*self.surface).as_ref()?;
                let sc = self
                    .scratch
                    .nfa
                    .get_or_insert_with(|| NfaScratch::new(nfa.states()));
                let out = nfa.survivors_stoppable_with_phase(
                    ball,
                    limit,
                    max_len,
                    self.caps.max_steps,
                    self.caps.max_bytes,
                    sc,
                    stop,
                );
                if out.0.is_err() {
                    sc.trim(super::SOFT_BUF_ELEMS);
                }
                Some(out)
            }
            super::TopMode::Union(extra) => {
                let base = (*self.surface).as_ref()?;
                let es = self.overlay_surface.as_ref()?;
                let held_base = es.serialized_bytes().saturating_add(extra.bytes());
                let held_extra = base.serialized_bytes().saturating_add(extra.bytes());
                if base.serialized_bytes().saturating_add(held_base) > self.caps.max_bytes {
                    return Some((
                        Err(SurfaceBallStop::ByteCap),
                        Some(SurfaceBallPhase::Forward),
                    ));
                }
                let sc = self
                    .scratch
                    .nfa
                    .get_or_insert_with(|| NfaScratch::new(base.states().max(es.nfa.states())));
                let mut base_steps = 0u64;
                let base_out = base.survivors_stoppable_with_steps(
                    ball,
                    limit,
                    max_len,
                    self.caps.max_steps,
                    self.caps.max_bytes.saturating_sub(held_base),
                    sc,
                    &mut base_steps,
                    stop,
                );
                let mut words = match base_out {
                    (Ok(words), _) => words,
                    err => {
                        sc.trim(super::SOFT_BUF_ELEMS);
                        return Some(err);
                    }
                };
                let words_bytes: u64 = words
                    .iter()
                    .map(|w| {
                        (std::mem::size_of::<Vec<Token>>()
                            + w.capacity().saturating_mul(std::mem::size_of::<Token>()))
                            as u64
                    })
                    .sum();
                let mut extra_steps = 0u64;
                let extra_out = es.nfa.survivors_stoppable_with_steps(
                    ball,
                    limit,
                    max_len,
                    self.caps.max_steps.saturating_sub(base_steps),
                    self.caps
                        .max_bytes
                        .saturating_sub(held_extra)
                        .saturating_sub(words_bytes),
                    sc,
                    &mut extra_steps,
                    stop,
                );
                let extra_words = match extra_out {
                    (Ok(words), _) => words,
                    err => {
                        sc.trim(super::SOFT_BUF_ELEMS);
                        return Some(err);
                    }
                };
                words.extend(extra_words);
                words.sort_unstable();
                words.dedup();
                if words.len() > limit {
                    sc.trim(super::SOFT_BUF_ELEMS);
                    return Some((
                        Err(SurfaceBallStop::Capped),
                        Some(SurfaceBallPhase::Strings),
                    ));
                }
                Some((Ok(words), None))
            }
            super::TopMode::Replace(extra) => {
                let es = self.overlay_surface.as_ref()?;
                let sc = self
                    .scratch
                    .nfa
                    .get_or_insert_with(|| NfaScratch::new(es.nfa.states()));
                let out = es.nfa.survivors_stoppable_with_phase(
                    ball,
                    limit,
                    max_len,
                    self.caps.max_steps,
                    self.caps.max_bytes.saturating_sub(extra.bytes()),
                    sc,
                    stop,
                );
                if out.0.is_err() {
                    sc.trim(super::SOFT_BUF_ELEMS);
                }
                Some(out)
            }
        }
    }
}
