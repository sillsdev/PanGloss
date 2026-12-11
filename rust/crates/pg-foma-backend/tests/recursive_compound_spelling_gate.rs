//! Pinned-oracle recall and confirmation at the recursive spelling proof's supported depths.

use std::collections::BTreeMap;

use pg_conformance_fixtures::{replay_against_oracle, CaseRef, SuiteCell};
use pg_foma::analyzer::compile_proposer;
use pg_foma::compose_budget::{ApplyBudget, ApplyDimension, ApplyOutcome};
use pg_foma::composite::{compile_analyzer, FomaAnalyzer, FomaApplyOutcome};
use pg_foma::differential::IdentityMultiplicity;
use pg_foma::emit::{emit_tuned_surface, FomaTier};
use pg_foma::proposer_differential::{measure_word, DifferentialRow};
use pg_health::capability::{CapabilityRefusal, ProposalRecallGap};
use pg_parse::Morpher;

const fn cell(
    case: &'static str,
    suffix: &'static str,
    letters: &'static [(&'static str, &'static str)],
) -> SuiteCell {
    SuiteCell {
        case,
        suffix,
        letters,
    }
}

/// A case of this gate in the single-purpose grammar the pins were written against: the suite folded several of them into one document, so most are one cell of a merged case.
fn fixture(suffix: &str) -> CaseRef {
    let cell = match suffix {
        "depth3" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "depth3_depth3_prefix-zone",
            &[("a", "j"), ("á", "v"), ("p", "o"), ("t", "r"), ("s", "q")],
        )),
        "singleton-depth3" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "singleton_depth3_prefix-zone",
            &[("a", "k"), ("p", "l"), ("t", "n"), ("s", "m")],
        )),
        "depth-prefix-zone" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "prefix-zone_prefix-zone_prefix-zone",
            &[],
        )),
        "depth-reordered-prefix" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "reordered-prefix_prefix-zone_prefix-zone",
            &[("a", "b"), ("á", "h"), ("p", "d"), ("t", "g"), ("s", "f")],
        )),
        "depth-asymmetric" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "asymmetric",
            &[("a", "w"), ("á", "â"), ("p", "x"), ("t", "à"), ("s", "z")],
        )),
        "depth4" => Some(cell("spelling-coverage-compound-depth4", "depth4", &[])),
        "depth-prefix-hop" => Some(cell(
            "spelling-coverage-compound-depth4",
            "prefix-hop",
            &[("a", "b"), ("á", "h"), ("p", "d"), ("t", "g"), ("s", "f")],
        )),
        "singleton-boundary" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "boundary_singleton-boundary",
            &[],
        )),
        "singleton-quote-boundary" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "quote-boundary_singleton-boundary",
            &[("a", "b"), ("p", "d"), ("t", "g"), ("s", "f"), ("+", "~")],
        )),
        "singleton-thai-mark" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "thai-mark_singleton-boundary",
            &[("a", "h"), ("p", "j"), ("t", "l"), ("s", "k"), ("+", "#")],
        )),
        "singleton-merging-mark" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "merging-mark_singleton-boundary",
            &[("a", "m"), ("p", "n"), ("t", "q"), ("s", "o"), ("+", "%")],
        )),
        "singleton-junction-deletion" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "deletion_junction-deletion",
            &[("a", "e"), ("p", "ó"), ("t", "ø"), ("s", "ö")],
        )),
        "singleton-junction-epenthesis" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "epenthesis_junction-deletion",
            &[("a", "å"), ("p", "æ"), ("t", "ë"), ("s", "ç")],
        )),
        "singleton-junction-featchange" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "featchange_junction-deletion",
            &[("a", "ì"), ("p", "í"), ("t", "ï"), ("s", "î")],
        )),
        "singleton-junction-metathesis" => Some(cell(
            "spelling-coverage-compound-singleton-boundary",
            "metathesis_junction-deletion",
            &[("a", "õ"), ("p", "ù"), ("t", "û"), ("s", "ú")],
        )),
        "repeated-root" => Some(cell(
            "spelling-coverage-compound-affix-feeds",
            "repeated-root_al",
            &[
                ("a", "ζ"),
                ("á", "ξ"),
                ("xy", "μν"),
                ("e", "θ"),
                ("i", "ι"),
                ("p", "κ"),
                ("s", "λ"),
            ],
        )),
        "singleton-medial-suffix" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "singleton_ms",
            &[("a", "ä"), ("p", "å"), ("t", "ç"), ("s", "æ")],
        )),
        "depth-medial-suffix" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "depth-medial-suffix_ms",
            &[("a", "ã"), ("á", "ì"), ("p", "è"), ("t", "ë"), ("s", "ê")],
        )),
        "junction-mark" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "mark_jm",
            &[("a", "í"), ("á", "ö"), ("p", "ó"), ("t", "õ"), ("s", "ô")],
        )),
        "junction-boundary-mark" => Some(cell(
            "spelling-coverage-compound-depth-prefix-zone",
            "boundary-mark_jm",
            &[
                ("a", "î"),
                ("á", "ò"),
                ("p", "ï"),
                ("t", "ñ"),
                ("s", "ð"),
                ("+", "~"),
                ("-", "#"),
                ("=", "%"),
            ],
        )),
        _ => None,
    };
    match cell {
        Some(cell) => CaseRef::Cell(cell),
        None => CaseRef::Whole(pg_conformance_fixtures::require_fixture(
            "edge-cases",
            &format!("spelling-coverage-compound-{suffix}"),
        )),
    }
}

