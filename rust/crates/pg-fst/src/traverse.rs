//! Traversal of a frozen `Fst` over a linear segment sequence: the acceptor port of `Fst.Transduce` (Fst.cs:304-414), the deterministic/nondeterministic FSA traversal methods, and `ResultCompare` (Fst.cs:416-441). Direction is baked into offset arithmetic (`phys`/`ann_start`/`ann_end`), not the walk itself, matching C#'s `Range.GetStart/GetEnd(_dir)` convention.
//! See `docs/research/pg-fst-traverse-design-notes.md` for the full input model and direction derivation.

use std::collections::HashSet;
use std::rc::Rc;

use rustc_hash::FxBuildHasher;

use crate::fst::Fst;
use crate::{Cmd, Direction, Register, CURRENT_POSITION};

mod group_end;
mod hashing;
mod registers;
pub(crate) mod result;
mod scratch;
mod visited;
use self::group_end::{GroupEndMask, TailReach};
use self::hashing::distinct;
use self::registers::{writable, Inst, Packed};
use self::result::{FstResult, Segment};
use self::scratch::Scratch;
use self::visited::Insert;

pub mod profile;

/// Start positions already seeded in one `run`; a cheap hash, since nothing here needs the standard hasher's flooding resistance.
type InitAnns = HashSet<usize, FxBuildHasher>;

/// The traversal driver.
pub struct Transduce<'f> {
    fst: &'f Fst,
    segs: std::borrow::Cow<'f, [Segment]>,
    dir: Direction,
    start_anchor: bool,
    end_anchor: bool,
    interchange: Option<Interchange>,
    group_mask: Option<GroupEndMask<'f>>,
    tail_cutoff: bool,
    /// Segments (physical index) whose star the caller cleared, read as `iterative = false` without a copy.
    cleared: Option<&'f StarMask>,
}

/// A set of segment indices, inline for up to 256 segments, so clearing stars on a borrowed word allocates nothing.
#[derive(Clone, Debug)]
pub struct StarMask {
    len: usize,
    inline: [u64; 4],
    spill: Vec<u64>,
}

impl StarMask {
    /// An empty set over `n` segments.
    pub fn new(n: usize) -> Self {
        StarMask {
            len: n,
            inline: [0; 4],
            spill: if n > 256 {
                vec![0; n.div_ceil(64)]
            } else {
                Vec::new()
            },
        }
    }

    pub fn insert(&mut self, i: usize) {
        debug_assert!(
            i < self.len,
            "star mask index {i} past its {} segments",
            self.len
        );
        let words = if self.spill.is_empty() {
            &mut self.inline[..]
        } else {
            &mut self.spill[..]
        };
        words[i / 64] |= 1 << (i % 64);
    }

    pub fn contains(&self, i: usize) -> bool {
        let words = if self.spill.is_empty() {
            &self.inline[..]
        } else {
            &self.spill[..]
        };
        words[i / 64] >> (i % 64) & 1 == 1
    }
}

/// What `advance` needs to know about the arc beyond the arc itself.
#[derive(Copy, Clone)]
struct ArcCtx {
    guard: u32,
    closes_masked_group: bool,
}

/// The caller's tiling-canonicalisation contract; see `Transduce::interchangeable_runs`.
struct Interchange {
    /// Exclusive end of each segment's run of interchangeable optional segments, else 0.
    run_end: Vec<u32>,
    /// Per arc index: whether the arc may canonicalise a run.
    arc_ok: Vec<bool>,
}

impl<'f> Transduce<'f> {
    /// `segs` may be owned or borrowed from a caller that keeps them: a borrow saves copying every lane vector per traversal.
    pub fn new(fst: &'f Fst, segs: impl Into<std::borrow::Cow<'f, [Segment]>>) -> Self {
        Transduce {
            fst,
            dir: fst.direction(),
            segs: segs.into(),
            start_anchor: false,
            end_anchor: false,
            interchange: None,
            group_mask: None,
            tail_cutoff: true,
            cleared: None,
        }
    }

    /// Read the stars at `cleared` (indices into the segments as given) as plain optional segments, as if `iterative` were false there; the same matches as on a copy with those flags cleared, without the copy.
    pub fn clearing_stars(mut self, cleared: &'f StarMask) -> Self {
        assert_eq!(
            cleared.len,
            self.segs.len(),
            "star mask built for another word"
        );
        self.cleared = Some(cleared);
        self
    }

