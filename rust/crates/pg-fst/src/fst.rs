//! Frozen CSR finite-state automaton, built by `crate::optimize` and consumed by `crate::traverse`.

use crate::lanes::{flat_subsumes, UNCONSTRAINED};
use crate::{AcceptInfo, Cmd, ConstraintId, Direction};
use pg_featstruct::flat_unifiable;

/// A determinized/epsilon-removed arc input: a positive constraint plus a set of negated constraints (C# `Input`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatchInput {
    /// Canonical positive constraint lanes (an empty slice matches any segment).
    pub pos: Vec<u64>,
    pub negated: Vec<Vec<u64>>,
    /// Further positive rows, any of which accepts in place of `pos`; empty on a determinized arc.
    pub also: Vec<Vec<u64>>,
}

impl MatchInput {
    /// C# `Input.Matches`: unifiable with the positive constraint and not unifiable with any negated one.
    #[inline]
    pub fn matches(&self, seg: &[u64]) -> bool {
        (flat_unifiable(seg, &self.pos) || self.also.iter().any(|row| flat_unifiable(seg, row)))
            && self.negated.iter().all(|n| !flat_unifiable(seg, n))
    }

    /// C# `Input.IsSatisfiable` (Input.cs:60-63): no negated constraint subsumes the positive one.
    #[inline]
    pub fn is_satisfiable(&self) -> bool {
        self.negated.iter().all(|n| !flat_subsumes(n, &self.pos))
    }
}

/// A CSR arc: target state, interned constraint, and a range of register commands to run when taken.
#[derive(Copy, Clone, Debug)]
pub struct Arc {
    pub target: u32,
    pub constraint: ConstraintId,
    pub cmd_lo: u32,
    pub cmd_hi: u32,
    /// Arc priority from `MarkArcPriorities`, consumed by the nondeterministic traversal's tiebreak.
    pub priority: i32,
}

/// The arcs that end a capture group for good, and the registers its start and end are reported from.
#[derive(Clone, Debug)]
pub struct GroupClose {
    pub arcs: Vec<bool>,
    pub start_reg: i32,
    pub end_reg: i32,
}

/// A CSR state: accept flag plus ranges into the shared `accept_infos`, `commands`, and `arcs` pools.
#[derive(Copy, Clone, Debug)]
pub struct StateMeta {
    pub accepting: bool,
    pub accept_lo: u32,
    pub accept_hi: u32,
    pub fin_lo: u32,
    pub fin_hi: u32,
    pub arc_lo: u32,
    pub arc_hi: u32,
}

/// The frozen automaton.
#[derive(Debug)]
pub struct Fst {
    pub(crate) states: Vec<StateMeta>,
    pub(crate) arcs: Vec<Arc>,
    pub(crate) commands: Vec<Cmd>,
    pub(crate) accept_infos: Vec<AcceptInfo>,
    pub(crate) constraints: Vec<MatchInput>,
    pub(crate) start: u32,
    pub(crate) deterministic: bool,
    pub(crate) direction: Direction,
    pub(crate) register_count: u32,
    /// Group name → start tag (end tag is `+1`), C# `_groups`.
    pub(crate) groups: Vec<(String, i32)>,
    /// Commands run once at the start of each traversal attempt (C# `_initializers`).
    pub(crate) initializers: Vec<Cmd>,
    /// Per-state admissible lower bound on arcs-to-accept, ignoring constraints (`u32::MAX` sentinel = no accepting state reachable).
    /// See `docs/research/pg-fst-optimize-design-notes.md`.
    pub(crate) min_hops_to_accept: Vec<u32>,
    /// Per-state upper bound on the arcs of any path to an accepting state, ignoring constraints; `u32::MAX` means unbounded (a cycle can be walked before accepting) or no accepting state is reachable.
    pub(crate) max_hops_to_accept: Vec<u32>,
    /// Per entry of `groups`, same index: what `final_group_close_arcs` answers for that group. Built with the automaton, never on first use.
    pub(crate) group_close: Vec<Option<GroupClose>>,
    /// Per state: the command range every arc of an accepting self-loop state shares, else `None`; see `Fst::tail_loop`.
    pub(crate) tail_loops: Vec<Option<(u32, u32)>>,
}