#[test]
fn recursive_routes_recover_every_pinned_identity_at_each_level() {
    for (stems, receipt) in [
        (3, include_str!("fixtures/recursive-compound-depth3.json")),
        (4, include_str!("fixtures/recursive-compound-depth4.json")),
    ] {
        let fixture = fixture(&format!("depth{stems}"));
        let g = std::sync::Arc::new(fixture.load_grammar());
        let oracle = fixture.load_words_yaml();
        let mut identities: BTreeMap<String, Vec<IdentityMultiplicity>> =
            serde_json::from_str(receipt).unwrap();
        assert_eq!(identities.len(), oracle.words.len());
        let morpher = Morpher::new(g.clone(), usize::MAX);
        let replay = replay_against_oracle(&oracle, &morpher);
        assert_eq!(replay.checked, oracle.words.len(), "S={stems}");
        assert!(
            replay.mismatches.is_empty(),
            "S={stems}: {:?}",
            replay.mismatches
        );

        let emitted = emit_tuned_surface(&g);
        assert!(
            matches!(emitted.report.tier, FomaTier::Full),
            "S={stems}: {:?}",
            emitted.report
        );
        let counts = &emitted.report.counts;
        assert_eq!(counts.compound_stem_bound, stems);
        assert_eq!(counts.compound_certificate_subrules, 2);
        assert!(counts.compound_certificate_uses > 0);

        // Require a pinned receipt for every two-letter neighbor through S+1.
        let mut neighbors = vec![String::new()];
        for _ in 0..=stems {
            neighbors = neighbors
                .into_iter()
                .flat_map(|word| ["a", "p"].map(|token| format!("{word}{}", fixture.word(token))))
                .collect();
            for word in &neighbors {
                assert!(
                    oracle.words.iter().any(|entry| entry.word == *word),
                    "S={stems}: missing receipt for {word}"
                );
            }
        }

        let mut analyzer = compile_analyzer(&g).unwrap();
        for (index, entry) in oracle.words.iter().enumerate() {
            let row = measure_word(
                &g,
                &morpher,
                Some(&mut analyzer),
                index,
                &entry.word,
                &ApplyBudget::unbounded(),
                None,
            )
            .unwrap();
            let mut expected = identities
                .remove(&entry.word)
                .expect("missing C# identity receipt");
            assert_pinned_identity(&row, &mut expected);
            assert_eq!(
                row.confirmed.iter().map(|item| item.count).sum::<usize>(),
                entry.parses.len(),
                "{row:?}"
            );
        }

        let mut proposer = compile_proposer(&g).unwrap();
        for level in 1..=stems {
            let word = fixture.word(&"a".repeat(level));
            assert!(
                oracle
                    .words
                    .iter()
                    .any(|entry| entry.word == word && !entry.parses.is_empty()),
                "missing positive C# witness at S={stems}, level={level}"
            );
            for boundary in ["+", "-", "="] {
                assert!(
                    proposer
                        .propose(&fixture.word(&vec!["a"; level].join(boundary)))
                        .iter()
                        .any(|candidate| candidate.morphemes.len() == level),
                    "missing path at S={stems}, level={level}, boundary={boundary}"
                );
            }
        }
        let beyond = fixture.word(&"a".repeat(stems + 1));
        assert!(oracle
            .words
            .iter()
            .any(|entry| entry.word == beyond && entry.expect_fail));
        assert!(
            proposer
                .propose(&fixture.word(&vec!["a"; stems + 1].join("-")))
                .is_empty(),
            "path exceeds S={stems}"
        );
    }
}

