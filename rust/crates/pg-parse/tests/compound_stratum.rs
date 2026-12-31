//! A compounding rule in a later stratum finds non-head roots from its own and earlier strata without running earlier strata's rules on the non-head.

use std::collections::BTreeSet;
use std::sync::Arc;

use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::{MprSet, StratumId};
use pg_parse::engine_config::{CacheSwitches, EngineConfig, EngineSwitches, SearchSwitches};
use pg_parse::{
    AnalysisProvenance, Morpher, ParseOptions, ParseOutcome, ParseRun, RootAuthority, SuppliedRoot,
    SuppliedRootOverlay,
};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::{FailureReason, TraceHandle, TraceNode, TreeTraceSink};

fn load_grammar(xml: &str) -> Arc<pg_grammar_model::model::Grammar> {
    Arc::new(pg_grammar::load(xml).expect("grammar loads"))
}

fn readings(outcome: &ParseOutcome) -> BTreeSet<String> {
    outcome.analyses.iter().map(|(m, _)| m.clone()).collect()
}

fn morpher(xml: &str) -> Morpher {
    Morpher::new(load_grammar(xml), usize::MAX)
}

fn parse_with_switches(
    g: &Arc<pg_grammar_model::model::Grammar>,
    word: &str,
    compound_rows: bool,
    affixed_non_head_filter: bool,
) -> ParseOutcome {
    let config = EngineConfig::cli().with_switches(EngineSwitches {
        cache: CacheSwitches {
            affixed_non_head_filter,
            ..CacheSwitches::default()
        },
        search: SearchSwitches {
            compound_rows,
            ..SearchSwitches::default()
        },
    });
    config.build(Arc::clone(g)).parse_word(word)
}

