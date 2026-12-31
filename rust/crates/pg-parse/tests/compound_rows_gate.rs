//! Compound rows change work only: invented compound grammars read every word alike with the reuse on and off.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

use pg_grammar_model::model::{Grammar, LexEntryId, MRuleId, MorphRuleDef};
use pg_parse::engine_config::{EngineConfig, EngineSwitches, SearchSwitches};
use pg_parse::{
    GenMorpheme, Morpher, ParseOptions, ParseOutcome, ParseRun, RootAuthority, SuppliedRoot,
    SuppliedRootOverlay,
};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::stratum::{split_reuses, RuleRef};
use pg_rules::trace::TreeTraceSink;

/// SplitMix64, so a seed names one grammar on every platform.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T>(&mut self, of: &'a [T]) -> &'a T {
        &of[self.below(of.len())]
    }
}

const LETTERS: [char; 6] = ['p', 'b', 't', 'd', 'a', 'i'];

/// A pattern item: `C`, `V`, `A` (any segment), `+` (the boundary) or a letter.
fn item(c: char) -> String {
    match c {
        'C' | 'V' | 'A' => format!(r#"<SimpleContext naturalClass="nc{c}" />"#),
        '+' => r#"<BoundaryMarker boundary="bnd" />"#.to_string(),
        c => format!(r#"<Segment segment="c{c}" />"#),
    }
}

fn sequence(spec: &str) -> String {
    if spec.is_empty() {
        return String::new();
    }
    let items: String = spec.chars().map(item).collect();
    format!("<PhoneticSequence>{items}</PhoneticSequence>")
}

fn environment(left: &str, right: &str) -> String {
    let side = |tag: &str, spec: &str| {
        if spec.is_empty() {
            String::new()
        } else {
            format!(
                "<{tag}><PhoneticTemplate>{}</PhoneticTemplate></{tag}>",
                sequence(spec)
            )
        }
    };
    format!(
        "<Environment>{}{}</Environment>",
        side("LeftEnvironment", left),
        side("RightEnvironment", right)
    )
}

/// A deletion, a change, an insertion or a voicing that agrees by a variable, in any direction.
fn phonological_rule(rng: &mut Rng, id: &str) -> String {
    let order = rng.pick(&[
        "leftToRightIterative",
        "rightToLeftIterative",
        "rightToLeftIterative",
        "simultaneous",
    ]);
    let envs = ["", "V", "C", "a", "i", "t", "+", "V+", "+C"];
    let (mut left, right) = (*rng.pick(&envs), *rng.pick(&envs));
    if left.is_empty() && right.is_empty() {
        left = "V";
    }
    let segment = rng.pick(&LETTERS).to_string();
    let mut variables = "";
    let (input, output) = match rng.below(5) {
        0 | 1 => (sequence(&segment), String::new()),
        2 => (
            sequence(&segment),
            sequence(&rng.pick(&LETTERS).to_string()),
        ),
        3 => (String::new(), sequence(&segment)),
        _ => {
            variables = r#"<VariableFeatures><VariableFeature id="va" name="a" phonologicalFeature="voice" /></VariableFeatures>"#;
            let agreeing = r#"<PhoneticSequence><SimpleContext naturalClass="ncC"><AlphaVariables><AlphaVariable variableFeature="va" /></AlphaVariables></SimpleContext></PhoneticSequence>"#;
            let side = if rng.chance(50) {
                "LeftEnvironment"
            } else {
                "RightEnvironment"
            };
            return format!(
                r#"<PhonologicalRule id="{id}" multipleApplicationOrder="{order}"><Name>{id}</Name>{variables}<PhoneticInput>{}</PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput>{agreeing}</PhoneticOutput><Environment><{side}><PhoneticTemplate>{agreeing}</PhoneticTemplate></{side}></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
                sequence("C")
            );
        }
    };
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="{order}"><Name>{id}</Name>{variables}<PhoneticInput>{input}</PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput>{output}</PhoneticOutput>{}</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        environment(left, right)
    )
}

fn any_run(min: u8) -> String {
    format!(
        r#"<OptionalSegmentSequence min="{min}" max="-1">{}</OptionalSegmentSequence>"#,
        item('A')
    )
}

/// A prefix or suffix, sometimes across a boundary.
fn affix_rule(rng: &mut Rng, id: &str, from: &str, to: &str) -> String {
    let text = *rng.pick(&["a", "i", "t", "p", "da", "ti", "at"]);
    let joint = if rng.chance(30) { "+" } else { "" };
    let copy = format!(r#"<CopyFromInput index="{id}s" />"#);
    let insert =
        |s: String| format!("<InsertSegments><PhoneticShape>{s}</PhoneticShape></InsertSegments>");
    let output = if rng.chance(40) {
        insert(format!("{text}{joint}")) + &copy
    } else {
        copy + &insert(format!("{joint}{text}"))
    };
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{from}" outputPartOfSpeech="{to}"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id="{id}sub"><MorphologicalInput><PhoneticSequence id="{id}s">{}</PhoneticSequence></MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{id}</MorphemeId></MorphologicalRule>"#,
        any_run(1)
    )
}

fn compounding_rule(rng: &mut Rng, id: &str) -> String {
    let parts = ["posN", "posN", "posV", "posN posV"];
    let (head, non_head, out) = (
        *rng.pick(&parts),
        *rng.pick(&parts),
        *rng.pick(&["posN", "posN", "posV"]),
    );
    let options = *rng.pick(&[
        "",
        "",
        r#"inflectBeforeCompounding="true""#,
        r#"deriveBeforeCompounding="true""#,
        r#"inflectBeforeCompounding="true" deriveBeforeCompounding="true""#,
    ]);
    let restriction = if rng.chance(20) {
        r#"nonHeadProdRestrictionsMprFeatures="mA""#
    } else {
        ""
    };
    let applications = if rng.chance(40) {
        r#"multipleApplication="2""#
    } else {
        ""
    };
    let subrules: String = (0..1 + usize::from(rng.chance(25)))
        .map(|k| {
            // The head first or last, with or without a boundary or a linking segment.
            let join = *rng.pick(&["nh", "nh", "hn", "hn", "n+h", "h+n", "nah"]);
            let output: String = join
                .chars()
                .map(|c| match c {
                    'n' => format!(r#"<CopyFromInput index="{id}n{k}" />"#),
                    'h' => format!(r#"<CopyFromInput index="{id}h{k}" />"#),
                    link => format!("<InsertSegments><PhoneticShape>{link}</PhoneticShape></InsertSegments>"),
                })
                .collect();
            let shaped = |rng: &mut Rng| match rng.below(6) {
                0 => item('C') + &any_run(0),
                1 => any_run(0) + &item('V'),
                _ => any_run(1),
            };
            let (head, non_head) = (shaped(rng), shaped(rng));
            format!(r#"<CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="{id}h{k}">{head}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="{id}n{k}">{non_head}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></CompoundingSubrule>"#)
        })
        .collect();
    format!(
        r#"<CompoundingRule id="{id}" headPartsOfSpeech="{head}" nonHeadPartsOfSpeech="{non_head}" outputPartOfSpeech="{out}" {options} {restriction} {applications}><Name>{id}</Name><CompoundingSubrules>{subrules}</CompoundingSubrules></CompoundingRule>"#
    )
}

fn entry(rng: &mut Rng, id: usize) -> String {
    let length = 1 + rng.below(3);
    let form: String = (0..length)
        .map(|i| {
            if (i + id).is_multiple_of(2) {
                *rng.pick(&LETTERS[..4])
            } else {
                *rng.pick(&LETTERS[4..])
            }
        })
        .collect();
    let pos = rng.pick(&["posN", "posN", "posV"]);
    let class = rng.pick(&["mA", "mB"]);
    format!(
        r#"<LexicalEntry id="e{id}" partOfSpeech="{pos}" ruleFeatures="{class}"><Allomorphs><Allomorph id="a{id}"><PhoneticShape>{form}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>m{id}</MorphemeId></LexicalEntry>"#
    )
}

struct Invented {
    xml: String,
    max_stems: u32,
}

fn invent(seed: u64) -> Invented {
    let rng = &mut Rng(seed);
    let segment = |s: char, cons: &str, voice: &str, front: &str| {
        format!(
            r#"<SegmentDefinition id="c{s}"><Representations><Representation>{s}</Representation></Representations><FeatureValue feature="cons" symbolValues="cons{cons}" /><FeatureValue feature="voice" symbolValues="voice{voice}" /><FeatureValue feature="front" symbolValues="front{front}" /></SegmentDefinition>"#
        )
    };
    let segments = [
        segment('p', "P", "M", "M"),
        segment('b', "P", "P", "M"),
        segment('t', "P", "M", "P"),
        segment('d', "P", "P", "P"),
        segment('a', "M", "P", "M"),
        segment('i', "M", "P", "P"),
    ]
    .concat();
    let system: String = ["cons", "voice", "front"]
        .iter()
        .map(|f| format!(r#"<SymbolicFeature id="{f}"><Name>{f}</Name><Symbols><Symbol id="{f}P">+</Symbol><Symbol id="{f}M">-</Symbol></Symbols></SymbolicFeature>"#))
        .collect();
    let class = |id: &str, members: &str| {
        let members: String = members
            .chars()
            .map(|c| format!(r#"<Segment segment="c{c}" />"#))
            .collect();
        format!(
            r#"<SegmentNaturalClass id="nc{id}"><Name>{id}</Name>{members}</SegmentNaturalClass>"#
        )
    };
    let classes = class("C", "pbtd") + &class("V", "ai") + &class("A", "pbtdai");

    let mut phonology = String::new();
    let mut strata = String::new();
    let layers = 1 + usize::from(rng.chance(25));
    let order = |rng: &mut Rng| {
        if rng.chance(20) {
            "linear"
        } else {
            "unordered"
        }
    };
    let mut roots = 0;
    for layer in 0..layers {
        let rules: Vec<String> = (0..rng.below(3)).map(|i| format!("ph{layer}{i}")).collect();
        for id in &rules {
            phonology += &phonological_rule(rng, id);
        }
        let mut definitions = String::new();
        let mut ordinary = Vec::new();
        let mut templates = String::new();
        let compounds = if layer == 0 {
            1 + usize::from(rng.chance(60))
        } else {
            usize::from(rng.chance(20))
        };
        for i in 0..compounds {
            let id = format!("cr{layer}{i}");
            definitions += &compounding_rule(rng, &id);
            ordinary.push(id);
        }
        // Derivational affixes, which the unordered cascade tries before and after compounding.
        for i in 0..rng.below(3) {
            let id = format!("d{layer}{i}");
            let (from, to) = (*rng.pick(&["posN", "posV"]), "posN");
            definitions += &affix_rule(rng, &id, from, to);
            ordinary.push(id);
        }
        for (name, last) in [("First", false), ("Last", true)] {
            if !rng.chance(50) {
                continue;
            }
            let slots: String = (0..1 + rng.below(2))
                .map(|i| {
                    let id = format!("t{layer}{name}{i}");
                    definitions += &affix_rule(rng, &id, "posN", "posN");
                    format!(r#"<Slot morphologicalRules="{id}" optional="true"><Name>{id}</Name></Slot>"#)
                })
                .collect();
            write!(templates, r#"<AffixTemplate requiredPartsOfSpeech="posN" final="{last}"><Name>{name}{layer}</Name>{slots}</AffixTemplate>"#)
                .expect("a string takes any write");
        }
        let entries: String = if layer == 0 {
            (0..3 + rng.below(6))
                .map(|_| {
                    roots += 1;
                    entry(rng, roots)
                })
                .collect()
        } else {
            roots += 1;
            entry(rng, roots)
        };
        let rule_ref = if rules.is_empty() {
            String::new()
        } else {
            format!(r#"phonologicalRules="{}""#, rules.join(" "))
        };
        let templates = if templates.is_empty() {
            templates
        } else {
            format!("<AffixTemplates>{templates}</AffixTemplates>")
        };
        write!(
            strata,
            r#"<Stratum characterDefinitionTable="table" morphologicalRuleOrder="{}" {rule_ref} morphologicalRules="{}"><Name>S{layer}</Name><MorphologicalRuleDefinitions>{definitions}</MorphologicalRuleDefinitions>{templates}<LexicalEntries>{entries}</LexicalEntries></Stratum>"#,
            order(rng),
            ordinary.join(" "),
        )
        .expect("a string takes any write");
    }
    let phonology = if phonology.is_empty() {
        phonology
    } else {
        format!("<PhonologicalRuleDefinitions>{phonology}</PhonologicalRuleDefinitions>")
    };
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd"><HermitCrabInput><Language><Name>Invented</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>{system}</PhonologicalFeatureSystem><MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mA">A</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="mB">B</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable id="table"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bnd"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses>{classes}</NaturalClasses>{phonology}<Strata>{strata}</Strata></Language></HermitCrabInput>"#
    );
    Invented {
        xml,
        max_stems: 2 + u32::from(rng.chance(35)),
    }
}

const CAP: usize = 400_000;

/// A parser with or without rows; `supplied` adds a root the grammar does not own.
fn parser(g: &Arc<Grammar>, rows: bool, cap: usize, supplied: Option<&str>) -> Morpher {
    let config = EngineConfig::cli()
        .with_work_cap(cap)
        .with_switches(EngineSwitches {
            search: SearchSwitches {
                compound_rows: rows,
                ..SearchSwitches::default()
            },
            ..Default::default()
        });
    let Some(form) = supplied else {
        return config.build(Arc::clone(g));
    };
    let root = SuppliedRoot {
        entry_id: "supplied".into(),
        realization_id: "supplied:0".into(),
        lexical_spelling: form.into(),
        gloss: String::new(),
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        stratum: pg_grammar_model::model::StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = SuppliedRootOverlay::build(g, vec![root]).expect("overlay");
    config.build_with_overlay(Arc::clone(g), Arc::new(overlay))
}

/// The grammar's parts a reuse is counted under.
const PARTS: [(&str, &str); 7] = [
    ("deletion", "<PhoneticOutput></PhoneticOutput>"),
    ("right to left", "rightToLeftIterative"),
    ("variables", "<VariableFeatures>"),
    ("boundary", "+</PhoneticShape>"),
    ("first member options", "BeforeCompounding"),
    ("two compound rules", "id=\"cr01\""),
    ("two strata", "<Name>S1</Name>"),
];

fn readings(outcome: &ParseOutcome) -> Vec<String> {
    let analyses = outcome.analyses.iter().map(|a| format!("{a:?}"));
    let structured = outcome.structured.iter().map(|a| format!("{a:?}"));
    let mut out: Vec<String> = analyses.chain(structured).collect();
    out.sort();
    out
}

/// Forward-generated words: a head, one or two first members and up to two affixes.
fn generated(rng: &mut Rng, g: &Grammar, morpher: &Morpher) -> BTreeSet<String> {
    let affixes: Vec<MRuleId> = (0..g.mrules.len())
        .map(|i| MRuleId(i as u32))
        .filter(|id| matches!(g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(_)))
        .collect();
    let mut out = BTreeSet::new();
    for _ in 0..40 {
        let root = |rng: &mut Rng| LexEntryId(rng.below(g.entries.len()) as u32);
        let head = root(rng);
        let mut others = vec![GenMorpheme::NonHead(root(rng))];
        if rng.chance(20) {
            others.push(GenMorpheme::NonHead(root(rng)));
        }
        for _ in 0..rng.below(3) {
            if !affixes.is_empty() {
                let at = rng.below(others.len() + 1);
                others.insert(at, GenMorpheme::Rule(*rng.pick(&affixes)));
            }
        }
        let made = morpher.generate_words(head, &others, pg_featstruct::FeatureStruct::EMPTY);
        out.extend(made.into_iter().take(4).map(|w| w.replace('+', "")));
    }
    out
}

struct Listener;

impl Recorder for Listener {
    fn record(&self, _decision: Decision<'_>) {}
}

#[derive(Default, Debug)]
struct Seen {
    grammars: usize,
    refused: usize,
    words: usize,
    read: usize,
    generated: usize,
    generated_read: usize,
    reuses: u64,
    capped_off: usize,
    capped_on: usize,
    steps_on: u64,
    steps_off: u64,
    capped_sweeps: usize,
    observed: usize,
    /// Reuses in grammars that have each of `PARTS`.
    by_part: [u64; PARTS.len()],
}

impl Seen {
    fn add(&mut self, o: &Seen) {
        self.grammars += o.grammars;
        self.refused += o.refused;
        self.words += o.words;
        self.read += o.read;
        self.generated += o.generated;
        self.generated_read += o.generated_read;
        self.reuses += o.reuses;
        self.capped_off += o.capped_off;
        self.capped_on += o.capped_on;
        self.steps_on += o.steps_on;
        self.steps_off += o.steps_off;
        self.capped_sweeps += o.capped_sweeps;
        self.observed += o.observed;
        for (mine, theirs) in self.by_part.iter_mut().zip(o.by_part) {
            *mine += theirs;
        }
    }
}

fn check(seed: u64, seen: &mut Seen) {
    let invented = invent(seed);
    let mut g = match pg_grammar::load(&invented.xml) {
        Ok(g) => g,
        Err(e) => {
            seen.refused += 1;
            assert!(seed > 20, "seed {seed}: {e:?}");
            return;
        }
    };
    g.max_stem_count = invented.max_stems;
    let g = Arc::new(g);
    seen.grammars += 1;
    let rng = &mut Rng(seed ^ 0x5eed);
    let supplied = rng.chance(20).then(|| *rng.pick(&["pab", "tid", "ada"]));
    let (on, off) = (
        parser(&g, true, CAP, supplied),
        parser(&g, false, CAP, supplied),
    );
    let made = generated(rng, &g, &off);
    seen.generated += made.len();
    let mut words: BTreeSet<String> = made.clone();
    // Near misses of the generated words, and words no generator chose.
    for word in &made {
        let mut letters: Vec<char> = word.chars().collect();
        if letters.is_empty() {
            continue;
        }
        let at = rng.below(letters.len());
        match rng.below(3) {
            0 => drop(letters.remove(at)),
            1 => letters.insert(at, *rng.pick(&LETTERS)),
            _ => letters[at] = *rng.pick(&LETTERS),
        }
        words.insert(letters.into_iter().collect());
    }
    for _ in 0..40 {
        let length = 2 + rng.below(5);
        words.insert((0..length).map(|_| *rng.pick(&LETTERS)).collect());
    }
    // Roots side by side, where a compounding rule has many places to split.
    let forms: Vec<&str> = made.iter().map(String::as_str).take(6).collect();
    for _ in 0..20 {
        if !forms.is_empty() {
            let joined = format!("{}{}", rng.pick(&forms), rng.pick(&LETTERS));
            words.insert(joined);
            words.insert(format!("{}{}", rng.pick(&forms), rng.pick(&forms)));
        }
    }
    words.retain(|w| !w.is_empty() && w.chars().count() <= 10);
    let options = ParseOptions::default();
    for (i, word) in words.iter().enumerate() {
        let before = split_reuses();
        let a = on.parse_word_opts(word, &options);
        let reused = split_reuses() - before;
        let b = off.parse_word_opts(word, &options);
        assert_eq!(
            split_reuses() - before,
            reused,
            "seed {seed} {word}: off reused"
        );
        seen.reuses += reused;
        for (count, (_, mark)) in seen.by_part.iter_mut().zip(PARTS) {
            if invented.xml.contains(mark) {
                *count += reused;
            }
        }
        seen.words += 1;
        seen.steps_on += a.work_steps as u64;
        seen.steps_off += b.work_steps as u64;
        seen.capped_on += usize::from(a.capped);
        seen.capped_off += usize::from(b.capped);
        assert!(
            a.work_steps <= b.work_steps,
            "seed {seed} {word}: {} steps with rows, {} without",
            a.work_steps,
            b.work_steps
        );
        assert!(
            !a.capped || b.capped,
            "seed {seed} {word}: only rows capped"
        );
        if !b.capped {
            assert_eq!(
                readings(&a),
                readings(&b),
                "seed {seed} {word}\n{}",
                invented.xml
            );
        }
        // A word that only rows finish must finish with every reading.
        if b.capped && !a.capped {
            let full = parser(&g, false, CAP * 100, supplied).parse_word_opts(word, &options);
            assert!(!full.capped, "seed {seed} {word}: the reference capped");
            assert_eq!(
                readings(&a),
                readings(&full),
                "seed {seed} {word}: finished"
            );
        }
        seen.read += usize::from(!a.analyses.is_empty());
        seen.generated_read += usize::from(made.contains(word) && !a.analyses.is_empty());
        if reused == 0 {
            continue;
        }
        // Every cap the word can be stopped at: with rows it is never worse off, and never wrongly complete.
        if i % 7 == 0 {
            for percent in [5, 25, 50, 75, 90, 100] {
                let cap = (b.work_steps * percent / 100).max(1);
                let a = parser(&g, true, cap, supplied).parse_word_opts(word, &options);
                let b = parser(&g, false, cap, supplied).parse_word_opts(word, &options);
                seen.capped_sweeps += usize::from(b.capped);
                assert!(!a.capped || b.capped, "seed {seed} {word} cap {cap}");
                if !a.capped {
                    let mut full = off.parse_word_opts(word, &options);
                    // A percentage of a capped run's steps can exceed the cap that stopped it.
                    if full.capped {
                        full =
                            parser(&g, false, CAP * 100, supplied).parse_word_opts(word, &options);
                    }
                    assert!(!full.capped, "seed {seed} {word}: the reference capped");
                    assert_eq!(
                        readings(&a),
                        readings(&full),
                        "seed {seed} {word} cap {cap}"
                    );
                }
            }
        }
        if i % 5 == 0 && !a.capped {
            seen.observed += 1;
            let run = ParseRun::default().observer(&Listener);
            let observed = on.parse_word_run(word, &options, &run).0;
            let stats = on.stats_collector();
            let run = ParseRun::default().stats(&stats);
            let counted = on.parse_word_run(word, &options, &run).0;
            for other in [&observed, &counted] {
                assert_eq!(a.analyses, other.analyses, "seed {seed} {word}: observed");
                assert_eq!(
                    a.work_steps, other.work_steps,
                    "seed {seed} {word}: observed"
                );
                assert!(!other.capped, "seed {seed} {word}: observed");
            }
            let sink = TreeTraceSink::new();
            let before = split_reuses();
            let traced = on
                .parse_word_run(word, &options, &ParseRun::default().trace(&sink))
                .0;
            assert_eq!(
                split_reuses(),
                before,
                "seed {seed} {word}: a tree trace reused"
            );
            if !traced.capped {
                assert_eq!(
                    readings(&a),
                    readings(&traced),
                    "seed {seed} {word}: traced"
                );
            }
            // A rule selector is fixed for the parse, so rows made under it are its own.
            let banned = MRuleId(rng.below(g.mrules.len()) as u32);
            let admit = move |rule: RuleRef| rule != RuleRef::MRule(banned);
            let selected = |m: &Morpher| {
                let run = ParseRun::default().select(None, Some(&admit));
                m.parse_word_run(word, &options, &run).0
            };
            let (a, b) = (selected(&on), selected(&off));
            if !b.capped {
                assert_eq!(readings(&a), readings(&b), "seed {seed} {word}: selector");
            }
        }
    }
}

/// `PG_COMPOUND_ROWS_FUZZ=<first>:<count>` runs those seeds in place of the fixed small run.
#[test]
fn random_compound_grammars_read_the_same_with_and_without_rows() {
    let asked = std::env::var("PG_COMPOUND_ROWS_FUZZ").ok().map(|spec| {
        let (first, count) = spec.split_once(':').expect("first:count");
        (
            first.parse::<u64>().expect("first seed"),
            count.parse::<u64>().expect("seed count"),
        )
    });
    let (first, count) = asked.unwrap_or((1, 40));
    let threads = if asked.is_some() { 4 } else { 1 };
    let next = std::sync::atomic::AtomicU64::new(first);
    let total = std::sync::Mutex::new(Seen::default());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed >= first + count {
                    break;
                }
                let mut seen = Seen::default();
                check(seed, &mut seen);
                total.lock().expect("no seed panicked").add(&seen);
            });
        }
    });
    let seen = total.into_inner().expect("no seed panicked");
    println!("{seen:?}");
    assert!(seen.reuses > 500, "{seen:?}");
    assert!(seen.by_part.iter().all(|n| *n > 0), "{seen:?}");
    assert!(seen.capped_sweeps > 0, "{seen:?}");
    assert!(seen.read > 100, "{seen:?}");
    assert!(seen.steps_on < seen.steps_off, "{seen:?}");
}