#[test]
fn recursive_left_growth_preserves_prefixes_at_later_roots() {
    assert_pinned_compound_route(
        "depth-prefix-hop",
        4,
        include_str!("fixtures/recursive-compound-depth-prefix-hop.json"),
        6,
        &["aasp", "aaasp"],
    );
}

#[test]
fn singleton_segments_use_the_spelling_proof_at_three_stems() {
    assert_pinned_compound_route(
        "singleton-depth3",
        3,
        include_str!("fixtures/recursive-compound-singleton-depth3.json"),
        4,
        &["apt", "aaa"],
    );
}

#[test]
fn singleton_segments_recover_written_boundaries_at_two_stems() {
    assert_pinned_compound_route(
        "singleton-boundary",
        2,
        include_str!("fixtures/recursive-compound-singleton-boundary.json"),
        0,
        &["a+a", "a+sa"],
    );
}

#[test]
fn singleton_compounds_preserve_literal_quotes_in_boundaries() {
    assert_pinned_compound_route(
        "singleton-quote-boundary",
        2,
        include_str!("fixtures/recursive-compound-singleton-quote-boundary.json"),
        0,
        &["a", "a\"p", "a\"sp"],
    );
}

#[test]
fn singleton_compounds_preserve_literal_quotes_in_roots_and_affixes() {
    assert_pinned_compound_route(
        "singleton-quote-segment",
        2,
        include_str!("fixtures/recursive-compound-singleton-quote-segment.json"),
        0,
        &["a\"", "s\"a", "as\"p"],
    );
}

#[test]
fn two_stem_compounds_preserve_thai_marks_that_foma_tokenizes_separately() {
    assert_pinned_compound_route(
        "singleton-thai-mark",
        2,
        include_str!("fixtures/recursive-compound-singleton-thai-mark.json"),
        0,
        &["่p", "a่p", "a+่p"],
    );
}

#[test]
fn two_stem_compounds_refuse_marks_that_reorder_across_a_junction() {
    let thai = fixture("singleton-thai-mark");
    let a = thai.word("a");
    let xml = singleton_thai_xml()
        .replace(
            &format!("<Representation>{a}</Representation>"),
            &format!("<Representation>{a}\u{5c4}</Representation>"),
        )
        .replace(
            &format!("<PhoneticShape>{a}</PhoneticShape>"),
            &format!("<PhoneticShape>{a}\u{5c4}</PhoneticShape>"),
        );
    let mut g = pg_grammar::load(&xml).unwrap();
    g.max_stem_count = 2;
    assert_refusal(
        &g,
        "marks reorder when the compound junction is unmarked",
        ProposalRecallGap::CompoundJunctionTokenization,
    );
}

#[test]
fn singleton_compounds_refuse_linker_segments() {
    let boundary = fixture("singleton-boundary");
    let g = std::sync::Arc::new(singleton_compound_with_linker(
        &boundary,
        &boundary.load_grammar_xml(),
    ));
    assert_eq!(
        Morpher::new(g.clone(), usize::MAX)
            .parse_word("atp")
            .signature(),
        format!("{}+{}|atp", boundary.id("X"), boundary.id("Y")),
    );
    assert_refusal(
        &g,
        "linker segment",
        ProposalRecallGap::CompoundBoundarySpelling,
    );

    let thai = fixture("singleton-thai-mark");
    let g = singleton_compound_with_linker(&thai, &singleton_thai_xml());
    assert_refusal(
        &g,
        "linker with Thai mark",
        ProposalRecallGap::CompoundBoundarySpelling,
    );
}

