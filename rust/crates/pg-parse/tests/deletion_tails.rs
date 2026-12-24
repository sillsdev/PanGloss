//! Undoing a deletion only where the deleted segment can stand finds the readings that undoing it everywhere finds, and the ones forward generation makes, for small invented grammars; `x` and `y` are triggers that rules read and later rules delete.
#![allow(clippy::print_stderr)]

use pg_parse::engine_config::{EngineConfig, EngineSwitches};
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
        let xml = format!("<HermitCrabInput><Language><Name>Toy</Name><PartsOfSpeech><PartOfSpeech id=\"n\"><Name>n</Name></PartOfSpeech><PartOfSpeech id=\"v\"><Name>v</Name></PartOfSpeech></PartsOfSpeech>{system}<CharacterDefinitionTable id=\"t\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"cplus\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"any\"><Name>Any</Name></FeatureNaturalClass><SegmentNaturalClass id=\"high\"><Name>High</Name><Segment segment=\"ci\"/></SegmentNaturalClass></NaturalClasses><PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions><Strata>{strata}</Strata></Language></HermitCrabInput>");
        Arc::new(pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{e:?}\n{xml}")))
    }
}

fn config(on: bool) -> EngineConfig {
    EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            deletion_tails: on,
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
    for features in [true, false] {
        check_one(
            &format!("{name}, features {features}"),
            &toy.grammar(features),
            &expect,
        );
    }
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
    assert!(got.work.0 <= got.work.1, "{name}: dearer {:?}", got.work);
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
    let unreadable = name.starts_with("realizational") || name == "modified base, features false";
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

/// No two of these can put their triggers side by side.
const SUFFIXES: &[&str] = &["-xi", "-yt", "-ya", "-k"];

#[test]
fn suffix_triggers() {
    for (name, affixes, expect) in [
        ("first in a suffix", SUFFIXES, Limits),
        ("inside and last", &["-kxi", "-ty", "-a"][..], Limits),
        (
            "two in a row",
            &["-xyi", "-yxx", "-x", "-k"],
            Off(TailOff::CanMeet),
        ),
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
            &[" > x / k _ a", "a > i / _ x", "x > "],
            Everywhere,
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
            Off(TailOff::CanMeet),
        ),
        (
            "a segment comes between",
            &["a > i / _ x", " > k / x _ i", "x > ", "y > "],
            Limits,
        ),
        (
            // The test does not tie the two halves together, so it sees two triggers that could meet.
            "the next segment splits",
            &["i > ta / x _", "a > i / _ x", "x > ", "y > "],
            Off(TailOff::CanMeet),
        ),
        (
            "the next two join",
            &["it > a / x _", "x > ", "y > "],
            Off(TailOff::CanMeet),
        ),
        (
            "the trigger trades places",
            &["switch > xi", "a > i / _ x", "x > ", "y > "],
            Everywhere,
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
    check("clitics after a template", &toy, Off(TailOff::CanMeet));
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
    for features in [true, false] {
        for (spelling, surface, expect) in [
            ("kaxti", "kiti", Everywhere),
            ("kaxty", "kit", Everywhere),
            ("tatak", "tatak", Limits),
        ] {
            supplied_root(&grammar.grammar(features), spelling, surface, expect);
        }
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

/// Where two deleted segments can stand side by side, one optional node cannot stand for both, so nothing is limited.
#[test]
fn triggers_that_meet() {
    for (name, xml) in [
        (
            "a vowel goes between them",
            include_str!("deletion_tails_cases/a-f1.xml"),
        ),
        (
            "a vowel goes between them, no features",
            include_str!("deletion_tails_cases/a-f0.xml"),
        ),
        ("two slots", include_str!("deletion_tails_cases/c-f1.xml")),
        (
            "two slots, no features",
            include_str!("deletion_tails_cases/c-f0.xml"),
        ),
        (
            "the same one twice",
            include_str!("deletion_tails_cases/d-f1.xml"),
        ),
        (
            "the same one twice, no features",
            include_str!("deletion_tails_cases/d-f0.xml"),
        ),
    ] {
        let grammar = load(xml);
        let (on, off) = both(&grammar);
        let report = on.deletion_tail_report();
        assert!(
            matches!(report.off, Some((_, TailOff::CanMeet))),
            "{name}: {report:?}"
        );
        let got = compare(name, &on, &off, &words("ktaixyz", 3));
        assert_eq!(got.work.0, got.work.1, "{name}");
        assert_eq!(
            generated(&grammar, &on, &off).lost_by_restriction,
            Vec::<String>::new(),
            "{name}"
        );
    }
}

/// Each of these words was once read with the filter off only; where a condition names the shape nothing is limited.
#[test]
fn shapes_that_read_by_an_unneeded_node() {
    for (name, xml, why) in [
        (
            "a rule changes what its run holds",
            include_str!("deletion_tails_cases/o-f1.xml"),
            Some(TailOff::ChangesItsOwnRun),
        ),
        (
            "the same, no features",
            include_str!("deletion_tails_cases/o-f0.xml"),
            Some(TailOff::ChangesItsOwnRun),
        ),
        (
            "a rule makes a second trigger",
            include_str!("deletion_tails_cases/p-f1.xml"),
            Some(TailOff::MadeByRule),
        ),
        (
            "the same, no features",
            include_str!("deletion_tails_cases/p-f0.xml"),
            Some(TailOff::MadeByRule),
        ),
        (
            "two roots and suffixes that vanish, features 0",
            include_str!("deletion_tails_cases/r4a-f0.xml"),
            None,
        ),
        (
            "two roots and suffixes that vanish, features 1",
            include_str!("deletion_tails_cases/r4a-f1.xml"),
            None,
        ),
        (
            "a root that is deleted whole, features 0",
            include_str!("deletion_tails_cases/r4b-f0.xml"),
            None,
        ),
        (
            "a root that is deleted whole, features 1",
            include_str!("deletion_tails_cases/r4b-f1.xml"),
            None,
        ),
        (
            "a root that is deleted whole before two suffixes, features 0",
            include_str!("deletion_tails_cases/r4c-f0.xml"),
            None,
        ),
        (
            "a root that is deleted whole before two suffixes, features 1",
            include_str!("deletion_tails_cases/r4c-f1.xml"),
            None,
        ),
        (
            "a left side nothing has to stand in, features 0",
            include_str!("deletion_tails_cases/r1a-f0.xml"),
            None,
        ),
        (
            "a left side nothing has to stand in, features 1",
            include_str!("deletion_tails_cases/r1a-f1.xml"),
            None,
        ),
        (
            "the same before a vowel, in a deletion, features 0",
            include_str!("deletion_tails_cases/r1b-f0.xml"),
            None,
        ),
        (
            "the same before a vowel, in a deletion, features 1",
            include_str!("deletion_tails_cases/r1b-f1.xml"),
            None,
        ),
        (
            "two segments another deletion takes, features 0",
            include_str!("deletion_tails_cases/r2a-f0.xml"),
            None,
        ),
        (
            "two segments another deletion takes, features 1",
            include_str!("deletion_tails_cases/r2a-f1.xml"),
            None,
        ),
        (
            "the same, right to left, features 0",
            include_str!("deletion_tails_cases/r2b-f0.xml"),
            None,
        ),
        (
            "the same, right to left, features 1",
            include_str!("deletion_tails_cases/r2b-f1.xml"),
            None,
        ),
        (
            "a second trigger under a rule with a side nothing has to stand in, features 0",
            include_str!("deletion_tails_cases/r3b-f0.xml"),
            Some(TailOff::MadeByRule),
        ),
        (
            "a second trigger under a rule with a side nothing has to stand in, features 1",
            include_str!("deletion_tails_cases/r3b-f1.xml"),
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

#[test]
fn alpha_variables() {
    let strata = one(&[COPY_NEXT, "a > i / _ x", "x > ", "y > "], SUFFIXES);
    let toy = Toy {
        roots: KAK,
        strata: &strata,
        compounds: "",
    };
    // The copy can make a trigger from `k`, so nothing is limited.
    check_one("a segment copies the next", &toy.grammar(true), &Everywhere);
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
