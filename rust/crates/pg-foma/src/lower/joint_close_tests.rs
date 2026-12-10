//! The joint closure gives a class-to-class rewrite rule its exact per-row relation, not the focus-by-output cross product (#957).

use foma::options::FomaOptions;
use pg_grammar::model::PhonRuleDef;

use crate::cascade_parts::CascadeParts;

const IDS: usize = 12;

/// Twelve `a` segments and twelve `b` segments that agree on `id`, plus a context segment; `nc-a` -> `nc-b` after `x` rewrites only the class feature.
fn class_to_class_xml(order: &str) -> String {
    let symbols: String = (0..IDS)
        .map(|i| format!("<Symbol id=\"id{i}\">id{i}</Symbol>"))
        .collect();
    let segment = |name: &str, glyph: char, class: &str, id: &str| {
        format!(
            "<SegmentDefinition id=\"{name}\"><Representations><Representation>{glyph}</Representation></Representations><FeatureValue feature=\"featClass\" symbolValues=\"{class}\"/><FeatureValue feature=\"featId\" symbolValues=\"{id}\"/></SegmentDefinition>"
        )
    };
    let mut segments = segment("cX", 'x', "symC", "idNone");
    for i in 0..IDS {
        let lower = (b'a' + i as u8) as char;
        let upper = (b'A' + i as u8) as char;
        segments += &segment(&format!("cLo{i}"), lower, "symA", &format!("id{i}"));
        segments += &segment(&format!("cUp{i}"), upper, "symB", &format!("id{i}"));
    }
    format!(
        r#"<HermitCrabInput><Language><Name>ClassToClass</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>
        <SymbolicFeature id="featClass"><Name>class</Name><Symbols><Symbol id="symA">a</Symbol><Symbol id="symB">b</Symbol><Symbol id="symC">c</Symbol></Symbols></SymbolicFeature>
        <SymbolicFeature id="featId"><Name>ident</Name><Symbols><Symbol id="idNone">none</Symbol>{symbols}</Symbols></SymbolicFeature>
      </PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <FeatureNaturalClass id="ncA"><Name>A</Name><FeatureValue feature="featClass" symbolValues="symA"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncB"><Name>B</Name><FeatureValue feature="featClass" symbolValues="symB"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="featClass" symbolValues="symC"/></FeatureNaturalClass>
      </NaturalClasses>
      <PhonologicalRuleDefinitions>
        <PhonologicalRule id="prAB" multipleApplicationOrder="{order}"><Name>aToB</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncA" /></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncB" /></PhoneticSequence></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncC" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>
      </PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="prAB"><Name>Main</Name></Stratum></Strata>
    </Language></HermitCrabInput>"#
    )
}

/// Without the pair relation the rule's net relates every `a` to every `b` (356 arcs here); with it, each `a` goes only to its own image (66 arcs).
#[test]
fn joint_closure_keeps_a_class_to_class_rule_to_its_own_images() {
    let g = pg_grammar::load(&class_to_class_xml("simultaneous")).expect("fixture loads");
    let rules: Vec<&PhonRuleDef> = g.prules.iter().collect();
    let parts = CascadeParts::build_joint_within(
        &FomaOptions::default(),
        &g,
        &rules,
        &crate::meter::Meter::default(),
    )
    .expect("joint cascade builds");
    let arcs = parts.rules[0].net.arccount as usize;
    let bound = 100;
    assert!(
        arcs < bound,
        "rule net has {arcs} arcs; the exact relation needs about 66 and the cross product 356; bound {bound}"
    );
}

/// An iterative rule keeps its exact relation too: the cascade query gate (#728) compares the screen with the firing projection, and widening iterative rules was only a workaround for a gate artefact.
#[test]
fn joint_closure_keeps_an_iterative_class_to_class_rule_to_its_own_images() {
    let g = pg_grammar::load(&class_to_class_xml("leftToRightIterative")).expect("fixture loads");
    let rules: Vec<&PhonRuleDef> = g.prules.iter().collect();
    let parts = CascadeParts::build_joint_within(
        &FomaOptions::default(),
        &g,
        &rules,
        &crate::meter::Meter::default(),
    )
    .expect("joint cascade builds");
    let arcs = parts.rules[0].net.arccount as usize;
    let bound = 100;
    assert!(
        arcs < bound,
        "iterative rule net has {arcs} arcs; an Exact plan needs about 66, a widened one far more; bound {bound}"
    );
}