fn singleton_compound_with_linker(case: &CaseRef, xml: &str) -> pg_grammar::model::Grammar {
    let linker = xml.replacen(
        &format!("<PhoneticShape>{}</PhoneticShape>", case.word("+")),
        &format!("<PhoneticShape>{}</PhoneticShape>", case.word("t")),
        1,
    );
    assert_ne!(linker, xml);
    let mut g = pg_grammar::load(&linker).unwrap();
    g.max_stem_count = 2;
    g
}

#[test]
fn singleton_compounds_require_a_shared_table_for_written_boundaries() {
    let mut g = pg_grammar::load(&singleton_thai_xml()).unwrap();
    let mut second = fixture("singleton-boundary").load_grammar();
    let mut stratum = second.strata.pop().unwrap();
    stratum.table = pg_grammar::model::TableId(1);
    stratum.entries.clear();
    stratum.mrules.clear();
    g.char_tables.push(second.char_tables.pop().unwrap());
    g.strata.push(stratum);
    g.max_stem_count = 2;
    assert_refusal(
        &g,
        "written boundary with distinct tables",
        ProposalRecallGap::CompoundBoundarySpelling,
    );
}

fn singleton_thai_xml() -> String {
    let thai = fixture("singleton-thai-mark");
    let (minus, plus) = (
        format!("<Symbol id=\"{}\">-</Symbol>", thai.id("gM")),
        format!("symbolValues=\"{}\"", thai.id("gP")),
    );
    let xml = thai.load_grammar_xml().replace(
        &minus,
        &format!("{minus}<Symbol id=\"{}\">tone</Symbol>", thai.id("gTone")),
    );
    // The mark's own segment definition takes the new symbol; its `g` value is the first one after it.
    let mark = xml
        .find("<Representation>่</Representation>")
        .expect("the thai mark segment");
    let value = mark
        + xml[mark..]
            .find(&format!("feature=\"{}\" {plus}", thai.id("g")))
            .expect("the mark's g value");
    let (head, tail) = xml.split_at(value);
    format!(
        "{head}{}",
        tail.replacen(&plus, &format!("symbolValues=\"{}\"", thai.id("gTone")), 1)
    )
}

#[test]
fn singleton_compounds_refuse_a_typed_boundary_inside_a_root() {
    assert_pinned_refusal(
        "singleton-root-boundary",
        "t+a",
        ProposalRecallGap::SingletonRootBoundary,
    );
}

#[test]
fn singleton_routes_refuse_a_typed_boundary_inside_a_root_without_compounds() {
    assert_pinned_refusal(
        "singleton-root-boundary-free",
        "t+a",
        ProposalRecallGap::SingletonRootBoundary,
    );
}

#[test]
fn singleton_compounds_refuse_a_feature_change_across_the_junction() {
    assert_pinned_refusal(
        "singleton-junction-featchange",
        "sp",
        ProposalRecallGap::CompoundJunctionPhonology,
    );
}

#[test]
fn singleton_compounds_refuse_epenthesis_across_the_junction() {
    assert_pinned_refusal(
        "singleton-junction-epenthesis",
        "tap",
        ProposalRecallGap::CompoundJunctionPhonology,
    );
}

#[test]
fn singleton_compounds_refuse_metathesis_across_the_junction() {
    assert_pinned_refusal(
        "singleton-junction-metathesis",
        "pa",
        ProposalRecallGap::CompoundJunctionPhonology,
    );
}

#[test]
fn singleton_compounds_refuse_deletion_across_the_junction() {
    assert_pinned_refusal(
        "singleton-junction-deletion",
        "p",
        ProposalRecallGap::CompoundJunctionPhonology,
    );
}