fn segments_xml(chars: &str) -> String {
    chars
        .chars()
        .map(|c| format!(r#"<SegmentDefinition id="c{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"#))
        .collect()
}

fn entry_xml(id: &str, pos: &str, shape: &str, mpr: &str) -> String {
    let rule_feat = if mpr.is_empty() {
        String::new()
    } else {
        format!(r#" ruleFeatures="{mpr}""#)
    };
    format!(
        r#"<LexicalEntry id="e{id}" partOfSpeech="{pos}"{rule_feat}><Allomorphs><Allomorph id="a{id}"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs><Gloss>{id}</Gloss><MorphemeId>m{id}</MorphemeId></LexicalEntry>"#
    )
}

fn any_run(min: u8) -> String {
    format!(
        r#"<OptionalSegmentSequence min="{min}" max="-1"><SimpleContext naturalClass="ncA" /></OptionalSegmentSequence>"#
    )
}

fn compound_rule_xml(
    id: &str,
    head_pos: &str,
    non_head_pos: &str,
    out_pos: &str,
    head_first: bool,
    extra_attrs: &str,
) -> String {
    let h = format!(r#"<CopyFromInput index="{id}h" />"#);
    let n = format!(r#"<CopyFromInput index="{id}n" />"#);
    let output = if head_first {
        format!("{h}{n}")
    } else {
        format!("{n}{h}")
    };
    format!(
        r#"<CompoundingRule id="{id}" headPartsOfSpeech="{head_pos}" nonHeadPartsOfSpeech="{non_head_pos}" outputPartOfSpeech="{out_pos}" {extra_attrs}><Name>{id}</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="{id}h">{}</PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="{id}n">{}</PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
        any_run(1),
        any_run(1),
    )
}

fn wrap_grammar(chars: &str, mprs: &str, prules: &str, strata: &str) -> String {
    let members: String = chars
        .chars()
        .map(|c| format!(r#"<Segment segment="c{c}" />"#))
        .collect();
    let mpr_block = if mprs.is_empty() {
        String::new()
    } else {
        format!(
            "<MorphologicalPhonologicalRuleFeatures>{mprs}</MorphologicalPhonologicalRuleFeatures>"
        )
    };
    let prule_block = if prules.is_empty() {
        String::new()
    } else {
        format!("<PhonologicalRuleDefinitions>{prules}</PhonologicalRuleDefinitions>")
    };
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>Test</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>{mpr_block}<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>{}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="ncA"><Name>A</Name>{members}</SegmentNaturalClass></NaturalClasses>{prule_block}<Strata>{strata}</Strata></Language></HermitCrabInput>"#,
        segments_xml(chars),
    )
}

fn all_nodes(sink: &TreeTraceSink) -> Vec<TraceNode> {
    fn walk(sink: &TreeTraceSink, h: TraceHandle, out: &mut Vec<TraceNode>) {
        let node = sink.node(h);
        let children = node.children.clone();
        out.push(node);
        for c in children {
            walk(sink, c, out);
        }
    }
    let mut out = Vec::new();
    walk(
        sink,
        sink.root().expect("traced parse has a root"),
        &mut out,
    );
    out
}

#[derive(Default)]
struct CompoundRecorder {
    not_root_count: std::cell::Cell<usize>,
    prod_refused: std::cell::Cell<usize>,
}

impl Recorder for CompoundRecorder {
    fn wants_compound_stops(&self) -> bool {
        true
    }

    fn record(&self, decision: Decision<'_>) {
        match decision {
            Decision::CompoundNonHeadNotRoot { count, .. } => {
                self.not_root_count.set(self.not_root_count.get() + count);
            }
            Decision::CompoundNonHeadProductivity { .. } => {
                self.prod_refused.set(self.prod_refused.get() + 1);
            }
            _ => {}
        }
    }
}

#[test]
fn s0_roots_compound_under_s1_head_first_and_non_head_first() {
    let entries = format!(
        "{}{}",
        entry_xml("NH", "posV", "fo", ""),
        entry_xml("HD", "posN", "ba", ""),
    );
    for (head_first, word) in [(false, "foba"), (true, "bafo")] {
        let s0 = format!(
            r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{entries}</LexicalEntries></Stratum>"#
        );
        let s1 = format!(
            r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries /></Stratum>"#,
            compound_rule_xml("cr1", "posN", "posV", "posN", head_first, ""),
        );
        let xml = wrap_grammar("foba", "", "", &format!("{s0}{s1}"));
        let out = morpher(&xml).parse_word(word);
        let want = if head_first { "mHD+mNH" } else { "mNH+mHD" };
        assert_eq!(readings(&out), BTreeSet::from([want.to_string()]), "{word}");
    }
}

#[test]
fn homographs_in_s0_and_s1_both_survive_and_head_stays_in_its_stratum() {
    let s0 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{}{}</LexicalEntries></Stratum>"#,
        entry_xml("ZERO", "posV", "pa", ""),
        entry_xml("H0", "posN", "ka", ""),
    );
    let s1 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries>{}{}</LexicalEntries></Stratum>"#,
        compound_rule_xml("cr1", "posN", "posV", "posN", false, ""),
        entry_xml("ONE", "posV", "pa", ""),
        entry_xml("H1", "posN", "ta", ""),
    );
    let xml = wrap_grammar("pakt", "", "", &format!("{s0}{s1}"));
    let m = morpher(&xml);
    // Both S0 and S1 non-heads compound with S0 head H0 and S1 head H1.
    assert_eq!(
        readings(&m.parse_word("paka")),
        BTreeSet::from(["mZERO+mH0".to_string(), "mONE+mH0".to_string()]),
    );
    assert_eq!(
        readings(&m.parse_word("pata")),
        BTreeSet::from(["mZERO+mH1".to_string(), "mONE+mH1".to_string()]),
    );
    // Head lookup stays restricted to the compounding rule's own stratum vs earlier stratum propagation.
    let s0_head_only = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr0"><Name>S0</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        compound_rule_xml("cr0", "posN", "posV", "posN", false, ""),
        entry_xml("NH0", "posV", "pa", ""),
    );
    let s1_later_head = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S1</Name><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        entry_xml("LATE", "posN", "ka", ""),
    );
    let xml_later = wrap_grammar("pak", "", "", &format!("{s0_head_only}{s1_later_head}"));
    assert!(readings(&morpher(&xml_later).parse_word("paka")).is_empty());
}

#[test]
fn earlier_stratum_prule_runs_on_head_only_not_non_head() {
    // P1: a > d in S0; root A ("a") is in S0; cmp:head is in S1.
    let prule = r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>P1</Name><PhoneticInput><PhoneticSequence><Segment segment="ca" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="cd" /></PhoneticSequence></PhoneticOutput><Environment /></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
    let s0 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="p1"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        entry_xml("A", "posN", "a", ""),
    );
    let s1 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries /></Stratum>"#,
        compound_rule_xml("cr1", "posN", "posN", "posN", true, ""),
    );
    let xml = wrap_grammar("ad", "", prule, &format!("{s0}{s1}"));
    let m = morpher(&xml);
    let da = m.parse_word("da");
    assert_eq!(readings(&da), BTreeSet::from(["mA".to_string()]));
    assert_eq!(da.structured.len(), 1);
    assert_eq!(da.structured[0].morph_occurrences.len(), 2);
    assert!(readings(&m.parse_word("dd")).is_empty());
}

