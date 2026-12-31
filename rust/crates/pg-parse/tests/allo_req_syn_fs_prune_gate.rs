//! Early pruning for `AffixAllomorphDef::required_syn_fs` on immutable syntactic features (#1691).

use pg_grammar_model::model::{Grammar, MRuleId, MorphRuleDef};
use pg_parse::engine_config::{CacheSwitches, EngineConfig, EngineSwitches, SearchSwitches};
use pg_parse::Morpher;
use std::sync::Arc;

fn build_xml(
    prules_xml: &str,
    prule_ids: &str,
    mrules_xml: &str,
    mrule_ids: &str,
    templates_xml: &str,
    lexicon_xml: &str,
    families_xml: &str,
) -> Grammar {
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>AlloReqSynFs1691</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <HeadFeatures>
      <SymbolicFeature id="featTitle"><Name>title</Name>
        <Symbols>
          <Symbol id="symYes">yes</Symbol>
          <Symbol id="symNo">no</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featNum"><Name>num</Name>
        <Symbols>
          <Symbol id="symSg">sg</Symbol>
          <Symbol id="symPl">pl</Symbol>
        </Symbols>
      </SymbolicFeature>
    </HeadFeatures>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="fCons"><Name>cons</Name>
        <Symbols>
          <Symbol id="fCons_p">+</Symbol>
          <Symbol id="fCons_m">-</Symbol>
        </Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="fId"><Name>seg</Name>
        <Symbols>
          <Symbol id="sIdA">a</Symbol>
          <Symbol id="sIdB">b</Symbol>
          <Symbol id="sIdC">c</Symbol>
          <Symbol id="sIdD">d</Symbol>
          <Symbol id="sIdK">k</Symbol>
          <Symbol id="sIdL">l</Symbol>
          <Symbol id="sIdQ">q</Symbol>
          <Symbol id="sIdS">s</Symbol>
          <Symbol id="sIdX">x</Symbol>
        </Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTables>
      <CharacterDefinitionTable id="t1">
        <Name>t1</Name>
        <SegmentDefinitions>
          <SegmentDefinition id="sA"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_m" /><FeatureValue feature="fId" symbolValues="sIdA" /></SegmentDefinition>
          <SegmentDefinition id="sB"><Representations><Representation>b</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdB" /></SegmentDefinition>
          <SegmentDefinition id="sC"><Representations><Representation>c</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdC" /></SegmentDefinition>
          <SegmentDefinition id="sD"><Representations><Representation>d</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdD" /></SegmentDefinition>
          <SegmentDefinition id="sK"><Representations><Representation>k</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdK" /></SegmentDefinition>
          <SegmentDefinition id="sL"><Representations><Representation>l</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdL" /></SegmentDefinition>
          <SegmentDefinition id="sQ"><Representations><Representation>q</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdQ" /></SegmentDefinition>
          <SegmentDefinition id="sS"><Representations><Representation>s</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdS" /></SegmentDefinition>
          <SegmentDefinition id="sX"><Representations><Representation>x</Representation></Representations><FeatureValue feature="fCons" symbolValues="fCons_p" /><FeatureValue feature="fId" symbolValues="sIdX" /></SegmentDefinition>
        </SegmentDefinitions>
        <BoundaryDefinitions>
          <BoundaryDefinition id="cBnd"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
        </BoundaryDefinitions>
      </CharacterDefinitionTable>
    </CharacterDefinitionTables>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncX"><Name>x</Name><Segment segment="sX" /></SegmentNaturalClass>
      <SegmentNaturalClass id="ncBnd"><Name>bnd</Name><Segment segment="cBnd" /></SegmentNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>{prules_xml}</PhonologicalRuleDefinitions>
    {families_xml}
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="{mrule_ids}" phonologicalRules="{prule_ids}">
        <Name>S</Name>
        <MorphologicalRuleDefinitions>{mrules_xml}</MorphologicalRuleDefinitions>
        <AffixTemplates>{templates_xml}</AffixTemplates>
        <LexicalEntries>{lexicon_xml}</LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#
    );
    pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture failed to load: {e}\n{xml}"))
}

fn rule_id(g: &Grammar, name: &str) -> MRuleId {
    g.mrules
        .iter()
        .position(|r| match r {
            MorphRuleDef::AffixProcess(d) => d.name.as_deref(),
            MorphRuleDef::Realizational(d) => d.name.as_deref(),
            MorphRuleDef::Compounding(d) => d.name.as_deref(),
        } == Some(name))
        .map(|i| MRuleId(i as u32))
        .unwrap_or_else(|| panic!("missing rule {name}"))
}