#[test]
fn unstaged_compounding_rules_leave_only_the_deletion_refusal() {
    let deletion = fixture("singleton-junction-deletion");
    let xml = deletion.load_grammar_xml().replace(
        &format!(
            "morphologicalRules=\"{} {} {}\"",
            deletion.id("cr1"),
            deletion.id("cr2"),
            deletion.id("PRE")
        ),
        &format!("morphologicalRules=\"{}\"", deletion.id("PRE")),
    );
    let g = pg_grammar::load(&xml).unwrap();
    // The deletion's own context still reaches across a morph junction (#415), so the grammar is refused for that cause and no longer for the compound one.
    let Err(pg_foma::analyzer::FomaError::CapabilityRefused(refusals)) = compile_proposer(&g)
    else {
        panic!("a deletion with an environment beside affixes must refuse");
    };
    assert!(
        refusals
            .iter()
            .all(|d| d.refusal
                == CapabilityRefusal::ProposalRecall(ProposalRecallGap::JunctionDeletion)),
        "defined but unstaged compounding rules cannot form a compound: {refusals:?}"
    );
}

#[test]
fn singleton_compounds_refuse_merging_marks_even_without_written_junctions() {
    assert_pinned_refusal(
        "singleton-merging-mark",
        "a\u{301}p",
        ProposalRecallGap::CompoundJunctionTokenization,
    );
}

fn assert_pinned_compound_route(
    name: &str,
    stems: usize,
    receipt: &str,
    sweep_length: usize,
    witnesses: &[&str],
) {
    let fixture = fixture(name);
    let g = std::sync::Arc::new(fixture.load_grammar());
    let morpher = Morpher::new(g.clone(), usize::MAX);
    let mut analyzer = compile_analyzer(&g).unwrap();
    let mut identities: BTreeMap<String, Vec<IdentityMultiplicity>> =
        serde_json::from_str(receipt).unwrap();
    for word in witnesses {
        assert!(
            !identities[&fixture.word(word)].is_empty(),
            "missing witness: {word}"
        );
    }
    let mut neighbors = vec![String::new()];
    for _ in 0..sweep_length {
        neighbors = neighbors
            .into_iter()
            .flat_map(|word| ["a", "p", "s"].map(|token| format!("{word}{}", fixture.word(token))))
            .collect();
        for word in &neighbors {
            assert!(identities.contains_key(word), "{name}: missing {word}");
        }
    }
    for (index, (word, expected)) in identities.iter_mut().enumerate() {
        let row = measure_word(
            &g,
            &morpher,
            Some(&mut analyzer),
            index,
            word,
            &ApplyBudget::unbounded(),
            None,
        )
        .unwrap();
        assert_pinned_identity(&row, expected);
    }
    let emitted = emit_tuned_surface(&g);
    assert_eq!(emitted.report.counts.compound_stem_bound, stems);
    if stems > 2 {
        assert!(emitted.report.counts.compound_certificate_uses > 0);
    }
}

fn assert_pinned_identity(row: &DifferentialRow, expected: &mut [IdentityMultiplicity]) {
    assert_eq!(
        (&*row.hc_status, &*row.fst_status),
        ("complete", "complete"),
        "{row:?}"
    );
    assert!(!row.incomplete, "{row:?}");
    assert_eq!(row.proposal_misses.as_deref(), Some(&[][..]), "{row:?}");
    assert_eq!(row.spurious_confirmed.as_deref(), Some(&[][..]), "{row:?}");
    assert_eq!(row.confirmed_multiset_equal, Some(true), "{row:?}");
    expected.sort_by(|a, b| a.identity.cmp(&b.identity));
    assert_eq!(row.confirmed, expected, "{}", row.word);
}

#[test]
fn a_four_root_run_counts_each_normalization_before_deduplication() {
    let repeated = fixture("repeated-root");
    let xml = repeated.load_grammar_xml();
    let rule = repeated.id("cr1");
    let mut g = pg_grammar::load(&xml.replace(
        &format!("<CompoundingRule id=\"{rule}\">"),
        &format!("<CompoundingRule id=\"{rule}\" multipleApplication=\"3\">"),
    ))
    .unwrap();
    g.max_stem_count = 4;
    let mut proposer = compile_proposer(&g).unwrap();
    let word = repeated.word("aaaa");
    let word = word.as_str();
    // Each retained length k = 1, 2, 3, 4 offers k head positions. One is legacy.
    let total = 10;
    let recovered = total - 1;
    let budget = ApplyBudget::with_caps(None, Some(total));
    let (outcome, counts) = proposer.propose_budgeted_counted(word, &budget);
    assert!(matches!(outcome, ApplyOutcome::Complete(candidates) if candidates.len() == total));
    assert_eq!(
        (counts.raw_paths, counts.normalized_alternatives),
        (1, recovered)
    );
    let exact = budget.remaining(0, 0, 1);
    assert!(
        matches!(proposer.propose_budgeted(word, &exact), ApplyOutcome::Complete(candidates) if candidates.len() == total)
    );
    let one_less = budget.remaining(0, 0, 2);
    assert_eq!(
        proposer.propose_budgeted(word, &one_less),
        ApplyOutcome::Incomplete {
            dimension: ApplyDimension::NormalizedCandidates,
            value: recovered,
            limit: recovered - 1,
        }
    );
}

