//! Undoing a deletion only where the deleted segment can stand finds the readings that undoing it everywhere finds, and the ones forward generation makes, for small invented grammars; `x` and `y` are triggers that rules read and later rules delete.
#![allow(clippy::print_stderr)]

use pg_parse::engine_config::{EngineConfig, EngineSwitches, SearchSwitches};
use pg_parse::morpher::GenMorpheme;
use pg_parse::{Morpher, RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use pg_rules::cache::TailOff;
use std::fmt::Write;
use std::sync::Arc;

const SEGMENTS: &str = "ktaixy";

/// One stratum: rules as `from > to / left _ right` (one letter or nothing each; `!` in front applies it right to left, `=` all at once, and one starting with `<` is the rule's XML with `{id}` for its number), and affixes as what stands around the base `-`, where `--` copies the base twice and `~` is its first segment; `-k n>v` attaches to an `n` and makes a `v`, `*` in front makes it partial, `R:` realizational, and `^` turns the base's vowels into `i`.
struct Stratum<'a> {
    rules: &'a [&'a str],
    affixes: &'a [&'a str],
    /// A template for `n`: whether it is final, and the affixes of each slot, all optional.
    templates: &'a [(bool, &'a [&'a [&'a str]])],
}

struct Toy<'a> {
    /// `*` in front makes one partial; `ka:n v` gives its parts of speech, `ka:` none.
    roots: &'a [&'a str],
    strata: &'a [Stratum<'a>],
    /// Where a compound's second member stands: `<` before its head, `>` after it, both, or neither.
    compounds: &'a str,
}

const LONGEST: usize = 4;

const KAK: &[&str] = &["ka", "kak", "ati", "tak"];
/// `a` raises and `k` weakens before a trigger, then triggers go.
const GRADES: &[&str] = &["a > i / _ x", "k > t / _ y", "x > ", "y > "];
/// The same grades, with one rule that deletes either trigger.
const BY_CLASS: &[&str] = &["a > i / _ x", "k > t / _ y", "<PhonologicalRule id=\"p{id}\" multipleApplicationOrder=\"leftToRightIterative\"><Name>p{id}</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"trigger\"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"];
const BY_CLASS_BACK: &[&str] = &["a > i / _ x", "k > t / _ y", "<PhonologicalRule id=\"p{id}\" multipleApplicationOrder=\"rightToLeftIterative\"><Name>p{id}</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"trigger\"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"];
const BY_CLASS_AT_ONCE: &[&str] = &["a > i / _ x", "k > t / _ y", "<PhonologicalRule id=\"p{id}\" multipleApplicationOrder=\"simultaneous\"><Name>p{id}</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"trigger\"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment/></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"];

fn sequence(letters: &str) -> String {
    let mut out = String::from("<PhoneticSequence>");
    for c in letters.trim().chars() {
        write!(out, "<Segment segment=\"c{c}\"/>").unwrap();
    }
    out + "</PhoneticSequence>"
}

fn rule_xml(id: usize, text: &str) -> String {
    if text.starts_with('<') {
        return text.replace("{id}", &id.to_string());
    }
    let (order, text) = match text.split_at(1) {
        ("!", rest) => ("rightToLeftIterative", rest),
        ("=", rest) => ("simultaneous", rest),
        _ => ("leftToRightIterative", text),
    };
    let (change, place) = text.split_once('/').unwrap_or((text, " _ "));
    let (from, to) = change.split_once('>').unwrap();
    let (left, right) = place.split_once('_').unwrap();
    if from.trim() == "switch" {
        return format!(
            "<MetathesisRule id=\"p{id}\" leftSwitch=\"p{id}b\" rightSwitch=\"p{id}a\"><Name>p{id}</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><Segment id=\"p{id}a\" segment=\"c{}\"/><Segment id=\"p{id}b\" segment=\"c{}\"/></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule>",
            &to.trim()[..1],
            &to.trim()[1..]
        );
    }
    let mut environment = String::new();
    for (side, letters) in [("Left", left), ("Right", right)] {
        if !letters.trim().is_empty() {
            write!(
                environment,
                "<{side}Environment><PhoneticTemplate>{}</PhoneticTemplate></{side}Environment>",
                sequence(letters)
            )
            .unwrap();
        }
    }
    let input = if from.trim().is_empty() {
        String::new()
    } else {
        format!("<PhoneticInput>{}</PhoneticInput>", sequence(from))
    };
    format!(
        "<PhonologicalRule id=\"p{id}\" multipleApplicationOrder=\"{order}\"><Name>p{id}</Name>{input}<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput>{}</PhoneticOutput><Environment>{environment}</Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
        sequence(to)
    )
}

