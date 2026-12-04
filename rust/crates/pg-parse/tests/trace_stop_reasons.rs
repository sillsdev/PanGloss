//! A path the search abandons because a ceiling stopped it is recorded as cut, with the ceiling named, and never vanishes without a reason.

use std::cell::RefCell;

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};
use pg_rules::observations::{CutCause, Decision, Recorder};
use pg_rules::word::Word;

const GRAMMAR: &str = include_str!("data/trace-family.xml");

#[derive(Default)]
struct Cuts(RefCell<Vec<CutCause>>);

impl Cuts {
    fn note(&self, decision: &Decision<'_>) {
        if let Decision::Cut { cause, .. } = decision {
            self.0.borrow_mut().push(*cause);
        }
    }

    fn count(&self, cause: CutCause) -> usize {
        self.0
            .borrow()
            .iter()
            .filter(|&&seen| seen == cause)
            .count()
    }
}

impl Recorder for Cuts {
    fn record(&self, decision: Decision<'_>) {
        self.note(&decision);
    }

    fn record_at(&self, _word: &Word, decision: Decision<'_>) {
        self.note(&decision);
    }
}

fn observe(morpher: &Morpher<'_>, word: &str) -> (Cuts, bool) {
    let cuts = Cuts::default();
    let (_, stopped) = morpher.parse_word_observed(word, &ParseOptions::default(), &cuts);
    (cuts, stopped)
}

#[test]
fn a_spent_work_budget_records_the_path_it_abandoned() {
    let grammar = load(GRAMMAR).expect("grammar");
    let (generous, stopped) = observe(&Morpher::new(&grammar, usize::MAX), "kibes");
    assert!(!stopped, "an unbounded search finishes");
    assert!(
        generous.0.borrow().is_empty(),
        "nothing is cut while allowance remains"
    );

    let recorded = (1..200usize).any(|cap| {
        let (cuts, stopped) = observe(&Morpher::new(&grammar, cap), "kibes");
        stopped && cuts.count(CutCause::Budget) > 0
    });
    assert!(
        recorded,
        "some work cap stops the search and records a budget cut"
    );
}

#[test]
fn a_spent_word_memory_ceiling_records_the_path_it_abandoned() {
    let grammar = load(GRAMMAR).expect("grammar");
    let recorded = (1..4096usize).step_by(64).any(|bytes| {
        let morpher = Morpher::new(&grammar, usize::MAX).with_word_mem_cap(Some(bytes));
        let (cuts, _) = observe(&morpher, "kibes");
        cuts.count(CutCause::PathCap) > 0
    });
    assert!(
        recorded,
        "some word-memory ceiling stops the search and records a path-cap cut"
    );
}