#[test]
fn a_parser_cap_past_four_stems_trips_the_proposer_guard() {
    let mut g = fixture("depth-limit").load_grammar();
    g.max_stem_count = 4;
    let analyzer = compile_analyzer(&g).unwrap();
    assert_eq!(analyzer.stem_bound_trip(), None);
    let (proposer, peeler, owners, _, filter) = analyzer.into_parts_with_morpher();
    let g = std::sync::Arc::new(g);
    let mut raised_grammar = fixture("depth-limit").load_grammar();
    raised_grammar.max_stem_count = 5;
    let raised = Morpher::new(std::sync::Arc::new(raised_grammar), usize::MAX);
    assert!(!raised.parse_word("aaaaa").analyses.is_empty());
    let mut analyzer =
        FomaAnalyzer::from_cached_with_morpher(&g, proposer, peeler, owners, raised, filter);
    for word in ["a", "aaaa", "aaaaa"] {
        assert!(
            matches!(
                analyzer.analyze_word_budgeted(word, &ApplyBudget::unbounded()),
                FomaApplyOutcome::Incomplete {
                    dimension: ApplyDimension::StemBound,
                    value: 5,
                    limit: 4
                }
            ),
            "{word}"
        );
    }
}

#[test]
fn a_cached_singleton_artifact_trips_at_three_stems() {
    let medial = fixture("singleton-medial-suffix");
    let mut g = medial.load_grammar();
    g.max_stem_count = 2;
    let analyzer = compile_analyzer(&g).unwrap();
    assert_eq!(analyzer.stem_bound_trip(), None);
    let (proposer, peeler, owners, _, filter) = analyzer.into_parts_with_morpher();
    let g = std::sync::Arc::new(g);
    let mut raised_grammar = medial.load_grammar();
    raised_grammar.max_stem_count = 3;
    let raised = Morpher::new(std::sync::Arc::new(raised_grammar), usize::MAX);
    assert_eq!(
        proposer
            .report
            .as_ref()
            .unwrap()
            .counts
            .compound_certificate_uses,
        0
    );
    let identities: BTreeMap<String, Vec<IdentityMultiplicity>> = serde_json::from_str(
        include_str!("fixtures/recursive-compound-singleton-medial-suffix.json"),
    )
    .unwrap();
    let apst = medial.word("apst");
    let apst = apst.as_str();
    let row = measure_word(&g, &raised, None, 0, apst, &ApplyBudget::unbounded(), None).unwrap();
    assert!(!row.oracle.is_empty());
    assert_eq!(row.oracle, identities[apst]);
    let mut analyzer =
        FomaAnalyzer::from_cached_with_morpher(&g, proposer, peeler, owners, raised, filter);
    assert_eq!(analyzer.stem_bound_trip(), Some((3, 2)));
    assert!(matches!(
        analyzer.analyze_word_budgeted(apst, &ApplyBudget::unbounded()),
        FomaApplyOutcome::Incomplete {
            dimension: ApplyDimension::StemBound,
            value: 3,
            limit: 2,
        }
    ));
}

#[test]
fn recursive_compounds_refuse_mark_initial_root_spellings() {
    assert_pinned_refusal(
        "junction-mark",
        "ap\u{301}",
        ProposalRecallGap::CompoundJunctionTokenization,
    );
}

#[test]
fn recursive_compounds_refuse_unproved_combining_boundary_spellings() {
    assert_pinned_refusal(
        "junction-boundary-mark",
        "apét",
        ProposalRecallGap::CompoundJunctionTokenization,
    );
}

