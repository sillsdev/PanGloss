//! The cascade analyzer plus `confirm_pin_groups` against plain HC over generated grammars.

mod cascade_fuzz;

use std::collections::BTreeSet;

use cascade_fuzz::features::Feature;
use cascade_fuzz::gate::{run, Admission, Candidate, GateConfig, Report};
use cascade_fuzz::gen::Generated;
use cascade_fuzz::hc::{self, Outcome, ReadoutMode, Status};
use cascade_fuzz::parts::{self, Floors};
use pg_cascade::BuildMeter;
use pg_foma::cascade_intersect::{build_cascade, check_all, Accounting};
use pg_foma::differential::multiset;
use pg_foma_runtime::cascade_analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_foma_runtime::pin_confirm::{confirm_pin_groups, PinGroup};
use pg_grammar::model::{Grammar, LexEntryId, MRuleId};
use pg_parse::Morpher;

const NAMED: [&str; 9] = [
    "families with a blockable rule",
    "supplied roots",
    "several character tables",
    "stem-editing compounding",
    "metathesis with a middle node",
    "overlapping simultaneous multi-token focus",
    "class Modify without feature lanes",
    "unbounded truncation",
    "root natural-class node",
];

struct CascadeCandidate {
    grammar: &'static std::sync::Arc<Grammar>,
    morpher: Morpher,
    admission: Admission,
    analyzer: Option<CascadeAnalyzer>,
    accounting: Option<Accounting>,
}

impl CascadeCandidate {
    fn build(generated: &Generated) -> Result<Self, String> {
        let grammar: &'static std::sync::Arc<Grammar> =
            Box::leak(Box::new(std::sync::Arc::new(hc::load(generated)?)));
        let morpher = hc::morpher(grammar, &generated.morpher);
        let refusals = check_all(grammar, generated.supplied_roots);
        let (admission, analyzer, accounting) = if refusals.is_empty() {
            let mut meter = BuildMeter::default_limits();
            match build_cascade(grammar, generated.supplied_roots, &mut meter) {
                Ok((layers, accounting)) => (
                    Admission::Admitted,
                    Some(CascadeAnalyzer::new(layers)),
                    Some(accounting),
                ),
                Err(e) => return Err(e.text()),
            }
        } else {
            let text = refusals
                .iter()
                .map(|r| r.text())
                .collect::<Vec<_>>()
                .join(" | ");
            if generated.refusal.is_some() && NAMED.iter().any(|n| text.contains(n)) {
                (Admission::Refused(text), None, None)
            } else {
                if generated.features.iter().all(|f| W5_FEATURES.contains(f)) {
                    return Err(format!(
                        "not modelled ({text}) but every feature is in the W5 set: {:?}",
                        generated.features
                    ));
                }
                (Admission::NotModelled(text), None, None)
            }
        };
        Ok(CascadeCandidate {
            grammar,
            morpher,
            admission,
            analyzer,
            accounting,
        })
    }
}

fn outcome_of(grammar: &Grammar, status: Status, analyses: &[pg_parse::WordAnalysis]) -> Outcome {
    Outcome {
        status,
        multiset: multiset(analyses, grammar).unwrap_or_default(),
    }
}

impl Candidate for CascadeCandidate {
    fn admission(&self) -> Admission {
        self.admission.clone()
    }

    fn modes(&self) -> &[ReadoutMode] {
        &[ReadoutMode::Single]
    }

    fn analyze(&self, word: &str, _mode: ReadoutMode) -> Outcome {
        let analyzer = self.analyzer.as_ref().expect("admitted grammars analyse");
        let result = analyzer.analyze(self.grammar, &self.morpher, word);
        let status = match result.status {
            CascadeStatus::Complete => Status::Complete,
            CascadeStatus::InvalidShape => Status::InvalidShape,
            CascadeStatus::Incomplete(why) | CascadeStatus::Refused(why) => Status::Incomplete(why),
        };
        let analyses: Vec<_> = result.analyses.into_iter().map(|(a, _, _)| a).collect();
        outcome_of(self.grammar, status, &analyses)
    }

    fn restricted(
        &self,
        word: &str,
        roots: &BTreeSet<u32>,
        rules: &BTreeSet<u32>,
    ) -> Option<Outcome> {
        let group = PinGroup {
            roots: roots.iter().map(|&r| LexEntryId(r)).collect(),
            rules: rules.iter().map(|&r| MRuleId(r)).collect(),
        };
        let budget = self.morpher.word_budget();
        let confirmed = confirm_pin_groups(self.grammar, &self.morpher, word, &[group], &budget);
        let status = if confirmed.incomplete() {
            Status::Incomplete("confirmation".into())
        } else {
            Status::Complete
        };
        let analyses: Vec<_> = confirmed.analyses.into_iter().map(|(a, _, _)| a).collect();
        Some(outcome_of(self.grammar, status, &analyses))
    }
}

