//! Whether a simultaneous two-token focus may overlap itself, with featureless and provisional letters in the table.

use pg_grammar::model::{PhonRuleDef, RewriteRuleDef};

use super::focus_may_self_overlap;

/// Two feature classes that no segment with a place value shares, a simultaneous rule whose focus is [Front][Back], and a hook for extra segments.
fn probe(extra_segment: &str) -> pg_grammar::model::Grammar {
    probe_with_focus(
        extra_segment,
        r#"<SimpleContext naturalClass="ncFront" /><SimpleContext naturalClass="ncBack" />"#,
    )
}

/// The same grammar with the rule's focus given as pattern XML, for literal-segment foci.
fn probe_with_focus(extra_segment: &str, focus: &str) -> pg_grammar::model::Grammar {
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>FocusOverlapProbe</Name>
      <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>
        <SymbolicFeature id="featPlace"><Name>place</Name>
          <Symbols><Symbol id="symFront">front</Symbol><Symbol id="symBack">back</Symbol></Symbols>
        </SymbolicFeature>
        <SymbolicFeature id="featVoice"><Name>voice</Name>
          <Symbols><Symbol id="symOff">off</Symbol><Symbol id="symOn">on</Symbol></Symbols>
        </SymbolicFeature>
      </PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name>
        <SegmentDefinitions>
          <SegmentDefinition id="cFront"><Representations><Representation>i</Representation></Representations>
            <FeatureValue feature="featPlace" symbolValues="symFront" /><FeatureValue feature="featVoice" symbolValues="symOn" />
          </SegmentDefinition>
          <SegmentDefinition id="cBack"><Representations><Representation>u</Representation></Representations>
            <FeatureValue feature="featPlace" symbolValues="symBack" /><FeatureValue feature="featVoice" symbolValues="symOn" />
          </SegmentDefinition>
          {extra_segment}
        </SegmentDefinitions>
      </CharacterDefinitionTable>
      <NaturalClasses>
        <FeatureNaturalClass id="ncFront"><Name>Front</Name><FeatureValue feature="featPlace" symbolValues="symFront" /></FeatureNaturalClass>
        <FeatureNaturalClass id="ncBack"><Name>Back</Name><FeatureValue feature="featPlace" symbolValues="symBack" /></FeatureNaturalClass>
      </NaturalClasses>
      <PhonologicalRuleDefinitions>
        <PhonologicalRule id="prPair" multipleApplicationOrder="simultaneous"><Name>pair</Name>
          <PhoneticInput><PhoneticSequence>{focus}</PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncBack" /><SimpleContext naturalClass="ncFront" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>
      </PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="prPair"><Name>Main</Name></Stratum></Strata>
    </Language></HermitCrabInput>"#
    );
    pg_grammar::load(&xml).unwrap_or_else(|e| panic!("fixture failed to load: {e}\n{xml}"))
}

fn pair_rule(g: &pg_grammar::model::Grammar) -> &RewriteRuleDef {
    g.prules
        .iter()
        .find_map(|p| match p {
            PhonRuleDef::Rewrite(r) if r.xml_id == "prPair" => Some(r),
            _ => None,
        })
        .expect("the probe rule")
}

const FEATURELESS_Q: &str = r#"<SegmentDefinition id="cQ"><Representations><Representation>q</Representation></Representations></SegmentDefinition>"#;
/// Valued on voice only, so it leaves place unset and unifies with Front and with Back.
const PLACELESS_Q: &str = r#"<SegmentDefinition id="cQ"><Representations><Representation>q</Representation></Representations><FeatureValue feature="featVoice" symbolValues="symOff" /></SegmentDefinition>"#;

#[test]
fn disjoint_classes_do_not_overlap_without_an_unspecified_segment() {
    let g = probe("");
    assert!(!focus_may_self_overlap(&g, pair_rule(&g)));
}

#[test]
fn a_provisional_letter_does_not_make_disjoint_classes_overlap() {
    let mut g = probe(FEATURELESS_Q);
    let q = g.char_tables[0].lookup_nfd("q").unwrap();
    g.char_tables[0].mark_provisional(q);
    assert!(!focus_may_self_overlap(&g, pair_rule(&g)));
}

/// C# unifies a featureless authored letter with every class, so the focus may overlap and the screen must keep refusing it.
#[test]
fn an_authored_featureless_letter_keeps_the_focus_overlapping() {
    let g = probe(FEATURELESS_Q);
    assert!(focus_may_self_overlap(&g, pair_rule(&g)));
}

#[test]
fn a_defined_segment_with_place_unset_matches_both_classes_so_the_focus_may_overlap() {
    let g = probe(PLACELESS_Q);
    assert!(focus_may_self_overlap(&g, pair_rule(&g)));
}

#[test]
fn the_same_segment_as_a_provisional_letter_matches_neither_class() {
    let mut g = probe(PLACELESS_Q);
    let q = g.char_tables[0].lookup_nfd("q").unwrap();
    g.char_tables[0].mark_provisional(q);
    assert!(!focus_may_self_overlap(&g, pair_rule(&g)));
}

const LITERAL_FOCUS: &str = r#"<Segment segment="cFront" /><Segment segment="cBack" />"#;

/// Literal nodes carry every membership bit, so the membership half of the rescue admits a provisional letter and a place-unset one still lets the focus overlap.
#[test]
fn a_provisional_letter_still_rescues_a_literal_focus_it_is_admitted_by() {
    let mut g = probe_with_focus(PLACELESS_Q, LITERAL_FOCUS);
    let q = g.char_tables[0].lookup_nfd("q").unwrap();
    g.char_tables[0].mark_provisional(q);
    assert!(focus_may_self_overlap(&g, pair_rule(&g)));
}

#[test]
fn a_literal_focus_without_an_unspecified_segment_does_not_overlap() {
    let g = probe_with_focus("", LITERAL_FOCUS);
    assert!(!focus_may_self_overlap(&g, pair_rule(&g)));
}
