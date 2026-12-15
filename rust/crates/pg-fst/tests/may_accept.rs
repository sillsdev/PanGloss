//! The affix-acceptance prefilter: `Transduce::may_accept` is a register-free superset of `all_matches`. `false` must prove the traversal finds nothing (a wrong reject would silently drop analyses); `true` may be a false alarm. Alphabet: one-hot bits in lane 0 (`a=0b001,b=0b010,c=0b100`).

use pg_fst::{CompileInput, CompileNode, Direction, Fst, Segment, Transduce};

const A: u64 = 0b001;
const B: u64 = 0b010;
const C: u64 = 0b100;

fn k(bit: u64) -> CompileNode {
    CompileNode::Constraint(vec![bit])
}

fn compile(nodes: Vec<CompileNode>, deterministic: bool) -> Fst {
    CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile()
}

fn segs(word: &[(u64, bool)]) -> Vec<Segment> {
    word.iter()
        .map(|&(bit, optional)| {
            if optional {
                Segment::optional(vec![bit])
            } else {
                Segment::new(vec![bit])
            }
        })
        .collect()
}

fn t<'f>(fst: &'f Fst, word: &[(u64, bool)], start: bool, end: bool) -> Transduce<'f> {
    Transduce::new(fst, segs(word)).anchored(start, end)
}

fn req(word: &[u64]) -> Vec<(u64, bool)> {
    word.iter().map(|&b| (b, false)).collect()
}

#[test]
fn a_word_the_pattern_cannot_match_is_rejected() {
    let fst = compile(vec![k(A), k(B)], true);
    let (accepts, work) = t(&fst, &req(&[A, C]), true, true).may_accept();
    assert!(!accepts);
    assert!(
        work > 0,
        "the pass reports the arcs it checked so the caller can charge them"
    );
    assert!(!t(&fst, &req(&[B, A]), true, true).may_accept().0);
}

#[test]
fn a_word_the_pattern_matches_is_not_rejected() {
    let fst = compile(vec![k(A), k(B)], true);
    let transduce = t(&fst, &req(&[A, B]), true, true);
    assert!(!transduce.all_matches().is_empty());
    assert!(transduce.may_accept().0);
}

#[test]
fn an_end_anchor_rejects_a_pattern_that_stops_early_and_an_open_end_does_not() {
    let fst = compile(vec![k(A)], true);
    assert!(!t(&fst, &req(&[A, A]), true, true).may_accept().0);
    assert!(t(&fst, &req(&[A, A]), true, false).may_accept().0);
    assert!(t(&fst, &req(&[B, A]), false, true).may_accept().0);
}

#[test]
fn an_optional_word_segment_can_be_skipped_but_a_required_one_cannot() {
    let fst = compile(vec![k(A), k(B)], true);
    // a, (c optional), b: matches only by skipping the optional c.
    let word = [(A, false), (C, true), (B, false)];
    let transduce = t(&fst, &word, true, true);
    assert!(!transduce.all_matches().is_empty());
    assert!(transduce.may_accept().0);
    let word = [(A, false), (C, false), (B, false)];
    assert!(!t(&fst, &word, true, true).may_accept().0);
}

#[test]
fn a_nondeterministic_alternation_is_not_rejected_on_any_branch() {
    let fst = compile(
        vec![CompileNode::Alternation(vec![
            vec![k(A), k(B)],
            vec![k(A), k(C)],
        ])],
        false,
    );
    assert!(t(&fst, &req(&[A, B]), true, true).may_accept().0);
    assert!(t(&fst, &req(&[A, C]), true, true).may_accept().0);
    assert!(!t(&fst, &req(&[A, A]), true, true).may_accept().0);
}

#[test]
fn an_empty_word_is_rejected_without_checking_arcs() {
    let fst = compile(vec![k(A)], true);
    assert_eq!(t(&fst, &[], true, true).may_accept(), (false, 0));
}

