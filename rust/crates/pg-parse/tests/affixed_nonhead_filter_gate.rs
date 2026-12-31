//! The lexicon filter of the affixed non-head pass changes work only: with it on and off every word of small invented grammars has the same analyses and the same capped flag, over affix kinds the filter follows (suffix, prefix, circumfix, null) and kinds it must leave to the full search (infix, reduplication, truncation, modification, restored optional parts).

use std::fmt::Write as _;
use std::sync::Arc;

use pg_grammar_model::model::{Grammar, MRuleId, MprSet, StratumId, TemplateId};
use pg_parse::engine_config::{CacheSwitches, EngineConfig, EngineSwitches};
use pg_parse::{
    Morpher, ParseOptions, ParseOutcome, ParseRun, RootAuthority, SuppliedRoot, SuppliedRootOverlay,
};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::stratum::RuleRef;
use pg_rules::trace::TreeTraceSink;

/// One affix allomorph: its class limit, its input parts, and its output as part numbers (`~n` modifies part n into a `t`) and literals.
type Allomorph = (
    &'static str,
    &'static [&'static str],
    &'static [&'static str],
);

/// The affixes of a grammar, each a list of allomorphs and one slot of its non-final template.
type Affixes = &'static [&'static [Allomorph]];

const STEM: &[&str] = &["*"];

const PLAIN: Affixes = &[
    &[("A", STEM, &["0", "p"]), ("B", STEM, &["0", "at"])],
    &[("", STEM, &["0", "t"])],
];
const PREFIXES: Affixes = &[
    &[("", STEM, &["ta", "0"])],
    &[("", STEM, &["0", "t"]), ("B", STEM, &["a", "0"])],
];
const CIRCUMFIX: Affixes = &[
    &[("", STEM, &["t", "0", "a"])],
    &[("", STEM, &["0", "p"])],
    &[("A", STEM, &["a", "0"])],
];
const NULLS: Affixes = &[
    &[("A", STEM, &["0"]), ("B", STEM, &["0", "p"])],
    &[("", STEM, &["0"])],
    &[("", STEM, &["0", "a"])],
];
const INFIX: Affixes = &[
    &[("", &["C", "*"], &["0", "a", "1"])],
    &[("", STEM, &["0", "t"])],
];
const REDUPLICATION: Affixes = &[
    &[("", &["C V", "?*"], &["0", "0", "1"])],
    &[("", STEM, &["0", "p"])],
];
const TRUNCATION: Affixes = &[
    &[("", &["*", "C"], &["0", "a"])],
    &[("", STEM, &["0", "t"])],
];
const MODIFICATION: Affixes = &[
    &[("", &["*", "D"], &["0", "~1"])],
    &[("", STEM, &["0", "a"])],
];
const RESTORED: Affixes = &[
    &[("", &["*", "(C)"], &["0", "1", "a"])],
    &[("", STEM, &["t", "0"])],
];
const PARTS: Affixes = &[
    &[("", &["C", "?*", "V"], &["0", "1", "2", "t"])],
    &[("", &["*", "C"], &["1", "0"])],
];

/// One letter each, so a word of five letters has room for the third affix that the bound refuses.
const THREE: Affixes = &[
    &[("", STEM, &["0", "p"])],
    &[("", STEM, &["0", "t"])],
    &[("", STEM, &["0", "a"])],
];

/// Affixes with a doubled segment, so one deletion star can stand for both copies.
const DOUBLED: Affixes = &[
    &[("", STEM, &["0", "tt"])],
    &[("", STEM, &["att", "0"])],
    &[("", STEM, &["0", "p"])],
];

const GRAMMARS: [(&str, Affixes); 12] = [
    ("plain", PLAIN),
    ("prefixes", PREFIXES),
    ("circumfix", CIRCUMFIX),
    ("nulls", NULLS),
    ("infix", INFIX),
    ("reduplication", REDUPLICATION),
    ("truncation", TRUNCATION),
    ("modification", MODIFICATION),
    ("restored", RESTORED),
    ("parts", PARTS),
    ("three", THREE),
    ("doubled", DOUBLED),
];

/// The phonology a grammar gets: none on a featureless table, none on a featured one, a deletion of one segment, one of any number of copies, an epenthesis, and a change that leaves a `t` ambiguous.
const PHONOLOGIES: [&str; 6] = [
    "featureless",
    "none",
    "optional",
    "star",
    "inserted",
    "changed",
];

