//! One star per gap that holds every segment restored there, and every way a reader of stars handles such a set.
//!
//! A reader takes a [`StarSets`] value: the positions an environment is tested from ([`Ends`]), the variable
//! matcher's [`Pass`] and the duplicate check of two shapes all need one, so a new reader cannot leave sets out by
//! omission. Only [`StarSets::decide`] turns sets on.
use super::mut_shape::{full_mask, MutNode, MutShape};
use crate::morph::effective_cd_sets_eq;
use pg_fst::Segment;
use pg_grammar_model::model::Grammar;
use pg_shape::{CdBits, CdSet, NodeKind, Shape, NO_CHAR_DEF};

/// Whether this parse holds one star per gap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct StarSets(bool);

/// Where the two environments of a target or a deletion site are tested from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Ends {
    /// The left environment ends before this segment.
    pub(super) left: usize,
    /// The right environment starts at this segment.
    pub(super) right: usize,
}

impl Ends {
    /// For a target no star can hold part of the context of: synthesis, and a gap beside whole nodes.
    pub(super) fn whole(s: usize, e: usize) -> Ends {
        Ends { left: s, right: e }
    }
}

/// Which way the variable matcher runs, and in analysis whether a node can be a set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Pass {
    Synthesis,
    Analysis(StarSets),
}

impl Pass {
    pub(super) fn is_synthesis(self) -> bool {
        self == Pass::Synthesis
    }

    fn sets(self) -> bool {
        matches!(self, Pass::Analysis(StarSets(true)))
    }

    /// Whether `bits` are several values a set holds, so "differs from them" rules nothing out.
    pub(super) fn several(self, bits: u64) -> bool {
        self.sets() && bits.count_ones() > 1
    }

    /// Whether the next constraint may read this segment again.
    pub(super) fn rereads(self, segment: &Segment) -> bool {
        self.sets() && segment.iterative
    }
}

impl StarSets {
    pub(crate) const OFF: StarSets = StarSets(false);

    /// Sets are on where `filtered`: the grammar's deletion filter acts and this parse uses it.
    pub(crate) fn decide(filtered: bool) -> StarSets {
        StarSets(filtered)
    }

    pub(crate) fn on(self) -> bool {
        self.0
    }

    /// Whether segment `i` is a star a rule may read on both sides of, and as, its target.
    fn shared(self, segs: &[Segment], i: usize) -> bool {
        self.0 && segs[i].optional && segs[i].iterative
    }

    /// The ends of the target `s..e`: a star the target came from can also hold what stands beside it.
    pub(super) fn around(self, segs: &[Segment], s: usize, e: usize) -> Ends {
        Ends {
            left: s + usize::from(self.shared(segs, s)),
            right: e - usize::from(self.shared(segs, e - 1)),
        }
    }

    /// The ends of a deletion undone after segment `site`: inside a star, the star is on both sides.
    pub(super) fn after(self, segs: &[Segment], site: usize) -> Ends {
        Ends {
            left: site + 1,
            right: site + usize::from(!self.shared(segs, site)),
        }
    }

    /// Whether `n` is a star that stands for a set, so what it holds can stand on both sides of a restored segment.
    pub(super) fn holds(self, n: &MutNode) -> bool {
        self.0 && !n.deleted && n.kind == NodeKind::Segment && n.optional && n.iterative
    }

