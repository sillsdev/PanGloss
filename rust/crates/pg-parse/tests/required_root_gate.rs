//! A null affix is refused when no root in the word can give the features it requires, and only where that loses no reading. Two variant types, `m0` and `m1`, each fill an obligatory slot with such an affix.

use std::sync::Arc;

use pg_grammar_model::model::{Grammar, MprSet, StratumId};
use pg_parse::engine_config::{EngineConfig, EngineSwitches};
use pg_parse::{
    Morpher, ParseOptions, ParseOutcome, ParseRun, RootAuthority, SuppliedRoot, SuppliedRootOverlay,
};
use pg_rules::morph::required_root_gate::required_root_rules;
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::{TraceHandle, TreeTraceSink};

fn ctx(class: &str) -> String {
    format!(r#"<SimpleContext naturalClass="{class}"/>"#)
}

fn any_run(id: &str) -> String {
    format!(
        r#"<PhoneticSequence id="{id}"><OptionalSegmentSequence min="1" max="-1">{}</OptionalSegmentSequence></PhoneticSequence>"#,
        ctx("any")
    )
}

fn insert(shape: &str) -> String {
    format!("<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>")
}

fn subrule(id: &str, input_attrs: &str, input: &str, output_attrs: &str, output: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="v"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="{id}_a"><MorphologicalInput{input_attrs}>{input}</MorphologicalInput><MorphologicalOutput{output_attrs}>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><Gloss>{id}</Gloss></MorphologicalRule>"#
    )
}

