//! C# `RemoveDuplicates` using coverage so optional segments in different places are not dropped (`docs/divergences/gh-1904-duplicate-only-when-covered.md`).
use crate::word::Word;
use pg_shape::{EffectiveCdSet, Shape};

/// Inserts `w` unless a kept candidate covers it, replacing the first kept one it covers; `covers` must be transitive so dropped candidates stay covered.
pub(super) fn push_unless_covered(
    out: &mut Vec<Word>,
    w: Word,
    covers: impl Fn(&Word, &Word) -> bool,
) {
    for existing in out.iter_mut() {
        if !pg_fst::work::consume() {
            return;
        }
        if covers(existing, &w) {
            return;
        }
        if covers(&w, existing) {
            *existing = w;
            return;
        }
    }
    out.push(w);
}

/// Whether `longer` accepts everything `shorter` accepts: both need the same segments, and between two of them the optional nodes of `shorter` stand in order among those of `longer`. A star covers any number of equal nodes and is covered only by an equal star. Nodes that are not equal count as different, even where one accepts more.
pub(super) fn covers(longer: &Shape, shorter: &Shape) -> bool {
    let mut at = 0;
    for node in 0..shorter.len() {
        let flags = shorter.flags(node);
        loop {
            if at == longer.len() {
                return false;
            }
            let other = longer.flags(at);
            let same = || same_node(longer, at, shorter, node);
            if !other.is_optional() {
                if flags.is_optional() || flags != other || !same() {
                    return false;
                }
                at += 1;
                break;
            }
            if flags.is_optional()
                && flags.is_pinned() == other.is_pinned()
                && (other.is_iterative() || !flags.is_iterative())
                && same()
            {
                // The star stays: it covers the next equal node too.
                at += usize::from(!other.is_iterative());
                break;
            }
            at += 1;
        }
    }
    (at..longer.len()).all(|i| longer.flags(i).is_optional())
}

/// Equal lanes and an equal spelling set, a boundary's only identity.
fn same_node(a: &Shape, i: usize, b: &Shape, j: usize) -> bool {
    a.kind(i) == b.kind(j)
        && a.node_lanes(i) == b.node_lanes(j)
        && effective_cd_sets_eq(a.node_cd_set(i), b.node_cd_set(j))
}

