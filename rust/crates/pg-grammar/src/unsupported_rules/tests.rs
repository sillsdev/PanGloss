use super::{unsupported_rule_findings, unsupported_rule_warnings, REQUEST_URL};
use pg_snapshot::Warning;

const CODE: &str = "grammar.rule.unsupported-multi-segment-insertion";
const OVERLAP_CODE: &str = "grammar.rule.unsupported-change-many-overlap";
const MERGE_CODE: &str = "grammar.rule.unsupported-merge-overlap";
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
        one(&[A, A].concat(), &[D, D].concat())
            .iter()
            .all(|w| w.code != CODE),
        "two-sound change is not insert-many"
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

fn overlap_fixture(
    features: &str,
    segments: &str,
    classes: &str,
    rules: &str,
    ids: &str,
) -> Vec<super::UnsupportedRuleFinding> {
    let feat_block = if features.is_empty() {
        String::new()
    } else {
        format!("<PhonologicalFeatureSystem>{features}</PhonologicalFeatureSystem>")
    };
    let class_block = if classes.is_empty() {
        String::new()
    } else {
        format!("<NaturalClasses>{classes}</NaturalClasses>")
    };
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>x</Name>
<PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
{feat_block}
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions>
<BoundaryDefinition id="plus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
</BoundaryDefinitions></CharacterDefinitionTable>
{class_block}
<PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
<Strata><Stratum id="s" characterDefinitionTable="t" phonologicalRules="{ids}"><Name>S</Name></Stratum></Strata>
</Language></HermitCrabInput>"#
    );
    unsupported_rule_findings(&crate::load(&xml).expect("the fixture loads"))
}

fn overlap_rule(
    id: &str,
    name: &str,
    mode: &str,
    vars: &str,
    input: &str,
    outputs: &[&str],
) -> String {
    let subrules: String = outputs
        .iter()
        .map(|output| {
            format!(
                "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{output}</PhoneticSequence></PhoneticOutput></PhonologicalSubrule>"
            )
        })
        .collect();
    let var_block = if vars.is_empty() {
        String::new()
    } else {
        format!("<VariableFeatures>{vars}</VariableFeatures>")
    };
    format!(
        "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{mode}\"><Name>{name}</Name>{var_block}<PhoneticInput><PhoneticSequence>{input}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>"
    )
}

fn seg_xml(id: &str, rep: &str) -> String {
    format!("<SegmentDefinition id=\"{id}\"><Representations><Representation>{rep}</Representation></Representations></SegmentDefinition>")
}

fn basic_segments() -> String {
    ["a", "b", "c", "d", "e", "i", "p"]
        .iter()
        .map(|s| seg_xml(s, s))
        .collect()
}

fn seg_node(id: &str) -> String {
    format!("<Segment segment=\"{id}\"/>")
}

