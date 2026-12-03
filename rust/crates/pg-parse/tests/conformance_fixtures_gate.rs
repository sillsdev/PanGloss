//! Replays discovered upstream and staged conformance fixtures against HC-Rust.

use pg_conformance_fixtures::{
    all_staged_fixtures, assert_matches_oracle, discover, graduation_guard_violations,
    known_divergences_path, pangloss_expectation_for, pangloss_expectation_violations,
    parse_pangloss_expectations, parse_upstream_baseline, reference_defect_row_for,
    replay_against_oracle, replay_fixture_runs, require_fixture, staging_root,
    staging_upstream_violations, suite_reference_defect_rows, ungraded_reference_defect_rows, Root,
    WordsYaml,
};
use pg_parse::Morpher;

/// Reference-defect rows (`case word`, issue) PanGloss does not yet answer as intended; each is a known gap that fails the gate once graded, so an entry cannot go stale. The fixing PR removes its entries.
const PENDING_REFERENCE_DEFECT_ROWS: &[(&str, &str)] = &[];

/// Lexical entries looked up while analysing `word`, by authored id.
fn looked_up_entries(grammar: &pg_grammar_model::model::Grammar, word: &str) -> Vec<String> {
    let morpher = Morpher::new(grammar, usize::MAX);
    let (outcome, rows) = morpher.parse_word_with_stats(word, &pg_parse::ParseOptions::default());
    assert!(!outcome.capped, "{word} must finish uncapped");
    let mut ids: Vec<String> = rows
        .iter()
        .filter(|r| {
            r.kind == pg_rules::stats::ObjectKind::LexEntry
                && r.direction == pg_rules::stats::Direction::Analysis
                && r.counters.attempts > 0
        })
        .map(|r| grammar.entries[r.object_index as usize].authored_id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[test]
fn a_reinserted_class_node_looks_up_only_class_members_on_a_featureless_grammar() {
    let fixture = require_fixture("edge-cases", "class-deletion-reinsertion-strrep");
    let grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    pg_parse::root_trie::take_identity_refusals();
    pg_rules::rewrite::take_class_identity_nodes();
    assert!(
        grammar.phon_features.is_empty(),
        "the fixture is featureless"
    );
    // The stem after am- is (p|b)?ili: kili has k where the deleted labial would sit.
    let found = looked_up_entries(&grammar, "amili");
    let inserted = pg_rules::rewrite::take_class_identity_nodes();
    let refused = pg_parse::root_trie::take_identity_refusals();
    assert!(inserted > 0, "no re-inserted node carried the class");
    assert!(
        refused > 0,
        "root lookup refused no edge (inserted={inserted})"
    );
    assert_eq!(
        found,
        ["eBili", "eIli", "ePili"],
        "a re-inserted [p b] node must not find kili (inserted={inserted}, refused={refused})"
    );
    // Root-internal site: u m (p|b)? a, where umka has k.
    assert_eq!(
        looked_up_entries(&grammar, "uma"),
        ["eUma", "eUmpa"],
        "a re-inserted [p b] node must not find umka"
    );
}

#[test]
fn two_reinserted_class_nodes_retain_members_and_exclude_other_roots() {
    let fixture = require_fixture("edge-cases", "class-deletion-reinsertion-strrep");
    let grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    assert_eq!(
        looked_up_entries(&grammar, "amuma"),
        ["ePuma", "eUma", "eUmpa"]
    );
    assert_eq!(looked_up_entries(&grammar, "umuma"), ["eUmbumpa"]);
}

#[test]
fn strrep_rewrite_tracks_membership_when_a_provisional_literal_changes_identity() {
    use pg_grammar_model::model::PhonRuleDef;
    use pg_rules::{rewrite, shape_feat::segment_with_features};

    let fixture = require_fixture("edge-cases", "strrep-rewrite-unapplication");
    let mut grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    let m = grammar.char_tables[0].lookup_nfd("m").unwrap();
    grammar.char_tables[0].mark_provisional(m);
    let segment = |text| segment_with_features(&grammar, &grammar.char_tables[0], text).unwrap();
    let PhonRuleDef::Rewrite(rule) = &grammar.prules[0] else {
        panic!("fixture must contain a rewrite")
    };
    let underlying = segment("xmuma");
    let surface = segment("xpuma");
    let analyzed = rewrite::analyze(&grammar, rule, &surface, None);
    assert_eq!(analyzed.len(), 1);
    assert!(
        pg_featstruct::flat_unifiable(underlying.node_lanes(2), analyzed[0].node_lanes(2)),
        "unapplication must retain the provisional input as an eligible literal"
    );
    assert_eq!(
        rewrite::synthesize(&grammar, rule, &underlying),
        vec![surface],
        "the authored output must carry its own definition's membership"
    );
}

#[test]
fn strrep_rewrite_preserves_provisional_named_class_exclusion() {
    use pg_grammar_model::model::{
        NatClassId, NaturalClass, NaturalClassKind, PatternNode, PhonRuleDef, SimpleContext,
    };
    use pg_rules::{rewrite, shape_feat::segment_with_features};

    let fixture = require_fixture("edge-cases", "strrep-rewrite-unapplication");
    let mut grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    let x = grammar.char_tables[0].lookup_nfd("x").unwrap();
    let class = NatClassId(grammar.natural_classes.len() as u32);
    grammar.natural_classes.push(NaturalClass {
        xml_id: "named-x".into(),
        name: Some("Named x".into()),
        full_name: None,
        kind: NaturalClassKind::Segments(vec![x]),
    });
    let PhonRuleDef::Rewrite(rule) = &mut grammar.prules[0] else {
        panic!("fixture must contain a rewrite")
    };
    rule.subrules[0].left_env.as_mut().unwrap().nodes = vec![PatternNode::Context(SimpleContext {
        nat_class: class,
        vars: vec![],
    })];
    let check = |grammar: &pg_grammar_model::model::Grammar| {
        let PhonRuleDef::Rewrite(rule) = &grammar.prules[0] else {
            unreachable!()
        };
        let segment = |text| segment_with_features(grammar, &grammar.char_tables[0], text).unwrap();
        (
            rewrite::synthesize(grammar, rule, &segment("xmuma")),
            rewrite::analyze(grammar, rule, &segment("xpuma"), None),
            segment("xpuma"),
        )
    };
    let (synthesized, analyzed, surface) = check(&grammar);
    assert_eq!(synthesized, vec![surface]);
    assert_eq!(analyzed.len(), 1);

    grammar.char_tables[0].mark_provisional(x);
    let (synthesized, analyzed, _) = check(&grammar);
    assert!(
        synthesized.is_empty(),
        "a named class cannot match provisional x"
    );
    assert!(
        analyzed.is_empty(),
        "the same exclusion applies during unapplication"
    );
}

#[test]
fn strrep_rewrite_preserves_literal_identity_and_rejects_vacuous_unapplication() {
    use pg_grammar_model::model::{Dir, PhonRuleDef, RewriteMode};
    use pg_rules::{rewrite, shape_feat::segment_with_features};

    let fixture = require_fixture("edge-cases", "strrep-rewrite-unapplication");
    let source = fixture.load_grammar_xml();
    for padding in [0, 62, 70] {
        let extra: String = (0..padding).map(|i| format!(
            "<SegmentDefinition id=\"pad{i}\"><Representations><Representation>z{i}</Representation></Representations></SegmentDefinition>"
        )).collect();
        let xml = source.replace(
            "<SegmentDefinitions>",
            &format!("<SegmentDefinitions>{extra}"),
        );
        let mut grammar = pg_grammar::load(&xml).unwrap();
        for mode in [RewriteMode::Iterative, RewriteMode::Simultaneous] {
            for dir in [Dir::LeftToRight, Dir::RightToLeft] {
                let PhonRuleDef::Rewrite(rule) = &mut grammar.prules[0] else {
                    panic!("fixture must contain a rewrite")
                };
                rule.mode = mode;
                rule.dir = dir;
                let PhonRuleDef::Rewrite(rule) = &grammar.prules[0] else {
                    unreachable!()
                };
                let segment =
                    |text| segment_with_features(&grammar, &grammar.char_tables[0], text).unwrap();
                let underlying = segment("xmuma");
                let surface = segment("xpuma");
                assert_eq!(
                    rewrite::synthesize(&grammar, rule, &underlying),
                    vec![surface.clone()]
                );
                let widened = rewrite::analyze(&grammar, rule, &surface, None);
                assert_eq!(widened.len(), 1);
                let table = &grammar.char_tables[0];
                for spelling in ["m", "p"] {
                    assert!(widened[0]
                        .node_cd_set(2)
                        .contains(table.lookup_nfd(spelling).unwrap().0));
                }
                for spelling in ["x", "u", "a"] {
                    assert!(!widened[0]
                        .node_cd_set(2)
                        .contains(table.lookup_nfd(spelling).unwrap().0));
                }
                assert!(rewrite::analyze(&grammar, rule, &widened[0], None).is_empty());
                assert!(rewrite::analyze(&grammar, rule, &segment("puma"), None).is_empty());
                assert_eq!(
                    Morpher::new(&grammar, usize::MAX)
                        .parse_word("xpuma")
                        .signature(),
                    "XMUMA|xpuma"
                );
            }
        }
    }
}

macro_rules! quantified_alpha_fixture {
    ($test:ident, $fixture:literal, $rows:literal) => {
        #[test]
        fn $test() {
            let fixture = require_fixture("edge-cases", $fixture);
            let grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
            let morpher = Morpher::new(&grammar, usize::MAX);
            assert_eq!(
                assert_matches_oracle(&fixture.label(), &fixture.load_words_yaml(), &morpher),
                $rows
            );
        }
    };
}

quantified_alpha_fixture!(
    overridden_alpha_bounded_ltr_left,
    "overridden-alpha-bounded-ltr-left",
    64
);
quantified_alpha_fixture!(
    nullable_disagree_bounded_ltr_left,
    "nullable-disagree-bounded-ltr-left",
    144
);
quantified_alpha_fixture!(
    quantified_alpha_bounded_ltr_left,
    "quantified-alpha-bounded-ltr-left",
    200
);

/// Fails if the same `(category, name)` fixture identity exists under both roots, enforcing that a fixture accepted upstream has its staged copy deleted in the same change.
#[test]
fn graduation_guard_no_duplicate_fixture_names() {
    let fixtures = discover();
    let violations = graduation_guard_violations(&fixtures);
    assert!(
        violations.is_empty(),
        "fixture(s) accepted upstream but still present in conformance-staging/ — delete the \
         staged copy in the same change: {violations:?}"
    );
}

/// Every staged fixture's STAGING.md needs an `upstream:` line unless it is on the shrinking baseline.
#[test]
fn staged_fixtures_have_upstream_pr_or_not_producible_reason() {
    let fixtures = discover();
    let path = staging_root().join("upstream-baseline.txt");
    let baseline = parse_upstream_baseline(&std::fs::read_to_string(&path).expect("baseline file"));
    let violations = staging_upstream_violations(&fixtures, &baseline);
    assert!(
        violations.is_empty(),
        "staged fixtures need an `upstream:` line in STAGING.md. For a behaviour fix, open the \
         sillsdev/fieldworks-parser-conformance PR and write `upstream: <PR URL>`; for a shape \
         FieldWorks cannot produce, write `upstream: not-producible: row <N> <reason>` (N from conformance/docs/fieldworks-cannot-say.md). Baseline \
         entries that gained the line must be deleted from {}: {violations:?}",
        path.display()
    );
}

/// What one replay of every discovered fixture found.
struct GateRun {
    mismatches: Vec<String>,
    ungraded: Vec<String>,
    stale: Vec<(String, String, &'static str)>,
}

/// Replays every discovered fixture (or only the one named `category/name`, which skips the stale-expectation check) against `pg_parse::Morpher` and grades the suite's mismatches against `reference_defects`; pathological/crash-pinning fixtures are skipped since a crash fixture has no signature to diff against.
#[allow(clippy::print_stderr)]
fn run_gate(
    reference_defects: &[pg_conformance_fixtures::ReferenceDefectRow],
    only: Option<&str>,
) -> GateRun {
    let fixtures: Vec<_> = discover()
        .into_iter()
        .filter(|f| only.is_none_or(|id| id == format!("{}/{}", f.category, f.name)))
        .collect();
    assert!(
        !fixtures.is_empty(),
        "no conformance fixtures discovered at all — check the suite is fetched \
         (`pwsh rust/tools/conformance.ps1`) and conformance-staging/ exists"
    );

    let expectations = recorded_pangloss_expectations();
    let mut used = vec![false; expectations.len()];
    let mut graded = vec![false; reference_defects.len()];
    let mut replayed_cases = std::collections::BTreeSet::new();
    let mut total_checked = 0usize;
    let mut total_skipped_fixtures = 0usize;
    let mut total_variant_runs = 0usize;
    let mut mismatches = Vec::new();
    for f in &fixtures {
        let fixture_id = format!("{}/{}", f.category, f.name);
        let words_yaml = f.load_words_yaml();
        if let Some(reason) = words_yaml.skip_in_generic_replay() {
            eprintln!("skipping {}: {reason}", f.label());
            total_skipped_fixtures += 1;
            continue;
        }
        if f.root == Root::Machine {
            replayed_cases.insert(fixture_id.clone());
        }
        for run in replay_fixture_runs(f, &words_yaml) {
            if !run.is_base {
                total_variant_runs += 1;
            }
            for mismatch in &run.replay.mismatches {
                let defect_row = (f.root == Root::Machine)
                    .then(|| reference_defect_row_for(reference_defects, &fixture_id, mismatch))
                    .flatten();
                if let Some(i) = defect_row {
                    graded[i] = true;
                }
                if let Some(i) =
                    pangloss_expectation_for(&expectations, f.root, &fixture_id, mismatch)
                {
                    used[i] = true;
                    continue;
                }
                // Owner rule (#725): a word with a `reference-defect` row in the suite's status.yaml is graded on its intended answer, not on the reference's row.
                if defect_row.is_some() {
                    continue;
                }
                let detail = format!(
                    "{}: word {:?} {}\n  left (HC-Rust): {}\n right (oracle): {}",
                    run.name, mismatch.word, mismatch.what, mismatch.got, mismatch.expected
                );
                mismatches.push(detail);
            }
            if run.is_base {
                assert!(
                    run.replay.checked > 0,
                    "{}: replayed zero words (every word guess-only or the fixture is empty?)",
                    run.name
                );
                total_checked += run.replay.checked;
            }
        }
    }
    eprintln!(
        "conformance_fixtures_gate: {total_checked} base words checked across {} fixtures ({} skipped); replayed {total_variant_runs} settings variants (not included in fixture coverage)",
        fixtures.len() - total_skipped_fixtures,
        total_skipped_fixtures
    );
    let ungraded = ungraded_reference_defect_rows(reference_defects, &graded, &replayed_cases);
    let stale = if only.is_some() {
        Vec::new()
    } else {
        pangloss_expectation_violations(&expectations, &used, &fixtures)
    };
    GateRun {
        mismatches,
        ungraded,
        stale,
    }
}

/// Every discovered fixture's `words.yaml` replayed against `pg_parse::Morpher`, graded on the suite's `reference-defect` rows.
#[test]
fn all_discovered_fixtures_match_oracle() {
    let reference_defects =
        suite_reference_defect_rows().unwrap_or_else(|e| panic!("suite status.yaml: {e}"));
    let run = run_gate(&reference_defects, None);
    assert!(
        run.mismatches.is_empty(),
        "{} conformance mismatches across the complete replay:\n{}",
        run.mismatches.len(),
        run.mismatches.join("\n")
    );
    let graded_pending: Vec<_> = PENDING_REFERENCE_DEFECT_ROWS
        .iter()
        .filter(|(row, _)| !run.ungraded.iter().any(|u| u == row))
        .collect();
    assert!(
        graded_pending.is_empty(),
        "PENDING_REFERENCE_DEFECT_ROWS entries that are now graded or gone; delete them: {graded_pending:?}"
    );
    let ungraded: Vec<_> = run
        .ungraded
        .iter()
        .filter(|u| {
            !PENDING_REFERENCE_DEFECT_ROWS
                .iter()
                .any(|(row, _)| row == u)
        })
        .collect();
    assert!(
        ungraded.is_empty(),
        "status.yaml reference-defect rows whose intended answer PanGloss does not give (it reproduces the reference's row, or the row is stale): {ungraded:?}"
    );
    assert!(
        run.stale.is_empty(),
        "pangloss_expectations entries in {} that no longer apply: {:?}",
        known_divergences_path().display(),
        run.stale
    );
}

/// The gate fails on a gradable `reference-defect` row whose intended answer PanGloss does not give: a row for a pinned word that PanGloss answers exactly as the reference does (so it never mismatches and is never graded) is reported, and nothing else is.
#[test]
fn a_gradable_reference_defect_row_pangloss_does_not_answer_fails_the_gate() {
    let mut rows =
        suite_reference_defect_rows().unwrap_or_else(|e| panic!("suite status.yaml: {e}"));
    let fixture = discover()
        .into_iter()
        .find(|f| f.root == Root::Machine && f.load_words_yaml().skip_in_generic_replay().is_none())
        .expect("a pinned fixture to grade");
    let word = first_word(&fixture);
    let case = format!("{}/{}", fixture.category, fixture.name);
    rows.push(pg_conformance_fixtures::ReferenceDefectRow {
        case: case.clone(),
        word: word.clone(),
        reference: "sillsdev/machine#0".to_string(),
        intended: "R0|zz".to_string(),
    });
    let run = run_gate(&rows, Some(&case));
    assert_eq!(run.ungraded, vec![format!("{case} {word}")]);
    assert!(run.mismatches.is_empty(), "{:?}", run.mismatches);
}

/// The first word of the fixture's base list.
fn first_word(f: &pg_conformance_fixtures::FixtureRef) -> String {
    f.load_words_yaml().words[0].word.clone()
}

fn recorded_pangloss_expectations() -> Vec<pg_conformance_fixtures::PanglossExpectation> {
    let path = known_divergences_path();
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: read: {e}", path.display()));
    parse_pangloss_expectations(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The suite records hc.dll's `expect_fail` for the four words divergence 132 is about (sillsdev/fieldworks-parser-conformance#50); once that fixture is pinned, the recorded expectations must excuse exactly those four PanGloss parses, and only on the pinned copy.
#[test]
fn upstream_expect_fail_rows_for_divergence_132_are_recorded_pangloss_expectations() {
    let pinned = require_fixture(
        "edge-cases",
        "metathesis-deletion-restores-segment-between-switches",
    );
    let staged = pg_conformance_fixtures::FixtureRef {
        root: Root::Staging,
        ..pinned.clone()
    };
    let upstream = WordsYaml::from_yaml_str(include_str!(
        "data/metathesis-match-order/upstream-pr50-words.yaml"
    ))
    .unwrap();
    let grammar = pinned.load_grammar();
    let morpher = Morpher::new(&grammar, usize::MAX);
    let replay = replay_against_oracle(&upstream, &morpher);
    let words: Vec<&str> = replay.mismatches.iter().map(|m| m.word.as_str()).collect();
    assert_eq!(words, ["ats", "at+s", "atsa", "at+sa"]);
    let expectations = recorded_pangloss_expectations();
    let id = "edge-cases/metathesis-deletion-restores-segment-between-switches";
    for m in &replay.mismatches {
        let i = pangloss_expectation_for(&expectations, Root::Machine, id, m);
        assert!(i.is_some(), "no recorded expectation for {m:?}");
        assert_eq!(expectations[i.unwrap()].divergence, "132");
        assert_eq!(
            pangloss_expectation_for(&expectations, Root::Staging, id, m),
            None
        );
    }
    let ours: Vec<_> = expectations
        .iter()
        .filter(|e| e.fixture == id)
        .cloned()
        .collect();
    let all_used = vec![true; ours.len()];
    let none_used = vec![false; ours.len()];
    assert!(
        pangloss_expectation_violations(&ours, &all_used, std::slice::from_ref(&pinned)).is_empty()
    );
    assert!(
        pangloss_expectation_violations(&ours, &none_used, std::slice::from_ref(&staged))
            .is_empty()
    );
    assert_eq!(
        pangloss_expectation_violations(&ours, &none_used, &[pinned]).len(),
        4,
        "a pinned fixture that no longer shows the mismatch makes every entry stale"
    );
    assert_eq!(
        pangloss_expectation_violations(&ours, &all_used, &[]).len(),
        4,
        "an entry naming no discovered fixture is stale"
    );
}

/// The suffix cell of `metathesis-boundary-right-to-left-prefix` swaps to `g+f` as a fixed Machine does (divergence 137); the suite has no `g+f` word, so it is pinned here on the suite's own grammar.
#[test]
fn a_right_to_left_suffix_swap_keeps_the_boundary_between_the_switches() {
    let f = require_fixture("edge-cases", "metathesis-boundary-right-to-left-prefix");
    let grammar = f.load_grammar();
    let morpher = Morpher::new(&grammar, usize::MAX);
    let words = WordsYaml::from_yaml_str(
        "language: X\nwords:\n  - word: g+f\n    parses:\n      - signature: PRE_suffix+Z_suffix|g+?f\n        rules: []\n",
    )
    .unwrap();
    let replay = replay_against_oracle(&words, &morpher);
    assert!(replay.mismatches.is_empty(), "{:?}", replay.mismatches);
    assert_eq!(replay.checked, 1);
}

/// Right to left, a boundary between the context node and the switches stays out of the switches' groups: `a+st` under `a _ [s t]` swaps to `a+ts`, so `ats` and `a+ts` parse and `at+s` does not, as the hc.dll left-to-right control gives (divergence 137, sillsdev/machine#649). The suite records hc.dll's `at+?s`, `at+s` parsing and `a+ts` rejected.
#[test]
fn a_right_to_left_boundary_before_the_context_stays_out_of_the_switch_group() {
    let f = require_fixture(
        "edge-cases",
        "metathesis-boundary-context-left-right-to-left",
    );
    let grammar = f.load_grammar();
    let morpher = Morpher::new(&grammar, usize::MAX);
    let sig = "PRE_left-right-to-left+Z_left-right-to-left|a+?ts";
    let yaml = format!(
        "language: X\nwords:\n  - word: ats\n    parses:\n      - signature: {sig}\n        rules: []\n  - word: a+ts\n    parses:\n      - signature: {sig}\n        rules: []\n  - word: at+s\n    expect_fail: true\n"
    );
    let replay = replay_against_oracle(&WordsYaml::from_yaml_str(&yaml).unwrap(), &morpher);
    assert!(replay.mismatches.is_empty(), "{:?}", replay.mismatches);
    assert_eq!(replay.checked, 3);
}
/// Right to left, a boundary between the middle context node and the later switch stays out of the later switch's group: `sp+t` under `s p t -> t p s` swaps to `tp+s` (sillsdev/machine#649, #769), so `tps` and `tp+s` parse and `pts` and `p+ts` do not.
#[test]
fn a_right_to_left_boundary_after_the_middle_node_stays_out_of_the_later_switch_group() {
    let f = require_fixture(
        "edge-cases",
        "metathesis-middle-context-boundary-right-to-left",
    );
    let grammar = f.load_grammar();
    let morpher = Morpher::new(&grammar, usize::MAX);
    let yaml = "language: X\nwords:\n  - word: tps\n    parses:\n      - signature: R0+PRE|tp+?s\n        rules: [PRE, pr1]\n  - word: tp+s\n    parses:\n      - signature: R0+PRE|tp+?s\n        rules: [PRE, pr1]\n  - word: pts\n    expect_fail: true\n  - word: p+ts\n    expect_fail: true\n";
    let replay = replay_against_oracle(&WordsYaml::from_yaml_str(yaml).unwrap(), &morpher);
    assert!(replay.mismatches.is_empty(), "{:?}", replay.mismatches);
    assert_eq!(replay.checked, 4);
}

/// Named regression pin for the four affix-shape constructs, so their coverage doesn't silently disappear if `all_discovered_fixtures_match_oracle` is ever narrowed.
#[test]
fn w91_affix_shapes_covered_by_upstream_fixtures() {
    // Named pins search both roots whatever the run's claimed scope: docs/design/fixture-pins.md
    let austronesian = require_fixture("languages", "metathesis-phase-isolation");
    let truncate = require_fixture("edge-cases", "truncate-morphotactic");

    let g = pg_grammar::load(&austronesian.load_grammar_xml()).unwrap();
    let morpher = Morpher::new(&g, usize::MAX);
    // infix: sumulat = SULAT + AV (-um- infixed after the first consonant).
    assert_eq!(
        morpher.parse_word("sumulat").signature(),
        "SULAT+AV|sumulat"
    );
    // circumfix: keadilan = ADIL + NMLZ (ke-...-an wraps the stem).
    assert_eq!(
        morpher.parse_word("keadilan").signature(),
        "NMLZ+ADIL|keadilan"
    );
    // noncontiguous: katibɯd = KTB + PERF, plus its obligatory-rewrite negative control.
    assert_eq!(
        morpher.parse_word("katibɯd").signature(),
        "KTB+PERF|katibɯd"
    );
    assert_eq!(morpher.parse_word("katabɯd").signature(), "-");
    // truncate (also present in metathesis-phase-isolation itself): pur = PURE + INCP.
    assert_eq!(morpher.parse_word("pur").signature(), "PURE+INCP|pur");

    let g2 = pg_grammar::load(&truncate.load_grammar_xml()).unwrap();
    let morpher2 = Morpher::new(&g2, usize::MAX);
    // "gas" has two distinct analyses (direct + chained), per that fixture's words.yaml note.
    let gas = morpher2.parse_word("gas").signature();
    assert_eq!(
        gas, "++|gas;+|gas",
        "gas must yield both the direct and chained analyses"
    );
}

const ORACLE_KINDS: &[&str] = &[
    "founding",
    "forward-synthesis",
    "rust-only",
    "mixed",
    "XAMPLE",
    "hc.dll",
    "HermitCrab",
];

fn oracle_line(fixture: &pg_conformance_fixtures::FixtureRef) -> Option<String> {
    let text = std::fs::read_to_string(fixture.staging_md_path()).ok()?;
    text.lines()
        .find(|l| l.starts_with("Oracle:"))
        .map(str::to_string)
}

/// Every staged fixture's `STAGING.md` must carry an `Oracle:` line naming its oracle (CLAUDE.md's "oracle hierarchy"): silence reads as "verified against the C# founding oracle" and is the bug.
#[test]
fn staged_fixtures_carry_a_recognized_oracle_line() {
    let fixtures = all_staged_fixtures();
    assert!(
        !fixtures.is_empty(),
        "no staged fixtures discovered; check conformance-staging/ exists"
    );
    let missing: Vec<String> = fixtures
        .iter()
        .filter(|f| !oracle_line(f).is_some_and(|l| ORACLE_KINDS.iter().any(|k| l.contains(k))))
        .map(|f| f.label())
        .collect();
    assert!(
        missing.is_empty(),
        "fixture(s) whose STAGING.md has no `Oracle:` line naming founding-oracle, forward-synthesis, rust-only, mixed, XAMPLE or hc.dll: {missing:?}"
    );
}

/// Ratchet, not a target: a rust-only fixture is one authored against HC-Rust alone; it may only shrink via `rust/tools/oracle-conformance.ps1` reconciliation, never grow with a newly staged, unverified fixture.
const RUST_ONLY_ORACLE_BACKLOG: usize = 1;

#[test]
fn rust_only_oracle_backlog_does_not_grow() {
    let rust_only = all_staged_fixtures()
        .iter()
        .filter(|f| oracle_line(f).is_some_and(|l| l.contains("rust-only")))
        .count();
    assert!(
        rust_only <= RUST_ONLY_ORACLE_BACKLOG,
        "rust-only oracle backlog grew from {RUST_ONLY_ORACLE_BACKLOG} to {rust_only}: a newly staged fixture must be verified against the C# founding oracle (rust/tools/oracle-conformance.ps1) before being marked rust-only"
    );
}

#[test]
fn generated_full_material_is_not_an_absent_feature() {
    let g = require_fixture("edge-cases", "generated-full-intermediate").load_grammar();
    let m = Morpher::new(&g, 10_000_000);
    let rejected = m.parse_word("iuy");
    assert!(!rejected.capped && !rejected.timed_out && !rejected.invalid_shape);
    assert_eq!(rejected.signature(), "-", "pinned C# rejects iuy from auua");
    assert_ne!(
        m.parse_word("aua").signature(),
        "-",
        "pinned C# accepts aua"
    );
}

#[test]
fn alpha_bindings_subsume_both_environment_sides_and_targets() {
    let mut failures = Vec::new();
    for (name, negative, positive) in [
        ("intermediate-alpha-subsumption", "iua", "aua"),
        ("intermediate-alpha-left", "aui", "aua"),
        ("intermediate-alpha-target", "iia", "aii"),
    ] {
        let g = require_fixture("edge-cases", name).load_grammar();
        let m = Morpher::new(&g, 10_000_000);
        let rejected = m.parse_word(negative);
        assert!(!rejected.capped && !rejected.timed_out && !rejected.invalid_shape);
        if rejected.signature() != "-" {
            failures.push(format!(
                "{name}: accepted {negative}: {}",
                rejected.signature()
            ));
        }
        let accepted = m.parse_word(positive);
        assert!(!accepted.capped && !accepted.timed_out && !accepted.invalid_shape);
        if accepted.signature() == "-" {
            failures.push(format!("{name}: missing {positive}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn mpr_wide_inventory_replays_all_csharp_statuses_and_signatures() {
    let fixture = require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let words = fixture.load_words_yaml();
    assert_eq!(words.words.len(), 74);
    assert!(words.skip_in_generic_replay().is_none());
    let grammar = fixture.load_grammar_with_settings(&words.morpher);
    let morpher = Morpher::new(&grammar, usize::MAX);
    assert_eq!(
        assert_matches_oracle(&fixture.label(), &words, &morpher),
        74
    );
}

#[test]
fn mpr_wide_generation_matches_csharp_boundary_cross_product() {
    use pg_featstruct::FeatureStruct;
    use pg_parse::GenMorpheme;
    let fixture = require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    let morpher = Morpher::new(&grammar, usize::MAX);
    let ids = [63, 64, 127, 128, 255, 256, 299];
    for (j, root) in ids.iter().enumerate() {
        let entry = grammar
            .entries
            .iter()
            .position(|e| e.authored_id == format!("e{root:03}"))
            .unwrap();
        for (k, rule) in ids.iter().enumerate() {
            let rule = grammar
                .mrules
                .iter()
                .position(|r| r.authored_name() == Some(format!("r{rule:03}").as_str()))
                .unwrap();
            let found = morpher.generate_words(
                pg_grammar_model::model::LexEntryId(entry as u32),
                &[GenMorpheme::Rule(pg_grammar_model::model::MRuleId(
                    rule as u32,
                ))],
                FeatureStruct::EMPTY,
            );
            let expected = if j == k {
                vec![format!("pa{}as{}i", "l".repeat(j), "a".repeat(k))]
            } else {
                vec![]
            };
            assert_eq!(found, expected, "root {root}, rule index {k}");
        }
    }
    let root = grammar
        .entries
        .iter()
        .position(|e| e.authored_id == "eBoth")
        .unwrap();
    let rule = grammar
        .mrules
        .iter()
        .position(|r| r.authored_name() == Some("r256"))
        .unwrap();
    assert!(morpher
        .generate_words(
            pg_grammar_model::model::LexEntryId(root as u32),
            &[GenMorpheme::Rule(pg_grammar_model::model::MRuleId(
                rule as u32
            ))],
            FeatureStruct::EMPTY
        )
        .is_empty());
}

/// sillsdev/PanGloss#423: a derivation blocked by a stem-family relative generates the relative's word, as C# `Morpher.GenerateWords` does (machine 74ee09bf).
#[test]
fn family_blocked_generation_returns_the_relative_word() {
    use pg_featstruct::FeatureStruct;
    use pg_grammar_model::model::{LexEntryId, MRuleId};
    use pg_parse::GenMorpheme;
    let fixture = require_fixture("edge-cases", "family-blocked-generation");
    let grammar = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    let morpher = Morpher::new(&grammar, usize::MAX);
    let entry = |id: &str| {
        LexEntryId(
            grammar
                .entries
                .iter()
                .position(|e| e.authored_id == id)
                .unwrap() as u32,
        )
    };
    let rule = MRuleId(
        grammar
            .mrules
            .iter()
            .position(|r| r.authored_name() == Some("T"))
            .unwrap() as u32,
    );
    let generate = |root: &str, rules: &[GenMorpheme]| {
        morpher.generate_words(entry(root), rules, FeatureStruct::EMPTY)
    };
    assert_eq!(
        generate("eA", &[GenMorpheme::Rule(rule)]),
        ["aat"],
        "A+T is blocked by relative B, whose word is returned"
    );
    assert_eq!(generate("eB", &[]), ["aat"]);
    assert_eq!(generate("eA", &[]), ["aa"]);
}