fn assert_green(report: &Report) {
    println!("{}", report.summary());
    assert!(
        report.failures.is_empty(),
        "{} failures, first 40:\n{}",
        report.failures.len(),
        report
            .failures
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The switches W5 builds; each must be exercised by grammars and by words HC applied it on.
const W5_FEATURES: [Feature; 20] = [
    Feature::PartialReduplication,
    Feature::FullReduplication,
    Feature::BlockCompounding,
    Feature::CompoundTwoAllomorphs,
    Feature::Prefix,
    Feature::Suffix,
    Feature::Circumfix,
    Feature::NullAffix,
    Feature::TemplateOptionalSlot,
    Feature::TemplateRequiredSlot,
    Feature::TemplateSeveralSlots,
    Feature::TemplateNonFinal,
    Feature::AlwaysEnforceFinalTemplates,
    Feature::RealizationalRule,
    Feature::RealizationalInRuleList,
    Feature::LinearStratum,
    Feature::UnorderedStratum,
    Feature::MultipleStrata,
    Feature::MaxAppsTwo,
    Feature::TwoNullAffixesOneZone,
];

/// What the whole W5 sweep must show; checked over every part together by `rust/tools/fuzz-part-floors.py`, because no one part sees the whole sweep.
fn floors() -> Floors {
    Floors {
        sweep: true,
        features: W5_FEATURES
            .iter()
            // Non-final grammars lose most words, so the generator draws them more often; measured 6 grammars and 60 words.
            .map(|&f| match f {
                Feature::TemplateNonFinal => (f, 4, 40),
                _ => (f, 2, 3),
            })
            .collect(),
        ..Floors::default()
    }
}

/// One part of the W5 sweep: the seeds of the window in `lo..hi` (of the nominal `0..250`), which must agree with plain HC. The parts tile the window, so together they run what one test over the whole window ran.
fn run_w5_part(lo: u64, hi: u64) {
    let whole = GateConfig::from_env_scaled();
    let mut cfg = parts::part_config(&whole, lo, hi);
    cfg.min_inbound_grammars_per_feature = 0;
    cfg.min_applied_words_per_feature = 0;
    let report = run(&cfg, CascadeCandidate::build);
    assert_green(&report);
    parts::emit("w5", (lo, hi), &whole, &report, &floors(), None, &[]);
}

parts::fuzz_part_tests! {
    run_w5_part, parts::FUZZ_PARTS, "seeds";
    the_cascade_agrees_with_plain_hc_on_the_w5_feature_set_seeds_000_066: 0..67;
    the_cascade_agrees_with_plain_hc_on_the_w5_feature_set_seeds_067_084: 67..85;
    the_cascade_agrees_with_plain_hc_on_the_w5_feature_set_seeds_085_135: 85..136;
    the_cascade_agrees_with_plain_hc_on_the_w5_feature_set_seeds_136_204: 136..205;
    the_cascade_agrees_with_plain_hc_on_the_w5_feature_set_seeds_205_249: 205..250;
}

/// Seeds whose words the analyzer cannot decide, and which the fuzz gate lets through (`cascade_fuzz/allowance.rs`): #685 (steps) and #1171/#1173 (bytes).
const KNOWN_BUDGET_STOPS: [(u64, &[&str]); 3] = [
    (394_931, &["aa", "sa"]),
    (395_403, &["aa", "sa", "psa", "psapsa"]),
    (403_885, &["sasa", "sata"]),
];

/// Fails once a word the allowance covers is decided, so that fixing #685, #1171 and #1173 removes the allowance.
#[test]
#[ignore = "nightly: replays two known seeds, a minute each; runner: cargo nextest run --run-ignored only -E 'test(the_known_budget_stops_are_still_budget_stops)'"]
fn the_known_budget_stops_are_still_budget_stops() {
    let mut now_decided = Vec::new();
    for (seed, words) in KNOWN_BUDGET_STOPS {
        let cfg = GateConfig {
            start: seed,
            seeds: 1,
            stride: 1,
            min_inbound_grammars_per_feature: 0,
            min_applied_words_per_feature: 0,
            min_wide_compared: 0,
            only_words: Some(words.iter().map(|w| w.to_string()).collect()),
            ..GateConfig::from_env()
        };
        let report = run(&cfg, CascadeCandidate::build);
        assert_green(&report);
        for word in words {
            if !report
                .allowed
                .iter()
                .any(|a| a.seed == seed && a.word == *word)
            {
                now_decided.push(format!("seed {seed} word {word:?}"));
            }
        }
    }
    assert!(
        now_decided.is_empty(),
        "the analyzer now decides {now_decided:?}: delete cascade_fuzz/allowance.rs, its use in gate.rs and this test"
    );
}

/// #1242: seed 403090 word "aspa" has an analysis whose head root has no morph record. Fails once the engine returns a head root for it, so the gate's skip of such analyses is removed with the fix.
#[test]
#[ignore = "nightly: replays one seed, a minute; runner: cargo nextest run --run-ignored only -E 'test(the_rootless_analysis_is_still_there)'"]
fn the_rootless_analysis_is_still_there() {
    let report = rootless_report();
    assert!(
        report
            .rootless_seen
            .iter()
            .any(|(seed, word)| *seed == 403_090 && word == "aspa"),
        "the engine now returns a head root for every analysis of \"aspa\" (seed 403090): delete the root-less skip in cascade_fuzz/gate.rs check_t2 and this test"
    );
}

fn rootless_report() -> Report {
    let cfg = GateConfig {
        start: 403_090,
        seeds: 1,
        stride: 1,
        min_inbound_grammars_per_feature: 0,
        min_applied_words_per_feature: 0,
        min_wide_compared: 0,
        only_words: Some(vec!["aspa".to_owned()]),
        ..GateConfig::from_env()
    };
    run(&cfg, CascadeCandidate::build)
}

#[test]
fn every_admitted_grammar_has_a_complete_accounting() {
    let cfg = GateConfig {
        seeds: 120,
        ..GateConfig::from_env()
    };
    let mut admitted = 0;
    for seed in cfg.start..cfg.start + cfg.seeds {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        let c = CascadeCandidate::build(&generated).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        if let Some(a) = &c.accounting {
            admitted += 1;
            assert!(a.layers >= 3 && !a.zones.is_empty(), "seed {seed}");
        }
    }
    assert!(admitted > 0);
}

// Named cases: small hand-written grammars compared with plain HC word by word.

/// `(pre, suf)` pairs make one subrule each: an edge-only allomorph; both empty is a null one.
struct RuleSpec {
    allomorphs: Vec<(&'static str, &'static str)>,
    max_apps: u32,
    /// Further subrules written as left-hand parts and right-hand actions (reduplication).
    raw: Vec<(Vec<P>, Vec<O>)>,
}

/// A left-hand part: exactly one unit, exactly two, any number from 0, or any number from 1.
#[derive(Clone, Copy)]
enum P {
    One,
    Two,
    Star,
    Any,
}

/// A right-hand action: copy a left-hand part, or insert text.
#[derive(Clone, Copy)]
enum O {
    Copy(usize),
    Ins(&'static str),
}

struct StratumSpec {
    order: &'static str,
    rules: Vec<RuleSpec>,
    entries: Vec<&'static str>,
}

fn rule(allomorphs: &[(&'static str, &'static str)], max_apps: u32) -> RuleSpec {
    RuleSpec {
        allomorphs: allomorphs.to_vec(),
        max_apps,
        raw: Vec::new(),
    }
}

/// A rule whose subrules are all raw (reduplicating) ones.
fn redup(subs: &[(&[P], &[O])]) -> RuleSpec {
    RuleSpec {
        allomorphs: Vec::new(),
        max_apps: 1,
        raw: subs.iter().map(|(l, r)| (l.to_vec(), r.to_vec())).collect(),
    }
}

fn xml(segments: &[&[&str]], boundary: Option<&str>, strata: &[StratumSpec]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>named</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech>\
<PhonologicalFeatureSystem>",
    );
    for j in 0..segments.len() {
        x += &format!(
            "<SymbolicFeature id=\"f{j}\"><Name>f{j}</Name><Symbols><Symbol id=\"f{j}P\">+</Symbol>\
<Symbol id=\"f{j}M\">-</Symbol></Symbols></SymbolicFeature>"
        );
    }
    x += "</PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>";
    for (i, reps) in segments.iter().enumerate() {
        let reps: String = reps
            .iter()
            .map(|r| format!("<Representation>{r}</Representation>"))
            .collect();
        let values: String = (0..segments.len())
            .map(|j| {
                let v = if i == j { "P" } else { "M" };
                format!("<FeatureValue feature=\"f{j}\" symbolValues=\"f{j}{v}\" />")
            })
            .collect();
        x += &format!(
            "<SegmentDefinition id=\"c{i}\"><Representations>{reps}</Representations>{values}</SegmentDefinition>"
        );
    }
    x += "</SegmentDefinitions>";
    if let Some(b) = boundary {
        x += &format!(
            "<BoundaryDefinitions><BoundaryDefinition id=\"bnd\"><Representations>\
<Representation>{b}</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>"
        );
    }
    x += "</CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name>\
</FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions></PhonologicalRuleDefinitions><Strata>";
    let (mut next_rule, mut next_entry) = (0, 0);
    for s in strata {
        let ids: Vec<String> = (0..s.rules.len())
            .map(|k| format!("mr{}", next_rule + k))
            .collect();
        x += &format!(
            "<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"{}\" morphologicalRules=\"{}\"><Name>S</Name><MorphologicalRuleDefinitions>",
            s.order,
            ids.join(" ")
        );
        for (k, r) in s.rules.iter().enumerate() {
            let id = &ids[k];
            x += &format!(
                "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\" multipleApplication=\"{}\"><Name>{id}</Name><MorphologicalSubrules>",
                r.max_apps
            );
            for (j, (pre, suf)) in r.allomorphs.iter().enumerate() {
                let ins = |t: &str| {
                    if t.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"
                        )
                    }
                };
                x += &format!(
                    "<MorphologicalSubrule id=\"{id}s{j}\"><MorphologicalInput><PhoneticSequence id=\"{id}in{j}\">\
<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence>\
</PhoneticSequence></MorphologicalInput><MorphologicalOutput>{}<CopyFromInput index=\"{id}in{j}\" />{}</MorphologicalOutput></MorphologicalSubrule>",
                    ins(pre),
                    ins(suf)
                );
            }
            for (j, (lhs, rhs)) in r.raw.iter().enumerate() {
                let seq = |i: usize, p: &P| {
                    let node = "<SimpleContext naturalClass=\"ncAny\" />";
                    let (inner, wrap) = match p {
                        P::One => (node.to_string(), None),
                        P::Two => (format!("{node}{node}"), None),
                        P::Star => (node.to_string(), Some(0)),
                        P::Any => (node.to_string(), Some(1)),
                    };
                    let inner = match wrap {
                        Some(min) => format!(
                            "<OptionalSegmentSequence min=\"{min}\" max=\"-1\">{inner}</OptionalSegmentSequence>"
                        ),
                        None => inner,
                    };
                    format!("<PhoneticSequence id=\"{id}r{j}p{i}\">{inner}</PhoneticSequence>")
                };
                let input: String = lhs.iter().enumerate().map(|(i, p)| seq(i, p)).collect();
                let output: String = rhs
                    .iter()
                    .map(|o| match o {
                        O::Copy(i) => format!("<CopyFromInput index=\"{id}r{j}p{i}\" />"),
                        O::Ins(t) => format!(
                            "<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"
                        ),
                    })
                    .collect();
                x += &format!(
                    "<MorphologicalSubrule id=\"{id}r{j}\"><MorphologicalInput>{input}</MorphologicalInput>\
<MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule>"
                );
            }
            x += &format!(
                "</MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>"
            );
        }
        x += "</MorphologicalRuleDefinitions><LexicalEntries>";
        for text in &s.entries {
            let id = format!("e{next_entry}");
            next_entry += 1;
            let allomorphs: String = text
                .split('|')
                .enumerate()
                .map(|(k, t)| {
                    format!(
                        "<Allomorph id=\"{id}a{k}\"><PhoneticShape>{t}</PhoneticShape></Allomorph>"
                    )
                })
                .collect();
            x += &format!(
                "<LexicalEntry id=\"{id}\" partOfSpeech=\"posV\"><Allomorphs>{allomorphs}</Allomorphs>\
<MorphemeId>R{id}</MorphemeId></LexicalEntry>"
            );
        }
        x += "</LexicalEntries></Stratum>";
        next_rule += s.rules.len();
    }
    x += "</Strata></Language></HermitCrabInput>";
    x
}