fn affix_xml(id: &str, text: &str, name: &str) -> String {
    let (text, realizational) = match text.strip_prefix("R:") {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let (text, modify) = match text.strip_prefix('^') {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let (text, partial) = match text.strip_prefix('*') {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let (text, pos) = text.split_once(' ').unwrap_or((text, "n>n"));
    let (needs, makes) = pos.split_once('>').unwrap();
    const ANY: &str = "<SimpleContext naturalClass=\"any\"/>";
    let some =
        format!("<OptionalSegmentSequence min=\"1\" max=\"-1\">{ANY}</OptionalSegmentSequence>");
    let insert = |t: &str| {
        if t.is_empty() {
            String::new()
        } else {
            format!("<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>")
        }
    };
    let copy = |part: &str| {
        match modify {
        true => format!("<ModifyFromInput index=\"{id}{part}\"><SimpleContext naturalClass=\"high\"/></ModifyFromInput>"),
        false => format!("<CopyFromInput index=\"{id}{part}\"/>"),
    }
    };
    let (parts, output) = if let Some((before, rest)) = text.split_once('~') {
        // `~x-` puts `x` after the first segment.
        let (middle, after) = rest.split_once('-').unwrap();
        (
            format!("<PhoneticSequence id=\"{id}f\">{ANY}</PhoneticSequence><PhoneticSequence id=\"{id}b\">{some}</PhoneticSequence>"),
            [insert(before), copy("f"), insert(middle), copy("b"), insert(after)].concat(),
        )
    } else {
        let (before, after) = text.split_once('-').unwrap();
        let twice = after.starts_with('-');
        let after = after.trim_start_matches('-');
        (
            format!("<PhoneticSequence id=\"{id}b\">{some}</PhoneticSequence>"),
            [
                insert(before),
                copy("b"),
                if twice { copy("b") } else { String::new() },
                insert(after),
            ]
            .concat(),
        )
    };
    let subrule = format!("<MorphologicalSubrules><MorphologicalSubrule id=\"{id}s\"><MorphologicalInput>{parts}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{name}</MorphemeId>");
    if realizational {
        return format!(
            "<RealizationalRule id=\"{id}\"><Name>{name}</Name>{subrule}</RealizationalRule>"
        );
    }
    format!("<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"{needs}\" outputPartOfSpeech=\"{makes}\" partial=\"{partial}\" multipleApplication=\"2\"><Name>{name}</Name>{subrule}</MorphologicalRule>")
}

fn compound_xml(id: &str, second_first: bool) -> String {
    let some = "<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"any\"/></OptionalSegmentSequence>";
    let (a, b) = if second_first { ("n", "h") } else { ("h", "n") };
    format!("<CompoundingRule id=\"{id}\" headPartsOfSpeech=\"n\" nonHeadPartsOfSpeech=\"n\" outputPartOfSpeech=\"n\"><Name>{id}</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id=\"{id}h\">{some}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id=\"{id}n\">{some}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{id}{a}\"/><CopyFromInput index=\"{id}{b}\"/></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>")
}

impl Toy<'_> {
    /// With `features` every segment has its own feature values; without, rules match spellings, as in a project whose phonemes have no features.
    fn grammar(&self, features: bool) -> Arc<pg_grammar_model::model::Grammar> {
        let mut symbols = String::new();
        let mut segments = String::new();
        for c in SEGMENTS.chars() {
            write!(symbols, "<Symbol id=\"v{c}\">{c}</Symbol>").unwrap();
            let vowel = if "ai".contains(c) { "P" } else { "M" };
            let values = if features {
                format!("<FeatureValue feature=\"name\" symbolValues=\"v{c}\"/><FeatureValue feature=\"vowel\" symbolValues=\"vowel{vowel}\"/>")
            } else {
                String::new()
            };
            write!(segments, "<SegmentDefinition id=\"c{c}\"><Representations><Representation>{c}</Representation></Representations>{values}</SegmentDefinition>").unwrap();
        }
        let (mut rules, mut strata, mut count) = (String::new(), String::new(), 0);
        for (s, stratum) in self.strata.iter().enumerate() {
            let mut rule_ids = Vec::new();
            for rule in stratum.rules {
                rules += &rule_xml(count, rule);
                rule_ids.push(format!("p{count}"));
                count += 1;
            }
            let mut affixes = String::new();
            let mut affix_ids = Vec::new();
            for (i, affix) in stratum.affixes.iter().enumerate() {
                let id = format!("m{s}x{i}");
                affixes += &affix_xml(&id, affix, &id);
                affix_ids.push(id);
            }
            let mut templates = String::new();
            for (t, (last, slots)) in stratum.templates.iter().enumerate() {
                write!(
                    templates,
                    "<AffixTemplate requiredPartsOfSpeech=\"n\" final=\"{last}\"><Name>T{t}</Name>"
                )
                .unwrap();
                for (i, slot) in slots.iter().enumerate() {
                    let ids: Vec<String> = (0..slot.len())
                        .map(|a| format!("t{s}x{t}x{i}x{a}"))
                        .collect();
                    for (id, affix) in ids.iter().zip(*slot) {
                        affixes += &affix_xml(id, affix, id);
                    }
                    write!(
                        templates,
                        "<Slot morphologicalRules=\"{}\" optional=\"true\"><Name>{i}</Name></Slot>",
                        ids.join(" ")
                    )
                    .unwrap();
                }
                templates += "</AffixTemplate>";
            }
            let mut roots = String::new();
            if s == 0 {
                for order in self.compounds.chars() {
                    let id = if order == '<' { "cb" } else { "ca" };
                    affixes += &compound_xml(id, order == '<');
                    affix_ids.push(id.into());
                }
                for root in self.roots {
                    let partial = root.starts_with('*');
                    let root = root.trim_start_matches('*');
                    let (root, pos) = root.split_once(':').unwrap_or((root, "n"));
                    let pos = match pos {
                        "" => String::new(),
                        pos => format!(" partOfSpeech=\"{pos}\""),
                    };
                    write!(roots, "<LexicalEntry id=\"e{root}\"{pos} partial=\"{partial}\"><Allomorphs><Allomorph id=\"a{root}\"><PhoneticShape>{root}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{root}</MorphemeId></LexicalEntry>").unwrap();
                }
            }
            write!(strata, "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"{}\" phonologicalRules=\"{}\"><Name>{}</Name><MorphologicalRuleDefinitions>{affixes}</MorphologicalRuleDefinitions><AffixTemplates>{templates}</AffixTemplates><LexicalEntries>{roots}</LexicalEntries></Stratum>", affix_ids.join(" "), rule_ids.join(" "), if s == 0 { "Main" } else { "Clitics" }).unwrap();
        }
        let system = if features {
            format!("<PhonologicalFeatureSystem><SymbolicFeature id=\"name\"><Name>name</Name><Symbols>{symbols}</Symbols></SymbolicFeature><SymbolicFeature id=\"vowel\"><Name>vowel</Name><Symbols><Symbol id=\"vowelP\">+</Symbol><Symbol id=\"vowelM\">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>")
        } else {
            String::new()
        };
        let xml = format!("<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech><PartOfSpeech id=\"n\"><Name>n</Name></PartOfSpeech><PartOfSpeech id=\"v\"><Name>v</Name></PartOfSpeech></PartsOfSpeech>{system}<CharacterDefinitionTable id=\"t\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"cplus\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"any\"><Name>Any</Name></FeatureNaturalClass><SegmentNaturalClass id=\"high\"><Name>High</Name><Segment segment=\"ci\"/></SegmentNaturalClass><SegmentNaturalClass id=\"vow\"><Name>Vow</Name><Segment segment=\"ca\"/><Segment segment=\"ci\"/></SegmentNaturalClass><SegmentNaturalClass id=\"trigger\"><Name>Trigger</Name><Segment segment=\"cx\"/><Segment segment=\"cy\"/></SegmentNaturalClass></NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata>{strata}</Strata></Language></HermitCrabInput>");
        Arc::new(pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{e:?}\n{xml}")))
    }
}

fn config(on: bool) -> EngineConfig {
    EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            search: SearchSwitches {
                deletion_tails: on,
                ..SearchSwitches::default()
            },
            ..Default::default()
        })
}

/// Every word of up to `longest` letters of `letters`.
fn words(letters: &str, longest: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut from = 0;
    for _ in 0..longest {
        let end = all.len();
        for i in from..end {
            for c in letters.chars() {
                all.push(format!("{}{c}", all[i]));
            }
        }
        from = end;
    }
    all.split_off(1)
}

struct Compared {
    readings: usize,
    /// Work with the restriction and without it.
    work: (usize, usize),
}

/// Parses every word with both parsers; the readings must be the same ones, as often.
fn compare(name: &str, on: &Morpher, off: &Morpher, words: &[String]) -> Compared {
    let mut total = Compared {
        readings: 0,
        work: (0, 0),
    };
    for word in words {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        let sorted = |o: &pg_parse::ParseOutcome| {
            let mut v: Vec<String> = o.analyses.iter().map(|x| format!("{x:?}")).collect();
            v.sort();
            v
        };
        assert_eq!(sorted(&a), sorted(&b), "{name}: {word}");
        total.readings += a.analyses.len();
        total.work.0 += a.work_steps;
        total.work.1 += b.work_steps;
    }
    total
}

/// `Limits`: some deletion is undone in fewer places. `Acts`: the same, where these words are too short to save a step. `Everywhere`: none is. `Off`: the condition for the whole grammar fails.
#[derive(PartialEq, Debug)]
enum Expect {
    Limits,
    Acts,
    Everywhere,
    Off(TailOff),
}
use Expect::{Acts, Everywhere, Limits, Off};

fn check(name: &str, toy: &Toy, expect: Expect) {
    check_one(name, &toy.grammar(false), &expect);
}

fn load(xml: &str) -> Arc<pg_grammar_model::model::Grammar> {
    Arc::new(pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e:?}\n{xml}")))
}

fn both(grammar: &Arc<pg_grammar_model::model::Grammar>) -> (Morpher, Morpher) {
    (
        config(true).build(grammar.clone()),
        config(false).build(grammar.clone()),
    )
}

fn check_one(name: &str, grammar: &Arc<pg_grammar_model::model::Grammar>, expect: &Expect) {
    let (on, off) = both(grammar);
    let got = compare(name, &on, &off, &words("ktai", LONGEST));
    // As in `deletion_tails_gate`, where a shorter word can cost up to a tenth more.
    let most = got.work.1 + usize::from(*expect == Acts) * got.work.1 / 10;
    assert!(got.work.0 <= most, "{name}: dearer {:?}", got.work);
    let report = on.deletion_tail_report();
    let found = match &report.off {
        Some((_, why)) => Off(*why),
        None if report.acts() && *expect == Acts => Acts,
        None if report.acts() => Limits,
        None => Everywhere,
    };
    assert_eq!(found, *expect, "{name}: {report:?}");
    assert!(
        found == Acts || (got.work.0 < got.work.1) == (found == Limits),
        "{name}: {:?} {report:?}",
        got.work
    );
    let generated = generated(grammar, &on, &off);
    // Nothing is generated past a template that is not final, where only the two parsers are compared.
    assert!(generated.checked > 0 || found == Acts, "{name}");
    assert_eq!(
        generated.lost_by_restriction,
        Vec::<String>::new(),
        "{name}"
    );
    // Undoing everywhere cannot read these either: a realizational affix with no features leaves no mark, and a changed segment cannot be restored without phoneme features.
    let unreadable = name.starts_with("realizational") || name == "modified base";
    assert!(
        unreadable || generated.lost_by_both.is_empty(),
        "{name}: {:?}",
        generated.lost_by_both
    );
}

#[derive(Default)]
struct Generated {
    checked: usize,
    lost_by_restriction: Vec<String>,
    lost_by_both: Vec<String>,
}

/// Every root with up to two affixes, generated forward; each surface must parse back to those morphemes.
fn generated(grammar: &pg_grammar_model::model::Grammar, on: &Morpher, off: &Morpher) -> Generated {
    use pg_grammar_model::model::{LexEntryId, MRuleId, MorphRuleDef};
    let rules: Vec<(MRuleId, u32)> = grammar
        .mrules
        .iter()
        .enumerate()
        .filter_map(|(i, r)| match r {
            MorphRuleDef::AffixProcess(d) => Some((MRuleId(i as u32), d.morpheme.0)),
            MorphRuleDef::Realizational(d) => Some((MRuleId(i as u32), d.morpheme.0)),
            MorphRuleDef::Compounding(_) => None,
        })
        .collect();
    let mut chains: Vec<Vec<usize>> = vec![Vec::new()];
    let mut from = 0;
    for _ in 0..2 {
        let end = chains.len();
        for c in from..end {
            for r in 0..rules.len() {
                if !chains[c].contains(&r) {
                    let mut next = chains[c].clone();
                    next.push(r);
                    chains.push(next);
                }
            }
        }
        from = end;
    }
    let reads = |m: &Morpher, word: &str, want: &[u32]| {
        m.parse_word(word).structured.iter().any(|a| {
            let mut ids = a.morpheme_ids.clone();
            ids.sort_unstable();
            ids == want
        })
    };
    let mut total = Generated::default();
    for (e, entry) in grammar.entries.iter().enumerate() {
        for chain in &chains {
            let others: Vec<GenMorpheme> = chain
                .iter()
                .map(|r| GenMorpheme::Rule(rules[*r].0))
                .collect();
            let made = on.generate_words_bounded(
                LexEntryId(e as u32),
                &others,
                pg_featstruct::FeatureStruct::EMPTY,
            );
            let mut want: Vec<u32> = chain.iter().map(|r| rules[*r].1).collect();
            want.push(entry.morpheme.0);
            want.sort_unstable();
            for word in made
                .surfaces
                .iter()
                .filter(|w| !w.is_empty() && w.chars().count() <= LONGEST + 1)
            {
                total.checked += 1;
                if reads(on, word, &want) {
                    continue;
                }
                let lost = format!("{word}: {want:?}");
                match reads(off, word, &want) {
                    true => total.lost_by_restriction.push(lost),
                    false => total.lost_by_both.push(lost),
                }
            }
        }
    }
    total
}

fn one<'a>(rules: &'a [&'a str], affixes: &'a [&'a str]) -> [Stratum<'a>; 1] {
    [Stratum {
        rules,
        affixes,
        templates: &[],
    }]
}

const SUFFIXES: &[&str] = &["-xi", "-yt", "-ya", "-k"];

#[test]
fn suffix_triggers() {
    for (name, affixes, expect) in [
        ("first in a suffix", SUFFIXES, Limits),
        ("inside and last", &["-kxi", "-ty", "-a"][..], Limits),
        ("two in a row", &["-xyi", "-yxx", "-x", "-k"], Limits),
        ("circumfix, trigger behind", &["t-xi", "-k"], Limits),
        ("prefix beside suffixes", &["ti-", "-xi", "-yt"], Limits),
        (
            "one trigger in a prefix",
            &["xt-", "-xi", "-yt", "-k"],
            Limits,
        ),
        (
            "both triggers in prefixes",
            &["xt-", "y-", "-xi", "-yt"],
            Everywhere,
        ),
        ("infix", &["~x-", "-yt", "-k"], Everywhere),
        (
            "infix without a trigger",
            &["~t-", "-yt", "-xi"],
            Everywhere,
        ),
        ("copied base", &["--", "-yt", "-xi"], Everywhere),
    ] {
        let strata = one(GRADES, affixes);
        let toy = Toy {
            roots: KAK,
            strata: &strata,
            compounds: "",
        };
        check(name, &toy, expect);
    }
}

#[test]
fn triggers_in_roots() {
    let strata = one(GRADES, SUFFIXES);
    for (name, roots, expect) in [
        ("one trigger", &["ka", "kaxk", "ati"][..], Limits),
        ("both", &["ka", "kaxk", "yati"], Everywhere),
    ] {
        let toy = Toy {
            roots,
            strata: &strata,
            compounds: "",
        };
        check(name, &toy, expect);
    }
}

#[test]
fn compounds() {
    let strata = one(GRADES, SUFFIXES);
    for order in ["<", ">", "<>"] {
        let toy = Toy {
            roots: &["ka", "k", "ati"],
            strata: &strata,
            compounds: order,
        };
        check(order, &toy, Limits);
    }
}

#[test]
fn rules_that_run_before_the_deletion() {
    for (name, rules, expect) in [
        (
            "another segment becomes the trigger",
            &["t > x / _ a", "a > i / _ x", "x > "][..],
            Everywhere,
        ),
        (
            "a rule inserts the trigger",
            &["= > x / k _ a", "a > i / _ x", "x > "],
            Everywhere,
        ),
        (
            "a rule inserts one after another",
            &[" > t / k _ a", "a > i / _ x", "x > "],
            Off(TailOff::ShapeNotProved),
        ),
        (
            // One deleted segment made from another: the second test cannot trust where it stood.
            "a trigger becomes another",
            &["x > y / _ i", "k > t / _ y", "x > ", "y > "],
            Off(TailOff::MadeByRule),
        ),
        (
            "the next segment changes",
            &["i > a / x _", "a > i / _ x", "x > ", "y > "],
            Limits,
        ),
        (
            // Removing the vowel after a trigger can leave the next trigger beside it.
            "the next segment goes",
            &["i >  / x _", "a > i / _ x", "x > ", "y > "],
            Limits,
        ),
        (
            "a segment comes between",
            &["a > i / _ x", "= > k / x _ i", "x > ", "y > "],
            Limits,
        ),
        (
            "the next segment splits",
            &["i > ta / x _", "a > i / _ x", "x > ", "y > "],
            Limits,
        ),
        (
            "the next two join",
            &["it > a / x _", "x > ", "y > "],
            Limits,
        ),
        (
            "the trigger trades places",
            &["switch > xi", "a > i / _ x", "x > ", "y > "],
            Off(TailOff::Metathesis),
        ),
        (
            "right to left",
            &["!a > i / _ x", "!k > t / _ y", "!x > ", "!y > "],
            Limits,
        ),
        (
            "all at once",
            &["=a > i / _ x", "=k > t / _ y", "=x > ", "=y > "],
            Limits,
        ),
        (
            "deleted only before i",
            &["a > i / _ x", "x >  / _ i", "y > "],
            Limits,
        ),
        (
            "deleted only after a",
            &["k > t / _ y", "x > ", "y >  / a _"],
            Limits,
        ),
        (
            "deleted before the rules that read it",
            &["x > ", "y > ", "a > i / _ x", "k > t / _ i"],
            Limits,
        ),
    ] {
        let strata = one(rules, SUFFIXES);
        let toy = Toy {
            roots: KAK,
            strata: &strata,
            compounds: "",
        };
        check(name, &toy, expect);
    }
}

/// Which suffix can follow which: by part of speech, by slot, and not after a final template.
#[test]
fn suffixes_in_order() {
    const SLOTS: &[&[&str]] = &[&["-xi", "-k"], &["-yt", "-a"]];
    const BY_POS: &[&str] = &["-xi n>v", "-yt v>v", "-k v>n", "-ya n>n"];
    for (name, roots, affixes, templates) in [
        ("parts of speech", KAK, BY_POS, &[][..]),
        ("final template", KAK, SUFFIXES, &[(true, SLOTS)]),
        (
            "template that is not final",
            KAK,
            SUFFIXES,
            &[(false, SLOTS)],
        ),
        (
            "template after parts of speech",
            KAK,
            BY_POS,
            &[(true, SLOTS)],
        ),
        (
            "two templates",
            KAK,
            &["-xi"],
            &[(true, SLOTS), (false, &[&["-yi"], &["-xk"]])],
        ),
        (
            "partial suffix",
            KAK,
            &["*-xi", "-ya", "-k"],
            &[(true, SLOTS)],
        ),
        (
            "partial root",
            &["ka", "*kak", "ati"],
            SUFFIXES,
            &[(true, SLOTS)],
        ),
    ] {
        for compounds in ["", "<"] {
            let strata = [Stratum {
                rules: GRADES,
                affixes,
                templates,
            }];
            let toy = Toy {
                roots,
                strata: &strata,
                compounds,
            };
            let expect = match name {
                "template that is not final" => Acts,
                _ => Limits,
            };
            check(&format!("{name} {compounds}"), &toy, expect);
        }
    }
    let strata = [
        Stratum {
            rules: GRADES,
            affixes: SUFFIXES,
            templates: &[(true, SLOTS)],
        },
        Stratum {
            rules: GRADES,
            affixes: &["-xk", "-y"],
            templates: &[],
        },
    ];
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    check("clitics after a template", &toy, Limits);
}

/// An outer stratum is a clitic's; the trigger, the rule that deletes it and what follows it can each be on either side.
#[test]
fn strata() {
    let inner = Stratum {
        rules: GRADES,
        affixes: SUFFIXES,
        templates: &[],
    };
    let clitic = |rules| Stratum {
        rules,
        affixes: &["-xk", "-ti"],
        templates: &[],
    };
    for (name, strata, expect) in [
        (
            "clitic holds a trigger",
            [inner_copy(&inner), clitic(&["a > i / _ x", "x > "])],
            Limits,
        ),
        (
            "only the clitic's stratum deletes",
            [
                Stratum {
                    rules: &["a > i / _ x"],
                    affixes: SUFFIXES,
                    templates: &[],
                },
                clitic(&["k > t / _ x", "x > ", "y > "]),
            ],
            Limits,
        ),
        (
            "inner output becomes the trigger",
            [
                Stratum {
                    rules: &["t > x / _ a"],
                    affixes: SUFFIXES,
                    templates: &[],
                },
                clitic(&["a > i / _ x", "x > "]),
            ],
            Everywhere,
        ),
    ] {
        let toy = Toy {
            roots: KAK,
            strata: &strata,
            compounds: "",
        };
        check(name, &toy, expect);
    }
}

fn inner_copy<'a>(s: &Stratum<'a>) -> Stratum<'a> {
    Stratum {
        rules: s.rules,
        affixes: s.affixes,
        templates: s.templates,
    }
}

