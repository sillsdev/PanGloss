//! Undoing a swap takes every place it could have applied: an earlier rule's unapplication leaves several matching windows, and which one synthesis swapped is not knowable from the shape. Expected analyses are forward generation by hc.dll, whose own parser misses the detectors (sillsdev/machine#649, #740; divergence 146).

use pg_fst::work::WorkBudget;
use pg_grammar_model::model::{PRuleId, PhonRuleDef};
use pg_parse::{Morpher, ParseOptions, ParseRun};
use pg_rules::metathesis::analyze_traced;
use pg_rules::observations::{Decision, Recorder};
use pg_rules::shape_feat::segment_with_features;
use pg_rules::trace::{NoopSink, TraceHandle, TreeTraceSink};
use pg_rules::word::Word;
use std::collections::BTreeSet;

fn analyses(xml: &str, word: &str) -> BTreeSet<String> {
    let g = std::sync::Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    Morpher::new(g.clone(), usize::MAX)
        .parse_word(word)
        .analyses
        .iter()
        .map(|(morphs, _)| morphs.clone())
        .collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// `a b -> b a`, then `a -> d`: root `aba` surfaces as `bdd`.
#[test]
fn a_swap_followed_by_a_change_is_undone() {
    let xml = include_str!("data/metathesis-every-place/swap-then-change.xml");
    assert_eq!(analyses(xml, "bd"), set(&["r.ab"]));
    assert_eq!(analyses(xml, "bdd"), set(&["r.aba"]));
    assert_eq!(analyses(xml, "abd"), set(&[]));
}

/// `a b -> b a`, then `b` deletes before `a`: root `bab` surfaces as `ba`, and the window to undo starts at the restored `b`.
#[test]
fn a_swap_followed_by_a_deletion_is_undone() {
    let xml = include_str!("data/metathesis-every-place/swap-then-deletion.xml");
    assert_eq!(analyses(xml, "ba"), set(&["r.bab"]));
    assert_eq!(analyses(xml, "ab"), set(&[]));
}

/// Three windows overlap in the shape of `dbdd` and only the middle one was swapped.
#[test]
fn the_middle_of_three_overlapping_places_is_undone() {
    let xml = include_str!("data/metathesis-every-place/three-overlapping-places.xml");
    assert_eq!(analyses(xml, "dbdd"), set(&["r.aaba"]));
    assert_eq!(analyses(xml, "ddbd"), set(&[]));
}

struct Listener;

impl Recorder for Listener {
    fn record(&self, _decision: Decision<'_>) {}

    fn record_at(&self, _word: &Word, _decision: Decision<'_>) {}
}

/// An observed, counted or traced parse spends the same work steps as an ordinary one.
#[test]
fn watching_a_parse_spends_no_extra_work() {
    let xml = include_str!("data/metathesis-every-place/three-overlapping-places.xml");
    let g = std::sync::Arc::new(pg_grammar::load(xml).expect("the grammar loads"));
    let morpher = Morpher::new(g, usize::MAX);
    let options = ParseOptions::default();
    let steps = |run: &ParseRun<'_>| {
        let outcome = morpher.parse_word_run("dbdd", &options, run).0;
        assert!(!outcome.capped && !outcome.analyses.is_empty());
        outcome.work_steps
    };
    let ordinary = steps(&ParseRun::default());
    assert_eq!(steps(&ParseRun::default().observer(&Listener)), ordinary);
    let stats = morpher.stats_collector();
    assert_eq!(steps(&ParseRun::default().stats(&stats)), ordinary);
    let sink = TreeTraceSink::new();
    assert_eq!(steps(&ParseRun::default().trace(&sink)), ordinary);
}

/// On `baa` under `b a -> {a,b}{a,b}`, pass 1 widens `(0, 1)` and pass 2 widens node 2 to match node 0.
#[test]
fn pass_one_widening_unlocks_a_pass_two_match() {
    let xml = include_str!("data/metathesis-every-place/swap-then-change.xml");
    let g = pg_grammar::load(xml).expect("the grammar loads");
    let PhonRuleDef::Metathesis(rule) = &g.prules[0] else {
        panic!("expected a metathesis rule");
    };
    let shape = segment_with_features(&g, &g.char_tables[0], "baa").expect("segments");
    let original_last = shape.node_lanes(3).to_vec();
    let out = analyze_traced(&g, PRuleId(0), rule, &shape, &NoopSink, TraceHandle::DUMMY);
    assert_eq!(out.len(), 1);
    assert_ne!(
        out[0].node_lanes(3),
        original_last.as_slice(),
        "pass 2 must widen node 2"
    );
    assert_eq!(out[0].node_lanes(3), out[0].node_lanes(1));
}

/// A featureless grammar merges spellings through `spelling_set` / `CdSet::Members`.
#[test]
fn a_featureless_grammar_merges_spellings_at_every_place() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>SwapFeatureless</Name><PartsOfSpeech><PartOfSpeech id="v"><Name>v</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>t</Name><SegmentDefinitions><SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="c_b"><Representations><Representation>b</Representation></Representations></SegmentDefinition><SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations></SegmentDefinition></SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bdry"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><PhonologicalRuleDefinitions><MetathesisRule id="P1" multipleApplicationOrder="leftToRightIterative" leftSwitch="P1_1" rightSwitch="P1_0"><Name>P1</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><Segment id="P1_0" segment="c_a"/><Segment id="P1_1" segment="c_b"/></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule><PhonologicalRule id="P2" multipleApplicationOrder="leftToRightIterative"><Name>P2</Name><PhoneticInput><PhoneticSequence><Segment segment="c_a"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="c_d"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRuleOrder="linear" phonologicalRules="P1 P2"><Name>S1</Name><LexicalEntries><LexicalEntry id="e_ab" partOfSpeech="v"><Allomorphs><Allomorph id="a_ab"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r.ab</MorphemeId></LexicalEntry><LexicalEntry id="e_aba" partOfSpeech="v"><Allomorphs><Allomorph id="a_aba"><PhoneticShape>aba</PhoneticShape></Allomorph></Allomorphs><MorphemeId>r.aba</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    assert_eq!(analyses(xml, "bd"), set(&["r.ab"]));
    assert_eq!(analyses(xml, "bdd"), set(&["r.aba"]));
    assert_eq!(analyses(xml, "abd"), set(&[]));
}

/// A tight `WorkBudget` stops `analyze_with_pattern` mid-pass without doing a partial union.
#[test]
fn a_tight_work_budget_stops_metathesis_unapplication() {
    let xml = include_str!("data/metathesis-every-place/swap-then-change.xml");
    let g = pg_grammar::load(xml).expect("the grammar loads");
    let PhonRuleDef::Metathesis(rule) = &g.prules[0] else {
        panic!("expected a metathesis rule");
    };
    let shape = segment_with_features(&g, &g.char_tables[0], "baba").expect("segments");

    let full = WorkBudget::new(usize::MAX);
    let uncapped_out = {
        let _scope = full.enter();
        analyze_traced(&g, PRuleId(0), rule, &shape, &NoopSink, TraceHandle::DUMMY)
    };
    assert_eq!(uncapped_out.len(), 1);
    assert!(!full.capped());

    let tight = WorkBudget::new(1);
    let capped_out = {
        let _scope = tight.enter();
        analyze_traced(&g, PRuleId(0), rule, &shape, &NoopSink, TraceHandle::DUMMY)
    };
    assert!(tight.capped(), "budget of 1 must cap");
    assert!(
        capped_out.is_empty(),
        "breaking the outer loop mid-pass 1 must skip partial ana_union"
    );

    let morpher = Morpher::new(std::sync::Arc::new(g), 1);
    let outcome = morpher.parse_word("baba");
    assert!(outcome.capped);
}