fn pattern(spec: &str) -> String {
    let class = |c: &str| format!(r#"<SimpleContext naturalClass="nc{c}" />"#);
    spec.split(' ')
        .map(|part| match part {
            "*" => format!(
                r#"<OptionalSegmentSequence min="1" max="-1">{}</OptionalSegmentSequence>"#,
                class("Any")
            ),
            "?*" => format!(
                r#"<OptionalSegmentSequence min="0" max="-1">{}</OptionalSegmentSequence>"#,
                class("Any")
            ),
            "(C)" => format!(
                r#"<OptionalSegmentSequence min="0" max="1">{}</OptionalSegmentSequence>"#,
                class("C")
            ),
            c => class(c),
        })
        .collect()
}

/// By affix, the part of speech it takes and the one it makes, in a grammar whose derivation changes them.
const CHANGES: [(&str, &str); 3] = [("V", "N"), ("N", "V"), ("A", "V")];

fn affix_rule(id: usize, allomorphs: &[Allomorph], mixed: bool) -> String {
    let (from, to) = if mixed { CHANGES[id] } else { ("N", "N") };
    let mut subrules = String::new();
    for (k, (class, parts, output)) in allomorphs.iter().enumerate() {
        let limit = if class.is_empty() {
            String::new()
        } else {
            format!(r#" requiredMPRFeatures="m{class}""#)
        };
        let input: String = parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                format!(
                    r#"<PhoneticSequence id="r{id}_{k}_{i}">{}</PhoneticSequence>"#,
                    pattern(p)
                )
            })
            .collect();
        let action = |a: &&str| match a.strip_prefix('~') {
            Some(i) => format!(
                r#"<ModifyFromInput index="r{id}_{k}_{i}"><SimpleContext naturalClass="ncT" /></ModifyFromInput>"#
            ),
            None if a.parse::<usize>().is_ok() => {
                format!(r#"<CopyFromInput index="r{id}_{k}_{a}" />"#)
            }
            None => format!("<InsertSegments><PhoneticShape>{a}</PhoneticShape></InsertSegments>"),
        };
        let output: String = output.iter().map(action).collect();
        write!(
            subrules,
            r#"<MorphologicalSubrule id="s{id}_{k}"><MorphologicalInput{limit}>{input}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule>"#
        )
        .expect("a string takes any write");
    }
    format!(
        r#"<MorphologicalRule id="r{id}" requiredPartsOfSpeech="pos{from}" outputPartOfSpeech="pos{to}"><Name>r{id}</Name><MorphologicalSubrules>{subrules}</MorphologicalSubrules>{GENITIVE}<MorphemeId>AFF{id}</MorphemeId></MorphologicalRule>"#
    )
}

const GENITIVE: &str = r#"<OutputHeadFeatures><FeatureValue feature="case" symbolValues="gen" /></OutputHeadFeatures>"#;

/// Form, inflection class, stem name, and the part of speech in a grammar whose derivation changes it.
const ROOTS: [(&str, &str, &str, &str); 11] = [
    ("a", "A", "", "N"),
    ("pa", "A", "", "N"),
    ("ta", "B", "", "V"),
    ("at", "A", "", "V"),
    ("tap", "B", "", "N"),
    ("pata", "A", "", "A"),
    ("tat", "B", "", "N"),
    ("ap", "B", r#" stemName="snGen""#, "V"),
    ("kad", "A", "", "N"),
    ("ppa", "A", "", "V"),
    ("ad", "B", "", "N"),
];

/// What the affixes are: slot rules of a non-final template, derivational rules of one part of speech, or derivational rules that change it, with an irregular form that blocks a derived one, or both: the last affix derivational and the rest slot rules, the first of them required.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Inflect,
    Derive,
    DeriveMixed,
    Both,
}

/// `joins`: how the compound's output puts non-head `n` and head `h` together.
fn xml(affixes: Affixes, phonology: &str, joins: &[&str], options: &str, kind: Kind) -> String {
    // How many of the affixes are slot rules; the rest are derivational.
    let slotted = match kind {
        Kind::Inflect => affixes.len(),
        Kind::Derive | Kind::DeriveMixed => 0,
        Kind::Both => affixes.len() - 1,
    };
    let mixed = kind == Kind::DeriveMixed;
    let segment = |s: &str, cons: &str, high: &str, front: &str| {
        let features = if phonology == "featureless" {
            String::new()
        } else {
            format!(
                r#"<FeatureValue feature="cons" symbolValues="cons{cons}" /><FeatureValue feature="high" symbolValues="high{high}" /><FeatureValue feature="front" symbolValues="front{front}" />"#
            )
        };
        format!(
            r#"<SegmentDefinition id="c{s}"><Representations><Representation>{s}</Representation></Representations>{features}</SegmentDefinition>"#
        )
    };
    let system = if phonology == "featureless" {
        String::new()
    } else {
        let feature = |f: &str| {
            format!(
                r#"<SymbolicFeature id="{f}"><Name>{f}</Name><Symbols><Symbol id="{f}P">+</Symbol><Symbol id="{f}M">-</Symbol></Symbols></SymbolicFeature>"#
            )
        };
        format!(
            "<PhonologicalFeatureSystem>{}{}{}</PhonologicalFeatureSystem>",
            feature("cons"),
            feature("high"),
            feature("front")
        )
    };
    let class = |id: &str, members: &str| {
        let members: String = members
            .chars()
            .map(|c| format!(r#"<Segment segment="c{c}" />"#))
            .collect();
        format!(
            r#"<SegmentNaturalClass id="nc{id}"><Name>{id}</Name>{members}</SegmentNaturalClass>"#
        )
    };
    // A `t` is lost after a vowel (at most one copy at a place), or after a vowel or another `t` (any number); an `a` comes between two `p`s; a `d` is a `t` after a vowel.
    let class_ref = |c: &str| format!(r#"<SimpleContext naturalClass="nc{c}" />"#);
    let segment_ref = |c: &str| format!(r#"<Segment segment="c{c}" />"#);
    let phonological = match phonology {
        "optional" => Some((segment_ref("t"), String::new(), class_ref("V"), "")),
        "star" => Some((segment_ref("t"), String::new(), class_ref("AT"), "")),
        "inserted" => Some((String::new(), segment_ref("a"), segment_ref("p"), "p")),
        "changed" => Some((segment_ref("d"), class_ref("T"), class_ref("V"), "")),
        _ => None,
    };
    let (rules, rule_ref) = match phonological {
        Some((input, output, left, right)) => {
            let sequence = |s: String| {
                if s.is_empty() {
                    s
                } else {
                    format!("<PhoneticSequence>{s}</PhoneticSequence>")
                }
            };
            let right = if right.is_empty() {
                String::new()
            } else {
                format!(
                    "<RightEnvironment><PhoneticTemplate>{}</PhoneticTemplate></RightEnvironment>",
                    sequence(segment_ref(right))
                )
            };
            (
                format!(
                    r#"<PhonologicalRuleDefinitions><PhonologicalRule id="phon" multipleApplicationOrder="leftToRightIterative"><Name>phon</Name><PhoneticInput>{}</PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput>{}</PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate>{}</PhoneticTemplate></LeftEnvironment>{right}</Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>"#,
                    sequence(input),
                    sequence(output),
                    sequence(left)
                ),
                r#" phonologicalRules="phon""#,
            )
        }
        None => (String::new(), ""),
    };
    let any = pattern("*");
    let compounds: String = joins
        .iter()
        .enumerate()
        .map(|(i, join)| {
            let output: String = join
                .chars()
                .map(|c| match c {
                    'n' => format!(r#"<CopyFromInput index="n{i}" />"#),
                    'h' => format!(r#"<CopyFromInput index="h{i}" />"#),
                    link => format!("<InsertSegments><PhoneticShape>{link}</PhoneticShape></InsertSegments>"),
                })
                .collect();
            format!(r#"<CompoundingRule id="cr{i}" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN" {options}><Name>cr{i}</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="h{i}">{any}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="n{i}">{any}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#)
        })
        .collect();
    let ids = |prefix: &str, n: usize| {
        (0..n)
            .map(|i| format!("{prefix}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let affix_rules: String = affixes
        .iter()
        .enumerate()
        .map(|(i, a)| affix_rule(i, a, mixed))
        .collect();
    // A whole word needs a template that may end it; its one ending is a letter no tested word has.
    let affix_rules = affix_rules + &affix_rule(9, &[("", STEM, &["0", "k"])], false);
    let mut ordinary = ids("cr", joins.len());
    for i in slotted..affixes.len() {
        write!(ordinary, " r{i}").expect("a string takes any write");
    }
    let slots: String = (0..slotted)
        .map(|i| {
            format!(
                r#"<Slot morphologicalRules="r{i}" optional="{}"><Name>slot{i}</Name></Slot>"#,
                kind != Kind::Both || i > 0
            )
        })
        .collect();
    let templates = if slotted == 0 {
        String::new()
    } else {
        format!(
            r#"<AffixTemplates><AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>First</Name>{slots}</AffixTemplate><AffixTemplate requiredPartsOfSpeech="posN"><Name>Whole</Name><Slot morphologicalRules="r9" optional="true"><Name>end</Name></Slot></AffixTemplate></AffixTemplates>"#
        )
    };
    let speech = |pos: &'static str| if mixed { pos } else { "N" };
    let mut entries: String = ROOTS
        .iter()
        .map(|(form, class, stem_name, pos)| (form, class, stem_name, speech(pos), if mixed && *form == "ta" { r#" family="fam""# } else { "" }))
        .map(|(form, class, stem_name, pos, family)| format!(r#"<LexicalEntry id="e_{form}" partOfSpeech="pos{pos}" ruleFeatures="m{class}"{family}><Allomorphs><Allomorph id="a_{form}"{stem_name}><PhoneticShape>{form}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{form}</MorphemeId></LexicalEntry>"#))
        .collect();
    let mut families = "";
    if mixed {
        families = r#"<Families><Family id="fam">F</Family></Families>"#;
        entries += r#"<LexicalEntry id="e_aat" partOfSpeech="posN" family="fam"><AssignedHeadFeatures><FeatureValue feature="case" symbolValues="gen" /></AssignedHeadFeatures><Allomorphs><Allomorph id="a_aat"><PhoneticShape>aat</PhoneticShape></Allomorph></Allomorphs><MorphemeId>aat</MorphemeId></LexicalEntry>"#;
    }
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd"><HermitCrabInput><Language><Name>Invented</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech><PartOfSpeech id="posA"><Name>A</Name></PartOfSpeech></PartsOfSpeech>{system}<HeadFeatures><SymbolicFeature id="case"><Name>case</Name><Symbols><Symbol id="nom">nom</Symbol><Symbol id="gen">gen</Symbol></Symbols></SymbolicFeature></HeadFeatures><MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mA">A</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="mB">B</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><StemNames><StemName id="snGen" partsOfSpeech="posN"><Name>gen</Name><Regions><Region><AssignedHeadFeatures><FeatureValue feature="case" symbolValues="gen" /></AssignedHeadFeatures></Region></Regions></StemName></StemNames><CharacterDefinitionTable id="table1"><Name>Main</Name><SegmentDefinitions>{}{}{}{}{}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses>{}{}{}{}{}{}</NaturalClasses>{families}{rules}<Strata><Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered"{rule_ref} morphologicalRules="{ordinary}"><Name>Main</Name><MorphologicalRuleDefinitions>{compounds}{affix_rules}</MorphologicalRuleDefinitions>{templates}<LexicalEntries>{entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        segment("p", "P", "M", "M"),
        segment("t", "P", "M", "P"),
        segment("d", "P", "P", "P"),
        segment("k", "P", "P", "M"),
        segment("a", "M", "M", "M"),
        class("Any", "ptdka"),
        class("C", "ptdk"),
        class("V", "a"),
        class("D", "d"),
        class("T", "t"),
        class("AT", "at"),
    )
}

/// A limit on the non-head: its root must be of one inflection class.
const RESTRICTED: &str = r#"nonHeadProdRestrictionsMprFeatures="mA""#;

/// The grammar with the option on its compound rules, and the same without it.
fn load(
    affixes: Affixes,
    phonology: &str,
    joins: &[&str],
    kind: Kind,
    restriction: &str,
) -> [Arc<Grammar>; 2] {
    let option = match kind {
        Kind::Inflect => r#"inflectBeforeCompounding="true""#,
        Kind::Derive | Kind::DeriveMixed => r#"deriveBeforeCompounding="true""#,
        Kind::Both => r#"inflectBeforeCompounding="true" deriveBeforeCompounding="true""#,
    };
    [option, ""].map(|option| {
        let option = format!("{option} {restriction}");
        let xml = xml(affixes, phonology, joins, &option, kind);
        let g = pg_grammar::load(&xml);
        Arc::new(g.unwrap_or_else(|e| panic!("{phonology} {kind:?}: {e:?}")))
    })
}

fn morpher(g: &Arc<Grammar>, filter: bool) -> Morpher {
    config(filter).build(Arc::clone(g))
}

fn config(filter: bool) -> EngineConfig {
    EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                affixed_non_head_filter: filter,
                ..CacheSwitches::default()
            },
            ..Default::default()
        })
}

/// Every string over `letters` of 2 to `longest` letters.
fn strings(letters: &str, longest: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut level = vec![String::new()];
    for length in 1..=longest {
        level = level
            .iter()
            .flat_map(|w| letters.chars().map(move |c| format!("{w}{c}")))
            .collect();
        if length > 1 {
            out.extend(level.iter().cloned());
        }
    }
    out
}

/// What `compare` saw: words an affixed non-head gave a reading, words both runs reported capped, and the steps with the filter and without.
#[derive(Default)]
struct Seen {
    found: usize,
    capped: usize,
    steps: usize,
    full_steps: usize,
}

/// The readings as a sorted list: a candidate that would have failed can stand first among words of one shape, so dropping it early may reorder the rest.
fn readings(outcome: &ParseOutcome) -> Vec<String> {
    let analyses = outcome.analyses.iter().map(|a| format!("{a:?}"));
    let structured = outcome.structured.iter().map(|a| format!("{a:?}"));
    let mut out: Vec<String> = analyses.chain(structured).collect();
    out.sort();
    out
}

/// The readings of `before` that `after` does not have.
fn lost(before: &ParseOutcome, after: &ParseOutcome) -> Vec<String> {
    let kept = readings(after);
    let mut out = readings(before);
    out.retain(|reading| !kept.contains(reading));
    out
}

/// Holds the filter to the full search over `words`, and both to `bare`, the parser without the option: an option adds readings and never takes one away.
fn compare(name: &str, [on, off, bare]: [&Morpher; 3], words: &[String]) -> Seen {
    let mut seen = Seen::default();
    let options = ParseOptions::default();
    for word in words {
        let a = on.parse_word_opts(word, &options);
        let b = off.parse_word_opts(word, &options);
        assert_eq!(readings(&a), readings(&b), "{name}: {word}");
        assert_eq!(a.capped, b.capped, "{name}: {word}: capped");
        seen.steps += a.work_steps;
        seen.full_steps += b.work_steps;
        seen.capped += usize::from(a.capped);
        let without = bare.parse_word_opts(word, &options);
        assert_eq!(lost(&without, &a), [""; 0], "{name}: {word}: lost");
        seen.found += usize::from(a.analyses.len() > without.analyses.len());
    }
    seen
}

/// Compares every grammar of `kind` over all short words, and returns how many words were capped in all.
fn sweep(kind: Kind) -> usize {
    // Only the third affix needs five letters; every grammar was also run over them all once (the research note).
    let (words, short) = (strings("pta", 5), strings("pta", 4));
    let (mut found, mut capped, mut steps, mut full_steps) = (0, 0, 0, 0);
    for (name, affixes) in GRAMMARS {
        for phonology in PHONOLOGIES {
            let words = match (name, phonology) {
                ("three", "none") => &words,
                _ => &short,
            };
            // The non-head first, last, before a linking segment that the split takes off, and under two rules at once.
            for joins in [&["nh"][..], &["hn"], &["nah"], &["nh", "hn"]] {
                if joins != ["nh"] && phonology != "none" {
                    continue;
                }
                let restriction = if joins == ["hn"] { RESTRICTED } else { "" };
                let label = format!("{name}, {phonology}, {joins:?}, {kind:?}");
                let [g, bare] = load(affixes, phonology, joins, kind, restriction);
                let parsers = [morpher(&g, true), morpher(&g, false), morpher(&bare, true)];
                let seen = compare(&label, parsers.each_ref(), words);
                // Few of these short words hold a member whose derivation ends in the right part of speech.
                assert!(
                    seen.found > 0 || kind == Kind::DeriveMixed,
                    "{label}: no affixed non-head was found"
                );
                found += seen.found;
                capped += seen.capped;
                steps += seen.steps;
                full_steps += seen.full_steps;
            }
        }
    }
    assert!(found > 0, "{kind:?}: no affixed non-head was found");
    assert!(steps < full_steps, "{kind:?}: {steps} against {full_steps}");
    capped
}

#[test]
fn inflected_first_members_read_the_same_with_the_filter_on_and_off() {
    assert!(sweep(Kind::Inflect) > 0, "the bound was never reached");
}

#[test]
fn derived_first_members_read_the_same_with_the_filter_on_and_off() {
    assert!(sweep(Kind::Derive) > 0, "the bound was never reached");
}

#[test]
fn derivation_that_changes_the_part_of_speech_reads_the_same_with_the_filter_on_and_off() {
    sweep(Kind::DeriveMixed);
}

#[test]
fn members_inflected_and_derived_read_the_same_with_the_filter_on_and_off() {
    assert!(sweep(Kind::Both) > 0, "the bound was never reached");
}

#[test]
fn an_affixed_member_does_not_hide_the_bare_member_of_its_root() {
    // Undoing the deletion lets one head shape follow the bare root and the same root with its affix.
    let [g, bare] = load(PLAIN, "optional", &["nh"], Kind::Inflect, "");
    let without = morpher(&bare, true).parse_word_opts("aa", &ParseOptions::default());
    assert!(without.analyses.len() > 3, "{:?}", without.analyses);
    for filter in [true, false] {
        let with = morpher(&g, filter).parse_word_opts("aa", &ParseOptions::default());
        assert_eq!(lost(&without, &with), [""; 0], "filter {filter}");
    }
}

#[test]
fn supplied_roots_read_the_same_with_the_filter_on_and_off() {
    let words = strings("pta", 5);
    for kind in [Kind::Inflect, Kind::Derive, Kind::Both] {
        let [g, bare] = load(PLAIN, "none", &["nh"], kind, "");
        let build = |g: &Arc<Grammar>, filter| {
            let root = SuppliedRoot {
                entry_id: "tta".into(),
                realization_id: "tta:sig0".into(),
                lexical_spelling: "tta".into(),
                gloss: String::new(),
                syn_fs: pg_featstruct::FeatureStruct::EMPTY,
                mpr: MprSet::EMPTY,
                stratum: StratumId(0),
                authority: RootAuthority::Supplied,
            };
            let overlay = SuppliedRootOverlay::build(g, vec![root]).expect("overlay");
            config(filter).build_with_overlay(Arc::clone(g), Arc::new(overlay))
        };
        let parsers = [build(&g, true), build(&g, false), build(&bare, true)];
        assert!(compare("supplied", parsers.each_ref(), &words).found > 0);
        let supplied_first = parsers[0].parse_word_opts("ttapa", &ParseOptions::default());
        assert!(!supplied_first.analyses.is_empty());
    }
}

struct Listener;

impl Recorder for Listener {
    fn record(&self, _decision: Decision<'_>) {}
}

#[test]
fn an_observed_parse_answers_and_spends_as_an_ordinary_one() {
    let options = ParseOptions::default();
    for kind in [Kind::Inflect, Kind::Derive, Kind::Both] {
        for restriction in ["", RESTRICTED] {
            let [g, _] = load(PLAIN, "star", &["nh"], kind, restriction);
            let parser = morpher(&g, true);
            for word in strings("pta", 4) {
                let plain = parser.parse_word_opts(&word, &options);
                let run = ParseRun::default().observer(&Listener);
                let observed = parser.parse_word_run(&word, &options, &run).0;
                assert_eq!(plain.analyses, observed.analyses, "{word}");
                assert_eq!(plain.capped, observed.capped, "{word}");
                assert_eq!(plain.work_steps, observed.work_steps, "{word}");
                let stats = parser.stats_collector();
                let run = ParseRun::default().stats(&stats);
                let counted = parser.parse_word_run(&word, &options, &run).0;
                assert_eq!(plain.analyses, counted.analyses, "{word}");
                assert_eq!(plain.work_steps, counted.work_steps, "{word}");
                let sink = TreeTraceSink::new();
                let run = ParseRun::default().trace(&sink);
                let traced = parser.parse_word_run(&word, &options, &run).0;
                assert_eq!(readings(&plain), readings(&traced), "{word}");
                assert_eq!(plain.capped, traced.capped, "{word}");
            }
        }
    }
}

#[test]
fn a_rule_selector_and_the_fired_rules_are_the_same_with_the_filter_on_and_off() {
    let options = ParseOptions {
        rules_fired: true,
        ..ParseOptions::default()
    };
    let words = strings("pta", 4);
    for (kind, affixes) in [
        (Kind::Inflect, PLAIN),
        (Kind::Derive, PLAIN),
        (Kind::Inflect, NULLS),
        (Kind::Derive, CIRCUMFIX),
        (Kind::Both, THREE),
    ] {
        let [g, _] = load(affixes, "none", &["nh"], kind, "");
        let (on, off) = (morpher(&g, true), morpher(&g, false));
        let rules = (0..g.mrules.len()).map(|i| RuleRef::MRule(MRuleId(i as u32)));
        let templates = (0..g.templates.len()).map(|i| RuleRef::Template(TemplateId(i as u32)));
        let mut answers = std::collections::BTreeSet::new();
        for banned in std::iter::once(None).chain(rules.chain(templates).map(Some)) {
            let admit = move |rule: RuleRef| Some(rule) != banned;
            let mut parsed = 0;
            for word in &words {
                let read = |parser: &Morpher| {
                    let run = ParseRun::default().select(None, Some(&admit));
                    let (outcome, reports) = parser.parse_word_run(word, &options, &run);
                    let mut fired: Vec<String> = reports
                        .rules_fired
                        .iter()
                        .map(|f| format!("{f:?}"))
                        .collect();
                    fired.sort();
                    (readings(&outcome), fired, outcome.capped)
                };
                let answer = read(&on);
                assert_eq!(answer, read(&off), "{kind:?} without {banned:?}: {word}");
                parsed += answer.0.len();
            }
            answers.insert(parsed);
        }
        assert!(answers.len() > 2, "{kind:?}: the selector changed nothing");
    }
}

fn mpr_need_xml(rules_xml: &str, rule_ids: &str, extra_entries: &str, families: &str) -> String {
    let seg = |s: &str| {
        format!(
            r#"<SegmentDefinition id="c{s}"><Representations><Representation>{s}</Representation></Representations></SegmentDefinition>"#
        )
    };
    let segments: String = ["p", "t", "d", "k", "a"].into_iter().map(seg).collect();
    let any = pattern("*");
    let compound = format!(
        r#"<CompoundingRule id="cr0" blockable="false" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN" deriveBeforeCompounding="true" nonHeadProdRestrictionsMprFeatures="mA"><Name>cr0</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="h0">{any}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="n0">{any}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="n0" /><CopyFromInput index="h0" /></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#
    );
    let base_entries = r#"<LexicalEntry id="e_has" partOfSpeech="posN" ruleFeatures="mA"><Allomorphs><Allomorph id="a_has"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><MorphemeId>has</MorphemeId></LexicalEntry><LexicalEntry id="e_lack" partOfSpeech="posN" ruleFeatures="mB"><Allomorphs><Allomorph id="a_lack"><PhoneticShape>pa</PhoneticShape></Allomorph></Allomorphs><MorphemeId>lack</MorphemeId></LexicalEntry>"#;
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd"><HermitCrabInput><Language><Name>MprNeed</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech><MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mA">A</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="mB">B</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="mC">C</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeatureGroup matchType="all" outputType="overwrite" features="mA mC"><Name>exceptionFeatures</Name></MorphologicalPhonologicalRuleFeatureGroup></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable id="table1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cp" /><Segment segment="ct" /><Segment segment="cd" /><Segment segment="ck" /><Segment segment="ca" /></SegmentNaturalClass></NaturalClasses>{families}<Strata><Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" morphologicalRules="cr0 {rule_ids}"><Name>Main</Name><MorphologicalRuleDefinitions>{compound}{rules_xml}</MorphologicalRuleDefinitions><LexicalEntries>{base_entries}{extra_entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
    )
}

fn suffix_mpr_rule(id: &str, blockable: bool, subrules: &[(&str, &str)]) -> String {
    let subs: String = subrules
        .iter()
        .enumerate()
        .map(|(k, (suffix, out_mpr))| {
            let mpr = if out_mpr.is_empty() {
                String::new()
            } else {
                format!(r#" MPRFeatures="{out_mpr}""#)
            };
            format!(
                r#"<MorphologicalSubrule id="{id}_{k}"><MorphologicalInput><PhoneticSequence id="{id}_{k}_0">{}</PhoneticSequence></MorphologicalInput><MorphologicalOutput{mpr}><CopyFromInput index="{id}_{k}_0" /><InsertSegments><PhoneticShape>{suffix}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>"#,
                pattern("*")
            )
        })
        .collect();
    format!(
        r#"<MorphologicalRule id="{id}" blockable="{blockable}" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN"><Name>{id}</Name><MorphologicalSubrules>{subs}</MorphologicalSubrules><MorphemeId>M_{id}</MorphemeId></MorphologicalRule>"#
    )
}

fn load_mpr_need(xml: &str) -> Arc<Grammar> {
    Arc::new(pg_grammar::load(xml).expect("mpr need grammar"))
}

fn entry_by_id<'a>(g: &'a Grammar, id: &str) -> &'a pg_grammar_model::model::LexEntryDef {
    g.entries
        .iter()
        .find(|e| e.authored_id == id || e.allomorphs.iter().any(|a| a.shape.text == id))
        .unwrap_or_else(|| panic!("entry {id} not found"))
}

#[test]
fn derive_before_compounding_prunes_stem_lacking_required_mpr() {
    let r_no = suffix_mpr_rule("r_no", false, &[("t", "")]);
    let g_no = load_mpr_need(&mpr_need_xml(&r_no, "r_no", "", ""));
    let cache_no = pg_rules::cache::RuleCache::build(&g_no);
    let kinds_no = cache_no
        .affixed_non_head_roots(&g_no, MRuleId(0), StratumId(0))
        .expect("affixed non-head roots");
    let lack_no = entry_by_id(&g_no, "pa");
    let has_no = entry_by_id(&g_no, "ka");
    // Without any rule outputting mA, no state admits a stem lacking mA.
    assert_eq!(kinds_no.of(lack_no), 0);
    assert_ne!(kinds_no.of(has_no), 0);

    // Filter on and off agree and reject the derived non-head lacking mA.
    let (on, off) = (morpher(&g_no, true), morpher(&g_no, false));
    let opts = ParseOptions::default();
    let a = on.parse_word_opts("patka", &opts);
    let b = off.parse_word_opts("patka", &opts);
    assert_eq!(readings(&a), readings(&b));
    assert!(a.analyses.is_empty());

    // When a rule outputs mA, the stem lacking mA is admitted and the compound parses.
    let r_give = suffix_mpr_rule("r_give", false, &[("d", "mA")]);
    let g_give = load_mpr_need(&mpr_need_xml(&r_give, "r_give", "", ""));
    let cache_give = pg_rules::cache::RuleCache::build(&g_give);
    let kinds_give = cache_give
        .affixed_non_head_roots(&g_give, MRuleId(0), StratumId(0))
        .expect("affixed non-head roots");
    let lack_give = entry_by_id(&g_give, "pa");
    assert_ne!(kinds_give.of(lack_give), 0);
    let (on, off) = (morpher(&g_give, true), morpher(&g_give, false));
    let a = on.parse_word_opts("padka", &opts);
    let b = off.parse_word_opts("padka", &opts);
    assert_eq!(readings(&a), readings(&b));
    assert!(!a.analyses.is_empty());
}

#[test]
fn derive_before_compounding_mpr_need_handles_partial_allomorphs_and_overwrite() {
    let r_no = suffix_mpr_rule("r_no", false, &[("t", "")]);
    let r_half = suffix_mpr_rule("r_half", false, &[("p", "mA"), ("d", "")]);
    let r_over = suffix_mpr_rule("r_over", false, &[("a", "mC"), ("k", "mC")]);
    let rules = format!("{r_no}{r_half}{r_over}");
    let g = load_mpr_need(&mpr_need_xml(&rules, "r_no r_half r_over", "", ""));
    let (on, off) = (morpher(&g, true), morpher(&g, false));
    let opts = ParseOptions::default();
    for word in [
        "patka", "papka", "padka", "paaka", "pakka", "katka", "kapka", "kadka", "kaaka", "kakka",
        "paptka", "padpka", "paka", "kaka", "papaka", "kaadka", "kataka",
    ] {
        let a = on.parse_word_opts(word, &opts);
        let b = off.parse_word_opts(word, &opts);
        assert_eq!(readings(&a), readings(&b), "{word}");
        assert_eq!(a.capped, b.capped, "{word}");
    }
    // A rule with one allomorph emitting mA still admits the stem lacking mA.
    assert!(!on.parse_word_opts("papka", &opts).analyses.is_empty());
    // A rule overwriting mA with mC on every allomorph drops the non-head even for a stem carrying mA.
    assert!(on.parse_word_opts("kaaka", &opts).analyses.is_empty());
    assert!(on.parse_word_opts("kakka", &opts).analyses.is_empty());
}

#[test]
fn derive_before_compounding_overwrite_and_blockable_family_preserve_readings() {
    let families = r#"<Families><Family id="fam">F</Family></Families>"#;
    let extra_for = |sib_shape: &str| {
        format!(
            r#"<LexicalEntry id="e_base" partOfSpeech="posN" ruleFeatures="mB" family="fam"><Allomorphs><Allomorph id="a_base"><PhoneticShape>dd</PhoneticShape></Allomorph></Allomorphs><MorphemeId>base</MorphemeId></LexicalEntry><LexicalEntry id="e_sib" partOfSpeech="posN" ruleFeatures="mA" family="fam"><Allomorphs><Allomorph id="a_sib"><PhoneticShape>{sib_shape}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>sib</MorphemeId></LexicalEntry>"#
        )
    };
    // Case A: inner rule is blockable (no out_mpr); outer rule is non-blockable and overwrites mA with mC.
    let r_inner = suffix_mpr_rule("r_inner", true, &[("t", "")]);
    let r_outer = suffix_mpr_rule("r_outer", false, &[("p", "mC")]);
    let g_a = load_mpr_need(&mpr_need_xml(
        &format!("{r_inner}{r_outer}"),
        "r_inner r_outer",
        &extra_for("ddtp"),
        families,
    ));
    let (on, off) = (morpher(&g_a, true), morpher(&g_a, false));
    let opts = ParseOptions::default();
    let blocked_a = on.parse_word_opts("ddtpka", &opts);
    let blocked_a_off = off.parse_word_opts("ddtpka", &opts);
    assert_eq!(readings(&blocked_a), readings(&blocked_a_off));
    assert!(
        !blocked_a.analyses.is_empty(),
        "inner blockable should block to sibling with mA"
    );
    let cache_a = pg_rules::cache::RuleCache::build(&g_a);
    let kinds_a = cache_a
        .affixed_non_head_roots(&g_a, MRuleId(0), StratumId(0))
        .expect("affixed non-head roots");
    assert_ne!(kinds_a.of(entry_by_id(&g_a, "dd")), 0);

    // Same grammar without blockable rules must prune the family base lacking mA.
    let r_inner_nb = suffix_mpr_rule("r_inner", false, &[("t", "")]);
    let g_nb = load_mpr_need(&mpr_need_xml(
        &format!("{r_inner_nb}{r_outer}"),
        "r_inner r_outer",
        &extra_for("ddtp"),
        families,
    ));
    let cache_nb = pg_rules::cache::RuleCache::build(&g_nb);
    let kinds_nb = cache_nb
        .affixed_non_head_roots(&g_nb, MRuleId(0), StratumId(0))
        .expect("affixed non-head roots");
    assert_eq!(kinds_nb.of(entry_by_id(&g_nb, "dd")), 0);

    // Case B: outer rule itself is blockable and overwrites mA with mC.
    let r_outer_b = suffix_mpr_rule("r_outer_b", true, &[("p", "mC")]);
    let g_b = load_mpr_need(&mpr_need_xml(
        &r_outer_b,
        "r_outer_b",
        &extra_for("ddp"),
        families,
    ));
    let (on, off) = (morpher(&g_b, true), morpher(&g_b, false));
    let blocked_b = on.parse_word_opts("ddpka", &opts);
    let blocked_b_off = off.parse_word_opts("ddpka", &opts);
    assert_eq!(readings(&blocked_b), readings(&blocked_b_off));
    assert!(
        !blocked_b.analyses.is_empty(),
        "outer blockable should block to sibling with mA"
    );
    let cache_b = pg_rules::cache::RuleCache::build(&g_b);
    let kinds_b = cache_b
        .affixed_non_head_roots(&g_b, MRuleId(0), StratumId(0))
        .expect("affixed non-head roots");
    assert_ne!(kinds_b.of(entry_by_id(&g_b, "dd")), 0);
}
