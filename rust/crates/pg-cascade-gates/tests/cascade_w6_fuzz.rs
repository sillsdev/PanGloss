//! The cascade with phonology layers against plain HC over generated grammars, plus named rule cases.

mod cascade_fuzz;
#[path = "cascade_fuzz/whole_rule.rs"]
mod whole_rule;

use std::collections::BTreeSet;

use cascade_fuzz::features::Feature;
use cascade_fuzz::gate::{run, Admission, Candidate, GateConfig, Report, FULL_SEEDS};
use cascade_fuzz::gen::Generated;
use cascade_fuzz::hc::{self, Outcome, ReadoutMode, Status};
use cascade_fuzz::parts::{self, Floors};
use pg_cascade::BuildMeter;
use pg_foma::cascade_analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_foma::cascade_intersect::{
    build_cascade, build_cascade_capped, build_cascade_within, check_all, Accounting, BuildError,
    OpCaps, FOMA_BUILD_UNITS,
};
use pg_foma::differential::multiset;
use pg_foma::pin_confirm::{confirm_pin_groups, PinGroup};
use pg_grammar::model::{Grammar, LexEntryId, MRuleId, PhonRuleDef};
use pg_parse::Morpher;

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
        if generated
            .features
            .contains(&Feature::SelfOpaquingSimultaneous)
        {
            let opaque = grammar.prules.iter().any(|p| match p {
                PhonRuleDef::Rewrite(r) => r.subrules.iter().any(|s| s.self_opaquing),
                _ => false,
            });
            if !opaque {
                return Err("tagged self-opaquing, but the loader did not mark it".into());
            }
        }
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
            if generated.refusal.is_some() {
                (Admission::Refused(text), None, None)
            } else {
                // The W6b shapes are modelled; a refusal that names one is a regression.
                const LIFTED: [&str; 3] = [
                    "iterative multi-token focus",
                    "iterative epenthesis",
                    "self_opaquing",
                ];
                if LIFTED.iter().any(|shape| text.contains(shape)) {
                    return Err(format!("a modelled W6b shape is refused: {text}"));
                }
                // An all-W6 grammar may be refused only for the shapes W6 leaves out; any other text is a regression.
                let expected = EXPECTED_SHAPE_REFUSALS.iter().any(|r| text.contains(r));
                if !expected && generated.features.iter().all(|f| W6_FEATURES.contains(f)) {
                    return Err(format!(
                        "not modelled ({text}) but every feature is in the W6 set: {:?}",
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

/// Rewrite rules some stratum lists, counted once each.
fn rewrite_count(g: &Grammar) -> usize {
    let ids: BTreeSet<u32> = g
        .strata
        .iter()
        .flat_map(|s| s.prules.iter().map(|p| p.0))
        .filter(|&i| matches!(g.prules[i as usize], PhonRuleDef::Rewrite(_)))
        .collect();
    ids.len()
}

/// The `phonology rule shape` refusals W6 gives on purpose, by the text `rewrite_refusal` writes.
const EXPECTED_SHAPE_REFUSALS: [&str; 1] = ["simultaneous rule the compiler does not admit"];

/// The switches W5 and W6 build; each must be exercised by grammars and by words HC applied it on.
const W6_FEATURES: [Feature; 31] = [
    Feature::Prefix,
    Feature::Suffix,
    Feature::Circumfix,
    Feature::NullAffix,
    Feature::TemplateOptionalSlot,
    Feature::TemplateRequiredSlot,
    Feature::RealizationalRule,
    Feature::RealizationalInRuleList,
    Feature::LinearStratum,
    Feature::UnorderedStratum,
    Feature::MultipleStrata,
    Feature::MaxAppsTwo,
    Feature::TwoNullAffixesOneZone,
    Feature::RewriteSubstitute,
    Feature::RewriteDelete,
    Feature::RewriteInsert,
    Feature::ModeSimultaneous,
    Feature::ModeIterative,
    Feature::DirLeftToRight,
    Feature::DirRightToLeft,
    Feature::FocusAnchored,
    Feature::AlphaVariable,
    Feature::AlphaAcrossGap,
    Feature::ClassByFeature,
    Feature::ClassBySegments,
    Feature::BoundaryInRuleContext,
    Feature::PhonologyInSeveralStrata,
    Feature::DropEnvironments,
    Feature::IterativeEpenthesis,
    Feature::MultiTokenDelete,
    Feature::SelfOpaquingSimultaneous,
];

/// Features of the rewrite rules W6 builds; each needs grammars and applied words.
const PHON_FEATURES: [Feature; 17] = [
    Feature::RewriteSubstitute,
    Feature::RewriteDelete,
    Feature::ModeSimultaneous,
    Feature::ModeIterative,
    Feature::DirLeftToRight,
    Feature::DirRightToLeft,
    Feature::FocusAnchored,
    Feature::AlphaVariable,
    Feature::AlphaAcrossGap,
    Feature::ClassByFeature,
    Feature::ClassBySegments,
    Feature::BoundaryInRuleContext,
    Feature::PhonologyInSeveralStrata,
    Feature::RewriteInsert,
    Feature::IterativeEpenthesis,
    Feature::MultiTokenDelete,
    Feature::SelfOpaquingSimultaneous,
];

/// What the whole W6 sweep must show; checked over every part together by `rust/tools/fuzz-part-floors.py`, because no one part sees the whole sweep.
fn floors() -> Floors {
    Floors {
        sweep: true,
        features: PHON_FEATURES
            .iter()
            .map(|&f| {
                // The applied-word floor is waived where a named test drives the rule on chosen words.
                let applied = match f {
                    Feature::PhonologyInSeveralStrata | Feature::SelfOpaquingSimultaneous => 0,
                    // The new shapes took draws from the multi-token deletion seeds; 2 applied words still show the rule runs.
                    Feature::MultiTokenDelete => 2,
                    _ => 3,
                };
                (f, 2, applied)
            })
            .collect(),
        sums: vec![(vec![Feature::RewriteSubstitute, Feature::RewriteDelete], 20)],
        ..Floors::default()
    }
}

/// One part of the W6 sweep: the seeds of the window in `lo..hi` (of the nominal `0..250`), which must agree with plain HC. The parts tile the window, so together they run what one test over the whole window ran.
fn run_w6_part(lo: u64, hi: u64) {
    let whole = GateConfig::from_env_scaled();
    let mut cfg = parts::part_config(&whole, lo, hi);
    cfg.min_inbound_grammars_per_feature = 0;
    cfg.min_applied_words_per_feature = 0;
    let report = run(&cfg, CascadeCandidate::build);
    assert_green(&report);
    parts::emit("w6", (lo, hi), &whole, &report, &floors(), None, &[]);
}

parts::fuzz_part_tests! {
    run_w6_part, parts::FUZZ_PARTS, "seeds";
    the_cascade_agrees_with_plain_hc_on_the_w6_feature_set_seeds_000_066: 0..67;
    the_cascade_agrees_with_plain_hc_on_the_w6_feature_set_seeds_067_084: 67..85;
    the_cascade_agrees_with_plain_hc_on_the_w6_feature_set_seeds_085_135: 85..136;
    the_cascade_agrees_with_plain_hc_on_the_w6_feature_set_seeds_136_204: 136..205;
    the_cascade_agrees_with_plain_hc_on_the_w6_feature_set_seeds_205_249: 205..250;
}

#[test]
fn every_admitted_grammar_places_every_rewrite_rule_with_a_layer() {
    let cfg = GateConfig {
        seeds: 120,
        ..GateConfig::from_env()
    };
    let (mut admitted, mut with_rules) = (0, 0);
    for seed in cfg.start..cfg.start + cfg.seeds {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        let c = CascadeCandidate::build(&generated).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        if let Some(a) = &c.accounting {
            admitted += 1;
            let want: usize = rewrite_count(c.grammar);
            assert_eq!(a.placed_prules.len(), want, "seed {seed}");
            if want > 0 {
                with_rules += 1;
            }
        }
    }
    assert!(admitted > 0 && with_rules > 0, "{admitted} {with_rules}");
}

#[test]
fn a_tight_foma_budget_refuses_the_build_by_naming_the_rule_and_never_returns_fewer_layers() {
    let (mut refused, mut built) = (0, 0);
    for seed in 0..120u64 {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        let grammar: &'static std::sync::Arc<Grammar> =
            Box::leak(Box::new(std::sync::Arc::new(hc::load(&generated).unwrap())));
        if !check_all(grammar, generated.supplied_roots).is_empty() || rewrite_count(grammar) == 0 {
            continue;
        }
        for units in [
            0u64,
            1,
            50,
            5_000,
            pg_foma::cascade_intersect::FOMA_BUILD_UNITS,
            u64::MAX,
        ] {
            let mut meter = BuildMeter::default_limits();
            match build_cascade_within(grammar, generated.supplied_roots, &mut meter, units) {
                Ok((_, a)) => {
                    built += 1;
                    assert_eq!(
                        a.placed_prules.len(),
                        rewrite_count(grammar),
                        "seed {seed} units {units}: fewer layers than rules"
                    );
                    assert!(
                        a.foma_units > 0 && meter.steps() >= a.foma_units,
                        "seed {seed} units {units}: foma_units={}, steps={}",
                        a.foma_units,
                        meter.steps()
                    );
                }
                Err(BuildError::Budget(b)) => {
                    refused += 1;
                    assert!(
                        b.what.starts_with("foma phase of phonology rule pr"),
                        "seed {seed}: {b:?}"
                    );
                    assert!(
                        b.what.contains("construction units"),
                        "seed {seed}: the detail names what tripped: {b:?}"
                    );
                    assert!(
                        b.what.ends_with(&format!(" after {} units", meter.steps())),
                        "seed {seed}: the refusal reports the accounted units: {b:?}"
                    );
                }
                Err(other) => panic!("seed {seed} units {units}: {}", other.text()),
            }
        }
    }
    assert!(refused > 0, "no tight budget ever refused");
    assert!(built > 0, "no grammar built");
}

/// Twelve independent binary features, each set by its own rule on any segment, close to every subset of them: 4,096 rows over 2 attested, a blown-up alphabet no focus class can cut down.
fn independent_features_xml(features: usize) -> String {
    let feature_defs: String = (0..features)
        .map(|i| format!("<SymbolicFeature id=\"f{i}\"><Name>f{i}</Name><Symbols><Symbol id=\"f{i}s0\">0</Symbol><Symbol id=\"f{i}s1\">1</Symbol></Symbols></SymbolicFeature>"))
        .collect();
    let segment = |name: &str, glyph: char, value: &str| {
        let values: String = (0..features)
            .map(|i| format!("<FeatureValue feature=\"f{i}\" symbolValues=\"f{i}{value}\"/>"))
            .collect();
        format!("<SegmentDefinition id=\"{name}\"><Representations><Representation>{glyph}</Representation></Representations>{values}</SegmentDefinition>")
    };
    let segments = segment("cA", 'a', "s0") + &segment("cB", 'b', "s1");
    let classes: String = (0..features)
        .map(|i| format!("<FeatureNaturalClass id=\"ncSet{i}\"><Name>set{i}</Name><FeatureValue feature=\"f{i}\" symbolValues=\"f{i}s1\"/></FeatureNaturalClass>"))
        .collect::<String>()
        + "<FeatureNaturalClass id=\"ncAny\"><Name>any</Name><FeatureValue feature=\"f0\" symbolValues=\"f0s0 f0s1\"/></FeatureNaturalClass>";
    let rules: String = (0..features)
        .map(|i| format!("<PhonologicalRule id=\"pr{i}\" multipleApplicationOrder=\"simultaneous\"><Name>pr{i}</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncAny\" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass=\"ncSet{i}\" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"))
        .collect();
    let ids: Vec<String> = (0..features).map(|i| format!("pr{i}")).collect();
    format!(
        r#"<HermitCrabInput><Language><Name>Independent</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>{feature_defs}</PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>{classes}</NaturalClasses>
      <PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="{}"><Name>Main</Name></Stratum></Strata>
    </Language></HermitCrabInput>"#,
        ids.join(" ")
    )
}

/// A grammar whose alphabet really has blown up (4,096 rows, 2 attested) is refused by the per-operation caps before the operation runs, with the rule, the cause and the alphabet in the detail.
#[test]
fn a_blown_up_alphabet_is_refused_fast_naming_the_rule_the_cause_and_the_alphabet() {
    let grammar = pg_grammar::load(&independent_features_xml(12)).expect("loads");
    let mut meter = BuildMeter::default_limits();
    let refused = match build_cascade(&grammar, false, &mut meter) {
        Err(BuildError::Budget(b)) => b,
        Err(other) => panic!("{}", other.text()),
        Ok(_) => panic!("built"),
    };
    assert!(
        refused.what.starts_with("foma phase of phonology rule pr"),
        "{refused:?}"
    );
    assert!(
        refused.what.contains("4096 alphabet rows (2 attested)"),
        "{refused:?}"
    );
    assert!(
        refused.what.contains("over the per-operation cap of"),
        "the cap, not the unit budget, stopped it: {refused:?}"
    );
    // Total work bound: checked via the caller's meter and confirmed against the refusal detail.
    let spent = meter.steps();
    assert!(
        refused.what.ends_with(&format!(" after {spent} units")),
        "the refusal reports the accounted units: {refused:?}"
    );
    assert!(
        spent < 10_000_000,
        "the refused build spent {spent} units: {refused:?}"
    );
}

#[test]
fn a_simultaneous_two_token_focus_the_generator_keeps_apart_is_admitted() {
    // The sites cannot overlap, so the focus is a block rule: no seed with such a focus is refused for overlap, and some build.
    let (mut admitted, mut refused) = (0, 0);
    for seed in 0..6000u64 {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        if generated.refusal.is_some()
            || !generated.features.contains(&Feature::FocusMultiToken)
            || !generated.features.contains(&Feature::ModeSimultaneous)
        {
            continue;
        }
        let Ok(c) = CascadeCandidate::build(&generated) else {
            continue;
        };
        match c.admission() {
            Admission::NotModelled(t)
                if t.contains("overlapping simultaneous multi-token focus") =>
            {
                refused += 1
            }
            Admission::Admitted => admitted += 1,
            _ => {}
        }
    }
    assert_eq!(
        refused, 0,
        "a disjoint multi-token focus was refused for overlap"
    );
    assert!(
        admitted > 0,
        "no generated grammar has a simultaneous multi-token focus"
    );
}

// Named cases: small hand-written grammars compared with plain HC word by word.

/// `(pre, suf)` pairs make one subrule each: an edge-only allomorph; both empty is a null one.
struct RuleSpec {
    allomorphs: Vec<(&'static str, &'static str)>,
    max_apps: u32,
}

struct StratumSpec {
    order: &'static str,
    rules: Vec<RuleSpec>,
    entries: Vec<&'static str>,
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
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    )));
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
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

fn seg_class(id: &str, segs: &[usize]) -> String {
    let members: String = segs
        .iter()
        .map(|i| format!("<Segment segment=\"c{i}\" />"))
        .collect();
    format!("<SegmentNaturalClass id=\"{id}\"><Name>{id}</Name>{members}</SegmentNaturalClass>")
}

fn template(nodes: &str) -> String {
    format!("<PhoneticTemplate><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate>")
}

/// One rewrite rule with a single subrule; `focus` and `out` are class ids, `left` and `right` optional.
fn rewrite(
    id: &str,
    order: &str,
    focus: &str,
    out: Option<&str>,
    env: (Option<&str>, Option<&str>),
) -> String {
    let node = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let env_xml = match env {
        (None, None) => String::new(),
        (l, r) => format!(
            "<Environment>{}{}</Environment>",
            l.map(|c| format!("<LeftEnvironment>{}</LeftEnvironment>", template(&node(c))))
                .unwrap_or_default(),
            r.map(|c| format!(
                "<RightEnvironment>{}</RightEnvironment>",
                template(&node(c))
            ))
            .unwrap_or_default(),
        ),
    };
    let rhs = out.map(node).unwrap_or_default();
    format!(
        "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{order}\"><Name>{id}</Name>\
<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>\
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{rhs}</PhoneticSequence></PhoneticOutput>{env_xml}\
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
        node(focus)
    )
}

/// The W5 grammar text with phonological rules added to its only stratum.
fn with_rules(base: &str, classes: &[String], rules: &[String], ids: &[&str]) -> String {
    base.replace(
        "<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>",
        &format!(
            "<PhonologicalRuleDefinitions>{}</PhonologicalRuleDefinitions>",
            rules.concat()
        ),
    )
    .replace(
        "</NaturalClasses>",
        &format!("{}</NaturalClasses>", classes.concat()),
    )
    .replace(
        "<Stratum characterDefinitionTable=\"t1\"",
        &format!(
            "<Stratum characterDefinitionTable=\"t1\" phonologicalRules=\"{}\"",
            ids.join(" ")
        ),
    )
}

/// Every string over `alphabet` up to `len` letters.
fn all_words(alphabet: &[&str], len: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut layer = vec![String::new()];
    for _ in 0..len {
        layer = layer
            .iter()
            .flat_map(|w| alphabet.iter().map(move |c| format!("{w}{c}")))
            .collect();
        out.extend(layer.clone());
    }
    out
}

fn agree_everywhere(xml: &str, len: usize) -> usize {
    let words = all_words(&["a", "t", "k"], len);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    agree(xml, &refs)
}

#[test]
fn a_deletion_sees_the_edited_string_for_target_runs_in_both_orientations() {
    let classes = [seg_class("ncT", &[1]), seg_class("ncA", &[0])];
    let roots = ["atta", "attta", "atttta", "atta|a", "ttta", "attt"];
    for order in [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ] {
        for env in [
            (Some("ncA"), Some("ncA")),
            (Some("ncA"), None),
            (None, Some("ncA")),
            (None, None),
        ] {
            let strata = [linear(vec![], &roots)];
            let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
            let rules = [rewrite("prD", order, "ncT", None, env)];
            let x = with_rules(&base, &classes, &rules, &["prD"]);
            let analysed = agree_everywhere(&x, 5);
            assert!(analysed >= 1, "{order} {env:?}: {analysed}");
        }
    }
}

#[test]
fn a_substitution_rescans_the_edited_string_and_matches_hc() {
    let classes = [
        seg_class("ncT", &[1]),
        seg_class("ncK", &[2]),
        seg_class("ncA", &[0]),
    ];
    let roots = ["atta", "attta", "akta", "tata"];
    for order in [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ] {
        let strata = [linear(vec![], &roots)];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        let env = if order == "simultaneous" {
            (None, None)
        } else {
            (Some("ncA"), None)
        };
        let rules = [rewrite("prS", order, "ncT", Some("ncK"), env)];
        let x = with_rules(&base, &classes, &rules, &["prS"]);
        let analysed = agree_everywhere(&x, 5);
        assert!(analysed >= 2, "{order}: {analysed}");
    }
}

#[test]
fn the_subrules_of_one_rule_all_apply_and_match_hc() {
    let classes = [seg_class("ncT", &[1])];
    let sub = |out: &str, left: &str, right: &str| {
        let node = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
        let env = |l: &str, r: &str| {
            let l = if l.is_empty() {
                String::new()
            } else {
                format!("<LeftEnvironment>{}</LeftEnvironment>", template(&node(l)))
            };
            let r = if r.is_empty() {
                String::new()
            } else {
                format!(
                    "<RightEnvironment>{}</RightEnvironment>",
                    template(&node(r))
                )
            };
            format!("<Environment>{l}{r}</Environment>")
        };
        format!(
            "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>{}</PhonologicalSubrule>",
            node(out),
            env(left, right)
        )
    };
    let classes = [
        classes.concat(),
        seg_class("ncK", &[2]),
        seg_class("ncA", &[0]),
    ];
    for order in ["leftToRightIterative", "rightToLeftIterative"] {
        let rule = format!(
            "<PhonologicalRule id=\"prM\" multipleApplicationOrder=\"{order}\"><Name>prM</Name>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncT\" /></PhoneticSequence></PhoneticInput>\
<PhonologicalSubrules>{}{}</PhonologicalSubrules></PhonologicalRule>",
            sub("ncK", "ncA", ""),
            sub("ncA", "", "ncK")
        );
        let strata = [linear(vec![], &["ata", "atk", "tk", "tak", "att"])];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        let x = with_rules(&base, &classes, &[rule], &["prM"]);
        let analysed = agree_everywhere(&x, 5);
        assert!(analysed >= 2, "{order}: {analysed}");
    }
}

#[test]
fn a_right_to_left_rule_feeds_from_the_right_and_a_left_to_right_rule_from_the_left() {
    let classes = [seg_class("ncT", &[1]), seg_class("ncA", &[0])];
    for order in ["leftToRightIterative", "rightToLeftIterative"] {
        for env in [(Some("ncA"), None), (None, Some("ncA"))] {
            let strata = [linear(vec![], &["attt", "atta", "ttta", "tttta", "tata"])];
            let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
            let rules = [rewrite("prF", order, "ncT", Some("ncA"), env)];
            let x = with_rules(&base, &classes, &rules, &["prF"]);
            let analysed = agree_everywhere(&x, 5);
            assert!(analysed >= 2, "{order} {env:?}: {analysed}");
        }
    }
}

#[test]
fn an_alpha_variable_rule_matches_hc_on_every_word() {
    let classes = [
        seg_class("ncT", &[1]),
        seg_class("ncK", &[2]),
        seg_class("ncA", &[0]),
    ];
    let alpha = |c: &str| {
        format!(
            "<SimpleContext naturalClass=\"{c}\"><AlphaVariables><AlphaVariable variableFeature=\"varA\" /></AlphaVariables></SimpleContext>"
        )
    };
    let (mut tested, mut skipped) = (0, Vec::new());
    for order in [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ] {
        for feature in ["f0", "f1", "f2"] {
            let rule = format!(
                "<PhonologicalRule id=\"prAl\" multipleApplicationOrder=\"{order}\"><Name>prAl</Name>\
<VariableFeatures><VariableFeature id=\"varA\" name=\"a\" phonologicalFeature=\"{feature}\" /></VariableFeatures>\
<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule>\
<PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
                alpha("ncT"),
                alpha("ncK")
            );
            let strata = [linear(vec![], &["ata", "akt", "tt", "kat"])];
            let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
            let x = with_rules(&base, &classes, &[rule], &["prAl"]);
            let grammar = match pg_grammar::load(&x) {
                Ok(g) => g,
                Err(e) => {
                    skipped.push(format!("{order} {feature}: {e}"));
                    continue;
                }
            };
            let refusals = check_all(&grammar, false);
            if !refusals.is_empty() {
                skipped.push(format!("{order} {feature}: {}", refusals[0].text()));
                continue;
            }
            tested += 1;
            agree_everywhere(&x, 4);
        }
    }
    assert!(tested >= 3, "{tested} tested; skipped {skipped:#?}");
}

#[test]
fn an_alpha_bound_in_the_environment_is_not_pinned_to_the_input_segment() {
    let classes = [seg_class("ncT", &[1]), seg_class("ncK", &[2])];
    let alpha = |c: &str| {
        format!(
            "<SimpleContext naturalClass=\"{c}\"><AlphaVariables><AlphaVariable variableFeature=\"varA\" /></AlphaVariables></SimpleContext>"
        )
    };
    let (mut tested, mut skipped, mut seen) = (0, Vec::new(), Vec::new());
    for order in ["leftToRightIterative", "rightToLeftIterative"] {
        for feature in ["f0", "f1", "f2"] {
            let rule = format!(
                "<PhonologicalRule id=\"prEn\" multipleApplicationOrder=\"{order}\"><Name>prEn</Name>\
<VariableFeatures><VariableFeature id=\"varA\" name=\"a\" phonologicalFeature=\"{feature}\" /></VariableFeatures>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncT\" /></PhoneticSequence></PhoneticInput>\
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>\
<Environment><LeftEnvironment>{}</LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
                alpha("ncK"),
                template(&alpha("ncAny"))
            );
            let strata = [linear(vec![], &["ata", "akt", "tt", "kat", "ttk"])];
            let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
            let x = with_rules(&base, &classes, &[rule], &["prEn"]);
            let grammar = match pg_grammar::load(&x) {
                Ok(g) => g,
                Err(e) => {
                    skipped.push(format!("{order} {feature}: {e}"));
                    continue;
                }
            };
            let refusals = check_all(&grammar, false);
            if !refusals.is_empty() {
                skipped.push(format!("{order} {feature}: {}", refusals[0].text()));
                continue;
            }
            tested += 1;
            seen.push(format!("{order} {feature}: {}", agree_everywhere(&x, 4)));
        }
    }
    assert!(tested >= 3, "{tested} tested; skipped {skipped:#?}");
}

// Conformance grammars: the cascade against plain HC, end to end.

#[derive(Default, Debug)]
struct ConformanceTally {
    admitted: usize,
    with_rules: usize,
    refused: usize,
    /// Grammars `check_all` admitted and the build then refused by a named construct.
    named_refusals: Vec<String>,
    /// Build failures with no named construct: the bug class.
    build_errors: Vec<String>,
    /// Labels of the grammars the cascade admitted.
    admitted_labels: Vec<String>,
    words: usize,
    lost: Vec<String>,
    extra: Vec<String>,
    incomplete: Vec<String>,
}

/// The positions in `labels` the part `lo..hi` of the nominal `0..250` runs; the parts together hold every position exactly once.
fn conformance_part_indices(labels: &[String], (lo, hi): (u64, u64)) -> Vec<usize> {
    parts::index_range(labels.len() as u64, lo, hi).collect()
}

/// Grammars whose label contains `filter` against HC on the words HC finishes, `word_cap` words each.
fn conformance_against_hc(
    filter: Option<&str>,
    word_cap: Option<usize>,
    part: Option<(u64, u64)>,
) -> ConformanceTally {
    conformance_against_hc_in(filter, None, word_cap, part)
}

/// As `conformance_against_hc`, with the grammar and words of the cells of the matched merged case that `cell` names when it is given.
fn conformance_against_hc_in(
    filter: Option<&str>,
    cell: Option<&pg_conformance_fixtures::SuiteCell>,
    word_cap: Option<usize>,
    part: Option<(u64, u64)>,
) -> ConformanceTally {
    let mut t = ConformanceTally::default();
    let fixtures =
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All);
    let labels: Vec<String> = fixtures.iter().map(|f| f.label()).collect();
    let owned = part.map(|p| conformance_part_indices(&labels, p));
    for (index, f) in fixtures.into_iter().enumerate() {
        if owned.as_ref().is_some_and(|o| !o.contains(&index)) {
            continue;
        }
        let label = f.label();
        let started = std::time::Instant::now();
        if filter.is_some_and(|x| !label.contains(x)) {
            continue;
        }
        let (wy, xml) = match cell {
            Some(cell) if filter.is_some() => (cell.load_words_yaml(), cell.load_grammar_xml()),
            _ => (f.load_words_yaml(), f.load_grammar_xml()),
        };
        if wy.expect_crash || wy.budget_ms.is_some() {
            continue;
        }
        let Ok(g) = pg_grammar::load(&xml) else {
            continue;
        };
        let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(g)));
        if !check_all(grammar, false).is_empty() {
            t.refused += 1;
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let (layers, acct) = match build_cascade_capped(
            grammar,
            false,
            &mut meter,
            FOMA_BUILD_UNITS,
            OpCaps::SCREEN,
        ) {
            Ok(x) => x,
            Err(e @ BuildError::Refused(_)) => {
                t.named_refusals.push(format!("{label}: {}", e.text()));
                continue;
            }
            Err(e) => {
                t.build_errors.push(format!("{label}: {}", e.text()));
                continue;
            }
        };
        t.admitted += 1;
        t.admitted_labels.push(label.clone());
        t.with_rules += usize::from(!acct.placed_prules.is_empty());
        let analyzer = CascadeAnalyzer::new(layers);
        let morpher = Morpher::new(grammar.clone(), 2_000_000);
        for w in wy.words.iter().take(word_cap.unwrap_or(usize::MAX)) {
            let want = hc::parse(&morpher, grammar, &w.word);
            if want.status != Status::Complete {
                continue;
            }
            t.words += 1;
            let got = analyzer.analyze(grammar, &morpher, &w.word);
            if got.status != CascadeStatus::Complete {
                t.incomplete
                    .push(format!("{label} {:?}: {:?}", w.word, got.status));
                continue;
            }
            let analyses: Vec<_> = got.analyses.into_iter().map(|(a, _, _)| a).collect();
            let got = outcome_of(grammar, Status::Complete, &analyses);
            if got.multiset != want.multiset {
                let missing = want
                    .multiset
                    .iter()
                    .filter(|m| !got.multiset.contains(m))
                    .count();
                let line = format!(
                    "{label} {:?}: hc={} cascade={}",
                    w.word,
                    want.multiset.len(),
                    got.multiset.len()
                );
                if missing > 0 {
                    t.lost.push(line);
                } else {
                    t.extra.push(line);
                }
            }
        }
        if std::env::var_os("CASCADE_FUZZ_TIMES").is_some() {
            println!(
                "GRAMMARTIME {index} {} {label}",
                started.elapsed().as_millis()
            );
        }
    }
    t
}