fn morphers(g: &Arc<Grammar>) -> (Morpher, Morpher) {
    let on = EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                allo_req_syn_prune: true,
                ..CacheSwitches::default()
            },
            search: SearchSwitches {
                lookup_replay: true,
                ..SearchSwitches::default()
            },
        })
        .build(Arc::clone(g));
    let off = EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                allo_req_syn_prune: false,
                ..CacheSwitches::default()
            },
            search: SearchSwitches {
                lookup_replay: false,
                ..SearchSwitches::default()
            },
        })
        .build(Arc::clone(g));
    (on, off)
}

fn sorted_analyses(m: &Morpher, word: &str) -> (Vec<(String, String)>, usize) {
    let out = m.parse_word(word);
    let mut analyses = out.analyses;
    analyses.sort();
    (analyses, out.work_steps)
}

#[test]
fn optional_slot_deleted_suffix_prunes_non_matching_roots() {
    let prules = r#"
      <PhonologicalRule id="delX" multipleApplicationOrder="leftToRightIterative">
        <Name>delX</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncX" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence /></PhoneticOutput>
            <Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true" /></RightEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>"#;
    let mrules = r#"
      <MorphologicalRule id="mrTitle" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrTitle</Name>
        <OutputHeadFeatures><FeatureValue feature="featNum" symbolValues="symSg" /></OutputHeadFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subTitle">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>TITLE</MorphemeId>
      </MorphologicalRule>
      <MorphologicalRule id="mrCase" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrCase</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subCase">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>CASE</MorphemeId>
      </MorphologicalRule>"#;
    let templates = r#"
      <AffixTemplate id="tN" final="true" requiredPartsOfSpeech="posN">
        <Name>tN</Name>
        <Slot optional="true" morphologicalRules="mrTitle"><Name>title</Name></Slot>
        <Slot optional="true" morphologicalRules="mrCase"><Name>case</Name></Slot>
      </AffixTemplate>"#;
    let lexicon = r#"
      <LexicalEntry id="eTitle" partOfSpeech="posN">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aTitle"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>titleRoot</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="eNo" partOfSpeech="posN">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symNo" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aNo"><PhoneticShape>ca</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>noRoot</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="ePlain1" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aPlain1"><PhoneticShape>da</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>plain1</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="ePlain2" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aPlain2"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>plain2</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="eStemX" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aStemX"><PhoneticShape>bxa</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>stemX</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="ePlain3" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aPlain3"><PhoneticShape>la</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>plain3</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml(
        prules,
        "delX",
        mrules,
        "mrTitle mrCase",
        templates,
        lexicon,
        "",
    ));
    let cache = pg_rules::cache::RuleCache::build(&g);
    let title_id = rule_id(&g, "mrTitle");
    assert!(
        !cache.immutable_syn().rule(title_id).is_empty(),
        "featTitle is untouched by every rule and family; rule projection must be non-empty"
    );

    let (on, off) = morphers(&g);
    let (mut steps_on, mut steps_off) = (0, 0);
    for word in ["ba", "baxa", "ca", "caxa", "da", "daxa", "ka", "la"] {
        let (a_on, s_on) = sorted_analyses(&on, word);
        let (a_off, s_off) = sorted_analyses(&off, word);
        assert_eq!(a_on, a_off, "{word}");
        if matches!(word, "ca" | "da" | "daxa" | "ka" | "la") {
            steps_on += s_on;
            steps_off += s_off;
        }
    }
    let (title_analyses, _) = sorted_analyses(&on, "baxa");
    assert!(
        !title_analyses.is_empty(),
        "control: matching title noun reading must survive"
    );
    let (caxa, _) = sorted_analyses(&on, "caxa");
    assert!(
        caxa.is_empty(),
        "non-title noun must fail allo.required_syn_fs, got {caxa:?}"
    );
    assert!(
        steps_on < steps_off,
        "expected immutable allo.required_syn_fs pruning to save work on non-matching roots: on={steps_on} off={steps_off}"
    );
    assert!(on.lookup_replay_work() > 0);
}

