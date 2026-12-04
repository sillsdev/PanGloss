//! A word's parse cost does not depend on which words an automaton served before it: nothing a traversal needs is built, and so charged to its allocation count, on first use.

use pg_fst::{CompileInput, CompileNode, Fst, Segment, Transduce};

#[global_allocator]
static ALLOC: pg_cost::CountingAllocator = pg_cost::CountingAllocator::SYSTEM;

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

/// The cost of one word's `all_matches` on this thread.
fn cost(fst: &Fst, segs: &[Segment]) -> u64 {
    let budget = pg_fst::work::WorkBudget::new(usize::MAX / 2);
    let _scope = budget.enter();
    let meter = pg_cost::Meter::start().expect("counting is on");
    let found = Transduce::new(fst, segs).anchored(true, true).all_matches();
    assert!(!found.is_empty());
    meter.finish(budget.used()).cost()
}

#[test]
fn a_word_costs_the_same_alone_as_after_another_word() {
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
    assert_eq!(alone, after);
    assert_eq!(alone, first_of_many);
}
