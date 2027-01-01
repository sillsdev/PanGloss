//! The subrules of one rewrite rule are un-applied in rounds until a round adds nothing, so a subrule that needed a later one undone first is not skipped. Expected roots are forward generation (hc.dll); hc.dll's own analysis misses them (sillsdev/machine#701).

use pg_grammar_model::model::{PRuleId, PhonRuleDef};
use pg_parse::{Morpher, ParseOptions, ParseOutcome, ParseRun};
use pg_rules::cache::RuleCache;
use pg_rules::rewrite::analysis::{analyze_cached_traced, analyze_traced, analyze_with};
use pg_rules::shape_feat::segment_with_features;
use pg_rules::trace::{TraceSink, TreeTraceSink};
use std::collections::BTreeSet;
use std::sync::Arc;

const DELETION_THEN_CHANGE: &str = include_str!("data/subrule-rounds/deletion-then-change.xml");
const CHANGE_THEN_CHANGE: &str = include_str!("data/subrule-rounds/change-then-change.xml");
const DELETION_RUNS_ONCE: &str = include_str!("data/subrule-rounds/deletion-runs-once.xml");

const SELF_FEEDING: &str = include_str!("data/subrule-rounds/self-feeding.xml");

fn morpher(xml: &str) -> Morpher {
    let g = Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    Morpher::new(g, usize::MAX)
}

fn readings(outcome: &ParseOutcome) -> BTreeSet<String> {
    outcome.analyses.iter().map(|(m, _)| m.clone()).collect()
}

fn traced(m: &Morpher, word: &str) -> (ParseOutcome, TreeTraceSink) {
    let sink = TreeTraceSink::new();
    let run = ParseRun::default().trace(&sink);
    let outcome = m.parse_word_run(word, &ParseOptions::default(), &run).0;
    (outcome, sink)
}

#[test]
fn a_deletion_is_found_after_a_later_subrule_is_undone() {
    let outcome = morpher(DELETION_THEN_CHANGE).parse_word("bbb");
    assert_eq!(readings(&outcome), BTreeSet::from(["r.aaba".to_string()]));
}

#[test]
fn a_change_is_found_after_a_later_subrule_is_undone() {
    let outcome = morpher(CHANGE_THEN_CHANGE).parse_word("зи");
    assert_eq!(readings(&outcome), BTreeSet::from(["r.aa".to_string()]));
}

#[test]
fn an_observed_parse_reads_and_spends_the_same_as_a_plain_one() {
    for (xml, word) in [
        (DELETION_THEN_CHANGE, "bbb"),
        (CHANGE_THEN_CHANGE, "зи"),
        (DELETION_RUNS_ONCE, "bb"),
        (SELF_FEEDING, "ab"),
    ] {
        let m = morpher(xml);
        let plain = m.parse_word_opts(word, &ParseOptions::default());
        let (observed, _) = traced(&m, word);
        assert_eq!(plain.analyses, observed.analyses, "{word}");
        assert_eq!(plain.work_steps, observed.work_steps, "{word}: same work");
    }
}

/// With the pruning off a deletion adds a copy each time it runs, so a second run would show.
#[test]
fn a_deletion_that_changed_the_shape_does_not_run_in_a_later_round() {
    let g = pg_grammar::load(DELETION_RUNS_ONCE).expect("the grammar loads");
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("a rewrite rule")
    };
    let shape = segment_with_features(&g, &g.char_tables[0], "bb").expect("segments");
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = analyze_traced(&g, PRuleId(0), rule, &shape, None, &sink, root, false);
    let events: Vec<i32> = sink
        .node(root)
        .children
        .iter()
        .map(|&c| sink.node(c))
        .filter(|n| n.failure_reason.is_none())
        .filter_map(|n| n.subrule_index)
        .collect();
    assert_eq!(events.iter().filter(|&&i| i == 0).count(), 1, "{events:?}");
    // The two segments and one restored `a` after each.
    assert_eq!(out[0].len(), shape.len() + 2);
}