/// Cascade and plain HC give the same multiset on every word; returns how many words HC analysed.
fn agree(xml: &str, words: &[&str]) -> usize {
    agree_with_stems(xml, words, 2)
}

fn agree_with_stems(xml: &str, words: &[&str], max_stem_count: u32) -> usize {
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    )));
    let mut stem_grammar = pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}"));
    stem_grammar.max_stem_count = max_stem_count;
    let morpher = Morpher::new(std::sync::Arc::new(stem_grammar), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let analyzer = CascadeAnalyzer::new(layers);
    let mut analysed = 0;
    for w in words {
        let want = hc::parse(&morpher, grammar, w);
        let got = analyzer.analyze(grammar, &morpher, w);
        assert_eq!(got.status, CascadeStatus::Complete, "{w:?}");
        let got_analyses: Vec<_> = got.analyses.into_iter().map(|(a, _, _)| a).collect();
        let got = outcome_of(grammar, Status::Complete, &got_analyses);
        assert_eq!(got.multiset, want.multiset, "word {w:?}");
        if want.analysis_count() > 0 {
            analysed += 1;
        }
    }
    analysed
}

fn linear(rules: Vec<RuleSpec>, entries: &[&'static str]) -> StratumSpec {
    StratumSpec {
        order: "linear",
        rules,
        entries: entries.to_vec(),
    }
}

#[test]
fn prefixes_suffixes_circumfixes_and_null_allomorphs_agree_with_hc() {
    let strata = [linear(
        vec![
            rule(&[("", "a")], 1),
            rule(&[("t", "")], 1),
            rule(&[("s", "k")], 1),
            rule(&[("", ""), ("k", "")], 1),
        ],
        &["ta", "ka"],
    )];
    let x = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
    let analysed = agree(
        &x,
        &[
            "ta", "taa", "tta", "ttaa", "kta", "ktaa", "skta", "ska", "stak", "skak", "sktak",
            "kka", "aka", "tak", "s", "",
        ],
    );
    assert!(analysed >= 8, "{analysed}");
}

#[test]
fn a_digraph_and_a_second_representation_are_explored_in_every_segmentation() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta", "tsa"])];
    let x = xml(
        &[&["a"], &["t"], &["s"], &["ts", "c"], &["k", "q"]],
        None,
        &strata,
    );
    let analysed = agree(
        &x,
        &["ta", "tas", "tsa", "tsas", "ca", "cas", "ka", "qa", "tats"],
    );
    assert!(analysed >= 4, "{analysed}");
}

#[test]
fn an_empty_representation_matches_without_consuming() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta"])];
    let x = xml(&[&["a"], &["t"], &["s"], &["", "h"]], None, &strata);
    let analysed = agree(&x, &["ta", "tas", "tha", "tahs", "h", ""]);
    assert!(analysed >= 2, "{analysed}");
}

#[test]
fn a_boundary_in_an_affix_insert_or_at_a_junction_is_written_or_dropped() {
    let strata = [
        linear(vec![rule(&[("", "+s")], 1)], &["ta"]),
        linear(vec![rule(&[("k+", "")], 1)], &[]),
    ];
    let x = xml(&[&["a"], &["t"], &["k"], &["s"]], Some("+"), &strata);
    let analysed = agree(
        &x,
        &["ta", "tas", "ta+s", "kta", "ktas", "k+tas", "kta+s", "+"],
    );
    assert!(analysed >= 2, "{analysed}");
}

#[test]
fn a_rule_repeats_exactly_max_apps_times_in_a_chain_and_an_unordered_pool() {
    for order in ["linear", "unordered"] {
        let strata = [StratumSpec {
            order,
            rules: vec![
                rule(&[("", "s")], 3),
                rule(&[("", "k")], 2),
                rule(&[("s", "")], 2),
            ],
            entries: vec!["ta"],
        }];
        let x = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
        let analysed = agree(
            &x,
            &[
                "ta", "tas", "tass", "tasss", "tassss", "tak", "takk", "takkk", "taks", "tasks",
                "taskk", "sta", "ssta", "sssta", "stas",
            ],
        );
        assert!(analysed >= 6, "{order}: {analysed}");
    }
}

#[test]
fn roots_of_a_later_stratum_pass_through_the_earlier_zones_unchanged() {
    let strata = [
        linear(vec![rule(&[("", "s")], 1)], &["ta"]),
        linear(vec![rule(&[("k", "")], 1)], &["ka"]),
    ];
    let x = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
    let analysed = agree(&x, &["ta", "tas", "ktas", "ka", "kka", "kas", "kkas"]);
    assert!(analysed >= 4, "{analysed}");
}