fn assert_conformance_clean(t: &ConformanceTally) {
    assert!(t.build_errors.is_empty(), "{:#?}", t.build_errors);
    assert!(t.lost.is_empty(), "{:#?}", t.lost);
    assert!(t.extra.is_empty(), "{:#?}", t.extra);
    assert!(t.incomplete.is_empty(), "{:#?}", t.incomplete);
}

#[test]
fn a_featureless_literal_target_rule_builds_and_matches_hc() {
    let t = conformance_against_hc(Some("edge-cases/featureless-target"), None, None);
    assert_eq!(t.admitted + t.refused + t.named_refusals.len(), 1, "{t:?}");
    assert_conformance_clean(&t);
}

/// Its alpha-variable degemination rule laid its net over an alphabet of rows no segment can reach, and the product then ran past the step cap on every word; with the rows cut to the reachable ones all of them finish.
#[test]
fn a_vowel_harmony_grammar_decides_every_word_and_agrees_with_hc() {
    let t = conformance_against_hc(Some("languages/suffixing-vowel-harmony"), None, None);
    assert_eq!(t.admitted, 1, "{t:?}");
    assert_conformance_clean(&t);
    assert!(t.incomplete.is_empty(), "{:#?}", t.incomplete);
}

/// One operation of this fixture's closure was charged 1,029,937 units against the cap of 1,000,000 and the build was refused; it now builds under the screen's caps, and a refusal here (which the sweep's tally only lists) fails.
#[test]
fn the_overlap_fixture_builds_under_the_screen_caps_and_agrees_with_hc() {
    // Without the `feeding` cells folded into the case, whose grammar was refused as a case of its own.
    let overlap = pg_conformance_fixtures::SuiteCell {
        case: "simultaneous-subrule-genuine-overlap",
        suffix: "opaque|insert|features|expansion",
        letters: &[],
    };
    let t = conformance_against_hc_in(
        Some("edge-cases/simultaneous-subrule-genuine-overlap"),
        Some(&overlap),
        None,
        None,
    );
    assert_eq!(t.admitted, 1, "{t:?}");
    assert!(t.named_refusals.is_empty(), "{:#?}", t.named_refusals);
    assert_conformance_clean(&t);
}

