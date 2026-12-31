//! Divergence 049: copies holding optional nodes are aligned the way C# `CanAlign` does, with the optional nodes next to each copy's boundaries free to belong to either neighbour. The grammar is invented: a zero-or-more variable copied twice (`redup`), an obligatory syncope `u -> 0 / C _ C#`, and a root `salum`.

use pg_grammar::load;
use pg_grammar_model::model::{Grammar, StratumId};
use pg_parse::Morpher;
use pg_rules::stratum::{AnalyzerConfig, WordBudget};
use pg_rules::Word;

fn grammar() -> Grammar {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>SyncopeRedup</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem><SymbolicFeature id="fCons"><Name>cons</Name><Symbols><Symbol id="consP">+</Symbol><Symbol id="consM">-</Symbol></Symbols></SymbolicFeature><SymbolicFeature id="fPlace"><Name>place</Name><Symbols>@PL@</Symbols></SymbolicFeature></PhonologicalFeatureSystem>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>@SEGS@</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
<FeatureNaturalClass id="ncU"><Name>U</Name><FeatureValue feature="fPlace" symbolValues="pl_u"/></FeatureNaturalClass>
<FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="fCons" symbolValues="consP"/></FeatureNaturalClass>
</NaturalClasses>
<PhonologicalRuleDefinitions><PhonologicalRule id="prSync"><Name>syncope</Name><PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncU"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence/></PhoneticOutput><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncC"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence><SimpleContext naturalClass="ncC"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" morphologicalRuleOrder="unordered" morphologicalRules="mrRedup" phonologicalRules="prSync"><Name>Main</Name>
<MorphologicalRuleDefinitions><MorphologicalRule id="mrRedup" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV"><Name>redup</Name><MorphologicalSubrules><MorphologicalSubrule id="mrRedups"><MorphologicalInput><PhoneticSequence id="rp"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="rp"/><CopyFromInput index="rp"/></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>REDUP</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="e1" partOfSpeech="posV"><Allomorphs><Allomorph id="a1"><PhoneticShape>salum</PhoneticShape></Allomorph></Allomorphs><MorphemeId>SALUM</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
        .replace("@SEGS@", r#"<SegmentDefinition id="c_p"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_p"/></SegmentDefinition><SegmentDefinition id="c_t"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_t"/></SegmentDefinition><SegmentDefinition id="c_k"><Representations><Representation>k</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_k"/></SegmentDefinition><SegmentDefinition id="c_s"><Representations><Representation>s</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_s"/></SegmentDefinition><SegmentDefinition id="c_l"><Representations><Representation>l</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_l"/></SegmentDefinition><SegmentDefinition id="c_m"><Representations><Representation>m</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_m"/></SegmentDefinition><SegmentDefinition id="c_n"><Representations><Representation>n</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fPlace" symbolValues="pl_n"/></SegmentDefinition><SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fCons" symbolValues="consM"/><FeatureValue feature="fPlace" symbolValues="pl_a"/></SegmentDefinition><SegmentDefinition id="c_i"><Representations><Representation>i</Representation></Representations><FeatureValue feature="fCons" symbolValues="consM"/><FeatureValue feature="fPlace" symbolValues="pl_i"/></SegmentDefinition><SegmentDefinition id="c_u"><Representations><Representation>u</Representation></Representations><FeatureValue feature="fCons" symbolValues="consM"/><FeatureValue feature="fPlace" symbolValues="pl_u"/></SegmentDefinition>"#)
        .replace("@PL@", r#"<Symbol id="pl_p">p</Symbol><Symbol id="pl_t">t</Symbol><Symbol id="pl_k">k</Symbol><Symbol id="pl_s">s</Symbol><Symbol id="pl_l">l</Symbol><Symbol id="pl_m">m</Symbol><Symbol id="pl_n">n</Symbol><Symbol id="pl_a">a</Symbol><Symbol id="pl_i">i</Symbol><Symbol id="pl_u">u</Symbol>"#);
    load(&xml).unwrap_or_else(|e| panic!("grammar failed to load: {e}"))
}

/// The analysis of `input` through `stratum` with no filter, no cache and the default final-template policy.
fn analyze_stratum(
    g: &pg_grammar_model::model::Grammar,
    stratum: pg_grammar_model::model::StratumId,
    input: pg_rules::Word,
    cfg: &pg_rules::stratum::AnalyzerConfig,
    budget: &pg_rules::stratum::WordBudget,
) -> pg_rules::stratum::StratumAnalysis {
    pg_rules::stratum::analyze_last_stratum(
        g,
        stratum,
        input,
        cfg,
        None,
        None,
        None,
        budget,
        &pg_rules::shared_values::SharedValues::default(),
        None,
        pg_rules::stratum::FinalTemplateAnalysisPolicy::default(),
        None,
        &pg_rules::trace::NoopSink,
        pg_rules::trace::TraceHandle::DUMMY,
        None,
    )
    .into_analysis()
}

fn redup_outputs(g: &Grammar, word: &str, prune: bool) -> usize {
    let shape = pg_rules::shape_feat::segment_with_features(g, &g.char_tables[0], word)
        .unwrap_or_else(|_| panic!("{word:?} should segment"));
    let config = AnalyzerConfig {
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: prune,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    let stratum = StratumId(0);
    analyze_stratum(
        g,
        stratum,
        Word::new(shape, stratum),
        &config,
        &WordBudget::new(usize::MAX),
    )
    .words
    .into_iter()
    .filter(|w: &Word| !w.trail.is_empty())
    .count()
}

/// The reduplicated and syncopated word `salumsalm`: with the restored `u?` in the second copy only the true split `salum|salum` aligns; every other split is refused, so the number of candidates drops.
#[test]
fn syncope_reduplication_keeps_only_the_true_split() {
    let g = grammar();
    let off = redup_outputs(&g, "salumsalm", false);
    let on = redup_outputs(&g, "salumsalm", true);
    assert!(off >= 5, "unpruned proposes many splits: {off}");
    assert_eq!(on, 1, "only the true split survives (unpruned {off})");
}

/// The true word still parses to its single reading, pruned or not.
#[test]
fn syncope_reduplication_reading_is_unchanged() {
    let g = std::sync::Arc::new(grammar());
    for word in ["salumsalm", "salumsalum", "salum", "salsal"] {
        let on = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: true,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        let off = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: false,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        assert_eq!(
            on.parse_word(word).signature(),
            off.parse_word(word).signature(),
            "{word}"
        );
    }
    let m = Morpher::new(g.clone(), usize::MAX);
    assert!(!m.parse_word("salumsalm").signature().is_empty());
}

/// `#1588` shape: deletions `n -> 0 / #_ + voiceless C V` and `n -> 0 / #_ + N` (run-capable, restoring `n*`), plus whole-word doubling `X = [Seg][Seg][Seg] rest -> X X`.
fn star_edge_doubling_grammar(dir: &str) -> Grammar {
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>StarEdgeDoubling</Name>
<PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem>
  <SymbolicFeature id="fCons"><Name>cons</Name><Symbols><Symbol id="consP">+</Symbol><Symbol id="consM">-</Symbol></Symbols></SymbolicFeature>
  <SymbolicFeature id="fNas"><Name>nas</Name><Symbols><Symbol id="nasP">+</Symbol><Symbol id="nasM">-</Symbol></Symbols></SymbolicFeature>
  <SymbolicFeature id="fVoice"><Name>voice</Name><Symbols><Symbol id="voiceP">+</Symbol><Symbol id="voiceM">-</Symbol></Symbols></SymbolicFeature>
  <SymbolicFeature id="fPlace"><Name>place</Name><Symbols><Symbol id="pl_t">t</Symbol><Symbol id="pl_n">n</Symbol><Symbol id="pl_m">m</Symbol><Symbol id="pl_a">a</Symbol></Symbols></SymbolicFeature>
</PhonologicalFeatureSystem>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>
  <SegmentDefinition id="c_t"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fNas" symbolValues="nasM"/><FeatureValue feature="fVoice" symbolValues="voiceM"/><FeatureValue feature="fPlace" symbolValues="pl_t"/></SegmentDefinition>
  <SegmentDefinition id="c_n"><Representations><Representation>n</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fNas" symbolValues="nasP"/><FeatureValue feature="fVoice" symbolValues="voiceP"/><FeatureValue feature="fPlace" symbolValues="pl_n"/></SegmentDefinition>
  <SegmentDefinition id="c_m"><Representations><Representation>m</Representation></Representations><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fNas" symbolValues="nasP"/><FeatureValue feature="fVoice" symbolValues="voiceP"/><FeatureValue feature="fPlace" symbolValues="pl_m"/></SegmentDefinition>
  <SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fCons" symbolValues="consM"/><FeatureValue feature="fNas" symbolValues="nasM"/><FeatureValue feature="fVoice" symbolValues="voiceP"/><FeatureValue feature="fPlace" symbolValues="pl_a"/></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses>
  <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
  <FeatureNaturalClass id="ncVclC"><Name>VoicelessC</Name><FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fVoice" symbolValues="voiceM"/></FeatureNaturalClass>
  <FeatureNaturalClass id="ncV"><Name>V</Name><FeatureValue feature="fCons" symbolValues="consM"/></FeatureNaturalClass>
  <FeatureNaturalClass id="ncN"><Name>N</Name><FeatureValue feature="fNas" symbolValues="nasP"/></FeatureNaturalClass>
</NaturalClasses>
<PhonologicalRuleDefinitions>
  <PhonologicalRule id="prDelN" multipleApplicationOrder="leftToRightIterative"><Name>delN</Name>
    <PhoneticInput><PhoneticSequence><Segment segment="c_n"/></PhoneticSequence></PhoneticInput>
    <PhonologicalSubrules>
      <PhonologicalSubrule><PhoneticOutput/><Environment>
        <LeftEnvironment><PhoneticTemplate initialBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></LeftEnvironment>
        <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncVclC"/><SimpleContext naturalClass="ncV"/></PhoneticSequence></PhoneticTemplate></RightEnvironment>
      </Environment></PhonologicalSubrule>
      <PhonologicalSubrule><PhoneticOutput/><Environment>
        <LeftEnvironment><PhoneticTemplate initialBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></LeftEnvironment>
        <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncN"/></PhoneticSequence></PhoneticTemplate></RightEnvironment>
      </Environment></PhonologicalSubrule>
    </PhonologicalSubrules>
  </PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="tbl" morphologicalRuleOrder="unordered" morphologicalRules="mrRedup" phonologicalRules="prDelN"><Name>Main</Name>
<MorphologicalRuleDefinitions>
  <MorphologicalRule id="mrRedup" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV"><Name>redup</Name>
    <MorphologicalSubrules><MorphologicalSubrule id="mrRedups" ruleOrder="{dir}">
      <MorphologicalInput>
        <PhoneticSequence id="s1"><SimpleContext naturalClass="ncAny"/></PhoneticSequence>
        <PhoneticSequence id="s2"><SimpleContext naturalClass="ncAny"/></PhoneticSequence>
        <PhoneticSequence id="s3"><SimpleContext naturalClass="ncAny"/></PhoneticSequence>
        <PhoneticSequence id="rest"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence>
      </MorphologicalInput>
      <MorphologicalOutput>
        <CopyFromInput index="s1"/><CopyFromInput index="s2"/><CopyFromInput index="s3"/><CopyFromInput index="rest"/>
        <CopyFromInput index="s1"/><CopyFromInput index="s2"/><CopyFromInput index="s3"/><CopyFromInput index="rest"/>
      </MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
    <MorphemeId>REDUP</MorphemeId>
  </MorphologicalRule>
</MorphologicalRuleDefinitions>
<LexicalEntries>
  <LexicalEntry id="e1" partOfSpeech="posV"><Allomorphs><Allomorph id="a1"><PhoneticShape>ntaa</PhoneticShape></Allomorph></Allomorphs><MorphemeId>NTAA</MorphemeId></LexicalEntry>
  <LexicalEntry id="e2" partOfSpeech="posV"><Allomorphs><Allomorph id="a2"><PhoneticShape>nnn</PhoneticShape></Allomorph></Allomorphs><MorphemeId>NNN</MorphemeId></LexicalEntry>
  <LexicalEntry id="e3" partOfSpeech="posV"><Allomorphs><Allomorph id="a3"><PhoneticShape>nnm</PhoneticShape></Allomorph></Allomorphs><MorphemeId>NNM</MorphemeId></LexicalEntry>
</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
    );
    load(&xml).unwrap_or_else(|e| panic!("star edge doubling grammar failed to load: {e}"))
}

fn redup_outputs_for(g: &Grammar, word: &str, prune: bool) -> Vec<Word> {
    let shape = pg_rules::shape_feat::segment_with_features(g, &g.char_tables[0], word)
        .unwrap_or_else(|_| panic!("{word:?} should segment"));
    let config = AnalyzerConfig {
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: prune,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    let stratum = StratumId(0);
    analyze_stratum(
        g,
        stratum,
        Word::new(shape, stratum),
        &config,
        &WordBudget::new(usize::MAX),
    )
    .words
    .into_iter()
    .filter(|w: &Word| !w.trail.is_empty())
    .collect()
}

#[test]
fn star_edge_doubling_on_taa_and_edge_words() {
    for dir in ["leftToRight", "rightToLeft"] {
        let g = star_edge_doubling_grammar(dir);
        let off = redup_outputs_for(&g, "taa", false);
        let on = redup_outputs_for(&g, "taa", true);
        assert!(
            !off.is_empty(),
            "{dir}: unpruned should propose star-only copy on taa"
        );
        assert_eq!(
            on.len(),
            0,
            "{dir}: pruned must refuse star-only copy on taa (got {} unapplications)",
            on.len()
        );
    }
}

#[test]
fn star_edge_doubling_preserves_valid_readings() {
    for dir in ["leftToRight", "rightToLeft"] {
        let g = std::sync::Arc::new(star_edge_doubling_grammar(dir));
        let on = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: true,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        let off = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: false,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        for word in ["taa", "taantaa", "nnn", "nnm", "m"] {
            assert_eq!(
                on.parse_word(word).signature(),
                off.parse_word(word).signature(),
                "{dir} {word}"
            );
        }
        assert!(
            !on.parse_word("taantaa").signature().is_empty(),
            "{dir}: real doubling across restored n* keeps its reading"
        );
    }
}