/// A root the user adds can hold a trigger no root of the grammar holds.
#[test]
fn supplied_roots() {
    let strata = one(GRADES, SUFFIXES);
    let grammar = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    for (spelling, surface, expect) in [
        ("kaxti", "kiti", Everywhere),
        ("kaxty", "kit", Everywhere),
        ("tatak", "tatak", Limits),
    ] {
        supplied_root(&grammar.grammar(false), spelling, surface, expect);
    }
}

fn supplied_root(
    grammar: &Arc<pg_grammar_model::model::Grammar>,
    spelling: &str,
    surface: &str,
    expect: Expect,
) {
    let root = SuppliedRoot {
        entry_id: "added".into(),
        realization_id: "added".into(),
        lexical_spelling: spelling.into(),
        gloss: "added".into(),
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        stratum: pg_grammar_model::model::StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(grammar, vec![root]).unwrap());
    let on = config(true).build_with_overlay(grammar.clone(), overlay.clone());
    let off = config(false).build_with_overlay(grammar.clone(), overlay);
    let got = compare(spelling, &on, &off, &words("ktai", LONGEST));
    assert_eq!(got.work.0 < got.work.1, expect == Limits, "{spelling}");
    let read = on.parse_word(surface).analyses;
    assert!(
        format!("{read:?}").contains(spelling),
        "{spelling}: {surface}: {read:?}"
    );
}

/// A supplied root has no part of speech, so a template for `n` takes it, and its slot can hold an affix that needs `v`.
#[test]
fn supplied_root_without_a_part_of_speech() {
    const SLOTS: &[&[&str]] = &[&["-a v>v"]];
    let strata = [Stratum {
        rules: GRADES,
        affixes: &["-xi", "-k"],
        templates: &[(true, SLOTS)],
    }];
    let toy = |roots| Toy {
        roots,
        strata: &strata,
        compounds: "",
    };
    for features in [true, false] {
        let built_in = toy(&["ka", "tak:"]).grammar(features);
        let (generator, _) = both(&built_in);
        let added = built_in.entries.len() - 1;
        let made = generator.generate_words_bounded(
            pg_grammar_model::model::LexEntryId(added as u32),
            &[],
            pg_featstruct::FeatureStruct::EMPTY,
        );
        let mut all = words("ktai", LONGEST);
        all.extend(made.surfaces);
        let grammar = toy(&["ka"]).grammar(features);
        let root = SuppliedRoot {
            entry_id: "added".into(),
            realization_id: "added".into(),
            lexical_spelling: "tak".into(),
            gloss: "added".into(),
            syn_fs: pg_featstruct::FeatureStruct::EMPTY,
            mpr: pg_grammar_model::model::MprSet::EMPTY,
            stratum: pg_grammar_model::model::StratumId(0),
            authority: RootAuthority::Supplied,
        };
        let overlay = Arc::new(SuppliedRootOverlay::build(&grammar, vec![root]).unwrap());
        let on = config(true).build_with_overlay(grammar.clone(), overlay.clone());
        let off = config(false).build_with_overlay(grammar.clone(), overlay);
        compare("no part of speech", &on, &off, &all);
        assert!(!on.parse_word("taka").analyses.is_empty());
    }
}

/// A template for `n` takes a word that may also be something else, and passes on everything it may be.
#[test]
fn template_parts_of_speech() {
    const SLOTS: &[&[&str]] = &[&["-a v>v"]];
    const WEAKENS: &[&str] = &["k > t / _ a", "x > ", "y > "];
    for (rules, roots) in [
        (WEAKENS, &["ka:", "ta:"][..]),
        (WEAKENS, &["ka:n v", "ta:n v"]),
        (&["x > ", "y > "], &["ka:"]),
        (&["x > ", "y > "], &["ka:n v"]),
        (WEAKENS, &["ka", "ta"]),
    ] {
        let strata = [Stratum {
            rules,
            affixes: &["-xi"],
            templates: &[(true, SLOTS)],
        }];
        let toy = Toy {
            roots,
            strata: &strata,
            compounds: "",
        };
        check(&format!("{rules:?} {roots:?}"), &toy, Limits);
    }
}

