//! Templates and slots: the cascade analyzer against plain HC on small hand-written grammars.

mod cascade_fuzz;

use cascade_fuzz::hc::{self, Outcome, Status};
use pg_cascade::BuildMeter;
use pg_foma::cascade_intersect::build_cascade;
use pg_foma::differential::multiset;
use pg_foma_runtime::cascade_analyzer::{CascadeAnalyzer, CascadeStatus};
use pg_grammar::model::Grammar;

pub(crate) struct Rule {
    pub(crate) pre: &'static str,
    pub(crate) suf: &'static str,
    pub(crate) max_apps: u32,
    pub(crate) in_list: bool,
}

/// A rule that only a template slot reaches.
pub(crate) fn slot_rule(pre: &'static str, suf: &'static str) -> Rule {
    Rule {
        pre,
        suf,
        max_apps: 1,
        in_list: false,
    }
}

pub(crate) fn list_rule(pre: &'static str, suf: &'static str) -> Rule {
    Rule {
        pre,
        suf,
        max_apps: 1,
        in_list: true,
    }
}

pub(crate) struct Slot {
    pub(crate) optional: bool,
    pub(crate) rules: Vec<usize>,
}

pub(crate) fn slot(optional: bool, rules: &[usize]) -> Slot {
    Slot {
        optional,
        rules: rules.to_vec(),
    }
}

pub(crate) struct Template {
    pub(crate) is_final: bool,
    pub(crate) slots: Vec<Slot>,
}

pub(crate) struct Stratum {
    pub(crate) order: &'static str,
    pub(crate) rules: Vec<Rule>,
    pub(crate) templates: Vec<Template>,
    pub(crate) entries: Vec<&'static str>,
}

pub(crate) fn stratum(order: &'static str, rules: Vec<Rule>, templates: Vec<Template>) -> Stratum {
    Stratum {
        order,
        rules,
        templates,
        entries: vec!["ta"],
    }
}

pub(crate) fn xml(strata: &[Stratum]) -> String {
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
