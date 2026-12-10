//! Templates and slots: the cascade analyzer against plain HC on small hand-written grammars.

mod cascade_fuzz;

use cascade_fuzz::hc::{self, Outcome, Status};
use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::BuildMeter;
use pg_cascade::ReduceCaps;
use pg_foma::cascade_intersect::chain::ChainStatus;
use pg_foma::cascade_intersect::{
    build_cascade, build_cascade_passes, Accounting, OpCaps, FOMA_BUILD_UNITS,
};
use pg_foma::differential::multiset;
use pg_foma_runtime::cascade_analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_grammar::model::Grammar;

struct Rule {
    pre: &'static str,
    suf: &'static str,
    max_apps: u32,
    in_list: bool,
    /// Non-empty: an infix rule that writes these segments between two parts of the stem.
    infix: &'static str,
}

/// A rule that only a template slot reaches.
fn slot_rule(pre: &'static str, suf: &'static str) -> Rule {
    Rule {
        pre,
        suf,
        max_apps: 1,
        in_list: false,
        infix: "",
    }
}

fn list_rule(pre: &'static str, suf: &'static str) -> Rule {
    Rule {
        pre,
        suf,
        max_apps: 1,
        in_list: true,
        infix: "",
    }
}

struct Slot {
    optional: bool,
    rules: Vec<usize>,
}

fn slot(optional: bool, rules: &[usize]) -> Slot {
    Slot {
        optional,
        rules: rules.to_vec(),
    }
}

struct Template {
    is_final: bool,
    slots: Vec<Slot>,
}

struct Stratum {
    order: &'static str,
    rules: Vec<Rule>,
    templates: Vec<Template>,
    entries: Vec<&'static str>,
}

fn stratum(order: &'static str, rules: Vec<Rule>, templates: Vec<Template>) -> Stratum {
    Stratum {
        order,
        rules,
        templates,
        entries: vec!["ta"],
    }
}

fn xml(strata: &[Stratum]) -> String {
    let segments = ["a", "t", "k", "s", "m"];
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>named</Name>\
<PartsOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem>",
    );
    for j in 0..segments.len() {
        x += &format!(
            "<SymbolicFeature id=\"f{j}\"><Name>f{j}</Name><Symbols><Symbol id=\"f{j}P\">+</Symbol>\
<Symbol id=\"f{j}M\">-</Symbol></Symbols></SymbolicFeature>"
        );
    }
    x += "</PhonologicalFeatureSystem><CharacterDefinitionTable id=\"t1\"><Name>t1</Name><SegmentDefinitions>";
    for (i, rep) in segments.iter().enumerate() {
        let values: String = (0..segments.len())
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
    let (mut next_rule, mut next_entry) = (0, 0);
    for s in strata {
        let ids: Vec<String> = (0..s.rules.len())
            .map(|k| format!("mr{}", next_rule + k))
            .collect();
        let listed: Vec<&str> = ids
            .iter()
            .zip(&s.rules)
            .filter(|(_, r)| r.in_list)
            .map(|(i, _)| i.as_str())
            .collect();
        x += &format!(
            "<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"{}\" morphologicalRules=\"{}\"><Name>S</Name><MorphologicalRuleDefinitions>",
            s.order,
            listed.join(" ")
        );
        for (k, r) in s.rules.iter().enumerate() {
            let id = &ids[k];
            let ins = |t: &str| {
                if t.is_empty() {
                    String::new()
                } else {
                    format!("<InsertSegments><PhoneticShape>{t}</PhoneticShape></InsertSegments>")
                }
            };
            if !r.infix.is_empty() {
                x += &format!(
                    "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\" multipleApplication=\"{}\"><Name>{id}</Name><MorphologicalSubrules>\
<MorphologicalSubrule id=\"{id}s0\"><MorphologicalInput><PhoneticSequence id=\"{id}in0\">\
<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>\
<PhoneticSequence id=\"{id}in1\"><OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence>\
</PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index=\"{id}in0\" />{}<CopyFromInput index=\"{id}in1\" />\
</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>",
                    r.max_apps,
                    ins(r.infix)
                );
                continue;
            }
            x += &format!(
                "<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"posV\" outputPartOfSpeech=\"posV\" multipleApplication=\"{}\"><Name>{id}</Name><MorphologicalSubrules>\
<MorphologicalSubrule id=\"{id}s0\"><MorphologicalInput><PhoneticSequence id=\"{id}in0\">\
<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence>\
</PhoneticSequence></MorphologicalInput><MorphologicalOutput>{}<CopyFromInput index=\"{id}in0\" />{}</MorphologicalOutput></MorphologicalSubrule>\
</MorphologicalSubrules><MorphemeId>M{id}</MorphemeId></MorphologicalRule>",
                r.max_apps,
                ins(r.pre),
                ins(r.suf)
            );
        }
        x += "</MorphologicalRuleDefinitions>";
        if !s.templates.is_empty() {
            x += "<AffixTemplates>";
            for (n, t) in s.templates.iter().enumerate() {
                x += &format!("<AffixTemplate final=\"{}\"><Name>t{n}</Name>", t.is_final);
                for (m, sl) in t.slots.iter().enumerate() {
                    let rules: Vec<&str> = sl.rules.iter().map(|&k| ids[k].as_str()).collect();
                    x += &format!(
                        "<Slot optional=\"{}\" morphologicalRules=\"{}\"><Name>s{m}</Name></Slot>",
                        sl.optional,
                        rules.join(" ")
                    );
                }
                x += "</AffixTemplate>";
            }
            x += "</AffixTemplates>";
        }
        x += "<LexicalEntries>";
        for text in &s.entries {
            let id = format!("e{next_entry}");
            next_entry += 1;
            x += &format!(
                "<LexicalEntry id=\"{id}\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"{id}a0\"><PhoneticShape>{text}</PhoneticShape></Allomorph></Allomorphs>\
<MorphemeId>R{id}</MorphemeId></LexicalEntry>"
            );
        }
        x += "</LexicalEntries></Stratum>";
        next_rule += s.rules.len();
    }
    x += "</Strata></Language></HermitCrabInput>";
    x
}

