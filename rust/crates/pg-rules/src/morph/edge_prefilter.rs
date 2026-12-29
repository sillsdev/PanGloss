//! A mandatory word edge that cannot unify with the pattern's mandatory edge rules out an anchored analysis match without running the matcher.

use pg_featstruct::flat_unifiable;
use pg_fst::{CompileNode, Segment};

use super::analysis_affix::AnalysisLhs;

/// The constraint every match must meet at the first (last) pattern position, or `None` when the edge can match empty or branch.
fn edge_constraint(nodes: &[CompileNode], first: bool) -> Option<&[u64]> {
    let is_candidate = |node: &&CompileNode| !matches!(node, CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } if children.is_empty());
    let edge = if first {
        nodes.iter().find(is_candidate)
    } else {
        nodes.iter().rev().find(is_candidate)
    };
    edge.and_then(|node| match node {
        CompileNode::Constraint(lanes) => Some(lanes.as_slice()),
        CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } => {
            edge_constraint(children, first)
        }
        CompileNode::Quantifier { min, children, .. } if *min >= 1 => {
            edge_constraint(children, first)
        }
        CompileNode::Quantifier { .. } | CompileNode::Alternation(_) | CompileNode::AnyOf(_) => {
            None
        }
    })
}

fn edge_passes(constraint: Option<&[u64]>, edge: Option<&Segment>) -> bool {
    match (constraint, edge) {
        (Some(lanes), Some(seg)) if !seg.optional => flat_unifiable(&seg.lanes, lanes),
        _ => true,
    }
}

impl AnalysisLhs {
    pub(crate) fn edge_rejects_at(&self, edge: Option<&Segment>, first: bool) -> bool {
        !edge_passes(edge_constraint(&self.nodes, first), edge)
    }

    pub(crate) fn inserted_edge_rejects_at(&self, edge: &Segment, first: bool) -> bool {
        let node = if first {
            self.nodes.first()
        } else {
            self.nodes.last()
        };
        matches!(node, Some(CompileNode::Constraint(_))) && self.edge_rejects_at(Some(edge), first)
    }

    /// True when the matcher provably finds no match because the segments that can be the word's first (last) consumed one, an edge run of optional segments plus the first mandatory segment after it, all fail the pattern's mandatory edge.
    pub(crate) fn edge_rejects(&self, segs: &[Segment]) -> bool {
        self.edge_run_rejects(segs, true) || self.edge_run_rejects(segs, false)
    }

    fn edge_run_rejects(&self, segs: &[Segment], first: bool) -> bool {
        let Some(lanes) = edge_constraint(&self.nodes, first) else {
            return false;
        };
        if first {
            run_rejects(segs.iter(), lanes)
        } else {
            run_rejects(segs.iter().rev(), lanes)
        }
    }
}

