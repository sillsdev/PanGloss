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
            lookup_replay: true,
            ..Default::default()
        })
        .build(g.clone());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            lookup_replay: false,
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
                lookup_replay: true,
                ..Default::default()
            })
            .build(g.clone());
        let off = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                lookup_replay: false,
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