fn outcome_of(grammar: &Grammar, status: Status, analyses: &[pg_parse::WordAnalysis]) -> Outcome {
    Outcome {
        status,
        multiset: multiset(analyses, grammar).unwrap_or_default(),
    }
}

/// Cascade and plain HC give the same multiset on every word; returns HC's analysis count per word.
fn agree_with(xml: &str, always_enforce: bool, words: &[&str]) -> Vec<usize> {
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    )));
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(2_000_000)
        .with_always_enforce_final_templates(Some(always_enforce))
        .build(grammar.clone());
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let analyzer = CascadeAnalyzer::new(layers);
    let mut counts = Vec::new();
    for w in words {
        let want = hc::parse(&morpher, grammar, w);
        let got = analyzer.analyze(grammar, &morpher, w);
        assert_eq!(got.status, CascadeStatus::Complete, "{w:?}");
        let analyses: Vec<_> = got.analyses.into_iter().map(|(a, _, _)| a).collect();
        let got = outcome_of(grammar, Status::Complete, &analyses);
        assert_eq!(got.multiset, want.multiset, "word {w:?}");
        counts.push(want.analysis_count());
    }
    counts
}

/// Every word over `a`, `k`, `s`, `m` up to `len` after the root, with a prefix `m`, `k` or none.
fn around(root: &str, len: usize) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut frontier = vec![String::new()];
    for _ in 0..len {
        let mut next = Vec::new();
        for w in &frontier {
            for c in ["a", "k", "s", "m"] {
                next.push(format!("{w}{c}"));
            }
        }
        words.extend(next.iter().cloned());
        frontier = next;
    }
    let mut out = Vec::new();
    for pre in ["", "m", "k", "mk"] {
        for suf in &words {
            out.push(format!("{pre}{root}{suf}"));
        }
    }
    out
}

fn agree_around_roots(xml: &str, always_enforce: bool, roots: &[&str], len: usize) -> Vec<usize> {
    let words: Vec<String> = roots.iter().flat_map(|r| around(r, len)).collect();
    let refs: Vec<&str> = words.iter().map(String::as_str).collect();
    agree_with(xml, always_enforce, &refs)
}