#[test]
fn change_many_overlap_message_and_basic_shapes() {
    let segs = basic_segments();
    let bb_pp = overlap_rule(
        "r1",
        "Devoice bb",
        "iterative",
        "",
        &[seg_node("b"), seg_node("b")].concat(),
        &[&[seg_node("p"), seg_node("p")].concat()],
    );
    let findings = overlap_fixture("", &segs, "", &bb_pp, "r1");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].rule_id, "r1");
    assert_eq!(findings[0].shape, "change-many-overlap");
    let found = &findings[0].warning;
    assert_eq!(found.code, OVERLAP_CODE);
    assert_eq!(
        found.message,
        format!(
            "Rule \"Devoice bb\" is not supported: it changes two or more sounds to two or more sounds that can overlap themselves, and some words may get no reading. Do this instead: Split into one rule per sound in order, each with context (for example, replace \"bb > pp\" with \"b > p / _ b\" followed by \"b > p / p _\"). If your language needs this rule, open an issue at {EXPECTED_URL} and say which rule is needed for which language."
        )
    );
    assert_eq!(found.subjects[0].name.as_deref(), Some("Devoice bb"));

    // ab > dd: output overlaps itself even when iterative.
    let ab_dd = overlap_rule(
        "r2",
        "Merge to dd",
        "iterative",
        "",
        &[seg_node("a"), seg_node("b")].concat(),
        &[&[seg_node("d"), seg_node("d")].concat()],
    );
    assert_eq!(overlap_fixture("", &segs, "", &ab_dd, "r2").len(), 1);

    // Simultaneous aa > db: input overlaps itself.
    let sim_aa_db = overlap_rule(
        "r3",
        "Sim aa",
        "simultaneous",
        "",
        &[seg_node("a"), seg_node("a")].concat(),
        &[&[seg_node("d"), seg_node("b")].concat()],
    );
    assert_eq!(overlap_fixture("", &segs, "", &sim_aa_db, "r3").len(), 1);

    // Iterative aa > db: NOT flagged (output does not overlap, input ignored when iterative).
    let iter_aa_db = overlap_rule(
        "r4",
        "Iter aa",
        "iterative",
        "",
        &[seg_node("a"), seg_node("a")].concat(),
        &[&[seg_node("d"), seg_node("b")].concat()],
    );
    assert!(overlap_fixture("", &segs, "", &iter_aa_db, "r4").is_empty());

    // ab > cd (both iterative and simultaneous): NOT flagged.
    for mode in ["iterative", "simultaneous"] {
        let ab_cd = overlap_rule(
            "r5",
            "ab to cd",
            mode,
            "",
            &[seg_node("a"), seg_node("b")].concat(),
            &[&[seg_node("c"), seg_node("d")].concat()],
        );
        assert!(
            overlap_fixture("", &segs, "", &ab_cd, "r5").is_empty(),
            "ab > cd ({mode})"
        );
    }

    // 2-to-1 merge (ai > e) and 1-to-2 split (a > bb): NOT flagged.
    let merge = overlap_rule(
        "r6",
        "ai to e",
        "simultaneous",
        "",
        &[seg_node("a"), seg_node("i")].concat(),
        &[&seg_node("e")],
    );
    assert!(overlap_fixture("", &segs, "", &merge, "r6").is_empty());

    let split = overlap_rule(
        "r7",
        "a to bb",
        "simultaneous",
        "",
        &seg_node("a"),
        &[&[seg_node("b"), seg_node("b")].concat()],
    );
    assert!(overlap_fixture("", &segs, "", &split, "r7").is_empty());

    // Segments string representation.
    let segs_str = overlap_rule(
        "r8",
        "string bb pp",
        "iterative",
        "",
        r#"<Segments characterDefinitionTable="t"><PhoneticShape>bb</PhoneticShape></Segments>"#,
        &[r#"<Segments characterDefinitionTable="t"><PhoneticShape>pp</PhoneticShape></Segments>"#],
    );
    assert_eq!(overlap_fixture("", &segs, "", &segs_str, "r8").len(), 1);
}

#[test]
fn change_many_overlap_respects_boundaries_subrules_and_disabled() {
    let segs = basic_segments();
    let ab = [seg_node("a"), seg_node("b")].concat();
    let cc = [seg_node("c"), seg_node("c")].concat();

    // Boundaries do not count as sounds, so + a b > c + c has 2 input & 2 output sounds (flagged).
    let with_bounds = overlap_rule(
        "r1",
        "With bounds",
        "iterative",
        "",
        &[PLUS, &seg_node("a"), &seg_node("b")].concat(),
        &[&[&seg_node("c"), PLUS, &seg_node("c")].concat()],
    );
    assert_eq!(overlap_fixture("", &segs, "", &with_bounds, "r1").len(), 1);

    // a + > c + c has only 1 sound in input (NOT flagged).
    let one_in_bound = overlap_rule(
        "r2",
        "One in",
        "iterative",
        "",
        &[&seg_node("a"), PLUS].concat(),
        &[&[&seg_node("c"), PLUS, &seg_node("c")].concat()],
    );
    assert!(overlap_fixture("", &segs, "", &one_in_bound, "r2").is_empty());

    // a b > c + has only 1 sound in output (NOT flagged).
    let one_out_bound = overlap_rule(
        "r3",
        "One out",
        "iterative",
        "",
        &ab,
        &[&[&seg_node("c"), PLUS].concat()],
    );
    assert!(overlap_fixture("", &segs, "", &one_out_bound, "r3").is_empty());

    // Multi-subrule names the part.
    let cd = [seg_node("c"), seg_node("d")].concat();
    let multi = overlap_rule("r4", "Multi", "iterative", "", &ab, &[&cd, &cc]);
    let found = overlap_fixture("", &segs, "", &multi, "r4");
    assert_eq!(found.len(), 1);
    assert!(
        found[0]
            .warning
            .message
            .starts_with("Rule \"Multi\", subrule 2 of 2, is not supported: "),
        "{}",
        found[0].warning.message
    );

    // Disabled rule, disabled subrule, unreferenced rule.
    let active = overlap_rule("r5", "Off", "iterative", "", &ab, &[&cc]);
    let off_rule = active.replace(
        "<PhonologicalRule id=\"r5\"",
        "<PhonologicalRule id=\"r5\" isActive=\"no\"",
    );
    let off_subrule = active.replace(
        "<PhonologicalSubrule>",
        "<PhonologicalSubrule isActive=\"no\">",
    );
    assert!(overlap_fixture("", &segs, "", &off_rule, "r5").is_empty());
    assert!(overlap_fixture("", &segs, "", &off_subrule, "r5").is_empty());
    assert!(overlap_fixture("", &segs, "", &active, "").is_empty());
}