/// Walks from the word edge through optional segments to the first mandatory one; true when none of them unifies.
fn run_rejects<'a>(mut edge_in: impl Iterator<Item = &'a Segment>, lanes: &[u64]) -> bool {
    let mut seen = false;
    for seg in edge_in.by_ref() {
        seen = true;
        if flat_unifiable(&seg.lanes, lanes) {
            return false;
        }
        if !seg.optional {
            return true;
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustc_hash::FxHashMap as HashMap;

    const A: u64 = 0b01;
    const B: u64 = 0b10;

    fn lhs(nodes: Vec<CompileNode>) -> AnalysisLhs {
        AnalysisLhs {
            nodes,
            captured: HashMap::default(),
            modify: HashMap::default(),
            merged: HashMap::default(),
            consuming: Default::default(),
        }
    }
    fn c(bits: u64) -> CompileNode {
        CompileNode::Constraint(vec![bits])
    }
    fn group(children: Vec<CompileNode>) -> CompileNode {
        CompileNode::Group {
            name: "p0".into(),
            children,
        }
    }
    /// A copied part that can match empty, then a mandatory suffix segment.
    fn suffix(bits: u64) -> AnalysisLhs {
        let any = CompileNode::Quantifier {
            min: 0,
            max: None,
            children: vec![c(u64::MAX)],
        };
        lhs(vec![group(vec![any]), c(bits)])
    }
    fn word(bits: &[u64]) -> Vec<Segment> {
        bits.iter().map(|b| Segment::new(vec![*b])).collect()
    }

    #[test]
    fn a_mandatory_edge_that_cannot_unify_rejects() {
        let suffix = suffix(B);
        assert!(suffix.edge_rejects(&word(&[A, A])));
        assert!(!suffix.edge_rejects(&word(&[A, B])));
        let prefix = lhs(vec![c(B), group(vec![c(A)])]);
        assert!(prefix.edge_rejects(&word(&[A, B])));
        assert!(!prefix.edge_rejects(&word(&[B, A])));
    }

    #[test]
    fn an_optional_word_edge_rejects_only_when_its_whole_run_fails() {
        let suffix = suffix(B);
        let mut segs = word(&[A, A]);
        segs[1].optional = true;
        assert!(suffix.edge_rejects(&segs));
        segs[0].optional = true;
        assert!(suffix.edge_rejects(&segs));
        let mut hit = word(&[B, A]);
        hit[1].optional = true;
        assert!(!suffix.edge_rejects(&hit));
        let mut deeper = word(&[A, B, A, A]);
        deeper[2].optional = true;
        deeper[3].optional = true;
        assert!(!suffix.edge_rejects(&deeper));
    }

    /// The extended test only ever refuses what the matcher-free reading also refuses: every optional/mandatory pattern of a small word agrees with a brute-force "some consumable last segment unifies".
    #[test]
    fn the_edge_run_matches_a_brute_force_reading() {
        let patterns = [prefix_then(A), suffix(B), suffix(A)];
        for pattern in &patterns {
            for len in 0..=4usize {
                for bits in 0..(3u32.pow(len as u32)) {
                    for mask in 0..(1u32 << len) {
                        let mut segs: Vec<Segment> = (0..len)
                            .map(|i| {
                                Segment::new(vec![
                                    if (bits / 3u32.pow(i as u32)).is_multiple_of(3) {
                                        A
                                    } else {
                                        B
                                    },
                                ])
                            })
                            .collect();
                        for (i, s) in segs.iter_mut().enumerate() {
                            s.optional = mask >> i & 1 == 1;
                        }
                        if pattern.edge_rejects(&segs) {
                            assert!(brute(pattern, &segs));
                        }
                    }
                }
            }
        }
    }

    fn prefix_then(bits: u64) -> AnalysisLhs {
        lhs(vec![c(bits), group(vec![c(u64::MAX)])])
    }

    /// A consumed prefix and suffix choice: skip any subset of optional segments; the first and last consumed must unify.
    fn brute(pattern: &AnalysisLhs, segs: &[Segment]) -> bool {
        if segs.is_empty() {
            return false;
        }
        let n = segs.len();
        let mut any_choice = false;
        for keep in 1..(1u32 << n) {
            if (0..n).any(|i| keep >> i & 1 == 0 && !segs[i].optional) {
                continue;
            }
            let first = (0..n).find(|i| keep >> i & 1 == 1).unwrap();
            let last = (0..n).rev().find(|i| keep >> i & 1 == 1).unwrap();
            let f = edge_constraint(&pattern.nodes, true)
                .map(|l| flat_unifiable(&segs[first].lanes, l))
                .unwrap_or(true);
            let l = edge_constraint(&pattern.nodes, false)
                .map(|l| flat_unifiable(&segs[last].lanes, l))
                .unwrap_or(true);
            if f && l {
                any_choice = true;
            }
        }
        !any_choice
            && (edge_constraint(&pattern.nodes, true).is_some()
                || edge_constraint(&pattern.nodes, false).is_some())
    }

    #[test]
    fn an_optional_or_branching_pattern_edge_never_rejects() {
        let optional_group = CompileNode::Quantifier {
            min: 0,
            max: Some(1),
            children: vec![c(B)],
        };
        assert!(!lhs(vec![optional_group, c(A)]).edge_rejects(&word(&[A, A])));
        assert!(!lhs(vec![
            c(A),
            CompileNode::Quantifier {
                min: 0,
                max: None,
                children: vec![c(B)]
            }
        ])
        .edge_rejects(&word(&[A, A])));
        let alternation = CompileNode::Alternation(vec![vec![c(B)], vec![c(A)]]);
        assert!(!lhs(vec![alternation]).edge_rejects(&word(&[A])));
    }

    #[test]
    fn a_required_repetition_still_decides_the_edge() {
        let plus = |bits| CompileNode::Quantifier {
            min: 1,
            max: None,
            children: vec![c(bits)],
        };
        assert!(lhs(vec![group(vec![plus(B)])]).edge_rejects(&word(&[A, B])));
        assert!(!lhs(vec![group(vec![plus(B)])]).edge_rejects(&word(&[B, B])));
    }

    #[test]
    fn a_variable_governed_edge_lane_is_all_ones_and_passes() {
        let alpha_edge = lhs(vec![c(u64::MAX), c(A)]);
        assert!(!alpha_edge.edge_rejects(&word(&[B, A])));
    }

    #[test]
    fn an_empty_word_or_pattern_never_rejects() {
        assert!(!lhs(vec![c(A)]).edge_rejects(&[]));
        assert!(!lhs(vec![]).edge_rejects(&word(&[A])));
    }
}