impl Fst {
    pub fn is_deterministic(&self) -> bool {
        self.deterministic
    }
    pub fn state_count(&self) -> usize {
        self.states.len()
    }
    pub fn arc_count(&self) -> usize {
        self.arcs.len()
    }
    pub fn register_count(&self) -> u32 {
        self.register_count
    }
    pub fn start(&self) -> u32 {
        self.start
    }
    pub fn direction(&self) -> Direction {
        self.direction
    }
    pub fn states(&self) -> &[StateMeta] {
        &self.states
    }
    pub fn arcs(&self) -> &[Arc] {
        &self.arcs
    }
    pub(crate) fn constraint(&self, id: ConstraintId) -> &MatchInput {
        &self.constraints[id.0 as usize]
    }
    /// See the field doc: per-state admissible lower bound on arcs-to-accept, indexed by state id.
    #[inline]
    pub(crate) fn min_hops_to_accept(&self) -> &[u32] {
        &self.min_hops_to_accept
    }

    /// See the field doc: per-state upper bound on arcs-to-accept, indexed by state id.
    #[inline]
    pub(crate) fn max_hops_to_accept(&self) -> &[u32] {
        &self.max_hops_to_accept
    }

    /// The commands of a tail loop state, `None` for any other state. A tail loop state is an accepting, non-start state whose arcs all lead back to itself and all run the same commands, each copying the current position. Walking it from position `p` before the end of the input therefore reaches an accept only at the end, only by consuming or skipping the remaining segments, and always with the same registers: those of the entering instance with each command's destination set to the end of the input.
    pub(crate) fn tail_loop(&self, state: usize) -> Option<&[Cmd]> {
        self.tail_loops[state].map(|(lo, hi)| &self.commands[lo as usize..hi as usize])
    }

    /// Whether any state is a tail loop state (see `tail_loop`), so a traversal can stop expanding instances that reach it.
    pub fn has_tail_loop(&self) -> bool {
        (0..self.states.len()).any(|i| self.tail_loop(i).is_some())
    }

    pub(crate) fn compute_tail_loops(&self) -> Vec<Option<(u32, u32)>> {
        let loops: Vec<_> = (0..self.states.len())
            .map(|i| self.compute_tail_loop(i))
            .collect();
        debug_assert_eq!(loops.len(), self.states.len());
        loops
    }

    fn compute_tail_loop(&self, state: usize) -> Option<(u32, u32)> {
        let meta = &self.states[state];
        if !meta.accepting || state == self.start as usize || meta.arc_lo == meta.arc_hi {
            return None;
        }
        let arcs = &self.arcs[meta.arc_lo as usize..meta.arc_hi as usize];
        let first = arcs[0];
        let cmds = |arc: &Arc| &self.commands[arc.cmd_lo as usize..arc.cmd_hi as usize];
        let same = arcs
            .iter()
            .all(|arc| arc.target as usize == state && cmds(arc) == cmds(&first));
        let current_position_only = cmds(&first)
            .iter()
            .all(|c| c.src == crate::CURRENT_POSITION);
        (same && current_position_only).then_some((first.cmd_lo, first.cmd_hi))
    }