#[test]
fn each_refused_construct_is_named_when_the_candidate_is_built_from_its_seed() {
    use cascade_fuzz::features::Refusal;
    for (i, refusal) in Refusal::ALL.into_iter().enumerate() {
        let generated =
            cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(4 + 5 * i as u64));
        let c = CascadeCandidate::build(&generated).unwrap();
        match c.admission() {
            Admission::Refused(t) => assert!(t.contains(refusal.named_construct()), "{t}"),
            other => panic!("{refusal:?}: {other:?}"),
        }
    }
}

#[test]
fn a_root_with_a_natural_class_node_is_refused_by_name() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["t[Any]"])];
    let x = xml(&[&["a"], &["t"], &["s"]], None, &strata);
    let grammar = pg_grammar::load(&x).unwrap();
    let refusals = check_all(&grammar, false);
    let text: Vec<String> = refusals.iter().map(|r| r.text()).collect();
    assert!(
        text.iter().any(|t| t.contains("root natural-class node")),
        "{text:?}"
    );
    let mut meter = BuildMeter::default_limits();
    assert!(build_cascade(&grammar, false, &mut meter).is_err());
}

#[test]
fn a_morpher_with_supplied_roots_is_refused_when_the_cascade_was_built_without() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta"])];
    let x = xml(&[&["a"], &["t"], &["s"]], None, &strata);
    let grammar = std::sync::Arc::new(pg_grammar::load(&x).unwrap());
    let root = pg_parse::SuppliedRoot {
        entry_id: "pgl_x".into(),
        realization_id: "pgl_x:sig0".into(),
        lexical_spelling: "t".into(),
        gloss: String::new(),
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar::model::MprSet::EMPTY,
        stratum: pg_grammar::model::StratumId(0),
        authority: pg_parse::RootAuthority::Supplied,
    };
    let overlay =
        std::sync::Arc::new(pg_parse::SuppliedRootOverlay::build(&grammar, vec![root]).unwrap());
    let with = Morpher::new_with_overlay(grammar.clone(), 2_000_000, overlay.clone());
    let without = Morpher::new(grammar.clone(), 2_000_000);
    assert!(with.has_supplied_roots() && !without.has_supplied_roots());
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(&grammar, false, &mut meter).unwrap();
    let analyzer = CascadeAnalyzer::new(layers);
    let got = analyzer.analyze(&grammar, &with, "ts");
    assert!(
        matches!(got.status, CascadeStatus::Refused(_)),
        "{:?}",
        got.status
    );
    assert!(got.analyses.is_empty());
    let ok = analyzer.analyze(&grammar, &without, "tas");
    assert_eq!(ok.status, CascadeStatus::Complete);
}

#[test]
fn a_word_character_missing_from_the_alphabet_is_refused_not_answered_empty() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta"])];
    let x = xml(&[&["a"], &["t"], &["s"]], None, &strata);
    let grammar = std::sync::Arc::new(pg_grammar::load(&x).unwrap());
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (mut layers, _) = build_cascade(&grammar, false, &mut meter).unwrap();
    layers.char_ids.remove(&'s');
    let got = CascadeAnalyzer::new(layers).analyze(&grammar, &morpher, "tas");
    match got.status {
        CascadeStatus::Refused(why) => assert!(why.contains("unknown character"), "{why}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_accounting_check_reads_the_grammar_and_the_built_layers_not_the_builders_own_loop() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta"])];
    let x = xml(&[&["a"], &["t"], &["s"]], None, &strata);
    let grammar = pg_grammar::load(&x).unwrap();
    let mut meter = BuildMeter::default_limits();
    let (_, full) = build_cascade(&grammar, false, &mut meter).unwrap();
    assert!(!full.emitted_rules.is_empty());
    let mut a = full.clone();
    a.emitted_rules.clear();
    assert!(pg_foma::cascade_intersect::build::verify_for_test(&grammar, &a).is_err());
    let mut b = full.clone();
    b.unreached_rules.insert(MRuleId(0));
    assert!(pg_foma::cascade_intersect::build::verify_for_test(&grammar, &b).is_err());
}

#[test]
fn the_accounting_check_names_a_dropped_allomorph_slot_stratum_or_root_allomorph() {
    let strata = [linear(vec![rule(&[("", "s"), ("k", "")], 1)], &["ta"])];
    let x = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
    let grammar = pg_grammar::load(&x).unwrap();
    let mut meter = BuildMeter::default_limits();
    let (_, full) = build_cascade(&grammar, false, &mut meter).unwrap();
    assert_eq!(full.placed_allomorphs.len(), 2);
    for drop in 0..3 {
        let mut a = full.clone();
        match drop {
            0 => {
                let first = *a.placed_allomorphs.iter().next().unwrap();
                a.placed_allomorphs.remove(&first);
            }
            1 => a.zones.clear(),
            _ => a.root_allomorphs.clear(),
        }
        let err = pg_foma::cascade_intersect::build::verify_for_test(&grammar, &a);
        assert!(err.is_err(), "dropping part {drop} must fail the check");
    }
    assert!(pg_foma::cascade_intersect::build::verify_for_test(&grammar, &full).is_ok());
}

#[test]
fn confirmation_runs_under_the_reference_morphers_own_limits() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta", "ka"])];
    let x = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
    let grammar: &'static std::sync::Arc<Grammar> =
        Box::leak(Box::new(std::sync::Arc::new(pg_grammar::load(&x).unwrap())));
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(grammar, false, &mut meter).unwrap();
    let analyzer = CascadeAnalyzer::new(layers);
    let roomy = Morpher::new(grammar.clone(), 2_000_000);
    let done = analyzer.analyze(grammar, &roomy, "tas");
    assert_eq!(done.status, CascadeStatus::Complete);
    assert!(!done.analyses.is_empty());
    let tiny = Morpher::new(grammar.clone(), 2);
    let stopped = analyzer.analyze(grammar, &tiny, "tas");
    assert!(
        matches!(stopped.status, CascadeStatus::Incomplete(_)),
        "{:?}",
        stopped.status
    );
    assert!(stopped.analyses.is_empty());
}

#[test]
fn every_allomorph_of_a_root_and_an_unspellable_segment_are_modelled() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta|ka", "tsa"])];
    let x = xml(
        &[&["a"], &["t"], &["k"], &["s"], &["ts"], &[]],
        None,
        &strata,
    );
    let analysed = agree(&x, &["ta", "ka", "tas", "kas", "tsa", "tsas", "a"]);
    assert!(analysed >= 5, "{analysed}");
}

#[test]
fn a_circumfix_is_found_only_with_both_halves_in_a_chain_and_a_pool() {
    for order in ["linear", "unordered"] {
        let strata = [StratumSpec {
            order,
            rules: vec![rule(&[("s", "k")], 1)],
            entries: vec!["ta"],
        }];
        let x = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
        let analysed = agree(&x, &["ta", "stak", "sta", "tak", "sstakk"]);
        assert_eq!(analysed, 2, "{order}");
    }
}

