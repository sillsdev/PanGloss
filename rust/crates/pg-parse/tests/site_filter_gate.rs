//! The rewrite site filter against the same parser with it off and in its checking mode, on made-up grammars: random ones from a fixed seed (`SITE_FILTER_FUZZ_SEEDS` and `SITE_FILTER_FUZZ_LEN` widen the run) and the environment fixtures.

#![cfg(debug_assertions)]

use pg_parse::engine_config::{CacheSwitches, EngineConfig, EngineSwitches};
use pg_parse::Morpher;
use pg_rules::rewrite::site_filter::{checked_skips, SiteFilterMode};
use std::fmt::Write;
use std::sync::Arc;

const SEGMENTS: [char; 5] = ['k', 't', 'a', 'i', 'x'];

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % n as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    fn letters(&mut self, least: usize, most: usize) -> String {
        let n = least + self.below(most - least + 1);
        (0..n).map(|_| SEGMENTS[self.below(5)]).collect()
    }
}

/// One segment, class or variable context.
fn unit(r: &mut Rng, features: bool) -> String {
    match r.below(10) {
        0..=4 => format!("<Segment segment=\"c{}\"/>", SEGMENTS[r.below(5)]),
        5 | 6 => "<SimpleContext naturalClass=\"nV\"/>".into(),
        7 => "<SimpleContext naturalClass=\"nC\"/>".into(),
        8 => "<SimpleContext naturalClass=\"nH\"/>".into(),
        _ if features => variable(r, "any"),
        _ => "<SimpleContext naturalClass=\"any\"/>".into(),
    }
}

fn variable(r: &mut Rng, class: &str) -> String {
    let polarity = if r.chance(70) { "plus" } else { "minus" };
    format!("<SimpleContext naturalClass=\"{class}\"><AlphaVariables><AlphaVariable variableFeature=\"v\" polarity=\"{polarity}\"/></AlphaVariables></SimpleContext>")
}

/// An environment item: a unit, a boundary, or a repeated unit.
fn item(r: &mut Rng, features: bool) -> String {
    if r.chance(10) {
        return "<BoundaryMarker boundary=\"b\"/>".into();
    }
    let mut body = unit(r, features);
    let (min, max) = match r.below(12) {
        0 | 1 => (0, 1),
        2 => (0, -1),
        3 => (1, 2),
        4 => {
            body += &unit(r, features);
            (0, -1)
        }
        _ => return body,
    };
    format!("<OptionalSegmentSequence min=\"{min}\" max=\"{max}\">{body}</OptionalSegmentSequence>")
}

fn environment(r: &mut Rng, features: bool, side: &str) -> String {
    let edge = r.chance(12);
    let n = [0, 0, 1, 1, 1, 2, 3][r.below(7)];
    if n == 0 && !edge {
        return String::new();
    }
    let items: String = (0..n).map(|_| item(r, features)).collect();
    let condition = match (edge, side) {
        (false, _) => "",
        (true, "Left") => " initialBoundaryCondition=\"true\"",
        _ => " finalBoundaryCondition=\"true\"",
    };
    format!("<{side}Environment><PhoneticTemplate{condition}><PhoneticSequence>{items}</PhoneticSequence></PhoneticTemplate></{side}Environment>")
}