    /// Whether two shapes with equal required segments also hold equal stars between them. One star stands for what
    /// were several nodes, so with sets the longer of two such shapes no longer covers the shorter.
    pub(crate) fn same_stars(self, a: &Shape, b: &Shape) -> bool {
        if !self.0 {
            return true;
        }
        // Required segments as `None`, stars as their position.
        fn stars(s: &Shape) -> impl Iterator<Item = Option<usize>> + '_ {
            (0..s.len()).filter_map(|i| {
                let flags = s.flags(i);
                (!flags.is_optional() || flags.is_iterative())
                    .then(|| flags.is_iterative().then_some(i))
            })
        }
        let (mut x, mut y) = (stars(a), stars(b));
        loop {
            match (x.next(), y.next()) {
                (None, None) => return true,
                (Some(None), Some(None)) => {}
                (Some(Some(i)), Some(Some(j)))
                    if a.node_lanes(i) == b.node_lanes(j)
                        && effective_cd_sets_eq(a.node_cd_set(i), b.node_cd_set(j)) => {}
                _ => return false,
            }
        }
    }

    /// Puts the segments of `nodes` into the star of the gap at `at`, making one if there is none; whether that added
    /// anything. Only for sets.
    pub(super) fn restore(
        self,
        g: &Grammar,
        ms: &mut MutShape,
        at: usize,
        nodes: &[MutNode],
    ) -> bool {
        debug_assert!(self.0, "a plain star is not joined");
        let mut grew = false;
        for node in nodes {
            if node.kind != NodeKind::Segment {
                continue;
            }
            if let Some(i) = star_at(ms, at) {
                grew |= join(g, &mut ms.nodes[i], node);
            } else {
                let mut star = node.clone();
                star.optional = true;
                star.iterative = true;
                ms.nodes.insert(at, star);
                grew = true;
            }
        }
        grew
    }
}

/// The star of the gap that shape position `at` lies in; boundaries do not split a gap.
fn star_at(ms: &MutShape, at: usize) -> Option<usize> {
    let skip = |n: &MutNode| n.deleted || n.kind == NodeKind::Boundary;
    let before = (0..at).rev().find(|&i| !skip(&ms.nodes[i]));
    let after = (at..ms.nodes.len()).find(|&i| !skip(&ms.nodes[i]));
    before
        .into_iter()
        .chain(after)
        .find(|&i| StarSets(true).holds(&ms.nodes[i]))
}

/// The spellings a node can have; `None` when nothing limits them.
fn spellings(n: &MutNode) -> Option<CdBits> {
    if n.char_def != NO_CHAR_DEF {
        return Some(CdBits::from_ids([n.char_def]));
    }
    match &n.cd_set {
        CdSet::Members(b) => Some(b.clone()),
        CdSet::Unrestricted => None,
    }
}

/// Adds what `node` can be to `star`: the union of the lanes, which accepts more than the members, and of the spellings, which is exact.
fn join(g: &Grammar, star: &mut MutNode, node: &MutNode) -> bool {
    let before = star.clone();
    for f in 0..star.lanes.len() {
        star.lanes[f] |= node.lanes[f];
    }
    star.unresolved_variables
        .retain(|f| node.unresolved_variables.contains(f));
    for f in 0..g.phon_features.len() {
        let absent = |n: &MutNode| n.lanes[f] == full_mask(g, f) && !n.is_explicit_full(f);
        // A value both sides leave absent stays absent, so a default still applies to it; any other full union is present.
        if star.lanes[f] == full_mask(g, f)
            && !(absent(&before) && absent(node))
            && !star.is_explicit_full(f)
        {
            star.generated_full.push(f as u32);
        }
    }
    if star.char_def == NO_CHAR_DEF || star.char_def != node.char_def {
        star.cd_set = match (spellings(star), spellings(node)) {
            (Some(mut a), Some(b)) => {
                a.add(&b);
                CdSet::Members(a)
            }
            _ => CdSet::Unrestricted,
        };
        star.char_def = NO_CHAR_DEF;
        star.explicit_full.clear();
        for &f in before.explicit_full.iter() {
            if !star.generated_full.contains(&f) {
                star.generated_full.push(f);
            }
        }
        star.pinned = star.pinned && node.pinned;
    }
    star.lanes != before.lanes
        || star.char_def != before.char_def
        || star.cd_set != before.cd_set
        || star.generated_full.len() != before.generated_full.len()
        || star.pinned != before.pinned
        || star.unresolved_variables != before.unresolved_variables
}

#[cfg(test)]
#[path = "star_set_tests.rs"]
mod tests;