#[test]
fn change_many_overlap_natural_classes_and_alpha_variables() {
    let features = r#"
<SymbolicFeature id="fCons"><Name>cons</Name><Symbols><Symbol id="consPlus"><Name>+</Name></Symbol><Symbol id="consMinus"><Name>-</Name></Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="fVoice"><Name>voice</Name><Symbols><Symbol id="vPlus"><Name>+</Name></Symbol><Symbol id="vMinus"><Name>-</Name></Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="fPlace"><Name>place</Name><Symbols><Symbol id="pLab"><Name>lab</Name></Symbol><Symbol id="pAlv"><Name>alv</Name></Symbol></Symbols></SymbolicFeature>"#;
    let segments = r#"
<SegmentDefinition id="p"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fCons" symbolValues="consPlus"/><FeatureValue feature="fVoice" symbolValues="vMinus"/><FeatureValue feature="fPlace" symbolValues="pLab"/></SegmentDefinition>
<SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="fCons" symbolValues="consPlus"/><FeatureValue feature="fVoice" symbolValues="vPlus"/><FeatureValue feature="fPlace" symbolValues="pLab"/></SegmentDefinition>
<SegmentDefinition id="t"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fCons" symbolValues="consPlus"/><FeatureValue feature="fVoice" symbolValues="vMinus"/><FeatureValue feature="fPlace" symbolValues="pAlv"/></SegmentDefinition>
<SegmentDefinition id="d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="fCons" symbolValues="consPlus"/><FeatureValue feature="fVoice" symbolValues="vPlus"/><FeatureValue feature="fPlace" symbolValues="pAlv"/></SegmentDefinition>
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fCons" symbolValues="consMinus"/><FeatureValue feature="fVoice" symbolValues="vPlus"/></SegmentDefinition>"#;
    let classes = r#"
<FeatureNaturalClass id="ncCons"><Name>C</Name><FeatureValue feature="fCons" symbolValues="consPlus"/></FeatureNaturalClass>
<FeatureNaturalClass id="ncVoice"><Name>Voi</Name><FeatureValue feature="fVoice" symbolValues="vPlus"/></FeatureNaturalClass>
<FeatureNaturalClass id="ncVoiceless"><Name>Vls</Name><FeatureValue feature="fVoice" symbolValues="vMinus"/></FeatureNaturalClass>
<FeatureNaturalClass id="ncLab"><Name>Lab</Name><FeatureValue feature="fPlace" symbolValues="pLab"/></FeatureNaturalClass>
<FeatureNaturalClass id="ncAlv"><Name>Alv</Name><FeatureValue feature="fPlace" symbolValues="pAlv"/></FeatureNaturalClass>
<SegmentNaturalClass id="ncNoVoice"><Name>NV</Name><Segment segment="a"/></SegmentNaturalClass>"#;

    let ctx = |nc: &str| format!("<SimpleContext naturalClass=\"{nc}\"/>");
    let ctx_alpha = |nc: &str, var: &str, pol: &str| {
        format!("<SimpleContext naturalClass=\"{nc}\"><AlphaVariables><AlphaVariable variableFeature=\"{var}\" polarity=\"{pol}\"/></AlphaVariables></SimpleContext>")
    };

    // [+cons][+cons] > [+voice][+voice]: flagged.
    let cc_vv = overlap_rule(
        "r1",
        "Voice pair",
        "iterative",
        "",
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[ctx("ncVoice"), ctx("ncVoice")].concat()],
    );
    assert_eq!(
        overlap_fixture(features, segments, classes, &cc_vv, "r1").len(),
        1
    );

    // `[+cons][+cons] > [+voice][-voice]`: disjoint output classes across all segments (every segment specifies `fVoice`).
    let disjoint = overlap_rule(
        "r2",
        "Voice voiceless",
        "iterative",
        "",
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[ctx("ncVoice"), ctx("ncVoiceless")].concat()],
    );
    // Input overlaps itself, so iterative is NOT flagged, simultaneous IS flagged.
    assert!(overlap_fixture(features, segments, classes, &disjoint, "r2").is_empty());
    let disjoint_sim = overlap_rule(
        "r3",
        "Voice voiceless sim",
        "simultaneous",
        "",
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[ctx("ncVoice"), ctx("ncVoiceless")].concat()],
    );
    assert_eq!(
        overlap_fixture(features, segments, classes, &disjoint_sim, "r3").len(),
        1
    );

    // Same alpha variable in both slots produces overlapping outputs (b b, b d, p p, p t).
    let vars = r#"<VariableFeature id="vA" name="A" phonologicalFeature="fVoice"/>"#;
    let alpha_ov = overlap_rule(
        "r4",
        "Alpha overlap",
        "iterative",
        vars,
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[
            ctx_alpha("ncCons", "vA", "plus"),
            ctx_alpha("ncCons", "vA", "plus"),
        ]
        .concat()],
    );
    assert_eq!(
        overlap_fixture(features, segments, classes, &alpha_ov, "r4").len(),
        1
    );

    // Segment `a` lacks `fPlace`, so no binding satisfies `[a, αplace]`.
    let missing_feat = overlap_rule(
        "r5",
        "Missing feat",
        "iterative",
        r#"<VariableFeature id="vP" name="P" phonologicalFeature="fPlace"/>"#,
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[
            ctx_alpha("ncCons", "vP", "plus"),
            ctx_alpha("ncNoVoice", "vP", "plus"),
        ]
        .concat()],
    );
    assert!(overlap_fixture(features, segments, classes, &missing_feat, "r5").is_empty());

    // Alpha overrides `fVoice` on `ncVoice`, so `[+voice, αvoice][+voice, -αvoice]` matches `(v+, v-)` and `(v-, v+)`, overlapping at shift k=1.
    let override_alpha = overlap_rule(
        "r6",
        "Override alpha",
        "iterative",
        vars,
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[
            ctx_alpha("ncVoice", "vA", "plus"),
            ctx_alpha("ncVoice", "vA", "minus"),
        ]
        .concat()],
    );
    assert_eq!(
        overlap_fixture(features, segments, classes, &override_alpha, "r6").len(),
        1
    );

    // Distinct applications bind α independently: (v+, v-) overlaps (v-, v+) at shift k=1.
    let cross_alpha = overlap_rule(
        "r7",
        "Cross alpha",
        "iterative",
        vars,
        &[ctx("ncCons"), ctx("ncCons")].concat(),
        &[&[
            ctx_alpha("ncCons", "vA", "plus"),
            ctx_alpha("ncCons", "vA", "minus"),
        ]
        .concat()],
    );
    assert_eq!(
        overlap_fixture(features, segments, classes, &cross_alpha, "r7").len(),
        1
    );
}