/// Where two deleted segments can stand side by side, the one star of the gap stands for both.
#[test]
fn triggers_that_meet() {
    // `a+yk+za+yk` and `a+yk+za+za+yk`: `z a y` is gone between two sounds.
    const BOTH: &[&str] = &[r#"("a0+m0x0+m0x1", "kk")"#, r#"("a0+m0x0+m0x1", "kak")"#];
    for (name, xml, extra) in [
        (
            "a vowel goes between them",
            include_str!("deletion_tails_cases/a-f0.xml"),
            BOTH,
        ),
        (
            "two slots",
            include_str!("deletion_tails_cases/c-f0.xml"),
            &[],
        ),
        (
            "the same one twice",
            include_str!("deletion_tails_cases/d-f0.xml"),
            &[],
        ),
    ] {
        let grammar = load(xml);
        let (on, off) = both(&grammar);
        let report = on.deletion_tail_report();
        assert!(report.acts(), "{name}: {report:?}");
        let mut work = (0, 0);
        let mut only_on = Vec::new();
        for word in words("ktaixyz", 3) {
            let (a, b) = (on.parse_word(&word), off.parse_word(&word));
            for reading in &b.analyses {
                assert!(a.analyses.contains(reading), "{name}: {word}");
            }
            for reading in &a.analyses {
                if !b.analyses.contains(reading) {
                    only_on.push(format!("{reading:?}"));
                }
            }
            work = (work.0 + a.work_steps, work.1 + b.work_steps);
        }
        assert!(work.0 < work.1, "{name}: {work:?}");
        assert_eq!(only_on, extra, "{name}: readings only the filter finds");
        assert_eq!(
            generated(&grammar, &on, &off).lost_by_restriction,
            Vec::<String>::new(),
            "{name}"
        );
    }
}

/// `a+yk+za+yk` surfaces as `kk`, because `a` deletes before `y`: `z a y` is gone between the two `k`. The star of that gap holds all three; undoing the deletions everywhere does not find the reading.
#[test]
fn a_gap_of_three_deleted_segments_is_read() {
    let grammar = load(include_str!("deletion_tails_cases/a-f0.xml"));
    let (on, off) = both(&grammar);
    let reads = |m: &Morpher| {
        let all = m.parse_word("kk").analyses;
        all.iter()
            .any(|x| format!("{x:?}") == r#"("a0+m0x0+m0x1", "kk")"#)
    };
    assert_eq!((reads(&on), reads(&off)), (true, false));
}

/// The smallest such word: `k+yay` surfaces as `k`, since `a` goes before `y` and then `y` goes. Undoing the rules in turn everywhere puts back an `a` only beside a run of `y`, never inside it, so the suffix does not match; HermitCrab needs a deletion reapplication for it (sillsdev/machine#679).
#[test]
fn a_suffix_deleted_by_two_rules_in_turn_is_read() {
    let strata = one(&["a > / _ y", "y > "], &["-yay"]);
    let toy = Toy {
        roots: &["k"],
        strata: &strata,
        compounds: "",
    };
    let (on, off) = both(&toy.grammar(false));
    assert!(on.deletion_tail_report().acts());
    let reads = |m: &Morpher| -> Vec<String> {
        let all = m.parse_word("k").analyses;
        all.iter().map(|x| format!("{x:?}")).collect()
    };
    let (root, both) = (r#"("k", "k")"#, r#"("k+m0x0", "k")"#);
    assert_eq!(reads(&off), [root]);
    let on = reads(&on);
    assert!(on.iter().any(|x| x == root), "{on:?}");
    assert!(on.iter().any(|x| x == both), "{on:?}");
}

/// Two triggers in one gap, wherever they come from: these words read through the star of that gap more than once.
#[test]
fn triggers_that_share_a_gap() {
    const NONE: &[(bool, &[&[&str]])] = &[];
    const ENDINGS: &[(bool, &[&[&str]])] = &[(true, &[&["-y", "-xa"], &["-x", "-k"]])];
    for (name, rules, affixes, templates, compounds, expect) in [
        (
            "the same one twice",
            GRADES,
            &["-x", "-x"][..],
            NONE,
            "",
            Limits,
        ),
        (
            "two of one class",
            BY_CLASS,
            &["-x", "-y"],
            NONE,
            "",
            Limits,
        ),
        (
            "both in one suffix",
            GRADES,
            &["-xyx", "-yi"],
            NONE,
            "",
            Limits,
        ),
        (
            "a derivation and an ending",
            GRADES,
            &["-x", "-k"],
            ENDINGS,
            "",
            Limits,
        ),
        (
            "the same, one class",
            BY_CLASS,
            &["-x"],
            ENDINGS,
            "",
            Limits,
        ),
        (
            "before another suffix",
            BY_CLASS,
            &["-x", "-yti"],
            NONE,
            "",
            Limits,
        ),
        (
            "at a compound joint",
            GRADES,
            &["-x", "-x"],
            NONE,
            "<",
            Limits,
        ),
        (
            "at a joint, one class",
            BY_CLASS,
            &["-x", "-y"],
            NONE,
            "<>",
            Acts,
        ),
        (
            "right to left",
            BY_CLASS_BACK,
            &["-x", "-y"],
            NONE,
            "",
            Limits,
        ),
        (
            "all at once",
            BY_CLASS_AT_ONCE,
            &["-x", "-y"],
            NONE,
            "",
            Limits,
        ),
    ] {
        let strata = [Stratum {
            rules,
            affixes,
            templates,
        }];
        let toy = Toy {
            roots: &["ka", "ti"],
            strata: &strata,
            compounds,
        };
        check(name, &toy, expect);
    }
}

/// Each of these words was once read with the filter off only; where a condition names the shape nothing is limited.
#[test]
fn shapes_that_read_by_an_unneeded_node() {
    for (name, xml, why) in [
        (
            "a rule changes what its run holds",
            include_str!("deletion_tails_cases/o-f0.xml"),
            Some(TailOff::ChangesItsOwnRun),
        ),
        (
            "a rule makes a second trigger",
            include_str!("deletion_tails_cases/p-f0.xml"),
            Some(TailOff::MadeByRule),
        ),
        (
            "two roots and suffixes that vanish",
            include_str!("deletion_tails_cases/r4a-f0.xml"),
            None,
        ),
        (
            "a root that is deleted whole",
            include_str!("deletion_tails_cases/r4b-f0.xml"),
            None,
        ),
        (
            "a root that is deleted whole before two suffixes",
            include_str!("deletion_tails_cases/r4c-f0.xml"),
            None,
        ),
        (
            "a left side nothing has to stand in",
            include_str!("deletion_tails_cases/r1a-f0.xml"),
            None,
        ),
        (
            "the same before a vowel, in a deletion",
            include_str!("deletion_tails_cases/r1b-f0.xml"),
            None,
        ),
        (
            "two segments another deletion takes",
            include_str!("deletion_tails_cases/r2a-f0.xml"),
            None,
        ),
        (
            "the same, right to left",
            include_str!("deletion_tails_cases/r2b-f0.xml"),
            None,
        ),
        (
            "a second trigger under a rule with a side nothing has to stand in",
            include_str!("deletion_tails_cases/r3b-f0.xml"),
            Some(TailOff::MadeByRule),
        ),
    ] {
        let grammar = load(xml);
        let (on, off) = both(&grammar);
        let report = on.deletion_tail_report();
        assert_eq!(
            report.off.as_ref().map(|off| off.1),
            why,
            "{name}: {report:?}"
        );
        assert_eq!(report.acts(), why.is_none(), "{name}: {report:?}");
        compare(name, &on, &off, &words("ktaixyz", 4));
        assert_eq!(
            generated(&grammar, &on, &off).lost_by_restriction,
            Vec::<String>::new(),
            "{name}"
        );
    }
}

const COPY_NEXT: &str = r#"<PhonologicalRule id="p{id}"><Name>p{id}</Name><VariableFeatures><VariableFeature id="v{id}" name="a" phonologicalFeature="name"/></VariableFeatures><PhoneticInput><PhoneticSequence><Segment segment="ck"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="any"><AlphaVariables><AlphaVariable variableFeature="v{id}"/></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="any"><AlphaVariables><AlphaVariable variableFeature="v{id}"/></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;

/// Phonological features alone keep the filter off, whatever the rules are.
#[test]
fn features_leave_the_filter_off() {
    let strata = one(GRADES, SUFFIXES);
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    check_one("features", &toy.grammar(true), &Off(TailOff::Features));
    check_one("no features", &toy.grammar(false), &Limits);
}

#[test]
fn alpha_variables() {
    let strata = one(&[COPY_NEXT, "a > i / _ x", "x > ", "y > "], SUFFIXES);
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    check_one(
        "a segment copies the next",
        &toy.grammar(true),
        &Off(TailOff::Features),
    );
}

#[test]
fn realizational_affixes() {
    const SLOTS: &[&[&str]] = &[&["R:-xi", "R:-k"]];
    let strata = [Stratum {
        rules: GRADES,
        affixes: &["-yt"],
        templates: &[(true, SLOTS)],
    }];
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    check("realizational", &toy, Limits);
}

#[test]
fn affixes_of_other_kinds() {
    for (name, affixes, expect) in [
        ("boundaries", &["-+xi", "-+yt", "-k"][..], Limits),
        ("modified base", &["^-xi", "-yt", "-k"], Everywhere),
    ] {
        let strata = one(GRADES, affixes);
        let toy = Toy {
            roots: KAK,
            strata: &strata,
            compounds: "",
        };
        check(name, &toy, expect);
    }
}

/// Each grammar holds a rule whose two sites break each other, and its word is read only by putting a segment back where no suffix can.
#[test]
fn sites_that_break_each_other_leave_the_filter_off() {
    for (name, xml, word, why) in [
        (
            "a change and a deletion",
            include_str!("deletion_shape_cases/b.xml"),
            "aakik",
            TailOff::DeletingSitesBreak,
        ),
        (
            "one sound into two",
            include_str!("deletion_shape_cases/d.xml"),
            "tktka",
            TailOff::ResizingBreaks,
        ),
        (
            "one sound into two, all at once",
            include_str!("deletion_shape_cases/e.xml"),
            "iaaaa",
            TailOff::ResizingBreaks,
        ),
    ] {
        let grammar = load(xml);
        let (on, off) = both(&grammar);
        let got = compare(name, &on, &off, &[word.to_string()]);
        assert!(got.readings > 0, "{name}: {word} is read");
        let report = on.deletion_tail_report();
        assert_eq!(
            report.off.as_ref().map(|off| off.1),
            Some(why),
            "{name}: {report:?}"
        );
        compare(name, &on, &off, &words("ktaixy", 3));
    }
}

/// A rule, in the XML `Toy` takes whole, with one subrule for each output, left environment and right environment.
fn subrules(order: &str, target: &str, each: &[(&str, &str, &str)]) -> String {
    let side = |name: &str, nodes: &str| {
        match nodes {
        "" => String::new(),
        nodes => format!("<{name}Environment><PhoneticTemplate><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate></{name}Environment>"),
    }
    };
    let input = match target {
        "" => String::new(),
        nodes => {
            format!("<PhoneticInput><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticInput>")
        }
    };
    let each: String = each
        .iter()
        .map(|(output, left, right)| {
            format!(
                "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{output}</PhoneticSequence></PhoneticOutput><Environment>{}{}</Environment></PhonologicalSubrule>",
                side("Left", left),
                side("Right", right)
            )
        })
        .collect();
    format!("<PhonologicalRule id=\"p{{id}}\" multipleApplicationOrder=\"{order}\"><Name>p{{id}}</Name>{input}<PhonologicalSubrules>{each}</PhonologicalSubrules></PhonologicalRule>")
}

fn whole_rule(order: &str, target: &str, output: &str, left: &str, right: &str) -> String {
    subrules(order, target, &[(output, left, right)])
}

/// `letters` as the nodes of a pattern, `?` after one making it optional.
fn nodes(letters: &str) -> String {
    let mut out = String::new();
    let mut rest = letters.chars().peekable();
    while let Some(c) = rest.next() {
        let one = format!("<Segment segment=\"c{c}\"/>");
        if rest.next_if_eq(&'?').is_some() {
            write!(
                out,
                "<OptionalSegmentSequence min=\"0\" max=\"1\">{one}</OptionalSegmentSequence>"
            )
            .unwrap();
        } else {
            out += &one;
        }
    }
    out
}

const LTR: &str = "leftToRightIterative";
const RTL: &str = "rightToLeftIterative";
const AT_ONCE: &str = "simultaneous";

/// A rule of `whole_rule`, its parts written as in `nodes`.
fn short(order: &str, target: &str, each: &[(&str, &str, &str)]) -> String {
    let each: Vec<[String; 3]> = each
        .iter()
        .map(|(o, l, r)| [nodes(o), nodes(l), nodes(r)])
        .collect();
    let each: Vec<(&str, &str, &str)> = each
        .iter()
        .map(|[o, l, r]| (o.as_str(), l.as_str(), r.as_str()))
        .collect();
    subrules(order, &nodes(target), &each)
}

/// Rules that change the number of sounds or change several at once: in `lost`, two sites of the rule undo what the other needs, so the word is read only while an `x` is restored where no suffix can put one; in `kept`, the same kind of rule has no such sites and the filter acts.
#[test]
fn rules_that_change_several_sounds_or_their_number() {
    struct Case {
        name: &'static str,
        rule: String,
        root: &'static str,
        word: &'static str,
    }
    let case = |name, rule, root, word| Case {
        name,
        rule,
        root,
        word,
    };
    let lost = [
        (
            case(
                "one sound into three",
                short(LTR, "k", &[("tii", "", "k?x")]),
                "kk",
                "tiitiia",
            ),
            TailOff::ResizingBreaks,
        ),
        (
            case(
                "two sounds into one",
                short(LTR, "kt", &[("i", "", "k?t?x")]),
                "ktkt",
                "iia",
            ),
            TailOff::ResizingBreaks,
        ),
        (
            case(
                "two insertions, all at once",
                short(AT_ONCE, "", &[("i", "t", "ky?x"), ("i", "tk", "y?x")]),
                "tky",
                "tikiya",
            ),
            TailOff::ResizingBreaks,
        ),
    ];
    let kept = [
        case(
            "one sound into three",
            short(LTR, "k", &[("tii", "", "a?x")]),
            "ka",
            "tiiaa",
        ),
        case(
            "two sounds into one",
            short(LTR, "kt", &[("i", "", "a?x")]),
            "kta",
            "iaa",
        ),
        case(
            "two insertions, all at once",
            short(AT_ONCE, "", &[("i", "t", "kx"), ("i", "k", "tx")]),
            "tk",
            "tika",
        ),
    ];
    let lost = lost.into_iter().map(|(case, why)| (case, Some(why)));
    for (case, why) in lost.chain(kept.into_iter().map(|case| (case, None))) {
        let name = format!("{}, {why:?}", case.name);
        let rules = [case.rule.as_str(), "x > "];
        let strata = one(&rules, &["-xa"]);
        let toy = Toy {
            roots: &[case.root],
            strata: &strata,
            compounds: "",
        };
        let (on, off) = both(&toy.grammar(false));
        let (a, b) = (on.parse_word(case.word), off.parse_word(case.word));
        assert!(!b.analyses.is_empty(), "{name}: {}", case.word);
        for reading in &b.analyses {
            assert!(
                a.analyses.contains(reading),
                "{name}: {} loses {reading:?}",
                case.word
            );
        }
        let report = on.deletion_tail_report();
        assert_eq!(
            report.off.as_ref().map(|off| off.1),
            why,
            "{name}: {report:?}"
        );
        assert_eq!(report.acts(), why.is_none(), "{name}: {report:?}");
    }
}

/// Rules of each kind that may change the number of sounds, or change several: which of them let the filter act.
#[test]
fn which_rules_let_the_filter_act() {
    let unproved = || Off(TailOff::ShapeNotProved);
    for (name, rule, expect) in [
        ("one into one", short(LTR, "k", &[("t", "", "x")]), Limits),
        ("one into two", short(LTR, "k", &[("ti", "", "x")]), Limits),
        (
            "one into one, two or none",
            short(LTR, "k", &[("t", "", "x"), ("ti", "", "y"), ("", "a", "a")]),
            Limits,
        ),
        ("two into one", short(LTR, "kt", &[("i", "", "x")]), Limits),
        (
            "two into one, all at once",
            short(AT_ONCE, "kt", &[("i", "", "x")]),
            Limits,
        ),
        (
            "one inserted at once",
            short(AT_ONCE, "", &[("i", "k", "x")]),
            Limits,
        ),
        (
            "two into one, where two places can share a sound",
            short(LTR, "kk", &[("i", "", "x")]),
            unproved(),
        ),
        (
            "three into one, where the last can be the first",
            short(LTR, "kak", &[("i", "", "x")]),
            unproved(),
        ),
        (
            "two into two",
            short(LTR, "kt", &[("ti", "", "x")]),
            unproved(),
        ),
        (
            "two deleted",
            short(LTR, "kt", &[("", "", "x")]),
            unproved(),
        ),
        (
            "two into one or two",
            short(LTR, "kt", &[("i", "", "x"), ("ti", "", "y")]),
            unproved(),
        ),
        (
            "one inserted, one after another",
            short(LTR, "", &[("i", "k", "x")]),
            unproved(),
        ),
        (
            "two inserted at once",
            short(AT_ONCE, "", &[("ia", "k", "x")]),
            unproved(),
        ),
        (
            "one or two inserted at once",
            short(AT_ONCE, "", &[("i", "k", "x"), ("ia", "t", "y")]),
            unproved(),
        ),
    ] {
        let rules = [rule.as_str(), "x > ", "y > "];
        let strata = one(&rules, SUFFIXES);
        let toy = Toy {
            roots: KAK,
            strata: &strata,
            compounds: "",
        };
        check_one(name, &toy.grammar(false), &expect);
    }
}

/// Grammars outside the condition that lost a reading when the filter acted on them: the word, a reading it must keep, and what keeps the filter off.
#[test]
fn grammars_that_lost_a_reading_leave_the_filter_off() {
    for (name, xml, word, why) in [
        (
            "two sounds into two or none, right to left",
            include_str!("deletion_shape_cases/two-into-two-or-none.xml"),
            "iaakk",
            TailOff::Features,
        ),
        (
            "the same without features",
            include_str!("deletion_shape_cases/two-into-two-or-none-no-features.xml"),
            "iaakk",
            TailOff::ShapeNotProved,
        ),
        (
            "two sounds into two, where a false place shares a sound with a true one",
            include_str!("deletion_shape_cases/two-into-two.xml"),
            "tttt",
            TailOff::ShapeNotProved,
        ),
        (
            "two sounds inserted at once",
            include_str!("deletion_shape_cases/two-inserted.xml"),
            "atkat",
            TailOff::ShapeNotProved,
        ),
    ] {
        let (on, off) = both(&load(xml));
        let got = compare(name, &on, &off, &[word.to_string()]);
        assert!(got.readings > 0, "{name}: {word} is read");
        let report = on.deletion_tail_report();
        assert_eq!(
            report.off.as_ref().map(|off| off.1),
            Some(why),
            "{name}: {report:?}"
        );
    }
}

/// The old duplicate test (divergence gh-1904) dropped a different one of two stems with the filter than without it.
#[test]
fn a_circumfix_keeps_every_stem_where_the_filter_acts() {
    for (xml, word) in [
        (include_str!("deletion_shape_cases/circumfix.xml"), "ppqppp"),
        (
            include_str!("deletion_shape_cases/circumfix-mirrored.xml"),
            "pppqpp",
        ),
    ] {
        let (on, off) = both(&load(xml));
        assert!(on.deletion_tail_report().acts());
        let got = compare(word, &on, &off, &[word.to_string()]);
        assert_eq!(got.readings, 2, "{word}");
    }
}

/// The one rule in the way is named; two rules, or features, are not.
#[test]
fn the_message_names_a_rule_that_alone_keeps_the_filter_off() {
    for (rules, affixes, features, expect) in [
        (&["kt > ti", "x > "][..], &["-xi"][..], false, Some("p0")),
        (&["kt > ti", "ak > ta", "x > "], &["-xi"], false, None),
        (&["kt > ti", "x > "], &["-xi"], true, None),
    ] {
        let strata = one(rules, affixes);
        let toy = Toy {
            roots: KAK,
            strata: &strata,
            compounds: "",
        };
        let (on, _) = both(&toy.grammar(features));
        let report = on.deletion_tail_report();
        assert!(report.off.is_some(), "{report:?}");
        let message = report.message();
        assert_eq!(
            message.as_ref().map(|m| m.contains(expect.unwrap_or("?"))),
            expect.map(|_| true),
            "{message:?}"
        );
    }
}

/// The rules of `toy` that are named as showing a shape.
fn shaped(rules: &[&str], features: bool) -> Vec<(String, TailOff)> {
    let strata = one(rules, SUFFIXES);
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    pg_rules::cache::unsound_rules(&toy.grammar(features))
}

#[test]
fn rules_whose_sites_cannot_break_each_other_are_not_named() {
    const A: &str = "<Segment segment=\"ca\"/>";
    const I: &str = "<Segment segment=\"ci\"/>";
    const K: &str = "<Segment segment=\"ck\"/>";
    const VOWEL: &str = "<SimpleContext naturalClass=\"vow\"/>";
    let many =
        format!("<OptionalSegmentSequence min=\"1\" max=\"-1\">{K}</OptionalSegmentSequence>{A}");
    for (name, rule) in [
        (
            "a change its neighbours still match",
            whole_rule("simultaneous", A, I, VOWEL, VOWEL),
        ),
        (
            "a deletion no two sites of which can reach each other",
            whole_rule("simultaneous", K, "", A, I),
        ),
        (
            "one sound into two, the first of them the same",
            whole_rule("leftToRightIterative", A, &format!("{A}{I}"), "", A),
        ),
        (
            "one sound into two all at once, beside sounds it does not change",
            whole_rule("simultaneous", A, &format!("{I}{I}"), K, K),
        ),
        (
            "an environment that repeats without end",
            whole_rule("simultaneous", A, I, "", &many),
        ),
        (
            "two sounds into one, neither of them in the environment",
            short(LTR, "kt", &[("i", "a", "a")]),
        ),
        (
            "two sounds into one all at once, neither of them in the environment",
            short(AT_ONCE, "kt", &[("i", "a", "a")]),
        ),
        (
            "two sounds into two, one after the other",
            short(LTR, "kt", &[("iy", "", "k?t?x")]),
        ),
        (
            "one insertion that is undone in the reverse order",
            short(LTR, "", &[("i", "t", "k?x")]),
        ),
        (
            "insertions all at once that cannot stand in each other's environment",
            short(AT_ONCE, "", &[("i", "t", "k"), ("i", "y", "k")]),
        ),
        (
            "insertions at one place",
            short(AT_ONCE, "", &[("i", "t", "k")]),
        ),
    ] {
        for features in [true, false] {
            assert_eq!(
                shaped(&[&rule, "x > "], features),
                vec![],
                "{name}, features {features}"
            );
        }
    }
}

#[test]
fn rules_whose_sites_can_break_each_other_are_named() {
    let vowel = "<SimpleContext naturalClass=\"vow\"/>";
    let (a, i, t) = (nodes("a"), nodes("i"), nodes("t"));
    let before = format!("{vowel}{t}{a}");
    let after = format!("{a}{t}{vowel}");
    for (name, rule, why) in [
        (
            "the later site inside the earlier one, right to left",
            short(RTL, "kt", &[("i", "xk?t?", "")]),
            TailOff::ResizingBreaks,
        ),
        (
            "one site is enough where the number of sounds changes",
            short(AT_ONCE, "kt", &[("i", "", "k?t?x")]),
            TailOff::ResizingBreaks,
        ),
        (
            "one sound into two beside a deletion of the same rule",
            short(LTR, "k", &[("ti", "", "kx"), ("", "", "x")]),
            TailOff::ResizingBreaks,
        ),
        (
            "insertions of two subrules, one after the other",
            short(LTR, "", &[("i", "t", "kx"), ("i", "k", "x")]),
            TailOff::ResizingBreaks,
        ),
        (
            "insertions all at once, where the first subrule waits for the second",
            short(AT_ONCE, "", &[("i", "t", "kx"), ("i", "k", "x")]),
            TailOff::ResizingBreaks,
        ),
        (
            "two sites that leave each other standing, each broken by a third",
            subrules(
                AT_ONCE,
                &a,
                &[
                    (&i, "", &before),
                    (&i, &after, ""),
                    (&i, "", &t),
                    (&i, &t, ""),
                ],
            ),
            TailOff::SitesBreakEachOther,
        ),
    ] {
        for features in [true, false] {
            assert_eq!(
                shaped(&[&rule, "x > "], features),
                vec![("p0".to_string(), why)],
                "{name}, features {features}"
            );
        }
    }
}

#[test]
fn a_rule_past_a_limit_is_named() {
    let k = "<Segment segment=\"ck\"/>";
    let long =
        format!("<OptionalSegmentSequence min=\"0\" max=\"100\">{k}</OptionalSegmentSequence>");
    let rule = whole_rule(
        "simultaneous",
        "<Segment segment=\"ca\"/>",
        "<Segment segment=\"ci\"/>",
        "",
        &long,
    );
    assert_eq!(
        shaped(&[&rule, "x > "], true),
        vec![("p0".to_string(), TailOff::ShapeNotChecked)]
    );
}

/// Regression for #1896 + #1725: widening an earlier leftover stops a repeat splice instead of looping forever.
#[test]
fn widened_leftover_does_not_repeat_under_two_into_one_or_two() {
    let rule = short(LTR, "kt", &[("i", "", "x"), ("ti", "", "y")]);
    let rules = [rule.as_str(), "x > ", "y > "];
    let strata = one(&rules, SUFFIXES);
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    let (on, off) = both(&toy.grammar(false));
    compare("two into one or two", &on, &off, &["ii".to_string()]);
}

fn custom_grammar(
    roots: &[&str],
    rules: &[&str],
    strata_xml: &str,
    pos_ids: &[&str],
) -> Arc<pg_grammar_model::model::Grammar> {
    let mut segments = String::new();
    for c in SEGMENTS.chars() {
        write!(segments, "<SegmentDefinition id=\"c{c}\"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>").unwrap();
    }
    let mut pos_xml = String::new();
    for p in pos_ids {
        write!(
            pos_xml,
            "<PartOfSpeech id=\"{p}\"><Name>{p}</Name></PartOfSpeech>"
        )
        .unwrap();
    }
    let mut rules_xml = String::new();
    for (i, r) in rules.iter().enumerate() {
        rules_xml += &rule_xml(i, r);
    }
    let mut roots_xml = String::new();
    for root in roots {
        let (spell, pos) = root.split_once(':').unwrap_or((root, "n"));
        let pos_attr = if pos.is_empty() {
            String::new()
        } else {
            format!(" partOfSpeech=\"{pos}\"")
        };
        write!(roots_xml, "<LexicalEntry id=\"e{spell}\"{pos_attr} partial=\"false\"><Allomorphs><Allomorph id=\"a{spell}\"><PhoneticShape>{spell}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{spell}</MorphemeId></LexicalEntry>").unwrap();
    }
    let xml = format!("<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech>{pos_xml}</PartsOfSpeech><CharacterDefinitionTable id=\"t\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"any\"><Name>Any</Name></FeatureNaturalClass><SegmentNaturalClass id=\"high\"><Name>High</Name><Segment segment=\"ci\"/></SegmentNaturalClass><SegmentNaturalClass id=\"vow\"><Name>Vow</Name><Segment segment=\"ca\"/><Segment segment=\"ci\"/></SegmentNaturalClass><SegmentNaturalClass id=\"trigger\"><Name>Trigger</Name><Segment segment=\"cx\"/><Segment segment=\"cy\"/></SegmentNaturalClass></NaturalClasses><PhonologicalRuleDefinitions>{rules_xml}</PhonologicalRuleDefinitions><Strata>{}</Strata></Language></HermitCrabInput>", strata_xml.replace("{ROOTS}", &roots_xml));
    load(&xml)
}

fn compound_with_flags(
    id: &str,
    second_first: bool,
    head_pos: &str,
    non_head_pos: &str,
    out_pos: &str,
    inflect: bool,
    derive: bool,
) -> String {
    let some = "<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"any\"/></OptionalSegmentSequence>";
    let (a, b) = if second_first { ("n", "h") } else { ("h", "n") };
    format!("<CompoundingRule id=\"{id}\" headPartsOfSpeech=\"{head_pos}\" nonHeadPartsOfSpeech=\"{non_head_pos}\" outputPartOfSpeech=\"{out_pos}\" inflectBeforeCompounding=\"{inflect}\" deriveBeforeCompounding=\"{derive}\"><Name>{id}</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id=\"{id}h\">{some}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id=\"{id}n\">{some}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{id}{a}\"/><CopyFromInput index=\"{id}{b}\"/></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>")
}

fn compare_multiset(name: &str, on: &Morpher, off: &Morpher, words: &[String]) -> Compared {
    let mut total = Compared {
        readings: 0,
        work: (0, 0),
    };
    for word in words {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        assert_eq!(
            pg_parse::result_multiset(&a.analyses),
            pg_parse::result_multiset(&b.analyses),
            "{name}: {word}"
        );
        total.readings += a.analyses.len();
        total.work.0 += a.work_steps;
        total.work.1 += b.work_steps;
    }
    total
}

fn assert_has_morphemes(m: &Morpher, word: &str, expected: &[&str]) {
    let g = m.grammar();
    let mut want: Vec<&str> = expected.to_vec();
    want.sort_unstable();
    let all: Vec<Vec<&str>> = m
        .parse_word(word)
        .structured
        .iter()
        .map(|a| {
            let mut got: Vec<&str> = a
                .morpheme_ids
                .iter()
                .map(|&id| g.morphemes[id as usize].xml_key.as_str())
                .collect();
            got.sort_unstable();
            got
        })
        .collect();
    assert!(
        all.iter().any(|got| got == &want),
        "{word}: expected {want:?}, got {all:?}"
    );
}

fn has_morphemes(m: &Morpher, word: &str, expected: &[&str]) -> bool {
    let g = m.grammar();
    let mut want: Vec<&str> = expected.to_vec();
    want.sort_unstable();
    m.parse_word(word).structured.iter().any(|a| {
        let mut got: Vec<&str> = a
            .morpheme_ids
            .iter()
            .map(|&id| g.morphemes[id as usize].xml_key.as_str())
            .collect();
        got.sort_unstable();
        got == want
    })
}

#[test]
fn flagged_head_final_with_empty_or_nontrigger_nonfinal_keeps_pruning() {
    for (name, nonfinal_slot, inflect) in [
        ("empty off", "", false),
        ("empty on", "", true),
        ("nontrigger on", "-k", true),
    ] {
        let m_fin = affix_xml("mf", "-xi", "mf");
        let (slot_def, slot_ids) = if nonfinal_slot.is_empty() {
            (String::new(), "")
        } else {
            (affix_xml("mnf", nonfinal_slot, "mnf"), "mnf")
        };
        let c = compound_with_flags("c", true, "n", "n", "n", inflect, false);
        let strata = format!(
            "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"c\" phonologicalRules=\"p0 p1 p2\"><Name>S0</Name><MorphologicalRuleDefinitions>{m_fin}{slot_def}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name><Slot morphologicalRules=\"mf\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"{slot_ids}\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
        );
        let g = custom_grammar(
            &["ka", "ti", "ak"],
            &["a > i / _ x", "x > ", "y > "],
            &strata,
            &["n"],
        );
        let (on, off) = both(&g);
        assert!(on.deletion_tail_report().acts(), "{name}");
        let got = compare_multiset(name, &on, &off, &words("ktai", LONGEST));
        assert!(got.work.0 < got.work.1, "{name}: {:?}", got.work);
    }
    // Same work steps between empty-nonfinal flag off and flag on.
    let make = |inflect: bool, slot: &str| {
        let m_fin = affix_xml("mf", "-xi", "mf");
        let (slot_def, slot_ids) = if slot.is_empty() {
            (String::new(), "")
        } else {
            (affix_xml("mnf", slot, "mnf"), "mnf")
        };
        let c = compound_with_flags("c", true, "n", "n", "n", inflect, false);
        let strata = format!(
            "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{m_fin}{slot_def}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name><Slot morphologicalRules=\"mf\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"{slot_ids}\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
        );
        custom_grammar(
            &["ka", "ti", "ak"],
            &["a > i / _ x", "x > "],
            &strata,
            &["n"],
        )
    };
    let ws = words("ktai", LONGEST);
    let (base_on, base_off) = both(&make(false, ""));
    let (flag_on, flag_off) = both(&make(true, ""));
    let base = compare_multiset("base", &base_on, &base_off, &ws);
    let flagged = compare_multiset("flagged", &flag_on, &flag_off, &ws);
    assert_eq!(
        flagged.work.0, base.work.0,
        "empty non-final template must not expand work"
    );
    let (nt_on, nt_off) = both(&make(true, "-k"));
    let nt = compare_multiset("nontrigger", &nt_on, &nt_off, &ws);
    assert!(
        nt.work.0 < nt.work.1,
        "nontrigger non-final template must still prune: {:?}",
        nt.work
    );
}

#[test]
fn nonhead_exit_caps_order_inside_against_leaks() {
    // Non-final template has non-trigger -k; derivational mrule has trigger -x.
    let make = |inflect: bool, derive: bool| {
        let md = affix_xml("md", "-x", "md");
        let mnf = affix_xml("mnf", "-k", "mnf");
        let c = compound_with_flags("c", true, "n", "n", "n", inflect, derive);
        let strata = format!(
            "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{md}{mnf}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mnf\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
        );
        custom_grammar(
            &["ak", "ka", "ti"],
            &["a > i / _ x", "x > "],
            &strata,
            &["n"],
        )
    };
    let mut ws = words("ktai", LONGEST);
    ws.push("ik".into());
    ws.push("ikak".into());
    let (base_on, base_off) = both(&make(false, false));
    let (flag_on, flag_off) = both(&make(true, false));
    let base = compare_multiset("base", &base_on, &base_off, &ws);
    let flagged = compare_multiset("inflect only", &flag_on, &flag_off, &ws);
    // Compare against flag-off with the same normal-word derivational rule `md`; the direct `fits` cap check lives in `pg-rules::rewrite::deletion::suffix_order::tests`.
    assert!(
        flagged.work.0 < flagged.work.1,
        "must still prune: {:?}",
        flagged.work
    );
    assert!(
        flagged.work.0 <= base.work.0 + base.work.0 / 10,
        "inflect-only must stay near baseline: {:?} vs {:?}",
        flagged.work,
        base.work
    );

    // Mirror: non-final template has trigger -x; derivational rule has non-trigger -k; derive=true, inflect=false.
    let make_mirror = |derive: bool| {
        let md = affix_xml("md", "-k", "md");
        let mnf = affix_xml("mnf", "-x", "mnf");
        let c = compound_with_flags("c", true, "n", "n", "n", false, derive);
        let strata = format!(
            "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{md}{mnf}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mnf\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
        );
        custom_grammar(
            &["ak", "ka", "ti"],
            &["a > i / _ x", "x > "],
            &strata,
            &["n"],
        )
    };
    let (mb_on, mb_off) = both(&make_mirror(false));
    let (md_on, md_off) = both(&make_mirror(true));
    let mb = compare_multiset("mirror base", &mb_on, &mb_off, &ws);
    let md = compare_multiset("mirror derive", &md_on, &md_off, &ws);
    assert!(
        md.work.0 <= mb.work.0 + mb.work.0 / 10,
        "derive-only must stay near baseline: {:?} vs {:?}",
        md.work,
        mb.work
    );
    assert!(
        md.work.0 < md.work.1,
        "mirror must still prune: {:?}",
        md.work
    );
}

#[test]
fn nonhead_trigger_inflect_and_derive_with_deleted_head_and_cross_boundary() {
    // Trigger in non-final template (inflect=true), plus 1-segment deleted head root y and cross-boundary a > i / _ t.
    let mnf = affix_xml("mnf", "-x", "mnf");
    let c = compound_with_flags("c", true, "n", "n", "n", true, false);
    let strata = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"c\" phonologicalRules=\"p0 p1 p2 p3\"><Name>S0</Name><MorphologicalRuleDefinitions>{mnf}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mnf\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g = custom_grammar(
        &["ka", "ti", "y"],
        &["a > i / _ x", "k > t / _ i", "x > ", "y > "],
        &strata,
        &["n"],
    );
    let (on, off) = both(&g);
    let mut ws = words("ktai", LONGEST);
    ws.extend(["titi".into(), "ti".into(), "ka".into()]);
    compare_multiset("inflect trigger", &on, &off, &ws);
    assert_has_morphemes(&on, "titi", &["eka", "mnf", "eti"]);
    assert_has_morphemes(&on, "ti", &["eka", "mnf", "ey"]);

    // Trigger in derivational rule (derive=true), cross-boundary rule across compound boundary.
    let md = affix_xml("md", "-x", "md");
    let c2 = compound_with_flags("c", true, "n", "n", "n", false, true);
    let strata2 = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md c\" phonologicalRules=\"p0 p1 p2\"><Name>S0</Name><MorphologicalRuleDefinitions>{md}{c2}</MorphologicalRuleDefinitions><AffixTemplates/><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g2 = custom_grammar(
        &["ka", "ta"],
        &["a > i / _ x", "x > ", "a > i / _ t"],
        &strata2,
        &["n"],
    );
    let (on2, off2) = both(&g2);
    let mut ws2 = words("ktai", LONGEST);
    ws2.push("kita".into());
    compare_multiset("derive trigger", &on2, &off2, &ws2);
    assert_has_morphemes(&on2, "kita", &["eka", "md", "eta"]);
}

#[test]
fn disjoint_compound_rules_and_shared_rule_sites() {
    // c1 is inflect-only, c2 is derive-only; template has non-trigger -k and deriv has trigger -x.
    let md = affix_xml("md", "-x", "md");
    let mnf = affix_xml("mnf", "-k", "mnf");
    let c1 = compound_with_flags("c1", true, "n", "n", "n", true, false);
    let c2 = compound_with_flags("c2", true, "n", "n", "n", false, true);
    let strata = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md c1 c2\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{md}{mnf}{c1}{c2}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mnf\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g = custom_grammar(
        &["ka", "ta", "ak"],
        &["a > i / _ x", "x > "],
        &strata,
        &["n"],
    );
    let (on, off) = both(&g);
    let mut ws = words("ktai", LONGEST);
    ws.extend(["kita".into(), "kika".into(), "kakta".into(), "kikta".into()]);
    compare_multiset("disjoint compounds", &on, &off, &ws);
    // c2 admits [ka+md][ta] -> kita; c1 admits [ka+mnf][ta] -> kakta; neither admits [ka+md+mnf][ta] -> kikta.
    assert_has_morphemes(&on, "kita", &["eka", "md", "eta"]);
    assert_has_morphemes(&on, "kakta", &["eka", "mnf", "eta"]);
    assert!(!has_morphemes(&on, "kikta", &["eka", "md", "mnf", "eta"]));

    // Same MRuleId in final template AND sd.mrules, with inflect=true, derive=false: must stay excluded from non-head.
    let make_shared = |inflect: bool| {
        let ms = affix_xml("ms", "-x", "ms");
        let c = compound_with_flags("c", true, "n", "n", "n", inflect, false);
        let strata = format!(
            "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"ms c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{ms}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name><Slot morphologicalRules=\"ms\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
        );
        custom_grammar(&["ka", "ta"], &["a > i / _ x", "x > "], &strata, &["n"])
    };
    let (sb_on, sb_off) = both(&make_shared(false));
    let (sf_on, sf_off) = both(&make_shared(true));
    let sb = compare_multiset("shared base", &sb_on, &sb_off, &ws);
    let sf = compare_multiset("shared inflect", &sf_on, &sf_off, &ws);
    assert_eq!(
        sf.work.0, sb.work.0,
        "shared MRuleId in final+mrules must not enter inflect-only non-head"
    );

    // Same MRuleId in final template AND non-final template, with inflect=true, derive=false: must stay included.
    let ms = affix_xml("ms", "-x", "ms");
    let c = compound_with_flags("c", true, "n", "n", "n", true, false);
    let strata_nf = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{ms}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name><Slot morphologicalRules=\"ms\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"ms\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g_nf = custom_grammar(&["ka", "ta"], &["a > i / _ x", "x > "], &strata_nf, &["n"]);
    let (sn_on, sn_off) = both(&g_nf);
    compare_multiset("shared final+nonfinal", &sn_on, &sn_off, &ws);
    assert_has_morphemes(&sn_on, "kita", &["eka", "ms", "eta"]);
}

#[test]
fn nonhead_circumfix_null_between_both_flags_nested_pos_coexist_and_strata() {
    // 1. Circumfix on non-head, null affix between two non-head suffixes.
    let m_circ = affix_xml("mc", "t-xi", "mc");
    let m_null = affix_xml("m0", "-", "m0");
    let m_k = affix_xml("mk", "-k", "mk");
    let c = compound_with_flags("c", true, "n", "n", "n", true, true);
    let strata = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"m0 c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{m_circ}{m_null}{m_k}{c}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mc\" optional=\"true\"><Name>0</Name></Slot><Slot morphologicalRules=\"mk\" optional=\"true\"><Name>1</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g = custom_grammar(&["ka", "ta"], &["a > i / _ x", "x > "], &strata, &["n"]);
    let (on, off) = both(&g);
    let mut ws = words("ktai", LONGEST);
    ws.extend([
        "tkiiita".into(),
        "tkiita".into(),
        "tkita".into(),
        "tkiikta".into(),
    ]);
    compare_multiset("circumfix+null+both", &on, &off, &ws);
    assert_has_morphemes(&on, "tkiita", &["eka", "mc", "eta"]);

    // 2. Both inflect+derive (slot0 -> deriv -> slot1) + nested compound as head [nh2][nh1][h1].
    let m_s0 = affix_xml("s0", "-x", "s0");
    let m_d = affix_xml("md", "-k", "md");
    let m_s1 = affix_xml("s1", "-a", "s1");
    let cb = compound_with_flags("cb", true, "n", "n", "n", true, true);
    let strata2 = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md cb\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{m_s0}{m_d}{m_s1}{cb}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"s0\" optional=\"true\"><Name>0</Name></Slot><Slot morphologicalRules=\"s1\" optional=\"true\"><Name>1</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g2 = custom_grammar(&["ka", "t"], &["a > i / _ x", "x > "], &strata2, &["n"]);
    let (on2, off2) = both(&g2);
    let mut ws2 = words("ktai", LONGEST);
    ws2.extend(["kikt".into(), "kakat".into(), "kiat".into(), "kikit".into()]);
    compare_multiset("slot0-deriv-slot1+nested", &on2, &off2, &ws2);
    assert_has_morphemes(&on2, "kikt", &["eka", "s0", "md", "et"]);
    assert_has_morphemes(&on2, "kakat", &["eka", "md", "s1", "et"]);
    assert_has_morphemes(&on2, "kiat", &["eka", "s0", "s1", "et"]);

    // 3. PoS-changing rule inside non-final template feeding non_head_required_syn_fs.
    let m_nv = affix_xml("mnv", "-a n>v", "mnv");
    let m_vv = affix_xml("mvv", "-x v>v", "mvv");
    let cv = compound_with_flags("cv", true, "v", "v", "v", true, false);
    let strata3 = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"cv\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{m_nv}{m_vv}{cv}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"v\" final=\"true\"><Name>TFV</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mnv\" optional=\"true\"><Name>0</Name></Slot><Slot morphologicalRules=\"mvv\" optional=\"true\"><Name>1</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g3 = custom_grammar(
        &["ka:n", "ti:v"],
        &["a > i / _ x", "x > "],
        &strata3,
        &["n", "v"],
    );
    let (on3, off3) = both(&g3);
    let mut ws3 = words("ktai", LONGEST);
    ws3.push("kaiti".into());
    compare_multiset("pos-changing nonfinal", &on3, &off3, &ws3);
    assert_has_morphemes(&on3, "kaiti", &["eka", "mnv", "mvv", "eti"]);

    // 4. Head-initial + flagged head-final coexistence (head_after_root = true subsumes exits).
    let m_x = affix_xml("mx", "-x", "mx");
    let c_hf = compound_with_flags("chf", true, "n", "n", "n", true, false);
    let c_hi = compound_with_flags("chi", false, "n", "n", "n", false, false);
    let strata4 = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"chf chi\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{m_x}{c_hf}{c_hi}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mx\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g4 = custom_grammar(&["ka", "ta"], &["a > i / _ x", "x > "], &strata4, &["n"]);
    let (on4, off4) = both(&g4);
    let mut ws4 = words("ktai", LONGEST);
    ws4.extend(["kita".into(), "taki".into()]);
    compare_multiset("head-initial+flagged", &on4, &off4, &ws4);
    assert_has_morphemes(&on4, "kita", &["eka", "mx", "eta"]);

    // 5. Multi-stratum isolation: stratum 0 non-final template has trigger -x; stratum 1 has flagged compound with non-trigger non-final -k.
    let m0 = affix_xml("m0", "-x", "m0");
    let m1 = affix_xml("m1", "-k", "m1");
    let cs = compound_with_flags("cs", true, "n", "n", "n", true, false);
    let strata5 = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{m0}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF0</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>T0</Name><Slot morphologicalRules=\"m0\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum><Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"cs\" phonologicalRules=\"\"><Name>S1</Name><MorphologicalRuleDefinitions>{m1}{cs}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"true\"><Name>TF1</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>T1</Name><Slot morphologicalRules=\"m1\" optional=\"true\"><Name>0</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries/></Stratum>"
    );
    let g5 = custom_grammar(
        &["ka", "ta", "ak"],
        &["a > i / _ x", "x > "],
        &strata5,
        &["n"],
    );
    let (on5, off5) = both(&g5);
    let mut ws5 = words("ktai", LONGEST);
    ws5.extend(["kita".into(), "kakta".into(), "ik".into()]);
    compare_multiset("multi-stratum isolation", &on5, &off5, &ws5);
}