    /// Whether the segment at physical index `p` is an optional star that has not been cleared; the common segment has no star, so that flag is read first.
    #[inline(always)]
    fn is_star_at(&self, p: usize) -> bool {
        let s = &self.segs[p];
        s.iterative && s.optional && !self.cleared.is_some_and(|c| c.contains(p))
    }

    /// `is_star_at` for the segment at traversal index `j`, whose segment the caller already holds.
    #[inline(always)]
    fn is_star_seg(&self, j: usize, seg: &Segment) -> bool {
        seg.iterative && seg.optional && !self.cleared.is_some_and(|c| c.contains(self.phys(j)))
    }

    /// `is_star_at` for the segment at traversal index `j`.
    #[inline(always)]
    fn is_star(&self, j: usize) -> bool {
        self.is_star_at(self.phys(j))
    }

    /// Convenience constructor from raw lane vectors (no optional segments).
    pub fn from_lanes(fst: &'f Fst, segs: Vec<Vec<u64>>) -> Self {
        Transduce::new(fst, segs.into_iter().map(Segment::new).collect::<Vec<_>>())
    }

    pub fn anchored(mut self, start: bool, end: bool) -> Self {
        self.start_anchor = start;
        self.end_anchor = end;
        self
    }

    /// Enumerate only canonical tilings of runs of interchangeable optional segments; the proof and the `run_end`/`arc_ok` contract are in `docs/divergences/130-optional-run-canonical-tilings.md`.
    /// Call after `clearing_stars`: the gate reads the stars as cleared at the time of the call.
    pub fn interchangeable_runs(mut self, run_end: Vec<u32>, arc_ok: Vec<bool>) -> Self {
        if self.dir == Direction::LeftToRight
            && run_end.len() == self.segs.len()
            && !(0..self.segs.len()).any(|p| self.is_star_at(p))
        {
            self.interchange = Some(Interchange { run_end, arc_ok });
        }
        self
    }

    /// Drop every instance that closes `group` at an end `e` with `!end_ok[e]`, when the group's start is preceded by optional segments only; the match list is then the unmasked one minus those matches, in the same order. Does nothing (every match kept) unless the automaton writes the group's registers in a way the proof covers: see `Fst::final_group_close_arcs`.
    pub fn group_end_mask(mut self, group: &str, end_ok: &'f [bool]) -> Self {
        if self.dir != Direction::LeftToRight {
            return self;
        }
        if let Some(close) = self.fst.final_group_close_arcs(group) {
            let optional_lead = self.segs.iter().take_while(|s| s.optional).count();
            self.group_mask = Some(GroupEndMask {
                closing: &close.arcs,
                start_reg: close.start_reg as usize,
                end_reg: close.end_reg as usize,
                end_ok,
                optional_lead,
            });
        }
        self
    }

    /// Turn the tail cut-off (see `Fst::tail_loop`) on or off; it is on by default and changes no match, only the work. Off is the plain walk the cut-off must equal.
    pub fn tail_cutoff(mut self, on: bool) -> Self {
        self.tail_cutoff = on;
        self
    }

    #[inline]
    fn arc_ctx(&self, index: usize, arc_index: usize) -> ArcCtx {
        ArcCtx {
            guard: self.run_guard(index, arc_index),
            closes_masked_group: self
                .group_mask
                .as_ref()
                .is_some_and(|m| m.closing[arc_index]),
        }
    }

    /// True when the registers just written by a closing arc put the group's end at a position the caller marked as not ending a root.
    #[inline]
    fn masked_out(&self, registers: &[Packed]) -> bool {
        let Some(m) = &self.group_mask else {
            return false;
        };

        let (start, end) = (registers[m.start_reg * 2], registers[m.end_reg * 2 + 1]);
        if start.0 & 1 == 0 || end.0 & 1 == 0 {
            return false;
        }
        if start.0 >> 1 == end.0 >> 1 {
            return false; // `Fst::get_offsets` reads an empty capture as unset
        }
        let (start, end) = ((start.0 >> 2) as usize, (end.0 >> 2) as usize);
        start <= end && end < m.end_ok.len() && start <= m.optional_lead && !m.end_ok[end]
    }

