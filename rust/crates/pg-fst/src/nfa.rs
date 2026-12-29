//! Non-deterministic finite automaton over segment constraints (the acceptor NFA that
//! `Matcher.Compile` builds before `Determinize()`/`EpsilonRemoval()`; Fst.cs + Matcher.cs).
//!
//! Only the reachable acceptor machinery: states, epsilon arcs (optionally carrying a capture
//! **tag**, C# `CreateTag`), single-constraint arcs, and accepting states with an id + priority.
//! No transducer outputs (proven dead, plan §5.4), so arcs carry no `Output`s and no enqueue
//! count.

use crate::AcceptInfo;

/// An NFA arc's input predicate. Real NFA arcs are either epsilon (possibly a capture tag) or a
/// single positive constraint; the negated-condition form only arises during determinization
/// (see `crate::optimize`).
#[derive(Clone, Debug)]
pub enum ArcInput {
    Epsilon,
    /// A single-segment constraint as canonical `u64` lanes (§5.3).
    Fs(Vec<u64>),
    /// A segment satisfying any of these canonical rows; never built for a determinized automaton.
    AnyOf(Vec<Vec<u64>>),
}

/// One NFA arc. `tag == -1` means "no tag"; otherwise this is an epsilon arc that records the
/// current position into capture register `tag` (C# `Arc.Tag`). `priority` is filled in by
/// `Nfa::mark_arc_priorities`.
#[derive(Clone, Debug)]
pub struct NfaArc {
    pub input: ArcInput,
    pub target: usize,
    pub tag: i32,
    pub priority: i32,
    /// C# `ArcPriorityType` (0 High, 1 Medium, 2 Low); orders the arcs of a state.
    pub ptype: u8,
}

#[derive(Clone, Debug, Default)]
pub struct NfaStateData {
    pub accepting: bool,
    pub accept_infos: Vec<AcceptInfo>,
    pub arcs: Vec<NfaArc>,
}

/// A mutable Thompson-construction NFA. `next_tag`/`groups` mirror C# `_nextTag`/`_groups`:
/// each capture group name owns an even "start" tag and the following odd "end" tag.
#[derive(Debug, Default)]
pub struct Nfa {
    pub states: Vec<NfaStateData>,
    pub start: usize,
    pub next_tag: i32,
    pub groups: Vec<(String, i32)>,
}

impl Nfa {
    pub fn new() -> Self {
        let mut nfa = Nfa {
            states: Vec::new(),
            start: 0,
            next_tag: 0,
            groups: Vec::new(),
        };
        nfa.start = nfa.create_state();
        nfa
    }

    pub fn create_state(&mut self) -> usize {
        self.states.push(NfaStateData::default());
        self.states.len() - 1
    }

    pub fn create_accepting_state(&mut self, info: AcceptInfo) -> usize {
        self.states.push(NfaStateData {
            accepting: true,
            accept_infos: vec![info],
            arcs: Vec::new(),
        });
        self.states.len() - 1
    }

    /// Resolve (creating if needed) the tag number for a group boundary. C# `GetTag`
    /// (Fst.cs:159-170): a group owns tag `t` (start) and `t+1` (end).
    pub fn get_tag(&mut self, group: &str, is_start: bool) -> i32 {
        if let Some(&(_, t)) = self.groups.iter().find(|(n, _)| n == group) {
            return if is_start { t } else { t + 1 };
        }
        let t = self.next_tag;
        self.next_tag += 2;
        self.groups.push((group.to_string(), t));
        if is_start {
            t
        } else {
            t + 1
        }
    }

    /// C# `CreateTag`: an epsilon arc from `source` to a fresh state that records the current
    /// position into the group's start/end register.
    pub fn create_tag(&mut self, source: usize, group: &str, is_start: bool) -> usize {
        let tag = self.get_tag(group, is_start);
        let target = self.create_state();
        self.insert_arc(
            source,
            NfaArc {
                input: ArcInput::Epsilon,
                target,
                tag,
                priority: -1,
                ptype: 1,
            },
        );
        target
    }

    /// C# `ArcCollection.AddInternal` (ArcCollection.cs:136): `List.BinarySearch` over arc priority type, inserting at the index it returns, which among equal types is not the end.
    fn insert_arc(&mut self, source: usize, arc: NfaArc) {
        let arcs = &mut self.states[source].arcs;
        let key = arc.ptype;
        let (mut lo, mut hi) = (0isize, arcs.len() as isize - 1);
        let mut index = None;
        while lo <= hi {
            let i = lo + ((hi - lo) >> 1);
            let a = arcs[i as usize].ptype;
            match key.cmp(&a) {
                std::cmp::Ordering::Equal => {
                    index = Some(i as usize);
                    break;
                }
                std::cmp::Ordering::Less => lo = i + 1,
                std::cmp::Ordering::Greater => hi = i - 1,
            }
        }
        arcs.insert(index.unwrap_or(lo as usize), arc);
    }

    pub fn add_epsilon_typed(&mut self, source: usize, target: usize, ptype: u8) {
        self.insert_arc(
            source,
            NfaArc {
                input: ArcInput::Epsilon,
                target,
                tag: -1,
                priority: -1,
                ptype,
            },
        );
    }

    pub fn add_epsilon(&mut self, source: usize, target: usize) {
        self.insert_arc(
            source,
            NfaArc {
                input: ArcInput::Epsilon,
                target,
                tag: -1,
                priority: -1,
                ptype: 1,
            },
        );
    }

    pub fn add_input(&mut self, source: usize, target: usize, lanes: Vec<u64>) {
        self.insert_arc(
            source,
            NfaArc {
                input: ArcInput::Fs(lanes),
                target,
                tag: -1,
                priority: -1,
                ptype: 1,
            },
        );
    }

    /// One arc for `rows`; a single row is a plain constraint arc.
    pub fn add_any_input(&mut self, source: usize, target: usize, mut rows: Vec<Vec<u64>>) {
        let input = if rows.len() == 1 {
            ArcInput::Fs(rows.remove(0))
        } else {
            ArcInput::AnyOf(rows)
        };
        self.insert_arc(
            source,
            NfaArc {
                input,
                target,
                tag: -1,
                priority: -1,
                ptype: 1,
            },
        );
    }

    /// Number of capture registers reserved by tags (C# `_nextTag`). This is the base of the
    /// register array before determinization allocates reindex temporaries.
    pub fn tag_register_count(&self) -> i32 {
        self.next_tag
    }

    /// Port of `MarkArcPriorities` (Fst.cs:801-817): a pre-order DFS from the start state that
    /// numbers every arc in visit order. The start state's arcs are pushed **reversed** so the
    /// first arc is popped (and numbered) first; a target's arcs are pushed in forward order the
    /// first time it is reached. Lower priority number = higher priority (`Arc.MinBy`).
    pub fn mark_arc_priorities(&mut self) {
        // Work on (state, arc-index) pairs since arcs live inside states.
        let mut visited = vec![false; self.states.len()];
        let mut todo: Vec<(usize, usize)> = Vec::new();
        // StartState.Arcs.Reverse() -> pushed so index 0 ends on top.
        for ai in (0..self.states[self.start].arcs.len()).rev() {
            todo.push((self.start, ai));
        }
        let mut next_priority = 0;
        while let Some((si, ai)) = todo.pop() {
            self.states[si].arcs[ai].priority = next_priority;
            next_priority += 1;
            let target = self.states[si].arcs[ai].target;
            if !visited[target] {
                visited[target] = true;
                for tai in 0..self.states[target].arcs.len() {
                    todo.push((target, tai));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