#[test]
fn every_tag_lex_and_the_zones_emit_decodes_to_the_kind_it_was_built_as() {
    use pg_cascade::{Layer, LayerScratch, TagKind};
    let strata = [
        linear(
            vec![rule(&[("", "s"), ("", "")], 1), rule(&[("k", "")], 1)],
            &["ta|ka", "tsa"],
        ),
        linear(vec![rule(&[("s", "k")], 1)], &["ka"]),
    ];
    let x = xml(&[&["a"], &["t"], &["k"], &["s"], &["ts"]], None, &strata);
    let grammar = pg_grammar::load(&x).unwrap();
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(&grammar, false, &mut meter).unwrap();
    let mut tags_of = |layer: usize| {
        let l = &layers.layers[layer];
        let mut scratch = LayerScratch::default();
        let mut out = Vec::new();
        for s in 0..l.state_count() as u32 {
            l.arcs_free(&mut scratch, s, &mut |a| out.extend_from_slice(a.tags));
        }
        out
    };
    let lex: std::collections::HashSet<_> = tags_of(0)
        .into_iter()
        .map(|t| t.kind().expect("a built tag"))
        .collect();
    let want: std::collections::HashSet<_> = (0..grammar.entries.len() as u32)
        .map(TagKind::Root)
        .collect();
    assert_eq!(lex, want, "Lex emits exactly one root tag per entry");
    let zone_tags: std::collections::HashSet<_> = (1..layers.layers.len() - 1)
        .flat_map(&mut tags_of)
        .map(|t| t.kind().expect("a built tag"))
        .collect();
    assert_eq!(zone_tags.len(), 3);
    assert!(zone_tags.iter().all(|t| matches!(t, TagKind::Rule(_))));
    assert!(
        tags_of(layers.layers.len() - 1).is_empty(),
        "Repr carries no tags"
    );
}

#[test]
fn a_zone_drops_a_boundary_token_it_reads_and_spelling_gives_an_unspellable_row_an_epsilon() {
    use pg_cascade::{Layer, LayerScratch};
    let mut meter = BuildMeter::default_limits();
    let zone = pg_foma::cascade_intersect::zone::build_zone(
        "z",
        6,
        &[5],
        pg_foma::cascade_intersect::zone::ZoneKind::Pool,
        &[],
        &mut meter,
    )
    .unwrap()
    .layer;
    let mut scratch = LayerScratch::default();
    let start = zone.start(&mut scratch);
    let (mut kept, mut dropped) = (false, false);
    zone.arcs_from(&mut scratch, start, Some(5), &mut |a| match a.output {
        Some(5) => kept = true,
        None => dropped = true,
        _ => {}
    });
    assert!(kept && dropped, "a boundary is kept or dropped");

    let strata = [linear(vec![], &["ta"])];
    let grammar = pg_grammar::load(&xml(&[&["a"], &["t"], &[]], None, &strata)).unwrap();
    let spelling =
        pg_foma::cascade_intersect::spell::spell_table(&grammar.char_tables[0], &mut meter)
            .unwrap();
    assert_eq!(spelling.forms[2], vec![Vec::<char>::new()]);
    assert_eq!(spelling.epsilon_only, 1);
}

/// Splices a compounding rule `cr0` into the first stratum; outputs use `H` and `N` for the copies.
fn with_compound(x: &str, max_apps: u32, subrules: &[&str]) -> String {
    let mut rule = format!(
        "<CompoundingRule id=\"cr0\" blockable=\"false\" multipleApplication=\"{max_apps}\" \
headPartsOfSpeech=\"posV\" nonHeadPartsOfSpeech=\"posV\"><Name>cr0</Name><CompoundingSubrules>"
    );
    for (k, output) in subrules.iter().enumerate() {
        let out: String = output
            .chars()
            .map(|c| match c {
                'H' => format!("<CopyFromInput index=\"h{k}\" />"),
                'N' => format!("<CopyFromInput index=\"n{k}\" />"),
                t => format!("<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"),
            })
            .collect();
        let seq = |id: String| {
            format!(
                "<PhoneticSequence id=\"{id}\"><OptionalSegmentSequence min=\"1\" max=\"-1\">\
<SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>"
            )
        };
        rule += &format!(
            "<CompoundingSubrule><HeadMorphologicalInput>{}</HeadMorphologicalInput>\
<NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput><MorphologicalOutput>{out}</MorphologicalOutput>\
</CompoundingSubrule>",
            seq(format!("h{k}")),
            seq(format!("n{k}"))
        );
    }
    rule += "</CompoundingSubrules></CompoundingRule>";
    x.replacen(
        "<MorphologicalRuleDefinitions>",
        &format!("<MorphologicalRuleDefinitions>{rule}"),
        1,
    )
    .replacen("morphologicalRules=\"", "morphologicalRules=\"cr0 ", 1)
}

#[test]
fn block_compounding_head_first_and_non_head_first_agree_with_hc() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta", "ka", "tak"])];
    let base = xml(
        &[&["a"], &["t"], &["k"], &["s"], &["i"]],
        Some("+"),
        &strata,
    );
    let x = with_compound(&base, 1, &["H+N", "N+H"]);
    let analysed = agree(
        &x,
        &[
            "ta", "ta+ka", "ka+ta", "tatak", "tak+ta", "tas+ka", "ta+kas", "kas+ta", "ta+ta",
            "ta+ka+ta", "ta+", "tas", "takas",
        ],
    );
    assert!(analysed >= 5, "{analysed}");
}

#[test]
fn a_compound_with_inserts_around_both_blocks_agrees_with_hc() {
    let strata = [linear(vec![rule(&[("t", "")], 1)], &["ka", "sa"])];
    let base = xml(&[&["a"], &["t"], &["k"], &["s"], &["i"]], None, &strata);
    let x = with_compound(&base, 1, &["iHiNk", "tNiHs"]);
    let analysed = agree(
        &x,
        &[
            "ka", "ikaisak", "iskaikak", "tsaikas", "tkaiksa", "tkaisas", "ikak", "tsaiksa",
            "ttsaikas",
        ],
    );
    assert!(analysed >= 2, "{analysed}");
}

#[test]
fn recursive_compounds_up_to_the_stem_limit_agree_with_hc() {
    for order in ["linear", "unordered"] {
        let strata = [StratumSpec {
            order,
            rules: vec![rule(&[("", "s")], 1)],
            entries: vec!["ta", "ka"],
        }];
        let base = xml(&[&["a"], &["t"], &["k"], &["s"]], Some("+"), &strata);
        let x = with_compound(&base, 2, &["H+N"]);
        let words = [
            "ta+ka",
            "ta+ka+ta",
            "ta+ka+ka+ta",
            "tas+ka+ta",
            "ta+kas+ka",
            "ta+ka+tas",
        ];
        let two = agree_with_stems(&x, &words, 2);
        let three = agree_with_stems(&x, &words, 3);
        let four = agree_with_stems(&x, &words, 4);
        assert!(
            two >= 1 && three > two && four >= three,
            "{two} {three} {four}"
        );
    }
}

#[test]
fn a_non_head_from_the_same_or_another_stratum_agrees_with_hc() {
    let strata = [
        linear(vec![rule(&[("", "s")], 1)], &["ta"]),
        linear(vec![], &["ka"]),
    ];
    let base = xml(&[&["a"], &["t"], &["k"], &["s"]], Some("+"), &strata);
    let x = with_compound(&base, 1, &["H+N"]);
    let analysed = agree(
        &x,
        &["ta+ta", "ta+ka", "ka+ta", "tas+ta", "ta+tas", "ka+ka"],
    );
    assert!(analysed >= 2, "{analysed}");
}