    /// Per arc, the groups it closes and the groups it opens, by name: a group's end (`tag + 1`) or start (`tag`) register is written either by the arc itself or by a finisher copying a register that arc wrote. `None` when any arc command copies a register, a finisher writes the current position, or two accepting states disagree about what a register means.
    pub fn arc_group_events(&self) -> Option<Vec<(Vec<&str>, Vec<&str>)>> {
        // (group index, is_close) per register a finisher copies a group tag from.
        let mut via_finisher: Vec<(i32, usize, bool)> = Vec::new();
        for state in self.states.iter().filter(|s| s.accepting) {
            for cmd in &self.commands[state.fin_lo as usize..state.fin_hi as usize] {
                if cmd.src == crate::CURRENT_POSITION {
                    return None;
                }
                for (group, (_, tag)) in self.groups.iter().enumerate() {
                    for (dest, close) in [(*tag, false), (*tag + 1, true)] {
                        if cmd.dest == dest && !via_finisher.contains(&(cmd.src, group, close)) {
                            via_finisher.push((cmd.src, group, close));
                        }
                    }
                }
            }
        }
        let mut events = Vec::with_capacity(self.arcs.len());
        for arc in &self.arcs {
            let (mut closes, mut opens) = (Vec::new(), Vec::new());
            for cmd in &self.commands[arc.cmd_lo as usize..arc.cmd_hi as usize] {
                if cmd.src != crate::CURRENT_POSITION {
                    return None;
                }
                let direct = self
                    .groups
                    .iter()
                    .enumerate()
                    .flat_map(|(group, (_, tag))| {
                        [
                            (cmd.dest == *tag, group, false),
                            (cmd.dest == *tag + 1, group, true),
                        ]
                    });
                let finished = via_finisher
                    .iter()
                    .map(|&(register, group, close)| (register == cmd.dest, group, close));
                for (hit, group, close) in direct.chain(finished) {
                    if hit {
                        let name = self.groups[group].0.as_str();
                        if close {
                            closes.push(name)
                        } else {
                            opens.push(name)
                        }
                    }
                }
            }
            events.push((closes, opens));
        }
        Some(events)
    }

    /// Per arc: whether it leaves the states from which an arc can still write the start or end of group `name`, so the registers it carries are the ones a finisher reports. `None` when the automaton uses register copies, finisher chains, initializers on the end register, or accepting states that route the group's registers differently; and when no arc qualifies.
    pub fn final_group_close_arcs(&self, name: &str) -> Option<&GroupClose> {
        // Linear in the group count, which is small per automaton, and it allocates nothing.
        let i = self.groups.iter().position(|(n, _)| n == name)?;
        self.group_close[i].as_ref()
    }

    pub(crate) fn compute_group_closes(&self) -> Vec<Option<GroupClose>> {
        self.groups
            .iter()
            .map(|(name, _)| self.compute_group_close(name))
            .collect::<Vec<_>>()
    }

