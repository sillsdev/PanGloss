//! A word's parse cost does not depend on which words an automaton served before it: nothing a traversal needs is built, and so charged to its allocation count, on first use.

use pg_fst::{CompileInput, CompileNode, Fst, Segment, Transduce};

const A: u64 = 0b01;
const B: u64 = 0b10;

fn any_plus() -> CompileNode {
    CompileNode::Quantifier {
        min: 1,
        max: None,
        children: vec![CompileNode::Constraint(vec![A | B])],
    }
}

/// A first member of any length and a head of any length: the head state is a tail loop.
fn compound() -> Fst {
    CompileInput::new(vec![
        CompileNode::Group {
            name: "n0".to_string(),
            children: vec![any_plus()],
        },
        CompileNode::Group {
            name: "h0".to_string(),
            children: vec![any_plus()],
        },
    ])
    .deterministic(false)
    .compile()
}

fn word(len: usize) -> Vec<Segment> {
    (0..len)
        .map(|i| Segment::new(vec![if i % 2 == 0 { A } else { B }]))
        .collect()
}

/// The cost of one word's `all_matches` on this thread, with the first member's end refused where `ends` says so.
fn cost_masked(fst: &Fst, segs: &[Segment], ends: Option<&[bool]>) -> u64 {
    let budget = pg_fst::work::WorkBudget::new(usize::MAX / 2);
    let _scope = budget.enter();
    let meter = pg_cost::Meter::start().expect("counting is on");
    let mut transduce = Transduce::new(fst, segs).anchored(true, true);
    if let Some(ends) = ends {
        transduce = transduce.group_end_mask("n0", ends);
    }
    let found = transduce.all_matches();
    assert!(!found.is_empty());
    meter.finish(budget.used()).cost()
}

fn cost(fst: &Fst, segs: &[Segment]) -> u64 {
    cost_masked(fst, segs, None)
}

#[test]
fn a_word_costs_the_same_alone_as_after_another_word() {
    crate::integration::require_one_process_per_test();
    pg_cost::enable().expect("the counting allocator is installed");
    let alone = cost(&compound(), &word(9));
    let after = {
        let fst = compound();
        cost(&fst, &word(5));
        cost(&fst, &word(9))
    };
    let first_of_many = {
        let fst = compound();
        cost(&fst, &word(9))
    };
    assert!(
        compound().has_tail_loop(),
        "the test must exercise a tail loop"
    );
    assert_eq!(alone, after);
    assert_eq!(alone, first_of_many);
}

/// The first member's close arcs are built with the automaton: the first masked word is not charged for them.
#[test]
fn a_masked_word_costs_the_same_alone_as_after_another_word() {
    crate::integration::require_one_process_per_test();
    pg_cost::enable().expect("the counting allocator is installed");
    let ends = |len: usize| -> Vec<bool> { (0..=len).map(|e| e % 2 == 0).collect() };
    // Asked on a separate automaton: asking the one measured would build a lazy table before the first word.
    let probe = compound();
    assert!(
        probe.final_group_close_arcs("n0").is_some(),
        "the mask must apply, or the test is vacuous"
    );
    assert!(probe.has_tail_loop());
    let fresh = compound();
    let alone = cost_masked(&fresh, &word(9), Some(&ends(9)));
    let after = {
        let fst = compound();
        cost_masked(&fst, &word(5), Some(&ends(5)));
        cost_masked(&fst, &word(9), Some(&ends(9)))
    };
    assert_eq!(alone, after);
}