#[test]
fn alpha_override_and_joint_input_output_binding() {
    let features = r#"
<SymbolicFeature id="fVoi"><Name>voi</Name><Symbols><Symbol id="vP"><Name>+</Name></Symbol><Symbol id="vM"><Name>-</Name></Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="fLab"><Name>lab</Name><Symbols><Symbol id="lP"><Name>+</Name></Symbol><Symbol id="lM"><Name>-</Name></Symbol></Symbols></SymbolicFeature>"#;
    let segments = r#"
<SegmentDefinition id="sp"><Representations><Representation>P</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fLab" symbolValues="lP"/></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>B</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fLab" symbolValues="lM"/></SegmentDefinition>
<SegmentDefinition id="st"><Representations><Representation>T</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fLab" symbolValues="lM"/></SegmentDefinition>
<SegmentDefinition id="sd"><Representations><Representation>D</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fLab" symbolValues="lP"/></SegmentDefinition>"#;
    let classes = r#"
<SegmentNaturalClass id="ncLabP"><Name>labP</Name><Segment segment="sp"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncPT"><Name>pt</Name><Segment segment="sp"/><Segment segment="st"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncPB"><Name>pb</Name><Segment segment="sp"/><Segment segment="sb"/></SegmentNaturalClass>"#;
    let ctx = |nc: &str| format!("<SimpleContext naturalClass=\"{nc}\"/>");
    let ctx_alpha = |nc: &str, var: &str, pol: &str| {
        format!("<SimpleContext naturalClass=\"{nc}\"><AlphaVariables><AlphaVariable variableFeature=\"{var}\" polarity=\"{pol}\"/></AlphaVariables></SimpleContext>")
    };
    let vf = r#"<VariableFeature id="vV" name="A" phonologicalFeature="fVoi"/>
<VariableFeature id="vL" name="B" phonologicalFeature="fLab"/>"#;

    // `ncPT` shares `-voi`; alpha on `fVoi` overrides it so `sb` and `sd` also match, giving overlap.
    let override_listed = overlap_rule(
        "r1",
        "Override listed",
        "iterative",
        vf,
        &[ctx("ncPB"), ctx("ncPB")].concat(),
        &[&[
            ctx_alpha("ncPT", "vV", "plus"),
            ctx_alpha("ncPT", "vV", "minus"),
        ]
        .concat()],
    );
    assert_eq!(
        overlap_fixture(features, segments, classes, &override_listed, "r1").len(),
        1
    );

    // Input keeps `fLab=+` when `α` overrides `fVoi` on `ncLabP`, pinning `α=-` so output `{sp,sd} {sb,st}` cannot overlap.
    let pinned_classes = r#"
<SegmentNaturalClass id="ncLabOnly"><Name>labOnly</Name><Segment segment="sp"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncPair"><Name>pair</Name><Segment segment="sp"/><Segment segment="sb"/></SegmentNaturalClass>"#;
    let pinned_segs = r#"
<SegmentDefinition id="sp"><Representations><Representation>P</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fLab" symbolValues="lP"/></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>B</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fLab" symbolValues="lM"/></SegmentDefinition>"#;
    let joint_change = overlap_rule(
        "r2",
        "Joint change",
        "iterative",
        vf,
        &[ctx_alpha("ncLabOnly", "vV", "plus"), ctx("ncPair")].concat(),
        &[&[
            ctx_alpha("ncPair", "vV", "plus"),
            ctx_alpha("ncPair", "vV", "minus"),
        ]
        .concat()],
    );
    assert!(overlap_fixture(features, pinned_segs, pinned_classes, &joint_change, "r2").is_empty());

    // Output alpha pins `α=-` so simultaneous merge input `[ncPair, αvoi][ncPair, -αvoi]` is forced to `(sp, sb)` and cannot overlap.
    let joint_merge = overlap_rule(
        "r3",
        "Joint merge",
        "simultaneous",
        vf,
        &[
            ctx_alpha("ncPair", "vV", "plus"),
            ctx_alpha("ncPair", "vV", "minus"),
        ]
        .concat(),
        &[&ctx_alpha("ncLabOnly", "vV", "plus")],
    );
    assert!(overlap_fixture(features, pinned_segs, pinned_classes, &joint_merge, "r3").is_empty());
}