/// An affix that writes `shape` after the stem, or before it when `before`.
fn affix(id: &str, shape: &str, before: bool, input_attrs: &str, output_attrs: &str) -> String {
    let part = format!("{id}_s");
    let copy = format!(r#"<CopyFromInput index="{part}"/>"#);
    let output = if before {
        insert(shape) + &copy
    } else {
        copy + &insert(shape)
    };
    subrule(id, input_attrs, &any_run(&part), output_attrs, &output)
}

fn entry(id: &str, form: &str, attrs: &str) -> String {
    format!(
        r#"<LexicalEntry id="{id}" partOfSpeech="v" {attrs}><Allomorphs><Allomorph id="{id}_a"><PhoneticShape>{form}</PhoneticShape></Allomorph></Allomorphs><Gloss>{id}</Gloss></LexicalEntry>"#
    )
}

#[derive(Clone, Default)]
struct Shape {
    /// `s` after the first consonant, which stops the check.
    infix: bool,
    /// `u` is written `o` before `r+m`.
    phonology: bool,
    /// The same rewrite in a stratum of its own before the affixes'.
    early_phonology: bool,
    family: bool,
    /// `on` gives its word no feature, so both null affixes are checked.
    plain_on: bool,
    /// More null affixes, each requiring a feature of its own.
    extra: usize,
    /// `lz`, a null affix requiring `m0`, in the stratum after the one that lists every root.
    late: bool,
}

const WITH_INFIX: Shape = Shape {
    infix: true,
    phonology: false,
    early_phonology: false,
    family: false,
    plain_on: false,
    extra: 0,
    late: false,
};

fn xml(shape: &Shape) -> String {
    let segments: String = "ptksmnlraeiou"
        .chars()
        .map(|c| format!(r#"<SegmentDefinition id="c_{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#))
        .collect();
    let consonants: String = "ptksmnlr"
        .chars()
        .map(|c| format!(r#"<Segment segment="c_{c}"/>"#))
        .collect();
    let on_gives = if shape.plain_on {
        ""
    } else {
        r#" MPRFeatures="m1""#
    };
    let mut rules = affix("ta", "+ta", false, r#" excludedMPRFeatures="m0 m1""#, "")
        + &affix("z0", "+^0", false, r#" requiredMPRFeatures="m0""#, "")
        + &affix("z1", "+^0", false, r#" requiredMPRFeatures="m1""#, "")
        + &affix("mi", "+mi", false, "", "")
        + &affix("el", "+el", false, "", "")
        + &affix("on", "+on", false, "", on_gives)
        + &affix("ma", "ma+", true, "", "");
    let mut ids = "el on ma cr".to_string();
    let (mut features, mut slot) = (String::new(), "ta z0 z1".to_string());
    for n in 0..shape.extra {
        let required = format!(r#" requiredMPRFeatures="x{n}""#);
        rules += &affix(&format!("q{n}"), "+^0", false, &required, "");
        features += &format!(
            r#"<MorphologicalPhonologicalRuleFeature id="x{n}">X{n}</MorphologicalPhonologicalRuleFeature>"#
        );
        slot += &format!(" q{n}");
    }
    if shape.infix {
        let input = format!(
            r#"<PhoneticSequence id="i1">{}</PhoneticSequence>{}"#,
            ctx("cons"),
            any_run("i2")
        );
        let output = format!(
            r#"<CopyFromInput index="i1"/>{}<CopyFromInput index="i2"/>"#,
            insert("s")
        );
        rules += &subrule("inf", "", &input, "", &output);
        ids += " inf";
    }
    rules += &format!(
        r#"<CompoundingRule id="cr"><Name>cmp</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="n0"/>{}<CopyFromInput index="h0"/></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
        any_run("h0"),
        any_run("n0"),
        insert("+"),
    );
    let phonology = if shape.phonology || shape.early_phonology {
        r#"<PhonologicalRuleDefinitions><PhonologicalRule id="pr"><Name>lower</Name><PhoneticInput><PhoneticSequence><Segment segment="c_u"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_o"/></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c_r"/><BoundaryMarker boundary="plus"/><Segment segment="c_m"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>"#
    } else {
        ""
    };
    let of_main = if shape.phonology {
        r#" phonologicalRules="pr""#
    } else {
        ""
    };
    let early = if shape.early_phonology {
        r#"<Stratum characterDefinitionTable="t" phonologicalRules="pr"><Name>Early</Name></Stratum>"#
    } else {
        ""
    };
    let surface = if shape.late {
        // Marked as a clitic so it does not mark `NonTemplate` and block stratum 0's final verb template.
        let rule = affix("lz", "+^0", false, r#" requiredMPRFeatures="m0""#, "").replace(
            r#"<MorphologicalRule id="lz""#,
            r#"<MorphologicalRule id="lz" isCliticRule="true""#,
        );
        format!(
            r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="lz"><Name>Surface</Name><MorphologicalRuleDefinitions>{rule}</MorphologicalRuleDefinitions></Stratum>"#
        )
    } else {
        r#"<Stratum characterDefinitionTable="t"><Name>Surface</Name></Stratum>"#.to_string()
    };
    let (families, of_family) = if shape.family {
        (
            r#"<Families><Family id="f">F</Family></Families>"#,
            r#"family="f""#,
        )
    } else {
        ("", "")
    };
    let entries = entry("regular", "taku", "")
        + &entry("listed", "pilo", r#"ruleFeatures="m0""#)
        + &entry("vowel", "kur", r#"ruleFeatures="m0""#)
        + &entry("both", "nesa", r#"ruleFeatures="m0 m1""#)
        + &entry("other", "lume", of_family);
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Fx</Name><PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech><HeadFeatures/>
<MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="m0">T0</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="m1">T1</MorphologicalPhonologicalRuleFeature>{features}<MorphologicalPhonologicalRuleFeatureGroup matchType="all" features="m0 m1"><Name>lexEntryInflTypes</Name></MorphologicalPhonologicalRuleFeatureGroup></MorphologicalPhonologicalRuleFeatures>
<CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="plus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition><BoundaryDefinition id="nul"><Representations><Representation>^0</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass><SegmentNaturalClass id="cons"><Name>C</Name>{consonants}</SegmentNaturalClass></NaturalClasses>
{phonology}<Strata>{early}<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="{ids}"{of_main}><Name>M</Name><MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions>
<AffixTemplates><AffixTemplate requiredPartsOfSpeech="v"><Name>T</Name><Slot optional="false" morphologicalRules="{slot}"><Name>s0</Name></Slot><Slot optional="false" morphologicalRules="mi"><Name>s1</Name></Slot></AffixTemplate></AffixTemplates>
<LexicalEntries>{entries}</LexicalEntries></Stratum>{surface}</Strata>{families}</Language></HermitCrabInput>"#
    )
}

fn load(shape: &Shape) -> Grammar {
    let xml = xml(shape);
    pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture: {e}\n{xml}"))
}

/// A grammar the check applies to, for the table's own tests.
pub(crate) fn gated_grammar() -> Grammar {
    load(&Shape::default())
}

/// The same grammar with more required sets than one word of bits holds.
pub(crate) fn many_sets_grammar() -> Grammar {
    load(&Shape {
        extra: 70,
        ..Shape::default()
    })
}

fn config(gate: bool) -> EngineConfig {
    EngineConfig::cli().with_switches(EngineSwitches {
        required_root_gate: gate,
        ..Default::default()
    })
}

fn pair(g: Grammar) -> (Morpher, Morpher) {
    let g = Arc::new(g);
    (config(true).build(g.clone()), config(false).build(g))
}

fn readings(out: &ParseOutcome) -> Vec<String> {
    assert!(
        !out.capped && !out.invalid_shape,
        "the parse did not finish"
    );
    let mut all: Vec<String> = out
        .analyses
        .iter()
        .map(|a| format!("{a:?}"))
        .chain(out.structured.iter().map(|a| format!("{a:?}")))
        .collect();
    all.sort();
    all
}

/// Each word has `count` readings with the check on and off, and they are the same ones.
fn reads(on: &Morpher, off: &Morpher, rows: &[(&str, usize)]) {
    for &(word, count) in rows {
        let want = readings(&off.parse_word(word));
        assert_eq!(off.parse_word(word).structured.len(), count, "{word}: off");
        assert_eq!(readings(&on.parse_word(word)), want, "{word}");
    }
}

const ROWS: [(&str, usize); 13] = [
    ("pilomi", 1),
    ("pilotami", 0),
    ("takutami", 1),
    ("takumi", 0),
    ("piloelmi", 1),
    ("mapilomi", 1),
    ("takuonmi", 1),
    ("takupilomi", 1),
    ("psilomi", 0),
    ("nesami", 2),
    ("nesaelmi", 2),
    ("lumepilomi", 1),
    ("pilolumetami", 1),
];

fn gated(g: &Grammar) -> usize {
    let cache = pg_rules::cache::RuleCache::build(g);
    (0..g.strata.len())
        .map(|s| required_root_rules(g, cache.facts(), StratumId(s as u8)).len())
        .sum()
}

/// `m1` is what `on` gives, so only the affix that requires `m0` is checked.
#[test]
fn a_word_with_no_root_of_the_type_is_read_alike_for_less_work() {
    let g = load(&Shape::default());
    assert_eq!(gated(&g), 1);
    let (on, off) = pair(g);
    reads(&on, &off, &ROWS);
    let (on, off) = (
        on.parse_word("takumi").work_steps,
        off.parse_word("takumi").work_steps,
    );
    assert!(on < off, "{on} on, {off} off");
}

/// `nesa` has both types, so each of the two checked affixes must find it.
#[test]
fn a_root_of_two_types_is_found_for_each_of_their_affixes() {
    let g = load(&Shape {
        plain_on: true,
        ..Shape::default()
    });
    assert_eq!(gated(&g), 2);
    let (on, off) = pair(g);
    reads(&on, &off, &[("nesami", 2), ("takuonmi", 0), ("pilomi", 1)]);
}

#[test]
fn an_infix_stops_the_check() {
    let g = load(&WITH_INFIX);
    assert_eq!(gated(&g), 0);
    let (on, off) = pair(g);
    let mut rows = ROWS;
    rows[8] = ("psilomi", 1);
    reads(&on, &off, &rows);
}

#[test]
fn the_root_is_matched_in_the_word_as_phonology_leaves_it() {
    let g = load(&Shape {
        phonology: true,
        ..Shape::default()
    });
    assert!(gated(&g) > 0);
    let (on, off) = pair(g);
    reads(
        &on,
        &off,
        &[("kormi", 1), ("kurmi", 0), ("kortami", 0), ("pilomi", 1)],
    );
}

#[test]
fn phonology_in_an_earlier_stratum_and_a_lexical_family_stop_the_check() {
    let early = Shape {
        early_phonology: true,
        ..Shape::default()
    };
    let family = Shape {
        family: true,
        ..Shape::default()
    };
    for (shape, words) in [
        (early, [("kurmi", 1), ("pilomi", 1)]),
        (family, [("pilomi", 1), ("lumetami", 1)]),
    ] {
        let g = load(&shape);
        assert_eq!(gated(&g), 0);
        let (on, off) = pair(g);
        reads(&on, &off, &words);
    }
}

const LATE: Shape = Shape {
    infix: false,
    phonology: false,
    early_phonology: false,
    family: false,
    plain_on: false,
    extra: 0,
    late: true,
};

/// The stratum of `lz` lists no root: the one it needs is in the stratum before.
#[test]
fn a_rule_finds_a_root_listed_in_an_earlier_stratum() {
    let g = load(&LATE);
    assert_eq!(gated(&g), 2);
    let (on, off) = pair(g);
    reads(&on, &off, &[("pilomi", 2), ("takutami", 1)]);
}

/// `sola` supplied to the affixes' stratum with the features of `pilo`, and both parsers over it.
fn supplied_sola(shape: &Shape) -> [Morpher; 2] {
    let g = Arc::new(load(shape));
    let mpr: MprSet = g.entries[1].mpr.clone();
    let root = SuppliedRoot {
        entry_id: "supplied".into(),
        realization_id: "supplied:0".into(),
        lexical_spelling: "sola".into(),
        gloss: String::new(),
        syn_fs: g.fs_interner.get(g.entries[1].syn_fs).clone(),
        mpr,
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![root]).expect("overlay"));
    [true, false].map(|gate| config(gate).build_with_overlay(g.clone(), overlay.clone()))
}

#[test]
fn a_supplied_root_of_the_type_is_not_refused() {
    let [on, off] = supplied_sola(&Shape::default());
    reads(&on, &off, &[("solami", 1)]);
}

#[test]
fn a_rule_finds_a_root_supplied_to_an_earlier_stratum() {
    let [on, off] = supplied_sola(&LATE);
    reads(&on, &off, &[("solami", 2)]);
}

struct Explains(bool);

impl Recorder for Explains {
    fn record(&self, _decision: Decision<'_>) {}

    fn wants_every_split(&self) -> bool {
        self.0
    }
}

/// A trace and a recorder that explains failures see every affix tried.
#[test]
fn a_trace_and_an_explaining_recorder_turn_the_check_off() {
    let (on, off) = pair(load(&Shape::default()));
    let traced = |m: &Morpher| {
        let sink = TreeTraceSink::new();
        let run = ParseRun::default().trace(&sink);
        let out = m.parse_word_run("takumi", &ParseOptions::default(), &run);
        (out.0.work_steps, trace_nodes(&sink))
    };
    assert_eq!(traced(&on), traced(&off));
    let recorded = |m: &Morpher, explains| {
        let recorder = Explains(explains);
        let run = ParseRun::default().observer(&recorder);
        m.parse_word_run("takumi", &ParseOptions::default(), &run)
            .0
            .work_steps
    };
    assert_eq!(recorded(&on, true), recorded(&off, true));
    assert_eq!(recorded(&on, false), on.parse_word("takumi").work_steps);
    assert!(recorded(&on, false) < recorded(&off, false));
}

/// Compound rules that give the feature or change their head, and realizational rules that give it, turn the check off for that feature.
#[test]
fn compound_and_realizational_rules_stop_the_check_for_the_feature() {
    let base = xml(&Shape::default());
    // Default grammar gates only z0 (m0); `on` already gives m1.
    let compound_prod = base.replace(
        r#"<CompoundingRule id="cr">"#,
        r#"<CompoundingRule id="cr" outputProdRestrictionsMprFeatures="m0">"#,
    );
    let compound_sub = base.replace(
        r#"</NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="n0"/>"#,
        r#"</NonHeadMorphologicalInput><MorphologicalOutput MPRFeatures="m0"><CopyFromInput index="n0"/>"#,
    );
    let compound_head = base.replace(
        &format!(
            r#"<HeadMorphologicalInput>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="n0"/>{}<CopyFromInput index="h0"/></MorphologicalOutput>"#,
            any_run("h0"),
            any_run("n0"),
            insert("+"),
        ),
        &format!(
            r#"<HeadMorphologicalInput><PhoneticSequence id="h1">{}</PhoneticSequence>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="n0"/>{}<CopyFromInput index="h1"/>{}<CopyFromInput index="h2"/></MorphologicalOutput>"#,
            ctx("cons"),
            any_run("h2"),
            any_run("n0"),
            insert("+"),
            insert("s"),
        ),
    );
    let rz = format!(
        r#"<RealizationalRule id="rz"><Name>rz</Name><MorphologicalSubrules><MorphologicalSubrule id="rz_a"><MorphologicalInput>{}</MorphologicalInput><MorphologicalOutput MPRFeatures="m0"><CopyFromInput index="rz_s"/>{}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></RealizationalRule>"#,
        any_run("rz_s"),
        insert("+re"),
    );
    let real_gives = base
        .replace(
            r#"morphologicalRules="el on ma cr""#,
            r#"morphologicalRules="el on ma cr rz""#,
        )
        .replace(
            "</MorphologicalRuleDefinitions>",
            &format!("{rz}</MorphologicalRuleDefinitions>"),
        );
    for (name, doc) in [
        ("compound_prod", compound_prod),
        ("compound_sub", compound_sub),
        ("compound_head", compound_head),
        ("real_gives", real_gives),
    ] {
        assert_ne!(doc, base, "{name}: xml transform did not match");
        let g = pg_grammar::load(&doc).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(gated(&g), 0, "{name}: expected check off");
        let (on, off) = pair(g);
        reads(&on, &off, &[("pilomi", 1), ("takumi", 0)]);
    }
}

fn trace_nodes(sink: &TreeTraceSink) -> usize {
    fn walk(sink: &TreeTraceSink, h: TraceHandle) -> usize {
        1 + sink
            .node(h)
            .children
            .iter()
            .map(|&c| walk(sink, c))
            .sum::<usize>()
    }
    walk(sink, sink.root().expect("a traced parse has a root"))
}

/// Guessed roots are in no table, and a partial reading needs no root for a missing affix.
#[test]
fn a_parse_that_guesses_or_asks_for_partials_costs_what_it_does_unchecked() {
    let xml = xml(&Shape::default()).replace(
        "<LexicalEntries>",
        &format!(
            "<LexicalEntries>{}",
            entry("pattern", "[Any]*", r#"ruleFeatures="m0""#)
        ),
    );
    let g = pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture: {e}"));
    let (on, off) = pair(g);
    let guess = ParseOptions {
        guess_root: true,
        ..Default::default()
    };
    let partials = ParseOptions {
        partials: 3,
        ..Default::default()
    };
    let (checked, unchecked) = (
        on.parse_word("takumi").work_steps,
        off.parse_word("takumi").work_steps,
    );
    assert!(checked < unchecked, "{checked} on, {unchecked} off");
    for opts in [guess, partials] {
        let (on, off) = (
            on.parse_word_opts("takumi", &opts),
            off.parse_word_opts("takumi", &opts),
        );
        assert_eq!(readings(&on), readings(&off));
        assert_eq!(on.work_steps, off.work_steps);
    }
}