/// Reports what the backend says about a real grammar: `PG_CASCADE_XML=<hc xml> --ignored`.
#[test]
#[ignore = "reads a local grammar named by PG_CASCADE_XML; runner: PG_CASCADE_XML=<grammar.xml> cargo test -p pg-foma-backend --test backend -- --ignored a_local_grammar_is_admitted_or_refused_by_name"]
fn a_local_grammar_is_admitted_or_refused_by_name() {
    let Ok(path) = std::env::var("PG_CASCADE_XML") else {
        return;
    };
    let text = std::fs::read_to_string(&path).unwrap();
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(&text).unwrap(),
    )));
    let refusals = check_all(grammar, false);
    println!("refusals: {}", refusals.len());
    for r in &refusals {
        println!("  {}", r.text());
    }
    if refusals.is_empty() {
        let started = std::time::Instant::now();
        let mut meter = BuildMeter::default_limits();
        match build_cascade(grammar, false, &mut meter) {
            Ok((_, acct)) => println!(
                "admitted: {} layers, {} bytes charged, {:?}",
                acct.layers,
                meter.bytes(),
                started.elapsed()
            ),
            Err(e) => println!("build failed: {}", e.text()),
        }
    }
}

#[test]
fn a_compound_with_nothing_between_head_and_non_head_agrees_with_hc() {
    let strata = [linear(vec![rule(&[("", "s")], 1)], &["ta", "ka"])];
    let base = xml(&[&["a"], &["t"], &["k"], &["s"]], None, &strata);
    let x = with_compound(&base, 1, &["HN", "NH"]);
    let analysed = agree(
        &x,
        &[
            "ta", "taka", "kata", "tata", "tasta", "takas", "kakata", "tas",
        ],
    );
    assert!(analysed >= 4, "{analysed}");
}

#[test]
fn a_non_head_first_block_nests_with_prefix_affixes_in_a_linear_stratum() {
    // Prefix rules sit before and after the compounding rule in the declared order.
    let strata = [linear(
        vec![
            rule(&[("t", "")], 1),
            rule(&[("", "s")], 1),
            rule(&[("k", "")], 1),
        ],
        &["ta", "ka"],
    )];
    let base = xml(
        &[&["a"], &["t"], &["k"], &["s"], &["i"]],
        Some("+"),
        &strata,
    );
    let x = with_compound(&base, 2, &["N+H", "Hi+N", "H+Ns"]);
    let analysed = agree(
        &x,
        &[
            "ka+ta",
            "tka+ta",
            "kka+ta",
            "ka+tka",
            "tka+kta",
            "ta+ka",
            "taka+ta",
            "kata+ka",
            "tai+ka",
            "ta+kas",
            "tas+ka",
            "ka+ta+ka",
            "ka+tai+ka",
            "tka+tas",
        ],
    );
    assert!(analysed >= 6, "{analysed}");
}

// Reduplication: the cascade may accept more than HC but never lose a reading; each case compares with HC.