/// A quantified alpha rule's closure used to pass the bound of the screen's caps and refuse the build; each rule now rewrites only the rows its focus accepts, so it builds under the caps and agrees with HC.
#[test]
fn a_quantified_alpha_rule_builds_under_the_screen_caps_and_agrees_with_hc() {
    let t = conformance_against_hc(
        Some("edge-cases/nullable-disagree-bounded-ltr-left"),
        Some(6),
        None,
    );
    assert_eq!(t.admitted, 1, "{t:?}");
    assert_conformance_clean(&t);
}

/// One part of the conformance grammars, six words per admitted grammar; set `PG_W6_CONFORMANCE_FULL=1` for every word. The suite-wide floors on admitted grammars are checked over all parts by `rust/tools/fuzz-part-floors.py`; the parts tile the sorted suite.
fn run_conformance_part(range: (u64, u64)) {
    let full = std::env::var_os("PG_W6_CONFORMANCE_FULL").is_some();
    let word_cap = if full { None } else { Some(6) };
    let t = conformance_against_hc(None, word_cap, Some(range));
    println!(
        "admitted={} with_rules={} refused={} named_refusals={:?} words={}",
        t.admitted, t.with_rules, t.refused, t.named_refusals, t.words
    );
    assert_conformance_clean(&t);
    let whole = GateConfig {
        start: 0,
        seeds: FULL_SEEDS,
        stride: 1,
        ..GateConfig::from_env()
    };
    let floors = Floors {
        totals: vec![("admitted", 50), ("with_rules", 20)],
        ..Floors::default()
    };
    let counts = [("admitted", t.admitted), ("with_rules", t.with_rules)];
    parts::emit(
        "conformance",
        range,
        &whole,
        &Report::default(),
        &floors,
        None,
        &counts,
    );
}

fn run_conformance_rest(lo: u64, hi: u64) {
    run_conformance_part((lo, hi));
}

parts::fuzz_part_tests! {
    run_conformance_rest, parts::CONFORMANCE_REST_PARTS, "rest";
    the_cascade_agrees_with_plain_hc_on_the_conformance_grammars_rest_000_249: 0..250;
}

#[test]
fn the_conformance_parts_cover_every_grammar_once() {
    let labels: Vec<String> =
        pg_conformance_fixtures::discover_scoped(pg_conformance_fixtures::ConformanceScope::All)
            .iter()
            .map(|f| f.label())
            .collect();
    let mut seen = vec![0u32; labels.len()];
    for part in parts::CONFORMANCE_REST_PARTS {
        for i in conformance_part_indices(&labels, part) {
            seen[i] += 1;
        }
    }
    assert!(
        seen.iter().all(|&n| n == 1),
        "every grammar runs in exactly one part"
    );
}

/// An alpha value written onto a bundle no attested row has still feeds a later rule (a pinned alpha lane is an equivalent mutant).
#[test]
fn an_alpha_written_value_no_attested_row_has_feeds_a_later_rule() {
    let fv = |f: usize, plus: bool| {
        format!(
            "<FeatureValue feature=\"f{f}\" symbolValues=\"f{f}{}\" />",
            if plus { "P" } else { "M" }
        )
    };
    let fclass = |id: &str, vals: &[(usize, bool)]| {
        format!(
            "<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{}</FeatureNaturalClass>",
            vals.iter().map(|&(f, p)| fv(f, p)).collect::<String>()
        )
    };
    let classes = [
        fclass("ncF0", &[(0, true)]),
        fclass("ncX", &[(0, true), (1, true)]),
        fclass("ncKk", &[(0, false), (1, false), (2, true)]),
    ];
    let alpha = |c: &str| {
        format!(
            "<SimpleContext naturalClass=\"{c}\"><AlphaVariables><AlphaVariable variableFeature=\"varA\" /></AlphaVariables></SimpleContext>"
        )
    };
    let (mut tested, mut analysed) = (0, 0);
    for order in [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ] {
        let rule_a = format!(
            "<PhonologicalRule id=\"prA\" multipleApplicationOrder=\"{order}\"><Name>prA</Name>\
<VariableFeatures><VariableFeature id=\"varA\" name=\"a\" phonologicalFeature=\"f1\" /></VariableFeatures>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncF0\" /></PhoneticSequence></PhoneticInput>\
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>\
<Environment><RightEnvironment>{}</RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
            alpha("ncF0"),
            template(&alpha("ncAny"))
        );
        let rule_b = rewrite(
            "prB",
            "leftToRightIterative",
            "ncX",
            Some("ncKk"),
            (None, None),
        );
        let strata = [linear(vec![], &["at", "ak", "ta"])];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        let x = with_rules(&base, &classes, &[rule_a, rule_b], &["prA", "prB"]);
        let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}"));
        if !check_all(&grammar, false).is_empty() {
            continue;
        }
        tested += 1;
        analysed += agree_everywhere(&x, 3);
    }
    assert!(tested >= 1, "every order was refused");
    assert!(analysed >= 1, "HC parsed no word: the witness is vacuous");
}

/// A free copy in a later stratum copies a token only a phonology layer writes (a private row).
#[test]
fn a_free_copy_in_a_later_stratum_copies_a_private_row_like_hc() {
    let fv = |f: usize, plus: bool| {
        format!(
            "<FeatureValue feature=\"f{f}\" symbolValues=\"f{f}{}\" />",
            if plus { "P" } else { "M" }
        )
    };
    let fclass = |id: &str, vals: &[(usize, bool)]| {
        format!(
            "<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{}</FeatureNaturalClass>",
            vals.iter().map(|&(f, p)| fv(f, p)).collect::<String>()
        )
    };
    let classes = [
        fclass("ncF0", &[(0, true)]),
        fclass("ncX", &[(0, true), (1, true)]),
        fclass("ncKk", &[(0, false), (1, false), (2, true)]),
        fclass("ncF2", &[(2, true)]),
        fclass("ncTt", &[(0, false), (1, true), (2, false)]),
    ];
    let alpha = |c: &str| {
        format!(
            "<SimpleContext naturalClass=\"{c}\"><AlphaVariables><AlphaVariable variableFeature=\"varA\" /></AlphaVariables></SimpleContext>"
        )
    };
    let (mut tested, mut analysed) = (0, 0);
    for order in [
        "leftToRightIterative",
        "rightToLeftIterative",
        "simultaneous",
    ] {
        let rule_a = format!(
            "<PhonologicalRule id=\"prA\" multipleApplicationOrder=\"{order}\"><Name>prA</Name>\
<VariableFeatures><VariableFeature id=\"varA\" name=\"a\" phonologicalFeature=\"f1\" /></VariableFeatures>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"ncF0\" /></PhoneticSequence></PhoneticInput>\
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>\
<Environment><RightEnvironment>{}</RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
            alpha("ncF0"),
            template(&alpha("ncAny"))
        );
        // k -> t, then the private [+f0 +f1] -> k: the copy's k exists only via the private token.
        let rule_r1 = rewrite(
            "prR1",
            "leftToRightIterative",
            "ncF2",
            Some("ncTt"),
            (None, None),
        );
        let rule_r2 = rewrite(
            "prR2",
            "leftToRightIterative",
            "ncX",
            Some("ncKk"),
            (None, None),
        );
        let strata = [
            linear(vec![], &["kat"]),
            linear(
                vec![RuleSpec {
                    allomorphs: vec![("", "")],
                    max_apps: 1,
                }],
                &[],
            ),
        ];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        // Full reduplication: the one input part copied twice.
        let base = base.replace(
            "<CopyFromInput index=\"mr0in0\" />",
            "<CopyFromInput index=\"mr0in0\" /><CopyFromInput index=\"mr0in0\" />",
        );
        let mut x = base
            .replace(
                "<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>",
                &format!("<PhonologicalRuleDefinitions>{rule_a}{rule_r1}{rule_r2}</PhonologicalRuleDefinitions>"),
            )
            .replace("</NaturalClasses>", &format!("{}</NaturalClasses>", classes.concat()));
        x = x.replacen(
            "<Stratum characterDefinitionTable=\"t1\"",
            "<Stratum characterDefinitionTable=\"t1\" phonologicalRules=\"prA\"",
            1,
        );
        let second = x.rfind("<Stratum characterDefinitionTable=\"t1\"").unwrap();
        x.replace_range(
            second..second + "<Stratum characterDefinitionTable=\"t1\"".len(),
            "<Stratum characterDefinitionTable=\"t1\" phonologicalRules=\"prR1 prR2\"",
        );
        let grammar =
            std::sync::Arc::new(pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}")));
        let refusals = check_all(&grammar, false);
        if !refusals.is_empty() {
            continue;
        }
        tested += 1;
        let morpher = Morpher::new(grammar.clone(), 2_000_000);
        let want = hc::parse(&morpher, &grammar, "tkttkt");
        assert!(want.analysis_count() >= 1, "{order}: HC parses tkttkt");
        analysed += agree(&x, &["tkt", "tkttkt"]);
    }
    assert!(tested >= 1, "every order was refused");
    assert!(analysed >= 1, "HC parsed no word: the witness is vacuous");
}

