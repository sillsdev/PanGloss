//! Precomputed per-node eligibility and root-kind annotations over a `RootAllomorphTrie`.

use pg_grammar_model::model::{Grammar, LexEntryId};
use pg_shape::{CdBits, Shape};

use super::walk::StepOptions;
use super::{shape_iterative_flags, shape_search_segments, RootAllomorphTrie};

pub(super) const ELIGIBLE_HERE: u8 = 1;
pub(super) const ELIGIBLE_BELOW: u8 = 2;

/// Per-node eligibility bits for a compounding rule's non-head requirement (at this node, and at or below).
#[derive(Debug)]
pub struct EligibleNodes {
    /// Bit 0: an eligible accept at this node. Bit 1: an eligible accept at this node or below.
    pub(super) bits: Vec<u8>,
}

/// `RootAllomorphTrie::kind_nodes`'s answer; nodes share the few distinct `(here, below)` masks.
#[derive(Debug)]
pub struct KindNodes {
    of_node: Vec<u32>,
    pool: Vec<(u64, u64)>,
}

impl KindNodes {
    pub(crate) fn bytes(&self) -> usize {
        self.of_node.len() * std::mem::size_of::<u32>()
            + self.pool.len() * std::mem::size_of::<(u64, u64)>()
    }
}

impl EligibleNodes {
    /// Whether any root allomorph in the stratum is eligible at all.
    pub fn any(&self) -> bool {
        self.bits.first().is_some_and(|b| b & ELIGIBLE_BELOW != 0)
    }

    /// Heap bytes of the node bits.
    pub(crate) fn bytes(&self) -> usize {
        self.bits.len()
    }
}

impl RootAllomorphTrie {
    /// Marks every node with the eligibility bits for `eligible_entry` (one call per distinct lexical entry owning an allomorph).
    pub fn eligible_nodes(
        &self,
        eligible_entry: &mut dyn FnMut(LexEntryId) -> bool,
    ) -> EligibleNodes {
        let mut bits = vec![0u8; self.nodes.len()];
        // A child's index is always above its parent's (`add_path` appends), so one reverse pass sees children first.
        for n in (0..self.nodes.len()).rev() {
            let node = &self.nodes[n];
            let mut b = 0u8;
            if node.accepts.iter().any(|&(_, le)| eligible_entry(le)) {
                b |= ELIGIBLE_HERE | ELIGIBLE_BELOW;
            }
            if b & ELIGIBLE_BELOW == 0
                && node
                    .edges
                    .iter()
                    .any(|e| bits[e.target] & ELIGIBLE_BELOW != 0)
            {
                b |= ELIGIBLE_BELOW;
            }
            bits[n] = b;
        }
        EligibleNodes { bits }
    }