/// Bounded sweep (not a proof): over every word up to length 4, every subset of optional segments (so a leading optional segment and runs of consecutive ones), both directions, a spread of patterns and four anchor settings, a rejection never coincides with a match.
#[test]
fn a_bounded_sweep_finds_no_rejection_that_coincides_with_a_match() {
    let patterns: Vec<(Vec<CompileNode>, bool)> = vec![
        (vec![k(A)], true),
        (vec![k(A), k(B)], true),
        (vec![k(A), k(A | B), k(C)], false),
        (
            vec![
                CompileNode::Quantifier {
                    min: 0,
                    max: None,
                    children: vec![k(A)],
                },
                k(B),
            ],
            false,
        ),
        (
            vec![
                CompileNode::Group {
                    name: "g".into(),
                    children: vec![k(A | B)],
                },
                CompileNode::Quantifier {
                    min: 0,
                    max: Some(1),
                    children: vec![k(C)],
                },
            ],
            false,
        ),
        (
            vec![CompileNode::Alternation(vec![vec![k(A)], vec![k(B), k(C)]])],
            true,
        ),
    ];
    let mut words: Vec<Vec<u64>> = vec![vec![]];
    let mut frontier = vec![vec![]];
    for _ in 0..4 {
        let mut next = Vec::new();
        for w in &frontier {
            for bit in [A, B, C] {
                let mut x: Vec<u64> = w.clone();
                x.push(bit);
                next.push(x);
            }
        }
        words.extend(next.iter().cloned());
        frontier = next;
    }
    let mut checked = 0;
    let mut rejected = 0;
    let mut matched = 0;
    for (nodes, deterministic) in &patterns {
        for direction in [Direction::LeftToRight, Direction::RightToLeft] {
            let fst = CompileInput::new(nodes.clone())
                .deterministic(*deterministic)
                .compile_with_direction(direction);
            for w in &words {
                // Every subset of optional segments: index 0 optional exercises the start-anchor seed loop, adjacent flags make runs.
                for flags in 0u32..(1 << w.len()) {
                    let word: Vec<(u64, bool)> = w
                        .iter()
                        .enumerate()
                        .map(|(i, &b)| (b, flags >> i & 1 == 1))
                        .collect();
                    for (s, e) in [(true, true), (true, false), (false, true), (false, false)] {
                        let transduce = t(&fst, &word, s, e);
                        let found = !transduce.all_matches().is_empty();
                        let accepts = transduce.may_accept().0;
                        assert!(
                            accepts || !found,
                            "wrong reject: word {w:?} optional-alternate {flags} anchors ({s},{e})"
                        );
                        checked += 1;
                        rejected += usize::from(!accepts);
                        matched += usize::from(found);
                    }
                }
            }
        }
    }
    assert!(
        rejected > 0 && matched > 0,
        "the sweep must exercise both outcomes ({checked} calls)"
    );
}

#[test]
fn a_leading_optional_segment_is_skipped_under_a_start_anchor() {
    let fst = compile(vec![k(A), k(B)], true);
    let word = [(C, true), (A, false), (B, false)];
    let transduce = t(&fst, &word, true, true);
    assert!(!transduce.all_matches().is_empty());
    assert!(transduce.may_accept().0);
    // A run of optional segments before the match.
    let word = [(C, true), (C, true), (A, false), (B, false)];
    assert!(t(&fst, &word, true, true).may_accept().0);
    // A leading required segment that cannot be skipped is rejected.
    let word = [(C, false), (A, false), (B, false)];
    assert!(!t(&fst, &word, true, true).may_accept().0);
}

#[test]
fn a_right_to_left_traversal_accepts_what_it_matches_and_rejects_what_it_cannot() {
    let fst = CompileInput::new(vec![k(A), k(B)])
        .deterministic(true)
        .compile_with_direction(Direction::RightToLeft);
    let word = req(&[A, B]);
    let transduce = t(&fst, &word, true, true);
    assert_eq!(
        transduce.may_accept().0,
        !transduce.all_matches().is_empty()
    );
    assert!(!t(&fst, &req(&[A, C]), true, true).may_accept().0);
}

#[test]
fn an_automaton_of_more_than_64_states_is_not_tested_and_costs_nothing() {
    let fst = compile(vec![k(A); 70], true);
    assert!(fst.state_count() > 64);
    let (accepts, work) = t(&fst, &req(&[B]), true, true).may_accept();
    assert!(accepts, "an untested automaton must answer true");
    assert_eq!(work, 0);
}

#[test]
fn a_constraint_shared_by_live_states_is_charged_once_per_position() {
    let fst = compile(
        vec![CompileNode::Alternation(vec![
            vec![k(A), k(A)],
            vec![k(A), k(B)],
        ])],
        false,
    );
    let (accepts, work) = t(&fst, &req(&[A, B]), true, true).may_accept();
    assert!(accepts);
    assert_eq!(
        work, 3,
        "A at the first position, then A and B at the second, each once"
    );
}