#[test]
fn recursive_prefixes_must_copy_the_whole_host_in_order() {
    assert_pinned_refusal(
        "depth-reordered-prefix",
        "spat",
        ProposalRecallGap::RecursiveCompoundAffixPlacement,
    );
}

#[test]
fn recursive_prefixes_must_be_in_a_standalone_prefix_zone() {
    let name = "depth-prefix-zone";
    let g = fixture(name).load_grammar();
    let mid = g.strata[0].mrules[2];
    assert_eq!(
        pg_foma::emit::rule_role(&g, mid),
        pg_foma::emit::Role::Suffix
    );
    assert_eq!(
        pg_foma::emit::classify_affix(&pg_foma::emit::allomorphs_of(&g, mid)[1].rhs),
        pg_foma::emit::Role::Prefix
    );
    assert_pinned_refusal(
        name,
        "aspt",
        ProposalRecallGap::RecursiveCompoundAffixPlacement,
    );
}

#[test]
fn recursive_singleton_medial_suffixes_require_a_proof() {
    assert_pinned_refusal(
        "singleton-medial-suffix",
        "apst",
        ProposalRecallGap::RecursiveCompoundAffixPlacement,
    );
}

#[test]
fn recursive_compound_refusals_identify_the_unproved_condition() {
    use ProposalRecallGap::*;
    for (fixture_name, gap, accepted) in [
        ("depth-limit", RecursiveCompoundDepth, "aaaaa"),
        (
            "depth-asymmetric",
            RecursiveCompoundAsymmetricLicense,
            "a-p-p",
        ),
        (
            "depth-mpr-restricted",
            RecursiveCompoundMprRestriction,
            "a=p-t",
        ),
        ("depth-mpr-output", RecursiveCompoundMprOutput, "a=p-t"),
        (
            "depth-medial-suffix",
            RecursiveCompoundAffixPlacement,
            "a=ps-t",
        ),
    ] {
        assert_pinned_refusal(fixture_name, accepted, gap);
    }
}

fn assert_pinned_refusal(name: &str, witness: &str, gap: ProposalRecallGap) {
    let fixture = fixture(name);
    let g = std::sync::Arc::new(fixture.load_grammar());
    let oracle = fixture.load_words_yaml();
    let witness = fixture.word(witness);
    assert!(oracle
        .words
        .iter()
        .any(|entry| entry.word == witness && !entry.parses.is_empty()));
    let replay = replay_against_oracle(&oracle, &Morpher::new(g.clone(), usize::MAX));
    assert_eq!(replay.checked, oracle.words.len(), "{name}");
    assert!(
        replay.mismatches.is_empty(),
        "{name}: {:?}",
        replay.mismatches
    );
    assert_refusal(&g, name, gap);
}

#[test]
fn recursive_compound_junctions_accept_boundary_insertions_only() {
    let depth3 = fixture("depth3");
    let xml = depth3.load_grammar_xml();
    assert!(xml.contains("<PhoneticShape>+</PhoneticShape>"));
    let mut g = pg_grammar::load(&xml.replace(
        "<PhoneticShape>+</PhoneticShape>",
        &format!("<PhoneticShape>{}</PhoneticShape>", depth3.word("s")),
    ))
    .unwrap();
    g.max_stem_count = 3;
    assert_refusal(
        &g,
        "literal inserted at a junction",
        ProposalRecallGap::RecursiveCompoundSpelling,
    );
}

fn assert_refusal(g: &pg_grammar::model::Grammar, control: &str, gap: ProposalRecallGap) {
    let emitted = emit_tuned_surface(g);
    assert!(
        emitted.lexc_source.is_empty(),
        "{control}: emitted without a proof"
    );
    let Err(pg_foma::analyzer::FomaError::CapabilityRefused(refusals)) = compile_proposer(g) else {
        panic!("{control}: must be refused by normal compilation");
    };
    assert!(
        refusals
            .iter()
            .any(|d| d.refusal == CapabilityRefusal::ProposalRecall(gap)),
        "{control}: expected {gap:?}, got {refusals:?}"
    );
}
