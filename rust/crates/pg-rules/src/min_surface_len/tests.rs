use super::*;
use crate::word::Word;
use pg_grammar_model::model::StratumId;

#[allow(clippy::too_many_arguments)]
fn load_synth(
    segs: &[(&str, &str)],
    nat_classes: &str,
    extra_table: &str,
    prules: &str,
    mrules: &str,
    mrule_list: &str,
    prule_list: &str,
    entries: &str,
) -> Grammar {
    let seg_xml: String = segs
        .iter()
        .map(|(id, rep)| {
            format!(
                r#"<SegmentDefinition id="{id}"><Representations><Representation>{rep}</Representation></Representations></SegmentDefinition>"#
            )
        })
        .collect();
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>MinLenSynth</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{seg_xml}</SegmentDefinitions>{extra_table}</CharacterDefinitionTable>
<NaturalClasses>{nat_classes}</NaturalClasses>
<PhonologicalRuleDefinitions>{prules}</PhonologicalRuleDefinitions>
<Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="{mrule_list}" phonologicalRules="{prule_list}"><Name>S</Name>
<MorphologicalRuleDefinitions>{mrules}</MorphologicalRuleDefinitions>
<AffixTemplates></AffixTemplates>
<LexicalEntries>{entries}</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
    );
    pg_grammar::load(&xml).expect("synthetic grammar loads")
}

fn entry_min_len(g: &Grammar, model: &MinSurfaceLen, idx: usize) -> u32 {
    let allo_id = g.entries[idx].allomorphs[0].id;
    model.root_min_len[allo_id.0 as usize]
}

fn root_word(g: &Grammar, idx: usize) -> Word {
    let allo = &g.entries[idx].allomorphs[0];
    let mut w = Word::new(allo.shape.shape.clone(), StratumId(0));
    w.root_allomorph = Some(allo.id);
    w
}

