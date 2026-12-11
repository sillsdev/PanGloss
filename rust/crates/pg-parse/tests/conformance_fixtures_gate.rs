//! Replays discovered upstream and staged conformance fixtures against HC-Rust.

use pg_conformance_fixtures::{
    all_staged_fixtures, assert_matches_oracle, discover, divergence_doc_row_violations,
    divergence_docs, graduation_guard_violations, known_divergences_path, pangloss_expectation_for,
    pangloss_expectation_violations, parse_pangloss_expectations, parse_upstream_baseline,
    replay_against_oracle, replay_fixture_runs, require_fixture, rows_for_case, staging_root,
    staging_upstream_violations, suite_reference_defect_rows, ungraded_reference_defect_rows, Root,
    WordsYaml,
};
use pg_parse::Morpher;

/// A reference-defect row PanGloss does not yet answer as intended (ADR 0011): the `case word` key, the exact wrong answer it gives today (the gate's rendering of its analyses), and the issue that fixes it.
type PendingRow = (&'static str, &'static str, &'static str);

/// Known gaps. The gate tolerates a listed row's mismatch only while PanGloss gives exactly the pinned wrong answer, so a regression to a different wrong answer fails, and an entry fails once PanGloss answers the row. The fixing PR removes its entry and, because PanGloss then differs from `words.yaml`, adds the fixture to `known-conformance-divergences.txt`.
// Each `deletion-cells-*` row below is a reading the deletion-cell grammars expect that PanGloss loses until the deletion star (PanGloss#1036, PR #1108) lands: it gave those families 0 missing / 0 extra against fpc 9df380b, bar one `deletion-cells-infix-compound` word at DelReapps 0 that needs a two-segment deletion. The two `metathesis-context-and-middle-restored-optional` rows wait for PanGloss#1102 (restore the PRE+R0 and PRE+R2 readings machine#679 keeps). The `infix-split-root-allomorph-environment` row waits for PanGloss#1141 (a circumfix's merged environment over the whole span). Each row leaves when its issue lands.
const PENDING_REFERENCE_DEFECT_ROWS: &[PendingRow] = &[
    (
        "edge-cases/deletion-cells-affix cÿα",
        "[\"KI_suf11+SUFTT_suf11|cÿα\", \"KI_suf11+SUFT_suf11|cÿα\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix gbb",
        "[\"PA_r1+SUFTA_r1|gbb\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix gbb@del-reapps-three",
        "[\"PA_r1+SUFTA_r1|gbb\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix gbb@del-reapps-two",
        "[\"PA_r1+SUFTA_r1|gbb\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix gfhb",
        "[\"PI_r1+SUFTA_r1|gfhb\", \"PI_r1+SUFTTA_r1|gfhb\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix jmj",
        "[\"APA_r2|jmj\", \"ATPA_r2|jmj\", \"PREAT_r2+PA_r2|jmj\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix pa",
        "[\"PA|pa\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix ro",
        "[\"PAT_r4|ro\", \"PA_r4+SUFT1_r4|ro\", \"PA_r4+SUFT2_r4|ro\", \"PA_r4+SUFT3_r4|ro\", \"PA_r4|ro\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix rqv",
        "[\"PI_r4+SUFT1_r4+SUFT2_r4|rqv\", \"PI_r4+SUFT1_r4+SUFT3_r4|rqv\", \"PI_r4+SUFT1_r4|rqv\", \"PI_r4+SUFT2_r4+SUFT3_r4|rqv\", \"PI_r4+SUFT2_r4|rqv\", \"PI_r4+SUFT3_r4|rqv\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix yþ",
        "[\"PATT_suf11|yþ\", \"PAT_suf11|yþ\", \"PA_suf11+SUFT_suf11|yþ\", \"PA_suf11|yþ\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix zww",
        "[\"PAA_r5+PLA_r5|zww\", \"PAB_r5+PLB_r5|zww\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix ãáä",
        "[\"PAT_bou5+SUFS_bou5|ãáä\", \"PA_bou5+SUFS_bou5|ãáä\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix ãáää",
        "[\"PAT_bou5+SUFSS_bou5|ãáää\", \"PA_bou5+SUFSS_bou5|ãáää\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix èæ",
        "[\"PATTT_bou6|èæ\", \"PATT_bou6|èæ\", \"PAT_bou6|èæ\", \"PA_bou6+SUFT_bou6|èæ\", \"PA_bou6|èæ\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix óöó",
        "[\"APA_pre9|óöó\", \"PRET_pre9+APA_pre9|óöó\", \"TAPA_pre9|óöó\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-affix θζ",
        "[\"PAD_sta13|θζ\", \"PA_sta13|θζ\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-cascade çëéè",
        "[\"ATKI_env4|çëéè\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-compound-three-roots papapa",
        "[\"PA+PAT|pa+?pa+?pa\", \"PA+PAT|pa+?pa+?pa\", \"PA+TPA|pa+?pa+?pa\", \"PA+TPA|pa+?pa+?pa\", \"PA+TPA|pa+?pa+?pa\", \"PA+TPA|pa+?pa+?pa\", \"PA+TPA|pa+?pa+?pa\", \"PA+TPA|pa+?pa+?pa\", \"PAT+PA+TPA|pa+?pa+?pa\", \"PAT+PA+TPA|pa+?pa+?pa\", \"PAT+PA|pa+?pa+?pa\", \"PAT+PA|pa+?pa+?pa\", \"PAT+PA|pa+?pa+?pa\", \"PAT+PA|pa+?pa+?pa\", \"PA|pa+?pa+?pa\", \"PA|pa+?pa+?pa\", \"TPA+PAT+PA|pa+?pa+?pa\", \"TPA+PAT+PA|pa+?pa+?pa\", \"TPA+PA|pa+?pa+?pa\", \"TPA+PA|pa+?pa+?pa\", \"TPA+PA|pa+?pa+?pa\", \"TPA+PA|pa+?pa+?pa\", \"TPA+PA|pa+?pa+?pa\", \"TPA+PA|pa+?pa+?pa\", \"TPA|pa+?pa+?pa\", \"TPA|pa+?pa+?pa\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound jdjd",
        "[\"PAT_c3+PA_c3|jd+?jd\", \"PAT_c3+PA_c3|jd+?jd\", \"PA_c3+TPA_c3|jd+?jd\", \"PA_c3+TPA_c3|jd+?jd\", \"PA_c3|jd+?jd\", \"PA_c3|jd+?jd\", \"TPA_c3+PA_c3|jd+?jd\", \"TPA_c3+PA_c3|jd+?jd\", \"TPA_c3|jd+?jd\", \"TPA_c3|jd+?jd\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound papa",
        "[\"PA+TPA|pa+?pa\", \"PAT+PA|pa+?pa\", \"PA|pa+?pa\", \"TPA+PA|pa+?pa\", \"TPA|pa+?pa\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound snsn",
        "[\"PAT_c4+PA_c4+SUFT_c4|sn+?sn\", \"PAT_c4+PA_c4|sn+?sn\", \"PAT_c4|sn+?sn\", \"PA_c4+PAT_c4|sn+?sn\", \"PA_c4+SUFT_c4|sn+?sn\", \"PA_c4+TPA_c4+SUFT_c4|sn+?sn\", \"PA_c4+TPA_c4|sn+?sn\", \"PA_c4|sn+?sn\", \"TPA_c4+PAT_c4|sn+?sn\", \"TPA_c4+PA_c4+SUFT_c4|sn+?sn\", \"TPA_c4+PA_c4|sn+?sn\", \"TPA_c4+SUFT_c4|sn+?sn\", \"TPA_c4|sn+?sn\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound âxâx",
        "[\"PA_c5+LINKT_c5|âx+?âx\", \"PA_c5+TPA_c5|âx+?âx\", \"PA_c5|âx+?âx\", \"TPA_c5+LINKT_c5+PA_c5|âx+?âx\", \"TPA_c5+PA_c5|âx+?âx\", \"TPA_c5|âx+?âx\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound éåë",
        "[\"PAT_i1+INFU_i1|éåë\", \"PA_i1+INFU_i1|éåë\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound îì",
        "[\"PATT_i2|îì\", \"PAT_i2|îì\", \"PA_i2+INFT_i2|îì\", \"PA_i2|îì\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound îìì",
        "[\"PATA_i2|îìì\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound óõñ",
        "[\"PA_i3+INFU_i3|óõñ\", \"PTA_i3+INFU_i3|óõñ\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound ûöýö",
        "[\"PATA_i4+INFU_i4|ûöýö\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound βεθβ",
        "[\"AKA_i6+INFU_i6|βεθβ\", \"ATKA_i6+INFU_i6|βεθβ\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound λμνι",
        "[\"PTTA_i7+INFU_i7|λμνι\", \"PTTTA_i7+INFU_i7|λμνι\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/deletion-cells-infix-compound οξρξ",
        "[\"BATATA_hap11|οξρξ\", \"BATA_hap11+SUFTA_hap11|οξρξ\", \"BATA_hap11|οξρξ\", \"BA_hap11+SUFTA_hap11|οξρξ\"]",
        "PanGloss#1036",
    ),
    (
        "edge-cases/infix-split-root-allomorph-environment ðíóééïòêòëîì",
        "[]",
        "PanGloss#1141",
    ),
    (
        "edge-cases/metathesis-context-and-middle-restored-optional +asa",
        "[]",
        "PanGloss#1102",
    ),
    (
        "edge-cases/metathesis-context-and-middle-restored-optional asa",
        "[\"R0|asa\"]",
        "PanGloss#1102",
    ),
];

/// Whether the pending list tolerates `got` as the wrong answer of the row `key`.
fn pending_tolerates(pending: &[PendingRow], key: &str, got: &str) -> bool {
    pending.iter().any(|(k, g, _)| *k == key && *g == got)
}

/// Pending entries that no longer earn their place: one naming no graded row (a typo, or a closed row), and one whose row PanGloss now answers as intended.
fn pending_violations(pending: &[PendingRow], graded: &[GradedRow]) -> Vec<String> {
    pending
        .iter()
        .filter_map(|(key, _, _)| match graded.iter().find(|g| g.key == *key) {
            None => Some(format!("{key}: names no graded row")),
            Some(g) if g.answered_as_intended => {
                Some(format!("{key}: PanGloss now answers it as intended"))
            }
            Some(_) => None,
        })
        .collect()
}

/// Lexical entries looked up while analysing `word`, by authored id.
fn looked_up_entries(
    grammar: &std::sync::Arc<pg_grammar_model::model::Grammar>,
    word: &str,
) -> Vec<String> {
    let morpher = Morpher::new(std::sync::Arc::clone(grammar), usize::MAX);
    let (outcome, rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                word,
                &pg_parse::ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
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
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    pg_parse::root_trie::take_identity_refusals();
    pg_rules::rewrite::mut_shape::take_class_identity_nodes();
    assert!(
        grammar.phon_features.is_empty(),
        "the fixture is featureless"
    );
    // The stem after am- is (p|b)?ili: kili has k where the deleted labial would sit.
    let found = looked_up_entries(&grammar, "amili");
    let inserted = pg_rules::rewrite::mut_shape::take_class_identity_nodes();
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
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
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
    let analyzed = rewrite::analysis::analyze(&grammar, rule, &surface, None);
    assert_eq!(analyzed.len(), 1);
    assert!(
        pg_featstruct::flat_unifiable(underlying.node_lanes(2), analyzed[0].node_lanes(2)),
        "unapplication must retain the provisional input as an eligible literal"
    );
    assert_eq!(
        rewrite::synthesis::synthesize(&grammar, rule, &underlying),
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
            rewrite::synthesis::synthesize(grammar, rule, &segment("xmuma")),
            rewrite::analysis::analyze(grammar, rule, &segment("xpuma"), None),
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
                    rewrite::synthesis::synthesize(&grammar, rule, &underlying),
                    vec![surface.clone()]
                );
                let widened = rewrite::analysis::analyze(&grammar, rule, &surface, None);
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
                assert!(rewrite::analysis::analyze(&grammar, rule, &widened[0], None).is_empty());
                assert!(
                    rewrite::analysis::analyze(&grammar, rule, &segment("puma"), None).is_empty()
                );
                let shared = std::sync::Arc::new(grammar);
                let signature = Morpher::new(shared.clone(), usize::MAX)
                    .parse_word("xpuma")
                    .signature();
                grammar = std::sync::Arc::try_unwrap(shared)
                    .unwrap_or_else(|_| panic!("the parser is dropped"));
                assert_eq!(signature, "XMUMA|xpuma");
            }
        }
    }
}

