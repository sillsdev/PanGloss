use super::*;
use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::MprSet;

/// Two tables/strata with deliberately misaligned raw indices: `t0`'s segment "z" and `t1`'s "q" both sit at index 0 but carry opposite feature values, so a wrongly-table-0-resolved `ncQ` can never match a real `t1` "q".
const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OwningTableProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="featF">
        <Name>f</Name>
        <Symbols><Symbol id="fp">+</Symbol><Symbol id="fm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t0">
      <Name>T0</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0z">
          <Representations><Representation>z</Representation></Representations>
          <FeatureValue feature="featF" symbolValues="fp" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <CharacterDefinitionTable id="t1">
      <Name>T1</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c1q">
          <Representations><Representation>q</Representation></Representations>
          <FeatureValue feature="featF" symbolValues="fm" />
        </SegmentDefinition>
        <SegmentDefinition id="c1p">
          <Representations><Representation>p</Representation></Representations>
          <FeatureValue feature="featF" symbolValues="fp" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncQ"><Name>Q</Name><Segment segment="c1q" /></SegmentNaturalClass>
      <SegmentNaturalClass id="ncP"><Name>P</Name><Segment segment="c1p" /></SegmentNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="prQtoP">
        <Name>qtop</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncQ" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncP" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t0" morphologicalRuleOrder="unordered">
        <Name>S0</Name>
      </Stratum>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" phonologicalRules="prQtoP">
        <Name>S1</Name>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn load() -> Grammar {
    pg_grammar::load(XML).unwrap_or_else(|e| panic!("owning-table probe grammar loads: {e}"))
}

#[test]
fn owning_table_for_prule_resolves_the_rules_own_stratum_not_table_zero() {
    let g = load();
    assert_eq!(
        g.char_tables.len(),
        2,
        "fixture must declare exactly 2 tables"
    );
    assert_eq!(g.strata.len(), 2, "fixture must declare exactly 2 strata");
    assert_eq!(
        g.prules.len(),
        1,
        "fixture declares exactly 1 phonological rule"
    );

    let table = owning_table_for_prule(&g, PRuleId(0))
        .expect("prQtoP is wired into stratum S1's own phonologicalRules cascade");
    assert_eq!(
        table,
        TableId(1),
        "prQtoP belongs to stratum S1 (table 1) -- owning_table_for_prule must NOT return \
         table 0"
    );
}

/// Runs the rule through the real cached production path on a `t1`-native "q" segment: if `ncQ` is ever wrongly compiled against table 0 again, synthesis finds nothing and this test fails.
#[test]
fn cached_synthesis_resolves_natural_classes_against_the_rules_own_table_not_table_zero() {
    let g = load();
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("prQtoP must load as a PhonRuleDef::Rewrite");
    };
    let cache = RuleCache::build(&g);

    let t1 = &g.char_tables[1];
    let input =
        crate::shape_feat::segment_with_features(&g, t1, "q").expect("\"q\" segments against t1");

    let out: Vec<_> = rewrite::synthesis::synthesize_with_mpr_cached_stats(
        &g,
        PRuleId(0),
        rule,
        &input,
        &FeatureStruct::EMPTY,
        &MprSet::EMPTY,
        &cache,
        None,
    )
    .map(|rewritten| rewritten.shape)
    .into_iter()
    .collect();
    assert_eq!(
        out.len(),
        1,
        "prQtoP must fire on a genuine t1 \"q\" segment when its own natural classes are \
         resolved against t1 (its real owning table); an empty result here means ncQ/ncP were \
         wrongly compiled against table 0 instead"
    );

    // The interior node's lanes must match "p"'s (f=+), not "z"'s -- an independent check from the match-at-all proof above, since both happen to share f=+.
    let p_lanes = t1
        .get(pg_grammar_model::chardef::CharDefId(1))
        .feature_lanes()
        .to_vec();
    let interior: Vec<usize> = (0..out[0].len())
        .filter(|&i| matches!(out[0].kind(i), pg_shape::NodeKind::Segment))
        .collect();
    assert_eq!(interior.len(), 1, "exactly one segment node");
    assert_eq!(
        &out[0].node_lanes(interior[0])[..p_lanes.len()],
        p_lanes,
        "the rewritten node must carry ncP's (t1's \"p\") own lanes"
    );
    assert_eq!(out[0].node_lanes(interior[0]).len(), p_lanes.len() + 1);
    assert_eq!(
        out[0].node_lanes(interior[0])[p_lanes.len()],
        pg_grammar_model::membership::DEFINED
            | pg_grammar_model::membership::FEATURELESS
            | pg_grammar_model::membership::BOUNDARY,
        "ncP is an explicit segment list: it admits authored members, including featureless ones and boundaries, but no provisional letter"
    );
}