    /// The end of the run holding `index` when the arc is `ok`, else 0.
    #[inline]
    fn run_guard(&self, index: usize, arc_index: usize) -> u32 {
        match &self.interchange {
            Some(x) if x.arc_ok[arc_index] => x.run_end[index],
            _ => 0,
        }
    }

    fn n(&self) -> usize {
        self.segs.len()
    }

    /// `counts[i]`: the segments at traversal index `i` or later that cannot be skipped (`counts[n] == 0`).
    fn required_suffix_counts(&self) -> Vec<u32> {
        let n = self.n();
        let mut counts = vec![0u32; n + 1];
        for i in (0..n).rev() {
            counts[i] = counts[i + 1] + u32::from(!self.seg(i).optional);
        }
        counts
    }

    // --- offset helpers (linear model, direction-aware) ---------------------------------------

    /// Physical segment index for traversal index `j` (`GetNodes(_dir)` ordering): L2R is the identity; R2L reverses.
    #[inline]
    fn phys(&self, j: usize) -> usize {
        match self.dir {
            Direction::LeftToRight => j,
            Direction::RightToLeft => self.n() - 1 - j,
        }
    }

    /// The input segment at traversal index `j` (physically remapped under R2L). Callers guard `j < n`.
    #[inline]
    fn seg(&self, j: usize) -> &Segment {
        &self.segs[self.phys(j)]
    }

    /// Direction-relative start offset `Range.GetStart(_dir)`: physical left of `phys(j)` under L2R, physical right under R2L.
    #[inline]
    fn ann_start(&self, j: usize) -> i32 {
        match self.dir {
            Direction::LeftToRight => j as i32,
            Direction::RightToLeft => (self.n() - j) as i32,
        }
    }
    /// Direction-relative end offset `Range.GetEnd(_dir)`: physical right of `phys(j)` under L2R, physical left under R2L.
    #[inline]
    fn ann_end(&self, j: usize) -> i32 {
        match self.dir {
            Direction::LeftToRight => j as i32 + 1,
            Direction::RightToLeft => (self.n() - 1 - j) as i32,
        }
    }
    /// Direction-relative end-of-data offset: `GetLast(_dir).Range.GetEnd(_dir)` -- physical right end `n` under L2R, physical left end `0` under R2L.
    #[inline]
    fn end_pos(&self) -> i32 {
        match self.dir {
            Direction::LeftToRight => self.n() as i32,
            Direction::RightToLeft => 0,
        }
    }
    /// The **physical** `Range.Start` of the next annotation (or end-of-data) -- C# `FstResult.NextAnnotation`, compared via direction-agnostic `Range.CompareTo` before `ResultCompare`'s own R2L sign flip.
    #[inline]
    fn next_ann_pos(&self, j: usize) -> i32 {
        if j < self.n() {
            self.phys(j) as i32
        } else {
            match self.dir {
                Direction::LeftToRight => self.n() as i32,
                Direction::RightToLeft => 0,
            }
        }
    }

    // --- command execution (TraversalMethodBase.ExecuteCommands) -----------------------------

    fn execute_commands(registers: &mut [Packed], cmds: &[Cmd], start: Packed, end: Packed) {
        for cmd in cmds {
            if !crate::work::consume() {
                return;
            }
            let d = cmd.dest as usize;
            if cmd.src == CURRENT_POSITION {
                registers[d * 2] = start;
                registers[d * 2 + 1] = end;
            } else {
                let s = cmd.src as usize;
                registers[d * 2] = registers[s * 2];
                registers[d * 2 + 1] = registers[s * 2 + 1];
            }
        }
    }

    fn state_arcs(&self, state: usize) -> &[crate::fst::Arc] {
        let m = &self.fst.states[state];
        &self.fst.arcs[m.arc_lo as usize..m.arc_hi as usize]
    }

    fn check_input_match(&self, arc: &crate::fst::Arc, ann_index: usize) -> bool {
        ann_index < self.n()
            && self
                .fst
                .constraint(arc.constraint)
                .matches(&self.seg(ann_index).lanes)
    }

    /// C# `CheckAccepting` (TraversalMethodBase.cs:130-191), acceptor path.
    fn check_accepting(
        &self,
        ann_index: usize,
        registers: &[Packed],
        state: usize,
        cur_results: &mut Vec<FstResult>,
    ) {
        self.accept_at(ann_index, registers, state, cur_results, true);
    }

