//! `Transduce::group_end_mask` is exact: the masked match list is the unmasked one with the refused-end matches removed, in the same order, and never costs more work. Alphabet: one-hot bits in lane 0 (`a=0b01,b=0b10`).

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

struct Rng(u64);

impl Rng {
    fn next(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

type Spans = (Option<(i32, i32)>, Option<(i32, i32)>);

struct Run {
    spans: Vec<Spans>,
    work: usize,
}

fn run(fst: &Fst, segs: &[Segment], mask: Option<&[bool]>) -> Run {
    let budget = pg_fst::work::WorkBudget::new(usize::MAX / 2);
    let _scope = budget.enter();
    let mut transduce = Transduce::new(fst, segs).anchored(true, true);
    if let Some(ends) = mask {
        transduce = transduce.group_end_mask("n0", ends);
    }
    let spans = transduce
        .all_matches()
        .iter()
        .map(|m| {
            (
                fst.get_offsets("n0", &m.registers),
                fst.get_offsets("h0", &m.registers),
            )
        })
        .collect();
    Run {
        spans,
        work: budget.used(),
    }
}

/// The post-filter the mask replaces.
fn refused(spans: &Spans, segs: &[Segment], ends: &[bool]) -> bool {
    let Some((start, end)) = spans.0 else {
        return false;
    };
    let (start, end) = (start as usize, end as usize);
    start <= end && end < ends.len() && segs[..start].iter().all(|s| s.optional) && !ends[end]
}

fn check(fst: &Fst, segs: &[Segment], ends: &[bool]) -> (usize, usize) {
    let plain = run(fst, segs, None);
    let masked = run(fst, segs, Some(ends));
    let applies = fst.final_group_close_arcs("n0").is_some();
    let want: Vec<Spans> = plain
        .spans
        .iter()
        .filter(|s| !applies || !refused(s, segs, ends))
        .cloned()
        .collect();
    assert_eq!(masked.spans, want);
    assert!(masked.work <= plain.work);
    (plain.spans.len() - want.len(), plain.work - masked.work)
}

fn random_word(rng: &mut Rng) -> Vec<Segment> {
    (0..rng.next(10) + 1)
        .map(|_| {
            let bit = if rng.next(2) == 0 { A } else { B };
            if rng.next(4) == 0 {
                Segment::optional(vec![bit])
            } else {
                Segment::new(vec![bit])
            }
        })
        .collect()
}

#[test]
fn masked_enumeration_equals_the_filtered_one_on_a_left_edge_group() {
    // n0 = a b? (alternatives vary), then h0 = anything.
    let first = |bit| k(bit);
    let shapes: Vec<Vec<CompileNode>> = vec![
        vec![group("n0", vec![first(A)]), group("h0", vec![k(A | B)])],
        vec![
            group("n0", vec![first(A), k(A | B)]),
            group("h0", vec![k(A | B)]),
        ],
        vec![
            group("n0", vec![k(A | B)]),
            group(
                "h0",
                vec![CompileNode::Quantifier {
                    min: 1,
                    max: None,
                    children: vec![k(A | B)],
                }],
            ),
        ],
        vec![
            group(
                "n0",
                vec![CompileNode::Alternation(vec![
                    vec![k(A)],
                    vec![k(B), k(A | B)],
                ])],
            ),
            group(
                "h0",
                vec![CompileNode::Quantifier {
                    min: 1,
                    max: Some(3),
                    children: vec![k(A | B)],
                }],
            ),
        ],
        // A group that spans a quantifier writes its end on every character; the end is final when the arc leaves the group.
        vec![
            group(
                "n0",
                vec![CompileNode::Quantifier {
                    min: 1,
                    max: None,
                    children: vec![k(A | B)],
                }],
            ),
            group(
                "h0",
                vec![CompileNode::Quantifier {
                    min: 1,
                    max: None,
                    children: vec![k(A | B)],
                }],
            ),
        ],
        // The head comes first: the group start is not preceded by optional segments only.
        vec![group("h0", vec![k(A | B)]), group("n0", vec![k(A | B)])],
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let (mut dropped, mut saved) = (0, 0);
    for nodes in shapes {
        for deterministic in [false, true] {
            let fst = CompileInput::new(nodes.clone())
                .deterministic(deterministic)
                .compile();
            // Production compound automata are nondeterministic; the mask must fire there on every shape.
            if !deterministic {
                assert!(
                    fst.final_group_close_arcs("n0").is_some(),
                    "the mask declined a nondeterministic shape"
                );
            }
            for _ in 0..300 {
                let segs = random_word(&mut rng);
                let ends: Vec<bool> = (0..segs.len() + 1 + rng.next(2) as usize)
                    .map(|_| rng.next(3) == 0)
                    .collect();
                let (d, s) = check(&fst, &segs, &ends);
                dropped += d;
                saved += s;
            }
        }
    }
    assert!(
        dropped > 0 && saved > 0,
        "the mask did nothing: {dropped} {saved}"
    );
}

/// A group an outer quantifier re-enters is declined, and the result still equals the filter.
#[test]
fn a_group_inside_a_loop_gets_no_mask_and_stays_exact() {
    let fst = CompileInput::new(vec![
        CompileNode::Quantifier {
            min: 1,
            max: None,
            children: vec![group("n0", vec![k(A | B)])],
        },
        group("h0", vec![k(A | B)]),
    ])
    .deterministic(false)
    .compile();
    // A group re-entered by an outer loop copies registers per iteration; the mask declines and the filter stays exact.
    assert!(fst.final_group_close_arcs("n0").is_none());
    let mut rng = Rng(12345);
    for _ in 0..200 {
        let segs = random_word(&mut rng);
        let ends: Vec<bool> = (0..segs.len() + 1).map(|_| rng.next(2) == 0).collect();
        check(&fst, &segs, &ends);
    }
}

#[test]
fn a_group_name_the_automaton_lacks_changes_nothing() {
    let fst = CompileInput::new(vec![group("h0", vec![k(A)])])
        .deterministic(false)
        .compile();
    let segs = vec![Segment::new(vec![A])];
    let (d, _) = check(&fst, &segs, &[false, false]);
    assert_eq!(d, 0);
}

/// The compound-rule shape: a first member of any length, then a head of any length.
#[test]
fn a_first_member_of_any_length_is_masked_and_saves_work() {
    let any_plus = || CompileNode::Quantifier {
        min: 1,
        max: None,
        children: vec![k(A | B)],
    };
    let fst = CompileInput::new(vec![
        group("n0", vec![any_plus()]),
        group("h0", vec![any_plus()]),
    ])
    .deterministic(false)
    .compile();
    assert!(fst.final_group_close_arcs("n0").is_some());
    let segs: Vec<Segment> = (0..12)
        .map(|i| Segment::new(vec![if i % 2 == 0 { A } else { B }]))
        .collect();
    let mut ends = vec![false; segs.len() + 1];
    ends[3] = true;
    let (dropped, saved) = check(&fst, &segs, &ends);
    assert!(dropped > 0 && saved > 0, "{dropped} {saved}");
}
