//! Ratchets the backend scoreboard in both directions; evidence: docs/research/backend-scoreboard-extraction-reconciliation.md.
use pg_conformance_fixtures::discover;
use pg_foma::enumerate::EmissionStrategy;
use pg_foma::strategy_coverage::ALL_STRATEGIES;
use pg_foma_backend::scoreboard::{self, CellOutcome, ScoredFixture, MAX_WORDS_PER_FIXTURE};

/// One discovered fixture: measured, or a named `expect_crash` exclusion.
enum Loaded {
    ExcludedByExpectCrash { label: String },
    Scored(ScoredFixture),
}

fn load_and_measure(fixture: &pg_conformance_fixtures::FixtureRef) -> Loaded {
    let label = fixture.label();
    let words_yaml = fixture.load_words_yaml();
    if words_yaml.expect_crash {
        return Loaded::ExcludedByExpectCrash { label };
    }
    let Ok(mut grammar) = pg_grammar::load(&fixture.load_grammar_xml()) else {
        return Loaded::Scored(scoreboard::unmeasurable(&label, "grammar failed to load"));
    };
    words_yaml.morpher.apply_to(&mut grammar);
    let all_words: Vec<String> = words_yaml.words.iter().map(|w| w.word.clone()).collect();
    let words: Vec<String> = if all_words.len() > MAX_WORDS_PER_FIXTURE {
        all_words[..MAX_WORDS_PER_FIXTURE].to_vec()
    } else {
        all_words
    };
    Loaded::Scored(scoreboard::measure(&label, &grammar, &words))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Bucket {
    oracle_exact: usize,
    compiles_but_misses: usize,
    refused: usize,
    unmeasurable: usize,
}

impl Bucket {
    fn total(&self) -> usize {
        self.oracle_exact + self.compiles_but_misses + self.refused + self.unmeasurable
    }
}

// Both divergence directions remain visible; recall and soundness are hard zero-defect invariants.

// oracle_exact 157, compiles_but_misses 1, refused 120 at suite pin 0883e20 (adds the suite case duplicate-slot-name, exact); before that oracle_exact 156, compiles_but_misses 1, refused 120 at suite pin 3c3f3873 (adds the suite cases class-conditioned-allomorph-does-not-block, stem-name-elsewhere-allomorph and excluded-classes-any-of, all exact); before that oracle_exact 146, compiles_but_misses 1, refused 120 at suite pin cad833e (adds the staged duplicate-environments-free-fluctuate cell, exact; before that adds the suite cases infix-split-root-allomorph-word-boundary-environment and infix-split-root-allomorph-environment-compound, both exact; before that at suite pin 84a083c adds metathesis-middle-context-restored-optional, refused; before that the five staged cases moved to the pin, all still refused; adds metathesis-middle-context-boundary-right-to-left, refused; before that at suite pin da9f2f4 adds the staged metathesis-deletion-restores-segment-between-switches-rtl cell, refused by the tuned backend; adds the two staged #735 simultaneous-overlap cells, both refused by the surface-probe envelope for feature-class outputs; adds same-form-allomorphs-by-class, same-form-allomorphs-by-environment, stem-name-multi-feature-region and compound-output-inflection-class, all exact; before that 238d52b added deletion-elsewhere-pair-root-recovery, exact, and multisymbol-environment-containment, refused for the character-table spelling-closure predicate), where the suite merged many cases into shared grammars and the staged compound-depth-mpr-restricted cell is refused; earlier moves are in git history.
const EXPECTED: &[(EmissionStrategy, Bucket)] = &[(
    EmissionStrategy::TunedSurfaceProbed,
    Bucket {
        oracle_exact: 157,
        compiles_but_misses: 1,
        refused: 120,
        unmeasurable: 0,
    },
)];

/// Known recall gaps, each tracked by a PanGloss issue; a listed cell that stops missing must be removed.
const KNOWN_RECALL_GAPS: &[(&str, &str)] = &[(
    "machine:edge-cases/circumfix-infix-interior-action-precedence [TunedSurfaceProbed]",
    "sillsdev/PanGloss#600",
)];

/// A ratchet on the NAMED set, not just the count -- a fixture gaining or losing `expect_crash` is reviewable, not just countable.
const EXPECTED_EXCLUDED: &[&str] = &["machine:edge-cases/simultaneous-epenthesis-cascade"];

/// See docs/research/backend-scoreboard-extraction-reconciliation.md's own section on this fixture for why TSP now measures `OracleExact` here without contradicting `non_first_allomorph_circumfix_recall_parity`'s PRE-confirm containment proof.
const CIRCUMFIX_NON_FIRST_ALLOMORPH_FIXTURE: &str =
    "machine:edge-cases/circumfix-infix-interior-action-precedence";

const REALIZATIONAL_UNBOUNDED_FIXTURE: &str = "machine:languages/suffixing-extension-slot-ordering";

const AMBIGUOUS_DISAGREEMENT_FIXTURE: &str = "machine:edge-cases/alpha-variable-name-collision";

const BOUNDARY_NARROWING_FIXTURE: &str = "machine:edge-cases/boundary-narrowing-probe";

const PARTIAL_CLASS_DISAGREEMENT_FIXTURES: &[&str] =
    &["machine:edge-cases/partial-class-disagree-bounded-ltr-left"];

// Phonology-altered copies require a typed refusal until the proposal relation preserves them.
const COPY_AGREEMENT_FEATURELESS_REDUP: &str =
    "machine:edge-cases/copy-agreement-featureless-redup";

const FEATURE_CLASS_BOUNDED_RTL_FIXTURE: &str =
    "machine:edge-cases/ambiguous-disagree-feature-class-bounded-rtl";

// Symbolic epenthesis must refuse rather than silently omit C#-accepted analyses.
const REWRITE_DEFAULT_EPENTHESIS: &str = "staging:edge-cases/rewrite-default-epenthesis";
const REWRITE_DEFAULT_FULL_SET: &str = "staging:edge-cases/rewrite-default-full-set";
const REWRITE_DEFAULT_FIXTURES: &[&str] = &[
    "staging:edge-cases/rewrite-default-environment",
    REWRITE_DEFAULT_EPENTHESIS,
    REWRITE_DEFAULT_FULL_SET,
    "staging:edge-cases/rewrite-default-narrow",
];

const MPR_WIDE_FIXTURE: &str = "machine:edge-cases/mpr-wide-inflection-classes";

const PER_SITE_ALPHA_FIXTURE: &str = "staging:edge-cases/per-site-alpha-rewrite";
const PROPOSING_REVIEW_FIXTURES: &[&str] = &[
    "staging:edge-cases/bounded-iterative-epenthesis",
    "staging:edge-cases/permissive-multisegment-output",
    "staging:edge-cases/rtl-expansion-context",
    "staging:edge-cases/rtl-expansion-final-anchor",
    "staging:edge-cases/unattested-intermediate-bundle",
    "staging:edge-cases/unattested-intermediate-environments",
];

/// Expected `outcome_label` per `(fixture, strategy)`, checked as a table so each pin states what changed rather than a uniform `refused`.
fn expected_pinned_outcome(fixture: &str, strategy: EmissionStrategy) -> &'static str {
    use EmissionStrategy::TunedSurfaceProbed;
    match (fixture, strategy) {
        (PER_SITE_ALPHA_FIXTURE, TunedSurfaceProbed) => "refused",
        (
            "staging:edge-cases/unattested-intermediate-bundle"
            | "staging:edge-cases/rewrite-default-narrow",
            TunedSurfaceProbed,
        ) => "refused",
        (FEATURE_CLASS_BOUNDED_RTL_FIXTURE, TunedSurfaceProbed) => "refused",
        (MPR_WIDE_FIXTURE, TunedSurfaceProbed) => "oracle_exact",
        (f, TunedSurfaceProbed) if PROPOSING_REVIEW_FIXTURES.contains(&f) => "oracle_exact",
        (f, TunedSurfaceProbed)
            if f == REWRITE_DEFAULT_EPENTHESIS
                || f == REWRITE_DEFAULT_FULL_SET
                || f == COPY_AGREEMENT_FEATURELESS_REDUP
                || f == REALIZATIONAL_UNBOUNDED_FIXTURE
                || f == AMBIGUOUS_DISAGREEMENT_FIXTURE
                || PARTIAL_CLASS_DISAGREEMENT_FIXTURES.contains(&f) =>
        {
            "refused"
        }
        (f, TunedSurfaceProbed)
            if f == BOUNDARY_NARROWING_FIXTURE
                || REWRITE_DEFAULT_FIXTURES.contains(&f)
                || f == FEATURE_CLASS_BOUNDED_RTL_FIXTURE =>
        {
            "oracle_exact"
        }
        // Known recall gap, see KNOWN_RECALL_GAPS.
        (CIRCUMFIX_NON_FIRST_ALLOMORPH_FIXTURE, TunedSurfaceProbed) => "compiles_but_misses",
        (f, s) => panic!("no pinned expectation for ({f}, {s:?})"),
    }
}