/// Same regression as the two tests above, but for an affix allomorph's own LHS/RHS pattern rather than a phonological rule's environment.
#[test]
fn cached_affix_synthesis_resolves_the_allomorphs_own_lhs_rhs_pattern_against_its_own_table_not_table_zero(
) {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OwningTableAffixProbe</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech>
    </PartsOfSpeech>
    <HeadFeatures />
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="featF">
        <Name>f</Name>
        <Symbols><Symbol id="fp">+</Symbol><Symbol id="fm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t0">
      <Name>T0</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0z">
          <Representations><Representation>z</Representation></Representations>
          <FeatureValue feature="featF" symbolValues="fp" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <CharacterDefinitionTable id="t1">
      <Name>T1</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c1q">
          <Representations><Representation>q</Representation></Representations>
          <FeatureValue feature="featF" symbolValues="fm" />
        </SegmentDefinition>
        <SegmentDefinition id="c1p">
          <Representations><Representation>p</Representation></Representations>
          <FeatureValue feature="featF" symbolValues="fp" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncQ"><Name>Q</Name><Segment segment="c1q" /></SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t0" morphologicalRuleOrder="unordered">
        <Name>S0</Name>
      </Stratum>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrQtoQP">
        <Name>S1</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrQtoQP" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>plus-p</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subQP">
                <MorphologicalInput>
                  <PhoneticSequence id="stem"><SimpleContext naturalClass="ncQ" /></PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem" />
                  <InsertSegments><PhoneticShape>p</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eQ" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aQ"><PhoneticShape>q</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>root</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;
    let g = pg_grammar::load(XML)
        .unwrap_or_else(|e| panic!("owning-table affix probe grammar loads: {e}"));
    assert_eq!(
        g.char_tables.len(),
        2,
        "fixture must declare exactly 2 tables"
    );
    assert_eq!(g.strata.len(), 2, "fixture must declare exactly 2 strata");
    assert_eq!(
        g.mrules.len(),
        1,
        "fixture declares exactly 1 morphological rule"
    );
    assert_eq!(
        g.entries.len(),
        1,
        "fixture declares exactly 1 lexical entry"
    );

    let cache = RuleCache::build(&g);
    let mrid = MRuleId(0);
    let rule = &g.mrules[0];

    let word = morph::seed_from_entry(
        &g,
        pg_grammar_model::model::LexEntryId(0),
        FeatureStruct::EMPTY,
    );
    assert_eq!(
        word.stratum,
        pg_grammar_model::model::StratumId(1),
        "the root entry must load onto S1 (table t1), not S0"
    );

    let out = morph::synthesize_cached(&g, mrid, &word, rule, &cache);
    assert_eq!(
        out.len(),
        1,
        "mrQtoQP must fire on a genuine t1 \"q\" root when ncQ (its allomorph's own LHS \
         pattern) is resolved against t1 (its real owning table); an empty result here means \
         ncQ was wrongly compiled against table 0 instead"
    );

    let w = &out[0];
    let interior: Vec<usize> = (0..w.shape.len())
        .filter(|&i| matches!(w.shape.kind(i), pg_shape::NodeKind::Segment))
        .collect();
    assert_eq!(interior.len(), 2, "the root \"q\" plus the inserted \"p\"");

    let t1 = &g.char_tables[1];
    let q_lanes = t1
        .get(pg_grammar_model::chardef::CharDefId(0))
        .feature_lanes()
        .to_vec();
    let p_lanes = t1
        .get(pg_grammar_model::chardef::CharDefId(1))
        .feature_lanes()
        .to_vec();
    assert_eq!(
        &w.shape.node_lanes(interior[0])[..q_lanes.len()],
        q_lanes,
        "the copied root node must keep t1's own \"q\" lanes"
    );
    assert_eq!(w.shape.node_lanes(interior[0]).len(), q_lanes.len() + 1);
    assert_eq!(
        w.shape.node_lanes(interior[0])[q_lanes.len()],
        pg_grammar_model::membership::DEFINED,
        "the copied q retains its authored feature-valued definition's eligibility"
    );
    assert_eq!(
        &w.shape.node_lanes(interior[1])[..p_lanes.len()],
        p_lanes,
        "the inserted node must carry t1's own \"p\" lanes (cd_lanes resolved against t1), \
         not t0's"
    );
    assert_eq!(w.shape.node_lanes(interior[1]).len(), p_lanes.len() + 1);
    assert_eq!(
        w.shape.node_lanes(interior[1])[p_lanes.len()],
        pg_grammar_model::membership::DEFINED,
        "literal insertion gives p its own authored feature-valued definition's eligibility"
    );
}