#[test]
fn listed_natural_classes_with_features_use_shared_features() {
    let features = r#"
<SymbolicFeature id="fVoi"><Name>voi</Name><Symbols><Symbol id="vP"><Name>+</Name></Symbol><Symbol id="vM"><Name>-</Name></Symbol></Symbols></SymbolicFeature>
<SymbolicFeature id="fPlace"><Name>place</Name><Symbols><Symbol id="lab"><Name>L</Name></Symbol><Symbol id="cor"><Name>C</Name></Symbol></Symbols></SymbolicFeature>"#;
    let segments = r#"
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sp"><Representations><Representation>P</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fPlace" symbolValues="lab"/></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>B</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fPlace" symbolValues="lab"/></SegmentDefinition>
<SegmentDefinition id="st"><Representations><Representation>T</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fPlace" symbolValues="cor"/></SegmentDefinition>
<SegmentDefinition id="sd"><Representations><Representation>D</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fPlace" symbolValues="cor"/></SegmentDefinition>"#;
    let classes = r#"
<SegmentNaturalClass id="ncPD"><Name>pd</Name><Segment segment="sp"/><Segment segment="sd"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncT"><Name>t</Name><Segment segment="st"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncLab"><Name>lab</Name><Segment segment="sp"/><Segment segment="sb"/></SegmentNaturalClass>"#;
    let ctx = |nc: &str| format!("<SimpleContext naturalClass=\"{nc}\"/>");
    let ab = [seg_node("a"), seg_node("b")].concat();

    // Shared features of {sp (-voi, lab), sd (+voi, cor)} are empty, so `ncPD` matches `st` too.
    let change = overlap_rule(
        "r1",
        "PD T",
        "iterative",
        "",
        &ab,
        &[&[ctx("ncPD"), ctx("ncT")].concat()],
    );
    let found = overlap_fixture(features, segments, classes, &change, "r1");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].shape, "change-many-overlap");

    let merge = overlap_rule(
        "r2",
        "Merge PD T",
        "simultaneous",
        "",
        &[ctx("ncPD"), ctx("ncT")].concat(),
        &[&seg_node("sd")],
    );
    let found = overlap_fixture(features, segments, classes, &merge, "r2");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].shape, "merge-overlap");

    // Defaulted lanes match any `SharedFeatures` constraint, so featureless `a` and `b` match both `ncLab` and `ncT`.
    let featureless_overlap_merge = overlap_rule(
        "r3",
        "Merge Lab T with featureless",
        "simultaneous",
        "",
        &[ctx("ncLab"), ctx("ncT")].concat(),
        &[&seg_node("sd")],
    );
    let found = overlap_fixture(
        features,
        segments,
        classes,
        &featureless_overlap_merge,
        "r3",
    );
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].shape, "merge-overlap");

    // When every segment specifies `fPlace`, `ncLab` (`place=L`) and `ncT` (`voi=-, place=C`) are disjoint.
    let all_featured_segs = r#"