fn agree_around_ta(xml: &str, always_enforce: bool, len: usize) -> usize {
    let counts = agree_around_roots(xml, always_enforce, &["ta"], len);
    counts.iter().filter(|&&c| c > 0).count()
}

#[test]
fn slots_of_a_linear_template_apply_in_slot_order_and_each_may_be_skipped() {
    let t = Template {
        is_final: true,
        slots: vec![slot(true, &[0]), slot(true, &[1]), slot(true, &[2])],
    };
    let x = xml(&[stratum(
        "linear",
        vec![slot_rule("", "k"), slot_rule("", "s"), slot_rule("", "m")],
        vec![t],
    )]);
    let analysed = agree_around_ta(&x, false, 3);
    assert!(analysed >= 1, "{analysed}");
}

#[test]
fn a_required_slot_is_skipped_by_no_hc_analysis_and_the_cascade_still_agrees() {
    let t = Template {
        is_final: true,
        slots: vec![slot(true, &[0]), slot(false, &[1]), slot(true, &[2])],
    };
    let x = xml(&[stratum(
        "linear",
        vec![slot_rule("", "k"), slot_rule("", "s"), slot_rule("", "m")],
        vec![t],
    )]);
    let analysed = agree_around_ta(&x, false, 3);
    assert!(analysed >= 4, "{analysed}");
}

#[test]
fn prefix_and_suffix_slots_in_one_template_agree_in_both_orders() {
    for order in ["linear", "unordered"] {
        let t = Template {
            is_final: true,
            slots: vec![slot(true, &[0]), slot(true, &[1]), slot(false, &[2])],
        };
        let x = xml(&[stratum(
            order,
            vec![slot_rule("m", ""), slot_rule("", "k"), slot_rule("k", "")],
            vec![t],
        )]);
        let analysed = agree_around_ta(&x, false, 2);
        assert!(analysed >= 2, "{order}: {analysed}");
    }
}

#[test]
fn a_slot_with_two_rules_and_two_templates_of_one_stratum_agree() {
    for order in ["linear", "unordered"] {
        let t0 = Template {
            is_final: true,
            slots: vec![slot(true, &[0, 1]), slot(true, &[2])],
        };
        let t1 = Template {
            is_final: true,
            slots: vec![slot(false, &[2, 3])],
        };
        let x = xml(&[stratum(
            order,
            vec![
                slot_rule("", "k"),
                slot_rule("", "s"),
                slot_rule("", "m"),
                slot_rule("m", ""),
            ],
            vec![t0, t1],
        )]);
        let analysed = agree_around_ta(&x, false, 3);
        assert!(analysed >= 6, "{order}: {analysed}");
    }
}

#[test]
fn a_rule_in_the_stratum_list_and_in_a_slot_applies_in_both_places() {
    for order in ["linear", "unordered"] {
        let t = Template {
            is_final: true,
            slots: vec![slot(true, &[0]), slot(true, &[1])],
        };
        let x = xml(&[stratum(
            order,
            vec![list_rule("", "k"), list_rule("", "s")],
            vec![t],
        )]);
        let analysed = agree_around_ta(&x, false, 4);
        assert!(analysed >= 4, "{order}: {analysed}");
    }
}

/// Two strata (plan TEST 8): the template ends the last stratum, so a non-final one refuses words.
fn two_strata(order: &'static str, template_final: bool) -> String {
    let t = Template {
        is_final: template_final,
        slots: vec![slot(true, &[0]), slot(false, &[1])],
    };
    let s0 = stratum(order, vec![list_rule("", "m")], vec![]);
    let mut s1 = stratum(
        order,
        vec![slot_rule("", "k"), slot_rule("", "s"), list_rule("m", "")],
        vec![t],
    );
    s1.entries = vec!["ka"];
    xml(&[s0, s1])
}

