//! The tail cut-off is exact: with it on, `all_matches` returns the list the plain walk returns, with the same registers, ids, priorities and order, for less work in total. Alphabet: one-hot bits in lane 0 (`a=0b01,b=0b10`).

use pg_fst::{CompileInput, CompileNode, Fst, Segment, Transduce};

const A: u64 = 0b01;
const B: u64 = 0b10;

fn k(bit: u64) -> CompileNode {
    CompileNode::Constraint(vec![bit])
}

fn group(name: &str, children: Vec<CompileNode>) -> CompileNode {
    CompileNode::Group {
        name: name.to_string(),
        children,
    }
}

fn plus(children: Vec<CompileNode>) -> CompileNode {
    CompileNode::Quantifier {
        min: 1,
        max: None,
        children,
    }
}

fn any_plus() -> CompileNode {
    plus(vec![k(A | B)])
}

struct Rng(u64);

impl Rng {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

struct Run {
    rows: Vec<String>,
    work: usize,
}

fn run(fst: &Fst, segs: &[Segment], mask: Option<&[bool]>, cutoff: bool) -> Run {
    let budget = pg_fst::work::WorkBudget::new(usize::MAX / 2);
    let _scope = budget.enter();
    let mut transduce = Transduce::new(fst, segs)
        .anchored(true, true)
        .tail_cutoff(cutoff);
    if let Some(ends) = mask {
        transduce = transduce.group_end_mask("n0", ends);
    }
    let rows = transduce
        .all_matches()
        .iter()
        .map(|m| {
            format!(
                "{:?} {:?} {} {} {:?}",
                m.id, m.registers, m.priority, m.next_ann, m.is_lazy
            )
        })
        .collect();
    Run {
        rows,
        work: budget.used(),
    }
}

/// The two lists must be equal; returns the work (plain, cut-off).
fn check(fst: &Fst, segs: &[Segment], mask: Option<&[bool]>) -> (usize, usize) {
    let plain = run(fst, segs, mask, false);
    let cut = run(fst, segs, mask, true);
    assert_eq!(cut.rows, plain.rows);
    assert!(
        cut.work <= plain.work,
        "cut {} vs plain {}",
        cut.work,
        plain.work
    );
    (plain.work, cut.work)
}

fn random_word(rng: &mut Rng, optional_in: u64) -> Vec<Segment> {
    (0..rng.next(11) + 1)
        .map(|_| {
            let bit = if rng.next(2) == 0 { A } else { B };
            if rng.next(optional_in) == 0 {
                Segment::optional(vec![bit])
            } else {
                Segment::new(vec![bit])
            }
        })
        .collect()
}

/// The compound-rule shape: a first member of any length, then a head of any length. The head is a tail loop and saves work.
#[test]
fn the_any_plus_head_is_cut_off_and_saves_work() {
    let fst = CompileInput::new(vec![
        group("n0", vec![any_plus()]),
        group("h0", vec![any_plus()]),
    ])
    .deterministic(false)
    .compile();
    assert!(fst.has_tail_loop());
    let segs: Vec<Segment> = (0..14)
        .map(|i| Segment::new(vec![if i % 2 == 0 { A } else { B }]))
        .collect();
    let (plain, cut) = check(&fst, &segs, None);
    assert!(cut * 2 < plain, "{cut} vs {plain}");
    let mut optional = segs.clone();
    for i in [3, 4, 9, 13] {
        optional[i].optional = true;
    }
    let (plain, cut) = check(&fst, &optional, None);
    assert!(cut < plain, "{cut} vs {plain}");
}

/// Shapes whose last state is, or is not, a tail loop; every one gives the plain list on random words with optional segments.
#[test]
fn every_shape_equals_the_plain_walk_on_random_words() {
    let shapes: Vec<(Vec<CompileNode>, bool)> = vec![
        (
            vec![group("n0", vec![any_plus()]), group("h0", vec![any_plus()])],
            true,
        ),
        // A constrained head: the loop reaches an accept only over a segments.
        (
            vec![
                group("n0", vec![any_plus()]),
                group("h0", vec![plus(vec![k(A)])]),
            ],
            true,
        ),
        // A head loop whose arcs have two constraints.
        (
            vec![
                group("n0", vec![any_plus()]),
                group(
                    "h0",
                    vec![plus(vec![CompileNode::Alternation(vec![
                        vec![k(A)],
                        vec![k(B)],
                    ])])],
                ),
            ],
            true,
        ),
        (
            vec![group("n0", vec![k(A)]), group("h0", vec![any_plus()])],
            true,
        ),
        (
            vec![
                group("n0", vec![any_plus()]),
                group("h0", vec![plus(vec![k(A | B), k(A | B)])]),
            ],
            false,
        ),
        // A required segment after the head: the head's loop is not the end.
        (
            vec![
                group("n0", vec![any_plus()]),
                group("h0", vec![any_plus()]),
                k(B),
            ],
            false,
        ),
        // The head first, then the first member.
        (
            vec![group("h0", vec![any_plus()]), group("n0", vec![any_plus()])],
            true,
        ),
        // A head loop that is optional.
        (
            vec![
                group("n0", vec![any_plus()]),
                group(
                    "h0",
                    vec![CompileNode::Quantifier {
                        min: 0,
                        max: None,
                        children: vec![k(A | B)],
                    }],
                ),
            ],
            true,
        ),
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut total_plain, mut total_cut) = (0, 0);
    for (nodes, _) in shapes {
        let fst = CompileInput::new(nodes).deterministic(false).compile();
        for _ in 0..400 {
            let segs = random_word(&mut rng, 3);
            let ends: Vec<bool> = (0..segs.len() + 1).map(|_| rng.next(3) != 0).collect();
            for mask in [None, Some(&ends[..])] {
                let (plain, cut) = check(&fst, &segs, mask);
                total_plain += plain;
                total_cut += cut;
            }
        }
    }
    // `check` already asserted that no word costs more.
    assert!(
        total_cut < total_plain,
        "the cut-off saved nothing: {total_cut} vs {total_plain}"
    );
}

/// An automaton with no tail loop runs the plain walk at the plain cost.
#[test]
fn a_shape_without_a_tail_loop_costs_the_same() {
    let fst = CompileInput::new(vec![
        group("n0", vec![any_plus()]),
        group("h0", vec![any_plus()]),
        k(B),
    ])
    .deterministic(false)
    .compile();
    assert!(!fst.has_tail_loop());
    let mut rng = Rng(77);
    for _ in 0..200 {
        let segs = random_word(&mut rng, 3);
        let (plain, cut) = check(&fst, &segs, None);
        assert_eq!(plain, cut);
    }
}

/// Without an end anchor every position along the walk is a result, so nothing is cut off.
#[test]
fn an_unanchored_end_runs_the_plain_walk() {
    let fst = CompileInput::new(vec![
        group("n0", vec![any_plus()]),
        group("h0", vec![any_plus()]),
    ])
    .deterministic(false)
    .compile();
    let mut rng = Rng(5);
    for _ in 0..100 {
        let segs = random_word(&mut rng, 3);
        let budget = pg_fst::work::WorkBudget::new(usize::MAX / 2);
        let _scope = budget.enter();
        let on = Transduce::new(&fst, &segs)
            .anchored(true, false)
            .all_matches();
        let used_on = budget.used();
        let off = Transduce::new(&fst, &segs)
            .anchored(true, false)
            .tail_cutoff(false)
            .all_matches();
        let used_off = budget.used() - used_on;
        assert_eq!(used_on, used_off);
        assert_eq!(format!("{on:?}"), format!("{off:?}"));
    }
}

fn two_lane_word(rng: &mut Rng, optional_in: u64) -> Vec<Segment> {
    (0..rng.next(11) + 1)
        .map(|_| {
            let bit = if rng.next(2) == 0 { A } else { B };
            let flag = if rng.next(2) == 0 { 0b01 } else { 0b10 };
            if rng.next(optional_in) == 0 {
                Segment::optional(vec![bit, flag])
            } else {
                Segment::new(vec![bit, flag])
            }
        })
        .collect()
}

/// A head whose arcs test a feature lane (a flag) as well as the letter: the cut reads the same constraint the walk does.
#[test]
fn a_flag_constrained_head_equals_the_plain_walk() {
    let flagged = |flag: u64| CompileNode::Constraint(vec![A | B, flag]);
    let mut saved = 0;
    for head in [
        plus(vec![flagged(0b01)]),
        plus(vec![flagged(0b11)]),
        plus(vec![CompileNode::Alternation(vec![
            vec![flagged(0b01)],
            vec![CompileNode::Constraint(vec![A, 0b10])],
        ])]),
    ] {
        let fst = CompileInput::new(vec![
            group("n0", vec![plus(vec![flagged(0b11)])]),
            group("h0", vec![head]),
        ])
        .deterministic(false)
        .compile();
        let mut rng = Rng(0xF1A6);
        for _ in 0..400 {
            let segs = two_lane_word(&mut rng, 3);
            let ends: Vec<bool> = (0..segs.len() + 1).map(|_| rng.next(3) != 0).collect();
            for mask in [None, Some(&ends[..])] {
                let (plain, cut) = check(&fst, &segs, mask);
                saved += plain - cut;
            }
        }
    }
    assert!(saved > 0, "the cut saved nothing on any flagged head");
}

/// A non-default accept id and priority are carried by the cut result in the plain walk's order. (One accepting NFA state means one accept info per state from `CompileInput`, so a state with several infos cannot be built here; the several-info path is covered by the end-to-end sweeps.)
#[test]
fn an_accept_id_and_priority_are_kept() {
    for (id, priority) in [(Some("rule"), 3), (Some("other"), -2), (None, 7)] {
        let fst = CompileInput::new(vec![
            group("n0", vec![any_plus()]),
            group("h0", vec![any_plus()]),
        ])
        .accept(id.map(str::to_string), priority)
        .deterministic(false)
        .compile();
        assert!(fst.has_tail_loop());
        let mut rng = Rng(0xACC);
        for _ in 0..300 {
            let segs = random_word(&mut rng, 3);
            check(&fst, &segs, None);
        }
    }
}

/// Right-to-left: the traversal runs the same walk over reversed segments, with the group registers swapped. Whether or not the cut applies, it equals the plain walk.
#[test]
fn right_to_left_equals_the_plain_walk() {
    for deterministic in [false, true] {
        let fst = CompileInput::new(vec![
            group("h0", vec![any_plus()]),
            group("n0", vec![any_plus()]),
        ])
        .deterministic(deterministic)
        .compile_with_direction(pg_fst::Direction::RightToLeft);
        let mut rng = Rng(0x2121);
        for _ in 0..400 {
            let segs = random_word(&mut rng, 3);
            check(&fst, &segs, None);
        }
    }
}

/// An interchangeable-runs traversal never cuts: with the contract set, the work is the plain work.
#[test]
fn an_interchange_traversal_runs_the_plain_walk() {
    let fst = CompileInput::new(vec![
        group("n0", vec![any_plus()]),
        group("h0", vec![any_plus()]),
    ])
    .deterministic(false)
    .compile();
    let mut rng = Rng(0x1C);
    for _ in 0..200 {
        let segs = random_word(&mut rng, 3);
        let run = |cutoff: bool| {
            let budget = pg_fst::work::WorkBudget::new(usize::MAX / 2);
            let _scope = budget.enter();
            let rows = Transduce::new(&fst, &segs)
                .anchored(true, true)
                .interchangeable_runs(vec![0; segs.len()], vec![true; fst.arc_count()])
                .tail_cutoff(cutoff)
                .all_matches();
            (format!("{rows:?}"), budget.used())
        };
        assert_eq!(run(true), run(false));
    }
}

/// A constrained self-loop (it rejects some segments) is still cut where the end is reachable, because the cut asks the arc's own input test for every remaining segment; where a rejected segment blocks the end, the cut yields nothing, exactly as the plain walk does. `CompileInput` has no accept predicate (`AcceptInfo.Acceptable` is not modeled), so a rejected end is the only way for an accepting state to give no result.
#[test]
fn a_constrained_head_yields_nothing_where_the_end_is_unreachable() {
    let fst = CompileInput::new(vec![
        group("n0", vec![k(A | B)]),
        group("h0", vec![plus(vec![k(A)])]),
    ])
    .deterministic(false)
    .compile();
    assert!(fst.has_tail_loop());
    let word = |s: &str| -> Vec<Segment> {
        s.chars()
            .map(|c| Segment::new(vec![if c == 'a' { A } else { B }]))
            .collect()
    };
    for (w, expect_rows) in [
        ("baaaa", true),
        ("baaba", false),
        ("bbbbb", false),
        ("aaaab", false),
    ] {
        let segs = word(w);
        let plain = run(&fst, &segs, None, false);
        let cut = run(&fst, &segs, None, true);
        assert_eq!(cut.rows, plain.rows, "{w}");
        assert_eq!(!cut.rows.is_empty(), expect_rows, "{w}");
        assert!(cut.work <= plain.work, "{w}");
    }
}