fn rule(r: &mut Rng, features: bool, id: usize) -> String {
    let order = [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ][r.below(3)];
    if r.chance(8) {
        let (a, b) = (SEGMENTS[r.below(5)], SEGMENTS[r.below(5)]);
        return format!("<MetathesisRule id=\"p{id}\" multipleApplicationOrder=\"{order}\" leftSwitch=\"p{id}b\" rightSwitch=\"p{id}a\"><Name>p{id}</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><Segment id=\"p{id}a\" segment=\"c{a}\"/><Segment id=\"p{id}b\" segment=\"c{b}\"/></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule>");
    }
    // Target and output widths: change, deletion, epenthesis, narrowing, expansion.
    let (from, to) = [
        (1, 1),
        (1, 1),
        (2, 2),
        (1, 0),
        (1, 0),
        (2, 0),
        (0, 1),
        (2, 1),
        (1, 2),
    ][r.below(9)];
    let agree = features && from == 1 && to == 1 && r.chance(30);
    let input: String = (0..from)
        .map(|_| {
            if agree {
                "<SimpleContext naturalClass=\"any\"/>".into()
            } else {
                unit(r, false)
            }
        })
        .collect();
    let mut subrules = String::new();
    for _ in 0..1 + usize::from(r.chance(30)) {
        let output: String = (0..to)
            .map(|_| {
                if agree {
                    variable(r, "any")
                } else if r.chance(75) {
                    format!("<Segment segment=\"c{}\"/>", SEGMENTS[r.below(5)])
                } else {
                    "<SimpleContext naturalClass=\"nH\"/>".into()
                }
            })
            .collect();
        let left = environment(r, features, "Left");
        let right = environment(r, features, "Right");
        write!(subrules, "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{output}</PhoneticSequence></PhoneticOutput><Environment>{left}{right}</Environment></PhonologicalSubrule>").unwrap();
    }
    let input = if from == 0 {
        String::new()
    } else {
        format!("<PhoneticInput><PhoneticSequence>{input}</PhoneticSequence></PhoneticInput>")
    };
    let variables = if features {
        "<VariableFeatures><VariableFeature id=\"v\" name=\"v\" phonologicalFeature=\"high\"/></VariableFeatures>"
    } else {
        ""
    };
    format!("<PhonologicalRule id=\"p{id}\" multipleApplicationOrder=\"{order}\"><Name>p{id}</Name>{variables}{input}<PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>")
}

fn affix(r: &mut Rng, id: usize) -> String {
    let boundary = if r.chance(50) { "+" } else { "" };
    let text = r.letters(1, 2);
    let any = "<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"any\"/></OptionalSegmentSequence>";
    let copy = format!("<CopyFromInput index=\"m{id}b\"/>");
    let output = if r.chance(50) {
        format!("{copy}<InsertSegments><PhoneticShape>{boundary}{text}</PhoneticShape></InsertSegments>")
    } else {
        format!("<InsertSegments><PhoneticShape>{text}{boundary}</PhoneticShape></InsertSegments>{copy}")
    };
    format!("<MorphologicalRule id=\"m{id}\"><Name>m{id}</Name><MorphologicalSubrules><MorphologicalSubrule id=\"m{id}s\"><MorphologicalInput><PhoneticSequence id=\"m{id}b\">{any}</PhoneticSequence></MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>m{id}</MorphemeId></MorphologicalRule>")
}

fn grammar(seed: u64) -> String {
    let r = &mut Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let features = r.chance(65);
    // An `x` that names fewer features than the rest matches more widely.
    let sparse = r.chance(30);
    let mut segments = String::new();
    // Vowel, high, back.
    for (c, values) in SEGMENTS
        .into_iter()
        .zip(["MPP", "MMM", "PMP", "PPM", "MMP"])
    {
        let mut lanes = String::new();
        if features {
            let named = if c == 'x' && sparse { 1 } else { 3 };
            for (feature, value) in ["vowel", "high", "back"]
                .iter()
                .zip(values.chars())
                .take(named)
            {
                write!(
                    lanes,
                    "<FeatureValue feature=\"{feature}\" symbolValues=\"{feature}{value}\"/>"
                )
                .unwrap();
            }
        }
        write!(segments, "<SegmentDefinition id=\"c{c}\"><Representations><Representation>{c}</Representation></Representations>{lanes}</SegmentDefinition>").unwrap();
    }
    let mut system = String::new();
    let mut classes =
        String::from("<FeatureNaturalClass id=\"any\"><Name>any</Name></FeatureNaturalClass>");
    if features {
        system.push_str("<PhonologicalFeatureSystem>");
        for f in ["vowel", "high", "back"] {
            write!(system, "<SymbolicFeature id=\"{f}\"><Name>{f}</Name><Symbols><Symbol id=\"{f}P\">+</Symbol><Symbol id=\"{f}M\">-</Symbol></Symbols></SymbolicFeature>").unwrap();
        }
        system.push_str("</PhonologicalFeatureSystem>");
        for (name, feature, value) in [
            ("nV", "vowel", "P"),
            ("nC", "vowel", "M"),
            ("nH", "high", "P"),
        ] {
            write!(classes, "<FeatureNaturalClass id=\"{name}\"><Name>{name}</Name><FeatureValue feature=\"{feature}\" symbolValues=\"{feature}{value}\"/></FeatureNaturalClass>").unwrap();
        }
    } else {
        for (name, members) in [("nV", "ai"), ("nC", "ktx"), ("nH", "ki")] {
            let members: String = members
                .chars()
                .map(|c| format!("<Segment segment=\"c{c}\"/>"))
                .collect();
            write!(classes, "<SegmentNaturalClass id=\"{name}\"><Name>{name}</Name>{members}</SegmentNaturalClass>").unwrap();
        }
    }
    let n_rules = 1 + r.below(3);
    let rules: String = (0..n_rules).map(|i| rule(r, features, i)).collect();
    let rule_ids: Vec<String> = (0..n_rules).map(|i| format!("p{i}")).collect();
    let n_affixes = 1 + r.below(2);
    let affixes: String = (0..n_affixes).map(|i| affix(r, i)).collect();
    let affix_ids: Vec<String> = (0..n_affixes).map(|i| format!("m{i}")).collect();
    let mut roots = String::new();
    for i in 0..3 {
        let shape = r.letters(1, 4);
        write!(roots, "<LexicalEntry id=\"e{i}\" partOfSpeech=\"n\"><Allomorphs><Allomorph id=\"a{i}\"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r{i}</MorphemeId></LexicalEntry>").unwrap();
    }
    format!("<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech><PartOfSpeech id=\"n\"><Name>n</Name></PartOfSpeech></PartsOfSpeech>{system}<CharacterDefinitionTable id=\"t\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"b\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses>{classes}</NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"{}\" phonologicalRules=\"{}\"><Name>s</Name><MorphologicalRuleDefinitions>{affixes}</MorphologicalRuleDefinitions><LexicalEntries>{roots}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>", affix_ids.join(" "), rule_ids.join(" "))
}