// W6b: iterative multi-token focus, iterative epenthesis and self-opaquing simultaneous rules.

/// A rewrite rule over class sequences: `focus` and `out` are class ids in order, empty for none.
fn rewrite_n(
    id: &str,
    order: &str,
    focus: &[&str],
    out: &[&str],
    env: (Option<&str>, Option<&str>),
) -> String {
    let nodes = |cs: &[&str]| -> String {
        cs.iter()
            .map(|c| format!("<SimpleContext naturalClass=\"{c}\" />"))
            .collect()
    };
    let env_xml = match env {
        (None, None) => String::new(),
        (l, r) => format!(
            "<Environment>{}{}</Environment>",
            l.map(|c| format!(
                "<LeftEnvironment>{}</LeftEnvironment>",
                template(&nodes(&[c]))
            ))
            .unwrap_or_default(),
            r.map(|c| format!(
                "<RightEnvironment>{}</RightEnvironment>",
                template(&nodes(&[c]))
            ))
            .unwrap_or_default(),
        ),
    };
    let input = if focus.is_empty() {
        "<PhoneticInput />".to_owned()
    } else {
        format!(
            "<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput>",
            nodes(focus)
        )
    };
    format!(
        "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{order}\"><Name>{id}</Name>{input}\
<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>{env_xml}\
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>",
        nodes(out)
    )
}

fn tak_classes() -> [String; 3] {
    [
        seg_class("ncT", &[1]),
        seg_class("ncK", &[2]),
        seg_class("ncA", &[0]),
    ]
}