#[test]
fn earlier_stratum_deletion_insertion_and_metathesis_recover_raw_non_head() {
    // Deletion: ab -> b in S0; cmp:head in S1 gives "bab" for r.AB+r.AB.
    let del = r#"<PhonologicalRule id="pdel" multipleApplicationOrder="leftToRightIterative"><Name>D</Name><PhoneticInput><PhoneticSequence><Segment segment="ca" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput /><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cb" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
    let s0_del = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="pdel"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        entry_xml("AB", "posN", "ab", ""),
    );
    let s1_head = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries /></Stratum>"#,
        compound_rule_xml("cr1", "posN", "posN", "posN", true, ""),
    );
    let m_del = morpher(&wrap_grammar("ab", "", del, &format!("{s0_del}{s1_head}")));
    let bab = m_del.parse_word("bab");
    assert_eq!(readings(&bab), BTreeSet::from(["mAB".to_string()]));
    assert_eq!(bab.structured.len(), 1);
    assert_eq!(bab.structured[0].morph_occurrences.len(), 2);
    assert!(readings(&m_del.parse_word("bb")).is_empty());

    // Insertion: b -> ba in S0; cmp:head in S1 gives "bab" for r.B+r.B.
    let ins = r#"<PhonologicalRule id="pins" multipleApplicationOrder="leftToRightIterative"><Name>I</Name><PhoneticInput /><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="ca" /></PhoneticSequence></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cb" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
    let s0_ins = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="pins"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        entry_xml("B", "posN", "b", ""),
    );
    let m_ins = morpher(&wrap_grammar("ab", "", ins, &format!("{s0_ins}{s1_head}")));
    let bab_ins = m_ins.parse_word("bab");
    assert_eq!(readings(&bab_ins), BTreeSet::from(["mB".to_string()]));
    assert_eq!(bab_ins.structured.len(), 1);
    assert_eq!(bab_ins.structured[0].morph_occurrences.len(), 2);
    assert!(readings(&m_ins.parse_word("baba")).is_empty());

    // Metathesis: ab -> ba in S0; cmp:head in S1 gives "baab" for r.AB+r.AB.
    let swap_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>Test</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>{}</SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="ncA"><Name>A</Name><Segment segment="ca" /><Segment segment="cb" /></SegmentNaturalClass><SegmentNaturalClass id="ncSegA"><Name>SegA</Name><Segment segment="ca" /></SegmentNaturalClass><SegmentNaturalClass id="ncSegB"><Name>SegB</Name><Segment segment="cb" /></SegmentNaturalClass></NaturalClasses><PhonologicalRuleDefinitions><MetathesisRule id="pswap" direction="leftToRight" leftSwitch="s2" rightSwitch="s1"><Name>S</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence><SimpleContext id="s1" naturalClass="ncSegA" /><SimpleContext id="s2" naturalClass="ncSegB" /></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule></PhonologicalRuleDefinitions><Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="pswap"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum>{s1_head}</Strata></Language></HermitCrabInput>"#,
        segments_xml("ab"),
        entry_xml("AB", "posN", "ab", ""),
    );
    let m_swap = morpher(&swap_xml);
    let baab = m_swap.parse_word("baab");
    assert_eq!(readings(&baab), BTreeSet::from(["mAB".to_string()]));
    assert_eq!(baab.structured.len(), 1);
    assert_eq!(baab.structured[0].morph_occurrences.len(), 2);
    assert!(readings(&m_swap.parse_word("baba")).is_empty());
}