<SegmentDefinition id="sp"><Representations><Representation>P</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fPlace" symbolValues="lab"/></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>B</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fPlace" symbolValues="lab"/></SegmentDefinition>
<SegmentDefinition id="st"><Representations><Representation>T</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fPlace" symbolValues="cor"/></SegmentDefinition>
<SegmentDefinition id="sd"><Representations><Representation>D</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fPlace" symbolValues="cor"/></SegmentDefinition>"#;
    assert!(overlap_fixture(
        features,
        all_featured_segs,
        classes,
        &featureless_overlap_merge,
        "r3",
    )
    .is_empty());

    // A single featureless sound matches a `SharedFeatures` class while a specified non-matching sound does not.
    let one_featureless_segs = r#"
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="sp"><Representations><Representation>P</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fPlace" symbolValues="lab"/></SegmentDefinition>
<SegmentDefinition id="sb"><Representations><Representation>B</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fPlace" symbolValues="lab"/></SegmentDefinition>
<SegmentDefinition id="st"><Representations><Representation>T</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/><FeatureValue feature="fPlace" symbolValues="cor"/></SegmentDefinition>
<SegmentDefinition id="sd"><Representations><Representation>D</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/><FeatureValue feature="fPlace" symbolValues="cor"/></SegmentDefinition>"#;
    let featureless_matches_shared = overlap_rule(
        "r5",
        "Featureless matches SharedFeatures",
        "simultaneous",
        "",
        &[ctx("ncLab"), seg_node("a")].concat(),
        &[&seg_node("sd")],
    );
    assert_eq!(
        overlap_fixture(
            features,
            one_featureless_segs,
            classes,
            &featureless_matches_shared,
            "r5",
        )
        .len(),
        1
    );
    let specified_nonmatch = overlap_rule(
        "r6",
        "Specified non-matching",
        "simultaneous",
        "",
        &[ctx("ncLab"), seg_node("st")].concat(),
        &[&seg_node("sd")],
    );
    assert!(overlap_fixture(
        features,
        one_featureless_segs,
        classes,
        &specified_nonmatch,
        "r6",
    )
    .is_empty());

    // With an active feature system, featureless segments share empty features and still overlap.
    let featureless_segs = basic_segments();
    let featureless_classes = r#"
<SegmentNaturalClass id="ncAE"><Name>ae</Name><Segment segment="a"/><Segment segment="e"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncBP"><Name>bp</Name><Segment segment="b"/><Segment segment="p"/></SegmentNaturalClass>"#;
    let one_feat = r#"<SymbolicFeature id="fVoi"><Name>voi</Name><Symbols><Symbol id="vP"><Name>+</Name></Symbol></Symbols></SymbolicFeature>"#;
    let featureless_change = overlap_rule(
        "r4",
        "Featureless with system",
        "iterative",
        "",
        &ab,
        &[&[ctx("ncAE"), ctx("ncBP")].concat()],
    );
    assert_eq!(
        overlap_fixture(
            one_feat,
            &featureless_segs,
            featureless_classes,
            &featureless_change,
            "r4"
        )
        .len(),
        1
    );

    // An inactive feature is not loaded, so listed classes match only their listed members.
    let inactive_feat = one_feat.replace(r#"id="fVoi""#, r#"id="fVoi" isActive="no""#);
    assert!(overlap_fixture(
        &inactive_feat,
        &featureless_segs,
        featureless_classes,
        &featureless_change,
        "r4",
    )
    .is_empty());
}