/// Set equality; `Unrestricted` equals only `Unrestricted`, since a node with a spelling set and one without are different feature structures.
fn effective_cd_sets_eq(a: EffectiveCdSet, b: EffectiveCdSet) -> bool {
    match (a, b) {
        (EffectiveCdSet::Singleton(x), EffectiveCdSet::Singleton(y)) => x == y,
        (EffectiveCdSet::Unrestricted, EffectiveCdSet::Unrestricted) => true,
        (EffectiveCdSet::Members(x), EffectiveCdSet::Members(y)) => x == y,
        (EffectiveCdSet::Singleton(x), EffectiveCdSet::Members(m))
        | (EffectiveCdSet::Members(m), EffectiveCdSet::Singleton(x)) => {
            m.count() == 1 && m.contains(x)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{covers, push_unless_covered};
    use crate::word::Word;
    use pg_grammar_model::model::StratumId;
    use pg_shape::{NodeFlags, Shape, ShapeBuilder};
    use std::collections::BTreeSet;

    /// `p`, `(p)` optional, `p*` a star; any other letter alike.
    fn shape(text: &str) -> Shape {
        let mut b = ShapeBuilder::new();
        let mut optional = false;
        for c in text.chars() {
            match c {
                '(' => optional = true,
                ')' => optional = false,
                '*' => b.set_last_flags(NodeFlags::OPTIONAL | NodeFlags::ITERATIVE),
                _ => {
                    b.push_segment(c as u32);
                    if optional {
                        b.set_last_flags(NodeFlags::OPTIONAL);
                    }
                }
            }
        }
        b.finish()
    }

    /// Every string of up to `longest` segments that the shape accepts.
    fn accepted(s: &Shape, longest: usize) -> BTreeSet<Vec<u32>> {
        let mut all = BTreeSet::from([Vec::new()]);
        for (_, _, c, flags) in s.interior() {
            let mut next = if flags.is_optional() {
                all.clone()
            } else {
                BTreeSet::new()
            };
            let mut ends = all;
            loop {
                ends = ends
                    .into_iter()
                    .filter(|x| x.len() < longest)
                    .map(|mut x| {
                        x.push(c);
                        x
                    })
                    .collect();
                next.extend(ends.iter().cloned());
                if !flags.is_iterative() || ends.is_empty() {
                    break;
                }
            }
            all = next;
        }
        all
    }

    fn kept<'a>(candidates: impl IntoIterator<Item = &'a Shape>) -> Vec<Shape> {
        let mut out = Vec::new();
        for s in candidates {
            let w = Word::new(s.clone(), StratumId(0));
            push_unless_covered(&mut out, w, |a, b| covers(&a.shape, &b.shape));
        }
        out.into_iter().map(|w| w.shape).collect()
    }

    #[test]
    fn optional_segments_count_where_they_stand() {
        for (longer, shorter) in [
            ("(p)p", "p"),
            ("p(q)(p)p", "p(p)p"),
            ("p(p)", "p(p)"),
            ("p*q", "(p)(p)q"),
            ("p*q*r", "q*r"),
        ] {
            assert!(
                covers(&shape(longer), &shape(shorter)),
                "{longer} {shorter}"
            );
        }
        for (longer, shorter) in [
            // The circumfix of divergence gh-1904.
            ("p(q)p", "(q)pp"),
            // Undoing a prefix `p` on `(p)pp(p)`: only the second accepts `p`.
            ("pp(p)", "p(p)"),
            ("p", "(p)"),
            ("(p)(p)q", "p*q"),
            ("p*q*r", "q*p*r"),
            ("(p)q", "pq"),
        ] {
            assert!(
                !covers(&shape(longer), &shape(shorter)),
                "{longer} {shorter}"
            );
        }
    }

    #[test]
    fn a_covered_shape_accepts_nothing_of_its_own() {
        let mut shapes = vec![String::new()];
        for from in 0.. {
            let Some(s) = shapes.get(from).cloned() else {
                break;
            };
            if s.chars().filter(|c| c.is_alphabetic()).count() < 3 {
                shapes.extend(["p", "q", "(p)", "(q)", "p*", "q*"].map(|n| format!("{s}{n}")));
            }
        }
        let shapes: Vec<_> = shapes
            .iter()
            .map(|t| (t, shape(t), accepted(&shape(t), 5)))
            .collect();
        for (a, longer, all) in &shapes {
            for (b, shorter, some) in &shapes {
                assert!(
                    !covers(longer, shorter) || some.is_subset(all),
                    "{a} does not cover {b}"
                );
            }
        }
    }

    /// Prefixes, suffixes and circumfixes taken off every shape of up to six segments: a string that some candidate accepts is accepted by one that is kept, whatever order the candidates come in.
    #[test]
    fn no_affix_loses_a_stem() {
        let nodes = ["p", "q", "(p)", "(q)"];
        for n in 2..=6u32 {
            for code in 0..4usize.pow(n) {
                let input: Vec<&str> = (0..n).map(|i| nodes[code / 4usize.pow(i) % 4]).collect();
                let optional = |part: &[&str]| part.iter().all(|x| x.len() > 1);
                let is_p = |x: &str| x.contains('p');
                let (mut prefix, mut suffix, mut both) = (vec![], vec![], vec![]);
                for i in (0..input.len()).filter(|&i| is_p(input[i])) {
                    if optional(&input[i + 1..]) {
                        suffix.push(shape(&input[..i].concat()));
                    }
                    if !optional(&input[..i]) {
                        continue;
                    }
                    prefix.push(shape(&input[i + 1..].concat()));
                    for j in i + 2..input.len() {
                        if is_p(input[j]) && optional(&input[j + 1..]) {
                            both.push(shape(&input[i + 1..j].concat()));
                        }
                    }
                }
                for candidates in [prefix, suffix, both] {
                    let all = |shapes: &[Shape]| -> BTreeSet<_> {
                        shapes.iter().flat_map(|s| accepted(s, 6)).collect()
                    };
                    let want = all(&candidates);
                    assert_eq!(all(&kept(&candidates)), want, "{input:?}");
                    assert_eq!(all(&kept(candidates.iter().rev())), want, "{input:?}");
                }
            }
        }
    }
}