#[test]
fn inner_affix_rule_writing_feature_is_not_pruned() {
    let mrules = r#"
      <MorphologicalRule id="mrInner" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrInner</Name>
        <OutputHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></OutputHeadFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subInner">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>INNER</MorphemeId>
      </MorphologicalRule>
      <MorphologicalRule id="mrOuter" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrOuter</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subOuter">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>OUTER</MorphemeId>
      </MorphologicalRule>"#;
    let lexicon = r#"
      <LexicalEntry id="ePlain" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aPlain"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>plain</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml(
        "",
        "",
        mrules,
        "mrInner mrOuter",
        "",
        lexicon,
        "",
    ));
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(cache
        .immutable_syn()
        .rule(rule_id(&g, "mrOuter"))
        .is_empty());

    let (on, off) = morphers(&g);
    let (a_on, _) = sorted_analyses(&on, "bakx");
    let (a_off, _) = sorted_analyses(&off, "bakx");
    assert_eq!(a_on, a_off);
    assert!(!a_on.is_empty(), "inner rule supplies featTitle=yes");
}

#[test]
fn realizational_rule_writing_feature_is_not_pruned() {
    let mrules = r#"
      <RealizationalRule id="rrTitle">
        <Name>rrTitle</Name>
        <RealizationalFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RealizationalFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subRr">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>k</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>RR</MorphemeId>
      </RealizationalRule>
      <MorphologicalRule id="mrOuter" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrOuter</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subOuter">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>OUTER</MorphemeId>
      </MorphologicalRule>"#;
    let templates = r#"
      <AffixTemplate id="tN" final="true" requiredPartsOfSpeech="posN">
        <Name>tN</Name>
        <Slot optional="true" morphologicalRules="rrTitle"><Name>rr</Name></Slot>
        <Slot optional="true" morphologicalRules="mrOuter"><Name>outer</Name></Slot>
      </AffixTemplate>"#;
    let lexicon = r#"
      <LexicalEntry id="ePlain" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aPlain"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>plain</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml(
        "",
        "",
        mrules,
        "rrTitle mrOuter",
        templates,
        lexicon,
        "",
    ));
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(cache
        .immutable_syn()
        .rule(rule_id(&g, "mrOuter"))
        .is_empty());

    let (on, off) = morphers(&g);
    let (a_on, _) = sorted_analyses(&on, "bakx");
    let (a_off, _) = sorted_analyses(&off, "bakx");
    assert_eq!(a_on, a_off);
    assert!(
        !a_on.is_empty(),
        "realizational rule supplies featTitle=yes"
    );
}

#[test]
fn two_allomorph_rule_preserves_unconstrained_allomorph() {
    let mrules = r#"
      <MorphologicalRule id="mrTwo" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrTwo</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subReq">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>q</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subFree">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>TWO</MorphemeId>
      </MorphologicalRule>"#;
    let lexicon = r#"
      <LexicalEntry id="ePlain" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aPlain"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>plain</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml("", "", mrules, "mrTwo", "", lexicon, ""));
    let cache = pg_rules::cache::RuleCache::build(&g);
    let rid = rule_id(&g, "mrTwo");
    assert!(
        cache.immutable_syn().rule(rid).is_empty(),
        "only one of two allomorphs requires featTitle; rule projection must stay empty"
    );
    let MorphRuleDef::AffixProcess(def) = &g.mrules[rid.0 as usize] else {
        panic!("expected affix rule");
    };
    assert!(!cache
        .immutable_syn()
        .allomorph(def.allomorphs[0].id)
        .is_empty());
    assert!(cache
        .immutable_syn()
        .allomorph(def.allomorphs[1].id)
        .is_empty());

    let (on, off) = morphers(&g);
    for word in ["baq", "bas"] {
        assert_eq!(sorted_analyses(&on, word).0, sorted_analyses(&off, word).0);
    }
    let (baq, _) = sorted_analyses(&on, "baq");
    assert!(baq.is_empty(), "baq must fail subReq, got {baq:?}");
    assert!(!sorted_analyses(&on, "bas").0.is_empty());
}