fn outcome_label(outcome: &CellOutcome) -> &'static str {
    match outcome {
        CellOutcome::OracleExact => "oracle_exact",
        CellOutcome::CompilesButMisses { .. } => "compiles_but_misses",
        CellOutcome::Refused { .. } => "refused",
        CellOutcome::Unmeasurable { .. } => "unmeasurable",
    }
}

#[test]
fn backend_scoreboard_matches_the_ratchet_in_both_directions() {
    let fixtures = discover();
    // Non-vacuity: a short walk would make every bucket read as zero and this gate pass vacuously.
    assert!(
        fixtures.len() > 40,
        "only {} fixtures discovered; a short walk makes this gate vacuous",
        fixtures.len()
    );

    let mut buckets: Vec<(EmissionStrategy, Bucket)> = ALL_STRATEGIES
        .iter()
        .map(|&s| (s, Bucket::default()))
        .collect();
    let mut excluded: Vec<String> = Vec::new();
    let mut scored_fixtures = 0usize;
    let mut soundness_violations: Vec<String> = Vec::new();
    let mut recall_violations: Vec<String> = Vec::new();
    let mut pinned_outcomes: Vec<(&'static str, EmissionStrategy, &'static str)> = Vec::new();
    // Named, not only counted, so a moved ratchet says WHICH fixture moved.
    let mut not_exact: Vec<String> = Vec::new();
    let mut admission_outcomes = Vec::new();

    for fixture in &fixtures {
        match load_and_measure(fixture) {
            Loaded::ExcludedByExpectCrash { label } => excluded.push(label),
            Loaded::Scored(row) => {
                scored_fixtures += 1;
                for cell in &row.cells {
                    let (_, bucket) = buckets
                        .iter_mut()
                        .find(|(s, _)| *s == cell.strategy)
                        .expect("every EmissionStrategy has a bucket entry");
                    let label = outcome_label(&cell.outcome);
                    admission_outcomes
                        .push(format!("{}\t{:?}\t{}", row.label, cell.strategy, label));
                    eprintln!(
                        "SCOREBOARD_CELL\t{}\t{:?}\t{}",
                        row.label, cell.strategy, label
                    );
                    if let CellOutcome::Refused { reason, .. } = &cell.outcome {
                        eprintln!("SCOREBOARD_REFUSAL\t{}\t{reason}", row.label);
                    }
                    if label != "oracle_exact" {
                        not_exact.push(format!("{} [{:?}]: {label}", row.label, cell.strategy));
                    }
                    match label {
                        "oracle_exact" => bucket.oracle_exact += 1,
                        "compiles_but_misses" => bucket.compiles_but_misses += 1,
                        "refused" => bucket.refused += 1,
                        "unmeasurable" => bucket.unmeasurable += 1,
                        other => panic!("unhandled CellOutcome label {other}"),
                    }
                    if let CellOutcome::CompilesButMisses { recall_deficit } = &cell.outcome {
                        recall_violations.push(format!(
                            "{} [{:?}]: {recall_deficit} missing identities",
                            row.label, cell.strategy
                        ));
                    }
                    if let Some(divergence) = cell.divergence {
                        if divergence.candidate_only_identities > 0 {
                            soundness_violations.push(format!(
                                "{} [{:?}]: {} candidate-only identities (a surviving \
                                 over-generation)",
                                row.label, cell.strategy, divergence.candidate_only_identities
                            ));
                        }
                    }
                    if row.label == MPR_WIDE_FIXTURE
                        || row.label == CIRCUMFIX_NON_FIRST_ALLOMORPH_FIXTURE
                        || row.label == REALIZATIONAL_UNBOUNDED_FIXTURE
                        || row.label == AMBIGUOUS_DISAGREEMENT_FIXTURE
                        || row.label == BOUNDARY_NARROWING_FIXTURE
                        || row.label == FEATURE_CLASS_BOUNDED_RTL_FIXTURE
                        || row.label == PER_SITE_ALPHA_FIXTURE
                        || PROPOSING_REVIEW_FIXTURES.contains(&row.label.as_str())
                        || row.label == COPY_AGREEMENT_FEATURELESS_REDUP
                        || REWRITE_DEFAULT_FIXTURES.contains(&row.label.as_str())
                        || PARTIAL_CLASS_DISAGREEMENT_FIXTURES
                            .iter()
                            .any(|fixture| row.label == *fixture)
                    {
                        let f = if row.label == MPR_WIDE_FIXTURE {
                            MPR_WIDE_FIXTURE
                        } else if row.label == PER_SITE_ALPHA_FIXTURE {
                            PER_SITE_ALPHA_FIXTURE
                        } else if PROPOSING_REVIEW_FIXTURES.contains(&row.label.as_str()) {
                            PROPOSING_REVIEW_FIXTURES
                                .iter()
                                .copied()
                                .find(|f| row.label == *f)
                                .expect("review fixture checked above")
                        } else if row.label == CIRCUMFIX_NON_FIRST_ALLOMORPH_FIXTURE {
                            CIRCUMFIX_NON_FIRST_ALLOMORPH_FIXTURE
                        } else if row.label == REALIZATIONAL_UNBOUNDED_FIXTURE {
                            REALIZATIONAL_UNBOUNDED_FIXTURE
                        } else if row.label == AMBIGUOUS_DISAGREEMENT_FIXTURE {
                            AMBIGUOUS_DISAGREEMENT_FIXTURE
                        } else if row.label == BOUNDARY_NARROWING_FIXTURE {
                            BOUNDARY_NARROWING_FIXTURE
                        } else if row.label == FEATURE_CLASS_BOUNDED_RTL_FIXTURE {
                            FEATURE_CLASS_BOUNDED_RTL_FIXTURE
                        } else if row.label == COPY_AGREEMENT_FEATURELESS_REDUP {
                            COPY_AGREEMENT_FEATURELESS_REDUP
                        } else if REWRITE_DEFAULT_FIXTURES.contains(&row.label.as_str()) {
                            REWRITE_DEFAULT_FIXTURES
                                .iter()
                                .copied()
                                .find(|fixture| row.label == *fixture)
                                .expect("rewrite-default label was checked above")
                        } else {
                            PARTIAL_CLASS_DISAGREEMENT_FIXTURES
                                .iter()
                                .copied()
                                .find(|fixture| row.label == *fixture)
                                .expect("partial class label was checked above")
                        };
                        pinned_outcomes.push((f, cell.strategy, outcome_label(&cell.outcome)));
                    }
                }
            }
        }
    }

    // Hard invariant, never a ratchet: a surviving over-generation is a real soundness defect.
    assert!(
        soundness_violations.is_empty(),
        "soundness violation(s) found (ADR-0001's propose-and-confirm invariant is one-directional \
         -- overgeneration must never survive confirm): {soundness_violations:?}"
    );
    for (cell, issue) in KNOWN_RECALL_GAPS {
        let before = recall_violations.len();
        recall_violations.retain(|v| !v.starts_with(cell));
        assert!(
            recall_violations.len() < before,
            "{cell} no longer misses identities; remove it from KNOWN_RECALL_GAPS and close {issue}"
        );
    }
    assert!(
        recall_violations.is_empty(),
        "admitted grammars must never lose analyses: {recall_violations:#?}"
    );

    excluded.sort();
    let mut expected_excluded: Vec<&str> = EXPECTED_EXCLUDED.to_vec();
    expected_excluded.sort_unstable();
    assert_eq!(
        excluded, expected_excluded,
        "expect_crash exclusion set changed -- update EXPECTED_EXCLUDED deliberately (a fixture \
         gaining or losing expect_crash is a real, reviewable event, not just a count)"
    );

    admission_outcomes.sort();
    assert_eq!(
        admission_outcomes.join("\n") + "\n",
        include_str!("admission-outcomes.txt"),
        "fixture admission/artifact outcomes changed; inspect both transition directions"
    );
    not_exact.sort();
    eprintln!("backend_scoreboard_gate: cells that are not oracle_exact:");
    for line in &not_exact {
        eprintln!("  {line}");
    }

    for (strategy, expected) in EXPECTED {
        let (_, measured) = buckets
            .iter()
            .find(|(s, _)| s == strategy)
            .expect("every EmissionStrategy has a bucket entry");
        assert_eq!(
            measured, expected,
            "{strategy:?}: measured {measured:?} but the ratchet says {expected:?} -- a WORSENED \
             count is a regression, an IMPROVED one means this constant is stale and must be \
             updated deliberately (see this module's own reconciliation note); the non-exact \
             cells are listed on stderr above"
        );
    }

    for (strategy, expected) in EXPECTED {
        assert_eq!(
            expected.total(),
            scored_fixtures,
            "{strategy:?}'s own bucket total {} does not equal the {scored_fixtures} scored \
             fixture(s) measured this run",
            expected.total()
        );
    }

    assert_eq!(
        pinned_outcomes.len(),
        (8 + PROPOSING_REVIEW_FIXTURES.len()
            + PARTIAL_CLASS_DISAGREEMENT_FIXTURES.len()
            + REWRITE_DEFAULT_FIXTURES.len())
            * ALL_STRATEGIES.len(),
        "one of the pinned fixtures was not measured on every strategy -- has it been renamed, \
         removed, or excluded?"
    );
    for (fixture, strategy, label) in &pinned_outcomes {
        let expected = expected_pinned_outcome(fixture, *strategy);
        assert_eq!(
            *label, expected,
            "{fixture} [{strategy:?}]: expected `{expected}` (see this module's own doc) but got \
             {label} instead -- either a backend's capability changed or the refusal mechanism did; \
             update this test, `expected_pinned_outcome`, and the fixture's own STAGING.md together"
        );
    }
}