macro_rules! quantified_alpha_fixture {
    ($test:ident, $fixture:literal, $rows:literal) => {
        #[test]
        fn $test() {
            let fixture = require_fixture("edge-cases", $fixture);
            let grammar =
                std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
            let morpher = Morpher::new(grammar.clone(), usize::MAX);
            assert_eq!(
                assert_matches_oracle(&fixture.label(), &fixture.load_words_yaml(), &morpher),
                $rows
            );
        }
    };
}

quantified_alpha_fixture!(
    nullable_disagree_bounded_ltr_left,
    "nullable-disagree-bounded-ltr-left",
    568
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

/// One reference-defect word PanGloss was graded on the row's `intended` answer for, a temporary divergence from hc.dll.
struct GradedRow {
    key: String,
    reference: String,
    answered_as_intended: bool,
    /// What PanGloss gave instead, as the gate renders it, when it did not answer as intended.
    wrong_answer: Option<String>,
}

/// What one replay of every discovered fixture found.
struct GradedRun {
    mismatches: Vec<String>,
    ungraded: Vec<String>,
    stale: Vec<(String, String, &'static str)>,
    graded: Vec<GradedRow>,
}

/// Replays every discovered fixture (or only the one named `category/name`, which skips the stale-expectation check) against `pg_parse::Morpher`, grading each word a `reference_defects` row names on its `intended` answer (ADR 0011); pathological/crash-pinning fixtures are skipped since a crash fixture has no signature to diff against.
#[allow(clippy::print_stderr)]
fn run_gate(
    reference_defects: &[pg_conformance_fixtures::ReferenceDefectRow],
    pending: &[PendingRow],
    only: Option<&str>,
) -> GradedRun {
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
    let mut answered = vec![false; reference_defects.len()];
    let mut wrong_answer: Vec<Option<String>> = vec![None; reference_defects.len()];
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
        let case_rows = if f.root == Root::Machine {
            replayed_cases.insert(fixture_id.clone());
            rows_for_case(reference_defects, &fixture_id)
        } else {
            Vec::new()
        };
        for run in replay_fixture_runs(f, &words_yaml, &case_rows) {
            if !run.is_base {
                total_variant_runs += 1;
            }
            let row_index = |word: &str| {
                reference_defects.iter().position(|r| {
                    r.case == fixture_id && r.word == word && r.variant == run.variant
                })
            };
            for word in &run.replay.graded {
                let i = row_index(word).expect("a graded word has a row");
                graded[i] = true;
                answered[i] = true;
            }
            for mismatch in &run.replay.mismatches {
                if run.replay.graded.contains(&mismatch.word) {
                    // Graded on `intended`: a mismatch is PanGloss giving something else, unless the row is listed as a known gap.
                    let i = row_index(&mismatch.word).expect("a graded word has a row");
                    answered[i] = false;
                    wrong_answer[i] = Some(mismatch.got.clone());
                    if pending_tolerates(pending, &reference_defects[i].key(), &mismatch.got) {
                        continue;
                    }
                } else if let Some(i) =
                    pangloss_expectation_for(&expectations, f.root, &fixture_id, mismatch)
                {
                    used[i] = true;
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
    let graded = reference_defects
        .iter()
        .enumerate()
        .filter(|(i, _)| graded[*i])
        .map(|(i, r)| GradedRow {
            key: r.key(),
            reference: r.reference.clone(),
            answered_as_intended: answered[i],
            wrong_answer: wrong_answer[i].clone(),
        })
        .collect();
    GradedRun {
        mismatches,
        ungraded,
        stale,
        graded,
    }
}

/// Prints each word PanGloss was graded on `intended` for, so a row that closes upstream shows up in a bump's output next to the divergence entry that names it.
#[allow(clippy::print_stderr)]
fn report_graded_rows(run: &GradedRun) {
    eprintln!(
        "conformance_fixtures_gate: {} reference-defect rows graded on `intended` (temporary divergences from hc.dll; delete the divergence record when its row closes), {} answered as intended:",
        run.graded.len(),
        run.graded.iter().filter(|g| g.answered_as_intended).count()
    );
    for g in &run.graded {
        eprintln!(
            "  graded on intended: {} ({}){}",
            g.key,
            g.reference,
            if g.answered_as_intended {
                ""
            } else {
                "  NOT answered as intended"
            }
        );
    }
}

/// Every discovered fixture's `words.yaml` replayed against `pg_parse::Morpher`, with each word a suite `reference-defect` row names graded on that row's `intended` answer (ADR 0011).
#[test]
fn all_discovered_fixtures_match_oracle() {
    let reference_defects =
        suite_reference_defect_rows().unwrap_or_else(|e| panic!("suite status.yaml: {e}"));
    let run = run_gate(&reference_defects, PENDING_REFERENCE_DEFECT_ROWS, None);
    report_graded_rows(&run);
    assert!(
        run.mismatches.is_empty(),
        "{} conformance mismatches across the complete replay:\n{}",
        run.mismatches.len(),
        run.mismatches.join("\n")
    );
    let pending = pending_violations(PENDING_REFERENCE_DEFECT_ROWS, &run.graded);
    assert!(
        pending.is_empty(),
        "PENDING_REFERENCE_DEFECT_ROWS entries to delete: {pending:?}"
    );
    assert!(
        run.ungraded.is_empty(),
        "status.yaml reference-defect rows no replayed word was graded on (the word is not in the fixture's base words, or is skipped or guess-only): {:?}",
        run.ungraded
    );
    assert!(
        run.stale.is_empty(),
        "pangloss_expectations entries in {} that no longer apply: {:?}",
        known_divergences_path().display(),
        run.stale
    );
}

/// Every reference-defect row is a temporary divergence from hc.dll that a `docs/divergences/` entry records (`Reference-defect rows:` line), and no entry keeps naming a case whose row closed.
#[test]
fn every_reference_defect_row_has_a_divergence_record_and_no_closed_row_keeps_one() {
    let rows = suite_reference_defect_rows().unwrap_or_else(|e| panic!("suite status.yaml: {e}"));
    let violations = divergence_doc_row_violations(
        &rows,
        &PENDING_REFERENCE_DEFECT_ROWS
            .iter()
            .map(|(key, _, _)| *key)
            .collect::<Vec<_>>(),
        &divergence_docs(),
    );
    assert!(violations.is_empty(), "{violations:#?}");
}

/// The C# driver grades the adapter on `words.yaml` and cannot read `intended`, so every non-pending reference-defect row's case (PanGloss differs from words.yaml there) must be a fixture ID in `known-conformance-divergences.txt`; a pending row's fix adds it.
#[test]
fn every_answered_reference_defect_case_is_a_known_conformance_divergence() {
    let path = known_divergences_path().with_file_name("known-conformance-divergences.txt");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: read: {e}", path.display()));
    let ids: std::collections::BTreeSet<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let missing: std::collections::BTreeSet<String> = suite_reference_defect_rows()
        .unwrap_or_else(|e| panic!("suite status.yaml: {e}"))
        .into_iter()
        .filter(|r| {
            !PENDING_REFERENCE_DEFECT_ROWS
                .iter()
                .any(|(key, _, _)| *key == r.key())
        })
        .filter(|r| !ids.contains(r.case.as_str()))
        .map(|r| r.case)
        .collect();
    assert!(
        missing.is_empty(),
        "reference-defect cases PanGloss answers as intended but the C# driver would fail on words.yaml; add them to {}: {missing:?}",
        path.display()
    );
}

/// A row whose intended answer PanGloss does not give fails the gate: for a pinned word PanGloss answers exactly as the reference does, an intended answer of `R0|zz` or of `no parse` is a mismatch, graded on the row and never left ungraded.
#[test]
fn a_reference_defect_row_pangloss_does_not_answer_as_intended_fails_the_gate() {
    let fixture = discover()
        .into_iter()
        .find(|f| f.root == Root::Machine && f.load_words_yaml().skip_in_generic_replay().is_none())
        .expect("a pinned fixture to grade");
    let word = first_word(&fixture);
    let case = format!("{}/{}", fixture.category, fixture.name);
    for intended in ["R0|zz", "no parse"] {
        let rows = [pg_conformance_fixtures::ReferenceDefectRow {
            variant: None,
            case: case.clone(),
            word: word.clone(),
            reference: "sillsdev/machine#0".to_string(),
            intended: intended.to_string(),
        }];
        let run = run_gate(&rows, &[], Some(&case));
        assert!(run.ungraded.is_empty(), "{:?}", run.ungraded);
        assert_eq!(run.mismatches.len(), 1, "{intended}: {:?}", run.mismatches);
        assert!(
            run.mismatches[0].contains("`intended`"),
            "{}",
            run.mismatches[0]
        );
        assert!(!run.graded[0].answered_as_intended);
    }
}

fn graded_row(key: &str, answered: bool) -> GradedRow {
    GradedRow {
        key: key.to_string(),
        reference: "sillsdev/machine#0".to_string(),
        answered_as_intended: answered,
        wrong_answer: (!answered).then(|| "[]".to_string()),
    }
}

/// The pending list tolerates exactly the pinned wrong answer, flags an entry PanGloss now answers, and flags a typo.
#[test]
fn the_pending_list_tolerates_only_the_pinned_wrong_answer_and_flags_stale_entries() {
    let pending: &[PendingRow] = &[("c/x w", "[]", "PanGloss#0")];
    assert!(pending_tolerates(pending, "c/x w", "[]"));
    assert!(
        !pending_tolerates(pending, "c/x w", "[\"R0|zz\"]"),
        "a different wrong answer is a regression"
    );
    assert!(!pending_tolerates(pending, "c/x other", "[]"));
    let unanswered = [graded_row("c/x w", false)];
    assert!(pending_violations(pending, &unanswered).is_empty());
    let answered = [graded_row("c/x w", true)];
    assert_eq!(pending_violations(pending, &answered).len(), 1);
    let typo: &[PendingRow] = &[("c/x ww", "[]", "PanGloss#0")];
    assert_eq!(
        pending_violations(typo, &unanswered).len(),
        1,
        "a typo excuses nothing"
    );
}

/// A pending row whose wrong answer drifted fails the gate: the mismatch is no longer tolerated.
#[test]
fn a_pending_row_that_gives_a_different_wrong_answer_fails_the_gate() {
    let fixture = discover()
        .into_iter()
        .find(|f| f.root == Root::Machine && f.load_words_yaml().skip_in_generic_replay().is_none())
        .expect("a pinned fixture to grade");
    let word = first_word(&fixture);
    let case = format!("{}/{}", fixture.category, fixture.name);
    let rows = [pg_conformance_fixtures::ReferenceDefectRow {
        variant: None,
        case: case.clone(),
        word: word.clone(),
        reference: "sillsdev/machine#0".to_string(),
        intended: "R0|zz".to_string(),
    }];
    let key: &'static str = Box::leak(format!("{case} {word}").into_boxed_str());
    let wrong = run_gate(&rows, &[], Some(&case));
    assert_eq!(wrong.mismatches.len(), 1);
    let got = wrong.graded[0].wrong_answer.clone().unwrap();
    let got: &'static str = Box::leak(got.into_boxed_str());
    let tolerated = run_gate(&rows, &[(key, got, "PanGloss#0")], Some(&case));
    assert!(
        tolerated.mismatches.is_empty(),
        "{:?}",
        tolerated.mismatches
    );
    let drifted = run_gate(&rows, &[(key, "[\"other\"]", "PanGloss#0")], Some(&case));
    assert_eq!(drifted.mismatches.len(), 1);
}

/// A row whose word no replayed base run holds is reported ungraded rather than passing without a comparison.
#[test]
fn a_reference_defect_row_for_a_word_the_fixture_does_not_hold_is_ungraded() {
    let fixture = discover()
        .into_iter()
        .find(|f| f.root == Root::Machine && f.load_words_yaml().skip_in_generic_replay().is_none())
        .expect("a pinned fixture to grade");
    let case = format!("{}/{}", fixture.category, fixture.name);
    let rows = [pg_conformance_fixtures::ReferenceDefectRow {
        variant: None,
        case: case.clone(),
        word: "no-such-word".to_string(),
        reference: "sillsdev/machine#0".to_string(),
        intended: "no parse".to_string(),
    }];
    let run = run_gate(&rows, &[], Some(&case));
    assert_eq!(run.ungraded, vec![format!("{case} no-such-word")]);
    assert!(run.graded.is_empty());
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

/// Right to left, a boundary between the middle context node and the later switch stays out of the later switch's group: `sp+t` under `s p t -> t p s` swaps to `tp+s` (sillsdev/machine#649, #769); in the cell `rtlmiddle` (a, p, s, t spelled h, j, k, l) `ljk` and `lj+k` parse and `jlk` and `j+lk` do not.
#[test]
fn a_right_to_left_boundary_after_the_middle_node_stays_out_of_the_later_switch_group() {
    let f = require_fixture("edge-cases", "metathesis-boundary-null-prefix");
    let grammar = std::sync::Arc::new(f.load_grammar());
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let yaml = "language: X\nwords:\n  - word: ljk\n    parses:\n      - signature: R0_rtlmiddle+PRE_rtlmiddle|lj+?k\n        rules: [PRE_rtlmiddle, pr1_rtlmiddle]\n  - word: lj+k\n    parses:\n      - signature: R0_rtlmiddle+PRE_rtlmiddle|lj+?k\n        rules: [PRE_rtlmiddle, pr1_rtlmiddle]\n  - word: jlk\n    expect_fail: true\n  - word: j+lk\n    expect_fail: true\n";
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

    let g = std::sync::Arc::new(pg_grammar::load(&austronesian.load_grammar_xml()).unwrap());
    let morpher = Morpher::new(g.clone(), usize::MAX);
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

    let g2 = std::sync::Arc::new(pg_grammar::load(&truncate.load_grammar_xml()).unwrap());
    let morpher2 = Morpher::new(g2.clone(), usize::MAX);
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
    let g = std::sync::Arc::new(
        require_fixture("edge-cases", "generated-full-intermediate").load_grammar(),
    );
    let m = Morpher::new(g.clone(), 10_000_000);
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
        let g = std::sync::Arc::new(require_fixture("edge-cases", name).load_grammar());
        let m = Morpher::new(g.clone(), 10_000_000);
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
    let grammar = std::sync::Arc::new(fixture.load_grammar_with_settings(&words.morpher));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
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
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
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
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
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
