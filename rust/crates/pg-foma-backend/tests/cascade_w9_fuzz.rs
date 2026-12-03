//! W9: interior rules in both schedules, the cascade analyzer against plain HC over generated grammars.

mod cascade_fuzz;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};

use cascade_fuzz::features::Feature;
use cascade_fuzz::gate::{run, Admission, Candidate, GateConfig, Report};
use cascade_fuzz::gen::Generated;
use cascade_fuzz::hc::{self, Outcome, ReadoutMode, Status};
use pg_foma::cascade_intersect::{build_cascade, check_all, Accounting};
use pg_foma::differential::multiset;
use pg_foma_runtime::cascade::analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_foma_runtime::cascade::BuildMeter;
use pg_foma_runtime::confirm::{confirm_pin_groups, PinGroup};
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
    grammar: &'static Grammar,
    morpher: Morpher<'static>,
    admission: Admission,
    analyzer: Option<CascadeAnalyzer>,
    accounting: Option<Accounting>,
}

impl CascadeCandidate {
    fn build(generated: &Generated) -> Result<Self, String> {
        let grammar: &'static Grammar = Box::leak(Box::new(hc::load(generated)?));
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
            let text = refusals
                .iter()
                .map(|r| r.text())
                .collect::<Vec<_>>()
                .join(" | ");
            if NAMED.iter().any(|n| text.contains(n)) {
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

#[test]
fn the_cascade_agrees_with_plain_hc_on_the_w9_feature_set() {
    let mut cfg = GateConfig::from_env_scaled();
    // The coverage floors below hold for the full seed count only; a small run checks agreement alone.
    let full = cfg.is_full();
    cfg.min_inbound_grammars_per_feature = 0;
    cfg.min_applied_words_per_feature = 0;
    let (min_inbound, min_applied) = (2, 3);
    let report = run(&cfg, CascadeCandidate::build);
    assert_green(&report);
    assert!(report.t2_checked > 0 || cfg.seeds < 20, "no T2 word ran");
    if full {
        for f in W9_FEATURES {
            let c = report.per_feature.get(&f).cloned().unwrap_or_default();
            // Phonology applies to no word through a rule tag the report counts.
            let applied = if f == Feature::PhonologyInSeveralStrata {
                0
            } else {
                min_applied
            };
            assert!(
                c.inbound_grammars >= min_inbound && c.applied_words >= applied,
                "{f:?}: {c:?}"
            );
        }
        assert!(report.inbound > 0 && report.words_with_analysis > 0);
        let private = PRIVATE_ROW_GRAMMARS.load(Ordering::Relaxed);
        assert!(
            private > 0,
            "no admitted grammar had an interior rule read a closure row beyond the table"
        );
        println!("grammars whose interior rules read a private closure row: {private}");
    }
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

fn load_checked(xml: &str) -> &'static Grammar {
    Box::leak(Box::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    ))
}

/// Cascade and plain HC give the same multiset on every word; returns how many words HC analysed.
fn agree(xml: &str, words: &[&str]) -> usize {
    let grammar = load_checked(xml);
    let morpher = Morpher::new(grammar, 2_000_000);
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
    let err = build_cascade(g, false, &mut meter).err().expect("refused");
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
        let morpher = Morpher::new(grammar, 2_000_000);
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
        let morpher = Morpher::new(grammar, 2_000_000);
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