#[test]
fn a_traced_unapplication_gives_the_untraced_shape_on_every_path() {
    for (xml, word) in [
        (SELF_FEEDING, "ab"),
        (DELETION_THEN_CHANGE, "bbb"),
        (CHANGE_THEN_CHANGE, "зи"),
    ] {
        let g = pg_grammar::load(xml).expect("the grammar loads");
        let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
            panic!("a rewrite rule")
        };
        let cache = RuleCache::build(&g);
        let shape = segment_with_features(&g, &g.char_tables[0], word).expect("segments");
        let (per_call, cached) = (TreeTraceSink::new(), TreeTraceSink::new());
        let (a, b) = (per_call.generate_words(), cached.generate_words());
        let plain = analyze_with(&g, rule, &shape, None, true);
        let traced = analyze_traced(&g, PRuleId(0), rule, &shape, None, &per_call, a, true);
        let id = PRuleId(0);
        let from_cache =
            analyze_cached_traced(&g, id, rule, &shape, &cache, None, &cached, b, true, false);
        assert!(!plain.is_empty(), "{word}: the rule un-applies");
        assert_eq!(plain, traced, "{word}");
        assert_eq!(plain, from_cache, "{word}");
        let events = |sink: &TreeTraceSink, root| -> Vec<_> {
            let children = sink.node(root).children;
            let nodes = children.iter().map(|&c| sink.node(c));
            nodes
                .map(|n| (n.subrule_index, n.failure_reason, n.output.map(|w| w.shape)))
                .collect()
        };
        assert_eq!(events(&per_call, a), events(&cached, b), "{word}");
    }
}