    /// `check_accepting`, charging a unit per result only when `charged`.
    fn accept_at(
        &self,
        ann_index: usize,
        registers: &[Packed],
        state: usize,
        cur_results: &mut Vec<FstResult>,
        charged: bool,
    ) {
        let meta = self.fst.states[state];
        if !meta.accepting {
            return;
        }
        if self.end_anchor && ann_index != self.n() {
            return;
        }
        if charged && !crate::work::consume() {
            return;
        }
        let next_ann = self.next_ann_pos(ann_index);
        pg_cost::add_registers(registers.len());
        let fin = &self.fst.commands[meta.fin_lo as usize..meta.fin_hi as usize];
        // The finisher commands write a private copy; with none, the live registers are read as they are, and with some the copy stays on the stack unless the automaton has an unusually large register file.
        let mut packed: smallvec::SmallVec<[Packed; 32]> = smallvec::SmallVec::new();
        let finished: &[Packed] = if fin.is_empty() {
            registers
        } else {
            packed.extend_from_slice(registers);
            Self::execute_commands(&mut packed, fin, Packed::UNSET, Packed::UNSET);
            &packed
        };
        let match_registers: Vec<Register> = finished.iter().map(|r| r.unpack()).collect();

        let infos = &self.fst.accept_infos[meta.accept_lo as usize..meta.accept_hi as usize];
        if infos.is_empty() {
            cur_results.push(FstResult {
                id: None,
                registers: match_registers,
                priority: -1,
                is_lazy: false,
                next_ann,
                order: cur_results.len(),
            });
        } else {
            // Each info needs its own copy of the registers; the last one takes the original.
            let mut match_registers = Some(match_registers);
            for (k, info) in infos.iter().enumerate() {
                if charged && !crate::work::consume() {
                    return;
                }
                let mine = if k + 1 == infos.len() {
                    match_registers.take().expect("kept for the last info")
                } else {
                    match_registers
                        .as_ref()
                        .expect("kept until the last info")
                        .clone()
                };
                pg_cost::add_registers(mine.len());
                cur_results.push(FstResult {
                    id: info.id.clone(),
                    registers: mine,
                    priority: info.priority,
                    is_lazy: false,
                    next_ann,
                    order: cur_results.len(),
                });
            }
        }
    }

    /// C# `Advance` (TraversalMethodBase.cs:248-351), appending continuations before the caller visits them.
    fn advance(
        &self,
        mut inst: Inst,
        arc: &crate::fst::Arc,
        ctx: ArcCtx,
        optional: bool,
        cur_results: &mut Vec<FstResult>,
        out: &mut Vec<Inst>,
    ) {
        if !crate::work::consume() {
            return;
        }
        let start_ann = inst.ann_index;
        let next_index = start_ann + 1; // GetNextNonoverlappingAnnotationIndex, linear
        let end = self.ann_end(start_ann);
        // Borrowed straight from the CSR pool; most arcs have an EMPTY command range, so `Rc::make_mut` deep-copies the shared register scaffold only when an arc genuinely writes.
        // See `docs/research/pg-fst-traverse-design-notes.md` for why finisher command ranges are unaffected.
        let arc_cmds = &self.fst.commands[arc.cmd_lo as usize..arc.cmd_hi as usize];

        if next_index < self.n() {
            let next_offset = self.ann_start(next_index);
            let next_start = true;

            // optional next annotation -> also spawn the "skip it" path (registers pre-command).
            if self.seg(next_index).optional {
                let mut ti = inst.clone(); // O(1): registers shared, deep-copied only on write
                ti.ann_index = next_index;
                self.advance(ti, arc, ctx, true, cur_results, out);
            }

            // A skip that stops inside the run the consumed node belongs to is a non-canonical tiling.
            if optional && (next_index as u32) < ctx.guard {
                return;
            }

            if !arc_cmds.is_empty() {
                if Rc::strong_count(&inst.registers) > 1 {
                    pg_cost::add_registers(inst.registers.len());
                }
                let regs = writable(&mut inst.registers);
                Self::execute_commands(
                    regs,
                    arc_cmds,
                    Packed::at(next_offset, next_start),
                    Packed::at(end, false),
                );
            }
            if ctx.closes_masked_group && self.masked_out(&inst.registers) {
                return;
            }
            if !optional || self.end_anchor {
                self.check_accepting(
                    next_index,
                    &inst.registers,
                    arc.target as usize,
                    cur_results,
                );
            }
            // An optional iterative annotation stays available after an arc to another state (C# `Advance`, `startAnn`).
            let again = {
                (!optional && self.is_star(start_ann) && arc.target as usize != inst.state).then(
                    || {
                        let mut again = inst.clone();
                        again.state = arc.target as usize;
                        again.ann_index = start_ann;
                        again
                    },
                )
            };
            inst.state = arc.target as usize;
            inst.ann_index = next_index;
            out.push(inst);
            out.extend(again);
        } else {
            let next_offset = self.end_pos();
            if !arc_cmds.is_empty() {
                if Rc::strong_count(&inst.registers) > 1 {
                    pg_cost::add_registers(inst.registers.len());
                }
                let regs = writable(&mut inst.registers);
                Self::execute_commands(
                    regs,
                    arc_cmds,
                    Packed::at(next_offset, false),
                    Packed::at(end, false),
                );
            }
            if ctx.closes_masked_group && self.masked_out(&inst.registers) {
                return;
            }
            self.check_accepting(self.n(), &inst.registers, arc.target as usize, cur_results);
            // The last annotation may be a star too, so a word-final restored deletion repeats (C# has no such branch).
            let again = {
                (!optional && self.is_star(start_ann) && arc.target as usize != inst.state).then(
                    || {
                        let mut again = inst.clone();
                        again.state = arc.target as usize;
                        again.ann_index = start_ann;
                        again
                    },
                )
            };
            inst.state = arc.target as usize;
            inst.ann_index = self.n();
            out.push(inst);
            out.extend(again);
        }
    }