#[test]
fn nonhead_prefix_or_null_supplying_compound_pos_keeps_outermost_suffix() {
    // 1. deriveBeforeCompounding: suffix -x (n>n) + prefix t- (n>v) before v+v compound -> tkiti.
    let md = affix_xml("md", "-x n>n", "md");
    let mp = affix_xml("mp", "t- n>v", "mp");
    let c = compound_with_flags("c", true, "v", "v", "v", false, true);
    let strata = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md mp c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{md}{mp}{c}</MorphologicalRuleDefinitions><AffixTemplates/><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g = custom_grammar(
        &["ka:n", "ti:v"],
        &["a > i / _ x", "x > "],
        &strata,
        &["n", "v"],
    );
    let (on, off) = both(&g);
    assert!(on.deletion_tail_report().acts());
    let mut ws = words("ktai", LONGEST);
    ws.push("tkiti".into());
    compare_multiset("derive prefix pos", &on, &off, &ws);
    assert_has_morphemes(&on, "tkiti", &["eka", "md", "mp", "eti"]);

    // 2. deriveBeforeCompounding: suffix -x (n>n) + null affix (n>v) before v+v compound -> kiti.
    let mn = affix_xml("mn", "- n>v", "mn");
    let strata_null = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"md mn c\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{md}{mn}{c}</MorphologicalRuleDefinitions><AffixTemplates/><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g_null = custom_grammar(
        &["ka:n", "ti:v"],
        &["a > i / _ x", "x > "],
        &strata_null,
        &["n", "v"],
    );
    let (on_null, off_null) = both(&g_null);
    assert!(on_null.deletion_tail_report().acts());
    let mut ws_null = words("ktai", LONGEST);
    ws_null.push("kiti".into());
    compare_multiset("derive null pos", &on_null, &off_null, &ws_null);
    assert_has_morphemes(&on_null, "kiti", &["eka", "md", "mn", "eti"]);

    // 3. inflectBeforeCompounding: non-final slot 0 -x (n>n) + slot 1 t- (n>v) before v+v compound -> tkiti.
    let mnf = affix_xml("mnf", "-x n>n", "mnf");
    let mpf = affix_xml("mpf", "t- n>v", "mpf");
    let ci = compound_with_flags("ci", true, "v", "v", "v", true, false);
    let strata_infl = format!(
        "<Stratum characterDefinitionTable=\"t\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"ci\" phonologicalRules=\"p0 p1\"><Name>S0</Name><MorphologicalRuleDefinitions>{mnf}{mpf}{ci}</MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"v\" final=\"true\"><Name>TFV</Name></AffixTemplate><AffixTemplate requiredPartsOfSpeech=\"n\" final=\"false\"><Name>TNF</Name><Slot morphologicalRules=\"mnf\" optional=\"true\"><Name>0</Name></Slot><Slot morphologicalRules=\"mpf\" optional=\"true\"><Name>1</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries>{{ROOTS}}</LexicalEntries></Stratum>"
    );
    let g_infl = custom_grammar(
        &["ka:n", "ti:v"],
        &["a > i / _ x", "x > "],
        &strata_infl,
        &["n", "v"],
    );
    let (on_infl, off_infl) = both(&g_infl);
    assert!(on_infl.deletion_tail_report().acts());
    compare_multiset("inflect prefix pos", &on_infl, &off_infl, &ws);
    assert_has_morphemes(&on_infl, "tkiti", &["eka", "mnf", "mpf", "eti"]);
}