#[test]
fn compounding_rule_writing_feature_is_not_pruned() {
    let mrules = r#"
      <CompoundingRule id="crTitle" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>crTitle</Name>
        <OutputHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></OutputHeadFeatures>
        <CompoundingSubrules>
          <CompoundingSubrule>
            <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
            <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="h" /><CopyFromInput index="n" /></MorphologicalOutput>
          </CompoundingSubrule>
        </CompoundingSubrules>
      </CompoundingRule>
      <MorphologicalRule id="mrOuter" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrOuter</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subOuter">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>OUTER</MorphemeId>
      </MorphologicalRule>"#;
    let lexicon = r#"
      <LexicalEntry id="eHead" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aHead"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>head</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="eMod" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aMod"><PhoneticShape>ca</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>mod</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml(
        "",
        "",
        mrules,
        "crTitle mrOuter",
        "",
        lexicon,
        "",
    ));
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(cache
        .immutable_syn()
        .rule(rule_id(&g, "mrOuter"))
        .is_empty());

    let (on, off) = morphers(&g);
    let (a_on, _) = sorted_analyses(&on, "bacax");
    let (a_off, _) = sorted_analyses(&off, "bacax");
    assert_eq!(a_on, a_off);
    assert!(
        !a_on.is_empty(),
        "compounding rule supplies featTitle=yes on output"
    );
}

#[test]
fn stem_family_disagreeing_on_feature_is_not_pruned() {
    let mrules = r#"
      <MorphologicalRule id="mrTitle" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrTitle</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subTitle">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>TITLE</MorphemeId>
      </MorphologicalRule>"#;
    let families = r#"<Families><Family id="famTitle">TITLE</Family></Families>"#;
    let lexicon = r#"
      <LexicalEntry id="eNo" partOfSpeech="posN" family="famTitle">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symNo" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aNo"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>baseRoot</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="eYes" partOfSpeech="posN" family="famTitle">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aYes"><PhoneticShape>ca</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>titleRoot</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml("", "", mrules, "mrTitle", "", lexicon, families));
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(
        cache
            .immutable_syn()
            .rule(rule_id(&g, "mrTitle"))
            .is_empty(),
        "family members disagree on featTitle; rule projection must stay empty"
    );
}

#[test]
fn right_edge_required_env_prunes_empty_trail_and_keeps_followed_suffix() {
    let prules = r#"
      <PhonologicalRule id="delX" multipleApplicationOrder="leftToRightIterative">
        <Name>delX</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncX" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence /></PhoneticOutput>
            <Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true" /></RightEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>"#;
    let mrules = r#"
      <MorphologicalRule id="mrTitle" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrTitle</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subTitle">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncAny" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>TITLE</MorphemeId>
      </MorphologicalRule>
      <MorphologicalRule id="mrCase" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrCase</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subCase">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>CASE</MorphemeId>
      </MorphologicalRule>"#;
    let templates = r#"
      <AffixTemplate id="tN" final="true" requiredPartsOfSpeech="posN">
        <Name>tN</Name>
        <Slot optional="true" morphologicalRules="mrTitle"><Name>title</Name></Slot>
        <Slot optional="true" morphologicalRules="mrCase"><Name>case</Name></Slot>
      </AffixTemplate>"#;
    let lexicon = r#"
      <LexicalEntry id="eTitle" partOfSpeech="posN">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aTitle"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>titleRoot</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="eStemX" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aStemX"><PhoneticShape>bxa</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>stemX</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml(
        prules,
        "delX",
        mrules,
        "mrTitle mrCase",
        templates,
        lexicon,
        "",
    ));
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(cache
        .facts()
        .rule_requires_right_seg(rule_id(&g, "mrTitle")));

    let (on, off) = morphers(&g);
    for word in ["baxa", "bax", "ba", "bxa"] {
        assert_eq!(
            sorted_analyses(&on, word).0,
            sorted_analyses(&off, word).0,
            "{word}"
        );
    }
    assert!(!sorted_analyses(&on, "baxa").0.is_empty());
    assert!(sorted_analyses(&on, "bax").0.is_empty());

    let epenthesis = r#"
      <PhonologicalRule id="insA" multipleApplicationOrder="leftToRightIterative">
        <Name>insA</Name>
        <PhoneticInput><PhoneticSequence /></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><Segment segment="sA" /></PhoneticSequence></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncX" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true" /></RightEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>"#;
    let g_ins = Arc::new(build_xml(
        epenthesis,
        "insA",
        mrules,
        "mrTitle mrCase",
        templates,
        lexicon,
        "",
    ));
    let cache_ins = pg_rules::cache::RuleCache::build(&g_ins);
    assert!(!cache_ins
        .facts()
        .rule_requires_right_seg(rule_id(&g_ins, "mrTitle")));
}