#[test]
fn prod_restriction_and_observer_report_s0_rejections_with_exact_work_parity() {
    let mprs = r#"<MorphologicalPhonologicalRuleFeature id="mA">A</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id="mB">B</MorphologicalPhonologicalRuleFeature>"#;
    let s0 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{}{}</LexicalEntries></Stratum>"#,
        entry_xml("BAD", "posV", "fo", "mB"),
        entry_xml("OK", "posV", "ti", "mA"),
    );
    let s1 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        compound_rule_xml(
            "cr1",
            "posN",
            "posV",
            "posN",
            false,
            r#"nonHeadProdRestrictionsMprFeatures="mA""#,
        ),
        entry_xml("HD", "posN", "ba", ""),
    );
    let m = morpher(&wrap_grammar("fotiba", mprs, "", &format!("{s0}{s1}")));

    // Rejected S0 non-head reports once in trace and once in observer with identical work steps.
    let plain_bad = m.parse_word_opts("foba", &ParseOptions::default());
    let sink = TreeTraceSink::new();
    let traced_bad = m
        .parse_word_run(
            "foba",
            &ParseOptions::default(),
            &ParseRun::default().trace(&sink),
        )
        .0;
    let rec = CompoundRecorder::default();
    let observed_bad = m
        .parse_word_run(
            "foba",
            &ParseOptions::default(),
            &ParseRun::default().observer(&rec),
        )
        .0;
    assert_eq!(plain_bad.analyses.len(), 0);
    assert_eq!(traced_bad.analyses.len(), 0);
    assert_eq!(observed_bad.analyses.len(), 0);
    assert_eq!(plain_bad.work_steps, traced_bad.work_steps);
    assert_eq!(plain_bad.work_steps, observed_bad.work_steps);
    let refused = all_nodes(&sink)
        .into_iter()
        .filter(|n| n.failure_reason == Some(FailureReason::NonHeadProdRestrictMprFeatures))
        .count();
    assert_eq!(refused, 1, "S0 rejected root reported once");
    assert_eq!(rec.prod_refused.get(), 1);

    // "tba" has two splits ("t"+"ba", "tb"+"a"); not_root fires once per split across strata, not once per stratum.
    let rec_one = CompoundRecorder::default();
    let plain_one = m.parse_word_opts("tba", &ParseOptions::default());
    let obs_one = m
        .parse_word_run(
            "tba",
            &ParseOptions::default(),
            &ParseRun::default().observer(&rec_one),
        )
        .0;
    assert_eq!(plain_one.work_steps, obs_one.work_steps);
    assert_eq!(
        rec_one.not_root_count.get(),
        2,
        "not_root fires once per split across strata"
    );

    // Accepted S0 root still parses normally.
    assert_eq!(
        readings(&m.parse_word("tiba")),
        BTreeSet::from(["mOK+mHD".to_string()]),
    );
}