fn pair_grammar(mode: &str, lhs: &str, subrules: &str, roots: &[&str]) -> String {
    let segs = |s: &str| {
        s.chars()
            .map(|c| format!(r#"<Segment segment="c_{c}"/>"#))
            .collect::<String>()
    };
    let entries: String = roots
        .iter()
        .map(|r| {
            format!(
                r#"<LexicalEntry id="e_{r}" partOfSpeech="v"><Allomorphs><Allomorph id="a_{r}"><PhoneticShape>{r}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r.{r}</MorphemeId></LexicalEntry>"#
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Pair</Name><PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem><SymbolicFeature id="f"><Name>f</Name><Symbols><Symbol id="fP">+</Symbol><Symbol id="fM">-</Symbol></Symbols></SymbolicFeature><SymbolicFeature id="g"><Name>g</Name><Symbols><Symbol id="gP">+</Symbol><Symbol id="gM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem><CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions><SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition><SegmentDefinition id="c_b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition><SegmentDefinition id="c_c"><Representations><Representation>c</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition><SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition></SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bdry"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions><PhonologicalRule id="P1" multipleApplicationOrder="{mode}"><Name>P1</Name><PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput><PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRuleOrder="linear" phonologicalRules="P1"><Name>S1</Name><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        segs(lhs)
    )
}

fn subrule(rhs: &str, left: Option<&str>, right: Option<&str>) -> String {
    let seq = |s: &str| {
        s.chars()
            .map(|c| format!(r#"<Segment segment="c_{c}"/>"#))
            .collect::<String>()
    };
    let l = left
        .map(|s| {
            if s == "#" {
                r#"<LeftEnvironment><PhoneticTemplate initialBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></LeftEnvironment>"#.to_string()
            } else {
                format!(r#"<LeftEnvironment><PhoneticTemplate><PhoneticSequence>{}</PhoneticSequence></PhoneticTemplate></LeftEnvironment>"#, seq(s))
            }
        })
        .unwrap_or_default();
    let r = right
        .map(|s| {
            if s == "#" {
                r#"<RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment>"#.to_string()
            } else {
                format!(r#"<RightEnvironment><PhoneticTemplate><PhoneticSequence>{}</PhoneticSequence></PhoneticTemplate></RightEnvironment>"#, seq(s))
            }
        })
        .unwrap_or_default();
    let env = if l.is_empty() && r.is_empty() {
        String::new()
    } else {
        format!(r#"<Environment>{l}{r}</Environment>"#)
    };
    format!(
        r#"<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>{env}</PhonologicalSubrule>"#,
        seq(rhs)
    )
}

fn bounded_morpher(xml: &str, cap: usize) -> Morpher {
    let g = Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    Morpher::new(g, cap)
}

#[test]
fn expansion_with_self_feeding_deletion_finishes_within_a_tight_work_cap() {
    let el_dl = pair_grammar(
        "leftToRightIterative",
        "a",
        &format!(
            "{}{}",
            subrule("dd", Some("b"), None),
            subrule("", Some("a"), None)
        ),
        &["ba", "baa", "baaa", "a", "aa", "b"],
    );
    let m = bounded_morpher(&el_dl, 10_000);
    let outcome = m.parse_word("bdd");
    assert!(
        !outcome.capped,
        "EL_DL spun to work cap ({} steps)",
        outcome.work_steps
    );
    assert_eq!(readings(&outcome), BTreeSet::from(["r.ba".to_string()]));
}

#[test]
fn self_feeding_deletion_before_expansion_keeps_every_reading_and_terminates() {
    let dl_el_b = pair_grammar(
        "leftToRightIterative",
        "a",
        &format!(
            "{}{}",
            subrule("", Some("a"), None),
            subrule("db", Some("b"), None)
        ),
        &["ba", "baa", "baaa", "bda"],
    );
    let dl_el_14 = pair_grammar(
        "leftToRightIterative",
        "a",
        &format!(
            "{}{}",
            subrule("", Some("a"), None),
            subrule("db", None, Some("a"))
        ),
        &["aa", "aaa", "aaaa", "a", "dba", "da"],
    );
    for (xml, word, expected) in [
        (dl_el_b.as_str(), "bdb", &["r.ba"][..]),
        (dl_el_14.as_str(), "dba", &["r.aa", "r.dba"][..]),
    ] {
        let m = bounded_morpher(xml, 10_000);
        let outcome = m.parse_word(word);
        assert!(
            !outcome.capped,
            "{word} spun to work cap ({} steps)",
            outcome.work_steps
        );
        let expected: BTreeSet<String> = expected.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(readings(&outcome), expected, "{word}");
        let (observed, _) = traced(&m, word);
        assert_eq!(outcome.analyses, observed.analyses, "{word}");
        assert_eq!(outcome.work_steps, observed.work_steps, "{word}");
    }
}

#[test]
fn merge_with_self_feeding_deletion_terminates_and_matches_observed_work() {
    let merge_d = pair_grammar(
        "leftToRightIterative",
        "aa",
        &format!(
            "{}{}",
            subrule("d", None, None),
            subrule("", Some("a"), None)
        ),
        &["aa", "aaa", "aaaa", "d", "da"],
    );
    let merge_a = pair_grammar(
        "leftToRightIterative",
        "aa",
        &format!(
            "{}{}",
            subrule("a", None, None),
            subrule("", Some("a"), None)
        ),
        &["aa", "aaa", "aaaa", "a"],
    );
    for (xml, word, expected) in [
        (merge_d.as_str(), "d", &["r.aa", "r.d"][..]),
        (merge_a.as_str(), "a", &["r.a", "r.aa"][..]),
    ] {
        let m = bounded_morpher(xml, 10_000);
        let outcome = m.parse_word(word);
        assert!(
            !outcome.capped,
            "{word} spun to work cap ({} steps)",
            outcome.work_steps
        );
        let expected: BTreeSet<String> = expected.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(readings(&outcome), expected, "{word}");
        let (observed, _) = traced(&m, word);
        assert_eq!(outcome.analyses, observed.analyses, "{word}");
        // Tree tracing disables pre-synthesis length pruning so the trace keeps the unpruned search tree.
        assert!(
            outcome.work_steps <= observed.work_steps,
            "{word}: {} > {}",
            outcome.work_steps,
            observed.work_steps
        );
    }
}

#[test]
fn narrow_chain_with_self_feeding_deletion_keeps_later_deletion_reading() {
    let xml = pair_grammar(
        "simultaneous",
        "a",
        &format!(
            "{}{}{}",
            subrule("", Some("a"), Some("a")),
            subrule("db", None, Some("a")),
            subrule("dc", None, Some("#"))
        ),
        &["a", "aa", "aaa", "aaaa"],
    );
    let m = bounded_morpher(&xml, 10_000);
    let outcome = m.parse_word("dbdc");
    assert!(
        !outcome.capped,
        "dbdc spun to work cap ({} steps)",
        outcome.work_steps
    );
    assert_eq!(
        readings(&outcome),
        BTreeSet::from([
            "r.aa".to_string(),
            "r.aaa".to_string(),
            "r.aaaa".to_string()
        ])
    );
}

fn alpha_one_to_two_grammar(mode: &str, roots: &[&str]) -> String {
    let entries: String = roots
        .iter()
        .map(|r| {
            format!(
                r#"<LexicalEntry id="e_{r}" partOfSpeech="v"><Allomorphs><Allomorph id="a_{r}"><PhoneticShape>{r}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r.{r}</MorphemeId></LexicalEntry>"#
            )
        })
        .collect();
    let sym = r#"<SimpleContext naturalClass="ncAny"><AlphaVariables><AlphaVariable variableFeature="vf"/></AlphaVariables></SimpleContext>"#;
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Pair</Name><PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem><SymbolicFeature id="f"><Name>f</Name><Symbols><Symbol id="fP">+</Symbol><Symbol id="fM">-</Symbol></Symbols></SymbolicFeature><SymbolicFeature id="g"><Name>g</Name><Symbols><Symbol id="gP">+</Symbol><Symbol id="gM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem><CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions><SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition><SegmentDefinition id="c_b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition><SegmentDefinition id="c_c"><Representations><Representation>c</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition><SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition></SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bdry"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions><PhonologicalRule id="P1" multipleApplicationOrder="{mode}"><Name>P1</Name><VariableFeatures><VariableFeature id="vf" name="alpha" phonologicalFeature="f"/></VariableFeatures><PhoneticInput><PhoneticSequence>{sym}</PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence>{sym}</PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_d"/><Segment segment="c_d"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRuleOrder="linear" phonologicalRules="P1"><Name>S1</Name><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#
    )
}

#[test]
fn alpha_expansion_with_self_feeding_deletion_terminates_without_mixed_match_spin() {
    for mode in ["leftToRightIterative", "simultaneous"] {
        let xml = alpha_one_to_two_grammar(mode, &["d", "dd", "aa"]);
        let m = bounded_morpher(&xml, 10_000);
        let outcome = m.parse_word("dd");
        assert!(
            !outcome.capped,
            "{mode} alpha 1->2 spun to work cap ({} steps)",
            outcome.work_steps
        );
        assert!(
            readings(&outcome).contains("r.d"),
            "{mode}: {:?}",
            readings(&outcome)
        );
        let (observed, _) = traced(&m, "dd");
        assert_eq!(outcome.analyses, observed.analyses, "{mode}");
        assert_eq!(outcome.work_steps, observed.work_steps, "{mode}");
    }
}

#[test]
fn three_to_two_merge_with_self_feeding_deletion_terminates_in_both_orders() {
    let del_first = pair_grammar(
        "leftToRightIterative",
        "aaa",
        &format!(
            "{}{}",
            subrule("", Some("a"), None),
            subrule("aa", None, None)
        ),
        &["a", "aa", "aaa"],
    );
    let merge_first = pair_grammar(
        "leftToRightIterative",
        "aaa",
        &format!(
            "{}{}",
            subrule("aa", None, None),
            subrule("", Some("a"), None)
        ),
        &["a", "aa", "aaa"],
    );
    for (label, xml) in [("del_first", del_first), ("merge_first", merge_first)] {
        let m = bounded_morpher(&xml, 10_000);
        let outcome = m.parse_word("aa");
        assert!(
            !outcome.capped,
            "{label} 3->2 merge spun to work cap ({} steps)",
            outcome.work_steps
        );
        assert_eq!(
            readings(&outcome),
            BTreeSet::from(["r.aa".to_string(), "r.aaa".to_string()]),
            "{label}"
        );
        let (observed, _) = traced(&m, "aa");
        assert_eq!(outcome.analyses, observed.analyses, "{label}");
        assert_eq!(outcome.work_steps, observed.work_steps, "{label}");
    }
}

#[test]
fn cross_subrule_merge_and_expansion_with_deletion_terminates() {
    let merge_pair = pair_grammar(
        "leftToRightIterative",
        "ab",
        &format!(
            "{}{}{}",
            subrule("b", None, None),
            subrule("a", None, None),
            subrule("", Some("a"), None)
        ),
        &["a", "b", "ab", "abab"],
    );
    let m = bounded_morpher(&merge_pair, 10_000);
    let outcome = m.parse_word("b");
    assert!(
        !outcome.capped,
        "ab>b|ab>a|ab>0/a_ spun to work cap ({} steps)",
        outcome.work_steps
    );
    assert!(
        readings(&outcome).contains("r.ab"),
        "{:?}",
        readings(&outcome)
    );
    assert!(
        readings(&outcome).contains("r.b"),
        "{:?}",
        readings(&outcome)
    );

    let del_and_exp = pair_grammar(
        "leftToRightIterative",
        "a",
        &format!(
            "{}{}",
            subrule("", Some("b"), None),
            subrule("ab", None, None)
        ),
        &["b", "ba", "baa"],
    );
    let m2 = bounded_morpher(&del_and_exp, 10_000);
    let out2 = m2.parse_word("b");
    assert!(
        !out2.capped,
        "a>0/b_|a>ab/_ spun to work cap ({} steps)",
        out2.work_steps
    );
    assert_eq!(
        readings(&out2),
        BTreeSet::from(["r.b".to_string(), "r.ba".to_string(), "r.baa".to_string()])
    );
}

/// Two mutually-feeding `Kind::Feature` subrules run past the old `later_rounds == subrules.len()` cap until widening stops.
#[test]
fn alternating_feature_subrules_run_past_the_old_round_cap() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>Chain</Name><PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech><PhonologicalFeatureSystem><SymbolicFeature id="f"><Name>f</Name><Symbols><Symbol id="fP">+</Symbol><Symbol id="fM">-</Symbol></Symbols></SymbolicFeature><SymbolicFeature id="g"><Name>g</Name><Symbols><Symbol id="gP">+</Symbol><Symbol id="gM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem><CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions><SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition><SegmentDefinition id="c_b"><Representations><Representation>b</Representation></Representations><FeatureValue feature="f" symbolValues="fP"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition><SegmentDefinition id="c_c"><Representations><Representation>c</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gP"/></SegmentDefinition><SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations><FeatureValue feature="f" symbolValues="fM"/><FeatureValue feature="g" symbolValues="gM"/></SegmentDefinition></SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bdry"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="ncGplus"><Name>Gplus</Name><FeatureValue feature="g" symbolValues="gP"/></FeatureNaturalClass></NaturalClasses><PhonologicalRuleDefinitions><PhonologicalRule id="P1" multipleApplicationOrder="leftToRightIterative"><Name>P1</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncGplus"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_b"/></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c_c"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_d"/></PhoneticSequence></PhoneticOutput><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c_a"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRuleOrder="linear" phonologicalRules="P1"><Name>S1</Name><LexicalEntries><LexicalEntry id="e_a" partOfSpeech="v"><Allomorphs><Allomorph id="a_a"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r.a</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    let g = pg_grammar::load(xml).expect("the grammar loads");
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("a rewrite rule")
    };
    let shape = segment_with_features(&g, &g.char_tables[0], "bdbdbda").expect("segments");
    let original_first = shape.node_lanes(1).to_vec();
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let out = analyze_traced(&g, PRuleId(0), rule, &shape, None, &sink, root, true);
    assert_eq!(out.len(), 1);
    assert_ne!(
        out[0].node_lanes(1),
        original_first.as_slice(),
        "round 3 must widen the first segment once the round cap is lifted"
    );
    // In round 0 sr1 (index 1) fires before sr0 (index 0) can fire in round 1.
    let fired: Vec<i32> = sink
        .node(root)
        .children
        .iter()
        .map(|&c| sink.node(c))
        .filter(|n| n.output.is_some())
        .filter_map(|n| n.subrule_index)
        .collect();
    assert_eq!(fired, vec![1, 0, 1, 0, 1, 0]);
}

#[test]
fn two_two_segment_deletions_in_one_rule_converge_without_spinning() {
    // Two 2->0 deletion subrules with overlapping environments, normal and reversed order (#1741).
    let two_del = pair_grammar(
        "leftToRightIterative",
        "ab",
        &format!(
            "{}{}",
            subrule("", Some("a"), None),
            subrule("", None, Some("b"))
        ),
        &["aab", "abb", "ab"],
    );
    let m = bounded_morpher(&two_del, 20_000);
    let out = m.parse_word("a");
    assert!(
        !out.capped,
        "two_del spun to work cap ({} steps)",
        out.work_steps
    );
    assert_eq!(readings(&out), BTreeSet::from(["r.aab".to_string()]));
    let out_b = m.parse_word("b");
    assert!(
        !out_b.capped,
        "two_del on b spun to work cap ({} steps)",
        out_b.work_steps
    );
    assert_eq!(readings(&out_b), BTreeSet::from(["r.abb".to_string()]));
    let out_ab = m.parse_word("ab");
    assert!(
        !out_ab.capped,
        "two_del on ab spun to work cap ({} steps)",
        out_ab.work_steps
    );
    assert_eq!(readings(&out_ab), BTreeSet::from(["r.ab".to_string()]));

    // Non-zero deletion_reapplications must also terminate without spinning (review P2).
    let mut g_reapp = pg_grammar::load(&two_del).unwrap();
    g_reapp.deletion_reapplications = 2;
    let out_reapp = Morpher::new(Arc::new(g_reapp), 20_000).parse_word("a");
    assert!(
        !out_reapp.capped,
        "two_del (reapps=2) spun to work cap ({} steps)",
        out_reapp.work_steps
    );
    assert_eq!(readings(&out_reapp), BTreeSet::from(["r.aab".to_string()]));

    let two_del_rev = pair_grammar(
        "leftToRightIterative",
        "ab",
        &format!(
            "{}{}",
            subrule("", None, Some("b")),
            subrule("", Some("a"), None)
        ),
        &["aab", "abb", "ab"],
    );
    let m_rev = bounded_morpher(&two_del_rev, 20_000);
    let out_rev_a = m_rev.parse_word("a");
    assert!(
        !out_rev_a.capped,
        "two_del_rev spun to work cap ({} steps)",
        out_rev_a.work_steps
    );
    assert_eq!(readings(&out_rev_a), BTreeSet::from(["r.aab".to_string()]));
    let out_rev_b = m_rev.parse_word("b");
    assert!(
        !out_rev_b.capped,
        "two_del_rev on b spun to work cap ({} steps)",
        out_rev_b.work_steps
    );
    assert_eq!(readings(&out_rev_b), BTreeSet::from(["r.abb".to_string()]));
    let out_rev_ab = m_rev.parse_word("ab");
    assert!(
        !out_rev_ab.capped,
        "two_del_rev on ab spun to work cap ({} steps)",
        out_rev_ab.work_steps
    );
    assert_eq!(readings(&out_rev_ab), BTreeSet::from(["r.ab".to_string()]));

    let two_del_open = pair_grammar(
        "leftToRightIterative",
        "aa",
        &format!("{}{}", subrule("", None, None), subrule("", None, None)),
        &["aa", "aaa", "aaaa"],
    );
    let m_open = bounded_morpher(&two_del_open, 20_000);
    let out2 = m_open.parse_word("aa");
    assert!(
        !out2.capped,
        "two_del_open spun to work cap ({} steps)",
        out2.work_steps
    );
    assert_eq!(readings(&out2), BTreeSet::new());
    let out2_a = m_open.parse_word("a");
    assert!(
        !out2_a.capped,
        "two_del_open on a spun to work cap ({} steps)",
        out2_a.work_steps
    );
    assert_eq!(readings(&out2_a), BTreeSet::from(["r.aaa".to_string()]));

    let two_del_cross = pair_grammar(
        "simultaneous",
        "aa",
        &format!(
            "{}{}",
            subrule("", Some("a"), None),
            subrule("", None, Some("a"))
        ),
        &["aa", "aaaa", "aaaaaa"],
    );
    let out3 = bounded_morpher(&two_del_cross, 20_000).parse_word("aa");
    assert!(
        !out3.capped,
        "two_del_cross spun to work cap ({} steps)",
        out3.work_steps
    );
    assert_eq!(readings(&out3), BTreeSet::from(["r.aa".to_string()]));

    // Unbudgeted traced unapplication must also converge without stack overflow.
    let g = pg_grammar::load(&two_del).unwrap();
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("a rewrite rule")
    };
    let shape = segment_with_features(&g, &g.char_tables[0], "ab").unwrap();
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();
    let traced = analyze_traced(&g, PRuleId(0), rule, &shape, None, &sink, root, true);
    assert!(!traced.is_empty());
}

#[test]
fn non_empty_narrow_subrule_reruns_after_later_deletion_creates_a_site() {
    // EL_DL order: sr0 widens d -> [d|a] only after sr1 runs; sr0 must run again in round 1 (#1741 review P1 #1).
    let xml = pair_grammar(
        "leftToRightIterative",
        "a",
        &format!(
            "{}{}",
            subrule("db", None, Some("a")),
            subrule("", Some("a"), None)
        ),
        &["aaa"],
    );
    let out = bounded_morpher(&xml, 20_000).parse_word("dbdba");
    assert!(!out.capped, "dbdba capped at {} steps", out.work_steps);
    assert!(
        readings(&out).contains("r.aaa"),
        "expected r.aaa on dbdba, got {:?}",
        readings(&out)
    );
}

#[test]
fn self_feeding_star_deletion_reruns_in_round_two_of_three_subrule_chain() {
    // sr2 (Feature) enables sr1 (Narrow non-empty) in round 1, which enables sr0 (self-feeding star) in round 2 (#1741 review P1 #2).
    let xml = pair_grammar(
        "simultaneous",
        "a",
        &format!(
            "{}{}{}",
            subrule("", Some("a"), Some("a")),
            subrule("bc", Some("d"), Some("a")),
            subrule("c", None, Some("b"))
        ),
        &["aadaaab"],
    );
    let out = bounded_morpher(&xml, 20_000).parse_word("aadbccb");
    assert!(!out.capped, "aadbccb capped at {} steps", out.work_steps);
    assert!(
        readings(&out).contains("r.aadaaab"),
        "expected r.aadaaab on aadbccb, got {:?}",
        readings(&out)
    );
}