/// The one-rule grammar over `a`, `t`, `k`, admitted by the cascade, compared with HC on every word up to `len`.
fn agree_rule(rule: String, roots: &[&'static str], len: usize) -> usize {
    let strata = [linear(vec![], roots)];
    let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
    let x = with_rules(&base, &tak_classes(), &[rule], &["prW"]);
    let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
    let refusals = check_all(&grammar, false);
    assert!(
        refusals.is_empty(),
        "refused: {:?}",
        refusals.iter().map(|r| r.text()).collect::<Vec<_>>()
    );
    agree_everywhere(&x, len)
}

const ENVS: [(Option<&str>, Option<&str>); 4] = [
    (None, None),
    (Some("ncA"), None),
    (None, Some("ncK")),
    (Some("ncT"), Some("ncA")),
];
const ITERATIVE: [&str; 2] = ["leftToRightIterative", "rightToLeftIterative"];

#[test]
fn w6b_an_iterative_two_token_deletion_in_both_directions_matches_hc() {
    // Runs of the focus pair: each deletion can expose or hide the next.
    let roots = [
        "tatak", "tatata", "ttaa", "taat", "tataata", "attaat", "kta", "tak",
    ];
    for order in ITERATIVE {
        for env in ENVS {
            let rule = rewrite_n("prW", order, &["ncT", "ncA"], &[], env);
            let analysed = agree_rule(rule, &roots, 5);
            assert!(analysed >= 2, "{order} {env:?}: {analysed}");
        }
    }
}

#[test]
fn w6b_an_iterative_two_token_substitution_matches_hc() {
    let roots = ["taat", "tata", "ttaa", "tatata", "kta", "atak"];
    for order in ITERATIVE {
        for env in ENVS {
            let rule = rewrite_n("prW", order, &["ncT", "ncA"], &["ncK", "ncA"], env);
            let analysed = agree_rule(rule, &roots, 5);
            assert!(analysed >= 2, "{order} {env:?}: {analysed}");
        }
    }
}

#[test]
fn w6b_an_iterative_two_token_focus_narrowed_to_one_token_matches_hc() {
    let roots = ["taat", "tata", "ttaa", "tatata", "tak", "attaa"];
    for order in ITERATIVE {
        for env in ENVS {
            let rule = rewrite_n("prW", order, &["ncT", "ncA"], &["ncK"], env);
            let analysed = agree_rule(rule, &roots, 5);
            assert!(analysed >= 2, "{order} {env:?}: {analysed}");
        }
    }
}

#[test]
fn w6b_an_iterative_three_token_deletion_matches_hc() {
    let roots = ["tkatak", "tkatkat", "ttkaa", "tkatk"];
    for order in ITERATIVE {
        let rule = rewrite_n(
            "prW",
            order,
            &["ncT", "ncK", "ncA"],
            &[],
            (None, Some("ncT")),
        );
        let analysed = agree_rule(rule, &roots, 5);
        assert!(analysed >= 1, "{order}: {analysed}");
    }
}

#[test]
fn w6b_an_iterative_epenthesis_matches_hc_in_both_directions() {
    let roots = ["at", "att", "atat", "tt", "ak", "atk", "ta"];
    for order in ITERATIVE {
        for env in ENVS.into_iter().skip(1) {
            let rule = rewrite_n("prW", order, &[], &["ncK"], env);
            let analysed = agree_rule(rule, &roots, 5);
            assert!(analysed >= 1, "{order} {env:?}: {analysed}");
        }
    }
}

#[test]
fn w6b_an_iterative_epenthesis_whose_insertion_feeds_the_next_site_matches_hc() {
    // The inserted vowel is itself a left environment for the next insertion.
    let roots = ["at", "tat", "a", "ta"];
    for order in ITERATIVE {
        let rule = rewrite_n("prW", order, &[], &["ncA"], (Some("ncT"), Some("ncK")));
        agree_rule(rule, &roots, 4);
        let rule = rewrite_n("prW", order, &[], &["ncT"], (Some("ncA"), None));
        agree_rule(rule, &roots, 4);
    }
}

#[test]
fn w6b_a_simultaneous_rule_with_a_self_opaquing_subrule_matches_hc() {
    // The rhs [-f1] is not unifiable with the environment class [+f1]: the loader marks the subrule self-opaquing.
    let roots = ["att", "attta", "tt", "atta", "ttt", "tata"];
    for env in [
        (Some("ncT"), None),
        (None, Some("ncT")),
        (Some("ncT"), Some("ncT")),
    ] {
        let rule = rewrite_n("prW", "simultaneous", &["ncT"], &["ncK"], env);
        let strata = [linear(vec![], &roots)];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        let x = with_rules(&base, &tak_classes(), std::slice::from_ref(&rule), &["prW"]);
        let grammar = pg_grammar::load(&x).unwrap();
        let self_opaquing = grammar.prules.iter().any(|p| match p {
            PhonRuleDef::Rewrite(r) => r.subrules.iter().any(|s| s.self_opaquing),
            _ => false,
        });
        assert!(
            self_opaquing,
            "{env:?}: the loader did not mark the subrule self-opaquing"
        );
        let analysed = agree_rule(rule, &roots, 5);
        assert!(analysed >= 2, "{env:?}: {analysed}");
    }
}

#[test]
fn w6b_self_opaquing_peers_are_refused_by_overlap_only() {
    // Two subrules: the pairwise overlap check decides, never the self-opaquing flag.
    let node = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let sub = |out: &str, left: &str| {
        format!(
            "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>\
<Environment><LeftEnvironment>{}</LeftEnvironment></Environment></PhonologicalSubrule>",
            node(out),
            template(&node(left))
        )
    };
    let rule = format!(
        "<PhonologicalRule id=\"prW\" multipleApplicationOrder=\"simultaneous\"><Name>prW</Name>\
<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{}{}</PhonologicalSubrules></PhonologicalRule>",
        node("ncT"),
        sub("ncK", "ncT"),
        sub("ncA", "ncK")
    );
    let strata = [linear(vec![], &["att", "atk", "ttk", "tt", "tkt"])];
    let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
    let x = with_rules(&base, &tak_classes(), &[rule], &["prW"]);
    let grammar = pg_grammar::load(&x).unwrap();
    let refusals = check_all(&grammar, false);
    if refusals.is_empty() {
        agree_everywhere(&x, 4);
    } else {
        let text = refusals[0].text();
        assert!(text.contains("subrules 0 and 1"), "{text}");
        assert!(!text.contains("self_opaquing with no peer"), "{text}");
    }
}

// ---- W6b review witnesses ----

fn w6b_classes() -> Vec<String> {
    let mut v: Vec<String> = tak_classes().to_vec();
    v.push(seg_class("ncTK", &[1, 2]));
    v.push(seg_class("ncAT", &[0, 1]));
    v.push(
        "<FeatureNaturalClass id=\"ncC\"><Name>ncC</Name><FeatureValue feature=\"f0\" symbolValues=\"f0M\" /></FeatureNaturalClass>"
            .to_owned(),
    );
    v
}

fn w6b_agree(
    rules: &[String],
    ids: &[&str],
    roots: &[&'static str],
    boundary: Option<&str>,
    len: usize,
) -> usize {
    let strata = [linear(vec![], roots)];
    let base = xml(&[&["a"], &["t"], &["k"]], boundary, &strata);
    let x = with_rules(&base, &w6b_classes(), rules, ids);
    let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
    let refusals = check_all(&grammar, false);
    assert!(
        refusals.is_empty(),
        "refused: {:?}",
        refusals.iter().map(|r| r.text()).collect::<Vec<_>>()
    );
    agree_everywhere(&x, len)
}

const W6B_ENVS: [(Option<&str>, Option<&str>); 3] =
    [(None, None), (Some("ncA"), None), (None, Some("ncT"))];

/// a multi-member focus class in either slot of an iterative two-token rule.
#[test]
fn w6b_multi_member_focus_class_matches_hc() {
    let roots = ["kat", "tka", "kakat", "taka", "akta", "atka", "kta"];
    for order in ITERATIVE {
        for env in W6B_ENVS {
            for (focus, out) in [
                (&["ncTK", "ncA"][..], &[][..]),
                (&["ncA", "ncTK"][..], &[][..]),
                (&["ncC", "ncA"][..], &[][..]),
                (&["ncTK", "ncA"][..], &["ncK", "ncA"][..]),
                (&["ncTK", "ncA"][..], &["ncT"][..]),
            ] {
                let rule = rewrite_n("prW", order, focus, out, env);
                let analysed = w6b_agree(&[rule], &["prW"], &roots, None, 5);
                assert!(
                    analysed >= 2,
                    "{order} {env:?} {focus:?}->{out:?}: {analysed}"
                );
            }
        }
    }
}

/// an iterative epenthesis whose replacement has more than one row.
#[test]
fn w6b_multi_row_iterative_insertion_matches_hc() {
    let roots = ["at", "ata", "ta", "atat"];
    let mut total = 0;
    for order in ITERATIVE {
        for env in [
            (Some("ncA"), None),
            (None, Some("ncT")),
            (Some("ncA"), Some("ncT")),
        ] {
            let rule = rewrite_n("prW", order, &[], &["ncT", "ncK"], env);
            let analysed = w6b_agree(&[rule], &["prW"], &roots, None, 6);
            println!("W6B m5 {order} {env:?}: {analysed}");
            total += analysed;
        }
    }
    assert!(total >= 2, "{total}");
}

/// two subrules inserting different segments.
#[test]
fn w6b_two_insertion_subrules_match_hc() {
    let node = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let sub = |out: &str, left: &str| {
        format!(
            "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>\
<Environment><LeftEnvironment>{}</LeftEnvironment></Environment></PhonologicalSubrule>",
            node(out),
            template(&node(left))
        )
    };
    let roots = ["a", "at", "ta", "aa"];
    let mut total = 0;
    for order in ITERATIVE {
        let rule = format!(
            "<PhonologicalRule id=\"prW\" multipleApplicationOrder=\"{order}\"><Name>prW</Name><PhoneticInput />\
<PhonologicalSubrules>{}{}</PhonologicalSubrules></PhonologicalRule>",
            sub("ncT", "ncK"),
            sub("ncK", "ncA")
        );
        let analysed = w6b_agree(&[rule], &["prW"], &roots, None, 5);
        println!("W6B m5b {order}: {analysed}");
        total += analysed;
    }
    assert!(total >= 1, "{total}");
}

/// multi-token deletion feeding/fed by epenthesis, both orders of the two rules.
#[test]
fn w6b_deletion_and_epenthesis_interact_matches_hc() {
    let roots = ["tat", "kat", "taka", "atk", "tkat"];
    for order in ITERATIVE {
        let del = rewrite_n("prD", order, &["ncTK", "ncA"], &[], (None, None));
        let ins = rewrite_n("prE", order, &[], &["ncA"], (Some("ncT"), Some("ncK")));
        let a = w6b_agree(
            &[del.clone(), ins.clone()],
            &["prD", "prE"],
            &roots,
            None,
            5,
        );
        let b = w6b_agree(&[ins, del], &["prE", "prD"], &roots, None, 5);
        assert!(a + b >= 2, "{order}: {a} {b}");
    }
}

/// a boundary between focus tokens, and an expansion of a two-token focus.
#[test]
fn w6b_boundaries_and_expansion_match_hc() {
    let roots = ["t+at", "ka+t", "ta+k", "tak", "t+ak"];
    for order in ITERATIVE {
        for (focus, out) in [
            (&["ncTK", "ncA"][..], &[][..]),
            (&["ncT", "ncA"][..], &["ncK", "ncK", "ncA"][..]),
        ] {
            let rule = rewrite_n("prW", order, focus, out, (None, None));
            let n = w6b_agree(&[rule], &["prW"], &roots, Some("+"), 5);
            assert!(n >= 1, "{order} {focus:?}: {n}");
        }
        let ins = rewrite_n("prE", order, &[], &["ncK"], (Some("ncT"), None));
        let n = w6b_agree(&[ins], &["prE"], &roots, Some("+"), 5);
        println!("W6B bnd ins {order}: {n}");
    }
}

/// a self-opaquing simultaneous epenthesis and a self-opaquing feature subrule after an iterative rule.
#[test]
fn w6b_self_opaquing_epenthesis_and_chain_match_hc() {
    let roots = ["at", "tat", "atta", "tta", "kt"];
    for env in [
        (Some("ncT"), None),
        (None, Some("ncT")),
        (Some("ncA"), Some("ncT")),
    ] {
        let ins = rewrite_n("prS", "simultaneous", &[], &["ncT"], env);
        let n = w6b_agree(&[ins], &["prS"], &roots, None, 5);
        assert!(n >= 1, "{env:?}: {n}");
    }
    // An iterative rule feeds the self-opaquing simultaneous one.
    let del = rewrite_n(
        "prD",
        "leftToRightIterative",
        &["ncK", "ncA"],
        &[],
        (None, None),
    );
    let opq = rewrite_n(
        "prS",
        "simultaneous",
        &["ncT"],
        &["ncK"],
        (Some("ncT"), None),
    );
    let n = w6b_agree(
        &[del, opq],
        &["prD", "prS"],
        &["tkat", "ttt", "tkatt"],
        None,
        5,
    );
    assert!(n >= 1, "chain: {n}");
}

// Simultaneous deletion keeps its environments; an iterative deletion's are widened away.

/// One rule over the focus class `focus`; each subrule is `(output class or none, left, right)`.
fn rewrite_subs(
    id: &str,
    order: &str,
    focus: &str,
    subs: &[(Option<&str>, Option<&str>, Option<&str>)],
) -> String {
    let node = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let side = |tag: &str, c: Option<&str>| {
        c.map(|c| format!("<{tag}>{}</{tag}>", template(&node(c))))
            .unwrap_or_default()
    };
    let subrules: String = subs
        .iter()
        .map(|(out, l, r)| {
            let env = match (l, r) {
                (None, None) => String::new(),
                _ => format!(
                    "<Environment>{}{}</Environment>",
                    side("LeftEnvironment", *l),
                    side("RightEnvironment", *r)
                ),
            };
            format!(
                "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>{env}</PhonologicalSubrule>",
                out.map(node).unwrap_or_default()
            )
        })
        .collect();
    format!(
        "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{order}\"><Name>{id}</Name>\
<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>",
        node(focus)
    )
}

/// How many of `probe` HC parses (and the cascade agrees on), so a test cannot pass vacuously.
fn probe_parses(rules: &[String], ids: &[&str], roots: &[&'static str], probe: &[&str]) -> usize {
    let strata = [linear(vec![], roots)];
    let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
    agree(&with_rules(&base, &w6b_classes(), rules, ids), probe)
}

/// Total states over the layers the grammar's cascade builds.
fn cascade_states(rules: &[String], ids: &[&str], boundary: Option<&str>) -> usize {
    let strata = [linear(vec![], &["atta", "tka"])];
    let base = xml(&[&["a"], &["t"], &["k"]], boundary, &strata);
    let x = with_rules(&base, &w6b_classes(), rules, ids);
    let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(&grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    layers.layers.iter().map(|l| l.state_count()).sum()
}

/// A simultaneous rule with two deletion subrules on disjoint environments, each holding on the unchanged input.
#[test]
fn simul_del_a_simultaneous_rule_with_two_deletion_subrules_matches_hc() {
    let roots = [
        "tt", "att", "tta", "atta", "ttt", "tkt", "tat", "kttk", "akt",
    ];
    for subs in [
        [(None, Some("ncA"), None), (None, Some("ncK"), None)],
        [(None, None, Some("ncA")), (None, None, Some("ncK"))],
    ] {
        let n = w6b_agree(
            &[rewrite_subs("prW", "simultaneous", "ncT", &subs)],
            &["prW"],
            &roots,
            None,
            5,
        );
        assert!(n >= 4, "{subs:?}: {n}");
    }
    let rule = rewrite_subs(
        "prW",
        "simultaneous",
        "ncT",
        &[(None, Some("ncA"), None), (None, Some("ncK"), None)],
    );
    assert_eq!(probe_parses(&[rule], &["prW"], &["att"], &["at"]), 1);
}

/// Every environment shape of one simultaneous deletion, and a deletion beside a substitution subrule.
#[test]
fn simul_del_a_simultaneous_deletion_with_each_environment_shape_matches_hc() {
    let roots = ["atta", "tat", "tkta", "ttk", "akat", "tt"];
    for env in [
        (Some("ncA"), None),
        (None, Some("ncA")),
        (Some("ncA"), Some("ncA")),
        (Some("ncK"), Some("ncT")),
    ] {
        let rule = rewrite_subs("prW", "simultaneous", "ncT", &[(None, env.0, env.1)]);
        let n = w6b_agree(&[rule], &["prW"], &roots, None, 5);
        assert!(n >= 1, "{env:?}: {n}");
    }
    let mixed = rewrite_subs(
        "prW",
        "simultaneous",
        "ncT",
        &[(None, Some("ncA"), None), (Some("ncK"), Some("ncK"), None)],
    );
    assert!(w6b_agree(std::slice::from_ref(&mixed), &["prW"], &roots, None, 5) >= 1);
    assert_eq!(probe_parses(&[mixed], &["prW"], &["atta"], &["ak"]), 0);
    let del = rewrite_subs("prW", "simultaneous", "ncT", &[(None, Some("ncA"), None)]);
    assert_eq!(probe_parses(&[del], &["prW"], &["atta"], &["ata"]), 1);
}

/// A boundary between the focus and its environment, and an edge-anchored environment.
#[test]
fn simul_del_a_simultaneous_deletion_across_a_boundary_matches_hc() {
    let roots = ["t+at", "ka+t", "ta+t", "tat", "t+ta", "at+t"];
    for env in [
        (Some("ncA"), None),
        (None, Some("ncA")),
        (Some("ncT"), Some("ncA")),
    ] {
        let rule = rewrite_subs("prW", "simultaneous", "ncT", &[(None, env.0, env.1)]);
        let n = w6b_agree(&[rule], &["prW"], &roots, Some("+"), 5);
        assert!(n >= 1, "{env:?}: {n}");
    }
}

/// An earlier rule's deletion or insertion builds or removes the environment of a later simultaneous deletion.
#[test]
fn simul_del_a_deletion_feeding_or_bleeding_a_simultaneous_deletions_environment_matches_hc() {
    let roots = ["tkat", "takt", "atkta", "ttkk", "kat", "tak"];
    for first in ["leftToRightIterative", "simultaneous"] {
        // `k` goes, so `t` meets `a`; the second rule deletes `t` after `a`.
        let feed = rewrite_n("prF", first, &["ncK"], &[], (None, None));
        let del = rewrite_subs("prW", "simultaneous", "ncT", &[(None, Some("ncA"), None)]);
        let a = w6b_agree(
            &[feed.clone(), del.clone()],
            &["prF", "prW"],
            &roots,
            None,
            5,
        );
        let b = w6b_agree(&[del, feed], &["prW", "prF"], &roots, None, 5);
        assert!(a + b >= 2, "{first}: {a} {b}");
        // `a` is inserted after `t`, bleeding the deletion `t -> 0 / _ k`.
        let ins = rewrite_n("prF", first, &[], &["ncA"], (Some("ncT"), Some("ncK")));
        let del = rewrite_subs("prW", "simultaneous", "ncT", &[(None, None, Some("ncK"))]);
        let c = w6b_agree(&[ins, del], &["prF", "prW"], &roots, None, 5);
        assert!(c >= 1, "{first} bleed: {c}");
    }
}

/// Iterative deletions stay environment-free; every shape of one is still contained.
#[test]
fn simul_del_an_iterative_deletion_is_unchanged_and_matches_hc() {
    let roots = ["atta", "attta", "tt", "ttt", "tata", "kttk"];
    for order in ITERATIVE {
        for env in [
            (Some("ncA"), None),
            (None, Some("ncT")),
            (Some("ncT"), Some("ncA")),
        ] {
            let rule = rewrite_subs("prW", order, "ncT", &[(None, env.0, env.1)]);
            let n = w6b_agree(&[rule], &["prW"], &roots, None, 5);
            assert!(n >= 1, "{order} {env:?}: {n}");
        }
    }
}

/// Single-token simultaneous and iterative deletions carry their environments; multi-token iterative deletions do not.
#[test]
fn deletion_net_carries_environment_for_simul_and_single_token_iterative() {
    let at = |order: &str, env: Option<&str>| {
        let rule = rewrite_subs("prW", order, "ncT", &[(None, env, None)]);
        cascade_states(&[rule], &["prW"], None)
    };
    assert!(at("simultaneous", Some("ncA")) > at("simultaneous", None));
    for order in ITERATIVE {
        assert!(at(order, Some("ncA")) > at(order, None), "{order}");
        let multi = |env: Option<&str>| {
            let rule = rewrite_n("prW", order, &["ncT", "ncK"], &[], (env, None));
            cascade_states(&[rule], &["prW"], None)
        };
        assert_eq!(multi(Some("ncA")), multi(None), "{order} multi-token");
    }
}

/// A deletion's environment node is one another subrule rewrites; HC reads it on the unchanged input.
#[test]
fn simul_del_deletion_env_read_on_a_node_another_subrule_changes() {
    let rule = rewrite_subs(
        "prW",
        "simultaneous",
        "ncT",
        &[(Some("ncK"), Some("ncA"), None), (None, Some("ncT"), None)],
    );
    let x = [rule];
    let n = w6b_agree(&x, &["prW"], &["att", "atta", "tt"], None, 5);
    assert!(n >= 1, "{n}");
    assert_eq!(probe_parses(&x, &["prW"], &["att"], &["ak"]), 1);
}

// A one-token simultaneous rule whose subrules overlap: HC reads every environment on the unchanged input.

/// Two substitution subrules on one focus whose environments both hold at a position: first match wins, in both orders.
#[test]
fn simul_overlap_two_substitution_subrules_with_overlapping_environments_match_hc() {
    let roots = [
        "atta", "att", "tta", "ata", "kta", "atk", "atat", "tat", "tt", "ttt", "akta",
    ];
    let a = (Some("ncK"), Some("ncA"), None);
    let b = (Some("ncA"), None, Some("ncA"));
    for subs in [[a, b], [b, a]] {
        let rule = rewrite_subs("prW", "simultaneous", "ncT", &subs);
        let grammar = pg_grammar::load(&with_rules(
            &xml(&[&["a"], &["t"], &["k"]], None, &[linear(vec![], &roots)]),
            &w6b_classes(),
            std::slice::from_ref(&rule),
            &["prW"],
        ))
        .unwrap();
        assert!(check_all(&grammar, false).is_empty(), "{subs:?} is refused");
        let n = w6b_agree(&[rule], &["prW"], &roots, None, 5);
        assert!(n >= 4, "{subs:?}: {n}");
    }
}

/// The same overlap on deletion subrules, on a deletion beside a substitution, and with a right-anchored-style empty side.
#[test]
fn simul_overlap_deletion_subrules_with_overlapping_environments_match_hc() {
    let roots = ["atta", "tat", "ata", "tt", "attat", "kta", "atk", "akat"];
    for subs in [
        [(None, Some("ncA"), None), (None, None, Some("ncA"))],
        [(None, None, Some("ncA")), (Some("ncK"), Some("ncA"), None)],
        [(Some("ncK"), Some("ncA"), None), (None, None, None)],
    ] {
        let rule = rewrite_subs("prW", "simultaneous", "ncT", &subs);
        let n = w6b_agree(&[rule], &["prW"], &roots, None, 5);
        assert!(n >= 4, "{subs:?}: {n}");
    }
}

/// Overlapping subrules across a boundary, and after an iterative rule that builds their environment.
#[test]
fn simul_overlap_across_a_boundary_and_after_an_iterative_rule_match_hc() {
    let roots = ["t+at", "ka+t", "ta+t", "tat", "t+ta", "at+t", "atta"];
    let subs = [
        (Some("ncK"), Some("ncA"), None),
        (Some("ncA"), None, Some("ncA")),
    ];
    let rule = rewrite_subs("prW", "simultaneous", "ncT", &subs);
    let n = w6b_agree(&[rule], &["prW"], &roots, Some("+"), 5);
    assert!(n >= 3, "{n}");
    let feed = rewrite_subs(
        "prF",
        "leftToRightIterative",
        "ncK",
        &[(Some("ncA"), None, Some("ncT"))],
    );
    let rule = rewrite_subs("prW", "simultaneous", "ncT", &subs);
    let roots = ["atkta", "kta", "atta", "ktt", "tkt", "akat"];
    let n = w6b_agree(&[feed, rule], &["prF", "prW"], &roots, None, 5);
    assert!(n >= 3, "{n}");
}

/// One subrule of `xrule`: output class (empty deletes), environment classes, an anchored right side, an MPR gate.
#[derive(Clone, Copy)]
struct XSub {
    out: &'static str,
    left: Option<&'static str>,
    right: Option<&'static str>,
    anchored: bool,
    gated: bool,
}

const fn xs(out: &'static str, left: Option<&'static str>, right: Option<&'static str>) -> XSub {
    XSub {
        out,
        left,
        right,
        anchored: false,
        gated: false,
    }
}

/// A simultaneous rule with an optional focus class (none inserts) and any mix of subrule shapes.
fn xrule(focus: Option<&str>, subs: &[XSub]) -> String {
    let node = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let body: String = subs
        .iter()
        .map(|s| {
            let tpl = |c: &str, fin: bool| {
                let flag = if fin { " finalBoundaryCondition=\"true\"" } else { "" };
                format!(
                    "<PhoneticTemplate{flag}><PhoneticSequence>{}</PhoneticSequence></PhoneticTemplate>",
                    node(c)
                )
            };
            let left = s
                .left
                .map(|c| format!("<LeftEnvironment>{}</LeftEnvironment>", tpl(c, false)))
                .unwrap_or_default();
            let right = match (s.right, s.anchored) {
                (Some(c), a) => format!("<RightEnvironment>{}</RightEnvironment>", tpl(c, a)),
                (None, true) => "<RightEnvironment><PhoneticTemplate finalBoundaryCondition=\"true\"><PhoneticSequence /></PhoneticTemplate></RightEnvironment>".to_owned(),
                (None, false) => String::new(),
            };
            let env = if left.is_empty() && right.is_empty() {
                String::new()
            } else {
                format!("<Environment>{left}{right}</Environment>")
            };
            let gate = if s.gated { " requiredMPRFeatures=\"mprA\"" } else { "" };
            let out = if s.out.is_empty() { String::new() } else { node(s.out) };
            format!(
                "<PhonologicalSubrule{gate}><PhoneticOutput><PhoneticSequence>{out}</PhoneticSequence></PhoneticOutput>{env}</PhonologicalSubrule>"
            )
        })
        .collect();
    let input = focus.map_or_else(
        || "<PhoneticInput />".to_owned(),
        |c| {
            format!(
                "<PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput>",
                node(c)
            )
        },
    );
    format!(
        "<PhonologicalRule id=\"prW\" multipleApplicationOrder=\"simultaneous\"><Name>prW</Name>\
{input}<PhonologicalSubrules>{body}</PhonologicalSubrules></PhonologicalRule>"
    )
}

/// The rule admitted by the cascade and agreeing with HC on every word up to `len`; returns how many HC parses.
fn xagree(rule: String, roots: &[&'static str], len: usize) -> usize {
    let strata = [linear(vec![], roots)];
    let base = xml(&[&["a"], &["t"], &["k"]], None, &strata).replace(
        "</PhonologicalFeatureSystem>",
        "</PhonologicalFeatureSystem><MorphologicalPhonologicalRuleFeatures>\
<MorphologicalPhonologicalRuleFeature id=\"mprA\">A</MorphologicalPhonologicalRuleFeature>\
</MorphologicalPhonologicalRuleFeatures>",
    );
    let x = with_rules(&base, &w6b_classes(), &[rule], &["prW"]);
    let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
    let refusals = check_all(&grammar, false);
    assert!(
        refusals.is_empty(),
        "refused: {:?}",
        refusals.iter().map(|r| r.text()).collect::<Vec<_>>()
    );
    agree_everywhere(&x, len)
}

/// Two insertion subrules whose environments both hold at one gap: one insertion, the first match, in both orders.
#[test]
fn simul_overlap_two_insertion_subrules_at_one_gap_match_hc() {
    let roots = ["tt", "t", "ta", "at", "tat", "kt", "tk"];
    let a = xs("ncA", Some("ncT"), None);
    let b = xs("ncK", None, Some("ncT"));
    for subs in [[a, b], [b, a]] {
        let n = xagree(xrule(None, &subs), &roots, 5);
        assert!(n >= 4, "{n}");
    }
    let c = xs("ncK", None, None);
    for subs in [[a, c], [c, a]] {
        assert!(xagree(xrule(None, &subs), &roots, 5) >= 4);
    }
}

/// Design 6.3: both environments read the unchanged input, so `tt` gives `ak` and sequential composition would give `at`.
#[test]
fn simul_overlap_each_environment_reads_the_unchanged_input_not_the_previous_subrule() {
    let s1 = xs("ncA", None, Some("ncTK"));
    let s2 = xs("ncK", Some("ncTK"), None);
    for subs in [[s1, s2], [s2, s1]] {
        let n = xagree(xrule(Some("ncT"), &subs), &["tt", "ttt", "tk"], 4);
        assert!(n >= 1, "{n}");
        let strata = [linear(vec![], &["tt"])];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        let x = with_rules(
            &base,
            &w6b_classes(),
            &[xrule(Some("ncT"), &subs)],
            &["prW"],
        );
        // Sequential composition would give `at` and so analyse it; HC analyses neither word.
        agree(&x, &["ak", "at", "kt", "ka", "tt"]);
    }
}

/// Anchored right environments, the shape of CEB's rules, with deletion, substitution and insertion.
#[test]
fn simul_overlap_anchored_environments_match_hc() {
    let roots = ["att", "tat", "ta", "tt", "kat", "atta", "t"];
    let anch = |out, left| XSub {
        anchored: true,
        ..xs(out, left, None)
    };
    for subs in [
        [anch("", Some("ncA")), xs("ncK", None, Some("ncA"))],
        [xs("ncK", None, Some("ncA")), anch("ncA", Some("ncA"))],
        [anch("", None), anch("ncK", Some("ncA"))],
    ] {
        assert!(xagree(xrule(Some("ncT"), &subs), &roots, 5) >= 3);
    }
    let ins = [anch("ncA", Some("ncT")), xs("ncK", Some("ncT"), None)];
    assert!(xagree(xrule(None, &ins), &roots, 5) >= 3);
}

/// An MPR-gated subrule beside an ungated one: the gate is dropped in the net, never narrowing it.
#[test]
fn simul_overlap_a_gated_subrule_beside_an_ungated_one_matches_hc() {
    let roots = ["atta", "tat", "att", "tt"];
    let gated = XSub {
        gated: true,
        ..xs("ncK", Some("ncA"), None)
    };
    let free = xs("ncA", None, Some("ncA"));
    for subs in [[gated, free], [free, gated]] {
        assert!(xagree(xrule(Some("ncT"), &subs), &roots, 5) >= 3);
    }
}

#[test]
fn build_cascade_limits_the_foma_phase_to_the_named_budget() {
    let mut checked = 0;
    for seed in 0..40u64 {
        let generated = cascade_fuzz::gen::generate(&cascade_fuzz::gen::Plan::for_seed(seed));
        let grammar: &'static std::sync::Arc<Grammar> =
            Box::leak(Box::new(std::sync::Arc::new(hc::load(&generated).unwrap())));
        if !check_all(grammar, generated.supplied_roots).is_empty() || rewrite_count(grammar) == 0 {
            continue;
        }
        let mut meter = BuildMeter::default_limits();
        let (_, acct) = build_cascade(grammar, generated.supplied_roots, &mut meter)
            .unwrap_or_else(|e| panic!("seed {seed}: {}", e.text()));
        assert_eq!(
            acct.foma_budget,
            pg_foma::cascade_intersect::FOMA_BUILD_UNITS
        );
        checked += 1;
    }
    assert!(checked > 0, "no grammar with rewrite rules was built");
}

// A simultaneous multi-token focus whose sites cannot share a segment is a block rule; one that can stays refused.

const SIMULTANEOUS: &str = "simultaneous";

#[test]
fn simul_two_token_disjoint_focus_substitution_matches_hc() {
    let roots = ["taat", "tata", "ttaa", "tatata", "kta", "atak", "tat"];
    for env in ENVS {
        for out in [
            &["ncK", "ncA"][..],
            &["ncK"][..],
            &[][..],
            &["ncK", "ncK", "ncA"][..],
        ] {
            let rule = rewrite_n("prW", SIMULTANEOUS, &["ncT", "ncA"], out, env);
            let analysed = agree_rule(rule, &roots, 5);
            assert!(analysed >= 2, "{env:?} -> {out:?}: {analysed}");
        }
    }
}

#[test]
fn simul_multi_member_disjoint_focus_matches_hc() {
    let roots = ["kat", "tka", "kakat", "taka", "akta", "atka", "kta"];
    for env in W6B_ENVS {
        for (focus, out) in [
            (&["ncTK", "ncA"][..], &[][..]),
            (&["ncA", "ncTK"][..], &["ncK"][..]),
            (&["ncC", "ncA"][..], &["ncK", "ncA"][..]),
            (&["ncTK", "ncA"][..], &["ncT"][..]),
        ] {
            let rule = rewrite_n("prW", SIMULTANEOUS, focus, out, env);
            let analysed = w6b_agree(&[rule], &["prW"], &roots, None, 5);
            assert!(analysed >= 2, "{env:?} {focus:?}->{out:?}: {analysed}");
        }
    }
}

#[test]
fn simul_three_token_disjoint_focus_matches_hc() {
    let roots = ["tkatak", "tkatkat", "ttkaa", "tkatk", "tkakat"];
    for out in [&[][..], &["ncA"][..], &["ncK", "ncA", "ncT"][..]] {
        let rule = rewrite_n(
            "prW",
            SIMULTANEOUS,
            &["ncT", "ncK", "ncA"],
            out,
            (None, Some("ncT")),
        );
        let analysed = agree_rule(rule, &roots, 6);
        assert!(analysed >= 1, "{out:?}: {analysed}");
    }
}

#[test]
fn simul_two_token_focus_that_can_overlap_itself_is_refused_by_name() {
    for focus in [
        &["ncT", "ncT"][..],
        &["ncTK", "ncT"][..],
        &["ncT", "ncTK"][..],
        &["ncA", "ncA", "ncA"][..],
        &["ncT", "ncA", "ncT"][..],
    ] {
        let rule = rewrite_n("prW", SIMULTANEOUS, focus, &["ncK"], (None, None));
        let strata = [linear(vec![], &["tat", "taat"])];
        let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
        let x = with_rules(&base, &w6b_classes(), &[rule], &["prW"]);
        let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
        let texts: Vec<String> = check_all(&grammar, false)
            .iter()
            .map(|r| r.text())
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("overlapping simultaneous multi-token focus")),
            "{focus:?}: {texts:?}"
        );
    }
}

#[test]
fn simul_two_token_disjoint_focus_across_a_boundary_matches_hc() {
    let roots = ["t+at", "ka+t", "ta+t", "tat", "t+ta", "at+t", "atta"];
    let rule = rewrite_n(
        "prW",
        SIMULTANEOUS,
        &["ncT", "ncA"],
        &["ncK", "ncA"],
        (None, None),
    );
    let n = w6b_agree(&[rule], &["prW"], &roots, Some("+"), 5);
    assert!(n >= 3, "{n}");
}

// A segment that leaves a feature unset matches both values of it, so lane-disjoint pattern nodes can still share it.

fn feature_class(id: &str, values: &[(&str, &str)]) -> String {
    let values: String = values
        .iter()
        .map(|(f, v)| format!("<FeatureValue feature=\"{f}\" symbolValues=\"{f}{v}\" />"))
        .collect();
    format!("<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{values}</FeatureNaturalClass>")
}

/// The a/t/k grammar plus `n`, which authors only `f2` (so `f0` and `f1` are unset on it) or, when `full`, all four lanes.
fn partly_specified_grammar(
    rule: String,
    roots: &[&'static str],
    n_values: &str,
) -> (String, Grammar) {
    let strata = [linear(vec![], roots)];
    let base = xml(&[&["a"], &["t"], &["k"], &["x"]], None, &strata).replace(
        "<Representation>x</Representation></Representations>",
        "<Representation>n</Representation></Representations>",
    );
    let (head, tail) = base.split_once("<SegmentDefinition id=\"c3\">").unwrap();
    let (_, tail) = tail.split_once("</SegmentDefinition>").unwrap();
    let n = format!(
        "<SegmentDefinition id=\"c3\"><Representations><Representation>n</Representation></Representations>{n_values}</SegmentDefinition>"
    );
    let base = format!("{head}{n}{tail}");
    let mut classes = tak_classes().to_vec();
    classes.push(feature_class("ncFA", &[("f0", "P"), ("f1", "M")]));
    classes.push(feature_class("ncFT", &[("f0", "M"), ("f1", "P")]));
    let x = with_rules(&base, &classes, &[rule], &["prW"]);
    let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
    (x, grammar)
}

const N_UNSET: &str = "<FeatureValue feature=\"f2\" symbolValues=\"f2P\" />";
const N_FULL: &str = "<FeatureValue feature=\"f0\" symbolValues=\"f0M\" /><FeatureValue feature=\"f1\" symbolValues=\"f1M\" /><FeatureValue feature=\"f2\" symbolValues=\"f2M\" /><FeatureValue feature=\"f3\" symbolValues=\"f3P\" />";

#[test]
fn simul_focus_disjoint_on_lanes_a_partly_specified_segment_leaves_unset_is_refused() {
    // `n` matches both `[f0+ f1-]` and `[f0- f1+]`, so length-changing overlapping outputs stay refused while same-length outputs are admitted.
    for out in [&["ncK"][..], &["ncK", "ncK", "ncK"][..], &[][..]] {
        let rule = rewrite_n("prW", SIMULTANEOUS, &["ncFA", "ncFT"], out, (None, None));
        let (_, grammar) = partly_specified_grammar(rule, &["kantk", "kat", "kan", "knt"], N_UNSET);
        let texts: Vec<String> = check_all(&grammar, false)
            .iter()
            .map(|r| r.text())
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("overlapping simultaneous multi-token focus")),
            "{out:?}: {texts:?}"
        );
    }
    let rule = rewrite_n(
        "prW",
        SIMULTANEOUS,
        &["ncFA", "ncFT"],
        &["ncK", "ncK"],
        (None, None),
    );
    let (x, grammar) = partly_specified_grammar(rule, &["kantk", "kat", "kan", "knt"], N_UNSET);
    let refusals = check_all(&grammar, false);
    assert!(refusals.is_empty(), "{refusals:?}");
    let words = all_words(&["a", "t", "k", "n"], 5);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    assert!(agree(&x, &refs) >= 1);
}

#[test]
fn simul_focus_disjoint_on_lanes_with_every_segment_fully_specified_is_admitted_and_matches_hc() {
    for out in [&["ncK"][..], &["ncK", "ncK"][..], &[][..]] {
        let rule = rewrite_n("prW", SIMULTANEOUS, &["ncFA", "ncFT"], out, (None, None));
        let (x, grammar) = partly_specified_grammar(rule, &["kantk", "kat", "kan", "knt"], N_FULL);
        let refusals = check_all(&grammar, false);
        assert!(
            refusals.is_empty(),
            "{out:?}: {:?}",
            refusals.iter().map(|r| r.text()).collect::<Vec<_>>()
        );
        let words = all_words(&["a", "t", "k", "n"], 5);
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        assert!(agree(&x, &refs) >= 1, "{out:?}");
    }
}

#[test]
fn simul_focus_disjoint_on_lanes_a_rule_created_segment_leaves_unset_is_refused() {
    // Every table segment is fully specified, but `prI` inserts `[f2+]`, which leaves `f0` and `f1` unset: length-changing overlapping outputs stay refused while same-length ones agree with HC.
    let strata = [linear(vec![], &["kat", "katk", "kaat"])];
    let base = xml(&[&["a"], &["t"], &["k"]], None, &strata);
    let mut classes = tak_classes().to_vec();
    classes.push(feature_class("ncFA", &[("f0", "P"), ("f1", "M")]));
    classes.push(feature_class("ncFT", &[("f0", "M"), ("f1", "P")]));
    classes.push(feature_class("ncFK", &[("f2", "P")]));
    let ins = rewrite_n(
        "prI",
        SIMULTANEOUS,
        &[],
        &["ncFK"],
        (Some("ncA"), Some("ncT")),
    );
    for out in [&[][..], &["ncK"][..]] {
        let rule = rewrite_n("prW", SIMULTANEOUS, &["ncFA", "ncFT"], out, (None, None));
        let x = with_rules(&base, &classes, &[ins.clone(), rule], &["prI", "prW"]);
        let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
        let texts: Vec<String> = check_all(&grammar, false)
            .iter()
            .map(|r| r.text())
            .collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("overlapping simultaneous multi-token focus")),
            "{out:?}: {texts:?}"
        );
    }
    let words = all_words(&["a", "t", "k"], 5);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    for out in [&["ncK", "ncK"][..], &["ncT", "ncA"][..]] {
        let rule = rewrite_n("prW", SIMULTANEOUS, &["ncFA", "ncFT"], out, (None, None));
        let x = with_rules(&base, &classes, &[ins.clone(), rule], &["prI", "prW"]);
        let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("{e}\n{x}"));
        let refusals = check_all(&grammar, false);
        assert!(refusals.is_empty(), "{out:?}: {refusals:?}");
        // None of `["kat", "katk", "kaat"]` spell to an attested 3-segment word after `prI + prW`; `agree` still checks all 363 words for parity.
        let _ = agree(&x, &refs);
    }
}