#[test]
fn owning_tables_match_linear_lookup_with_first_stratum_wins() {
    let mut g = load();
    g.strata[0].prules.push(PRuleId(0));
    let mr = MRuleId(0);
    g.mrules.push(MorphRuleDef::Compounding(CompoundingRuleDef {
        xml_id: "cmp_shared".into(),
        source_guid: None,
        name: Some("shared".into()),
        blockable: false,
        max_apps: 1,
        inflect_before_compounding: false,
        derive_before_compounding: false,
        require_affixed_non_head: false,
        head_required_syn_fs: pg_featstruct::FsId(0),
        non_head_required_syn_fs: pg_featstruct::FsId(0),
        out_syn_fs: pg_featstruct::FsId(0),
        head_prod_restrictions_mpr: MprSet::default(),
        non_head_prod_restrictions_mpr: MprSet::default(),
        output_prod_restrictions_mpr: MprSet::default(),
        obligatory_features: Vec::new(),
        subrules: Vec::new(),
    }));
    g.strata[0].mrules.push(mr);
    g.strata[1].mrules.push(mr);

    let tables = OwningTables::build(&g);
    assert_eq!(
        tables.prule(PRuleId(0)),
        owning_table_for_prule(&g, PRuleId(0))
    );
    assert_eq!(tables.prule(PRuleId(0)), Some(TableId(0)));
    assert_eq!(tables.mrule(mr), owning_table_for_mrule(&g, mr));
    assert_eq!(tables.mrule(mr), Some(TableId(0)));
}