/// Every string over `letters` of at most `longest` of them.
fn words(letters: &[char], longest: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut from = 0;
    for _ in 0..longest {
        let to = all.len();
        for at in from..to {
            for &c in letters {
                let longer = format!("{}{c}", all[at]);
                all.push(longer);
            }
        }
        from = to;
    }
    all.split_off(1)
}

fn morpher(xml: &str, mode: SiteFilterMode) -> Morpher {
    let grammar = Arc::new(pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")));
    let switches = EngineSwitches {
        cache: CacheSwitches {
            site_filter: mode,
            ..CacheSwitches::production()
        },
        ..EngineSwitches::production()
    };
    EngineConfig::cli()
        .with_work_cap(400_000)
        .with_switches(switches)
        .build(grammar)
}

/// The words with a reading, after asserting that all three modes give the same readings.
fn compare(name: &str, xml: &str, words: &[String]) -> usize {
    let [off, on, check] = [
        SiteFilterMode::Off,
        SiteFilterMode::On,
        SiteFilterMode::Check,
    ]
    .map(|mode| morpher(xml, mode));
    let mut read = 0;
    for word in words {
        let without = off.parse_word(word);
        for (mode, with) in [("on", &on), ("check", &check)] {
            let with = with.parse_word(word);
            // A capped word's readings are partial, and the filter changes where the cap falls.
            if without.capped || with.capped {
                continue;
            }
            assert_eq!(
                with.analyses, without.analyses,
                "{name}, {mode}, {word}: {xml}"
            );
        }
        read += usize::from(!without.analyses.is_empty());
    }
    read
}

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .map_or(default, |v| v.parse().expect("a number"))
}

#[test]
fn random_grammars_parse_the_same_with_the_filter() {
    let seeds = setting("SITE_FILTER_FUZZ_SEEDS", 40);
    let words = words(&SEGMENTS, setting("SITE_FILTER_FUZZ_LEN", 3));
    let before = checked_skips();
    let read: usize = (0..seeds as u64)
        .map(|seed| compare(&format!("seed {seed}"), &grammar(seed), &words))
        .sum();
    let skips = checked_skips() - before;
    println!("{seeds} grammars, {read} words read, {skips} skips confirmed");
    assert!(
        skips > 100 * seeds as u64,
        "only {skips} skips were checked"
    );
    assert!(read > seeds, "only {read} words had a reading");
}

#[test]
fn environment_fixtures_parse_the_same_with_the_filter() {
    for xml in [
        include_str!("data/environment-empty-match/left-optional.xml"),
        include_str!("data/environment-empty-match/left-optional-after-deletion.xml"),
        include_str!("data/environment-empty-match/left-optional-at-word-start.xml"),
        include_str!("data/environment-empty-match/right-optional-after-deletion.xml"),
        include_str!("data/environment-widened-segment/two-changed-vowels.xml"),
        include_str!("data/alpha-optional-environment.xml"),
    ] {
        let grammar = pg_grammar::load(xml).expect("fixture loads");
        let letters: Vec<char> = "ktaixyz"
            .chars()
            .filter(|c| {
                let table = &grammar.char_tables[0];
                table.lookup_nfd(&c.to_string()).is_some()
            })
            .collect();
        compare("fixture", xml, &words(&letters, 4));
    }
}

