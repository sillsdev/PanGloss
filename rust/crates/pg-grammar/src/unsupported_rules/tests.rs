use super::{unsupported_rule_findings, unsupported_rule_warnings, REQUEST_URL};
use pg_snapshot::Warning;

const CODE: &str = "grammar.rule.unsupported-multi-segment-insertion";
const EXPECTED_URL: &str =
    "https://github.com/sillsdev/fieldworks-parser-conformance/issues/new?template=declined-rule.yml";

fn rule(id: &str, name: &str, input: &str, outputs: &[&str]) -> String {
    let subrules: String = outputs
        .iter()
        .map(|output| {
            format!(
                "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{output}</PhoneticSequence></PhoneticOutput></PhonologicalSubrule>"
            )
        })
        .collect();
    format!(
        "<PhonologicalRule id=\"{id}\"><Name>{name}</Name><PhoneticInput><PhoneticSequence>{input}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>"
    )
}

fn warnings(rules: &str, ids: &str) -> Vec<Warning> {
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>x</Name>
<PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="d"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions>
<BoundaryDefinition id="plus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
</BoundaryDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
<Strata><Stratum id="s" characterDefinitionTable="t" phonologicalRules="{ids}"><Name>S</Name></Stratum></Strata>
</Language></HermitCrabInput>"#
    );
    unsupported_rule_warnings(&crate::load(&xml).expect("the fixture loads"))
}

const A: &str = r#"<Segment segment="a"/>"#;
const D: &str = r#"<Segment segment="d"/>"#;
const PLUS: &str = r#"<BoundaryMarker boundary="plus"/>"#;

fn one(input: &str, output: &str) -> Vec<Warning> {
    warnings(&rule("r", "Double d", input, &[output]), "r")
}

#[test]
fn an_insertion_of_two_sounds_is_flagged_and_says_what_to_do() {
    assert_eq!(REQUEST_URL, EXPECTED_URL);
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>x</Name>
<PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="d"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>{}</PhonologicalRuleDefinitions>
<Strata><Stratum id="s" characterDefinitionTable="t" phonologicalRules="r"><Name>S</Name></Stratum></Strata>
</Language></HermitCrabInput>"#,
        rule("r", "Double d", "", &[&[D, D].concat()])
    );
    let findings = unsupported_rule_findings(&crate::load(&xml).expect("the fixture loads"));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].rule_id, "r");
    assert_eq!(findings[0].shape, "insert-many");
    let found = &findings[0].warning;
    assert_eq!(found.code, CODE);
    assert_eq!(
        found.message,
        format!(
            "Rule \"Double d\" is not supported: it inserts two or more sounds at once, and some words may get no reading. Do this instead: write one rule for each inserted sound, in order, so that each rule inserts one sound next to the one before it (for example, replace \"0 > dd / # _\" with \"0 > d / # _\" followed by \"0 > d / # _ d\"). If your language needs this rule, open an issue at {EXPECTED_URL} and say which rule is needed for which language."
        )
    );
    assert_eq!(found.subjects[0].name.as_deref(), Some("Double d"));
}

#[test]
fn a_rule_with_several_parts_names_the_part() {
    let found = warnings(&rule("r", "Two parts", "", &[D, &[D, A].concat()]), "r");
    assert_eq!(found.len(), 1);
    assert!(
        found[0]
            .message
            .starts_with("Rule \"Two parts\", subrule 2 of 2, is not supported: "),
        "{}",
        found[0].message
    );
    let both = warnings(
        &rule("r", "Both", "", &[&[D, D].concat(), &[A, A].concat()]),
        "r",
    );
    assert_eq!(both.len(), 2);
    assert!(!both[0].same_fact_as(&both[1]));
}

#[test]
fn a_string_of_two_sounds_or_a_repeated_sound_is_flagged() {
    let string =
        r#"<Segments characterDefinitionTable="t"><PhoneticShape>dd</PhoneticShape></Segments>"#;
    assert_eq!(one("", string).len(), 1);
    for max in ["2", "-1"] {
        let repeated = format!(
            r#"<OptionalSegmentSequence min="0" max="{max}">{D}</OptionalSegmentSequence>"#
        );
        assert_eq!(one("", &repeated).len(), 1, "max {max}");
    }
    let once = format!(r#"<OptionalSegmentSequence min="0" max="1">{D}</OptionalSegmentSequence>"#);
    assert!(one("", &once).is_empty());
}

#[test]
fn other_shapes_are_not_flagged() {
    assert!(one("", D).is_empty(), "one-sound insertion");
    assert!(
        one("", &[PLUS, D].concat()).is_empty(),
        "boundary and one sound"
    );
    assert!(
        one("", &[PLUS, D, PLUS].concat()).is_empty(),
        "boundaries around one sound"
    );
    let string =
        r#"<Segments characterDefinitionTable="t"><PhoneticShape>+d</PhoneticShape></Segments>"#;
    assert!(
        one("", string).is_empty(),
        "boundary and one sound in a string"
    );
    assert!(
        one(&[A, A].concat(), &[D, D].concat()).is_empty(),
        "two-sound change"
    );
    assert!(one(A, &[D, D].concat()).is_empty(), "one sound becomes two");
    assert!(one(D, "").is_empty(), "deletion");
    assert!(one(&[A, D].concat(), "").is_empty(), "two-sound deletion");
}

#[test]
fn a_metathesis_rule_is_not_flagged() {
    let metathesis = r#"<MetathesisRule id="m" leftSwitch="l" rightSwitch="r"><Name>swap</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><Segment id="l" segment="a"/><Segment id="r" segment="d"/></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule>"#;
    assert!(warnings(metathesis, "m").is_empty());
}

#[test]
fn a_disabled_rule_or_rule_part_is_not_flagged() {
    let two = [D, D].concat();
    let active = rule("r", "Off", "", &[&two]);
    let off_rule = active.replace(
        "<PhonologicalRule id=\"r\">",
        "<PhonologicalRule id=\"r\" isActive=\"no\">",
    );
    let off_part = active.replace(
        "<PhonologicalSubrule>",
        "<PhonologicalSubrule isActive=\"no\">",
    );
    assert!(warnings(&off_rule, "r").is_empty());
    assert!(warnings(&off_part, "r").is_empty());
    assert!(warnings(&active, "").is_empty(), "a rule no stratum runs");
}
