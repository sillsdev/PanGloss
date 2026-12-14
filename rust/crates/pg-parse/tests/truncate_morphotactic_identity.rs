//! Pins complete morph and rule order for the truncation derivations documented in #506/#480.

use pg_conformance_fixtures::require_fixture;
use pg_grammar_model::model::{AllomorphOwner, Grammar, MorphRuleDef};
use pg_parse::{result_multiset, Morpher, ParseOptions};
use pg_rules::{
    trace::{TraceHandle, TraceType, TreeTraceSink},
    word::{MorphStatus, Word},
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ExpectedRow {
    surface: &'static str,
    morph_ids: Vec<&'static str>,
    applications: Vec<&'static str>,
}

type OccurrenceIdentity = (String, String);
type TraceIdentity = (Vec<OccurrenceIdentity>, Vec<Option<String>>);

fn morph_name(grammar: &Grammar, id: u32) -> String {
    grammar.morphemes[id as usize]
        .morph_id
        .clone()
        .unwrap_or_else(|| grammar.morphemes[id as usize].xml_key.clone())
}

fn occurrence_identity(
    grammar: &Grammar,
    allomorph_id: u32,
    morpheme_id: u32,
) -> OccurrenceIdentity {
    let name = morph_name(grammar, morpheme_id);
    let owner = grammar.allomorph_owners[allomorph_id as usize];
    let label = match owner {
        AllomorphOwner::Root(_, index) => format!("{name}:root:{index}"),
        AllomorphOwner::Affix(_, index) => format!("{name}:affix:{index}"),
    };
    (label, name)
}

fn rule_name(grammar: &Grammar, id: pg_grammar_model::model::MRuleId) -> String {
    let MorphRuleDef::AffixProcess(rule) = &grammar.mrules[id.0 as usize] else {
        panic!("expected an affix-process rule for {:?}", id);
    };
    morph_name(grammar, rule.morpheme.0)
}

fn expected_occurrences(morph_ids: &[&str]) -> Vec<OccurrenceIdentity> {
    morph_ids
        .iter()
        .map(|name| {
            let owner = if name.starts_with("ROOT") {
                "root"
            } else {
                "affix"
            };
            (format!("{name}:{owner}:0"), (*name).to_string())
        })
        .collect()
}

fn expected_signatures(rows: &[ExpectedRow]) -> Vec<String> {
    let mut signatures: Vec<_> = rows
        .iter()
        .map(|row| format!("{}|{}", row.morph_ids.join("+"), row.surface))
        .collect();
    signatures.sort();
    signatures
}

type OwnerOccurrence = (u32, &'static str);

fn owner_occurrence_rows(
    grammar: &std::sync::Arc<Grammar>,
    surface: &str,
) -> Vec<Vec<OwnerOccurrence>> {
    let outcome = Morpher::new(std::sync::Arc::clone(grammar), usize::MAX).parse_word(surface);
    assert!(!outcome.capped, "{surface}: parse must finish uncapped");
    assert!(!outcome.invalid_shape, "{surface}: input must segment");

    let mut rows: Vec<_> = outcome
        .structured
        .iter()
        .map(|analysis| {
            analysis
                .morph_occurrences
                .iter()
                .map(|occurrence| {
                    let owner = grammar.allomorph_owners[occurrence.allomorph_id as usize];
                    let owner_kind = match owner {
                        AllomorphOwner::Root(..) => "root",
                        AllomorphOwner::Affix(..) => "affix",
                    };
                    (occurrence.allomorph_id, owner_kind)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    rows.sort();
    rows
}

fn collect_successful_words(sink: &TreeTraceSink, handle: TraceHandle, out: &mut Vec<Word>) {
    let node = sink.node(handle);
    if node.type_ == TraceType::Successful {
        out.push(
            node.output
                .unwrap_or_else(|| panic!("Successful trace node has no output Word")),
        );
    }
    for child in node.children {
        collect_successful_words(sink, child, out);
    }
}

fn trace_identity(grammar: &Grammar, word: &Word) -> TraceIdentity {
    let mut morphs = word.morphs.clone();
    morphs.sort_by_key(|morph| morph.order);
    let occurrences = morphs
        .iter()
        .map(|morph| occurrence_identity(grammar, morph.allomorph.0, morph.morpheme.0))
        .collect();
    // Reverse surface-inward unapplication to compare forward application order.
    let applications = word
        .trail
        .slots_rev()
        .map(|(rule, _)| rule.map(|id| rule_name(grammar, id)))
        .collect();
    (occurrences, applications)
}

fn assert_identity_rows(grammar: &std::sync::Arc<Grammar>, word: &str, rows: &[ExpectedRow]) {
    assert!(
        rows.iter().all(|row| row.surface == word),
        "expected rows must belong to {word}"
    );
    let morpher = Morpher::new(std::sync::Arc::clone(grammar), usize::MAX);
    let sink = TreeTraceSink::new();
    let outcome = morpher
        .parse_word_run(
            word,
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert!(!outcome.capped, "{word}: parse must finish uncapped");
    assert!(!outcome.invalid_shape, "{word}: input must segment");

    let got_signatures = result_multiset(&outcome.analyses);
    let want_signatures = expected_signatures(rows);

    let mut got_morph_orders: Vec<_> = outcome
        .structured
        .iter()
        .map(|analysis| {
            analysis
                .morpheme_ids
                .iter()
                .map(|&id| morph_name(grammar, id))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut want_morph_orders: Vec<_> = rows
        .iter()
        .map(|row| {
            row.morph_ids
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>()
        })
        .collect();
    got_morph_orders.sort();
    want_morph_orders.sort();

    let mut got_occurrences: Vec<_> = outcome
        .structured
        .iter()
        .map(|analysis| {
            analysis
                .morph_occurrences
                .iter()
                .map(|occurrence| {
                    occurrence_identity(grammar, occurrence.allomorph_id, occurrence.morpheme_id)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let mut want_occurrences: Vec<_> = rows
        .iter()
        .map(|row| expected_occurrences(&row.morph_ids))
        .collect();
    got_occurrences.sort();
    want_occurrences.sort();

    let root = sink.root().expect("traced parse must have a root");
    let mut successful_words = Vec::new();
    collect_successful_words(&sink, root, &mut successful_words);
    let mut got_trace_rows: Vec<_> = successful_words
        .iter()
        .map(|success| trace_identity(grammar, success))
        .collect();
    let mut want_trace_rows: Vec<_> = rows
        .iter()
        .map(|row| {
            (
                expected_occurrences(&row.morph_ids),
                row.applications
                    .iter()
                    .map(|name| Some((*name).to_string()))
                    .collect(),
            )
        })
        .collect();
    got_trace_rows.sort();
    want_trace_rows.sort();
    assert_eq!(
        (
            got_signatures,
            got_morph_orders,
            got_occurrences,
            got_trace_rows
        ),
        (
            want_signatures,
            want_morph_orders,
            want_occurrences,
            want_trace_rows
        ),
        "{word}: full parse identities and trace application order must match the independent rows"
    );
}

fn root_right_boundary_grammar() -> Grammar {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let xml = fixture.load_grammar_xml();
    let root_shape = "<PhoneticShape>qmo</PhoneticShape>";
    assert_eq!(
        xml.matches(root_shape).count(),
        1,
        "the right-boundary discriminator must alter exactly the explicit-ID ROOT allomorph"
    );
    let root_with_required_right_boundary = format!(
        "{root_shape}\n                <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition=\"true\"><PhoneticSequence /></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>"
    );
    let boundary_xml = xml.replacen(root_shape, &root_with_required_right_boundary, 1);
    pg_grammar::load(&boundary_xml)
        .unwrap_or_else(|error| panic!("right-boundary grammar failed to load: {error}"))
}

#[test]
fn pinned_identity_cell_has_two_m_and_five_om_derivations() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let morpher = Morpher::new(grammar.clone(), usize::MAX);

    let qmo = morpher.parse_word("qmo");
    assert!(!qmo.invalid_shape && !qmo.capped);
    assert_eq!(result_multiset(&qmo.analyses), ["ROOT_identity|qmo"]);
    let qmq = morpher.parse_word("qmq");
    assert!(!qmq.invalid_shape && !qmq.capped);
    assert_eq!(result_multiset(&qmq.analyses), ["ROOT33_identity|qmq"]);

    let m = morpher.parse_word("m");
    assert!(!m.invalid_shape && !m.capped);
    assert_eq!(
        result_multiset(&m.analyses),
        [
            "ROOT_identity+A_identity+B_identity|m",
            "ROOT_identity+B_identity+A_identity|m"
        ]
    );
    let m_owners = owner_occurrence_rows(&grammar, "m");

    let om = morpher.parse_word("om");
    assert!(!om.invalid_shape && !om.capped);
    assert_eq!(
        result_multiset(&om.analyses),
        [
            "C_identity+B_identity+ROOT_identity+A_identity|om",
            "C_identity+ROOT_identity+A_identity|om",
            "ROOT_identity+A_identity+C_identity+B_identity|om",
            "ROOT_identity+B_identity+C_identity+A_identity|om",
            "ROOT_identity+C_identity+A_identity|om"
        ]
    );
    let om_owners = owner_occurrence_rows(&grammar, "om");
    assert_eq!(
        (m_owners, om_owners),
        (
            vec![
                vec![(15, "root"), (7, "affix"), (8, "affix")],
                vec![(15, "root"), (8, "affix"), (7, "affix")],
            ],
            vec![
                vec![(9, "affix"), (8, "affix"), (15, "root"), (7, "affix")],
                vec![(9, "affix"), (15, "root"), (7, "affix")],
                vec![(15, "root"), (7, "affix"), (9, "affix"), (8, "affix")],
                vec![(15, "root"), (8, "affix"), (9, "affix"), (7, "affix")],
                vec![(15, "root"), (9, "affix"), (7, "affix")],
            ],
        ),
        "pinned identity cell: complete m/om allomorph-owner occurrence rows must match"
    );

    let impossible = morpher.parse_word("nmo");
    assert!(!impossible.capped);
    assert!(
        impossible.analyses.is_empty(),
        "nmo is not derivable from the identity cell's roots"
    );
}

#[test]
fn explicit_id_companion_matches_full_a_morph_and_application_rows() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());

    let a = [
        ExpectedRow {
            surface: "m",
            morph_ids: vec!["ROOT_identity", "A_identity", "B_identity"],
            applications: vec!["A_identity", "B_identity"],
        },
        ExpectedRow {
            surface: "m",
            morph_ids: vec!["ROOT_identity", "B_identity", "A_identity"],
            applications: vec!["B_identity", "A_identity"],
        },
    ];
    assert_identity_rows(&grammar, "m", &a);
}

#[test]
fn explicit_id_companion_matches_full_ga_morph_and_application_rows() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let ga = [
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["ROOT_identity", "A_identity", "C_identity", "B_identity"],
            applications: vec!["A_identity", "B_identity", "C_identity"],
        },
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["ROOT_identity", "B_identity", "C_identity", "A_identity"],
            applications: vec!["B_identity", "A_identity", "C_identity"],
        },
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["C_identity", "B_identity", "ROOT_identity", "A_identity"],
            applications: vec!["B_identity", "C_identity", "A_identity"],
        },
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["ROOT_identity", "C_identity", "A_identity"],
            applications: vec!["A_identity", "C_identity"],
        },
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["C_identity", "ROOT_identity", "A_identity"],
            applications: vec!["C_identity", "A_identity"],
        },
    ];
    assert_identity_rows(&grammar, "om", &ga);
}

#[test]
fn root_right_boundary_preserves_only_combined_csharp_truncation_rows() {
    let grammar = std::sync::Arc::new(root_right_boundary_grammar());
    let sa = [ExpectedRow {
        surface: "qm",
        morph_ids: vec!["ROOT_identity", "A_identity"],
        applications: vec!["A_identity"],
    }];
    let sag = [ExpectedRow {
        surface: "qmo",
        morph_ids: vec!["ROOT_identity"],
        applications: vec![],
    }];
    let sas = [ExpectedRow {
        surface: "qmq",
        morph_ids: vec!["ROOT33_identity"],
        applications: vec![],
    }];
    let a = [
        ExpectedRow {
            surface: "m",
            morph_ids: vec!["ROOT_identity", "A_identity", "B_identity"],
            applications: vec!["A_identity", "B_identity"],
        },
        ExpectedRow {
            surface: "m",
            morph_ids: vec!["ROOT_identity", "B_identity", "A_identity"],
            applications: vec!["B_identity", "A_identity"],
        },
    ];
    let ga = [
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["C_identity", "B_identity", "ROOT_identity", "A_identity"],
            applications: vec!["B_identity", "C_identity", "A_identity"],
        },
        ExpectedRow {
            surface: "om",
            morph_ids: vec!["C_identity", "ROOT_identity", "A_identity"],
            applications: vec!["C_identity", "A_identity"],
        },
    ];

    assert_identity_rows(&grammar, "qm", &sa);
    assert_identity_rows(&grammar, "qmo", &sag);
    assert_identity_rows(&grammar, "qmq", &sas);
    assert_identity_rows(&grammar, "m", &a);
    assert_identity_rows(&grammar, "om", &ga);
    assert_identity_rows(&grammar, "nmo", &[]);
}

#[test]
fn explicit_id_copy_u_matches_all_gau_and_au_rows_and_controls() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let gau = [
        ExpectedRow {
            surface: "gau",
            morph_ids: vec![
                "ROOT_copy-u",
                "A_copy-u",
                "C_copy-u",
                "B_copy-u",
                "U_copy-u",
            ],
            applications: vec!["A_copy-u", "B_copy-u", "C_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec![
                "ROOT_copy-u",
                "B_copy-u",
                "C_copy-u",
                "A_copy-u",
                "U_copy-u",
            ],
            applications: vec!["B_copy-u", "A_copy-u", "C_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec![
                "B_copy-u",
                "A_copy-u",
                "C_copy-u",
                "ROOT_copy-u",
                "U_copy-u",
            ],
            applications: vec!["B_copy-u", "C_copy-u", "A_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec![
                "C_copy-u",
                "B_copy-u",
                "ROOT_copy-u",
                "A_copy-u",
                "U_copy-u",
            ],
            applications: vec!["A_copy-u", "B_copy-u", "U_copy-u", "C_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec![
                "C_copy-u",
                "A_copy-u",
                "ROOT_copy-u",
                "B_copy-u",
                "U_copy-u",
            ],
            applications: vec!["B_copy-u", "A_copy-u", "U_copy-u", "C_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec![
                "ROOT_copy-u",
                "U_copy-u",
                "C_copy-u",
                "A_copy-u",
                "B_copy-u",
            ],
            applications: vec!["A_copy-u", "U_copy-u", "B_copy-u", "C_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec!["ROOT_copy-u", "C_copy-u", "A_copy-u", "U_copy-u"],
            applications: vec!["A_copy-u", "C_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec!["C_copy-u", "A_copy-u", "ROOT_copy-u", "U_copy-u"],
            applications: vec!["C_copy-u", "A_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "gau",
            morph_ids: vec!["ROOT_copy-u", "C_copy-u", "A_copy-u", "U_copy-u"],
            applications: vec!["A_copy-u", "U_copy-u", "C_copy-u"],
        },
    ];
    assert_identity_rows(&grammar, "gau", &gau);

    let au = [
        ExpectedRow {
            surface: "au",
            morph_ids: vec!["B_copy-u", "ROOT_copy-u", "A_copy-u", "U_copy-u"],
            applications: vec!["A_copy-u", "B_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "au",
            morph_ids: vec!["A_copy-u", "ROOT_copy-u", "B_copy-u", "U_copy-u"],
            applications: vec!["B_copy-u", "A_copy-u", "U_copy-u"],
        },
        ExpectedRow {
            surface: "au",
            morph_ids: vec!["ROOT_copy-u", "A_copy-u", "U_copy-u", "B_copy-u"],
            applications: vec!["A_copy-u", "U_copy-u", "B_copy-u"],
        },
    ];
    assert_identity_rows(&grammar, "au", &au);

    let sagu = [ExpectedRow {
        surface: "sagu",
        morph_ids: vec!["ROOT_copy-u", "U_copy-u"],
        applications: vec!["U_copy-u"],
    }];
    assert_identity_rows(&grammar, "sagu", &sagu);
    let bau = Morpher::new(grammar.clone(), usize::MAX).parse_word("bau");
    assert!(!bau.capped && !bau.invalid_shape);
    assert!(bau.analyses.is_empty(), "bau is an impossible control");
}

#[test]
fn explicit_id_companion_has_positive_and_impossible_controls() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let sag = morpher.parse_word("qmo");
    assert_eq!(result_multiset(&sag.analyses), ["ROOT_identity|qmo"]);
    let sas = morpher.parse_word("qmq");
    assert_eq!(result_multiset(&sas.analyses), ["ROOT33_identity|qmq"]);
    let impossible = morpher.parse_word("nmo");
    assert!(
        impossible.analyses.is_empty(),
        "the impossible control has no analysis"
    );
}

#[test]
fn explicit_id_subsumed_first_matches_full_ag_identity() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let ag = [
        ExpectedRow {
            surface: "dh",
            morph_ids: vec!["ROOTAG_subsumption"],
            applications: vec![],
        },
        ExpectedRow {
            surface: "dh",
            morph_ids: vec!["ROOTAG_subsumption", "X_subsumption", "B_subsumption"],
            applications: vec!["X_subsumption", "B_subsumption"],
        },
    ];
    assert_identity_rows(&grammar, "dh", &ag);
}

#[test]
fn explicit_id_subsumed_child_matches_full_gag_identity() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let gag = [
        ExpectedRow {
            surface: "hdh",
            morph_ids: vec!["X_subsumption", "C_subsumption", "ROOTAG_subsumption"],
            applications: vec!["X_subsumption", "C_subsumption"],
        },
        ExpectedRow {
            surface: "hdh",
            morph_ids: vec![
                "X_subsumption",
                "C_subsumption",
                "ROOTAG_subsumption",
                "B_subsumption",
            ],
            applications: vec!["X_subsumption", "B_subsumption", "C_subsumption"],
        },
        ExpectedRow {
            surface: "hdh",
            morph_ids: vec![
                "X_subsumption",
                "C_subsumption",
                "ROOTAG_subsumption",
                "B_subsumption",
            ],
            applications: vec!["C_subsumption", "X_subsumption", "B_subsumption"],
        },
        ExpectedRow {
            surface: "hdh",
            morph_ids: vec!["C_subsumption", "ROOTAG_subsumption"],
            applications: vec!["C_subsumption"],
        },
    ];
    assert_identity_rows(&grammar, "hdh", &gag);
}

#[test]
fn explicit_id_subsumption_companion_has_positive_and_impossible_controls() {
    let fixture = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let grammar = std::sync::Arc::new(fixture.load_grammar());
    let sag = [ExpectedRow {
        surface: "kdh",
        morph_ids: vec!["X_subsumption", "ROOTAG_subsumption"],
        applications: vec!["X_subsumption"],
    }];
    assert_identity_rows(&grammar, "kdh", &sag);

    let impossible = Morpher::new(grammar.clone(), usize::MAX).parse_word("fdh");
    assert!(
        impossible.analyses.is_empty(),
        "the impossible control has no analysis"
    );
}

fn successful_word_for_applications(
    grammar: &std::sync::Arc<Grammar>,
    surface: &str,
    applications: &[&str],
) -> Word {
    let morpher = Morpher::new(std::sync::Arc::clone(grammar), usize::MAX);
    let sink = TreeTraceSink::new();
    let _ = morpher
        .parse_word_run(
            surface,
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    let root = sink.root().expect("traced parse must have a root");
    let mut words = Vec::new();
    collect_successful_words(&sink, root, &mut words);
    let wanted: Vec<_> = applications
        .iter()
        .map(|name| Some((*name).to_string()))
        .collect();
    let matches: Vec<_> = words
        .into_iter()
        .filter(|word| trace_identity(grammar, word).1 == wanted)
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "{surface}: expected one traced word for {applications:?}"
    );
    matches.into_iter().next().expect("one matching trace word")
}

fn assert_morph_anchor(grammar: &Grammar, word: &Word, id: &str, status: MorphStatus, order: u32) {
    let records: Vec<_> = word
        .morphs
        .iter()
        .filter(|record| morph_name(grammar, record.morpheme.0) == id)
        .collect();
    assert_eq!(
        records.len(),
        1,
        "{id}: expected one record, got {records:?}"
    );
    assert_eq!(
        records[0].status, status,
        "{id}: unexpected annotation state"
    );
    assert_eq!(records[0].order, order, "{id}: unexpected node anchor");
}

#[test]
fn trace_paths_cover_floating_and_both_subsumption_states() {
    let truncation = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let truncation_grammar = std::sync::Arc::new(truncation.load_grammar());
    let floating =
        successful_word_for_applications(&truncation_grammar, "m", &["A_identity", "B_identity"]);
    assert_morph_anchor(
        &truncation_grammar,
        &floating,
        "A_identity",
        MorphStatus::Real,
        0,
    );
    assert_morph_anchor(
        &truncation_grammar,
        &floating,
        "B_identity",
        MorphStatus::SubsumedFirst,
        0,
    );
    let reverse =
        successful_word_for_applications(&truncation_grammar, "m", &["B_identity", "A_identity"]);
    assert_morph_anchor(
        &truncation_grammar,
        &reverse,
        "B_identity",
        MorphStatus::Floating,
        0,
    );
    assert_morph_anchor(
        &truncation_grammar,
        &reverse,
        "A_identity",
        MorphStatus::SubsumedFirst,
        0,
    );
    let resolved = successful_word_for_applications(
        &truncation_grammar,
        "om",
        &["A_identity", "B_identity", "C_identity"],
    );
    assert_morph_anchor(
        &truncation_grammar,
        &resolved,
        "A_identity",
        MorphStatus::SubsumedChild,
        0,
    );
    assert_morph_anchor(
        &truncation_grammar,
        &resolved,
        "B_identity",
        MorphStatus::Real,
        1,
    );
    assert_morph_anchor(
        &truncation_grammar,
        &resolved,
        "ROOT_identity",
        MorphStatus::SubsumedChild,
        0,
    );
    assert_morph_anchor(
        &truncation_grammar,
        &resolved,
        "C_identity",
        MorphStatus::Real,
        0,
    );

    let subsumption = require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let subsumption_grammar = std::sync::Arc::new(subsumption.load_grammar());
    let first = successful_word_for_applications(
        &subsumption_grammar,
        "dh",
        &["X_subsumption", "B_subsumption"],
    );
    assert_morph_anchor(
        &subsumption_grammar,
        &first,
        "X_subsumption",
        MorphStatus::Floating,
        0,
    );
    let child = successful_word_for_applications(
        &subsumption_grammar,
        "hdh",
        &["X_subsumption", "C_subsumption"],
    );
    assert_morph_anchor(
        &subsumption_grammar,
        &child,
        "X_subsumption",
        MorphStatus::SubsumedChild,
        0,
    );
}