#[test]
fn supplied_overlay_in_empty_s0_and_override_of_s0_grammar_root() {
    let s0_empty = r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries /></Stratum>"#;
    let s1 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        compound_rule_xml("cr1", "posN", "posN", "posN", false, ""),
        entry_xml("HD", "posN", "ba", ""),
    );
    let g_empty = load_grammar(&wrap_grammar("foba", "", "", &format!("{s0_empty}{s1}")));
    let nh_supplied = SuppliedRoot {
        entry_id: "sup_fo".into(),
        realization_id: "sup_fo:0".into(),
        lexical_spelling: "fo".into(),
        gloss: "SUP".into(),
        syn_fs: FeatureStruct::EMPTY,
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = Arc::new(SuppliedRootOverlay::build(&g_empty, vec![nh_supplied]).unwrap());
    let parsed = Morpher::new_with_overlay(g_empty, 100_000, overlay).parse_word("foba");
    assert!(
        !parsed.analyses.is_empty(),
        "supplied root in empty S0 compounds under S1 rule"
    );

    // Override suppresses an S0 grammar root while keeping S1 compounding working.
    let s0_with_fo = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        entry_xml("FO", "posN", "fo", ""),
    );
    let g_with_fo = load_grammar(&wrap_grammar("foba", "", "", &format!("{s0_with_fo}{s1}")));
    let ovr = SuppliedRoot {
        entry_id: "ovr_fo".into(),
        realization_id: "ovr_fo:0".into(),
        lexical_spelling: "fo".into(),
        gloss: "OVR".into(),
        syn_fs: FeatureStruct::EMPTY,
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority: RootAuthority::SuppliedOverride {
            official_entry_id: "eFO".into(),
        },
    };
    let overlay_ovr = Arc::new(SuppliedRootOverlay::build(&g_with_fo, vec![ovr]).unwrap());
    let parsed_ovr = Morpher::new_with_overlay(g_with_fo, 100_000, overlay_ovr).parse_word("foba");
    assert!(
        parsed_ovr.analyses.iter().any(|(m, _)| m == "fo+mHD"),
        "override reading present: {:?}",
        parsed_ovr.analyses
    );
    assert!(
        !parsed_ovr.analyses.iter().any(|(m, _)| m.contains("mFO")),
        "suppressed S0 grammar root absent: {:?}",
        parsed_ovr.analyses
    );
    assert!(parsed_ovr
        .structured
        .iter()
        .all(|a| !matches!(a.provenance, AnalysisProvenance::Supplied { .. })));
}

#[test]
fn affixed_non_head_s0_root_with_s1_affix_matches_with_filter_on_and_off() {
    let s0 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        entry_xml("NH", "posV", "fo", ""),
    );
    let deriv = format!(
        r#"<MorphologicalRule id="d1" requiredPartsOfSpeech="posV" outputPartOfSpeech="posN"><Name>d1</Name><MorphologicalSubrules><MorphologicalSubrule id="d1s"><MorphologicalInput><PhoneticSequence id="d1in">{}</PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="d1in" /><InsertSegments><PhoneticShape>i</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>d1</MorphemeId></MorphologicalRule>"#,
        any_run(1),
    );
    let s1 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1 d1"><Name>S1</Name><MorphologicalRuleDefinitions>{}{}</MorphologicalRuleDefinitions><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        compound_rule_xml(
            "cr1",
            "posN",
            "posN",
            "posN",
            false,
            r#"deriveBeforeCompounding="true""#,
        ),
        deriv,
        entry_xml("HD", "posN", "ba", ""),
    );
    let g = load_grammar(&wrap_grammar("foiba", "", "", &format!("{s0}{s1}")));
    let on = parse_with_switches(&g, "foiba", true, true);
    let off = parse_with_switches(&g, "foiba", true, false);
    assert_eq!(readings(&on), readings(&off));
    assert!(
        !on.analyses.is_empty(),
        "S0 root derived in S1 compounds under S1 rule"
    );
}

