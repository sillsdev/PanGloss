//! The joint closure gives a class-to-class rewrite rule its exact per-row relation, not the focus-by-output cross product (#957).

use foma::options::FomaOptions;
use pg_grammar::model::{PhonRuleDef, RewriteRuleDef, TableId};

use super::intermediate::JointClosure;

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

/// The joint closure of every rewrite rule of `g`, as the cascade closes it.
fn joint_closure(g: &pg_grammar::model::Grammar) -> JointClosure {
    let rules: Vec<RewriteRuleDef> =
        crate::cascade_intersect::phon::closure_rules(g).expect("rules close");
    let refs: Vec<&RewriteRuleDef> = rules.iter().collect();
    JointClosure::build(g, TableId(0), &refs).expect("closure builds")
}

/// Two cells that share no segment: cell `c1` holds `t` (voiceless) and `d` (voiced), cell `c2` holds `s` (oral) and `n` (nasal). `extra` is spliced in as more rules.
fn two_cell_xml(rules: &str, rule_ids: &str) -> String {
    let segment = |name: &str, glyph: char, cell: &str, voice: &str, nasal: &str| {
        format!(
            "<SegmentDefinition id=\"{name}\"><Representations><Representation>{glyph}</Representation></Representations><FeatureValue feature=\"featCell\" symbolValues=\"{cell}\"/><FeatureValue feature=\"featVoice\" symbolValues=\"{voice}\"/><FeatureValue feature=\"featNasal\" symbolValues=\"{nasal}\"/></SegmentDefinition>"
        )
    };
    let segments = [
        segment("cT", 't', "symC1", "symVl", "symOral"),
        segment("cD", 'd', "symC1", "symVd", "symOral"),
        segment("cS", 's', "symC2", "symVl", "symOral"),
        segment("cN", 'n', "symC2", "symVl", "symNasal"),
    ]
    .concat();
    let class = |id: &str, values: &[(&str, &str)]| {
        let values: String = values
            .iter()
            .map(|(feature, symbol)| {
                format!("<FeatureValue feature=\"{feature}\" symbolValues=\"{symbol}\"/>")
            })
            .collect();
        format!("<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{values}</FeatureNaturalClass>")
    };
    let classes = [
        class("ncC1Vl", &[("featCell", "symC1"), ("featVoice", "symVl")]),
        class("ncC1Oral", &[("featCell", "symC1"), ("featNasal", "symOral")]),
        class("ncC2Oral", &[("featCell", "symC2"), ("featNasal", "symOral")]),
        class("ncVd", &[("featVoice", "symVd")]),
        class("ncNasal", &[("featNasal", "symNasal")]),
    ]
    .concat();
    format!(
        r#"<HermitCrabInput><Language><Name>TwoCells</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>
        <SymbolicFeature id="featCell"><Name>cell</Name><Symbols><Symbol id="symC1">c1</Symbol><Symbol id="symC2">c2</Symbol></Symbols></SymbolicFeature>
        <SymbolicFeature id="featVoice"><Name>voice</Name><Symbols><Symbol id="symVl">vl</Symbol><Symbol id="symVd">vd</Symbol></Symbols></SymbolicFeature>
        <SymbolicFeature id="featNasal"><Name>nasal</Name><Symbols><Symbol id="symOral">oral</Symbol><Symbol id="symNasal">nasal</Symbol></Symbols></SymbolicFeature>
      </PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>{classes}</NaturalClasses>
      <PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="{rule_ids}"><Name>Main</Name></Stratum></Strata>
    </Language></HermitCrabInput>"#
    )
}

/// A simultaneous rule rewriting `focus` to `output`, with no environment.
fn rewrite_rule(id: &str, focus: &str, output: &str) -> String {
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="simultaneous"><Name>{id}</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="{focus}" /></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="{output}" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#
    )
}

/// A simultaneous rule inserting a segment of class `output` with no focus.
fn insert_rule(id: &str, output: &str) -> String {
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="simultaneous"><Name>{id}</Name>
          <PhoneticInput/>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="{output}" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#
    )
}

/// Each rule rewrites only the cell its focus names, so the closure holds the rows the rules make and no cell's rule fires on the other cell's segments: the voicing rule of `c1` and the nasalising rule of `c2` land on attested segments, and the nasalising rule of `c1` adds exactly the two rows it makes. Without the focus test every rule rewrote every row and the 4 attested rows closed to 11.
#[test]
fn a_rule_rewrites_only_rows_of_its_focus_class() {
    let rules = [
        rewrite_rule("prVoice", "ncC1Vl", "ncVd"),
        rewrite_rule("prNasC2", "ncC2Oral", "ncNasal"),
        rewrite_rule("prNasC1", "ncC1Oral", "ncNasal"),
    ]
    .concat();
    let g = pg_grammar::load(&two_cell_xml(&rules, "prVoice prNasC2 prNasC1")).expect("loads");
    let report = joint_closure(&g).report(&g);
    assert_eq!(report.attested_rows, 4);
    assert_eq!(
        report.private_rows, 2,
        "t and d nasalised in cell c1, and nothing else: {report:?}"
    );
}

/// An inserted segment is built from nothing: its own row is the whole output, and it is then a base only for the rules whose focus accepts it (here the two oral-focus rules, the voiceless focus not).
#[test]
fn an_inserted_segment_adds_its_own_row_and_what_later_rules_make_of_it() {
    let rules = [
        insert_rule("prInsVd", "ncVd"),
        rewrite_rule("prVoice", "ncC1Vl", "ncVd"),
        rewrite_rule("prNasC2", "ncC2Oral", "ncNasal"),
        rewrite_rule("prNasC1", "ncC1Oral", "ncNasal"),
    ]
    .concat();
    let g = pg_grammar::load(&two_cell_xml(&rules, "prInsVd prVoice prNasC2 prNasC1")).expect("loads");
    let report = joint_closure(&g).report(&g);
    assert_eq!(
        report.private_rows, 4,
        "two nasalised c1 rows, the inserted voiced segment, and that segment nasalised: {report:?}"
    );
}

/// The conformance fixture whose closure was 3,792 rows over 19 attested segments (every cell's feature variants multiplied together, one operation charged 1,029,937 units against the cap of 1,000,000): its subrules write only segments the grammar already attests, so the closure is the 19 rows and spells nothing as empty.
#[test]
fn the_overlap_fixture_closes_to_its_attested_rows() {
    let g = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "simultaneous-subrule-genuine-overlap",
    )
    .load_grammar();
    let report = joint_closure(&g).report(&g);
    assert_eq!(report.attested_rows, 19);
    assert_eq!(report.private_rows, 0, "{report:?}");
    assert_eq!(report.epsilon_rows, 0, "{report:?}");
}