#[test]
fn affixed_non_head_preserves_compound_when_head_satisfies_allo_req_syn_fs() {
    let mrules = r#"
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrS</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subS">
            <RequiredHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></RequiredHeadFeatures>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>SUF</MorphemeId>
      </MorphologicalRule>
      <CompoundingRule id="crDer" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN" deriveBeforeCompounding="true">
        <Name>crDer</Name>
        <CompoundingSubrules>
          <CompoundingSubrule>
            <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
            <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="n" /><CopyFromInput index="h" /></MorphologicalOutput>
          </CompoundingSubrule>
        </CompoundingSubrules>
      </CompoundingRule>"#;
    let lexicon = r#"
      <LexicalEntry id="eMod" partOfSpeech="posN">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symNo" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aMod"><PhoneticShape>ca</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>mod</MorphemeId>
      </LexicalEntry>
      <LexicalEntry id="eHead" partOfSpeech="posN">
        <AssignedHeadFeatures><FeatureValue feature="featTitle" symbolValues="symYes" /></AssignedHeadFeatures>
        <Allomorphs><Allomorph id="aHead"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>head</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml("", "", mrules, "mrS crDer", "", lexicon, ""));
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(
        !cache.immutable_syn().rule(rule_id(&g, "mrS")).is_empty(),
        "mrS's allomorph constrains untouched featTitle; head narrowing stays enabled"
    );

    let (on, off) = morphers(&g);
    let (a_on, _) = sorted_analyses(&on, "caxba");
    let (a_off, _) = sorted_analyses(&off, "caxba");
    assert_eq!(a_on, a_off, "pruned must match unpruned baseline");
    assert!(
        !a_on.is_empty(),
        "compound [eMod(title=no)+mrS(allo req title=yes)]+eHead(title=yes) is valid on the head's syn_fs"
    );
}

#[test]
fn boundary_epenthesis_and_boundary_in_segment_class_are_not_pruned() {
    let prules = r#"
      <PhonologicalRule id="insBnd" multipleApplicationOrder="leftToRightIterative">
        <Name>insBnd</Name>
        <PhoneticInput><PhoneticSequence /></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><BoundaryMarker boundary="cBnd" /></PhoneticSequence></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncX" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true" /></RightEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>"#;
    let mrules = r#"
      <MorphologicalRule id="mrBnd" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
        <Name>mrBnd</Name>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subBnd">
            <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncBnd" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
        <MorphemeId>BND</MorphemeId>
      </MorphologicalRule>"#;
    let lexicon = r#"
      <LexicalEntry id="eHead" partOfSpeech="posN">
        <Allomorphs><Allomorph id="aHead"><PhoneticShape>ba</PhoneticShape></Allomorph></Allomorphs>
        <MorphemeId>head</MorphemeId>
      </LexicalEntry>"#;
    let g = Arc::new(build_xml(
        prules, "insBnd", mrules, "mrBnd", "", lexicon, "",
    ));
    let nc_bnd = g
        .natural_classes
        .iter()
        .find(|nc| nc.xml_id == "ncBnd")
        .expect("ncBnd loaded");
    assert!(
        matches!(&nc_bnd.kind, pg_grammar_model::model::NaturalClassKind::Segments(ids) if ids.len() == 1),
        "ncBnd must contain the cBnd boundary chardef"
    );
    let cache = pg_rules::cache::RuleCache::build(&g);
    assert!(
        !cache
            .facts()
            .rule_requires_right_seg(rule_id(&g, "mrBnd")),
        "boundary-only epenthesis and boundary-containing SegmentNaturalClass must disable right-edge pruning"
    );

    let (on, off) = morphers(&g);
    let (a_on, _) = sorted_analyses(&on, "bax");
    let (a_off, _) = sorted_analyses(&off, "bax");
    assert_eq!(a_on, a_off);
    assert!(
        !a_on.is_empty(),
        "boundary-only epenthesis must satisfy _ [ncBnd] so the reading exists"
    );

    let g_class = Arc::new(build_xml("", "", mrules, "mrBnd", "", lexicon, ""));
    let cache_class = pg_rules::cache::RuleCache::build(&g_class);
    assert!(
        !cache_class
            .facts()
            .rule_requires_right_seg(rule_id(&g_class, "mrBnd")),
        "a SegmentNaturalClass containing a boundary must drop its minimum segment count to 0 even without epenthesis"
    );
}