#[test]
fn simul_same_length_overlapping_focus_matches_hc_through_cascade_analyzer() {
    let geminate = rewrite_n(
        "prW",
        SIMULTANEOUS,
        &["ncT", "ncT"],
        &["ncK", "ncK"],
        (None, None),
    );
    let roots = ["t", "tt", "ttt", "tttt", "ta", "at", "tat"];
    assert!(
        w6b_agree(&[geminate], &["prW"], &roots, None, 5) >= 4,
        "geminate devoicing should analyse roots via cascade"
    );
    // Boundary-separated roots and morpheme boundaries between focus sites stay sound.
    let bound_roots = ["t", "tt", "ttt", "t+t", "t+t+t"];
    let gem_bound = rewrite_n(
        "prW",
        SIMULTANEOUS,
        &["ncT", "ncT"],
        &["ncK", "ncK"],
        (None, None),
    );
    assert!(
        w6b_agree(&[gem_bound], &["prW"], &bound_roots, Some("+"), 5) >= 2,
        "boundary-bearing geminate rule should agree with HC"
    );
    // Chained multi-subrule overlap where subrule 0 moves a segment outside `ncT` before subrule 1 fires.
    let sc = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let chain = format!(
        "<PhonologicalRule id=\"prChain\" multipleApplicationOrder=\"simultaneous\"><Name>prChain</Name>\
         <PhoneticInput><PhoneticSequence>{}{}</PhoneticSequence></PhoneticInput>\
         <PhonologicalSubrules>\
           <PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}{}</PhoneticSequence></PhoneticOutput>\
             <Environment><LeftEnvironment>{}</LeftEnvironment></Environment></PhonologicalSubrule>\
           <PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}{}</PhoneticSequence></PhoneticOutput></PhonologicalSubrule>\
         </PhonologicalSubrules></PhonologicalRule>",
        sc("ncT"),
        sc("ncT"),
        sc("ncK"),
        sc("ncK"),
        template(&sc("ncA")),
        sc("ncA"),
        sc("ncA"),
    );
    let chain_roots = ["att", "attt", "tt", "ttt", "tat"];
    assert!(
        w6b_agree(&[chain], &["prChain"], &chain_roots, None, 5) >= 3,
        "chained multi-subrule overlap should match HC"
    );
}