    /// C# `Initialize` (TraversalMethodBase.cs:193-246), linear model. Advances `ann_index` past the single co-starting annotation and returns seed instances.
    fn initialize(
        &self,
        ann_index: &mut usize,
        registers: &mut [Packed],
        cmds: &[Cmd],
        init_anns: &mut InitAnns,
        insts: &mut Vec<Inst>,
    ) {
        if !crate::work::consume() {
            return;
        }
        let offset = self.ann_start(*ann_index);

        if self.start_anchor && self.seg(*ann_index).optional {
            let next_index = *ann_index + 1;
            if next_index != self.n() {
                pg_cost::add_registers(registers.len());
                let mut regs = registers.to_vec();
                let mut ni = next_index;
                self.initialize(&mut ni, &mut regs, cmds, init_anns, insts);
            }
        }

        Self::execute_commands(registers, cmds, Packed::at(offset, true), Packed::UNSET);

        // linear: exactly one annotation starts at `offset`.
        if *ann_index < self.n() && !init_anns.contains(ann_index) {
            pg_cost::add_registers(registers.len());
            insts.push(Inst {
                state: self.fst.start() as usize,
                ann_index: *ann_index,
                registers: Rc::from(&*registers),
                record: None,
            });
            init_anns.insert(*ann_index);
        }
        *ann_index += 1;
    }

    fn check_accepting_start_state(
        &self,
        init_anns: &InitAnns,
        registers: &[Packed],
        cur_results: &mut Vec<FstResult>,
    ) {
        let start = self.fst.start() as usize;
        if !self.fst.states[start].accepting {
            return;
        }
        for &ann_index in init_anns {
            self.check_accepting(ann_index, registers, start, cur_results);
        }
    }

    /// The shared commands of `state` when it is a tail loop state (`Fst::tail_loop`) none of whose arcs closes the masked group.
    fn tail_loop_of(&self, state: usize) -> Option<&[Cmd]> {
        let cmds = self.fst.tail_loop(state)?;
        let meta = &self.fst.states[state];
        match &self.group_mask {
            Some(m) if (meta.arc_lo as usize..meta.arc_hi as usize).any(|a| m.closing[a]) => None,
            _ => Some(cmds),
        }
    }

    // --- per-start-position traversal ---------------------------------------------------------

