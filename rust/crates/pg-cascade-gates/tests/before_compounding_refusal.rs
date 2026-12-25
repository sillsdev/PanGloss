//! Edge-only before-compounding grammars build through `P_{<=2} · T_nh · S_{<=2}`; interior non-head affixes stay refused (#1658).

use pg_cascade::BuildMeter;
use pg_foma::cascade_intersect::{build_cascade, check_all};

const GRAMMAR: &str =
    include_str!("../../pg-parse/tests/data/compound-affixed-nonhead/grammar.xml");

const INFIX_RULE: &str = r#"<MorphologicalRule id="rInfix" requiredPartsOfSpeech="posN"><Name>rInfix</Name><MorphologicalSubrules><MorphologicalSubrule id="s_rInfix"><MorphologicalInput><PhoneticSequence id="st_a"><SimpleContext naturalClass="ncAny" /></PhoneticSequence><PhoneticSequence id="st_b"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="st_a" /><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments><CopyFromInput index="st_b" /></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>INF</MorphemeId></MorphologicalRule>"#;

fn with(attrs: &str) -> pg_grammar::model::Grammar {
    let xml = GRAMMAR.replace(
        r#"<CompoundingRule id="cr1""#,
        &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
    );
    pg_grammar::load(&xml).expect("load")
}

fn with_interior_allowed(attrs: &str, in_mrules: bool) -> pg_grammar::model::Grammar {
    let mut xml = GRAMMAR
        .replace(
            r#"<CompoundingRule id="cr1""#,
            &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
        )
        .replace(
            "</MorphologicalRuleDefinitions>",
            &format!("{INFIX_RULE}</MorphologicalRuleDefinitions>"),
        );
    if in_mrules {
        xml = xml.replace(
            r#"morphologicalRules="cr1""#,
            r#"morphologicalRules="cr1 rInfix""#,
        );
    } else {
        xml = xml.replace(
            r#"<Slot morphologicalRules="rcA rcB"><Name>NC.cmp</Name></Slot>"#,
            r#"<Slot morphologicalRules="rcA rcB rInfix"><Name>NC.cmp</Name></Slot>"#,
        );
    }
    pg_grammar::load(&xml).expect("load")
}

const OPTIONS: [(&str, &str, bool); 2] = [
    (
        "inflectBeforeCompounding",
        r#"inflectBeforeCompounding="true""#,
        false,
    ),
    (
        "deriveBeforeCompounding",
        r#"deriveBeforeCompounding="true""#,
        true,
    ),
];

#[test]
fn edge_only_before_compounding_grammars_are_admitted_and_build() {
    for attrs in [
        "",
        r#"inflectBeforeCompounding="true""#,
        r#"deriveBeforeCompounding="true""#,
        r#"inflectBeforeCompounding="true" deriveBeforeCompounding="true""#,
    ] {
        let g = with(attrs);
        let refusals = check_all(&g, false);
        assert!(
            refusals.is_empty(),
            "{attrs}: unexpected refusals: {refusals:?}"
        );
        let mut meter = BuildMeter::default_limits();
        assert!(
            build_cascade(&g, false, &mut meter).is_ok(),
            "{attrs}: cascade should build"
        );
    }
}

#[test]
fn an_interior_allowed_non_head_affix_is_refused_by_rule_option_and_affix_name() {
    for (name, attrs, in_mrules) in OPTIONS {
        let g = with_interior_allowed(attrs, in_mrules);
        let refusals = check_all(&g, false);
        let first = refusals.first().expect("refused").text();
        assert!(
            first.starts_with("not modelled: before-compounding compound-rule option"),
            "{name}: {first}"
        );
        assert!(
            first.contains(name) && first.contains("NN") && first.contains("rInfix"),
            "{name}: {first}"
        );
        let mut meter = BuildMeter::default_limits();
        let error = build_cascade(&g, false, &mut meter)
            .err()
            .unwrap_or_else(|| panic!("{name}: the cascade built"));
        assert!(
            error.text().contains(name) && error.text().contains("rInfix"),
            "{name}: {}",
            error.text()
        );
    }
}