#[test]
fn final_and_non_final_templates_agree_with_and_without_always_enforce() {
    let mut runs = Vec::new();
    for order in ["linear", "unordered"] {
        for template_final in [true, false] {
            for always_enforce in [false, true] {
                let x = two_strata(order, template_final);
                let counts = agree_around_roots(&x, always_enforce, &["ta", "ka"], 3);
                runs.push(((order, template_final, always_enforce), counts));
            }
        }
    }
    // Final and non-final grammars must differ in what HC analyses.
    for ((order, template_final, enforce), counts) in &runs {
        let analysed = counts.iter().filter(|&&c| c > 0).count();
        if *template_final {
            assert!(analysed >= 8, "{order} enforce {enforce}: {analysed}");
        } else {
            assert_eq!(analysed, 0, "{order} enforce {enforce}");
        }
    }
    assert!(runs.iter().any(|(_, c)| *c != runs[0].1));
}

// Template chains in an Unordered stratum (#1083): the screen is a superset of HC, and tighter than the pool.

struct Screened1 {
    word: String,
    screen: Screened,
    hc: usize,
}

/// The screen's answer and HC's analysis count for every word, and the build's accounting.
fn screen_rows(xml: &str, pass_cap: usize, words: &[String]) -> (Vec<Screened1>, Accounting) {
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    )));
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(2_000_000)
        .build(grammar.clone());
    let mut meter = BuildMeter::default_limits();
    let (layers, acct) = build_cascade_passes(
        grammar,
        false,
        &mut meter,
        FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        pass_cap,
    )
    .unwrap_or_else(|e| panic!("{}", e.text()));
    let analyzer = CascadeAnalyzer::new(layers);
    let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
    let refs = reduced.refs();
    let mut screen = Screen::new(&refs, ScreenCaps::default());
    let mut rows = Vec::new();
    for w in words {
        let ids = &analyzer.layers().char_ids;
        let tokens: Vec<u32> = pg_grammar::nfd::nfd(w).chars().map(|c| ids[&c]).collect();
        let hc = hc::parse(&morpher, grammar, w).analysis_count();
        rows.push(Screened1 {
            word: w.clone(),
            screen: screen.screen(&tokens),
            hc,
        });
    }
    (rows, acct)
}

/// No word HC analyses may be screened out; returns how many words HC analyses.
fn assert_superset(rows: &[Screened1]) -> usize {
    let mut accepted = 0;
    for r in rows {
        if r.hc > 0 {
            accepted += 1;
            assert!(
                matches!(r.screen, Screened::Yes),
                "HC analyses {:?} but the screen says {:?}",
                r.word,
                r.screen
            );
        }
    }
    accepted
}

fn yes(rows: &[Screened1], word: &str) -> bool {
    let r = rows.iter().find(|r| r.word == word).expect(word);
    matches!(r.screen, Screened::Yes)
}

fn words_around(root: &str, len: usize) -> Vec<String> {
    around(root, len)
}

fn chained(acct: &Accounting) -> Option<usize> {
    match acct.template_chains.first().map(|c| &c.status) {
        Some(ChainStatus::Chained { passes, .. }) => Some(*passes),
        _ => None,
    }
}

fn reason(acct: &Accounting) -> Option<&'static str> {
    match acct.template_chains.first().map(|c| &c.status) {
        Some(ChainStatus::Fallback { reason, .. }) => Some(*reason),
        _ => None,
    }
}

/// A non-final template A (`k`), a non-template rule (`m`), a final template B (`s`): HC reads `takms` as two passes.
fn two_pass_grammar() -> String {
    let a = Template {
        is_final: false,
        slots: vec![slot(true, &[0])],
    };
    let b = Template {
        is_final: true,
        slots: vec![slot(true, &[2])],
    };
    xml(&[stratum(
        "unordered",
        vec![slot_rule("", "k"), list_rule("", "m"), slot_rule("", "s")],
        vec![a, b],
    )])
}

#[test]
fn a_two_pass_reading_survives_the_chains() {
    let x = two_pass_grammar();
    let (rows, acct) = screen_rows(&x, 6, &words_around("ta", 4));
    assert!(yes(&rows, "takms"));
    assert!(rows.iter().find(|r| r.word == "takms").unwrap().hc > 0);
    assert!(assert_superset(&rows) >= 4);
    assert_eq!(chained(&acct), Some(2), "{:?}", acct.template_chains);
}

