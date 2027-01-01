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
