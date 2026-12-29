//! An alpha variable that a rule's environment can bind from more than one segment: the parse finds every root that synthesis says gives the word, whether or not the class bound spans two identity words.

use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::LexEntryId;
use pg_parse::Morpher;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// `(representation, kind, voice, place, height)`.
const SEGMENTS: [[&str; 5]; 7] = [
    ["a", "v", "p", "none", "low"],
    ["o", "v", "p", "none", "mid"],
    ["u", "v", "p", "none", "high"],
    ["p", "c", "m", "lab", "none"],
    ["b", "c", "p", "lab", "none"],
    ["d", "c", "p", "cor", "none"],
    ["t", "c", "m", "cor", "none"],
];

/// Left environments of the harmony rule: `C` is the class {d t}, `S` any stop, `?` makes a node optional, `@` binds the variable.
const LEFTS: [&str; 8] = [
    "C@", "C? C@", "C@ C?", "C? C? C@", "C? C@ C?", "C@ C@?", "S? S C@", "S S? C@",
];
const DELETIONS: [&[[&str; 2]]; 3] = [&[["t", "d"]], &[["d", "t"]], &[["t", "d"], ["d", "t"]]];

fn context(class: &str, polarity: Option<&str>) -> String {
    let variable = polarity.map_or_else(String::new, |p| {
        format!(r#"<AlphaVariables><AlphaVariable variableFeature="alpha" polarity="{p}"/></AlphaVariables>"#)
    });
    format!(r#"<SimpleContext naturalClass="{class}">{variable}</SimpleContext>"#)
}

fn template(nodes: &str) -> String {
    format!("<PhoneticTemplate><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate>")
}

/// `split` puts `d` and `t` in different identity words; with no `polarity` the compiled matcher tests the class, not the binding walk.
fn grammar(left: &str, polarity: Option<&str>, deletions: &[[&str; 2]], split: bool) -> String {
    let value = |feature: &str, symbol: &str| {
        format!(r#"<FeatureValue feature="{feature}" symbolValues="{feature}_{symbol}"/>"#)
    };
    let mut segments = String::new();
    for [rep, kind, voice, place, height] in SEGMENTS {
        if split && rep == "t" {
            for n in 0..60 {
                let filler = char::from_u32(0x4E00 + n).expect("a CJK ideograph");
                segments += &format!(
                    r#"<SegmentDefinition id="filler{n}"><Representations><Representation>{filler}</Representation></Representations>{}</SegmentDefinition>"#,
                    value("kind", "f")
                );
            }
        }
        segments += &format!(
            r#"<SegmentDefinition id="c{rep}"><Representations><Representation>{rep}</Representation></Representations>{}{}{}{}</SegmentDefinition>"#,
            value("kind", kind),
            value("voice", voice),
            value("place", place),
            value("height", height)
        );
    }
    let features: String = [
        ("kind", &["c", "v", "f"][..]),
        ("voice", &["p", "m"]),
        ("place", &["lab", "cor", "none"]),
        ("height", &["low", "mid", "high", "none"]),
    ]
    .iter()
    .map(|(name, symbols)| {
        let symbols: String = symbols
            .iter()
            .map(|s| format!(r#"<Symbol id="{name}_{s}">{s}</Symbol>"#))
            .collect();
        format!(r#"<SymbolicFeature id="{name}"><Name>{name}</Name><Symbols>{symbols}</Symbols></SymbolicFeature>"#)
    })
    .collect();
    let left_nodes: String = left
        .split(' ')
        .map(|node| {
            let class = if node.starts_with('S') {
                "ncStop"
            } else {
                "ncSplit"
            };
            let variable = polarity.and(node.contains('@').then_some("plus"));
            let bound = context(class, variable);
            if node.ends_with('?') {
                format!(
                    r#"<OptionalSegmentSequence min="0" max="1">{bound}</OptionalSegmentSequence>"#
                )
            } else {
                bound
            }
        })
        .collect();
    let variables = polarity.map_or("", |_| {
        r#"<VariableFeatures><VariableFeature id="alpha" name="&#945;" phonologicalFeature="voice"/></VariableFeatures>"#
    });
    let mut rules = format!(
        r#"<PhonologicalRule id="prHarm"><Name>harm</Name>{variables}<PhoneticInput><PhoneticSequence><Segment segment="co"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="cu"/></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment>{}</LeftEnvironment><RightEnvironment>{}</RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        template(&left_nodes),
        template(&context("ncStop", polarity))
    );
    let mut order = "prHarm".to_string();
    for (n, [target, before]) in deletions.iter().enumerate() {
        rules += &format!(
            r#"<PhonologicalRule id="prDrop{n}"><Name>drop{n}</Name><PhoneticInput><PhoneticSequence><Segment segment="c{target}"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput/><Environment><LeftEnvironment>{}</LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
            template(&format!(r#"<Segment segment="c{before}"/>"#))
        );
        order += &format!(" prDrop{n}");
    }
    let entries: String = roots()
        .iter()
        .map(|r| {
            format!(r#"<LexicalEntry id="e{r}" partOfSpeech="posN"><Allomorphs><Allomorph id="a{r}"><PhoneticShape>{r}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{r}</MorphemeId><Gloss>{r}</Gloss></LexicalEntry>"#)
        })
        .collect();
    format!(
        r#"<HermitCrabInput><Language><Name>Rebinding</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>{features}</PhonologicalFeatureSystem><CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="ncSplit"><Name>Split</Name><Segment segment="cd"/><Segment segment="ct"/></SegmentNaturalClass><FeatureNaturalClass id="ncStop"><Name>Stop</Name><FeatureValue feature="kind" symbolValues="kind_c"/></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="tbl" morphologicalRuleOrder="unordered" phonologicalRules="{order}"><Name>Main</Name><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
    )
}

/// `a`, a cluster of one to three of `d` and `t`, `o`, a stop.
fn roots() -> Vec<String> {
    let mut clusters: Vec<String> = vec![String::new()];
    let mut roots = Vec::new();
    for _ in 0..3 {
        clusters = clusters
            .iter()
            .flat_map(|c| ["d", "t"].map(|s| format!("{c}{s}")))
            .collect();
        for cluster in &clusters {
            roots.extend(["p", "b", "d", "t"].map(|last| format!("a{cluster}o{last}")));
        }
    }
    roots
}

/// Each surface synthesis gives, with the roots it gives it from, and each surface's parses.
type Answers = BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>;

fn answers(xml: &str) -> Answers {
    let g = Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    let morpher = Morpher::new(g, usize::MAX);
    let mut answers = Answers::new();
    for (entry, root) in roots().iter().enumerate() {
        for surface in morpher.generate_words(LexEntryId(entry as u32), &[], FeatureStruct::EMPTY) {
            answers.entry(surface).or_default().0.insert(root.clone());
        }
    }
    for (surface, (_, parsed)) in &mut answers {
        let outcome = morpher.parse_word(surface);
        *parsed = outcome
            .analyses
            .iter()
            .map(|(morphemes, _)| morphemes.clone())
            .collect();
    }
    answers
}

#[test]
fn every_root_synthesis_gives_is_parsed_back_with_the_class_split_or_not() {
    let mut missed = Vec::new();
    for left in LEFTS {
        for polarity in [Some("plus"), Some("minus"), None] {
            for deletions in DELETIONS {
                let of = |split| answers(&grammar(left, polarity, deletions, split));
                let (unsplit, split) = (of(false), of(true));
                let case = format!("left `{left}`, {polarity:?}, deletions {deletions:?}");
                assert_eq!(unsplit, split, "{case}");
                for (surface, (from, parsed)) in &unsplit {
                    for root in from.difference(parsed) {
                        missed.push(format!("{case}: {root} -> {surface}"));
                    }
                }
            }
        }
    }
    assert!(
        missed.is_empty(),
        "{} missed, first {:?}",
        missed.len(),
        &missed[..missed.len().min(8)]
    );
}