// ---- Single-token iterative deletion environments ----

fn screen_verdict(xml_str: &str, word: &str) -> bool {
    let grammar = pg_grammar::load(xml_str).unwrap_or_else(|e| panic!("{e}\n{xml_str}"));
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(&grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let reduced = layers.screen_layers(pg_cascade::layer::ReduceCaps::default());
    let mut screen =
        pg_cascade::screen::Screen::new(&reduced.refs(), pg_cascade::screen::ScreenCaps::default());
    let chars: Vec<u32> = word
        .chars()
        .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
        .collect();
    matches!(screen.screen(&chars), pg_cascade::screen::Screened::Yes)
}

fn iter_del_rule_xml(id: &str, order: &str, focus: &str, subs: &[(&[&str], &str, &str)]) -> String {
    let sc = |c: &str| format!("<SimpleContext naturalClass=\"{c}\" />");
    let subrules: String = subs
        .iter()
        .map(|(rhs, left_xml, right_xml)| {
            let rhs_xml: String = rhs.iter().map(|c| sc(c)).collect();
            let env = match (left_xml.is_empty(), right_xml.is_empty()) {
                (true, true) => String::new(),
                _ => {
                    let l = if left_xml.is_empty() {
                        String::new()
                    } else {
                        format!("<LeftEnvironment>{left_xml}</LeftEnvironment>")
                    };
                    let r = if right_xml.is_empty() {
                        String::new()
                    } else {
                        format!("<RightEnvironment>{right_xml}</RightEnvironment>")
                    };
                    format!("<Environment>{l}{r}</Environment>")
                }
            };
            format!(
                "<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{rhs_xml}</PhoneticSequence></PhoneticOutput>{env}</PhonologicalSubrule>"
            )
        })
        .collect();
    format!(
        "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{order}\"><Name>{id}</Name>\
         <PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput>\
         <PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>",
        sc(focus)
    )
}

fn tpl_seq(items: &[&str]) -> String {
    tpl_seq_anchored(items, false, false)
}

fn tpl_seq_anchored(items: &[&str], initial: bool, fin: bool) -> String {
    let mut flags = String::new();
    if initial {
        flags.push_str(" initialBoundaryCondition=\"true\"");
    }
    if fin {
        flags.push_str(" finalBoundaryCondition=\"true\"");
    }
    let body: String = items.iter().copied().collect();
    format!(
        "<PhoneticTemplate{flags}><PhoneticSequence>{body}</PhoneticSequence></PhoneticTemplate>"
    )
}

fn sc_xml(nc: &str) -> String {
    format!("<SimpleContext naturalClass=\"{nc}\" />")
}

fn quant_xml(nc: &str, min: u32, max: Option<u32>) -> String {
    let max_v = max.map_or("-1".to_owned(), |m| m.to_string());
    format!(
        "<OptionalSegmentSequence min=\"{min}\" max=\"{max_v}\">{}</OptionalSegmentSequence>",
        sc_xml(nc)
    )
}

fn bnd_marker_xml(id: &str) -> String {
    format!("<BoundaryMarker boundary=\"{id}\" />")
}

/// Multi-subrule, multi-segment, self-feeding, and mixed iterative deletions match HC in both directions.
#[test]
fn iter_del_multi_subrule_feeding_and_mixed_match_hc() {
    let roots = [
        "att", "attt", "ttta", "atta", "atka", "ktka", "akat", "tat", "tkta", "akk", "takt",
    ];
    let a = sc_xml("ncA");
    let t = sc_xml("ncT");
    let k = sc_xml("ncK");
    let tk = sc_xml("ncTK");
    for order in ITERATIVE {
        // Multi-subrule feeding chain: `t` deletes after `a` or before `t`.
        let feed_two = iter_del_rule_xml(
            "prW",
            order,
            "ncT",
            &[(&[], &tpl_seq(&[&a]), ""), (&[], "", &tpl_seq(&[&t]))],
        );
        assert!(w6b_agree(&[feed_two], &["prW"], &roots, None, 5) >= 3);

        // Multi-segment left and right environments (`a k _ k a`, `a _ t`, `a _ k`).
        let multi_seg = iter_del_rule_xml(
            "prW",
            order,
            "ncT",
            &[
                (&[], &tpl_seq(&[&a, &k]), &tpl_seq(&[&k, &a])),
                (&[], &tpl_seq(&[&a]), &tpl_seq(&[&t])),
                (&[], &tpl_seq(&[&a]), &tpl_seq(&[&k])),
            ],
        );
        assert!(
            w6b_agree(
                &[multi_seg],
                &["prW"],
                &["aktka", "att", "atk", "ktk", "katt"],
                None,
                5
            ) >= 2
        );

        // Deletion class `ncTK` feeding itself across adjacent deletable segments.
        let self_feed = iter_del_rule_xml(
            "prW",
            order,
            "ncTK",
            &[
                (&[], &tpl_seq(&[&a]), &tpl_seq(&[&tk])),
                (&[], &tpl_seq(&[&tk]), &tpl_seq(&[&a])),
            ],
        );
        assert!(
            w6b_agree(
                &[self_feed],
                &["prW"],
                &["atkat", "attka", "tka", "atk", "ktak"],
                None,
                5
            ) >= 2
        );

        // Mixed deletion + substitution + expansion in one iterative rule.
        let mixed = iter_del_rule_xml(
            "prW",
            order,
            "ncT",
            &[
                (&[], &tpl_seq(&[&a]), &tpl_seq(&[&k])),
                (&["ncK"], &tpl_seq(&[&k]), ""),
                (&["ncK", "ncA"], "", &tpl_seq(&[&a])),
            ],
        );
        assert!(
            w6b_agree(
                &[mixed],
                &["prW"],
                &["atk", "kt", "ta", "atka", "ktat", "atkt"],
                None,
                5
            ) >= 2
        );
    }

    // On `atkt`, deleting `t1` leaves `akt` where `t2` follows `k`, so both `ak` and `k` violate `a _`.
    let rule = iter_del_rule_xml(
        "prW",
        "leftToRightIterative",
        "ncT",
        &[(&[], &tpl_seq(&[&a]), "")],
    );
    let base = xml(
        &[&["a"], &["t"], &["k"]],
        None,
        &[linear(vec![], &["atkt", "kt"])],
    );
    let x = with_rules(&base, &w6b_classes(), &[rule], &["prW"]);
    assert!(screen_verdict(&x, "atkt"));
    assert!(screen_verdict(&x, "akt"));
    assert!(screen_verdict(&x, "kt"));
    assert!(
        !screen_verdict(&x, "ak"),
        "t2 after k violates left env a _"
    );
    assert!(!screen_verdict(&x, "k"), "t after k violates left env a _");
}

/// Anchors, boundaries (in roots and environments), quantifiers, and alpha variables match HC.
#[test]
fn iter_del_anchors_boundaries_quantifiers_and_alphas_match_hc() {
    let a = sc_xml("ncA");
    for order in ITERATIVE {
        // Word anchors (`# _`, `_ #`, `# _ #`).
        for (l, r, roots) in [
            (
                tpl_seq_anchored(&[], true, false),
                String::new(),
                vec!["tt", "tta", "att", "ta"],
            ),
            (
                String::new(),
                tpl_seq_anchored(&[], false, true),
                vec!["tt", "att", "tta", "at"],
            ),
            (
                tpl_seq_anchored(&[], true, false),
                tpl_seq_anchored(&[], false, true),
                vec!["t", "tt", "at", "ta"],
            ),
        ] {
            let rule = iter_del_rule_xml("prW", order, "ncT", &[(&[], &l, &r)]);
            assert!(
                w6b_agree(&[rule], &["prW"], &roots, None, 5) >= 1,
                "{order}"
            );
        }

        // Morpheme boundary in input roots AND literal boundary in environments.
        let bnd_roots = ["t+at", "ka+t", "ta+t", "a+t+a", "t+t+a", "at+k"];
        let across = iter_del_rule_xml("prW", order, "ncT", &[(&[], &tpl_seq(&[&a]), "")]);
        assert!(w6b_agree(&[across], &["prW"], &bnd_roots, Some("+"), 5) >= 1);

        let bnd_env = iter_del_rule_xml(
            "prW",
            order,
            "ncT",
            &[(&[], &tpl_seq(&[&a, &bnd_marker_xml("bnd")]), "")],
        );
        let base_bnd = xml(
            &[&["a"], &["t"], &["k"]],
            Some("+"),
            &[linear(vec![], &bnd_roots)],
        );
        let x_bnd = with_rules(&base_bnd, &w6b_classes(), &[bnd_env], &["prW"]);
        assert!(agree_everywhere(&x_bnd, 5) >= 1, "{order} bnd_env");

        // Quantifiers (`?`, `*`, `{1,2}`) inside left and right environments.
        let q_rule = iter_del_rule_xml(
            "prW",
            order,
            "ncT",
            &[
                (&[], &tpl_seq(&[&a, &quant_xml("ncK", 0, None)]), ""),
                (&[], "", &tpl_seq(&[&quant_xml("ncK", 1, Some(2)), &a])),
                (&[], &tpl_seq(&[&quant_xml("ncT", 0, Some(1)), &a]), ""),
            ],
        );
        assert!(
            w6b_agree(
                &[q_rule],
                &["prW"],
                &["akkt", "at", "tka", "tkka", "tkkka", "tata", "ktk"],
                None,
                5
            ) >= 2
        );
    }

    // Alpha variable shared between focus and left environment (`plus` and `minus`).
    let feat_segs = r#"<SegmentDefinition id="s_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /></SegmentDefinition>
<SegmentDefinition id="s_t"><Representations><Representation>t</Representation></Representations><FeatureValue feature="f0" symbolValues="f0M" /></SegmentDefinition>
<SegmentDefinition id="s_k"><Representations><Representation>k</Representation></Representations><FeatureValue feature="f0" symbolValues="f0N" /></SegmentDefinition>"#;
    for order in ITERATIVE {
        for polarity in ["plus", "minus"] {
            let alpha_xml = format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>IterDelAlpha</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem><SymbolicFeature id="f0"><Name>f0</Name><Symbols><Symbol id="f0M">M</Symbol><Symbol id="f0N">N</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>
<NaturalClasses><FeatureNaturalClass id="ncAll"><Name>All</Name></FeatureNaturalClass></NaturalClasses>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>{feat_segs}</SegmentDefinitions></CharacterDefinitionTable>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="prW" multipleApplicationOrder="{order}"><Name>r</Name>
<VariableFeatures><VariableFeature id="vf" name="alpha" phonologicalFeature="f0" /></VariableFeatures>
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncAll"><AlphaVariables><AlphaVariable variableFeature="vf" polarity="plus" /></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence /></PhoneticOutput>
<Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncAll"><AlphaVariables><AlphaVariable variableFeature="vf" polarity="{polarity}" /></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
</PhonologicalSubrule></PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" phonologicalRules="prW" morphologicalRuleOrder="unordered" morphologicalRules="" isActive="yes"><Name>Main</Name>
<LexicalEntries>
<LexicalEntry id="le0" partOfSpeech="posN"><Allomorphs><Allomorph id="al0"><PhoneticShape>at</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M0</MorphemeId><Gloss>at</Gloss></LexicalEntry>
<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="al1"><PhoneticShape>kt</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>kt</Gloss></LexicalEntry>
<LexicalEntry id="le2" partOfSpeech="posN"><Allomorphs><Allomorph id="al2"><PhoneticShape>akk</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M2</MorphemeId><Gloss>akk</Gloss></LexicalEntry>
<LexicalEntry id="le3" partOfSpeech="posN"><Allomorphs><Allomorph id="al3"><PhoneticShape>tta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M3</MorphemeId><Gloss>tta</Gloss></LexicalEntry>
</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
            );
            assert!(agree_everywhere(&alpha_xml, 4) >= 1, "{order} {polarity}");
        }
    }
}