#[test]
fn chains_reject_a_slot_order_and_a_slot_repeat_no_template_can_make() {
    let t = Template {
        is_final: true,
        slots: vec![slot(true, &[0]), slot(true, &[1])],
    };
    let x = xml(&[stratum(
        "unordered",
        vec![slot_rule("", "k"), slot_rule("", "s")],
        vec![t],
    )]);
    let (rows, acct) = screen_rows(&x, 6, &words_around("ta", 3));
    assert!(assert_superset(&rows) >= 4);
    assert_eq!(chained(&acct), Some(1), "{:?}", acct.template_chains);
    assert!(yes(&rows, "taks") && yes(&rows, "tak") && yes(&rows, "tas") && yes(&rows, "ta"));
    assert!(!yes(&rows, "task"), "slot 1 before slot 0");
    assert!(!yes(&rows, "takk"), "slot 0 twice in one pass");
}

#[test]
fn a_template_no_stem_can_open_is_left_out() {
    let t = Template {
        is_final: true,
        slots: vec![slot(true, &[0])],
    };
    let live = Template {
        is_final: true,
        slots: vec![slot(true, &[1])],
    };
    let x = xml(&[stratum(
        "unordered",
        vec![slot_rule("", "k"), slot_rule("", "s")],
        vec![t, live],
    )])
    .replace(
        "<AffixTemplate final=\"true\"><Name>t0</Name>",
        "<AffixTemplate final=\"true\" requiredPartsOfSpeech=\"posN\"><Name>t0</Name>",
    )
    .replace(
        "<PartsOfSpeech>",
        "<PartsOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech>",
    );
    let (rows, acct) = screen_rows(&x, 6, &words_around("ta", 2));
    assert!(assert_superset(&rows) >= 2);
    assert_eq!(acct.gated_templates.len(), 1);
    assert!(yes(&rows, "tas"));
    assert!(
        !yes(&rows, "tak"),
        "the gated template's slot rule is not pooled"
    );
}

#[test]
fn a_k_cap_hit_falls_back_to_the_pooled_shape_and_never_says_no() {
    let x = two_pass_grammar();
    let (rows, acct) = screen_rows(&x, 1, &words_around("ta", 4));
    assert_eq!(reason(&acct), Some("k-cap"), "{:?}", acct.template_chains);
    assert!(assert_superset(&rows) >= 4);
    assert!(yes(&rows, "takms"));
}

#[test]
fn an_interior_slot_rule_makes_the_stratum_fall_back() {
    let t = Template {
        is_final: true,
        slots: vec![slot(true, &[0]), slot(true, &[1]), slot(true, &[2])],
    };
    let mut infix = slot_rule("", "");
    infix.infix = "m";
    let x = xml(&[stratum(
        "unordered",
        vec![slot_rule("", "k"), infix, slot_rule("", "s")],
        vec![t],
    )]);
    let (rows, acct) = screen_rows(&x, 6, &words_around("ta", 3));
    assert_eq!(
        reason(&acct),
        Some("interior-slot"),
        "{:?}",
        acct.template_chains
    );
    assert!(assert_superset(&rows) >= 4);
}