#[test]
fn listed_natural_classes_without_features_match_only_members() {
    let segs = basic_segments();
    let classes = r#"
<SegmentNaturalClass id="ncAE"><Name>ae</Name><Segment segment="a"/><Segment segment="e"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncEI"><Name>ei</Name><Segment segment="e"/><Segment segment="i"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncBP"><Name>bp</Name><Segment segment="b"/><Segment segment="p"/></SegmentNaturalClass>"#;
    let ctx = |nc: &str| format!("<SimpleContext naturalClass=\"{nc}\"/>");
    let ab = [seg_node("a"), seg_node("b")].concat();

    let disjoint_change = overlap_rule(
        "r1",
        "Disjoint",
        "iterative",
        "",
        &ab,
        &[&[ctx("ncAE"), ctx("ncBP")].concat()],
    );
    assert!(overlap_fixture("", &segs, classes, &disjoint_change, "r1").is_empty());

    let shared_change = overlap_rule(
        "r2",
        "Shared e",
        "iterative",
        "",
        &ab,
        &[&[ctx("ncAE"), ctx("ncEI")].concat()],
    );
    assert_eq!(
        overlap_fixture("", &segs, classes, &shared_change, "r2").len(),
        1
    );

    let disjoint_merge = overlap_rule(
        "r3",
        "Disjoint merge",
        "simultaneous",
        "",
        &[ctx("ncAE"), ctx("ncBP")].concat(),
        &[&seg_node("d")],
    );
    assert!(overlap_fixture("", &segs, classes, &disjoint_merge, "r3").is_empty());

    let shared_merge = overlap_rule(
        "r4",
        "Shared merge",
        "simultaneous",
        "",
        &[ctx("ncAE"), ctx("ncEI")].concat(),
        &[&seg_node("d")],
    );
    assert_eq!(
        overlap_fixture("", &segs, classes, &shared_merge, "r4").len(),
        1
    );

    // Without alpha variables, an empty slot on either side still cannot match any rule application.
    let empty_class =
        r#"<SegmentNaturalClass id="ncEmpty"><Name>empty</Name></SegmentNaturalClass>"#;
    let empty_input = overlap_rule(
        "r5",
        "Empty input slot",
        "iterative",
        "",
        &[ctx("ncEmpty"), seg_node("a")].concat(),
        &[&[seg_node("d"), seg_node("d")].concat()],
    );
    assert!(overlap_fixture("", &segs, empty_class, &empty_input, "r5").is_empty());
}

#[test]
fn a_simultaneous_merge_over_an_overlapping_input_is_flagged_and_says_what_to_do() {
    let segs = basic_segments();
    let aa_d = overlap_rule(
        "r1",
        "Merge aa",
        "simultaneous",
        "",
        &[seg_node("a"), seg_node("a")].concat(),
        &[&seg_node("d")],
    );
    let findings = overlap_fixture("", &segs, "", &aa_d, "r1");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].shape, "merge-overlap");
    let found = &findings[0].warning;
    assert_eq!(found.code, MERGE_CODE);
    assert_eq!(
        found.message,
        format!(
            "Rule \"Merge aa\" is not supported: it merges two or more sounds into one and its input can overlap itself, and some words may get no reading. Do this instead: Write one rule per environment, in the same order, and one per value of the feature if the input uses an alpha variable. Make each rule iterative: left to right, or right to left if its right environment can match an input sound (try both if both its left and right environments can). The words change: aaa becomes da (left to right) or ad. If your language needs this rule, open an issue at {EXPECTED_URL} and say which rule is needed for which language."
        )
    );
    assert_eq!(found.subjects[0].name.as_deref(), Some("Merge aa"));
}

#[test]
fn merge_overlap_leaves_other_rules_alone() {
    let segs = basic_segments();
    let aa = [seg_node("a"), seg_node("a")].concat();
    let ai = [seg_node("a"), seg_node("i")].concat();
    let db = [seg_node("d"), seg_node("b")].concat();
    let shapes = |mode: &str, input: &str, output: &str| {
        let rule = overlap_rule("r", "R", mode, "", input, &[output]);
        overlap_fixture("", &segs, "", &rule, "r")
            .iter()
            .map(|finding| finding.shape)
            .collect::<Vec<_>>()
    };
    let d = seg_node("d");
    assert!(shapes("iterative", &aa, &d).is_empty(), "iterative");
    assert!(shapes("simultaneous", &ai, &d).is_empty(), "no overlap");
    assert!(shapes("simultaneous", &aa, "").is_empty(), "deletion");
    assert!(shapes("simultaneous", &d, &d).is_empty(), "one sound");
    assert_eq!(shapes("simultaneous", &aa, &db), ["change-many-overlap"]);
    let aaa = [seg_node("a"), seg_node("a"), seg_node("a")].concat();
    assert_eq!(shapes("simultaneous", &aaa, &d), ["merge-overlap"]);
}