/// A grammar of one stratum over `k t a i`: `rules` apply in order, `root` is its one root and `suffix` an optional suffix.
fn toy(rules: &[&str], root: &str, suffix: &str) -> String {
    let segments: String = ['k', 't', 'a', 'i']
        .iter()
        .map(|c| format!("<SegmentDefinition id=\"c{c}\"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"))
        .collect();
    let ids: Vec<String> = (0..rules.len()).map(|i| format!("p{i}")).collect();
    let rules: String = rules
        .iter()
        .enumerate()
        .map(|(i, body)| format!("<PhonologicalRule id=\"p{i}\" multipleApplicationOrder=\"simultaneous\"><Name>p{i}</Name>{body}</PhonologicalRule>"))
        .collect();
    let affix = if suffix.is_empty() {
        String::new()
    } else {
        format!("<MorphologicalRule id=\"m\"><Name>m</Name><MorphologicalSubrules><MorphologicalSubrule id=\"ms\"><MorphologicalInput><PhoneticSequence id=\"mb\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"any\"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index=\"mb\"/><InsertSegments><PhoneticShape>{suffix}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>m</MorphemeId></MorphologicalRule>")
    };
    let affix_id = if suffix.is_empty() { "" } else { "m" };
    format!("<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech><PartOfSpeech id=\"n\"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id=\"t\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"b\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"any\"><Name>any</Name></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"{affix_id}\" phonologicalRules=\"{}\"><Name>s</Name><MorphologicalRuleDefinitions>{affix}</MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id=\"e\" partOfSpeech=\"n\"><Allomorphs><Allomorph id=\"a\"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>", ids.join(" "))
}

/// One segment, or a boundary for `+`.
fn segment(c: char) -> String {
    if c == '+' {
        "<BoundaryMarker boundary=\"b\"/>".into()
    } else {
        format!("<Segment segment=\"c{c}\"/>")
    }
}

/// A subrule rewriting to `to` (empty deletes) between `left` and `right`.
fn subrule(to: &str, left: &str, right: &str) -> String {
    let context = |side: &str, text: &str| {
        if text.is_empty() {
            return String::new();
        }
        let items: String = text.chars().map(segment).collect();
        format!("<{side}Environment><PhoneticTemplate><PhoneticSequence>{items}</PhoneticSequence></PhoneticTemplate></{side}Environment>")
    };
    let out: String = to.chars().map(segment).collect();
    format!("<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{out}</PhoneticSequence></PhoneticOutput><Environment>{}{}</Environment></PhonologicalSubrule>", context("Left", left), context("Right", right))
}

fn rewrite(from: char, subrules: &[String]) -> String {
    format!("<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{}</PhonologicalSubrules>", segment(from), subrules.concat())
}

/// The word has its reading, and the filter neither changes it nor skips a rule that would change the shape.
fn keeps_the_reading(name: &str, xml: &str, word: &str) {
    assert_eq!(compare(name, xml, &[word.to_owned()]), 1, "{name}: {xml}");
}

/// `k` becomes `t` before two `i`s, then every `i` is deleted: undoing the second rule first leaves one restored star, which the first rule's context has to read twice.
#[test]
fn a_restored_star_is_read_twice() {
    let before = rewrite('k', &[subrule("t", "", "ii")]);
    let delete = rewrite('i', &[subrule("", "", "")]);
    keeps_the_reading("star", &toy(&[&before, &delete], "kii", ""), "t");
}

/// `k` becomes `t` only before a morpheme boundary, which synthesis has to see.
#[test]
fn a_synthesis_context_reads_a_boundary() {
    let rule = rewrite('k', &[subrule("t", "", "+")]);
    keeps_the_reading("boundary", &toy(&[&rule], "k", "+a"), "ta");
}

/// Each of two deleted `i`s is the other's context, so neither subrule alone has a site on the surface form.
#[test]
fn joint_deletions_are_each_others_context() {
    let rule = rewrite('i', &[subrule("", "", "i"), subrule("", "i", "")]);
    keeps_the_reading("joint", &toy(&[&rule], "kiit", ""), "kt");
}