/// Bounded sweep: on raw segments, `may_accept_keeping` returns exactly what `may_accept` returns on a copy with every star the closure rejects cleared, and asks the closure at most once per optional iterative segment. Words up to length 3, every optional and iterative subset, keep decided by which letter a segment holds (so one word mixes kept and cleared stars), both directions, six patterns (one non-deterministic), four anchor pairs.
#[test]
fn keeping_a_star_equals_a_cleared_copy_over_every_star_and_keep_mask() {
    let patterns: Vec<(Vec<CompileNode>, bool)> = vec![
        (vec![k(A), k(B)], true),
        (vec![k(A), k(B), k(B), k(C)], true),
        (vec![k(A), k(A | B), k(C)], false),
        (
            vec![
                CompileNode::Quantifier {
                    min: 0,
                    max: None,
                    children: vec![k(A)],
                },
                k(B),
            ],
            false,
        ),
        (
            vec![CompileNode::Alternation(vec![
                vec![k(A), k(B)],
                vec![k(A), k(C)],
            ])],
            false,
        ),
        (
            vec![CompileNode::Alternation(vec![vec![k(A)], vec![k(B), k(C)]])],
            true,
        ),
    ];
    let mut words: Vec<Vec<u64>> = vec![vec![]];
    let mut frontier = vec![vec![]];
    for _ in 0..3 {
        let mut next = Vec::new();
        for w in &frontier {
            for bit in [A, B, C] {
                let mut x: Vec<u64> = w.clone();
                x.push(bit);
                next.push(x);
            }
        }
        words.extend(next.iter().cloned());
        frontier = next;
    }
    let (mut checked, mut changed) = (0usize, 0usize);
    for (nodes, deterministic) in &patterns {
        for direction in [Direction::LeftToRight, Direction::RightToLeft] {
            let fst = CompileInput::new(nodes.clone())
                .deterministic(*deterministic)
                .compile_with_direction(direction);
            for w in &words {
                let n = w.len();
                for optional in 0u32..(1 << n) {
                    for iterative in 0u32..(1 << n) {
                        let mut raw = segs(
                            &w.iter()
                                .enumerate()
                                .map(|(i, &b)| (b, optional >> i & 1 == 1))
                                .collect::<Vec<_>>(),
                        );
                        for (i, seg) in raw.iter_mut().enumerate() {
                            seg.iterative = iterative >> i & 1 == 1;
                        }
                        let stars = raw.iter().filter(|g| g.optional && g.iterative).count();
                        for keep_mask in [0u64, A, B, C, A | B, A | C, B | C, A | B | C] {
                            let keep = |g: &Segment| g.lanes[0] & keep_mask != 0;
                            let mut cleared = raw.clone();
                            for g in &mut cleared {
                                g.iterative = g.iterative && keep(g);
                            }
                            for (s, e) in
                                [(true, true), (true, false), (false, true), (false, false)]
                            {
                                let asked = std::cell::Cell::new(0usize);
                                let got = Transduce::new(&fst, raw.clone())
                                    .anchored(s, e)
                                    .may_accept_keeping(|g| {
                                        asked.set(asked.get() + 1);
                                        keep(g)
                                    });
                                let want = Transduce::new(&fst, cleared.clone())
                                    .anchored(s, e)
                                    .may_accept();
                                assert_eq!(
                                    got, want,
                                    "word {w:?} optional {optional} iterative {iterative} keep {keep_mask} anchors ({s},{e})"
                                );
                                assert!(
                                    asked.get() <= stars,
                                    "keep asked about a segment that is not an optional star"
                                );
                                checked += 1;
                                changed += usize::from(
                                    Transduce::new(&fst, raw.clone())
                                        .anchored(s, e)
                                        .may_accept()
                                        != want,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(
        changed > 0,
        "clearing a star must change some verdict or charge ({checked} calls)"
    );
}

/// The constraint table answers each (constraint, segment) test once and shares it across automata; the verdict and the charge must equal direct evaluation, on a first (miss) and a repeated (hit) pass.
#[test]
fn the_match_table_equals_direct_evaluation() {
    use pg_fst::{MatchInput, MatchTable};
    let patterns: Vec<Vec<CompileNode>> = vec![
        vec![k(A), k(B)],
        vec![
            k(A | B),
            CompileNode::Quantifier {
                min: 0,
                max: None,
                children: vec![k(C)],
            },
        ],
        vec![k(B), k(A)],
        vec![CompileNode::Alternation(vec![vec![k(A)], vec![k(B), k(C)]])],
    ];
    for direction in [Direction::LeftToRight, Direction::RightToLeft] {
        let fsts: Vec<Fst> = patterns
            .iter()
            .map(|p| {
                CompileInput::new(p.clone())
                    .deterministic(false)
                    .compile_with_direction(direction)
            })
            .collect();
        let mut pool: Vec<MatchInput> = Vec::new();
        let ids: Vec<Vec<u32>> = fsts
            .iter()
            .map(|f| {
                f.constraints()
                    .iter()
                    .map(|c| {
                        pool.iter().position(|p| p == c).unwrap_or_else(|| {
                            pool.push(c.clone());
                            pool.len() - 1
                        }) as u32
                    })
                    .collect()
            })
            .collect();
        let mut compared = 0;
        for len in 0..=4usize {
            for code in 0..3usize.pow(len as u32) {
                let letters: Vec<u64> = (0..len)
                    .map(|i| [A, B, C][code / 3usize.pow(i as u32) % 3])
                    .collect();
                for flags in 0u32..(1 << len) {
                    let word: Vec<(u64, bool)> = letters
                        .iter()
                        .enumerate()
                        .map(|(i, &b)| (b, flags >> i & 1 == 1))
                        .collect();
                    let table = MatchTable::new(pool.len(), len);
                    for pass in 0..2 {
                        for (fst, id) in fsts.iter().zip(&ids) {
                            for (s, e) in [(true, true), (false, false)] {
                                let want = t(fst, &word, s, e).may_accept();
                                let got = t(fst, &word, s, e).match_table(&table, id).may_accept();
                                assert_eq!(got, want, "word {letters:?} flags {flags} pass {pass}");
                                compared += 1;
                            }
                        }
                    }
                }
            }
        }
        let total: usize = ids.iter().map(Vec::len).sum();
        assert!(
            compared > 0 && total > pool.len(),
            "{compared} calls; constraints are shared across automata"
        );
    }
}
