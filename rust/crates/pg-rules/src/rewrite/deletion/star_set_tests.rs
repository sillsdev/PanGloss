use super::*;
use crate::rewrite::analysis_narrowing::{ana_epenthesis_target_lanes, ana_narrow_general};
use crate::rewrite::env::compile_lane_fst_grouped;
use crate::rewrite::{dir_of, reverse};
use pg_grammar_model::model::PhonRuleDef;

fn test_grammar() -> Grammar {
    pg_grammar::load(
        r#"<HermitCrabInput><Language><Name>T</Name>
<PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="cx"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cy"><Representations><Representation>y</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions>
<BoundaryDefinition id="bp"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
</BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="p0" multipleApplicationOrder="leftToRightIterative"><Name>p0</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cx"/><BoundaryMarker boundary="bp"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cy"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="" phonologicalRules="p0"><Name>S</Name>
<MorphologicalRuleDefinitions></MorphologicalRuleDefinitions><AffixTemplates></AffixTemplates><LexicalEntries></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#,
    )
    .unwrap()
}

fn seg_star(g: &Grammar, cd: u32) -> MutNode {
    let lanes = if cd == NO_CHAR_DEF {
        vec![0u64; g.phon_features.len()]
    } else {
        g.char_tables[0]
            .get(pg_grammar_model::chardef::CharDefId(cd))
            .feature_lanes()
            .to_vec()
    };
    MutNode {
        kind: NodeKind::Segment,
        char_def: cd,
        from_input: false,
        cd_set: CdSet::Unrestricted,
        lanes,
        explicit_full: Vec::new(),
        generated_full: Vec::new(),
        unresolved_variables: Vec::new(),
        optional: true,
        iterative: true,
        deleted: false,
        dirty: false,
        input_key: None,
        replaced_key: None,
        restored_by: 0,
        pinned: false,
    }
}

#[test]
fn join_reports_changes_to_pinned_and_unresolved_variables() {
    let g = test_grammar();
    let mut star = seg_star(&g, NO_CHAR_DEF);
    star.lanes = g.char_tables[0]
        .get(pg_grammar_model::chardef::CharDefId(0))
        .feature_lanes()
        .to_vec();
    star.cd_set = CdSet::Members(CdBits::from_ids([0]));
    star.pinned = true;

    let mut unpinned = seg_star(&g, 0);
    unpinned.pinned = false;
    assert!(join(&g, &mut star, &unpinned));
    assert!(!star.pinned);

    let mut with_var = star.clone();
    with_var.unresolved_variables = vec![3];
    let without_var = star.clone();
    assert!(join(&g, &mut with_var, &without_var));
    assert!(with_var.unresolved_variables.is_empty());
}

#[test]
fn ana_narrow_general_keeps_boundary_leftover_beside_a_star() {
    let g = test_grammar();
    let table = &g.char_tables[0];
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("expected rewrite rule");
    };
    let sr = &rule.subrules[0];
    let (target, names) = compile_lane_fst_grouped(
        &ana_epenthesis_target_lanes(&g, table, sr),
        reverse(dir_of(rule)),
        false,
    );

    let shape = crate::shape_feat::segment_with_features(&g, table, "y").unwrap();
    let mut ms = MutShape::for_rewrite(&g, table, &shape);
    ms.nodes[1].optional = true;
    ms.nodes[1].iterative = true;

    let applied = ana_narrow_general(
        &g,
        table,
        rule,
        sr,
        &mut ms,
        &target,
        &names,
        &None,
        &None,
        StarSets::decide(true),
    );
    assert!(applied);
    assert!(
        ms.nodes.iter().any(|n| n.kind == NodeKind::Boundary),
        "expected boundary leftover to survive over a star target, got {:?}",
        ms.nodes.iter().map(|n| n.kind).collect::<Vec<_>>()
    );
}

#[test]
fn around_shares_a_star_even_with_star_sets_off() {
    let segs = [
        Segment::new(vec![1]),
        Segment::optional(vec![2]).with_iterative(true),
        Segment::optional(vec![2]),
    ];
    assert_eq!(
        StarSets::OFF.around(&segs, 1, 2),
        Ends { left: 2, right: 1 }
    );
    assert_eq!(
        StarSets::OFF.around(&segs, 2, 3),
        Ends { left: 2, right: 3 }
    );
}

#[test]
fn ana_feature_reads_restored_star_as_target_and_environment_with_star_sets_off() {
    use crate::rewrite::analysis_narrowing::{ana_feature, ana_feature_target_lanes};
    use crate::rewrite::env::compile_env_analysis;
    use pg_grammar_model::model::TableId;

    let xml = r#"<HermitCrabInput><Language><Name>T</Name>
<PartsOfSpeech><PartOfSpeech id="n"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
<SegmentDefinition id="cU"><Representations><Representation>U</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cK"><Representations><Representation>K</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cj"><Representations><Representation>j</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="p0" multipleApplicationOrder="leftToRightIterative"><Name>p0</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cK"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cj"/></PhoneticSequence></PhoneticOutput>
<Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cj"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
</PhonologicalSubrule></PhonologicalSubrules>
</PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" phonologicalRules="p0"><Name>S</Name>
<MorphologicalRuleDefinitions></MorphologicalRuleDefinitions><AffixTemplates></AffixTemplates><LexicalEntries></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;
    let g = pg_grammar::load(xml).unwrap();
    let table = &g.char_tables[0];
    let PhonRuleDef::Rewrite(rule) = &g.prules[0] else {
        panic!("expected rewrite rule");
    };
    let sr = &rule.subrules[0];
    let (target, names) = compile_lane_fst_grouped(
        &ana_feature_target_lanes(&g, table, rule, sr),
        reverse(dir_of(rule)),
        false,
    );
    let left = compile_env_analysis(&g, TableId(0), sr.left_env.as_ref());
    let right = compile_env_analysis(&g, TableId(0), sr.right_env.as_ref());
    let k_id = table.lookup_nfd("K").unwrap().0;
    let b_id = table.lookup_nfd("b").unwrap().0;

    let shape = crate::shape_feat::segment_with_features(&g, table, "U").unwrap();
    let mut ms = MutShape::for_rewrite(&g, table, &shape);
    let j_shape = crate::shape_feat::segment_with_features(&g, table, "j").unwrap();
    let mut star = MutShape::for_rewrite(&g, table, &j_shape).nodes[1].clone();
    star.optional = true;
    star.iterative = true;
    star.add_strrep(&g, table, b_id);
    ms.nodes.insert(2, star);

    let applied = ana_feature(
        &g,
        table,
        rule,
        sr,
        &mut ms,
        &target,
        &names,
        &left,
        &right,
        StarSets::OFF,
    );
    assert!(applied, "expected rule to un-apply onto the restored star");
    assert!(ms.nodes[2].contains_strrep(k_id));
}
