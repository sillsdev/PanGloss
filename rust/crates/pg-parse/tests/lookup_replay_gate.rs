//! The lookup-time stem-name and MPR replay drops alternatives that synthesis would reject, and changes nothing else.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;

fn suffix(id: &str, gate: &str, input_attrs: &str, shape: &str, pers: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" {gate}><Name>{id}</Name>
        <MorphologicalSubrules><MorphologicalSubrule id="{id}Sub">
          <MorphologicalInput {input_attrs}><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
        <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="{pers}" /></OutputHeadFeatures>
        <MorphemeId>{id}M</MorphemeId></MorphologicalRule>"#
    )
}

fn grammar() -> pg_grammar_model::model::Grammar {
    let stem_names = r#"<StemNames>
        <StemName id="sn1" partsOfSpeech="posV"><Name>sn1</Name><Regions>
          <Region><AssignedHeadFeatures><FeatureValue feature="featPers" symbolValues="symP1" /></AssignedHeadFeatures></Region>
          <Region><AssignedHeadFeatures><FeatureValue feature="featPers" symbolValues="symP2" /></AssignedHeadFeatures></Region>
        </Regions></StemName>
        <StemName id="sn2" partsOfSpeech="posV"><Name>sn2</Name><Regions>
          <Region><AssignedHeadFeatures><FeatureValue feature="featPers" symbolValues="symP1" /></AssignedHeadFeatures></Region>
          <Region><AssignedHeadFeatures><FeatureValue feature="featPers" symbolValues="symP3" /></AssignedHeadFeatures></Region>
        </Regions></StemName></StemNames>"#;
    let rules = [
        suffix("stemGated", r#"requiredStemName="sn1""#, "", "+ɯd", "symP1"),
        suffix(
            "mprRequired",
            "",
            r#"requiredMPRFeatures="mprLatinate""#,
            "+t",
            "symP2",
        ),
        suffix(
            "mprExcluded",
            "",
            r#"excludedMPRFeatures="mprGermanic""#,
            "+s",
            "symP3",
        ),
        suffix("plain", "", "", "+n", "symP1"),
    ]
    .concat();
    let lexicon = r#"<LexicalEntry id="eStem" partOfSpeech="posV" ruleFeatures="mprGermanic">
        <Allomorphs>
          <Allomorph id="aSan"><PhoneticShape>san</PhoneticShape></Allomorph>
          <Allomorph id="aSad" stemName="sn1"><PhoneticShape>sad</PhoneticShape></Allomorph>
          <Allomorph id="aSap" stemName="sn2"><PhoneticShape>sap</PhoneticShape></Allomorph>
        </Allomorphs>
        <MorphemeId>stem</MorphemeId></LexicalEntry>"#;
    csharp_port_common::build_grammar_w5(
        stem_names,
        "",
        &rules,
        "stemGated mprRequired mprExcluded plain",
        "",
        lexicon,
    )
}

const WORDS: [&str; 10] = [
    "san", "sanɯd", "sant", "sans", "sadɯd", "sapɯd", "sadt", "saps", "sadn", "sann",
];

#[test]
fn the_replay_keeps_every_analysis_and_saves_synthesis_work() {
    let g = std::sync::Arc::new(grammar());
    let on = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            search: pg_parse::engine_config::SearchSwitches {
                lookup_replay: true,
                ..pg_parse::engine_config::SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            search: pg_parse::engine_config::SearchSwitches {
                lookup_replay: false,
                ..pg_parse::engine_config::SearchSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let (mut steps_on, mut steps_off, mut parsed) = (0, 0, 0);
    for word in WORDS {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        let (mut a_an, mut b_an) = (a.analyses.clone(), b.analyses.clone());
        a_an.sort();
        b_an.sort();
        assert_eq!(a_an, b_an, "{word}");
        parsed += usize::from(!a_an.is_empty());
        steps_on += a.work_steps;
        steps_off += b.work_steps;
    }
    assert!(
        parsed >= 2,
        "control: the fixture must still parse some words"
    );
    assert!(steps_on < steps_off, "on={steps_on} off={steps_off}");
    assert!(on.lookup_replay_work() > 0);
    assert_eq!(off.lookup_replay_work(), 0);
}

fn cooccurrence_grammar(cooc_xml: &str) -> pg_grammar_model::model::Grammar {
    let rules = [
        suffix("sufA", "", "", "+ɯd", "symP1"),
        suffix("sufB", "", "", "+t", "symP2"),
    ]
    .concat();
    let lexicon = r#"<LexicalEntry id="eStem" partOfSpeech="posV">
        <Allomorphs>
          <Allomorph id="aSan"><PhoneticShape>san</PhoneticShape></Allomorph>
        </Allomorphs>
        <MorphemeId>stem</MorphemeId></LexicalEntry>"#;
    csharp_port_common::build_grammar_w5("", cooc_xml, &rules, "sufA sufB", "", lexicon)
}

#[test]
fn exclude_anywhere_root_and_affix_owned_pruned_in_lookup_replay() {
    for (name, cooc_xml, word) in [
        (
            "root-owned allomorph",
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="aSan" otherAllomorphs="sufASub" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "affix-owned allomorph",
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="sufASub" otherAllomorphs="aSan" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "root-owned morpheme",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="eStem" otherMorphemes="sufA" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "affix-owned morpheme",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="sufA" otherMorphemes="eStem" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            "sanɯd",
        ),
    ] {
        let g = std::sync::Arc::new(cooccurrence_grammar(cooc_xml));
        let on = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    lookup_replay: true,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        let off = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    lookup_replay: false,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g);

        let a = on.parse_word(word);
        let b = off.parse_word(word);
        assert!(a.analyses.is_empty(), "{name}: expected rejected parse");
        assert_eq!(a.analyses, b.analyses, "{name}: parity mismatch");
        assert!(
            on.lookup_replay_work() > 0,
            "{name}: lookup replay did not check co-occurrence"
        );
        assert!(
            a.work_steps < b.work_steps,
            "{name}: on={} off={}",
            a.work_steps,
            b.work_steps
        );
        assert_eq!(
            a.candidates_generated, 0,
            "{name}: excluded candidate must not reach synthesis validity"
        );
        assert!(
            b.candidates_generated > 0,
            "{name}: control run without replay should reach synthesis validity"
        );
    }
}

#[test]
fn traced_parse_preserves_cooccurrence_failure_reason() {
    use pg_rules::trace::{FailureReason, TraceNode, TreeTraceSink};

    fn has_reason(
        sink: &TreeTraceSink,
        at: pg_rules::trace::TraceHandle,
        want: FailureReason,
    ) -> bool {
        let node: TraceNode = sink.node(at);
        if node.failure_reason == Some(want) {
            return true;
        }
        node.children.iter().any(|&c| has_reason(sink, c, want))
    }

    for (name, cooc_xml, expected) in [
        (
            "allomorph exclusion",
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="aSan" otherAllomorphs="sufASub" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#,
            FailureReason::AllomorphCoOccurrenceRules,
        ),
        (
            "morpheme exclusion",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="eStem" otherMorphemes="sufA" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            FailureReason::MorphemeCoOccurrenceRules,
        ),
        (
            "affix-affix exclusion",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="sufA" otherMorphemes="sufB" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            FailureReason::MorphemeCoOccurrenceRules,
        ),
    ] {
        let g = std::sync::Arc::new(cooccurrence_grammar(cooc_xml));
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .build(g);
        let sink = TreeTraceSink::with_failure_context();
        let word = if name == "affix-affix exclusion" {
            "sanɯdt"
        } else {
            "sanɯd"
        };
        let (outcome, _) = morpher.parse_word_run(
            word,
            &pg_parse::ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        );
        assert!(outcome.analyses.is_empty(), "{name}: expected rejection");
        let root = sink.root().expect("trace root exists");
        assert!(
            has_reason(&sink, root, expected),
            "{name}: missing {expected:?} in trace"
        );
    }
}

#[test]
fn observed_parse_records_validity_rejected_for_exclude_anywhere() {
    use pg_rules::observations::{Decision, Recorder};
    use pg_rules::word::Word;
    use std::cell::Cell;

    #[derive(Default)]
    struct ValidityObserver {
        count: Cell<usize>,
    }

    impl Recorder for ValidityObserver {
        fn record(&self, decision: Decision<'_>) {
            if matches!(decision, Decision::ValidityRejected { .. }) {
                self.count.set(self.count.get() + 1);
            }
        }

        fn record_at(&self, _word: &Word, decision: Decision<'_>) {
            self.record(decision);
        }
    }

    for (name, cooc_xml, word) in [
        (
            "root-owned allomorph",
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="aSan" otherAllomorphs="sufASub" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "affix-owned allomorph",
            r#"<AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="sufASub" otherAllomorphs="aSan" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "root-owned morpheme",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="eStem" otherMorphemes="sufA" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "affix-owned morpheme",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="sufA" otherMorphemes="eStem" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            "sanɯd",
        ),
        (
            "affix-affix exclusion",
            r#"<MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="sufA" otherMorphemes="sufB" adjacency="anywhere" /></MorphemeCoOccurrenceRules>"#,
            "sanɯdt",
        ),
    ] {
        let g = std::sync::Arc::new(cooccurrence_grammar(cooc_xml));
        let morpher = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .build(g);
        let observer = ValidityObserver::default();
        let (outcome, _) = morpher.parse_word_run(
            word,
            &pg_parse::ParseOptions::default(),
            &pg_parse::ParseRun::default().observer(&observer),
        );
        assert!(outcome.analyses.is_empty(), "{name}: expected rejection");
        assert!(
            observer.count.get() > 0,
            "{name}: expected Decision::ValidityRejected observation"
        );
    }
}

#[test]
fn cross_stratum_merge_equivalent_keeps_allowed_allomorph_pair_under_exclude_anywhere() {
    let xml = r#"<HermitCrabInput><Language><Name>CrossStratumMergeExcl</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name>
<Segment segment="cM" /><Segment segment="cI" /><Segment segment="cD" /><Segment segment="cT" />
</SegmentNaturalClass></NaturalClasses>
<Strata>
<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="mrT">
<Name>Inner</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="mrT" outputPartOfSpeech="posN"><Name>mrT</Name><MorphemeId>T</MorphemeId><MorphologicalSubrules>
<MorphologicalSubrule id="mrT1"><MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>t</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
</MorphologicalSubrules></MorphologicalRule>
</MorphologicalRuleDefinitions>
<LexicalEntries>
<LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>mi</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
</LexicalEntries>
</Stratum>
<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="mrD">
<Name>Outer</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="mrD" outputPartOfSpeech="posN"><Name>mrD</Name><MorphemeId>D</MorphemeId><MorphologicalSubrules>
<MorphologicalSubrule id="mrD1"><MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
<MorphologicalSubrule id="mrD2"><MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
</MorphologicalSubrules></MorphologicalRule>
</MorphologicalRuleDefinitions>
</Stratum>
</Strata>
<AllomorphCoOccurrenceRules>
<AllomorphCoOccurrenceRule type="exclude" primaryAllomorph="mrD1" otherAllomorphs="mrT1" adjacency="anywhere" />
</AllomorphCoOccurrenceRules>
</Language></HermitCrabInput>"#;
    let g = std::sync::Arc::new(pg_grammar::load(xml).expect("grammar loads"));
    let mr_t_idx = g
        .mrules
        .iter()
        .position(|r| matches!(r, pg_grammar_model::model::MorphRuleDef::AffixProcess(d) if d.name.as_deref() == Some("mrT")))
        .expect("mrT exists");
    let mr_d_idx = g
        .mrules
        .iter()
        .position(|r| matches!(r, pg_grammar_model::model::MorphRuleDef::AffixProcess(d) if d.name.as_deref() == Some("mrD")))
        .expect("mrD exists");
    let t1 = g.mrules[mr_t_idx].affix_allomorphs().unwrap()[0].id.0;
    let d1 = g.mrules[mr_d_idx].affix_allomorphs().unwrap()[0].id.0;
    let d2 = g.mrules[mr_d_idx].affix_allomorphs().unwrap()[1].id.0;
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .build(g);
    let outcome = morpher.parse_word("mitd");
    assert!(
        !outcome.analyses.is_empty(),
        "mrD2+mrT1 must survive cross-stratum merge when mrD1 excludes mrT1"
    );
    let has_allowed = outcome.structured.iter().any(|s| {
        s.morph_occurrences.iter().any(|m| m.allomorph_id == d2)
            && s.morph_occurrences.iter().any(|m| m.allomorph_id == t1)
    });
    assert!(
        has_allowed,
        "expected mrD2+mrT1 analysis, got {:?}",
        outcome.structured
    );
    let has_excluded = outcome.structured.iter().any(|s| {
        s.morph_occurrences.iter().any(|m| m.allomorph_id == d1)
            && s.morph_occurrences.iter().any(|m| m.allomorph_id == t1)
    });
    assert!(
        !has_excluded,
        "excluded mrD1+mrT1 must not appear, got {:?}",
        outcome.structured
    );
}

#[test]
fn family_blocking_still_succeeds_under_affix_exclude_anywhere() {
    let xml = r#"<HermitCrabInput><Language><Name>FamilyBlockingExcl</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<HeadFeatures><SymbolicFeature id="featT"><Name>t</Name><Symbols>
<Symbol id="symPast">past</Symbol>
</Symbols></SymbolicFeature></HeadFeatures>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name>
<Segment segment="cM" /><Segment segment="cI" /><Segment segment="cD" /><Segment segment="cT" />
</SegmentNaturalClass></NaturalClasses>
<Families><Family id="fam1">Fam1</Family></Families>
<Strata>
<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="mrD">
<Name>Inner</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="mrD" blockable="true" outputPartOfSpeech="posV"><Name>mrD</Name><MorphemeId>D</MorphemeId>
<MorphologicalSubrules>
<MorphologicalSubrule id="mrD1"><MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
</MorphologicalSubrules>
<OutputHeadFeatures><FeatureValue feature="featT" symbolValues="symPast" /></OutputHeadFeatures>
</MorphologicalRule>
</MorphologicalRuleDefinitions>
<LexicalEntries>
<LexicalEntry id="e1" partOfSpeech="posV" family="fam1"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>mi</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
<LexicalEntry id="e2" partOfSpeech="posV" family="fam1"><MorphemeId>R2</MorphemeId><Allomorphs><Allomorph id="a2"><PhoneticShape>mid</PhoneticShape></Allomorph></Allomorphs><AssignedHeadFeatures><FeatureValue feature="featT" symbolValues="symPast" /></AssignedHeadFeatures></LexicalEntry>
</LexicalEntries>
</Stratum>
<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="mrT">
<Name>Outer</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="mrT" blockable="true" outputPartOfSpeech="posV"><Name>mrT</Name><MorphemeId>T</MorphemeId>
<MorphologicalSubrules>
<MorphologicalSubrule id="mrT1"><MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>t</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
</MorphologicalSubrules>
</MorphologicalRule>
</MorphologicalRuleDefinitions>
</Stratum>
</Strata>
<MorphemeCoOccurrenceRules>
<MorphemeCoOccurrenceRule type="exclude" primaryMorpheme="mrD" otherMorphemes="mrT" adjacency="anywhere" />
</MorphemeCoOccurrenceRules>
</Language></HermitCrabInput>"#;
    let g = std::sync::Arc::new(pg_grammar::load(xml).expect("grammar loads"));
    let e2_m = g.entries[1].morpheme.0;
    let mr_t_idx = g
        .mrules
        .iter()
        .position(|r| matches!(r, pg_grammar_model::model::MorphRuleDef::AffixProcess(d) if d.name.as_deref() == Some("mrT")))
        .expect("mrT exists");
    let mr_t_m = g.mrules[mr_t_idx].morpheme().unwrap().0;
    let cache = pg_rules::cache::RuleCache::build(&g);
    let mr_d_idx = g
        .mrules
        .iter()
        .position(|r| matches!(r, pg_grammar_model::model::MorphRuleDef::AffixProcess(d) if d.name.as_deref() == Some("mrD")))
        .expect("mrD exists");
    let mut trail = pg_rules::trail::Trail::default();
    trail.push(
        Some(pg_grammar_model::model::MRuleId(mr_t_idx as u32)),
        None,
    );
    let mr_d = match &g.mrules[mr_d_idx] {
        pg_grammar_model::model::MorphRuleDef::AffixProcess(d) => d,
        _ => unreachable!(),
    };
    assert!(
        cache
            .facts()
            .exclude_anywhere()
            .is_some_and(|ex| ex.rule_violated(&g, &trail, mr_d)),
        "control: mrD+mrT is an Exclude + Anywhere violation"
    );
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], "mid").unwrap();
    let mut w = pg_rules::word::Word::new(shape, pg_grammar_model::model::StratumId(0));
    w.trail = trail;
    let out = pg_rules::stratum::analyze_last_stratum(
        &g,
        pg_grammar_model::model::StratumId(0),
        w,
        &pg_rules::stratum::AnalyzerConfig::default(),
        None,
        None,
        Some(&cache),
        &pg_rules::stratum::WordBudget::new(usize::MAX),
        &pg_rules::shared_values::SharedValues::default(),
        None,
        pg_rules::stratum::FinalTemplateAnalysisPolicy::default(),
        None,
        &pg_rules::trace::NoopSink,
        pg_rules::trace::TraceHandle::DUMMY,
        None,
    );
    let kept_mr_d_and_mr_t = out.words.words().any(|cw| {
        cw.trail
            .rules()
            .contains(&Some(pg_grammar_model::model::MRuleId(mr_d_idx as u32)))
            && cw
                .trail
                .rules()
                .contains(&Some(pg_grammar_model::model::MRuleId(mr_t_idx as u32)))
    });
    assert!(
        kept_mr_d_and_mr_t,
        "analysis must not prune mrD+mrT when a family below can block e1+mrD to e2"
    );
    let morpher = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .build(g);
    let outcome = morpher.parse_word("midt");
    assert!(
        !outcome.analyses.is_empty(),
        "blocked e1+mrD->e2 followed by mrT must not be pruned early by mrD+mrT exclusion"
    );
    let has_e2_t = outcome
        .structured
        .iter()
        .any(|s| s.morpheme_ids.contains(&e2_m) && s.morpheme_ids.contains(&mr_t_m));
    assert!(
        has_e2_t,
        "expected [R2, T] analysis, got {:?}",
        outcome.structured
    );
}