    fn traverse_from(
        &self,
        ann_index: &mut usize,
        init_registers: &mut [Packed],
        cmds: &[Cmd],
        init_anns: &mut InitAnns,
        scratch: &mut Scratch,
    ) -> Vec<FstResult> {
        let deterministic = self.fst.is_deterministic();
        // The work lists are the run's scratch: emptied here (an earlier start position may have returned early), refilled below, never read across start positions.
        let Scratch {
            stack,
            continuations,
            seen,
        } = scratch;
        stack.clear();
        continuations.clear();
        self.initialize(ann_index, init_registers, cmds, init_anns, stack);
        let mut cur_results: Vec<FstResult> = Vec::new();

        if deterministic {
            let __o2_det_start = profile::start();
            while let Some(inst) = stack.pop() {
                // `Arc` is `Copy` and `state_arcs` borrows straight from the frozen `Fst`'s CSR pool, so the slice is iterated in place instead of cloned into a fresh `Vec` every pop.
                let arcs = self.state_arcs(inst.state);
                let mut advanced = false;
                let arc_base = self.fst.states[inst.state].arc_lo as usize;
                for (arc_offset, arc) in arcs.iter().enumerate() {
                    let arc_index = arc_base + arc_offset;
                    if !crate::work::consume() {
                        return Vec::new();
                    }
                    if self.check_input_match(arc, inst.ann_index) {
                        let ctx = self.arc_ctx(inst.ann_index, arc_index);
                        self.advance(inst, arc, ctx, false, &mut cur_results, continuations);
                        for ni in continuations.drain(..) {
                            stack.push(ni);
                        }
                        advanced = true;
                        break;
                    }
                }
                let _ = advanced;
            }
            if let Some(start) = __o2_det_start {
                profile::record_det(start.elapsed().as_nanos());
            }
        } else {
            let __o2_nondet_start = profile::start();
            // Keyed on the full (state, ann_index, register contents) triple, since two insts at the same (state, ann_index) with different registers are genuinely different analyses.
            let n = self.n();
            let fst_states = self.fst.states.len();
            let slots = self.fst.register_count() as usize * 2;
            seen.reset();
            let traversed = &mut *seen;
            let min_hops = self.fst.min_hops_to_accept();
            // A star can be read again, so from the last one back the arcs still takeable have no bound.
            let last_star = (0..n).rev().find(|&j| self.is_star(j));
            // Under an end anchor every required segment still ahead costs one more arc.
            let max_hops = self.fst.max_hops_to_accept();
            let required_after = (self.end_anchor
                && max_hops[self.fst.start() as usize] != u32::MAX)
                .then(|| self.required_suffix_counts());
            // The tail cut-off needs every result at the end of the input (an end anchor), no tiling guard, and no hop bound that depends on the segments still required.
            let tail_cutoff = self.tail_cutoff
                && self.end_anchor
                && self.interchange.is_none()
                && required_after.is_none();
            let mut tail_reach: Vec<TailReach> = Vec::new();
            while let Some(mut inst) = stack.pop() {
                if tail_cutoff && inst.ann_index < n {
                    if let Some(cmds) = self.tail_loop_of(inst.state) {
                        let slot = match tail_reach.iter().position(|r| r.state == inst.state) {
                            Some(slot) => slot,
                            None => {
                                tail_reach.push(TailReach::new(inst.state, n));
                                tail_reach.len() - 1
                            }
                        };
                        if tail_reach[slot].reaches(self, inst.ann_index) {
                            // The cut charges its command writes but not the result: the arc that made this instance paid, and the walk this replaces merges walks that end alike and pays for one result where the cut makes each, so charging the result could cost more. Every walk to the end writes the loop destinations from the last segment it passes: the end of the input, as `advance` does when no segment follows.
                            let regs = writable(&mut inst.registers);
                            Self::execute_commands(
                                regs,
                                cmds,
                                Packed::at(self.end_pos(), false),
                                Packed::at(self.ann_end(n - 1), false),
                            );
                            self.accept_at(n, &inst.registers, inst.state, &mut cur_results, false);
                        }
                        continue;
                    }
                }
                // See the deterministic branch's comment above: `Arc` is `Copy` and this slice borrows straight from the frozen `Fst`, so no per-pop clone is needed.
                let arcs = self.state_arcs(inst.state);
                let arc_base = self.fst.states[inst.state].arc_lo as usize;
                for (arc_offset, arc) in arcs.iter().enumerate() {
                    let arc_index = arc_base + arc_offset;
                    if !crate::work::consume() {
                        return Vec::new();
                    }
                    // frozen FSTs have no epsilon arcs; only the input-match branch fires.
                    if self.check_input_match(arc, inst.ann_index) {
                        // Min-hops-to-accept pruning: `remaining` upper-bounds arcs still takeable, and if even that many hops cannot reach an accepting state from `arc.target`, no thread through this arc can ever produce a result.
                        // See `docs/research/pg-fst-traverse-design-notes.md` for why `remaining` is a true upper bound in both traversal directions.
                        let remaining = if last_star.is_some_and(|j| j >= inst.ann_index) {
                            u32::MAX
                        } else {
                            (n - inst.ann_index - 1) as u32
                        };
                        if min_hops[arc.target as usize] > remaining {
                            continue;
                        }
                        if let Some(required) = &required_after {
                            if required[inst.ann_index + 1] > max_hops[arc.target as usize] {
                                continue;
                            }
                        }
                        let ctx = self.arc_ctx(inst.ann_index, arc_index);
                        self.advance(
                            inst.clone(),
                            arc,
                            ctx,
                            false,
                            &mut cur_results,
                            continuations,
                        );
                        for mut new_inst in continuations.drain(..) {
                            let parent = inst.record.map(|r| (r, &*inst.registers));
                            match traversed.insert(&new_inst, parent, fst_states, n, slots) {
                                Insert::New(record) => {
                                    new_inst.record = record;
                                    stack.push(new_inst);
                                }
                                Insert::Present => {}
                                Insert::Ceiling => return Vec::new(),
                            }
                        }
                    }
                }
            }
            if let Some(start) = __o2_nondet_start {
                profile::record_nondet(start.elapsed().as_nanos(), traversed.len());
            }
            // The visited set's charge is returned when the traversal ends, as before; only its table is kept for the next start position.
            traversed.reset();
        }

        self.check_accepting_start_state(init_anns, init_registers, &mut cur_results);
        cur_results
    }