fn pool(rules: Vec<RuleSpec>, entries: &[&'static str]) -> StratumSpec {
    StratumSpec {
        order: "unordered",
        rules,
        entries: entries.to_vec(),
    }
}

const SEGS: [&[&str]; 4] = [&["a"], &["t"], &["k"], &["s"]];

/// Runs `strata` in both rule orders of the stratum kind and returns the HC analysis counts.
fn agree_redup(strata: &[StratumSpec], words: &[&str]) -> usize {
    agree(&xml(&SEGS, None, strata), words)
}

#[test]
fn full_reduplication_after_the_stem_agrees_with_hc() {
    let rules = || vec![redup(&[(&[P::Any], &[O::Copy(0), O::Copy(0)])])];
    let words = [
        "ta", "tata", "kaka", "takak", "tak", "takatak", "tataa", "kakaka", "sasa", "sa", "tasas",
    ];
    for strata in [
        [linear(rules(), &["ta", "ka", "tak", "sa"])],
        [pool(rules(), &["ta", "ka", "tak", "sa"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 4, "{analysed}");
    }
}

#[test]
fn prefixing_partial_reduplication_of_one_unit_agrees_with_hc() {
    let rules = || {
        vec![redup(&[(
            &[P::One, P::Star],
            &[O::Copy(0), O::Copy(0), O::Copy(1)],
        )])]
    };
    let words = ["tta", "kka", "ttak", "ta", "tak", "ttta", "tka", "kkak"];
    for strata in [
        [linear(rules(), &["ta", "ka", "tak"])],
        [pool(rules(), &["ta", "ka", "tak"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 5, "{analysed}");
    }
}

#[test]
fn suffixing_partial_reduplication_agrees_with_hc() {
    let rules = || {
        vec![redup(&[(
            &[P::Star, P::One],
            &[O::Copy(0), O::Copy(1), O::Copy(1)],
        )])]
    };
    let words = ["taa", "kaa", "takk", "tak", "tatt", "kaaa", "ta", "tasa"];
    for strata in [
        [linear(rules(), &["ta", "ka", "tak"])],
        [pool(rules(), &["ta", "ka", "tak"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 5, "{analysed}");
    }
}

#[test]
fn a_two_unit_copy_needs_a_free_copy_of_two_units() {
    // Part 0 is exactly two units: the free copy has bound 2 (a bound of 1 loses "tatak").
    let rules = || {
        vec![redup(&[(
            &[P::Two, P::Star],
            &[O::Copy(0), O::Copy(0), O::Copy(1)],
        )])]
    };
    let words = ["tatak", "katkat", "takak", "tak", "kat", "tataka", "kakat"];
    for strata in [
        [linear(rules(), &["tak", "kat", "ta"])],
        [pool(rules(), &["tak", "kat", "ta"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 4, "{analysed}");
    }
}

#[test]
fn a_copy_with_an_affix_around_it_agrees_with_hc() {
    let rules = || {
        vec![
            redup(&[(&[P::Any], &[O::Ins("s"), O::Copy(0), O::Copy(0)])]),
            redup(&[(&[P::Any], &[O::Copy(0), O::Ins("s"), O::Copy(0)])]),
        ]
    };
    let words = [
        "stata", "tasta", "skaka", "kaska", "ta", "stataa", "tastat", "sta",
    ];
    for strata in [
        [linear(rules(), &["ta", "ka"])],
        [pool(rules(), &["ta", "ka"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 5, "{analysed}");
    }
}

#[test]
fn reduplication_before_and_after_a_later_affix_agrees_with_hc() {
    let red = || redup(&[(&[P::Any], &[O::Copy(0), O::Copy(0)])]);
    let words = [
        "ta", "tak", "tata", "tatak", "taktak", "tataktak", "takk", "tatakk", "tatatak",
    ];
    // Declared before the suffix (the suffix is outside the copy) and after it (the copy holds it).
    for strata in [
        [linear(vec![red(), rule(&[("", "k")], 1)], &["ta"])],
        [linear(vec![rule(&[("", "k")], 1), red()], &["ta"])],
        [pool(vec![red(), rule(&[("", "k")], 1)], &["ta"])],
        [pool(vec![rule(&[("", "k")], 1), red()], &["ta"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 4, "{analysed}");
    }
}

#[test]
fn a_prefix_before_a_copy_and_two_copies_in_a_row_agree_with_hc() {
    let red = || redup(&[(&[P::One, P::Star], &[O::Copy(0), O::Copy(0), O::Copy(1)])]);
    let words = [
        "sta", "ssta", "stta", "sttta", "ttsa", "tsta", "ta", "tta", "ttta",
    ];
    for strata in [
        [linear(vec![rule(&[("s", "")], 1), red(), red()], &["ta"])],
        [linear(vec![red(), rule(&[("s", "")], 1), red()], &["ta"])],
        [pool(vec![rule(&[("s", "")], 1), red()], &["ta"])],
    ] {
        let analysed = agree_redup(&strata, &words);
        assert!(analysed >= 4, "{analysed}");
    }
}

#[test]
fn a_boundary_inside_a_copied_part_agrees_with_hc() {
    let strata = [linear(
        vec![redup(&[(&[P::Any], &[O::Copy(0), O::Copy(0)])])],
        &["t+a", "ta+k"],
    )];
    let x = xml(&SEGS, Some("+"), &strata);
    let analysed = agree(&x, &["tata", "ta", "tatak", "takta", "taktak", "tatata"]);
    assert!(analysed >= 3, "{analysed}");
}

#[test]
fn reduplication_with_a_second_allomorph_and_max_apps_two_agrees_with_hc() {
    let mut r = redup(&[(&[P::Any], &[O::Copy(0), O::Copy(0)])]);
    r.max_apps = 2;
    r.allomorphs = vec![("", "k")];
    let strata = [linear(vec![r], &["ta"])];
    let words = [
        "ta", "tak", "tata", "tatata", "tatatata", "takk", "tatak", "taktak",
    ];
    let analysed = agree_redup(&strata, &words);
    assert!(analysed >= 5, "{analysed}");
}

fn refusal_texts(rules: Vec<RuleSpec>) -> Vec<String> {
    let strata = [linear(rules, &["ta"])];
    let grammar = pg_grammar::load(&xml(&SEGS, None, &strata)).unwrap();
    check_all(&grammar, false)
        .iter()
        .map(|r| r.text())
        .collect()
}

#[test]
fn only_unbounded_parts_that_cannot_be_read_in_order_are_refused_by_name() {
    for rhs in [
        vec![O::Copy(1), O::Copy(0), O::Copy(0), O::Copy(2)],
        vec![O::Copy(0), O::Ins("s"), O::Copy(1), O::Copy(2), O::Copy(0)],
        vec![O::Copy(0), O::Copy(0), O::Copy(2)],
    ] {
        let texts = refusal_texts(vec![redup(&[(&[P::One, P::One, P::Star], &rhs)])]);
        assert!(texts.is_empty(), "{texts:?}");
    }
    let texts = refusal_texts(vec![redup(&[(
        &[P::Star, P::Star],
        &[O::Copy(1), O::Copy(0)],
    )])]);
    assert!(
        texts
            .iter()
            .any(|t| t.contains("reordered unbounded parts")),
        "{texts:?}"
    );
}

#[test]
fn the_free_copy_bound_comes_from_the_pattern() {
    use pg_foma::cascade_intersect::zone::{classify, AlloShape, FreeBound, Piece};
    let bound = |lhs: &[P], rhs: &[O]| {
        let strata = [linear(vec![redup(&[(lhs, rhs)])], &["ta"])];
        let g = pg_grammar::load(&xml(&SEGS, None, &strata)).unwrap();
        let a = &g.mrules[0].affix_allomorphs().unwrap()[0];
        match classify(a) {
            AlloShape::Redup(r) => (r.pre, r.suf),
            other => panic!("{other:?}"),
        }
    };
    let (pre, suf) = bound(&[P::Two, P::Star], &[O::Copy(0), O::Copy(0), O::Copy(1)]);
    assert_eq!(
        (pre, suf),
        (
            vec![Piece::Free(FreeBound {
                min: 2,
                max: Some(2)
            })],
            vec![]
        )
    );
    let (pre, suf) = bound(&[P::Any], &[O::Copy(0), O::Ins("s"), O::Copy(0)]);
    assert_eq!(
        (pre, suf),
        (
            vec![],
            vec![
                Piece::Tok(vec![3]),
                Piece::Free(FreeBound { min: 1, max: None })
            ]
        )
    );
    let (pre, suf) = bound(&[P::One], &[O::Copy(0), O::Copy(0), O::Copy(0)]);
    assert_eq!(
        (pre, suf),
        (
            vec![],
            vec![
                Piece::Free(FreeBound {
                    min: 1,
                    max: Some(1)
                }),
                Piece::Free(FreeBound {
                    min: 1,
                    max: Some(1)
                })
            ]
        )
    );
}

/// Prints refusals by construct and the build outcome for each grammar in `CASCADE_ADMIT`.
#[test]
#[ignore = "reads grammar files named by CASCADE_ADMIT; runner: CASCADE_ADMIT=<files> cargo test -p pg-foma-backend --test backend -- --ignored admission_census_of_named_grammars"]
fn admission_census_of_named_grammars() {
    let Ok(list) = std::env::var("CASCADE_ADMIT") else {
        return;
    };
    for path in list.split(',') {
        let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let grammar = match pg_grammar::load(&text) {
            Ok(g) => g,
            Err(e) => {
                println!("{path}: load error {e}");
                continue;
            }
        };
        let refusals = check_all(&grammar, false);
        let mut by: std::collections::BTreeMap<&str, usize> = Default::default();
        for r in &refusals {
            *by.entry(r.construct).or_default() += 1;
        }
        println!("{path}: {} refusals {by:?}", refusals.len());
        let mut details: std::collections::BTreeMap<String, usize> = Default::default();
        for r in &refusals {
            let kind = r.detail.split(": ").nth(1).unwrap_or("").to_string();
            *details
                .entry(format!("{} / {kind}", r.construct))
                .or_default() += 1;
        }
        println!("{path}: by detail {details:?}");
        let (mut admitted, mut repeated_refused) = (0, 0);
        for rule in &grammar.mrules {
            for a in rule.affix_allomorphs().unwrap_or(&[]) {
                match pg_foma::cascade_intersect::zone::classify(a) {
                    pg_foma::cascade_intersect::zone::AlloShape::Redup(_) => admitted += 1,
                    pg_foma::cascade_intersect::zone::AlloShape::Interior(_) => {
                        let copies: Vec<_> = a
                            .rhs
                            .iter()
                            .filter_map(|x| match x {
                                pg_grammar::model::OutputAction::Copy(p) => Some(format!("{p:?}")),
                                _ => None,
                            })
                            .collect();
                        let distinct: std::collections::BTreeSet<_> = copies.iter().collect();
                        if distinct.len() < copies.len() {
                            repeated_refused += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        println!("{path}: reduplicating admitted {admitted}, refused with a repeated copy {repeated_refused}");
        // The same grammar without the phonology and the refused allomorphs: what W10 builds.
        let mut stripped = grammar;
        stripped.prules.clear();
        for rule in &mut stripped.mrules {
            if let pg_grammar::model::MorphRuleDef::AffixProcess(r) = rule {
                r.allomorphs.retain(|a| {
                    !matches!(
                        pg_foma::cascade_intersect::zone::classify(a),
                        pg_foma::cascade_intersect::zone::AlloShape::Interior(_)
                    )
                });
            }
        }
        let left = check_all(&stripped, false);
        println!("{path}: stripped refusals {}", left.len());
        let started = std::time::Instant::now();
        let mut meter = BuildMeter::default_limits();
        match build_cascade(&stripped, false, &mut meter) {
            Ok((layers, acct)) => println!(
                "{path}: stripped build {} layers in {:?}, zones {}, states {:?}, arcs {:?}",
                layers.layers.len(),
                started.elapsed(),
                acct.zones.len(),
                layers
                    .layers
                    .iter()
                    .map(|l| l.state_count())
                    .collect::<Vec<_>>(),
                layers
                    .layers
                    .iter()
                    .map(|l| l.arc_count())
                    .collect::<Vec<_>>(),
            ),
            Err(e) => println!("{path}: stripped not built: {}", e.text()),
        }
    }
}

/// Root `t+ak` with a two-unit copy parses `t+at+ak` in HC; a bounded copy needs boundary loops.
#[test]
fn a_bounded_copy_writes_a_typed_boundary_like_hc() {
    let red = || redup(&[(&[P::Two, P::Star], &[O::Copy(0), O::Copy(0), O::Copy(1)])]);
    let words = [
        "t+at+ak", "tat+ak", "t+atak", "tatak", "t+ak", "ka+tka+t", "kaka+t",
    ];
    for strata in [
        [linear(vec![red()], &["t+ak", "ka+t"])],
        [pool(vec![red()], &["t+ak", "ka+t"])],
    ] {
        let x = xml(&SEGS, Some("+"), &strata);
        let grammar =
            std::sync::Arc::new(pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}")));
        let morpher = Morpher::new(grammar.clone(), 2_000_000);
        let hc_one = hc::parse(&morpher, &grammar, "t+at+ak");
        assert_eq!(hc_one.analysis_count(), 1, "HC must parse t+at+ak once");
        let analysed = agree(&x, &words);
        assert!(analysed >= 2, "{analysed}");
    }
}

/// Counts `(fst_yes, hc_yes, rule_0_pinned_on_bare_roots)` over all words of at most six letters.
fn redup_precision(rules: Vec<RuleSpec>) -> (usize, usize, usize) {
    let mut words = Vec::new();
    let mut layer = vec![String::new()];
    for _ in 0..6 {
        layer = layer
            .iter()
            .flat_map(|w| ["a", "t", "k", "s"].iter().map(move |c| format!("{w}{c}")))
            .collect();
        words.extend(layer.clone());
    }
    let strata = [linear(rules, &["tak", "ta"])];
    let x = xml(&SEGS, None, &strata);
    let grammar: &'static std::sync::Arc<Grammar> =
        Box::leak(Box::new(std::sync::Arc::new(pg_grammar::load(&x).unwrap())));
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let analyzer = CascadeAnalyzer::new(layers);
    let (mut fst_yes, mut hc_yes, mut pinned) = (0, 0, 0);
    for w in &words {
        let got = analyzer.analyze(grammar, &morpher, w);
        assert_eq!(got.status, CascadeStatus::Complete, "{w:?}");
        if !got.proposal.empty {
            fst_yes += 1;
        }
        if !got.analyses.is_empty() {
            hc_yes += 1;
        }
        if (w == "tak" || w == "ta") && got.proposal.rules.contains(&MRuleId(0)) {
            pinned += 1;
        }
    }
    println!("redup precision: words {} FST yes {fst_yes}, HC yes {hc_yes}, rule 0 pinned on bare roots {pinned}/2", words.len());
    (fst_yes, hc_yes, pinned)
}

/// A copy of a non-empty part is never written empty, so the rule is not pinned on a bare root.
#[test]
fn a_free_copy_of_a_non_empty_part_is_not_pinned_on_a_bare_root() {
    let (fst, hc, pinned) = redup_precision(vec![redup(&[(
        &[P::One, P::Star],
        &[O::Copy(0), O::Copy(0), O::Copy(1)],
    )])]);
    assert!(fst >= hc, "the cascade must not lose a word: {fst} < {hc}");
    assert_eq!(pinned, 0, "rule 0 pinned on a bare root");
}

/// Phonology in the only stratum writes a private row, but that row cannot be in the input of the zone, so the free copy never writes it and the rule is not pinned on a bare root.
#[test]
fn a_free_copy_before_any_phonology_is_not_pinned_by_a_private_row() {
    let mut words = Vec::new();
    let mut layer = vec![String::new()];
    for _ in 0..5 {
        layer = layer
            .iter()
            .flat_map(|w| ["a", "t", "k", "s"].iter().map(move |c| format!("{w}{c}")))
            .collect();
        words.extend(layer.clone());
    }
    let word_refs: Vec<&str> = words.iter().map(String::as_str).collect();
    let rule = "<PhonologicalRule id=\"prP\" multipleApplicationOrder=\"leftToRightIterative\"><Name>prP</Name>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncF0\" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules>\
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass=\"ncF1\" /></PhoneticSequence></PhoneticOutput>\
<Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncF3\" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>\
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>";
    let classes = "<FeatureNaturalClass id=\"ncF0\"><Name>F0</Name><FeatureValue feature=\"f0\" symbolValues=\"f0P\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncF1\"><Name>F1</Name><FeatureValue feature=\"f1\" symbolValues=\"f1P\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncF3\"><Name>F3</Name><FeatureValue feature=\"f3\" symbolValues=\"f3P\" /></FeatureNaturalClass>";
    let strata = [linear(
        vec![redup(&[(
            &[P::One, P::Star],
            &[O::Copy(0), O::Copy(0), O::Copy(1)],
        )])],
        &["tak", "ta", "tas"],
    )];
    let x = xml(&SEGS, None, &strata)
        .replace(
            "<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>",
            &format!("<PhonologicalRuleDefinitions>{rule}</PhonologicalRuleDefinitions>"),
        )
        .replace("</NaturalClasses>", &format!("{classes}</NaturalClasses>"))
        .replacen(
            "<Stratum characterDefinitionTable=\"t1\"",
            "<Stratum characterDefinitionTable=\"t1\" phonologicalRules=\"prP\"",
            1,
        );
    assert!(
        x.contains("phonologicalRules=\"prP\""),
        "phonology not attached"
    );
    let grammar: &'static std::sync::Arc<Grammar> =
        Box::leak(Box::new(std::sync::Arc::new(pg_grammar::load(&x).unwrap())));
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let analyzer = CascadeAnalyzer::new(layers);
    let mut pinned = 0;
    for w in ["tak", "ta"] {
        if analyzer
            .analyze(grammar, &morpher, w)
            .proposal
            .rules
            .contains(&MRuleId(0))
        {
            pinned += 1;
        }
    }
    assert_eq!(pinned, 0, "rule 0 pinned on a bare root");
    assert!(agree(&x, &word_refs) >= 2);
}

/// Prints precision for the bound-2 and full reduplication rules too (informational).
#[test]
fn free_copy_precision_is_measured_for_every_bound() {
    let (fst, hc, _) = redup_precision(vec![redup(&[(
        &[P::Two, P::Star],
        &[O::Copy(0), O::Copy(0), O::Copy(1)],
    )])]);
    assert!(fst >= hc);
    let (fst, hc, pinned) = redup_precision(vec![redup(&[(&[P::Any], &[O::Copy(0), O::Copy(0)])])]);
    assert!(fst >= hc);
    // A free copy need not equal its source, so `ta` + `k` still pins the rule on `tak`.
    assert!(pinned <= 1, "{pinned}");
}
