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

fn observe(morpher: &Morpher, word: &str) -> (Cuts, bool) {
    let cuts = Cuts::default();
    let (_, stopped) = {
        let budget = morpher.word_budget();
        let out = morpher
            .parse_word_run(
                word,
                &ParseOptions::default(),
                &pg_parse::ParseRun::default()
                    .observer(&cuts)
                    .budget(&budget),
            )
            .0;
        (out, budget.work_limit_reached())
    };
    (cuts, stopped)
}

#[test]
fn a_spent_work_budget_records_the_path_it_abandoned() {
    let grammar = std::sync::Arc::new(load(GRAMMAR).expect("grammar"));
    let (generous, stopped) = observe(&Morpher::new(grammar.clone(), usize::MAX), "kibes");
    assert!(!stopped, "an unbounded search finishes");
    assert!(
        generous.0.borrow().is_empty(),
        "nothing is cut while allowance remains"
    );

    let recorded = (1..200usize).any(|cap| {
        let (cuts, stopped) = observe(&Morpher::new(grammar.clone(), cap), "kibes");
        stopped && cuts.count(CutCause::Budget) > 0
    });
    assert!(
        recorded,
        "some work cap stops the search and records a budget cut"
    );
}

#[test]
fn a_spent_word_memory_ceiling_records_the_path_it_abandoned() {
    let grammar = std::sync::Arc::new(load(GRAMMAR).expect("grammar"));
    let recorded = (1..4096usize).step_by(64).any(|bytes| {
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_word_mem_cap(Some(bytes))
            .build(grammar.clone());
        let (cuts, _) = observe(&morpher, "kibes");
        cuts.count(CutCause::PathCap) > 0
    });
    assert!(
        recorded,
        "some word-memory ceiling stops the search and records a path-cap cut"
    );
}

/// Naming the side an environment failed on re-runs its matchers, and that work is not charged: observing a parse costs what the plain parse costs.
#[test]
fn naming_the_failed_environment_side_costs_no_work() {
    let xml = GRAMMAR.replace(
        r#"<Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape>"#,
        r#"<Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape>
            <RequiredEnvironments><Environment id="needsCa"><LeftEnvironment><PhoneticTemplate>
              <PhoneticSequence><Segment segment="ca" /></PhoneticSequence>
            </PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate>
              <PhoneticSequence><Segment segment="ca" /></PhoneticSequence>
            </PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>"#,
    );
    let grammar = std::sync::Arc::new(load(&xml).expect("grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    for word in ["kib", "kibes", "kibuton"] {
        let options = ParseOptions::default();
        let ordinary = morpher.parse_word_opts(word, &options);
        let (observed, _) = {
            let budget = morpher.word_budget();
            let out = morpher
                .parse_word_run(
                    word,
                    &options,
                    &pg_parse::ParseRun::default()
                        .observer(&Cuts::default())
                        .budget(&budget),
                )
                .0;
            (out, budget.work_limit_reached())
        };
        assert_eq!(observed.work_steps, ordinary.work_steps, "{word}");
    }
}

const COMPOUND: &str = include_str!("data/trace-compound-nonhead.xml");

#[derive(Default)]
struct NotRoot(RefCell<Vec<String>>);

impl Recorder for NotRoot {
    fn record(&self, _decision: Decision<'_>) {}

    fn record_at(&self, _word: &Word, decision: Decision<'_>) {
        if let Decision::CompoundNonHeadNotRoot {
            count, examples, ..
        } = decision
        {
            assert!(count >= examples.len() && examples.len() <= 3);
            self.0.borrow_mut().push(format!("{count}"));
        }
    }
}

/// A split whose first member is no root is named to a recorder and costs the parse nothing, and the answers do not move.
#[test]
fn naming_a_non_head_that_is_not_a_root_costs_no_work_and_moves_no_answer() {
    let grammar = std::sync::Arc::new(load(COMPOUND).expect("grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let mut named = 0;
    for word in ["kibeszod", "kibzod", "zodkibes", "zodzod", "kibes", "kib"] {
        let options = ParseOptions::default();
        let ordinary = morpher.parse_word_opts(word, &options);
        let seen = NotRoot::default();
        let (observed, _) = {
            let budget = morpher.word_budget();
            let out = morpher
                .parse_word_run(
                    word,
                    &options,
                    &pg_parse::ParseRun::default()
                        .observer(&seen)
                        .budget(&budget),
                )
                .0;
            (out, budget.work_limit_reached())
        };
        assert_eq!(observed.work_steps, ordinary.work_steps, "{word}");
        assert_eq!(observed.analyses, ordinary.analyses, "{word}");
        named += seen.0.borrow().len();
    }
    assert!(named > 0, "some split was named");
}