#[test]
fn build_env_cache_deduplicates_identical_patterns_and_isolates_tables() {
    use pg_grammar_model::chardef::CharDefId;
    use pg_grammar_model::featsys::FlatIndex;
    use pg_grammar_model::model::{
        AffixAllomorphDef, AffixProcessRuleDef, AllomorphOwner, AlphaVar, EnvironmentDef,
        EnvironmentSource, LexEntryDef, MRuleId, MorphemeId, MorphemeInfo, NatClassId,
        ReduplicationHint, RootAllomorphDef, SegmentedText, SimpleContext, StratumId, VarId,
        VarTable,
    };

    let mut g = load();
    let s0 = StratumId(0);
    let s1 = StratumId(1);
    let mk_morph = |key: &str, stratum: StratumId| MorphemeInfo {
        xml_key: key.into(),
        source_msa_guid: None,
        source_msa_class: None,
        source_infl_type_guid: None,
        owner: None,
        morph_id: None,
        gloss: None,
        stratum,
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    };
    g.morphemes.push(mk_morph("m0", s0));
    g.morphemes.push(mk_morph("m1", s1));
    g.morphemes.push(mk_morph("m_aff", s1));
    let m0 = MorphemeId(0);
    let m1 = MorphemeId(1);
    let m_aff = MorphemeId(2);

    let pat_cd0 = Pattern {
        nodes: vec![PatternNode::CharDef(CharDefId(0))],
    };
    let pat_cd1 = Pattern {
        nodes: vec![PatternNode::CharDef(CharDefId(1))],
    };
    let pat_left_anchor = Pattern {
        nodes: vec![PatternNode::Anchor(AnchorSide::Left)],
    };
    let pat_right_anchor = Pattern {
        nodes: vec![PatternNode::Anchor(AnchorSide::Right)],
    };
    let pat_ctx_nc0 = Pattern {
        nodes: vec![PatternNode::Context(SimpleContext {
            nat_class: NatClassId(0),
            vars: Vec::new(),
        })],
    };
    let pat_quant_q = Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 0,
            max: Some(2),
            children: vec![PatternNode::CharDef(CharDefId(0))],
        }],
    };
    let pat_empty = Pattern { nodes: Vec::new() };

    let env_t0 = EnvironmentDef {
        require: true,
        left: Some(pat_cd0.clone()),
        right: Some(pat_empty.clone()),
        source: Some(EnvironmentSource {
            id: Some("env_a".into()),
            guid: None,
            text: Some("z _".into()),
        }),
    };
    let env_t1_a = EnvironmentDef {
        require: true,
        left: Some(pat_cd0.clone()),
        right: Some(pat_cd0.clone()),
        source: Some(EnvironmentSource {
            id: Some("env_b".into()),
            guid: None,
            text: Some("q _ q".into()),
        }),
    };
    let env_t1_b = EnvironmentDef {
        require: false,
        left: Some(pat_cd0.clone()),
        right: Some(pat_cd1.clone()),
        source: Some(EnvironmentSource {
            id: Some("env_c".into()),
            guid: None,
            text: Some("q _ p".into()),
        }),
    };
    let env_anchors = EnvironmentDef {
        require: true,
        left: Some(pat_left_anchor.clone()),
        right: Some(pat_right_anchor.clone()),
        source: None,
    };
    let env_ctx_quant = EnvironmentDef {
        require: true,
        left: Some(pat_ctx_nc0.clone()),
        right: Some(pat_quant_q.clone()),
        source: None,
    };

    let mk_entry = |id: &str, m: MorphemeId, allo_id: u32, envs: Vec<EnvironmentDef>| LexEntryDef {
        authored_id: id.into(),
        source_guid: None,
        morpheme: m,
        syn_fs: pg_featstruct::FsId(0),
        mpr: MprSet::default(),
        partial_reason: None,
        family: None,
        lexeme_morph_type: None,
        allomorphs: vec![RootAllomorphDef {
            id: AllomorphId(allo_id),
            xml_key: format!("allo_{allo_id}"),
            shape: SegmentedText {
                text: String::new(),
                shape: pg_shape::Shape::default(),
            },
            is_bound: false,
            environments: envs,
            co_occurrence: Vec::new(),
            properties: Vec::new(),
            stem_name: None,
            is_pattern: false,
        }],
    };

    g.entries.extend([
        mk_entry("e0", m0, 0, vec![env_t0]),
        mk_entry(
            "e1",
            m1,
            1,
            vec![env_t1_a.clone(), env_anchors.clone(), env_ctx_quant.clone()],
        ),
        mk_entry("e2", m1, 2, vec![env_t1_b, env_anchors, env_ctx_quant]),
    ]);
    g.allomorph_owners.extend([
        AllomorphOwner::Root(pg_grammar_model::model::LexEntryId(0), 0),
        AllomorphOwner::Root(pg_grammar_model::model::LexEntryId(1), 0),
        AllomorphOwner::Root(pg_grammar_model::model::LexEntryId(2), 0),
    ]);

    g.mrules
        .push(MorphRuleDef::AffixProcess(AffixProcessRuleDef {
            morpheme: m_aff,
            name: Some("aff_dedup".into()),
            blockable: false,
            partial_reason: None,
            max_apps: 1,
            required_syn_fs: pg_featstruct::FsId(0),
            out_syn_fs: pg_featstruct::FsId(0),
            obligatory_features: Vec::new(),
            required_stem_name: None,
            is_template_rule: false,
            is_clitic_rule: None,
            allomorphs: vec![AffixAllomorphDef {
                id: AllomorphId(3),
                xml_key: "aff_allo_3".into(),
                environments: vec![env_t1_a],
                env_guids: Vec::new(),
                co_occurrence: Vec::new(),
                required_syn_fs: pg_featstruct::FsId(0),
                vars: VarTable::default(),
                required_mpr: MprSet::default(),
                excluded_mpr: MprSet::default(),
                out_mpr: MprSet::default(),
                redup_hint: ReduplicationHint::Implicit,
                lhs: Vec::new(),
                rhs: Vec::new(),
                properties: Vec::new(),
            }],
        }));
    g.allomorph_owners
        .push(AllomorphOwner::Affix(MRuleId(0), 0));

    let cache = RuleCache::build(&g);

    let t0_left = cache.allomorph(AllomorphId(0)).envs[0].0.as_ref().unwrap();
    let t0_right_empty = &cache.allomorph(AllomorphId(0)).envs[0].1;
    let t1_e1_left = cache.allomorph(AllomorphId(1)).envs[0].0.as_ref().unwrap();
    let t1_e1_right = cache.allomorph(AllomorphId(1)).envs[0].1.as_ref().unwrap();
    let t1_e1_anchor_l = cache.allomorph(AllomorphId(1)).envs[1].0.as_ref().unwrap();
    let t1_e1_anchor_r = cache.allomorph(AllomorphId(1)).envs[1].1.as_ref().unwrap();
    let t1_e1_ctx = cache.allomorph(AllomorphId(1)).envs[2].0.as_ref().unwrap();
    let t1_e1_quant = cache.allomorph(AllomorphId(1)).envs[2].1.as_ref().unwrap();
    let t1_e2_left = cache.allomorph(AllomorphId(2)).envs[0].0.as_ref().unwrap();
    let t1_e2_right = cache.allomorph(AllomorphId(2)).envs[0].1.as_ref().unwrap();
    let t1_e2_anchor_l = cache.allomorph(AllomorphId(2)).envs[1].0.as_ref().unwrap();
    let t1_e2_anchor_r = cache.allomorph(AllomorphId(2)).envs[1].1.as_ref().unwrap();
    let t1_e2_ctx = cache.allomorph(AllomorphId(2)).envs[2].0.as_ref().unwrap();
    let t1_e2_quant = cache.allomorph(AllomorphId(2)).envs[2].1.as_ref().unwrap();
    let t1_aff_left = cache.allomorph(AllomorphId(3)).envs[0].0.as_ref().unwrap();
    let t1_aff_right = cache.allomorph(AllomorphId(3)).envs[0].1.as_ref().unwrap();

    // Empty pattern compiles to None.
    assert!(t0_right_empty.is_none());
    // Same table + same pattern shares the exact Arc across left/right, root/root, and root/affix, even when `require` and `source` differ.
    assert!(Arc::ptr_eq(t1_e1_left, t1_e1_right));
    assert!(Arc::ptr_eq(t1_e1_left, t1_e2_left));
    assert!(Arc::ptr_eq(t1_e1_left, t1_aff_left));
    assert!(Arc::ptr_eq(t1_e1_left, t1_aff_right));
    assert!(Arc::ptr_eq(t1_e1_anchor_l, t1_e2_anchor_l));
    assert!(Arc::ptr_eq(t1_e1_anchor_r, t1_e2_anchor_r));
    assert!(Arc::ptr_eq(t1_e1_ctx, t1_e2_ctx));
    assert!(Arc::ptr_eq(t1_e1_quant, t1_e2_quant));
    // Different tables or different patterns do NOT alias.
    assert!(!Arc::ptr_eq(t0_left, t1_e1_left));
    assert!(!Arc::ptr_eq(t1_e1_left, t1_e2_right));
    assert!(!Arc::ptr_eq(t1_e1_anchor_l, t1_e1_anchor_r));
    assert!(!Arc::ptr_eq(t1_e1_ctx, t1_e1_quant));

    // Cached EnvFsts match freshly compiled EnvFsts on concrete segment inputs (including Anchor, Context, and Quantifier).
    let shape_q = pg_grammar_model::segment::segment(&g.char_tables[1], "q").unwrap();
    let shape_p = pg_grammar_model::segment::segment(&g.char_tables[1], "p").unwrap();
    let shape_qq = pg_grammar_model::segment::segment(&g.char_tables[1], "qq").unwrap();
    let (segs_q, _) = morph::transfer::segs_of(&g, TableId(1), &shape_q, true);
    let (segs_p, _) = morph::transfer::segs_of(&g, TableId(1), &shape_p, true);
    let (segs_qq, _) = morph::transfer::segs_of(&g, TableId(1), &shape_qq, true);
    let segs_empty: Vec<pg_fst::Segment> = Vec::new();
    let fresh_cd0 = rewrite::env::compile_env_allomorph(&g, TableId(1), Some(&pat_cd0));
    let fresh_cd1 = rewrite::env::compile_env_allomorph(&g, TableId(1), Some(&pat_cd1));
    let fresh_anchor_l =
        rewrite::env::compile_env_allomorph(&g, TableId(1), Some(&pat_left_anchor));
    let fresh_anchor_r =
        rewrite::env::compile_env_allomorph(&g, TableId(1), Some(&pat_right_anchor));
    let fresh_ctx = rewrite::env::compile_env_allomorph(&g, TableId(1), Some(&pat_ctx_nc0));
    let fresh_quant = rewrite::env::compile_env_allomorph(&g, TableId(1), Some(&pat_quant_q));
    for segs in [&segs_q, &segs_p, &segs_qq, &segs_empty] {
        for reverse in [true, false] {
            let boundary = if reverse { segs.len() } else { 0 };
            for (cached, fresh) in [
                (t1_e1_left, fresh_cd0.as_ref()),
                (t1_e2_right, fresh_cd1.as_ref()),
                (t1_e1_anchor_l, fresh_anchor_l.as_ref()),
                (t1_e1_anchor_r, fresh_anchor_r.as_ref()),
                (t1_e1_ctx, fresh_ctx.as_ref()),
                (t1_e1_quant, fresh_quant.as_ref()),
            ] {
                assert_eq!(
                    rewrite::env::independent_env_ok(&g, Some(cached), segs, boundary, reverse),
                    rewrite::env::independent_env_ok(&g, fresh, segs, boundary, reverse),
                );
            }
        }
    }

    // Verify EnvPatternKey distinguishes Context vars, Quantifier bounds, Segments, and Anchors.
    let hash_of = |k: EnvPatternKey<'_>| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        k.hash(&mut h);
        h.finish()
    };
    let ctx_plus = Pattern {
        nodes: vec![PatternNode::Context(SimpleContext {
            nat_class: NatClassId(0),
            vars: vec![AlphaVar {
                feature: FlatIndex(0),
                var: VarId(0),
                plus: true,
            }],
        })],
    };
    let ctx_minus = Pattern {
        nodes: vec![PatternNode::Context(SimpleContext {
            nat_class: NatClassId(0),
            vars: vec![AlphaVar {
                feature: FlatIndex(0),
                var: VarId(0),
                plus: false,
            }],
        })],
    };
    let quant_0_2 = pat_quant_q.clone();
    let quant_0_3 = Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 0,
            max: Some(3),
            children: vec![PatternNode::CharDef(CharDefId(0))],
        }],
    };
    let quant_1_2 = Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 1,
            max: Some(2),
            children: vec![PatternNode::CharDef(CharDefId(0))],
        }],
    };
    let segs_t1_q = Pattern {
        nodes: vec![PatternNode::Segments {
            table: TableId(1),
            shape: SegmentedText {
                text: "q".into(),
                shape: shape_q.clone(),
            },
        }],
    };
    let segs_t0_q = Pattern {
        nodes: vec![PatternNode::Segments {
            table: TableId(0),
            shape: SegmentedText {
                text: "q".into(),
                shape: shape_q.clone(),
            },
        }],
    };
    let segs_t1_p = Pattern {
        nodes: vec![PatternNode::Segments {
            table: TableId(1),
            shape: SegmentedText {
                text: "p".into(),
                shape: shape_p,
            },
        }],
    };
    for (a, b) in [
        (&ctx_plus, &ctx_minus),
        (&quant_0_2, &quant_0_3),
        (&quant_0_2, &quant_1_2),
        (&segs_t1_q, &segs_t0_q),
        (&segs_t1_q, &segs_t1_p),
        (&pat_left_anchor, &pat_right_anchor),
    ] {
        assert_ne!(EnvPatternKey(TableId(0), a), EnvPatternKey(TableId(0), b));
        assert_ne!(
            hash_of(EnvPatternKey(TableId(0), a)),
            hash_of(EnvPatternKey(TableId(0), b))
        );
    }
}