#[test]
fn compound_rows_and_recursive_compounding_agree_across_strata() {
    let s0 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{}{}</LexicalEntries></Stratum>"#,
        entry_xml("FO", "posN", "fo", ""),
        entry_xml("TI", "posN", "ti", ""),
    );
    let s1 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr1"><Name>S1</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries>{}</LexicalEntries></Stratum>"#,
        compound_rule_xml(
            "cr1",
            "posN",
            "posN",
            "posN",
            false,
            r#"multipleApplication="2""#,
        ),
        entry_xml("BA", "posN", "ba", ""),
    );
    let mut g = pg_grammar::load(&wrap_grammar("fotiba", "", "", &format!("{s0}{s1}")))
        .expect("grammar loads");
    g.max_stem_count = 3;
    let g = Arc::new(g);
    let opts = ParseOptions::default();
    let with_rows = EngineConfig::cli()
        .with_switches(EngineSwitches {
            search: SearchSwitches {
                compound_rows: true,
                ..SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(Arc::clone(&g))
        .parse_word_opts("fotiba", &opts);
    let without_rows = EngineConfig::cli()
        .with_switches(EngineSwitches {
            search: SearchSwitches {
                compound_rows: false,
                ..SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(Arc::clone(&g))
        .parse_word_opts("fotiba", &opts);
    assert_eq!(readings(&with_rows), readings(&without_rows));
    assert!(
        readings(&with_rows).contains("mFO+mTI+mBA"),
        "got {:?}",
        readings(&with_rows)
    );
}

#[test]
fn stratum_zero_compounding_is_unaffected() {
    let s0 = format!(
        r#"<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr0"><Name>S0</Name><MorphologicalRuleDefinitions>{}</MorphologicalRuleDefinitions><LexicalEntries>{}{}</LexicalEntries></Stratum>"#,
        compound_rule_xml("cr0", "posN", "posV", "posN", false, ""),
        entry_xml("NH", "posV", "fo", ""),
        entry_xml("HD", "posN", "ba", ""),
    );
    let m = morpher(&wrap_grammar("foba", "", "", &s0));
    assert_eq!(
        readings(&m.parse_word("foba")),
        BTreeSet::from(["mNH+mHD".to_string()]),
    );
}

#[test]
fn cross_table_earlier_stratum_is_skipped_without_panic() {
    // S0 uses table t0 (a) and S1 uses table t1 (a, b, c); without the guard, t1 CharDefIds panic in t0.
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>TwoTable</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t0"><Name>Small</Name><SegmentDefinitions><SegmentDefinition id="t0a"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><CharacterDefinitionTable id="t1"><Name>Large</Name><SegmentDefinitions><SegmentDefinition id="t1a"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="t1b"><Representations><Representation>b</Representation></Representations></SegmentDefinition><SegmentDefinition id="t1c"><Representations><Representation>c</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><SegmentNaturalClass id="ncA"><Name>A</Name><Segment segment="t1a" /><Segment segment="t1b" /><Segment segment="t1c" /></SegmentNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t0" morphologicalRuleOrder="unordered"><Name>S0</Name><LexicalEntries>{}</LexicalEntries></Stratum><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="cr1 cr2"><Name>S1</Name><MorphologicalRuleDefinitions>{}{}</MorphologicalRuleDefinitions><LexicalEntries>{}{}</LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#,
        entry_xml("S0A", "posV", "a", ""),
        compound_rule_xml("cr1", "posN", "posV", "posN", true, ""),
        compound_rule_xml("cr2", "posN", "posV", "posN", false, ""),
        entry_xml("HD", "posN", "b", ""),
        entry_xml("NH", "posV", "c", ""),
    );
    let m = morpher(&xml);
    // Head-first fallback with higher CharDefId "c" must not panic and still finds S1 compound.
    assert_eq!(
        readings(&m.parse_word("bc")),
        BTreeSet::from(["mHD+mNH".to_string()]),
    );
    // Cross-table S0 root "a" is skipped cleanly rather than reinterpreted in t1.
    assert!(readings(&m.parse_word("ba")).is_empty());
    // Same-table S1 non-head also succeeds when S0 uses a different table.
    assert_eq!(
        readings(&m.parse_word("cb")),
        BTreeSet::from(["mNH+mHD".to_string()]),
    );
}