    // --- Transduce (Fst.cs:304-414) -----------------------------------------------------------

    fn run(&self, all_matches: bool) -> Vec<FstResult> {
        let __o2_start = profile::start();
        let __o2_result = self.run_inner(all_matches);
        if let Some(start) = __o2_start {
            profile::record_run(start.elapsed().as_nanos());
        }
        __o2_result
    }

    fn run_inner(&self, all_matches: bool) -> Vec<FstResult> {
        if self.n() == 0 {
            return Vec::new();
        }
        let reg_slots = self.fst.register_count() as usize * 2;
        let mut result_list: Vec<FstResult> = Vec::new();
        let mut init_anns = InitAnns::default();
        let mut ann_index = 0usize;
        let mut scratch = Scratch::default();
        let mut init_registers = vec![Packed::UNSET; reg_slots];
        // The non-position initializer commands do not depend on the start position.
        let cmds: Vec<Cmd> = self
            .fst
            .initializers
            .iter()
            .filter(|cmd| cmd.dest != 0)
            .copied()
            .collect();

        while ann_index < self.n() {
            if !crate::work::consume() {
                return Vec::new();
            }
            pg_cost::add_registers(reg_slots);
            init_registers.fill(Packed::UNSET);
            let offset = self.ann_start(ann_index);
            // initializers: dest==0 set directly; others -> cmds (Fst.cs:376-387).
            if self.fst.initializers.iter().any(|cmd| cmd.dest == 0) {
                init_registers[0] = Packed::at(offset, true);
            }

            let mut cur = self.traverse_from(
                &mut ann_index,
                &mut init_registers,
                &cmds,
                &mut init_anns,
                &mut scratch,
            );
            if crate::work::stopped() {
                return Vec::new();
            }
            if !cur.is_empty() {
                cur.sort_by(|a, b| self.result_compare(a, b));
                result_list.append(&mut cur);
                if !all_matches {
                    break;
                }
            }

            if self.start_anchor {
                break;
            }
        }

        if all_matches {
            let __o2_distinct_start = profile::start();
            let __o2_distinct_input_len = result_list.len();
            let __o2_distinct_result = distinct(result_list);
            if let Some(start) = __o2_distinct_start {
                profile::record_distinct(start.elapsed().as_nanos(), __o2_distinct_input_len);
            }
            __o2_distinct_result
        } else {
            result_list
        }
    }