#[test]
fn sub_feeds_deletion() {
    let g = load_synth(
        &[("ca", "a"), ("cb", "b"), ("ck", "k")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>p1</Name>
<PhoneticInput><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>p2</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>ak</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert_eq!(entry_min_len(&g, &m, 0), 1);
}

#[test]
fn geminate_two_to_one_preserves_flanking_segments() {
    let g = load_synth(
        &[("cp", "p"), ("ce", "e"), ("ca", "a"), ("cg", "g")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>degem</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cg"/><Segment segment="cg"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cg"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>peagga</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(entry_min_len(&g, &m, 0) >= 4);
    assert!(m.exceeds_candidate(&root_word(&g, 0), 3));
    assert!(!m.exceeds_candidate(&root_word(&g, 0), 6));
}

#[test]
fn two_to_one_output_feeds_deletion() {
    let g = load_synth(
        &[("ch", "h"), ("cp", "p"), ("cb", "b"), ("ck", "k")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>coal</Name>
<PhoneticInput><PhoneticSequence><Segment segment="ch"/><Segment segment="cp"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>delb</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>hp</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert_eq!(entry_min_len(&g, &m, 0), 0);
}

#[test]
fn chained_deletion_across_deleted_neighbor() {
    let g = load_synth(
        &[("ca", "a"), ("cx", "x"), ("cb", "b")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>delx</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cx"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>delb</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>axb</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert_eq!(entry_min_len(&g, &m, 0), 1);
}

#[test]
fn metathesis_forces_context_free_deletion() {
    let g = load_synth(
        &[("ca", "a"), ("cb", "b"), ("ck", "k")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>delb</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<MetathesisRule id="m1" leftSwitch="l" rightSwitch="r" multipleApplicationOrder="leftToRightIterative"><Name>swap</Name>
<StructuralDescription><PhoneticTemplate><PhoneticSequence>
<Segment id="l" segment="ca"/><Segment id="r" segment="ck"/>
</PhoneticSequence></PhoneticTemplate></StructuralDescription>
</MetathesisRule>"#,
        "",
        "",
        "p1 m1",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>kbk</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert_eq!(entry_min_len(&g, &m, 0), 2);
}

#[test]
fn epenthesis_populates_neighbor_pool() {
    let g = load_synth(
        &[("ca", "a"), ("cb", "b"), ("ck", "k")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>epen</Name>
<PhoneticInput><PhoneticSequence/></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="ck"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>delb</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>kbk</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert_eq!(entry_min_len(&g, &m, 0), 2);
}

#[test]
fn deleting_morph_rule_disables_early_compound_drop() {
    let g = load_synth(
        &[("ca", "a"), ("ck", "k"), ("ct", "t")],
        r#"<SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="ca"/><Segment segment="ck"/><Segment segment="ct"/></SegmentNaturalClass>"#,
        "",
        "",
        r#"<MorphologicalRule id="mr1" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN"><Name>trunc</Name>
<MorphologicalSubrules><MorphologicalSubrule id="ms1">
<MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc"/></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="s2"><Segment segment="ct"/></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="s1"/></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules><Gloss>trunc</Gloss></MorphologicalRule>"#,
        "mr1",
        "",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(!m.stratum_allows_early_drop[0]);
}

#[test]
fn surface_max_segs_handles_digraphs_and_combining_marks() {
    let g = load_synth(
        &[
            ("ca", "a"),
            ("caa", "a\u{0301}"),
            ("cd", "ng"),
            ("cn", "n"),
            ("cg", "g"),
        ],
        "",
        "",
        "",
        "",
        "",
        "",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>nga</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert_eq!(m.surface_max_segs("ng\u{00E1}"), 3);
    assert_eq!(m.surface_max_segs("ngz"), usize::MAX);
}

#[test]
fn variable_length_rule_populates_inserted_cds_and_reach() {
    let g = load_synth(
        &[
            ("cp", "p"),
            ("ca", "a"),
            ("cb", "b"),
            ("cc", "c"),
            ("cx", "x"),
            ("cq", "q"),
        ],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>var</Name>
<PhoneticInput><PhoneticSequence><Segment segment="ca"/><OptionalSegmentSequence min="0" max="1"><Segment segment="cb"/></OptionalSegmentSequence></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>delx</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cx"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>paxq</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert!(entry_min_len(&g, &m, 0) <= 2);
    assert!(!m.exceeds_candidate(&root_word(&g, 0), 2));
}

#[test]
fn shortening_rule_with_leading_boundary_maps_all_lhs_and_inserts_rhs() {
    let g = load_synth(
        &[
            ("cp", "p"),
            ("ca", "a"),
            ("cc", "c"),
            ("cx", "x"),
            ("cq", "q"),
        ],
        "",
        r#"<BoundaryDefinitions><BoundaryDefinition id="bplus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>"#,
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>bndcoal</Name>
<PhoneticInput><PhoneticSequence><BoundaryMarker boundary="bplus"/><Segment segment="ca"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>delx</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cx"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>p+axq</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert!(entry_min_len(&g, &m, 0) <= 2);
    assert!(!m.exceeds_candidate(&root_word(&g, 0), 2));
}

#[test]
fn compound_interleaved_non_head_marks_inserted_any() {
    let g = load_synth(
        &[("ca", "a"), ("cb", "b"), ("cc", "c"), ("cx", "x")],
        r#"<SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="ca"/><Segment segment="cb"/><Segment segment="cc"/><Segment segment="cx"/></SegmentNaturalClass>"#,
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>delb</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="cx"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        r#"<CompoundingRule id="cr1" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN"><Name>infixcmp</Name>
<CompoundingSubrules><CompoundingSubrule>
<HeadMorphologicalInput><PhoneticSequence id="h0"><SimpleContext naturalClass="nc"/></PhoneticSequence><PhoneticSequence id="h1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc"/></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc"/></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="h0"/><CopyFromInput index="n0"/><CopyFromInput index="h1"/></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
        "cr1",
        "p1",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>abc</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert!(m.inserted_any);
    assert!(entry_min_len(&g, &m, 0) <= 2);
}

#[test]
fn morph_reordered_copies_mark_inserted_any() {
    let g = load_synth(
        &[("ca", "a"), ("cb", "b"), ("cx", "x"), ("cy", "y")],
        r#"<SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="ca"/><Segment segment="cb"/><Segment segment="cx"/><Segment segment="cy"/></SegmentNaturalClass>"#,
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>dela</Name>
<PhoneticInput><PhoneticSequence><Segment segment="ca"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><LeftContext><PhoneticSequence><Segment segment="cb"/></PhoneticSequence></LeftContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        r#"<MorphologicalRule id="mr1" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN"><Name>swap</Name>
<MorphologicalSubrules><MorphologicalSubrule id="ms1">
<MorphologicalInput>
<PhoneticSequence id="s0"><SimpleContext naturalClass="nc"/></PhoneticSequence>
<PhoneticSequence id="s1"><SimpleContext naturalClass="nc"/></PhoneticSequence>
<PhoneticSequence id="s2"><SimpleContext naturalClass="nc"/></PhoneticSequence>
<PhoneticSequence id="s3"><SimpleContext naturalClass="nc"/></PhoneticSequence>
</MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="s0"/><CopyFromInput index="s2"/><CopyFromInput index="s1"/><CopyFromInput index="s3"/></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules><Gloss>swap</Gloss></MorphologicalRule>"#,
        "mr1",
        "p1",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>xaby</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert!(m.inserted_any);
    assert!(entry_min_len(&g, &m, 0) <= 3);
    assert!(!m.exceeds_candidate(&root_word(&g, 0), 3));
}

#[test]
fn stratum_min_root_len_includes_earlier_strata() {
    let xml = r#"<HermitCrabInput><Language><Name>MinLenTwoStrata</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cc"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cd"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="ce"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses></NaturalClasses>
<PhonologicalRuleDefinitions></PhonologicalRuleDefinitions>
<Strata>
<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="" phonologicalRules=""><Name>S0</Name>
<MorphologicalRuleDefinitions></MorphologicalRuleDefinitions>
<AffixTemplates></AffixTemplates>
<LexicalEntries><LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
</Stratum>
<Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="" phonologicalRules=""><Name>S1</Name>
<MorphologicalRuleDefinitions></MorphologicalRuleDefinitions>
<AffixTemplates></AffixTemplates>
<LexicalEntries><LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>abcde</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
</Stratum>
</Strata></Language></HermitCrabInput>"#;
    let g = pg_grammar::load(xml).expect("two-stratum synthetic grammar loads");
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert_eq!(m.stratum_min_root_len[0], 1);
    assert_eq!(m.stratum_min_root_len[1], 1);
    let s1_word = Word::new(g.entries[1].allomorphs[0].shape.shape.clone(), StratumId(1));
    let mut s0_root = Word::new(g.entries[0].allomorphs[0].shape.shape.clone(), StratumId(0));
    s0_root.root_allomorph = Some(g.entries[0].allomorphs[0].id);
    assert!(!m.exceeds_compound_split(&s1_word, &s0_root, 2, false));
}

#[test]
fn same_len_rule_replacing_boundary_populates_inserted_cds() {
    let g = load_synth(
        &[("cp", "p"), ("cc", "c"), ("cq", "q")],
        "",
        r#"<BoundaryDefinitions><BoundaryDefinition id="bplus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>"#,
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>bndtoc</Name>
<PhoneticInput><PhoneticSequence><BoundaryMarker boundary="bplus"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>delc</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p3" multipleApplicationOrder="leftToRightIterative"><Name>delp</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cp"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><RightContext><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></RightContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2 p3",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>p+q</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert!(entry_min_len(&g, &m, 0) <= 1);
    assert!(!m.exceeds_candidate(&root_word(&g, 0), 1));
}

#[test]
fn inserted_cds_closed_under_reach_allows_chained_deletion() {
    let g = load_synth(
        &[("cp", "p"), ("cq", "q"), ("cc", "c"), ("cd", "d")],
        "",
        "",
        r#"<PhonologicalRule id="p1" multipleApplicationOrder="leftToRightIterative"><Name>ins_c</Name>
<PhoneticInput><PhoneticSequence/></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p2" multipleApplicationOrder="leftToRightIterative"><Name>c_to_d</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cc"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cd"/></PhoneticSequence></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p3" multipleApplicationOrder="leftToRightIterative"><Name>del_p_before_d</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cp"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment><RightContext><PhoneticSequence><Segment segment="cd"/></PhoneticSequence></RightContext></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="p4" multipleApplicationOrder="leftToRightIterative"><Name>del_d</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cd"/></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence/></PhoneticOutput>
<Environment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#,
        "",
        "",
        "p1 p2 p3 p4",
        r#"<LexicalEntry id="e0" partOfSpeech="posN"><MorphemeId>R0</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>pq</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>"#,
    );
    let m = MinSurfaceLen::build(&g);
    assert!(m.enabled());
    assert!(entry_min_len(&g, &m, 0) <= 1);
    assert!(!m.exceeds_candidate(&root_word(&g, 0), 1));
}