#[test]
fn an_interior_rule_before_the_final_pass_still_reaches_the_pass() {
    // K = 1 and one interior rule: HC may infix the stem and then apply the final template, so the pass must be allowed after the interior layer.
    let t = Template {
        is_final: true,
        slots: vec![slot(true, &[1])],
    };
    let mut infix = list_rule("", "");
    infix.infix = "m";
    let x = xml(&[stratum(
        "unordered",
        vec![infix, slot_rule("", "s")],
        vec![t],
    )]);
    let mut words = words_around("ta", 2);
    words.extend(["tma", "tmas", "tmaa", "tmmas", "tmasa"].map(String::from));
    let (rows, acct) = screen_rows(&x, 6, &words);
    assert_eq!(chained(&acct), Some(1), "{:?}", acct.template_chains);
    let accepted = assert_superset(&rows);
    assert!(accepted >= 2, "{accepted}");
    assert!(
        rows.iter().any(|r| r.word == "tmas" && r.hc > 0),
        "infix then the final pass; HC accepts {:?}",
        rows.iter()
            .filter(|r| r.hc > 0)
            .map(|r| r.word.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_non_final_pass_a_clitic_rule_then_a_second_pass_survives() {
    let a = Template {
        is_final: false,
        slots: vec![slot(true, &[0])],
    };
    let b = Template {
        is_final: true,
        slots: vec![slot(true, &[2])],
    };
    let x = xml(&[stratum(
        "unordered",
        vec![slot_rule("", "k"), list_rule("", "m"), slot_rule("", "s")],
        vec![a, b],
    )])
    .replace(
        "id=\"mr1\" requiredPartsOfSpeech",
        "id=\"mr1\" isCliticRule=\"true\" requiredPartsOfSpeech",
    );
    let (rows, _) = screen_rows(&x, 6, &words_around("ta", 4));
    assert_superset(&rows);
    assert!(yes(&rows, "takms"));
}

#[test]
fn a_rule_applied_twice_across_two_passes_survives() {
    let a = Template {
        is_final: false,
        slots: vec![slot(true, &[0])],
    };
    let b = Template {
        is_final: true,
        slots: vec![slot(true, &[0])],
    };
    let mut twice = slot_rule("", "k");
    twice.max_apps = 2;
    let x = xml(&[stratum(
        "unordered",
        vec![twice, list_rule("", "m")],
        vec![a, b],
    )]);
    let (rows, _) = screen_rows(&x, 6, &words_around("ta", 4));
    assert_superset(&rows);
}

#[test]
fn passes_are_counted_per_stratum() {
    let t = Template {
        is_final: false,
        slots: vec![slot(true, &[0])],
    };
    let u = Template {
        is_final: true,
        slots: vec![slot(true, &[0])],
    };
    let s0 = stratum(
        "unordered",
        vec![slot_rule("", "k"), list_rule("", "m")],
        vec![t],
    );
    let mut s1 = stratum("unordered", vec![slot_rule("", "s")], vec![u]);
    s1.entries = vec!["ka"];
    let x = xml(&[s0, s1]);
    let (rows, acct) = screen_rows(&x, 6, &words_around("ta", 3));
    assert_superset(&rows);
    let passes: Vec<usize> = acct
        .template_chains
        .iter()
        .filter_map(|c| match c.status {
            ChainStatus::Chained { passes, .. } => Some(passes),
            _ => None,
        })
        .collect();
    assert_eq!(passes, vec![2, 1], "{:?}", acct.template_chains);
}

#[test]
fn interior_rules_before_two_passes_need_a_pass_layer_each() {
    // Infix twice, then a non-final pass, then a final pass: four events, so four pass zones.
    let a = Template {
        is_final: false,
        slots: vec![slot(true, &[0])],
    };
    let b = Template {
        is_final: true,
        slots: vec![slot(true, &[1])],
    };
    let mut infix = list_rule("", "");
    infix.infix = "m";
    infix.max_apps = 2;
    let x = xml(&[stratum(
        "unordered",
        vec![slot_rule("", "k"), slot_rule("", "s"), infix],
        vec![a, b],
    )]);
    let mut words = vec![String::from("t")];
    let mut frontier = words.clone();
    for _ in 0..5 {
        let mut next = Vec::new();
        for w in &frontier {
            for c in ["a", "k", "s", "m"] {
                next.push(format!("{w}{c}"));
            }
        }
        words.extend(next.iter().cloned());
        frontier = next;
    }
    let (rows, acct) = screen_rows(&x, 6, &words);
    assert_eq!(chained(&acct), Some(2), "{:?}", acct.template_chains);
    assert!(assert_superset(&rows) > 0);
    assert!(
        rows.iter().any(|r| r.word == "tammks" && r.hc > 0),
        "HC accepts {:?}",
        rows.iter()
            .filter(|r| r.hc > 0)
            .map(|r| r.word.as_str())
            .collect::<Vec<_>>()
    );
}