    /// All matches (C# `Transduce(..., out IEnumerable results)` / `Matcher.AllMatches`).
    pub fn all_matches(&self) -> Vec<FstResult> {
        self.run(true)
    }

    /// The single best match (C# `Transduce(..., out FstResult)` → `results.First()`).
    pub fn first_match(&self) -> Option<FstResult> {
        self.run(false).into_iter().next()
    }

    /// A register-free superset acceptance test over the same arcs and shapes: `false` proves `all_matches` is empty, `true` proves nothing. Returns `(accepts, work)`. It ignores registers, commands, the tiling guard, hop pruning and work budgets, so it can only accept more than `all_matches` finds; it never consumes work itself, and the caller charges `work`. The live states at a position are one `u64`, so the pass allocates nothing; an automaton of more than 64 states or constraints is not tested and always answers `true` at no charge. Work is one per constraint evaluated against a segment, each at most once per position however many arcs share it.
    pub fn may_accept(&self) -> (bool, u64) {
        let n = self.n();
        if n == 0 {
            return (false, 0);
        }
        if self.fst.states.len() > 64 || self.fst.constraints.len() > 64 {
            return (true, 0);
        }
        let deterministic = self.fst.is_deterministic();
        let start = 1u64 << self.fst.start();
        // The start state is seeded at position 0, and under a start anchor at each position reached by skipping optional segments; otherwise at every position before the end.
        let mut seed_end = 0;
        if self.start_anchor {
            while seed_end + 1 < n && self.seg(seed_end).optional {
                seed_end += 1;
            }
        } else {
            seed_end = n - 1;
        }
        // States that arrived by an arc (or by skipping an optional segment), as opposed to seeds.
        let mut arrived = 0u64;
        let mut work = 0u64;
        for i in 0..=n {
            let live = arrived | if i <= seed_end { start } else { 0 };
            if live == 0 {
                if i > seed_end {
                    return (false, work);
                }
                continue;
            }
            if i == n || !self.end_anchor {
                let mut bits = live;
                while bits != 0 {
                    let st = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if self.fst.states[st].accepting {
                        return (true, work);
                    }
                }
            }
            if i == n {
                break;
            }
            let seg = self.seg(i);
            let star = self.is_star_seg(i, seg);
            let mut evaluated = 0u64;
            let mut matched = 0u64;
            let mut next = 0u64;
            let mut bits = live;
            // A Kleene star is consumed again from every state it reached, to a fixpoint.
            loop {
                let mut reached = 0u64;
                while bits != 0 {
                    let st = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    for arc in self.state_arcs(st) {
                        let bit = 1u64 << arc.constraint.0;
                        if evaluated & bit == 0 {
                            evaluated |= bit;
                            work += 1;
                            if self.fst.constraint(arc.constraint).matches(&seg.lanes) {
                                matched |= bit;
                            }
                        }
                        if matched & bit != 0 {
                            reached |= 1u64 << arc.target;
                            if deterministic {
                                break;
                            }
                        }
                    }
                }
                let fresh = reached & !next;
                next |= reached;
                if !star || fresh == 0 {
                    break;
                }
                bits = fresh;
            }
            arrived = next | if seg.optional { arrived } else { 0 };
        }
        (false, work)
    }

    /// Does the automaton accept? (any match exists).
    pub fn accepts(&self) -> bool {
        self.first_match().is_some()
    }

    /// C# `ResultCompare` (Fst.cs:416-441), minus the `Priorities` zip tiebreak: byte-parity-only machinery, removed after verifying order-invariance by A/B diffing under step-caps low enough to force the code path it existed for.
    /// See `docs/research/pg-fst-traverse-design-notes.md` for the verification methodology.
    pub fn result_compare(&self, x: &FstResult, y: &FstResult) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        let c = x.priority.cmp(&y.priority);
        if c != Ordering::Equal {
            return c;
        }
        // -x.NextAnnotation.CompareTo(y.NextAnnotation)
        let mut c = y.next_ann.cmp(&x.next_ann);
        if self.fst.direction() == Direction::RightToLeft {
            c = c.reverse();
        }
        if self.fst.is_deterministic() && x.is_lazy {
            c = c.reverse();
        }
        if c != Ordering::Equal {
            return c;
        }
        x.order.cmp(&y.order)
    }
}

#[cfg(test)]
mod tests;