/// Seeded differential fuzz of single-token iterative deletion screens against HC `synthesize`.
#[test]
fn iter_del_randomized_differential_against_hc() {
    const ROOT_POOL: &[&str] = &[
        "aa", "at", "ak", "ta", "tt", "tk", "ka", "kt", "kk", "aat", "ata", "att", "atk", "aka",
        "akt", "akk", "taa", "tat", "tak", "tta", "ttt", "ttk", "tka", "tkt", "tkk", "kaa", "kat",
        "kak", "kta", "ktt", "ktk", "kka", "kkt", "atkt", "taka", "katk", "attk", "tkta", "akta",
        "ktat",
    ];
    let mut rng = cascade_fuzz::rng::Rng::new(0x694_1de1_f00d_cafe);
    let classes = ["ncA", "ncT", "ncK", "ncTK", "ncAT", "ncC"];
    let mut total_rules = 0usize;
    let mut total_hc_applied = 0usize;
    let mut total_rejected_by_screen = 0usize;
    let mut strictly_tighter_rules = 0usize;

    let rand_env_atom = |rng: &mut cascade_fuzz::rng::Rng, classes: &[&str]| -> String {
        let nc = classes[rng.below(classes.len())];
        match rng.below(10) {
            0 => quant_xml(nc, 0, Some(1)),
            1 => quant_xml(nc, 0, None),
            2 => quant_xml(nc, 1, Some(2)),
            _ => sc_xml(nc),
        }
    };

    let rand_env = |rng: &mut cascade_fuzz::rng::Rng, initial: bool, classes: &[&str]| -> String {
        let kind = rng.below(6);
        if kind == 0 {
            return String::new();
        }
        let anchored = kind == 4;
        let len = if anchored {
            rng.below(2)
        } else {
            1 + rng.below(2)
        };
        let mut items: Vec<String> = Vec::with_capacity(len);
        for _ in 0..len {
            items.push(rand_env_atom(rng, classes));
        }
        if items.is_empty() && !anchored {
            return String::new();
        }
        let refs: Vec<&str> = items.iter().map(String::as_str).collect();
        tpl_seq_anchored(&refs, anchored && initial, anchored && !initial)
    };

    let alphabet = ['a', 't', 'k'];
    let words_no_bnd: Vec<String> = {
        let mut out = Vec::new();
        for len in 1..=4 {
            let total = alphabet.len().pow(len);
            for mut code in 0..total {
                let mut w = String::with_capacity(len as usize);
                for _ in 0..len {
                    w.push(alphabet[code % alphabet.len()]);
                    code /= alphabet.len();
                }
                out.push(w);
            }
        }
        out
    };

    let rules_to_run = if cascade_fuzz::fuzz_scale().is_full() {
        120
    } else {
        48
    };

    for seed in 0..rules_to_run {
        let order = ITERATIVE[seed % ITERATIVE.len()];
        let focus = classes[rng.below(classes.len())];
        let num_subs = 1 + rng.below(3);
        let mut subs_owned: Vec<(Vec<&str>, String, String)> = Vec::new();
        for si in 0..num_subs {
            // Ensure at least the first subrule is a deletion.
            let rhs: Vec<&str> = if si == 0 {
                vec![]
            } else {
                match rng.below(5) {
                    0 | 1 => vec![],
                    2 | 3 => vec![classes[rng.below(3)]],
                    _ => vec![classes[rng.below(3)], classes[rng.below(3)]],
                }
            };
            let mut l = rand_env(&mut rng, true, &classes);
            let mut r = rand_env(&mut rng, false, &classes);
            if si == 0 && l.is_empty() && r.is_empty() {
                l = tpl_seq(&[&sc_xml(classes[rng.below(3)])]);
            }
            if rng.below(5) == 0 {
                r = String::new();
            }
            subs_owned.push((rhs, l, r));
        }
        let subs_refs: Vec<(&[&str], &str, &str)> = subs_owned
            .iter()
            .map(|(rhs, l, r)| (rhs.as_slice(), l.as_str(), r.as_str()))
            .collect();
        let rule = iter_del_rule_xml("prW", order, focus, &subs_refs);

        let roots: Vec<&'static str> = (0..6)
            .map(|_| ROOT_POOL[rng.below(ROOT_POOL.len())])
            .collect();
        let base = xml(&[&["a"], &["t"], &["k"]], None, &[linear(vec![], &roots)]);
        let x = with_rules(&base, &w6b_classes(), &[rule], &["prW"]);
        let grammar = pg_grammar::load(&x).unwrap_or_else(|e| panic!("seed {seed}: {e}\n{x}"));

        // Build the new screen (environments kept) and a widened baseline (envs dropped).
        let mut meter = BuildMeter::default_limits();
        let (layers, _) =
            build_cascade(&grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
        let reduced = layers.screen_layers(pg_cascade::layer::ReduceCaps::default());
        let mut screen = pg_cascade::screen::Screen::new(
            &reduced.refs(),
            pg_cascade::screen::ScreenCaps::default(),
        );
        let widens_rule = {
            let mut g_wide = pg_grammar::load(&x).expect("reload widens_rule");
            if let PhonRuleDef::Rewrite(r) = &mut g_wide.prules[0] {
                for s in &mut r.subrules {
                    if s.rhs.nodes.is_empty() {
                        s.left_env = None;
                        s.right_env = None;
                    }
                }
            }
            g_wide
        };
        let mut wide_meter = BuildMeter::default_limits();
        let (wide_layers, _) = build_cascade(&widens_rule, false, &mut wide_meter)
            .unwrap_or_else(|e| panic!("{}", e.text()));
        let wide_reduced = wide_layers.screen_layers(pg_cascade::layer::ReduceCaps::default());
        let mut wide_screen = pg_cascade::screen::Screen::new(
            &wide_reduced.refs(),
            pg_cascade::screen::ScreenCaps::default(),
        );

        let PhonRuleDef::Rewrite(pr) = &grammar.prules[0] else {
            panic!("expected rewrite rule");
        };
        let table = &grammar.char_tables[0];
        let feats = grammar.phon_features.len();
        let wide = feats + 1;
        let mut rule_tighter = false;
        for root in &roots {
            let mut b = pg_shape::ShapeBuilder::with_features(wide as u32);
            for ch in root.chars() {
                let id = table
                    .lookup_nfd(&ch.to_string())
                    .expect("root char in table");
                let mut lanes = table.get(id).feature_lanes().to_vec();
                lanes.resize(wide, 15);
                b.push_segment_with_lanes(id.0, &lanes);
            }
            let shape = b.finish();
            let outs = pg_rules::rewrite::synthesis::synthesize(&grammar, pr, &shape);
            let applied = !outs.is_empty();
            if applied {
                total_hc_applied += 1;
            }
            let targets: Vec<Vec<String>> = if outs.is_empty() {
                vec![vec![(*root).to_owned()]]
            } else {
                outs.iter()
                    .map(|s| {
                        let mut acc = vec![String::new()];
                        for (j, _, cd, _) in s.interior() {
                            let chars: Vec<String> = if cd != pg_shape::NO_CHAR_DEF {
                                vec![table
                                    .get(pg_grammar::chardef::CharDefId(cd))
                                    .representations_nfd()[0]
                                    .clone()]
                            } else {
                                let node_lanes = s.node_lanes(j);
                                table
                                    .iter()
                                    .filter(|(_, def)| {
                                        def.feature_lanes()
                                            .iter()
                                            .zip(node_lanes.iter())
                                            .take(feats)
                                            .all(|(a, b)| *a == 0 || *b == 0 || a & b != 0)
                                    })
                                    .map(|(_, def)| def.representations_nfd()[0].clone())
                                    .collect()
                            };
                            let mut next = Vec::new();
                            for prefix in &acc {
                                for c in &chars {
                                    next.push(format!("{prefix}{c}"));
                                }
                            }
                            acc = next;
                        }
                        acc
                    })
                    .collect()
            };
            for out_words in targets {
                let accepted = out_words.iter().any(|out_word| {
                    let ids: Vec<u32> = out_word
                        .chars()
                        .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
                        .collect();
                    matches!(screen.screen(&ids), pg_cascade::screen::Screened::Yes)
                });
                assert!(
                    accepted,
                    "seed {seed} ({order}): false negative for root {root:?} -> {out_words:?} (applied={applied})\n{x}"
                );
            }
        }
        for word in &words_no_bnd {
            let ids: Vec<u32> = word
                .chars()
                .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
                .collect();
            let new_yes = matches!(screen.screen(&ids), pg_cascade::screen::Screened::Yes);
            if !new_yes {
                total_rejected_by_screen += 1;
                let wide_ids: Vec<u32> = word
                    .chars()
                    .map(|c| *wide_layers.char_ids.get(&c).expect("char in alphabet"))
                    .collect();
                if matches!(
                    wide_screen.screen(&wide_ids),
                    pg_cascade::screen::Screened::Yes
                ) {
                    rule_tighter = true;
                }
            }
        }
        if rule_tighter {
            strictly_tighter_rules += 1;
        }
        total_rules += 1;
    }

    println!(
        "ITER_DEL_FUZZ rules={total_rules} hc_applied={total_hc_applied} rejected={total_rejected_by_screen} strictly_tighter={strictly_tighter_rules}"
    );
    assert!(total_hc_applied > 0, "fuzz must exercise HC applications");
    assert!(
        strictly_tighter_rules > 0,
        "keeping iterative deletion environments must strictly reject words unconstrained widening accepted"
    );
}
