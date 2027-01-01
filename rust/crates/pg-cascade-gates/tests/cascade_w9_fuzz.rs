//! W9: interior rules in both schedules, the cascade analyzer against plain HC over generated grammars.

mod cascade_fuzz;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use cascade_fuzz::features::Feature;
use cascade_fuzz::gate::{run, Admission, Candidate, GateConfig, Report};
use cascade_fuzz::gen::Generated;
use cascade_fuzz::hc::{self, Outcome, ReadoutMode, Status};
use cascade_fuzz::parts::{self, Floors};
use pg_cascade::BuildMeter;
use pg_foma::cascade_analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_foma::cascade_intersect::{build_cascade, check_all, Accounting};
use pg_foma::differential::multiset;
use pg_foma::pin_confirm::{confirm_pin_groups, PinGroup};
use pg_grammar::model::{Grammar, LexEntryId, MRuleId};
use pg_parse::Morpher;

const NAMED: [&str; 10] = [
    "families with a blockable rule",
    "supplied roots",
    "several character tables",
    "stem-editing compounding",
    "metathesis with a middle node",
    "overlapping simultaneous multi-token focus",
    "class Modify without feature lanes",
    "unbounded truncation",
    "root natural-class node",
    "reordered unbounded parts",
];

/// Grammars built whose interior rules read a closure row beyond the table.
static PRIVATE_ROW_GRAMMARS: AtomicUsize = AtomicUsize::new(0);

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
                Ok((layers, accounting)) => {
                    if accounting.private_member_sets > 0 {
                        PRIVATE_ROW_GRAMMARS.fetch_add(1, Ordering::Relaxed);
                    }
                    (
                        Admission::Admitted,
                        Some(CascadeAnalyzer::new(layers)),
                        Some(accounting),
                    )
                }
                Err(e) => return Err(e.text()),
            }
        } else {
            let texts: Vec<String> = refusals.iter().map(|r| r.text()).collect();
            let text = texts.join(" | ");
            // W6 counts this refusal as undecided when no refusal was planned, and so does W9 (#753): the generator may draw a simultaneous multi-token substitution beside a planned-refusal-free grammar, and the backend refuses it by name on purpose.
            let unplanned_overlap = is_unplanned_overlap_only(generated.refusal.is_some(), &texts);
            if unplanned_overlap {
                (Admission::NotModelled(text), None, None)
            } else if NAMED.iter().any(|n| text.contains(n)) {
                (Admission::Refused(text), None, None)
            } else {
                if generated.features.iter().all(|f| W9_FEATURES.contains(f)) {
                    return Err(format!(
                        "not modelled ({text}) but every feature is in the W9 set: {:?}",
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

/// Whether every refusal of a grammar with no planned refusal is the overlapping-focus one; a second named construct keeps it Refused.
fn is_unplanned_overlap_only(refusal_planned: bool, texts: &[String]) -> bool {
    !refusal_planned
        && !texts.is_empty()
        && texts
            .iter()
            .all(|t| t.contains("overlapping simultaneous multi-token focus"))
}

#[test]
fn an_overlap_refusal_beside_another_named_construct_stays_refused() {
    let overlap = "not modelled: overlapping simultaneous multi-token focus: rule pr1".to_string();
    let other = "supplied roots: the grammar names them".to_string();
    assert!(is_unplanned_overlap_only(
        false,
        std::slice::from_ref(&overlap)
    ));
    assert!(is_unplanned_overlap_only(
        false,
        &[overlap.clone(), overlap.clone()]
    ));
    assert!(!is_unplanned_overlap_only(false, &[overlap.clone(), other]));
    assert!(!is_unplanned_overlap_only(true, &[overlap]));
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

/// The switches W5 and W9 build; each must be exercised by grammars and by words HC applied it on.
const W9_FEATURES: [Feature; 17] = [
    Feature::Infix,
    Feature::BoundedTruncation,
    Feature::Reordering,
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
    Feature::PhonologyInSeveralStrata,
];

/// What the whole W9 sweep must show; checked over every part together by `rust/tools/fuzz-part-floors.py`, because no one part sees the whole sweep.
fn floors() -> Floors {
    Floors {
        sweep: true,
        features: W9_FEATURES
            .iter()
            // Phonology applies to no word through a rule tag the report counts.
            .map(|&f| {
                (
                    f,
                    2,
                    if f == Feature::PhonologyInSeveralStrata {
                        0
                    } else {
                        3
                    },
                )
            })
            .collect(),
        private_rows_min: Some(1),
        ..Floors::default()
    }
}

/// One part of the W9 sweep: the seeds of the window in `lo..hi` (of the nominal `0..250`), which must agree with plain HC. The parts tile the window, so together they run what one test over the whole window ran.
fn run_w9_part(lo: u64, hi: u64) {
    let whole = GateConfig::from_env_scaled();
    let mut cfg = parts::part_config(&whole, lo, hi);
    cfg.min_inbound_grammars_per_feature = 0;
    cfg.min_applied_words_per_feature = 0;
    let report = run(&cfg, CascadeCandidate::build);
    assert_green(&report);
    parts::emit(
        "w9",
        (lo, hi),
        &whole,
        &report,
        &floors(),
        Some(PRIVATE_ROW_GRAMMARS.load(Ordering::Relaxed)),
        &[],
    );
}

parts::fuzz_part_tests! {
    run_w9_part, parts::FUZZ_PARTS, "seeds";
    the_cascade_agrees_with_plain_hc_on_the_w9_feature_set_seeds_000_066: 0..67;
    the_cascade_agrees_with_plain_hc_on_the_w9_feature_set_seeds_067_084: 67..85;
    the_cascade_agrees_with_plain_hc_on_the_w9_feature_set_seeds_085_135: 85..136;
    the_cascade_agrees_with_plain_hc_on_the_w9_feature_set_seeds_136_204: 136..205;
    the_cascade_agrees_with_plain_hc_on_the_w9_feature_set_seeds_205_249: 205..250;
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

/// The nightly sweeps (#753) found seeds whose grammar draws a simultaneous multi-token rule with no refusal planned. Its sites cannot overlap, so the cascade now admits it: no such seed is refused by name, and the named ones build. The speller alphabet's marks and hyphen author no feature, so the screen counts them as able to satisfy both nodes of a consonant-then-vowel focus (HC never matches a featureless segment to a feature class, so this is over-conservative): those seeds may be refused for overlap and answer `undecided`, which ADR 0017 allows.
#[test]
fn an_unplanned_disjoint_simultaneous_multi_token_focus_is_admitted() {
    let mut admitted = 0;
    let named = [370418u64, 372898, 370038, 371731];
    for seed in named.into_iter().chain(0..600) {
        let plan = cascade_fuzz::gen::Plan::for_seed(seed);
        let unset_segments = matches!(plan.alphabet, cascade_fuzz::gen::AlphabetKind::SpellerKinds);
        let generated = cascade_fuzz::gen::generate(&plan);
        let c = CascadeCandidate::build(&generated).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        match c.admission() {
            Admission::Refused(t) if generated.refusal.is_none() => {
                panic!("seed {seed}: refused without a planned refusal: {t}")
            }
            Admission::NotModelled(t)
                if generated.refusal.is_none()
                    && !unset_segments
                    && t.contains("overlapping simultaneous multi-token focus") =>
            {
                panic!("seed {seed}: a disjoint focus was refused for overlap: {t}")
            }
            Admission::Admitted
                if generated.features.contains(&Feature::ModeSimultaneous)
                    && generated.features.contains(&Feature::FocusMultiToken) =>
            {
                admitted += 1
            }
            _ => {}
        }
    }
    assert!(admitted > 0, "no seed draws the shape any more");
}

// Named cases: small hand-written grammars compared with plain HC word by word.

/// A subrule as `(left-hand parts, right-hand actions)`; parts are `(min, max)` over any segment.
struct Sub {
    parts: Vec<(i32, i32)>,
    /// `C0` copies part 0, `I:s` inserts `s`.
    out: Vec<String>,
}

fn sub(parts: &[(i32, i32)], out: &[&str]) -> Sub {
    Sub {
        parts: parts.to_vec(),
        out: out.iter().map(|s| s.to_string()).collect(),
    }
}

struct R {
    subs: Vec<Sub>,
    max_apps: u32,
}

fn r(subs: Vec<Sub>, max_apps: u32) -> R {
    R { subs, max_apps }
}

fn w9_xml(order: &str, rules: &[R], entries: &[&str], slot_rules: &[usize]) -> String {
    let segs = ["a", "t", "k", "s", "i"];
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>named</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>",
    );
    for j in 0..segs.len() {
        x += &format!(
            "<SymbolicFeature id=\"f{j}\"><Name>f{j}</Name><Symbols><Symbol id=\"f{j}P\">+</Symbol>\
<Symbol id=\"f{j}M\">-</Symbol></Symbols></SymbolicFeature>"
        );
    }
    x += "</PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>";
    for (i, rep) in segs.iter().enumerate() {
        let values: String = (0..segs.len())
            .map(|j| {
                let v = if i == j { "P" } else { "M" };
                format!("<FeatureValue feature=\"f{j}\" symbolValues=\"f{j}{v}\" />")
            })
            .collect();
        x += &format!(
            "<SegmentDefinition id=\"c{i}\"><Representations><Representation>{rep}</Representation></Representations>{values}</SegmentDefinition>"
        );
    }
    x += "</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name>\
</FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions></PhonologicalRuleDefinitions><Strata>";
    let ids: Vec<String> = (0..rules.len()).map(|k| format!("mr{k}")).collect();
    let listed: Vec<String> = (0..rules.len())
        .filter(|k| !slot_rules.contains(k))
        .map(|k| ids[k].clone())
        .collect();
    x += &format!(
        "<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"{order}\" morphologicalRules=\"{}\"><Name>S</Name><MorphologicalRuleDefinitions>",
        listed.join(" ")
    );
    for (k, rule) in rules.iter().enumerate() {
        let id = &ids[k];
        x += &format!(
            "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\" multipleApplication=\"{}\"><Name>{id}</Name><MorphologicalSubrules>",
            rule.max_apps
        );
        for (j, s) in rule.subs.iter().enumerate() {
            let parts: String = s
                .parts
                .iter()
                .enumerate()
                .map(|(p, (min, max))| {
                    format!(
                        "<PhoneticSequence id=\"{id}s{j}p{p}\"><OptionalSegmentSequence min=\"{min}\" max=\"{max}\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>"
                    )
                })
                .collect();
            let out: String = s
                .out
                .iter()
                .map(|a| match a.split_once(':') {
                    Some(("I", t)) => format!(
                        "<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"
                    ),
                    _ => format!("<CopyFromInput index=\"{id}s{j}p{}\" />", &a[1..]),
                })
                .collect();
            x += &format!(
                "<MorphologicalSubrule id=\"{id}s{j}\"><MorphologicalInput>{parts}</MorphologicalInput><MorphologicalOutput>{out}</MorphologicalOutput></MorphologicalSubrule>"
            );
        }
        x += &format!("</MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>");
    }
    x += "</MorphologicalRuleDefinitions>";
    if !slot_rules.is_empty() {
        x += "<AffixTemplates><AffixTemplate><Name>t</Name>";
        for k in slot_rules {
            x += &format!(
                "<Slot optional=\"true\" morphologicalRules=\"{}\"><Name>s{k}</Name></Slot>",
                ids[*k]
            );
        }
        x += "</AffixTemplate></AffixTemplates>";
    }
    x += "<LexicalEntries>";
    for (k, text) in entries.iter().enumerate() {
        x += &format!(
            "<LexicalEntry id=\"e{k}\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"e{k}a\"><PhoneticShape>{text}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Re{k}</MorphemeId></LexicalEntry>"
        );
    }
    x += "</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>";
    x
}

fn load_checked(xml: &str) -> &'static std::sync::Arc<Grammar> {
    Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    )))
}

/// Cascade and plain HC give the same multiset on every word; returns how many words HC analysed.
fn agree(xml: &str, words: &[&str]) -> usize {
    let grammar = load_checked(xml);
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

const ONE: (i32, i32) = (1, 1);
const SOME: (i32, i32) = (1, -1);
const ANY: (i32, i32) = (0, -1);

fn infix() -> Sub {
    sub(&[ONE, SOME], &["C0", "I:s", "C1"])
}
fn trunc() -> Sub {
    sub(&[SOME, ONE], &["C0", "I:k"])
}
fn reorder() -> Sub {
    sub(&[ONE, ONE, ANY], &["C1", "C0", "C2"])
}
fn suffix(t: &str) -> Sub {
    sub(&[SOME], &["C0", &format!("I:{t}")])
}

#[test]
fn an_infix_a_truncation_and_a_reordering_agree_with_hc_in_both_schedules() {
    for order in ["linear", "unordered"] {
        for (name, rule, words) in [
            (
                "infix",
                infix(),
                vec!["tak", "tsak", "tsaki", "ta", "tsa", "tasik", "tsi", "kitsa"],
            ),
            (
                "truncation",
                trunc(),
                vec!["tak", "tak", "tk", "ta", "taki", "tai", "tik", "t", "tki"],
            ),
            (
                "reordering",
                reorder(),
                vec!["tak", "atk", "kat", "tka", "akt", "ta", "at", "tat"],
            ),
        ] {
            let x = w9_xml(order, &[r(vec![rule], 1)], &["tak", "kit", "ta"], &[]);
            let analysed = agree(&x, &words);
            assert!(analysed >= 2, "{order} {name}: {analysed}");
        }
    }
}

#[test]
fn interior_and_edge_rules_in_every_order_agree_with_hc() {
    for order in ["linear", "unordered"] {
        let x = w9_xml(
            order,
            &[
                r(vec![suffix("s")], 1),
                r(vec![infix()], 1),
                r(vec![sub(&[SOME], &["I:k", "C0"])], 1),
                r(vec![trunc()], 1),
            ],
            &["tak", "ti"],
            &[],
        );
        let analysed = agree(
            &x,
            &[
                "tak", "tsak", "tsaks", "taks", "tsaksk", "ktak", "ktsak", "ktaks", "tsa", "tsaks",
                "tk", "tkk", "ktk", "ti", "tsi", "tsis", "ktsis", "tk",
            ],
        );
        assert!(analysed >= 8, "{order}: {analysed}");
    }
}

#[test]
fn a_rule_that_is_both_interior_and_edge_keeps_every_allomorph_in_its_own_layers() {
    // Plan 2.4.3: no allomorph of an interior Linear rule may sit in a zone chain.
    let x = w9_xml(
        "linear",
        &[r(vec![infix(), suffix("k")], 2)],
        &["tak", "ta"],
        &[],
    );
    let analysed = agree(
        &x,
        &[
            "tak", "tsak", "taks", "tak", "takk", "tsakk", "tsaskk", "tsskk", "tsask", "ta", "tsa",
            "tak", "taksk", "tsaks",
        ],
    );
    assert!(analysed >= 6, "{analysed}");
    let grammar = load_checked(&x);
    let mut meter = BuildMeter::default_limits();
    let (_, acct) = build_cascade(grammar, false, &mut meter).unwrap();
    assert!(
        acct.zone_allomorphs.is_empty(),
        "{:?}",
        acct.zone_allomorphs
    );
    assert_eq!(acct.h_allomorphs.len(), 2);
    assert_eq!(acct.h_layers, 2, "max_apps 2 gives two layers");
    // The check refuses an edge allomorph placed in a zone.
    let mut bad = acct.clone();
    bad.zone_allomorphs.insert((MRuleId(0), 1));
    assert!(pg_foma::cascade_intersect::build::verify_for_test(grammar, &bad).is_err());
}

#[test]
fn an_unordered_block_repeats_h_a_s_times_and_a_s_counts_every_interior_rule() {
    // One rule with an interior and an edge allomorph, max_apps 2, plus one interior rule: A_s = 3.
    let x = w9_xml(
        "unordered",
        &[r(vec![infix(), suffix("k")], 2), r(vec![trunc()], 1)],
        &["tak"],
        &[],
    );
    let grammar = load_checked(&x);
    let mut meter = BuildMeter::default_limits();
    let (layers, acct) = build_cascade(grammar, false, &mut meter).unwrap();
    assert_eq!(acct.a_s, vec![(0, 3, 3)]);
    assert_eq!(acct.h_layers, 3);
    // Lex, Z (H Z)^3, Repr
    assert_eq!(layers.layers.len(), 2 + 1 + 6);
    // The edge allomorph of the interior rule sits in the zone, the interior one in H.
    assert!(acct.zone_allomorphs.contains(&(MRuleId(0), 1)));
    assert!(acct.h_allomorphs.contains(&(MRuleId(0), 0)));
    let analysed = agree(
        &x,
        &[
            "tak", "tsak", "taks", "tsaksk", "tk", "tkk", "tsaskk", "takk",
        ],
    );
    assert!(analysed >= 2, "{analysed}");
}

#[test]
fn interior_rules_reachable_only_through_a_template_slot_are_modelled() {
    for order in ["linear", "unordered"] {
        let x = w9_xml(
            order,
            &[r(vec![suffix("s")], 1), r(vec![infix()], 1)],
            &["tak"],
            &[1],
        );
        let analysed = agree(&x, &["tak", "tsak", "taks", "tsaks", "tsa", "tkas"]);
        assert!(analysed >= 3, "{order}: {analysed}");
    }
}

#[test]
fn a_boundary_survives_an_infix_and_a_truncation_or_is_dropped() {
    // A grammar with a boundary character: the root carries it.
    let x = w9_xml("linear", &[r(vec![infix()], 1)], &["ta+k"], &[]);
    let x = x.replace(
        "</SegmentDefinitions></CharacterDefinitionTable>",
        "</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"bnd\"><Representations>\
<Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>",
    );
    let analysed = agree(&x, &["tak", "tsak", "tsa+k", "ta+sk", "ta+k", "tsk"]);
    assert!(analysed >= 1, "{analysed}");
}

#[test]
fn unmodelled_interior_shapes_are_still_refused_by_name() {
    // Unbounded truncation and reordering (reduplication is W10's zones now).
    let trunc_unb = w9_xml(
        "linear",
        &[r(vec![sub(&[ONE, SOME], &["C0"])], 1)],
        &["ta"],
        &[],
    );
    let reorder_unb = w9_xml(
        "linear",
        &[r(vec![sub(&[SOME, SOME], &["C1", "C0"])], 1)],
        &["ta"],
        &[],
    );
    for (x, name) in [
        (trunc_unb, "unbounded truncation"),
        (reorder_unb, "reordered unbounded parts"),
    ] {
        let g = load_checked(&x);
        let text: Vec<String> = check_all(g, false).iter().map(|r| r.text()).collect();
        let mut meter = BuildMeter::default_limits();
        let built = build_cascade(g, false, &mut meter).err().map(|e| e.text());
        assert!(
            text.iter().any(|t| t.contains(name))
                || built.as_deref().is_some_and(|t| t.contains(name)),
            "{name}: {text:?} {built:?}"
        );
        assert!(!text.is_empty() || built.is_some(), "{name}");
    }
}

#[test]
fn an_interior_rule_with_a_huge_max_apps_is_refused_for_its_layer_count() {
    let x = w9_xml("linear", &[r(vec![infix()], 300)], &["tak"], &[]);
    let g = load_checked(&x);
    let mut meter = BuildMeter::default_limits();
    let err = build_cascade(g, false, &mut meter).expect_err("refused");
    assert!(err.text().contains("layer count"), "{}", err.text());
}

/// Insert `s` before the last segment: the leading part is unbounded, so the application may begin after a faithful prefix.
fn infix_before_last() -> Sub {
    sub(&[ANY, ONE], &["C0", "I:s", "C1"])
}
fn drop_last() -> Sub {
    sub(&[ANY, ONE], &["C0"])
}

#[test]
fn an_application_that_begins_after_a_faithful_prefix_is_still_tagged() {
    for order in ["linear", "unordered"] {
        for (name, rule, words) in [
            (
                "infix before last",
                infix_before_last(),
                vec!["tak", "task", "kit", "kist", "ta", "tsa", "tsak"],
            ),
            (
                "drop last",
                drop_last(),
                vec!["tak", "ta", "kit", "ki", "t", "tk"],
            ),
        ] {
            let x = w9_xml(order, &[r(vec![rule], 1)], &["tak", "kit", "ta"], &[]);
            let analysed = agree(&x, &words);
            assert!(analysed >= 3, "{order} {name}: {analysed}");
        }
    }
}

#[test]
fn an_edge_rule_after_an_interior_rule_in_an_unordered_stratum_is_reached() {
    // `taski` is the infix applied first and then the suffix: the suffix lands after the `s`.
    let x = w9_xml(
        "unordered",
        &[r(vec![infix_before_last()], 1), r(vec![suffix("i")], 1)],
        &["tak", "kit"],
        &[],
    );
    let analysed = agree(
        &x,
        &["taski", "taksi", "taki", "task", "kisit", "kitsi", "kiti"],
    );
    assert!(analysed >= 4, "{analysed}");
}

#[test]
fn an_interior_rule_whose_max_apps_is_zero_still_gets_a_layer() {
    for order in ["linear", "unordered"] {
        let x = w9_xml(order, &[r(vec![infix()], 0)], &["tak", "kit"], &[]);
        // HC never applies a rule bounded by zero, so the words agree either way; the layer is the floor.
        agree(&x, &["tak", "tsak", "kit", "ksit"]);
        let grammar = load_checked(&x);
        let mut meter = BuildMeter::default_limits();
        let (_, acct) = build_cascade(grammar, false, &mut meter).unwrap();
        assert_eq!(acct.h_layers, 1, "{order}");
    }
}

#[test]
fn a_rule_that_changes_nothing_is_still_tagged_so_its_analysis_is_kept() {
    for order in ["linear", "unordered"] {
        // Copying both unbounded parts in order is edge-only (a zone's null-affix path, not an H layer); HC still records the application.
        let x = w9_xml(
            order,
            &[r(vec![sub(&[ANY, ANY], &["C0", "C1"])], 1)],
            &["tak", "kit"],
            &[],
        );
        let grammar = load_checked(&x);
        let morpher = Morpher::new(grammar.clone(), 2_000_000);
        let with_rule = hc::parse(&morpher, grammar, "tak").analysis_count();
        assert!(
            with_rule >= 2,
            "{order}: HC records the identity application: {with_rule}"
        );
        let analysed = agree(&x, &["tak", "kit", "ta", "kita"]);
        assert!(analysed >= 2, "{order}: {analysed}");
    }
}

#[test]
fn a_reordering_with_two_bounded_parts_swapped_keeps_the_tape_exact() {
    // `C1 C0`: part 1 is emitted first, so only one of the two parts can be copied faithfully.
    let x = w9_xml(
        "linear",
        &[r(vec![sub(&[ONE, ONE], &["C1", "C0"])], 1)],
        &["tak", "ta", "ak"],
        &[],
    );
    let analysed = agree(&x, &["tak", "atk", "ta", "at", "ak", "ka", "kat", "tka"]);
    assert!(analysed >= 4, "{analysed}");
}

// Named cases with phonology: the grammar has a feature-lane phonology, so closure rows beyond the table exist.

struct PartSpec {
    min: i32,
    max: i32,
    class: &'static str,
}

fn part(min: i32, max: i32, class: &'static str) -> PartSpec {
    PartSpec { min, max, class }
}

struct SubruleSpec {
    parts: Vec<PartSpec>,
    out: Vec<&'static str>,
}

struct RuleSpec {
    subs: Vec<SubruleSpec>,
    max_apps: u32,
}

struct StratumSpec {
    order: &'static str,
    rules: Vec<RuleSpec>,
    entries: Vec<&'static str>,
    prules: Vec<&'static str>,
}

const PHON_SEGMENTS: [&str; 5] = ["a", "t", "k", "s", "i"];

fn feature_value(f: usize, plus: bool) -> String {
    format!(
        "<FeatureValue feature=\"f{f}\" symbolValues=\"f{f}{}\" />",
        if plus { "P" } else { "M" }
    )
}

fn feature_class(id: &str, values: &[(usize, bool)]) -> String {
    format!(
        "<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{}</FeatureNaturalClass>",
        values
            .iter()
            .map(|&(f, plus)| feature_value(f, plus))
            .collect::<String>()
    )
}

fn segment_class(id: &str, segs: &[usize]) -> String {
    let members: String = segs
        .iter()
        .map(|i| format!("<Segment segment=\"c{i}\" />"))
        .collect();
    format!("<SegmentNaturalClass id=\"{id}\"><Name>{id}</Name>{members}</SegmentNaturalClass>")
}

/// A phonological rewrite with no environment on the left; `out` is empty for a deletion.
fn rewrite_rule(id: &str, focus: &str, out: &str) -> String {
    format!(
        "<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"leftToRightIterative\"><Name>{id}</Name>\
<PhoneticInput><PhoneticSequence><SimpleContext naturalClass=\"{focus}\" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules>\
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass=\"{out}\" /></PhoneticSequence></PhoneticOutput>\
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"
    )
}

/// One-hot features f0..f4 over `a t k s i`. `ncF0` is `[+f0]`, `ncF1P` is `[+f1]`, `ncX` is `[+f0 +f1]`, `ncK` spells `k`.
fn phon_xml(strata: &[StratumSpec], prules: &[String]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>named</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>",
    );
    for j in 0..PHON_SEGMENTS.len() {
        x += &format!(
            "<SymbolicFeature id=\"f{j}\"><Name>f{j}</Name><Symbols><Symbol id=\"f{j}P\">+</Symbol>\
<Symbol id=\"f{j}M\">-</Symbol></Symbols></SymbolicFeature>"
        );
    }
    x += "</PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>";
    for (i, rep) in PHON_SEGMENTS.iter().enumerate() {
        let values: String = (0..PHON_SEGMENTS.len())
            .map(|j| feature_value(j, i == j))
            .collect();
        x += &format!(
            "<SegmentDefinition id=\"c{i}\"><Representations><Representation>{rep}</Representation></Representations>{values}</SegmentDefinition>"
        );
    }
    x += "</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>";
    x += &segment_class("ncI", &[4]);
    x += &feature_class("ncF0", &[(0, true)]);
    x += &feature_class("ncF1P", &[(1, true)]);
    x += &feature_class("ncX", &[(0, true), (1, true)]);
    x += &feature_class(
        "ncK",
        &[(0, false), (1, false), (2, true), (3, false), (4, false)],
    );
    x += "</NaturalClasses><PhonologicalRuleDefinitions>";
    x += &prules.concat();
    x += "</PhonologicalRuleDefinitions><Strata>";
    let (mut next_rule, mut next_entry) = (0, 0);
    for s in strata {
        let ids: Vec<String> = (0..s.rules.len())
            .map(|k| format!("mr{}", next_rule + k))
            .collect();
        x += &format!(
            "<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"{}\" morphologicalRules=\"{}\" phonologicalRules=\"{}\"><Name>S</Name><MorphologicalRuleDefinitions>",
            s.order,
            ids.join(" "),
            s.prules.join(" ")
        );
        for (k, rule) in s.rules.iter().enumerate() {
            let id = &ids[k];
            x += &format!(
                "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\" multipleApplication=\"{}\"><Name>{id}</Name><MorphologicalSubrules>",
                rule.max_apps
            );
            for (j, sb) in rule.subs.iter().enumerate() {
                let parts: String = sb
                    .parts
                    .iter()
                    .enumerate()
                    .map(|(pi, pp)| {
                        format!(
                            "<PhoneticSequence id=\"{id}s{j}p{pi}\"><OptionalSegmentSequence min=\"{}\" max=\"{}\"><SimpleContext naturalClass=\"{}\" /></OptionalSegmentSequence></PhoneticSequence>",
                            pp.min, pp.max, pp.class
                        )
                    })
                    .collect();
                let out: String = sb
                    .out
                    .iter()
                    .map(|a| match a.split_once(':') {
                        Some(("I", t)) => format!(
                            "<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"
                        ),
                        _ => format!("<CopyFromInput index=\"{id}s{j}p{}\" />", &a[1..]),
                    })
                    .collect();
                x += &format!(
                    "<MorphologicalSubrule id=\"{id}s{j}\"><MorphologicalInput>{parts}</MorphologicalInput><MorphologicalOutput>{out}</MorphologicalOutput></MorphologicalSubrule>"
                );
            }
            x += &format!(
                "</MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>"
            );
        }
        x += "</MorphologicalRuleDefinitions><LexicalEntries>";
        for text in &s.entries {
            x += &format!(
                "<LexicalEntry id=\"e{next_entry}\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"e{next_entry}a\"><PhoneticShape>{text}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Re{next_entry}</MorphemeId></LexicalEntry>"
            );
            next_entry += 1;
        }
        x += "</LexicalEntries></Stratum>";
        next_rule += s.rules.len();
    }
    x += "</Strata></Language></HermitCrabInput>";
    x
}

fn one_rule(subs: Vec<SubruleSpec>, max_apps: u32) -> RuleSpec {
    RuleSpec { subs, max_apps }
}

fn one_sub(parts: Vec<PartSpec>, out: Vec<&'static str>) -> SubruleSpec {
    SubruleSpec { parts, out }
}

/// Stratum 0 phonology `[+f0] -> [+f1]` makes an unattested row from `a`; stratum 1's `[+f0 +f1] -> k` spells it.
fn private_row_grammar(order: &'static str, rule: RuleSpec) -> String {
    phon_xml(
        &[
            StratumSpec {
                order: "linear",
                rules: vec![],
                entries: vec!["at", "ta", "tat", "tak"],
                prules: vec!["prA"],
            },
            StratumSpec {
                order,
                rules: vec![rule],
                entries: vec![],
                prules: vec!["prB"],
            },
        ],
        &[
            rewrite_rule("prA", "ncF0", "ncF1P"),
            rewrite_rule("prB", "ncX", "ncK"),
        ],
    )
}

#[test]
fn an_infix_reads_a_closure_row_made_by_an_earlier_strata_phonology() {
    for order in ["linear", "unordered"] {
        let infix = one_rule(
            vec![one_sub(
                vec![part(1, 1, "ncAny"), part(1, -1, "ncAny")],
                vec!["C0", "I:s", "C1"],
            )],
            1,
        );
        let x = private_row_grammar(order, infix);
        let analysed = agree(&x, &["kst", "tsk", "tskt", "tskk", "tak", "at"]);
        assert!(analysed >= 4, "{order}: {analysed}");
    }
}

#[test]
fn a_truncation_reads_a_closure_row_made_by_an_earlier_strata_phonology() {
    for order in ["linear", "unordered"] {
        let truncation = one_rule(
            vec![one_sub(
                vec![part(1, -1, "ncAny"), part(1, 1, "ncAny")],
                vec!["C0"],
            )],
            1,
        );
        let x = private_row_grammar(order, truncation);
        let analysed = agree(&x, &["k", "tk", "ta", "t"]);
        assert!(analysed >= 3, "{order}: {analysed}");
    }
}

#[test]
fn a_suffix_after_an_earlier_strata_phonology_still_agrees_with_hc() {
    for order in ["linear", "unordered"] {
        let suffix = one_rule(
            vec![one_sub(vec![part(1, -1, "ncAny")], vec!["C0", "I:s"])],
            1,
        );
        let x = private_row_grammar(order, suffix);
        let analysed = agree(&x, &["kts", "tks", "tkts", "tkks", "kt"]);
        assert!(analysed >= 4, "{order}: {analysed}");
    }
}

fn single_stratum(
    order: &'static str,
    subs: Vec<SubruleSpec>,
    max_apps: u32,
    entries: &[&'static str],
) -> String {
    phon_xml(
        &[StratumSpec {
            order,
            rules: vec![one_rule(subs, max_apps)],
            entries: entries.to_vec(),
            prules: vec![],
        }],
        &[],
    )
}

#[test]
fn a_null_allomorph_beside_an_interior_one_keeps_the_application_that_changes_nothing() {
    // An interior Linear rule keeps each allomorph in its own H layer, so a null allomorph is a wholly faithful H.
    let null = || one_sub(vec![part(0, -1, "ncAny")], vec!["C0"]);
    let infix = || {
        one_sub(
            vec![part(1, 1, "ncAny"), part(1, -1, "ncAny")],
            vec!["C0", "I:s", "C1"],
        )
    };
    for order in ["linear", "unordered"] {
        for null_first in [true, false] {
            let subs = if null_first {
                vec![null(), infix()]
            } else {
                vec![infix(), null()]
            };
            let x = single_stratum(order, subs, 1, &["tak", "t", "ka"]);
            let analysed = agree(&x, &["tak", "t", "ka", "tsak", "ksa"]);
            assert!(analysed >= 3, "{order} null_first={null_first}: {analysed}");
        }
    }
}

#[test]
fn dropping_an_optional_part_records_the_identity_application_when_it_drops_nothing() {
    // `[X*][i?] -> C0` is interior (the optional part is discarded); on a word without the final i HC records the application and the cascade must keep it.
    for order in ["linear", "unordered"] {
        for max_apps in [1, 2] {
            let x = single_stratum(
                order,
                vec![one_sub(
                    vec![part(0, -1, "ncAny"), part(0, 1, "ncI")],
                    vec!["C0"],
                )],
                max_apps,
                &["ta", "kit", "taik", "itak"],
            );
            let analysed = agree(&x, &["ta", "kit", "taik", "itak", "ki", "tai", "tak"]);
            assert!(analysed >= 4, "{order} max_apps={max_apps}: {analysed}");
        }
    }
}

// Round-2 review shapes: a private closure row met by an interior rule in a later stratum.

fn private_row_two_strata(order: &'static str, rules: Vec<RuleSpec>) -> String {
    phon_xml(
        &[
            StratumSpec {
                order: "linear",
                rules: vec![],
                entries: vec!["at", "ta", "tat", "tak", "ata"],
                prules: vec!["prA"],
            },
            StratumSpec {
                order,
                rules,
                entries: vec![],
                prules: vec!["prB"],
            },
        ],
        &[
            rewrite_rule("prA", "ncF0", "ncF1P"),
            rewrite_rule("prB", "ncX", "ncK"),
        ],
    )
}

const PRIVATE_ROW_WORDS: [&str; 22] = [
    "tk", "kt", "ktt", "ktk", "kst", "kstk", "t", "k", "tkt", "tkk", "ks", "kts", "tks", "ksk",
    "ktks", "kk", "kkt", "tkkt", "ktkk", "tskt", "tsk", "s",
];

#[test]
fn a_reordering_that_emits_a_private_row_agrees_with_hc() {
    for order in ["linear", "unordered"] {
        let reorder = one_rule(
            vec![one_sub(
                vec![
                    part(1, 1, "ncAny"),
                    part(1, 1, "ncAny"),
                    part(0, -1, "ncAny"),
                ],
                vec!["C1", "C0", "C2"],
            )],
            1,
        );
        let n = agree(
            &private_row_two_strata(order, vec![reorder]),
            &PRIVATE_ROW_WORDS,
        );
        assert!(n >= 3, "{order}: {n}");
    }
}

#[test]
fn a_feature_class_part_only_a_private_row_matches_agrees_with_hc_for_infix_truncation_and_optional_drop(
) {
    for order in ["linear", "unordered"] {
        let infix = one_rule(
            vec![one_sub(
                vec![part(1, 1, "ncX"), part(1, -1, "ncAny")],
                vec!["C0", "I:s", "C1"],
            )],
            1,
        );
        let n = agree(
            &private_row_two_strata(order, vec![infix]),
            &PRIVATE_ROW_WORDS,
        );
        let trunc = one_rule(
            vec![one_sub(
                vec![part(1, -1, "ncAny"), part(1, 1, "ncX")],
                vec!["C0"],
            )],
            1,
        );
        let m = agree(
            &private_row_two_strata(order, vec![trunc]),
            &PRIVATE_ROW_WORDS,
        );
        let opt = one_rule(
            vec![one_sub(
                vec![part(0, -1, "ncAny"), part(0, 1, "ncX")],
                vec!["C0"],
            )],
            2,
        );
        let o = agree(
            &private_row_two_strata(order, vec![opt]),
            &PRIVATE_ROW_WORDS,
        );
        assert!(n >= 1 && m >= 1 && o >= 1, "{order}: {n} {m} {o}");
    }
}

#[test]
fn edge_and_interior_rules_mixed_over_a_private_row_agree_with_hc() {
    for order in ["linear", "unordered"] {
        let suffix = one_rule(
            vec![one_sub(vec![part(1, -1, "ncAny")], vec!["C0", "I:s"])],
            1,
        );
        let trunc = one_rule(
            vec![one_sub(
                vec![part(1, -1, "ncAny"), part(1, 1, "ncAny")],
                vec!["C0"],
            )],
            2,
        );
        let infix = one_rule(
            vec![one_sub(
                vec![part(1, 1, "ncAny"), part(1, -1, "ncAny")],
                vec!["C0", "I:s", "C1"],
            )],
            1,
        );
        let n = agree(
            &private_row_two_strata(order, vec![suffix, trunc, infix]),
            &PRIVATE_ROW_WORDS,
        );
        assert!(n >= 3, "{order}: {n}");
    }
}

#[test]
fn three_strata_with_phonology_after_a_middle_infix_and_a_later_truncation_agree_with_hc() {
    for order in ["linear", "unordered"] {
        let infix = one_rule(
            vec![one_sub(
                vec![part(1, 1, "ncAny"), part(1, -1, "ncAny")],
                vec!["C0", "I:s", "C1"],
            )],
            1,
        );
        let trunc = one_rule(
            vec![one_sub(
                vec![part(1, -1, "ncAny"), part(1, 1, "ncX")],
                vec!["C0"],
            )],
            1,
        );
        // S1: infix then prA (phonology after morphology in the same stratum); S2: truncation of a private row, then prB.
        let x = phon_xml(
            &[
                StratumSpec {
                    order: "linear",
                    rules: vec![],
                    entries: vec!["at", "ta", "tat", "tak", "ata"],
                    prules: vec![],
                },
                StratumSpec {
                    order,
                    rules: vec![infix],
                    entries: vec![],
                    prules: vec!["prA"],
                },
                StratumSpec {
                    order,
                    rules: vec![trunc],
                    entries: vec![],
                    prules: vec!["prB"],
                },
            ],
            &[
                rewrite_rule("prA", "ncF0", "ncF1P"),
                rewrite_rule("prB", "ncX", "ncK"),
            ],
        );
        let n = agree(
            &x,
            &[
                "t", "ts", "kst", "tst", "tsk", "tskt", "ks", "kskt", "kstk", "k", "tk", "kt",
                "ksk", "ksks", "tskk", "ss", "tss",
            ],
        );
        assert!(n >= 2, "{order}: {n}");
    }
}

/// W10 keeps a rule's edge reduplication allomorph in its zones while W9 builds the interior one in the rule's `H` layers.
#[test]
fn a_rule_with_an_interior_and_an_edge_reduplication_allomorph_is_admitted_and_agrees_with_hc() {
    for order in ["linear", "unordered"] {
        let rule = r(vec![infix(), sub(&[SOME], &["C0", "C0"])], 1);
        // `a` has one segment, so the infix cannot take it and HC applies the reduplication allomorph.
        let xml = w9_xml(order, &[rule], &["ta", "tak", "ka", "sa", "a"], &[]);
        let grammar = load_checked(&xml);
        assert!(
            check_all(grammar, false).is_empty(),
            "{order}: {:?}",
            check_all(grammar, false)
        );
        let n = agree(
            &xml,
            &[
                "ta", "tak", "tsa", "tsak", "tata", "takak", "kaka", "sasa", "tsatsa", "tsasa",
                "tatsa", "sa", "ksa", "kasa", "a", "aa", "asa", "aaa",
            ],
        );
        assert!(n >= 4, "{order}: {n}");
        let morpher = Morpher::new(grammar.clone(), 2_000_000);
        assert!(
            hc::parse(&morpher, grammar, "aa").analysis_count() > 0,
            "{order}: HC never applies the reduplication allomorph"
        );
    }
}

/// An infix that needs three segments, so a one-or-two-segment root can only be reduplicated first.
fn infix3() -> Sub {
    sub(&[ONE, ONE, ONE, ANY], &["C0", "I:s", "C1", "C2", "C3"])
}

const REDUP_THEN_INFIX_WORDS: [&str; 26] = [
    "ta", "tata", "tsata", "tatsa", "tasta", "tsatsa", "tak", "tsak", "tssak", "taktak", "ka",
    "kaka", "ksaka", "ktsata", "tsatai", "ktsatai", "ktata", "tatai", "kta", "tai", "ktsaki",
    "tsaki", "kka", "kkaka", "kksaka", "tsatak",
];

/// HC may reduplicate and then infix (`ta` to `tata` to `tsata`); the cascade must match for every `max_apps` and schedule.
fn redup_then_infix_agrees(rules: impl Fn(u32) -> Vec<R>) {
    for order in ["linear", "unordered"] {
        for apps in [1u32, 2, 3] {
            let xml = w9_xml(order, &rules(apps), &["ta", "ka", "tak"], &[]);
            let n = agree(&xml, &REDUP_THEN_INFIX_WORDS);
            assert!(n >= 4, "{order} max_apps {apps}: {n}");
        }
    }
}

#[test]
fn a_rule_applying_a_reduplication_then_an_infix_agrees_with_hc() {
    redup_then_infix_agrees(|apps| vec![r(vec![infix3(), sub(&[SOME], &["C0", "C0"])], apps)]);
}

#[test]
fn a_reduplication_then_infix_rule_between_a_prefix_and_a_suffix_rule_agrees_with_hc() {
    redup_then_infix_agrees(|apps| {
        vec![
            r(vec![sub(&[SOME], &["I:k", "C0"])], 1),
            r(vec![infix3(), sub(&[SOME], &["C0", "C0"])], apps),
            r(vec![suffix("i")], 1),
        ]
    });
}

#[test]
fn a_rule_listing_its_bounded_reduplication_before_its_infix_agrees_with_hc() {
    redup_then_infix_agrees(|apps| {
        vec![r(
            vec![sub(&[ONE, ONE], &["C0", "C1", "C0", "C1"]), infix3()],
            apps,
        )]
    });
}

#[test]
fn a_rule_with_a_prefix_copy_and_an_infix_agrees_with_hc_at_every_max_apps() {
    for order in ["linear", "unordered"] {
        for apps in [1u32, 2, 3] {
            let xml = w9_xml(
                order,
                &[r(
                    vec![infix3(), sub(&[ONE, SOME], &["C0", "C0", "C1"])],
                    apps,
                )],
                &["ta", "ka", "tak"],
                &[],
            );
            agree(
                &xml,
                &[
                    "tta", "ttsa", "ttta", "tsta", "ttsta", "tssta", "kka", "kksa", "tsak", "ta",
                ],
            );
        }
    }
}

// Copies between the faithful parts (generalized Recipe T): plain HC on every word.

/// HC's output for `root` split by `sizes` (`0` = the rest), written by `out` actions.
fn apply_shape(root: &str, sizes: &[usize], out: &[&str]) -> Option<String> {
    let chars: Vec<char> = root.chars().collect();
    let fixed: usize = sizes.iter().sum();
    let mut parts: Vec<String> = Vec::new();
    let mut at = 0;
    for &s in sizes {
        let len = if s == 0 {
            chars.len().checked_sub(fixed)?
        } else {
            s
        };
        if at + len > chars.len() {
            return None;
        }
        parts.push(chars[at..at + len].iter().collect());
        at += len;
    }
    if at != chars.len() {
        return None;
    }
    Some(
        out.iter()
            .map(|a| match a.split_once(':') {
                Some(("I", t)) => t.to_string(),
                _ => parts[a[1..].parse::<usize>().unwrap()].clone(),
            })
            .collect(),
    )
}

/// The words themselves and every one-edit variant over `segs`.
fn neighbours_over(words: &[String], segs: &[char]) -> Vec<String> {
    let mut out = BTreeSet::new();
    for w in words {
        let c: Vec<char> = w.chars().collect();
        out.insert(w.clone());
        for i in 0..=c.len() {
            for &s in segs {
                let mut v = c.clone();
                v.insert(i, s);
                out.insert(v.into_iter().collect());
            }
            if i < c.len() {
                let mut v = c.clone();
                v.remove(i);
                out.insert(v.into_iter().collect());
                for &s in segs {
                    let mut v = c.clone();
                    v[i] = s;
                    out.insert(v.into_iter().collect());
                }
            }
        }
    }
    out.into_iter().collect()
}

fn with_neighbours(words: &[String]) -> Vec<String> {
    neighbours_over(words, &['a', 't', 'k', 's', 'i'])
}

/// One rule of `parts` and `out`, alone or beside a suffix and an infix rule; the roots' outputs, their suffixed forms and neighbours.
fn grt_case(order: &str, parts: &[(i32, i32)], out: &[&str], roots: &[&str], extra: bool) -> usize {
    let sizes: Vec<usize> = parts
        .iter()
        .map(|&(min, max)| if max == -1 { 0 } else { min as usize })
        .collect();
    let mut rules = vec![r(vec![sub(parts, out)], 1)];
    if extra {
        rules.push(r(vec![suffix("s")], 1));
        rules.push(r(vec![infix()], 1));
    }
    let x = w9_xml(order, &rules, roots, &[]);
    let mut seeds: Vec<String> = roots
        .iter()
        .filter_map(|root| apply_shape(root, &sizes, out))
        .collect();
    if extra {
        let base = seeds.clone();
        seeds.extend(base.iter().map(|w| format!("{w}s")));
    }
    let words = with_neighbours(&seeds);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    agree(&x, &refs)
}

type GrtCase<'a> = (&'a str, Vec<(i32, i32)>, Vec<&'a str>, Vec<&'a str>);

fn run_grt(cases: &[GrtCase], min_analysed: usize) {
    for order in ["linear", "unordered"] {
        for extra in [false, true] {
            for (name, parts, out, roots) in cases {
                let analysed = grt_case(order, parts, out, roots, extra);
                assert!(
                    analysed >= min_analysed,
                    "{order} {name} extra={extra}: {analysed}"
                );
            }
        }
    }
}

#[test]
fn a_copy_between_the_faithful_parts_agrees_with_hc() {
    run_grt(
        &[(
            "0 1 i 1 2",
            vec![ONE, ONE, ANY],
            vec!["C0", "C1", "I:k", "C1", "C2"],
            vec!["tak", "kit", "ta", "sakit"],
        )],
        2,
    );
}

#[test]
fn a_span_copied_between_agrees_with_hc() {
    run_grt(
        &[(
            "0 1 2 i 1 2 3",
            vec![ONE, ONE, ONE, ANY],
            vec!["C0", "C1", "C2", "I:k", "C1", "C2", "C3"],
            vec!["taki", "kits", "tak"],
        )],
        2,
    );
}

#[test]
fn inserts_around_a_between_copy_agree_with_hc() {
    run_grt(
        &[
            (
                "i 0 1 i 1 2",
                vec![ONE, ONE, ANY],
                vec!["I:ti", "C0", "C1", "I:k", "C1", "C2"],
                vec!["tak", "kit", "ta"],
            ),
            (
                "0 1 i 1 2 i",
                vec![ONE, ONE, ANY],
                vec!["C0", "C1", "I:k", "C1", "C2", "I:a"],
                vec!["tak", "kit", "ta"],
            ),
        ],
        2,
    );
}

#[test]
fn a_fully_bounded_word_copied_between_agrees_with_hc() {
    run_grt(
        &[(
            "bounded 0 1 2 i 1 2 3",
            vec![ONE, ONE, ONE, ONE],
            vec!["C0", "C1", "C2", "I:k", "C1", "C2", "C3"],
            vec!["taki", "kits", "tak", "takk"],
        )],
        2,
    );
}

#[test]
fn an_unbounded_copy_before_its_source_agrees_with_hc() {
    run_grt(
        &[
            (
                "1 i 0 i 1",
                vec![(2, 2), ANY],
                vec!["C1", "I:k", "C0", "I:a", "C1"],
                vec!["tak", "kit", "taki"],
            ),
            (
                "0 i 0",
                vec![SOME],
                vec!["C0", "I:a", "C0"],
                vec!["tak", "kit"],
            ),
        ],
        2,
    );
}

#[test]
fn an_unbounded_part_copied_after_a_bounded_one_is_faithful_at_its_later_occurrence() {
    // `S1 N S0 N S1` has no adjacent `S0 S1`, so the rule is interior; taking part 1's first copy as faithful (G3) discards part 0.
    let parts = [ANY, ONE];
    let out = ["C1", "I:k", "C0", "I:a", "C1"];
    let roots = ["kit", "tak"];
    for order in ["linear", "unordered"] {
        let analysed = grt_case(order, &parts, &out, &roots, false);
        assert!(analysed >= 2, "{order}: {analysed}");
        let x = w9_xml(order, &[r(vec![sub(&parts, &out)], 1)], &roots, &[]);
        // `tkkiat` is root `kit` with part 1 `t`; `tksssat` would need the root `ssst`.
        assert!(!proposal_of(&x, "tkkiat").0, "{order}");
        assert!(
            proposal_of(&x, "tksssat").0,
            "{order}: part 1's first copy was taken as faithful"
        );
    }
}

fn boundary_xml(order: &str, rules: &[R], roots: &[&str]) -> String {
    w9_xml(order, rules, roots, &[]).replace(
        "</SegmentDefinitions></CharacterDefinitionTable>",
        "</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"bnd\"><Representations>\
<Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>",
    )
}

#[test]
fn a_typed_boundary_inside_a_between_copy_is_written_like_hc() {
    // The boundary left of the second part is copied with it: `t+a` then `+a`.
    for order in ["linear", "unordered"] {
        let rule = r(
            vec![sub(&[ONE, ONE, ANY], &["C0", "C1", "I:s", "C1", "C2"])],
            1,
        );
        let x = boundary_xml(order, &[rule], &["t+ak", "tak", "ta+k"]);
        let seeds: Vec<String> = ["tasak", "t+asak", "tas+ak", "t+as+ak", "tasa+k", "ta+sa+k"]
            .map(String::from)
            .to_vec();
        let words = neighbours_over(&seeds, &['a', 't', 'k', 's', '+']);
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        let analysed = agree(&x, &refs);
        assert!(analysed >= 3, "{order}: {analysed}");
    }
}

#[test]
fn a_typed_boundary_inside_a_free_between_copy_is_written_like_hc() {
    // Four units over five segments is above the exact cap: the copy is free and keeps its boundaries.
    for order in ["linear", "unordered"] {
        let rule = r(
            vec![sub(&[ONE, (4, 4), ANY], &["C0", "C1", "I:s", "C1", "C2"])],
            1,
        );
        let x = boundary_xml(order, &[rule], &["takiis", "t+akiis"]);
        let seeds: Vec<String> = [
            "takiisakiis",
            "t+akiis+akiis",
            "t+akiisakiis",
            "takiis+akiis",
        ]
        .map(String::from)
        .to_vec();
        let words = neighbours_over(&seeds, &['a', 't', 'k', 's', 'i', '+']);
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        let analysed = agree(&x, &refs);
        assert!(analysed >= 2, "{order}: {analysed}");
    }
}

/// The rule with an interior infix allomorph and an edge reduplication allomorph, and the ids of `(rule, allomorph)` placed where.
fn infix_and_redup(order: &str, max_apps: u32) -> (String, Accounting) {
    let rule = r(vec![infix(), sub(&[SOME], &["C0", "C0"])], max_apps);
    let xml = w9_xml(order, &[rule], &["ta", "tak", "ka", "sa"], &[]);
    let grammar = load_checked(&xml);
    let mut meter = BuildMeter::default_limits();
    let (_, acct) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    (xml, acct)
}

#[test]
fn an_edge_redup_allomorph_of_an_interior_rule_stays_in_the_zone() {
    let (xml, acct) = infix_and_redup("unordered", 1);
    assert!(acct.zone_allomorphs.contains(&(MRuleId(0), 1)), "{acct:?}");
    assert!(!acct.h_allomorphs.contains(&(MRuleId(0), 1)), "{acct:?}");
    assert!(acct.h_allomorphs.contains(&(MRuleId(0), 0)), "{acct:?}");
    let n = agree(
        &xml,
        &[
            "ta", "tsa", "tata", "tsatsa", "tatsa", "tak", "tsak", "takak", "sasa", "ksa",
        ],
    );
    assert!(n >= 4, "{n}");
}

#[test]
fn a_between_copy_allomorph_of_an_interior_linear_rule_sits_in_the_rule_layers() {
    let rule = r(
        vec![
            infix(),
            sub(&[ONE, ONE, ANY], &["C0", "C1", "I:s", "C1", "C2"]),
        ],
        2,
    );
    let xml = w9_xml("linear", &[rule], &["tak", "kat", "tsa"], &[]);
    let grammar = load_checked(&xml);
    let mut meter = BuildMeter::default_limits();
    let (_, acct) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    assert!(acct.zone_allomorphs.is_empty(), "{acct:?}");
    assert!(acct.h_allomorphs.contains(&(MRuleId(0), 1)), "{acct:?}");
    // The copy once, the infix once, the infix then the copy, the copy then the infix, the copy twice.
    let seeds: Vec<String> = [
        "tasak", "kasat", "tsssa", "tsak", "ksat", "tssa", "tsssak", "tsasak", "tasasak",
    ]
    .map(String::from)
    .to_vec();
    let words = with_neighbours(&seeds);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    let analysed = agree(&xml, &refs);
    assert!(analysed >= 6, "{analysed}");
}

/// `C0 C1 I:s C1 C2` over a middle part of exactly `len` units: the copy of part 1 lies between the faithful parts.
fn exact_xml(len: i32) -> String {
    w9_xml(
        "linear",
        &[r(
            vec![sub(
                &[ONE, (len, len), ANY],
                &["C0", "C1", "I:s", "C1", "C2"],
            )],
            1,
        )],
        &["takiis"],
        &[],
    )
}

fn proposal_of(xml: &str, word: &str) -> (bool, usize) {
    let grammar = load_checked(xml);
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(grammar, false, &mut meter).unwrap();
    let got = CascadeAnalyzer::new(layers).analyze(grammar, &morpher, word);
    (got.proposal.empty, got.analyses.len())
}

#[test]
fn the_exact_copy_rejects_a_copy_that_differs_from_its_source() {
    // Root `takiis`: parts `t`, `ak`, `iis`; the copy of `ak` is one of 25 strings.
    let x = exact_xml(2);
    assert_eq!(proposal_of(&x, "taksakiis"), (false, 1));
    assert_eq!(proposal_of(&x, "taksikiis"), (true, 0));
    assert_eq!(proposal_of(&x, "taksaaiis"), (true, 0));
}

#[test]
fn a_copy_above_the_buffer_cap_falls_back_to_free() {
    // Four units over five segments is 625 strings, above the cap: the copy is any four units.
    let x = exact_xml(4);
    assert_eq!(proposal_of(&x, "takiisakiis"), (false, 1));
    assert_eq!(
        proposal_of(&x, "takiisakiks"),
        (false, 0),
        "free copy proposes, HC rejects"
    );
}

#[test]
fn a_free_copy_may_write_as_many_units_as_its_part_can_hold() {
    // The middle part holds one to four units (780 strings, above the cap), so its copy is free and must reach four.
    let x = w9_xml(
        "linear",
        &[r(
            vec![sub(&[ONE, (1, 4), ANY], &["C0", "C1", "I:s", "C1", "C2"])],
            1,
        )],
        &["takiis"],
        &[],
    );
    // HC's quantifier is greedy: part 1 is `akii` and the copy is the full four units.
    assert_eq!(proposal_of(&x, "takiisakiis"), (false, 1));
}

#[test]
fn a_between_copy_in_a_later_stratum_reads_a_private_row() {
    for order in ["linear", "unordered"] {
        let rule = one_rule(
            vec![one_sub(
                vec![part(1, 1, "ncAny"), part(1, 1, "ncX"), part(0, -1, "ncAny")],
                vec!["C0", "C1", "I:s", "C1", "C2"],
            )],
            1,
        );
        let x = private_row_two_strata(order, vec![rule]);
        let seeds: Vec<String> = ["tksk", "tkskt", "tkskk"].map(String::from).to_vec();
        let words = with_neighbours(&seeds);
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        assert!(agree(&x, &refs) >= 2, "{order}");
        // The tag is in the pins: the analysis is not kept by a fall-back.
        let grammar = load_checked(&x);
        let morpher = Morpher::new(grammar.clone(), 2_000_000);
        let mut meter = BuildMeter::default_limits();
        let (layers, _) = build_cascade(grammar, false, &mut meter).unwrap();
        let got = CascadeAnalyzer::new(layers).analyze(grammar, &morpher, "tksk");
        assert!(got.proposal.rules.contains(&MRuleId(0)), "{order}");
    }
}

// Modify image arcs: a table with a length feature, where some images have no written form.

/// Segments: `t`/`T`, `k`/`K` (short and long), `s` (no long counterpart), `a`.
const LNG_SEGMENTS: [(&str, &str, &str, &str, &str); 6] = [
    ("t", "P", "M", "C", "M"),
    ("T", "P", "P", "C", "M"),
    ("k", "P", "M", "D", "M"),
    ("K", "P", "P", "D", "M"),
    ("s", "P", "M", "C", "P"),
    ("a", "M", "M", "V", "M"),
];

struct LngSub {
    parts: Vec<(i32, i32, &'static str)>,
    /// `C0`, `I:s`, `M1:class` (Modify part 1 by `class`), `A1:class` (the same with an alpha variable on the length feature), `B1:class` (the same with the variable on the front feature, which the class does not pin), `X:class` (InsertContext).
    out: Vec<&'static str>,
}

struct LngRule {
    subs: Vec<LngSub>,
    max_apps: u32,
}

struct LngStratum {
    order: &'static str,
    rules: Vec<LngRule>,
    /// Rules (indices into `rules`) reached only through a template slot.
    slots: Vec<usize>,
    entries: Vec<&'static str>,
    prules: Vec<&'static str>,
}

fn lng_sub(parts: Vec<(i32, i32, &'static str)>, out: Vec<&'static str>) -> LngSub {
    LngSub { parts, out }
}

fn lng_rule(subs: Vec<LngSub>, max_apps: u32) -> LngRule {
    LngRule { subs, max_apps }
}

fn lng_stratum(order: &'static str, rules: Vec<LngRule>, entries: &[&'static str]) -> LngStratum {
    LngStratum {
        order,
        rules,
        slots: Vec::new(),
        entries: entries.to_vec(),
        prules: Vec::new(),
    }
}

fn lng_xml(strata: &[LngStratum], prules: &[String]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>named</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>",
    );
    for (f, symbols) in [
        ("fc", [("P", "+"), ("M", "-")].as_slice()),
        ("fl", [("P", "+"), ("M", "-")].as_slice()),
        ("fp", [("C", "c"), ("D", "d"), ("V", "v")].as_slice()),
        ("ff", [("P", "+"), ("M", "-")].as_slice()),
    ] {
        let syms: String = symbols
            .iter()
            .map(|(id, text)| format!("<Symbol id=\"{f}{id}\">{text}</Symbol>"))
            .collect();
        x += &format!(
            "<SymbolicFeature id=\"{f}\"><Name>{f}</Name><Symbols>{syms}</Symbols></SymbolicFeature>"
        );
    }
    x += "</PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>";
    for (i, (rep, c, l, p, fr)) in LNG_SEGMENTS.iter().enumerate() {
        x += &format!(
            "<SegmentDefinition id=\"c{i}\"><Representations><Representation>{rep}</Representation></Representations>\
<FeatureValue feature=\"fc\" symbolValues=\"fc{c}\" /><FeatureValue feature=\"fl\" symbolValues=\"fl{l}\" />\
<FeatureValue feature=\"fp\" symbolValues=\"fp{p}\" /><FeatureValue feature=\"ff\" symbolValues=\"ff{fr}\" /></SegmentDefinition>"
        );
    }
    x += "</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncLong\"><Name>Long</Name><FeatureValue feature=\"fl\" symbolValues=\"flP\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncShort\"><Name>Short</Name><FeatureValue feature=\"fl\" symbolValues=\"flM\" /></FeatureNaturalClass>\
<FeatureNaturalClass id=\"ncCons\"><Name>Cons</Name><FeatureValue feature=\"fc\" symbolValues=\"fcP\" /></FeatureNaturalClass>\
<SegmentNaturalClass id=\"ncTS\"><Name>TS</Name><Segment segment=\"c1\" /><Segment segment=\"c4\" /></SegmentNaturalClass>\
</NaturalClasses><PhonologicalRuleDefinitions>";
    x += &prules.concat();
    x += "</PhonologicalRuleDefinitions><Strata>";
    let (mut next_rule, mut next_entry) = (0, 0);
    for s in strata {
        let ids: Vec<String> = (0..s.rules.len())
            .map(|k| format!("mr{}", next_rule + k))
            .collect();
        let listed: Vec<String> = (0..s.rules.len())
            .filter(|k| !s.slots.contains(k))
            .map(|k| ids[k].clone())
            .collect();
        x += &format!(
            "<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"{}\" morphologicalRules=\"{}\" phonologicalRules=\"{}\"><Name>S</Name><MorphologicalRuleDefinitions>",
            s.order,
            listed.join(" "),
            s.prules.join(" ")
        );
        for (k, rule) in s.rules.iter().enumerate() {
            let id = &ids[k];
            x += &format!(
                "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\" multipleApplication=\"{}\"><Name>{id}</Name><MorphologicalSubrules>",
                rule.max_apps
            );
            for (j, sb) in rule.subs.iter().enumerate() {
                let parts: String = sb
                    .parts
                    .iter()
                    .enumerate()
                    .map(|(pi, (min, max, class))| {
                        format!(
                            "<PhoneticSequence id=\"{id}s{j}p{pi}\"><OptionalSegmentSequence min=\"{min}\" max=\"{max}\"><SimpleContext naturalClass=\"{class}\" /></OptionalSegmentSequence></PhoneticSequence>"
                        )
                    })
                    .collect();
                let mut alpha: Option<&str> = None;
                let out: String = sb
                    .out
                    .iter()
                    .map(|a| match a.split_once(':') {
                        Some(("I", t)) => format!(
                            "<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>"
                        ),
                        Some(("X", class)) => format!(
                            "<InsertSimpleContext><SimpleContext naturalClass=\"{class}\" /></InsertSimpleContext>"
                        ),
                        Some((m, class)) if m.starts_with('M') => format!(
                            "<ModifyFromInput index=\"{id}s{j}p{}\"><SimpleContext naturalClass=\"{class}\" /></ModifyFromInput>",
                            &m[1..]
                        ),
                        Some((m, class)) => {
                            alpha = Some(if m.starts_with('B') { "ff" } else { "fl" });
                            format!(
                                "<ModifyFromInput index=\"{id}s{j}p{}\"><SimpleContext naturalClass=\"{class}\"><AlphaVariables><AlphaVariable variableFeature=\"varA\" /></AlphaVariables></SimpleContext></ModifyFromInput>",
                                &m[1..]
                            )
                        }
                        None => format!("<CopyFromInput index=\"{id}s{j}p{}\" />", &a[1..]),
                    })
                    .collect();
                let variables = alpha.map_or(String::new(), |feature| {
                    format!("<VariableFeatures><VariableFeature id=\"varA\" name=\"a\" phonologicalFeature=\"{feature}\" /></VariableFeatures>")
                });
                x += &format!(
                    "<MorphologicalSubrule id=\"{id}s{j}\"><MorphologicalInput>{parts}</MorphologicalInput><MorphologicalOutput>{out}</MorphologicalOutput>{variables}</MorphologicalSubrule>"
                );
            }
            x += &format!(
                "</MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>"
            );
        }
        x += "</MorphologicalRuleDefinitions>";
        if !s.slots.is_empty() {
            x += "<AffixTemplates><AffixTemplate><Name>t</Name>";
            for k in &s.slots {
                x += &format!(
                    "<Slot optional=\"true\" morphologicalRules=\"{}\"><Name>s{k}</Name></Slot>",
                    ids[*k]
                );
            }
            x += "</AffixTemplate></AffixTemplates>";
        }
        x += "<LexicalEntries>";
        for text in &s.entries {
            x += &format!(
                "<LexicalEntry id=\"e{next_entry}\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"e{next_entry}a\"><PhoneticShape>{text}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Re{next_entry}</MorphemeId></LexicalEntry>"
            );
            next_entry += 1;
        }
        x += "</LexicalEntries></Stratum>";
        next_rule += s.rules.len();
    }
    x += "</Strata></Language></HermitCrabInput>";
    x
}

/// The last consonant of each root made long, `s` having no long form.
fn long_last(roots: &[&str]) -> Vec<String> {
    roots
        .iter()
        .map(|root| {
            let mut c: Vec<char> = root.chars().collect();
            match c.pop() {
                Some('t') => c.push('T'),
                Some('k') => c.push('K'),
                Some('s') => {}
                Some(x) => c.push(x),
                None => {}
            }
            c.into_iter().collect()
        })
        .collect()
}

const LNG: [char; 6] = ['t', 'T', 'k', 'K', 's', 'a'];

fn lng_agree(xml: &str, seeds: &[String]) -> usize {
    let words = neighbours_over(seeds, &LNG);
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    agree(xml, &refs)
}

fn modify_last() -> LngRule {
    lng_rule(
        vec![lng_sub(
            vec![(0, -1, "ncAny"), (1, 1, "ncCons")],
            vec!["C0", "M1:ncLong"],
        )],
        1,
    )
}

/// The pins the cascade proposes for `word`.
fn pinned_rules(xml: &str, word: &str) -> Vec<MRuleId> {
    let grammar = load_checked(xml);
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    CascadeAnalyzer::new(layers)
        .analyze(grammar, &morpher, word)
        .proposal
        .rules
}

const LNG_ROOTS: [&str; 6] = ["tat", "tas", "tak", "kat", "ta", "taK"];

#[test]
fn the_last_segment_modified_agrees_with_hc() {
    for order in ["linear", "unordered"] {
        let x = lng_xml(&[lng_stratum(order, vec![modify_last()], &LNG_ROOTS)], &[]);
        let mut seeds = long_last(&LNG_ROOTS);
        seeds.extend(LNG_ROOTS.map(String::from));
        let n = lng_agree(&x, &seeds);
        // `tas` becomes a node HC spells as nothing: the written form is `ta`.
        assert!(n >= 6, "{order}: {n}");
        assert!(pinned_rules(&x, "taT").contains(&MRuleId(0)), "{order}");
        assert!(pinned_rules(&x, "ta").contains(&MRuleId(0)), "{order}");
    }
}

#[test]
fn a_modify_then_an_infix_reads_the_image_row() {
    // `tas` -> `ta` + a long `s` no segment spells; the truncation of a long consonant reads that row.
    for order in ["linear", "unordered"] {
        let trunc_long = lng_rule(
            vec![lng_sub(
                vec![(0, -1, "ncAny"), (1, 1, "ncLong")],
                vec!["C0"],
            )],
            1,
        );
        let infix = lng_rule(
            vec![lng_sub(
                vec![(1, 1, "ncAny"), (1, -1, "ncAny")],
                vec!["C0", "I:k", "C1"],
            )],
            1,
        );
        let x = lng_xml(
            &[lng_stratum(
                order,
                vec![modify_last(), trunc_long, infix],
                &["tas", "tak", "taT", "kas"],
            )],
            &[],
        );
        let seeds: Vec<String> = [
            "ta", "tak", "tK", "tkak", "tkaK", "tka", "tT", "taK", "kka", "kaK",
        ]
        .map(String::from)
        .to_vec();
        let n = lng_agree(&x, &seeds);
        assert!(n >= 6, "{order}: {n}");
        let pins = pinned_rules(&x, "ta");
        assert!(
            pins.contains(&MRuleId(0)) && pins.contains(&MRuleId(1)),
            "{order}: {pins:?}"
        );
        if order == "unordered" {
            let grammar = load_checked(&x);
            let mut meter = BuildMeter::default_limits();
            let (_, acct) = build_cascade(grammar, false, &mut meter).unwrap();
            assert_eq!(acct.a_s, vec![(0, 3, 3)]);
        }
    }
}

#[test]
fn a_modify_in_a_template_slot_agrees_with_hc() {
    for order in ["linear", "unordered"] {
        let mut s = lng_stratum(order, vec![modify_last()], &LNG_ROOTS);
        s.slots = vec![0];
        let x = lng_xml(&[s], &[]);
        let mut seeds = long_last(&LNG_ROOTS);
        seeds.extend(LNG_ROOTS.map(String::from));
        let n = lng_agree(&x, &seeds);
        assert!(n >= 6, "{order}: {n}");
    }
}

#[test]
fn a_modify_that_changes_nothing_is_still_tagged() {
    for order in ["linear", "unordered"] {
        let x = lng_xml(
            &[lng_stratum(order, vec![modify_last()], &["taT", "taK"])],
            &[],
        );
        let n = lng_agree(&x, &["taT".to_string(), "taK".to_string()]);
        assert!(n >= 2, "{order}: {n}");
        assert!(pinned_rules(&x, "taT").contains(&MRuleId(0)), "{order}");
        // An unbounded part is an image self-loop; it must carry the tag even when every image equals its source.
        for parts in [vec![(0, -1, "ncAny")], vec![(1, -1, "ncAny")]] {
            let all = lng_rule(vec![lng_sub(parts, vec!["M0:ncLong"])], 1);
            let x = lng_xml(&[lng_stratum(order, vec![all], &["TK", "KT"])], &[]);
            let n = lng_agree(&x, &["TK".to_string(), "KT".to_string()]);
            assert!(n >= 2, "{order} unbounded: {n}");
            assert!(
                pinned_rules(&x, "TK").contains(&MRuleId(0)),
                "{order} unbounded"
            );
        }
        let lead = lng_rule(
            vec![lng_sub(
                vec![(0, -1, "ncAny"), (1, 1, "ncCons")],
                vec!["M0:ncLong", "C1"],
            )],
            1,
        );
        let x = lng_xml(&[lng_stratum(order, vec![lead], &["TKT", "KTK"])], &[]);
        let n = lng_agree(&x, &["TKT".to_string(), "KTK".to_string()]);
        assert!(n >= 2, "{order} leading: {n}");
        assert!(
            pinned_rules(&x, "TKT").contains(&MRuleId(0)),
            "{order} leading"
        );
    }
}

#[test]
fn a_segment_class_modify_whose_image_no_member_spells_is_dropped_like_hc() {
    // Under #1895, {T, s} matches by its shared features (fc=P, fp=C), which admit `t` directly, so the image of `a` is spelled as `t` with no epsilon widening.
    for order in ["linear", "unordered"] {
        let modify = lng_rule(
            vec![lng_sub(
                vec![(0, -1, "ncAny"), (1, 1, "ncAny")],
                vec!["C0", "M1:ncTS"],
            )],
            1,
        );
        let x = lng_xml(
            &[lng_stratum(
                order,
                vec![modify],
                &["ta", "tat", "tas", "kaK"],
            )],
            &[],
        );
        let seeds: Vec<String> = ["t", "taT", "kaK", "ta", "tat", "k"]
            .map(String::from)
            .to_vec();
        let n = lng_agree(&x, &seeds);
        assert!(n >= 3, "{order}: {n}");
        let grammar = load_checked(&x);
        let mut meter = BuildMeter::default_limits();
        let (_, acct) = build_cascade(grammar, false, &mut meter).unwrap();
        assert_eq!(acct.epsilon_widened_rows, 0, "{order} {acct:?}");
    }
}

#[test]
fn a_modify_with_an_alpha_variable_agrees_with_hc() {
    for order in ["linear", "unordered"] {
        let modify = lng_rule(
            vec![lng_sub(
                vec![(0, -1, "ncAny"), (1, 1, "ncCons")],
                vec!["C0", "A1:ncLong"],
            )],
            1,
        );
        let x = lng_xml(&[lng_stratum(order, vec![modify], &LNG_ROOTS)], &[]);
        let mut seeds: Vec<String> = LNG_ROOTS.map(String::from).to_vec();
        seeds.extend(long_last(&LNG_ROOTS));
        let n = lng_agree(&x, &seeds);
        assert!(n >= 4, "{order}: {n}");
        // The variable on a lane the class does not pin: the image keeps the source's value there.
        let other = lng_rule(
            vec![lng_sub(
                vec![(0, -1, "ncAny"), (1, 1, "ncCons")],
                vec!["C0", "B1:ncLong"],
            )],
            1,
        );
        let x = lng_xml(&[lng_stratum(order, vec![other], &LNG_ROOTS)], &[]);
        let n = lng_agree(&x, &seeds);
        assert!(n >= 4, "{order} other lane: {n}");
    }
}

#[test]
fn a_modify_in_a_grammar_without_phonology_spells_its_image() {
    let x = lng_xml(&[lng_stratum("linear", vec![modify_last()], &["tat"])], &[]);
    let grammar = load_checked(&x);
    assert!(grammar.prules.is_empty());
    assert!(check_all(grammar, false).is_empty());
    let n = lng_agree(&x, &["taT".to_string(), "tat".to_string()]);
    assert!(n >= 2, "{n}");
}

#[test]
fn a_modify_image_feeds_a_later_stratum_rewrite() {
    for order in ["linear", "unordered"] {
        let x = lng_xml(
            &[
                lng_stratum(order, vec![modify_last()], &["tat", "tas", "tak"]),
                LngStratum {
                    order: "linear",
                    rules: vec![],
                    slots: vec![],
                    entries: vec![],
                    prules: vec!["prL"],
                },
            ],
            &[rewrite_rule("prL", "ncLong", "ncShort")],
        );
        let seeds: Vec<String> = ["tat", "tas", "tak", "ta", "taT", "taK"]
            .map(String::from)
            .to_vec();
        let n = lng_agree(&x, &seeds);
        assert!(n >= 3, "{order}: {n}");
    }
}

#[test]
fn modify_on_a_featureless_table_and_unbounded_reordering_stay_refused_by_name() {
    let strip = |xml: &str| {
        let mut out = String::new();
        let mut rest = xml;
        while let Some(i) = rest.find("<FeatureValue ") {
            out.push_str(&rest[..i]);
            let j = rest[i..].find("/>").expect("closed") + 2;
            rest = &rest[i + j..];
        }
        out.push_str(rest);
        out
    };
    let x = strip(&lng_xml(
        &[lng_stratum("linear", vec![modify_last()], &["tat"])],
        &[],
    ));
    let g = load_checked(&x);
    let text: Vec<String> = check_all(g, false).iter().map(|r| r.text()).collect();
    assert!(
        text.iter()
            .any(|t| t.contains("class Modify without feature lanes")),
        "{text:?}"
    );
    let reorder_unb = w9_xml(
        "linear",
        &[r(vec![sub(&[SOME, SOME], &["C1", "C0"])], 1)],
        &["ta"],
        &[],
    );
    let g = load_checked(&reorder_unb);
    let text: Vec<String> = check_all(g, false).iter().map(|r| r.text()).collect();
    assert!(
        text.iter().any(|t| t.contains("reordered unbounded parts")),
        "{text:?}"
    );
}

#[test]
fn a_copy_under_modify_writes_the_image_of_its_source() {
    // `C0 C1 M1 C2`: part 1 is read once and written twice, the second time through the image.
    let long = |c: char| match c {
        't' => Some('T'),
        'k' => Some('K'),
        'T' | 'K' => Some(c),
        _ => None,
    };
    for order in ["linear", "unordered"] {
        let rule = lng_rule(
            vec![lng_sub(
                vec![(1, 1, "ncCons"), (1, 1, "ncAny"), (0, -1, "ncAny")],
                vec!["C0", "C1", "M1:ncLong", "C2"],
            )],
            1,
        );
        let roots = ["tka", "tta", "kts", "tkak", "tat"];
        let x = lng_xml(&[lng_stratum(order, vec![rule], &roots)], &[]);
        let seeds: Vec<String> = roots
            .iter()
            .map(|root| {
                let c: Vec<char> = root.chars().collect();
                let image: String = long(c[1]).into_iter().collect();
                format!(
                    "{}{}{}{}",
                    c[0],
                    c[1],
                    image,
                    c[2..].iter().collect::<String>()
                )
            })
            .collect();
        let n = lng_agree(&x, &seeds);
        assert!(n >= 3, "{order}: {n}");
    }
}

#[test]
fn truncate_morphotactic_copy_u_builds_per_pos_components_and_completes_all_words() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "truncate-morphotactic-copy-u");
    let listed = fixture.load_words_yaml();
    let mut loaded = pg_grammar::load(&fixture.load_grammar_xml()).unwrap();
    listed.morpher.apply_to(&mut loaded);
    let grammar: std::sync::Arc<Grammar> = std::sync::Arc::new(loaded);
    assert!(check_all(&grammar, false).is_empty());

    let mut meter = BuildMeter::default_limits();
    let (layers, acct) =
        build_cascade(&grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    assert_eq!(acct.a_s, vec![(0, 2, 2)]);
    assert_eq!(acct.h_layers, 2);
    // Lex, Z, H0, Z, H1, Z, Repr
    assert_eq!(layers.layers.len(), 7);

    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let analyzer = CascadeAnalyzer::new(layers);
    let mut worst_steps = 0u64;
    let mut checked = 0usize;
    for entry in &listed.words {
        if entry.expect_skip {
            continue;
        }
        let want = hc::parse(&morpher, &grammar, &entry.word);
        let got = analyzer.analyze(&grammar, &morpher, &entry.word);
        assert_eq!(got.status, CascadeStatus::Complete, "{}", entry.word);
        worst_steps = worst_steps.max(got.proposal.arcs);
        let got_analyses: Vec<_> = got.analyses.into_iter().map(|(a, _, _)| a).collect();
        let got_outcome = outcome_of(&grammar, Status::Complete, &got_analyses);
        assert_eq!(got_outcome.multiset, want.multiset, "{}", entry.word);
        checked += 1;
    }
    assert!(checked >= 13, "checked only {checked} words");
    assert!(
        worst_steps < 1_000_000,
        "worst screen steps too high: {worst_steps}"
    );
}