#[test]
fn merge_overlap_reads_natural_classes() {
    let segs = basic_segments();
    let classes = r#"
<SegmentNaturalClass id="ncVowel"><Name>V</Name><Segment segment="a"/><Segment segment="i"/></SegmentNaturalClass>
<SegmentNaturalClass id="ncStop"><Name>S</Name><Segment segment="b"/><Segment segment="p"/></SegmentNaturalClass>"#;
    let ctx = |nc: &str| format!("<SimpleContext naturalClass=\"{nc}\"/>");
    let shapes = |input: String| {
        let rule = overlap_rule("r", "R", "simultaneous", "", &input, &[&seg_node("d")]);
        overlap_fixture("", &segs, classes, &rule, "r").len()
    };
    assert_eq!(shapes([ctx("ncVowel"), ctx("ncVowel")].concat()), 1);
    assert_eq!(shapes([ctx("ncVowel"), seg_node("i")].concat()), 1);
    assert_eq!(shapes([ctx("ncVowel"), ctx("ncStop")].concat()), 0);
}

#[test]
fn merge_overlap_covers_alpha_boundary_class_output_and_subrules() {
    let features = r#"
<SymbolicFeature id="fVoi"><Name>voi</Name><Symbols><Symbol id="vP"><Name>+</Name></Symbol><Symbol id="vM"><Name>-</Name></Symbol></Symbols></SymbolicFeature>"#;
    let segs = r#"
<SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/></SegmentDefinition>
<SegmentDefinition id="p"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vM"/></SegmentDefinition>
<SegmentDefinition id="d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="fVoi" symbolValues="vP"/></SegmentDefinition>"#;
    let classes = r#"
<SegmentNaturalClass id="ncStop"><Name>Stop</Name><Segment segment="b"/><Segment segment="p"/></SegmentNaturalClass>"#;
    let ctx = |nc: &str| format!("<SimpleContext naturalClass=\"{nc}\"/>");
    let ctx_alpha = |nc: &str, var: &str, pol: &str| {
        format!("<SimpleContext naturalClass=\"{nc}\"><AlphaVariables><AlphaVariable variableFeature=\"{var}\" polarity=\"{pol}\"/></AlphaVariables></SimpleContext>")
    };
    let vf = r#"<VariableFeature id="vV" name="A" phonologicalFeature="fVoi"/>"#;

    // Alpha variable in input: (v+, v-) overlaps (v-, v+) at shift k=1.
    let alpha_merge = overlap_rule(
        "r1",
        "Alpha merge",
        "simultaneous",
        vf,
        &[
            ctx_alpha("ncStop", "vV", "plus"),
            ctx_alpha("ncStop", "vV", "minus"),
        ]
        .concat(),
        &[&seg_node("d")],
    );
    let found = overlap_fixture(features, segs, classes, &alpha_merge, "r1");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].shape, "merge-overlap");

    // Boundary markers do not count as sounds in either input or output.
    let bdry_in_out = overlap_rule(
        "r2",
        "Boundary merge",
        "simultaneous",
        "",
        &[&seg_node("a"), PLUS, &seg_node("a")].concat(),
        &[&[PLUS, &seg_node("d")].concat()],
    );
    let found = overlap_fixture("", &basic_segments(), "", &bdry_in_out, "r2");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].shape, "merge-overlap");

    let one_sound_with_bdry = overlap_rule(
        "r3",
        "Single sound boundary",
        "simultaneous",
        "",
        &[&seg_node("a"), PLUS].concat(),
        &[&seg_node("d")],
    );
    assert!(overlap_fixture("", &basic_segments(), "", &one_sound_with_bdry, "r3").is_empty());

    // Natural class as single-sound output.
    let class_out = overlap_rule(
        "r4",
        "Class output",
        "simultaneous",
        "",
        &[seg_node("a"), seg_node("a")].concat(),
        &[&ctx("ncStop")],
    );
    let found = overlap_fixture("", &basic_segments(), classes, &class_out, "r4");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].shape, "merge-overlap");

    // Multiple subrules produce distinct shapes and name each subrule.
    let multi = overlap_rule(
        "r5",
        "Multi merge",
        "simultaneous",
        "",
        &[seg_node("a"), seg_node("a")].concat(),
        &[&[seg_node("d"), seg_node("b")].concat(), &seg_node("d")],
    );
    let found = overlap_fixture("", &basic_segments(), "", &multi, "r5");
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].shape, "change-many-overlap");
    assert!(
        found[0].warning.message.contains("subrule 1 of 2"),
        "{}",
        found[0].warning.message
    );
    assert_eq!(found[1].shape, "merge-overlap");
    assert!(
        found[1].warning.message.contains("subrule 2 of 2"),
        "{}",
        found[1].warning.message
    );
}
