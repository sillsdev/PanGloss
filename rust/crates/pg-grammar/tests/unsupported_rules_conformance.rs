//! Which pinned conformance grammars use an unsupported rule shape: every listed rule, no other.

use pg_conformance_fixtures::{discover_scoped, ConformanceScope};
use pg_grammar::unsupported_rules::{unsupported_rule_findings, unsupported_shape_ids};
use std::collections::BTreeSet;

/// `(fixture label, grammar.xml rule id, shape id)`; matches `declined-rules.tsv` at pinned commit.
const MUST_FLAG: &[(&str, &str, &str)] = &[
    (
        "machine:edge-cases/alpha-variable-name-collision",
        "prDoubleAlpha",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/class-to-class-voicing-pair-rule",
        "prAgreeBlock",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/deletion-cells-affix",
        "voicing_sta12",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/deletion-cells-affix",
        "voicing_sta13",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/epenthesis-fed-merge",
        "prEpenthesis",
        "insert-many",
    ),
    (
        "machine:edge-cases/iterative-epenthesis-cascade",
        "prTwo",
        "insert-many",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-ltr-left",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-ltr-left_pc",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-ltr-right",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-rtl-left",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-rtl-left_pc",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-rtl-right",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-rtl-right_pc",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_bounded-rtl_ad",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_mixed-plus_ad",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_plain-ltr-right",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-ltr-left",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-ltr-right",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-ltr-right_pc",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-ltr_ad",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-rtl-left",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-rtl-left_pc",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-rtl-right",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/nullable-disagree-bounded-ltr-left",
        "prDoubleAlpha_unbounded-rtl-right_pc",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-partial-segment-focus",
        "prSim",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-rule-deleted-node-shift",
        "prFeat",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prFocus_feeding",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prPair_ctrl",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prReuse_reuse",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSame_alpha",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSelf_edge",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSelf_inter",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSelf_selfov",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSelf_split",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSpirant_alphacont",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSplit_disagree",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prSplit_lenv",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "prTri_tri",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "pr_ltrpair",
        "change-many-overlap",
    ),
    (
        "machine:edge-cases/simultaneous-subrule-genuine-overlap",
        "pr_rtlpair",
        "change-many-overlap",
    ),
    (
        "machine:languages/polysynthetic-stratal-derivation-chain",
        "prMDC1",
        "change-many-overlap",
    ),
    (
        "machine:languages/polysynthetic-stratal-derivation-chain",
        "prMultiSeg",
        "change-many-overlap",
    ),
    (
        "staging:edge-cases/backend-strata-generic",
        "prMDC1",
        "change-many-overlap",
    ),
    (
        "staging:edge-cases/backend-strata-generic",
        "prMultiSeg",
        "change-many-overlap",
    ),
    (
        "staging:edge-cases/intermediate-alpha-target",
        "r2",
        "change-many-overlap",
    ),
    (
        "staging:edge-cases/simultaneous-overlap-expansion",
        "rExpand",
        "change-many-overlap",
    ),
    (
        "staging:edge-cases/unbound-pair-expansion",
        "rExpand",
        "change-many-overlap",
    ),
];

#[test]
fn exactly_the_listed_conformance_rules_are_flagged() {
    let fixtures = discover_scoped(ConformanceScope::All);
    assert!(!fixtures.is_empty());
    let mut flagged = BTreeSet::new();
    for fixture in &fixtures {
        let Ok(grammar) = pg_grammar::load(&fixture.load_grammar_xml()) else {
            continue;
        };
        for finding in unsupported_rule_findings(&grammar) {
            flagged.insert((fixture.label(), finding.rule_id, finding.shape.to_string()));
        }
    }
    let listed: BTreeSet<_> = MUST_FLAG
        .iter()
        .map(|(fixture, rule, shape)| (fixture.to_string(), rule.to_string(), shape.to_string()))
        .collect();
    let missing: Vec<_> = listed.difference(&flagged).collect();
    let extra: Vec<_> = flagged.difference(&listed).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "unsupported rules differ from the list\nmissing (listed, not flagged): {missing:#?}\nextra (flagged, not listed): {extra:#?}"
    );
}

/// `exactly_the_listed_conformance_rules_are_flagged` sees only shapes some fixture uses, and no fixture need use a declined shape.
#[test]
fn every_declined_shape_in_the_pinned_table_has_a_check() {
    let path = pg_conformance_fixtures::suite_root().join("declined-shapes.tsv");
    let table = std::fs::read_to_string(&path).expect("read declined-shapes.tsv");
    let listed: BTreeSet<&str> = table
        .lines()
        .skip(1)
        .filter_map(|line| line.split('\t').next())
        .filter(|id| !id.is_empty())
        .collect();
    assert_eq!(listed, unsupported_shape_ids().collect::<BTreeSet<_>>());
}