    /// Prefix-length eligibility of `shape` without end-anchoring; element `k` covers `k` segments (`None` if budget ran out).
    pub fn eligible_prefix_ends(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        eligible: &EligibleNodes,
    ) -> Option<Vec<bool>> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        self.eligible_prefix_ends_segs(
            &segs,
            table_ref.unif_closure_rows(),
            idents.as_deref(),
            Some(&iterative),
            eligible,
        )
    }

    /// Whether any prefix of `shape` reaches a node marked `ELIGIBLE_HERE`, stopping at the first match (`None` if budget ran out).
    pub fn has_eligible_prefix(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        eligible: &EligibleNodes,
    ) -> Option<bool> {
        let bits0 = eligible.bits[0];
        if bits0 & ELIGIBLE_HERE != 0 {
            return Some(true);
        }
        if bits0 & ELIGIBLE_BELOW == 0 {
            return Some(false);
        }
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        self.has_eligible_prefix_segs(
            &segs,
            table_ref.unif_closure_rows(),
            idents.as_deref(),
            Some(&iterative),
            eligible,
        )
    }

    pub(super) fn has_eligible_prefix_segs(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
        eligible: &EligibleNodes,
    ) -> Option<bool> {
        let bits0 = eligible.bits[0];
        if bits0 & ELIGIBLE_HERE != 0 {
            return Some(true);
        }
        if bits0 & ELIGIBLE_BELOW == 0 {
            return Some(false);
        }
        let mut active: Vec<usize> = vec![0];
        for (qi, (cd, lanes, optional)) in segs.iter().enumerate() {
            let ident = idents.and_then(|ids| ids[qi].as_ref());
            let iter = iterative.is_some_and(|it| it[qi]);
            let mut found = false;
            let res = self.step_segment(
                &active,
                *cd,
                lanes,
                *optional,
                StepOptions {
                    closure,
                    ident,
                    iterative: iter,
                    keep_root_on_opt: true,
                    count_refusals: false,
                    charge_entry: true,
                },
                &mut |n| {
                    let bits = eligible.bits[n];
                    if bits & ELIGIBLE_HERE != 0 {
                        found = true;
                        return false;
                    }
                    bits & ELIGIBLE_BELOW != 0
                },
            );
            if found {
                return Some(true);
            }
            let (next, _) = res?;
            if next.is_empty() {
                return Some(false);
            }
            active = next;
        }
        Some(false)
    }

    /// Marks every node with the kinds of root `kinds` gives the entries that accept there and below.
    pub fn kind_nodes(&self, kinds: &mut dyn FnMut(LexEntryId) -> u64) -> KindNodes {
        let mut pool: Vec<(u64, u64)> = Vec::new();
        let mut of_node = vec![0u32; self.nodes.len()];
        // One reverse pass sees every child first, as in `eligible_nodes`.
        for (n, node) in self.nodes.iter().enumerate().rev() {
            let here = node
                .accepts
                .iter()
                .fold(0, |mask, &(_, entry)| mask | kinds(entry));
            let below = node
                .edges
                .iter()
                .fold(here, |mask, e| mask | pool[of_node[e.target] as usize].1);
            let at = pool.iter().position(|pair| *pair == (here, below));
            of_node[n] = at.unwrap_or_else(|| {
                pool.push((here, below));
                pool.len() - 1
            }) as u32;
        }
        KindNodes { of_node, pool }
    }

    /// The `wanted` kinds of roots starting at any segment of `shape`, encoding it once in a single pass.
    pub fn kinds_present(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        kinds: &KindNodes,
        wanted: u64,
    ) -> Option<u64> {
        let kinds_at = |n: usize| kinds.pool[kinds.of_node[n] as usize];
        let (here0, below0) = kinds_at(0);
        let (mut found, mut need) = (here0 & wanted, wanted & !here0);
        if need == 0 || (below0 & need) == 0 {
            return Some(found);
        }
        let table = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table, self.feat_width);
        let (idents, iter) = (self.query_identities(shape), shape_iterative_flags(shape));
        let closure = table.unif_closure_rows();
        let mut active = Vec::new();
        for (qi, (cd, lanes, optional)) in segs.iter().enumerate() {
            if !active.contains(&0) {
                active.push(0);
            }
            let ident = idents.as_deref().and_then(|ids| ids[qi].as_ref());
            let (next, _) = self.step_segment(
                &active,
                *cd,
                lanes,
                *optional,
                StepOptions {
                    closure,
                    ident,
                    iterative: iter[qi],
                    keep_root_on_opt: false,
                    count_refusals: false,
                    charge_entry: true,
                },
                &mut |n| {
                    let (here, below) = kinds_at(n);
                    found |= here & need;
                    need = wanted & !found;
                    below & need != 0
                },
            )?;
            active = next;
            if need == 0 {
                return Some(found);
            }
        }
        Some(found)
    }

    /// `wanted` root kinds starting at segment `start` of `shape`, indexed by end offset from segment 0.
    pub fn root_ends(
        &self,
        grammar: &Grammar,
        shape: &Shape,
        start: usize,
        kinds: &KindNodes,
        wanted: u64,
    ) -> Option<Vec<u64>> {
        let table_ref = &grammar.char_tables[self.table.0 as usize];
        let segs = shape_search_segments(shape, table_ref, self.feat_width);
        let idents = self.query_identities(shape);
        let iterative = shape_iterative_flags(shape);
        let ends = self.prefix_ends_segs(
            segs.get(start..)?,
            table_ref.unif_closure_rows(),
            idents.as_deref().map(|ids| &ids[start..]),
            Some(&iterative[start..]),
            &|node| {
                let (here, below) = kinds.pool[kinds.of_node[node] as usize];
                (here & wanted, below & wanted)
            },
        )?;
        let mut out = vec![0; start];
        out.extend(ends);
        Some(out)
    }

    pub(super) fn eligible_prefix_ends_segs(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
        eligible: &EligibleNodes,
    ) -> Option<Vec<bool>> {
        let ends = self.prefix_ends_segs(segs, closure, idents, iterative, &|node| {
            let bits = eligible.bits[node];
            (
                u64::from(bits & ELIGIBLE_HERE != 0),
                u64::from(bits & ELIGIBLE_BELOW != 0),
            )
        })?;
        Some(ends.into_iter().map(|mask| mask != 0).collect())
    }

    /// Prefix walk returning `(here, below)` masks; a branch stops as soon as its `below` mask is empty.
    fn prefix_ends_segs(
        &self,
        segs: &[(u32, Vec<u64>, bool)],
        closure: Option<&[CdBits]>,
        idents: Option<&[Option<CdBits>]>,
        iterative: Option<&[bool]>,
        kinds: &dyn Fn(usize) -> (u64, u64),
    ) -> Option<Vec<u64>> {
        let mut ends = vec![0u64; segs.len() + 1];
        let mut active: Vec<usize> = vec![0];
        let (here, below) = kinds(0);
        ends[0] = here;
        if below == 0 {
            return Some(ends);
        }
        for (qi, (cd, lanes, optional)) in segs.iter().enumerate() {
            let ident = idents.and_then(|ids| ids[qi].as_ref());
            let iter = iterative.is_some_and(|it| it[qi]);
            let (next, _) = self.step_segment(
                &active,
                *cd,
                lanes,
                *optional,
                StepOptions {
                    closure,
                    ident,
                    iterative: iter,
                    keep_root_on_opt: true,
                    count_refusals: false,
                    charge_entry: true,
                },
                &mut |n| kinds(n).1 != 0,
            )?;
            if next.is_empty() {
                return Some(ends);
            }
            ends[qi + 1] = next.iter().fold(0, |mask, &n| mask | kinds(n).0);
            active = next;
        }
        Some(ends)
    }
}