    fn compute_group_close(&self, name: &str) -> Option<GroupClose> {
        let tag = self.group_tag(name)?;
        // Register each accepting state reports the group's start and end from, which every accepting state must agree on.
        let mut reported: Option<(i32, i32)> = None;
        for state in self.states.iter().filter(|s| s.accepting) {
            let fin = &self.commands[state.fin_lo as usize..state.fin_hi as usize];
            if fin
                .iter()
                .any(|c| c.src == crate::CURRENT_POSITION || fin.iter().any(|d| d.dest == c.src))
            {
                return None;
            }
            let source = |dest: i32| fin.iter().find(|c| c.dest == dest).map_or(dest, |c| c.src);
            let here = (source(tag), source(tag + 1));
            if *reported.get_or_insert(here) != here {
                return None;
            }
        }
        let (start_reg, end_reg) = reported?;
        if self.initializers.iter().any(|c| c.dest == end_reg) {
            return None;
        }
        let writes = |arc: &Arc, reg: i32| {
            self.commands[arc.cmd_lo as usize..arc.cmd_hi as usize]
                .iter()
                .any(|c| c.dest == reg)
        };
        if self.arcs.iter().any(|arc| {
            self.commands[arc.cmd_lo as usize..arc.cmd_hi as usize]
                .iter()
                .any(|c| c.src != crate::CURRENT_POSITION)
        }) {
            return None;
        }
        // A state is live when some arc reachable from it writes the group's start or end; the group's registers are final once an arc leads out of the live states.
        let writer = |arc: &Arc| writes(arc, end_reg) || writes(arc, start_reg);
        let mut live = vec![false; self.states.len()];
        loop {
            let mut changed = false;
            for (i, m) in self.states.iter().enumerate() {
                if !live[i]
                    && self.arcs[m.arc_lo as usize..m.arc_hi as usize]
                        .iter()
                        .any(|arc| writer(arc) || live[arc.target as usize])
                {
                    live[i] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let mut closing = vec![false; self.arcs.len()];
        for (i, m) in self.states.iter().enumerate() {
            if live[i] {
                for arc in m.arc_lo as usize..m.arc_hi as usize {
                    closing[arc] = !live[self.arcs[arc].target as usize];
                }
            }
        }
        if !closing.contains(&true) {
            return None;
        }
        Some(GroupClose {
            arcs: closing,
            start_reg,
            end_reg,
        })
    }

    /// Resolve a group's tag (C# `_groups[name]`).
    pub fn group_tag(&self, name: &str) -> Option<i32> {
        self.groups.iter().find(|(n, _)| n == name).map(|&(_, t)| t)
    }

    /// Where an empty group was entered: the one offset its start and end registers share, or `None` when the group was never entered or holds a non-empty capture.
    pub fn empty_capture_offset(&self, name: &str, registers: &[crate::Register]) -> Option<i32> {
        let tag = self.group_tag(name)? as usize;
        let start_val = registers[tag * 2];
        let end_val = registers[(tag + 1) * 2 + 1];
        (start_val.has && end_val.has && start_val.value_eq(&end_val)).then_some(start_val.offset)
    }

    /// C# `Fst.GetOffsets`: the captured `(start, end)` of a group from a result's registers, or `None` if unset/empty.
    pub fn get_offsets(&self, name: &str, registers: &[crate::Register]) -> Option<(i32, i32)> {
        let tag = self.group_tag(name)? as usize;
        let start_val = registers[tag * 2]; // [tag, 0]
        let end_val = registers[(tag + 1) * 2 + 1]; // [tag + 1, 1]
        if start_val.has && end_val.has && !start_val.value_eq(&end_val) {
            // LeftToRight: (start, end); RightToLeft would swap (Fst.cs:128-137).
            match self.direction {
                Direction::LeftToRight => Some((start_val.offset, end_val.offset)),
                Direction::RightToLeft => Some((end_val.offset, start_val.offset)),
            }
        } else {
            None
        }
    }
}

/// Positive row, negated rows and further positive rows.
pub(crate) type InternKey = (Vec<u64>, Vec<Vec<u64>>, Vec<Vec<u64>>);

/// Intern a constraint pool while freezing; canonical lanes make structurally-equal inputs share an id.
#[derive(Default)]
pub(crate) struct ConstraintPool {
    pub items: Vec<MatchInput>,
    index: std::collections::HashMap<InternKey, u32>,
}

impl ConstraintPool {
    pub fn intern(&mut self, input: MatchInput) -> ConstraintId {
        // canonical key: negated set order-normalized so equal inputs collapse.
        let mut neg = input.negated.clone();
        neg.sort();
        neg.dedup();
        let key = (input.pos.clone(), neg.clone(), input.also.clone());
        if let Some(&id) = self.index.get(&key) {
            return ConstraintId(id);
        }
        let id = self.items.len() as u32;
        self.items.push(MatchInput {
            pos: input.pos,
            negated: neg,
            also: input.also,
        });
        self.index.insert(key, id);
        ConstraintId(id)
    }
}

/// Keeps `UNCONSTRAINED` referenced so the canonicalization contract lives next to the pool.
const _: u64 = UNCONSTRAINED;
