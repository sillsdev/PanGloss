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
        class(
            "ncC1Oral",
            &[("featCell", "symC1"), ("featNasal", "symOral")],
        ),
        class(
            "ncC2Oral",
            &[("featCell", "symC2"), ("featNasal", "symOral")],
        ),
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

/// Each rule rewrites only the rows its focus accepts, so a rule of cell `c1` never rewrites a `c2` segment: the closure is the 2 rows `c1` nasalised and nothing else. Without the focus test every rule rewrote every row and the 4 attested rows closed to 11.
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
    assert_eq!(report.private_rows, 2, "{report:?}");
}

/// An inserted segment is built from nothing: its own row is the whole output, and it is then a base only for the rules whose focus accepts it.
#[test]
fn an_inserted_segment_adds_its_own_row_and_what_later_rules_make_of_it() {
    let rules = [
        insert_rule("prInsVd", "ncVd"),
        rewrite_rule("prVoice", "ncC1Vl", "ncVd"),
        rewrite_rule("prNasC2", "ncC2Oral", "ncNasal"),
        rewrite_rule("prNasC1", "ncC1Oral", "ncNasal"),
    ]
    .concat();
    let g =
        pg_grammar::load(&two_cell_xml(&rules, "prInsVd prVoice prNasC2 prNasC1")).expect("loads");
    let report = joint_closure(&g).report(&g);
    assert_eq!(
        report.private_rows, 4,
        "two nasalised c1 rows, the inserted voiced segment, and that segment nasalised: {report:?}"
    );
}

/// The case without the `feeding` cells the suite folded into it.
fn overlap_cell() -> pg_conformance_fixtures::SuiteCell {
    pg_conformance_fixtures::SuiteCell {
        case: "simultaneous-subrule-genuine-overlap",
        suffix: "opaque|insert|features|expansion",
        letters: &[],
    }
}

/// The conformance fixture whose closure was 3,792 rows over 19 attested segments (every cell's feature variants multiplied together, one operation charged 1,029,937 units against the cap of 1,000,000): its subrules write only segments the grammar already attests, so the closure is the 19 rows and spells nothing as empty.
#[test]
fn the_overlap_fixture_closes_to_its_attested_rows() {
    let g = overlap_cell().load_grammar();
    let report = joint_closure(&g).report(&g);
    assert_eq!(report.attested_rows, 19);
    assert_eq!(report.private_rows, 0, "{report:?}");
    assert_eq!(report.epsilon_rows, 0, "{report:?}");
}

/// `two_cell_xml` with the classes of the chain rules added.
fn with_classes(xml: String) -> String {
    let class = |id: &str, values: &[(&str, &str)]| {
        let values: String = values
            .iter()
            .map(|(feature, symbol)| {
                format!("<FeatureValue feature=\"{feature}\" symbolValues=\"{symbol}\"/>")
            })
            .collect();
        format!("<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{values}</FeatureNaturalClass>")
    };
    let added = [
        class(
            "ncC1VlOral",
            &[
                ("featCell", "symC1"),
                ("featVoice", "symVl"),
                ("featNasal", "symOral"),
            ],
        ),
        class(
            "ncC1VdOral",
            &[
                ("featCell", "symC1"),
                ("featVoice", "symVd"),
                ("featNasal", "symOral"),
            ],
        ),
        class(
            "ncC1VlNasal",
            &[
                ("featCell", "symC1"),
                ("featVoice", "symVl"),
                ("featNasal", "symNasal"),
            ],
        ),
        class(
            "ncC1VdNasal",
            &[
                ("featCell", "symC1"),
                ("featVoice", "symVd"),
                ("featNasal", "symNasal"),
            ],
        ),
        class("ncC2Vd", &[("featCell", "symC2"), ("featVoice", "symVd")]),
    ]
    .concat();
    xml.replace("</NaturalClasses>", &format!("{added}</NaturalClasses>"))
}

/// A simultaneous two-node rule: `focus.0 focus.1` become `output.0 output.1`, so each output node must be rewritten from its own focus node.
fn rewrite_pair_rule(id: &str, focus: (&str, &str), output: (&str, &str)) -> String {
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="simultaneous"><Name>{id}</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="{}" /><SimpleContext naturalClass="{}" /></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="{}" /><SimpleContext naturalClass="{}" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#,
        focus.0, focus.1, output.0, output.1
    )
}

/// Every string of one to `max_len` attested segments, as the parser hands it to synthesis.
fn segment_strings(g: &pg_grammar::model::Grammar, max_len: usize) -> Vec<pg_shape::Shape> {
    use pg_grammar::chardef::{CharDefId, CharDefKind};
    let table = &g.char_tables[0];
    let segments: Vec<CharDefId> = table
        .iter()
        .filter(|(_, definition)| definition.kind() == CharDefKind::Segment)
        .map(|(id, _)| id)
        .collect();
    let width = g.phon_features.len() as u32 + 1;
    let mut strings: Vec<Vec<CharDefId>> = vec![Vec::new()];
    let mut shapes = Vec::new();
    for _ in 0..max_len {
        strings = strings
            .iter()
            .flat_map(|prefix| {
                segments.iter().map(move |&id| {
                    let mut next = prefix.clone();
                    next.push(id);
                    next
                })
            })
            .collect();
        for string in &strings {
            let mut builder = pg_shape::ShapeBuilder::with_features_capacity(width, string.len());
            for id in string {
                builder.push_segment_with_lanes(id.0, &table.get(*id).matching_lanes());
            }
            shapes.push(builder.finish());
        }
    }
    shapes
}

/// Runs every rewrite rule of `g` in order over every short string and counts the segment bundles synthesis writes that no closure row covers (a row covers a bundle when each of its lanes equals the bundle's or is zero, the alpha wildcard; a wider row does not, because the row's own spelling and slots would then stand in for a bundle the net has no token for). Returns (bundles checked, uncovered).
fn uncovered_bundles(g: &pg_grammar::model::Grammar, max_len: usize) -> (usize, Vec<Vec<u64>>) {
    let closure = joint_closure(g);
    let width = g.phon_features.len();
    let covered = |lanes: &[u64]| closure.covers(&lanes[..width]);
    let (mut checked, mut uncovered) = (0, Vec::new());
    let mut shapes = segment_strings(g, max_len);
    for rule in &g.prules {
        let PhonRuleDef::Rewrite(rule) = rule else {
            continue;
        };
        let mut next = Vec::new();
        for shape in shapes {
            let outputs = pg_rules::rewrite::synthesis::synthesize(g, rule, &shape);
            if outputs.is_empty() {
                next.push(shape);
            }
            next.extend(outputs);
        }
        for shape in &next {
            for (index, kind, _, _) in shape.interior() {
                if kind == pg_shape::NodeKind::Segment {
                    checked += 1;
                    let lanes = shape.node_lanes(index).to_vec();
                    if !covered(&lanes) && !uncovered.contains(&lanes) {
                        uncovered.push(lanes);
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        next.retain(|shape| {
            let key: Vec<(u32, Vec<u64>)> = shape
                .interior()
                .map(|(index, _, cd, _)| (cd, shape.node_lanes(index).to_vec()))
                .collect();
            seen.insert(key)
        });
        shapes = next;
    }
    (checked, uncovered)
}

/// The closure's invariant, stated directly: every bundle HC-Rust synthesis writes, over every short string of attested segments run through the rules in order, is covered by a closure row. A focus read from the wrong node, or images that are not fed to later rules, leave a bundle uncovered.
#[test]
fn every_bundle_synthesis_writes_is_covered_by_a_closure_row() {
    // `prA` nasalises a voiceless then a voiced c1 segment (a two-node focus, so the closure's worklist and not the pair-rule exact images decide the rows), which makes two bundles no segment has; `prB` takes only those two bundles and moves them to the other cell and voices them, a third bundle no segment has.
    let chain = [
        rewrite_pair_rule("prA", ("ncC1VlOral", "ncC1VdOral"), ("ncNasal", "ncNasal")),
        rewrite_pair_rule("prB", ("ncC1VlNasal", "ncC1VdNasal"), ("ncC2Vd", "ncC2Vd")),
    ]
    .concat();
    let pair = [
        rewrite_pair_rule("prPair", ("ncC2Oral", "ncC1Oral"), ("ncVd", "ncNasal")),
        rewrite_rule("prVoice", "ncC1Vl", "ncVd"),
    ]
    .concat();
    let grammars = [
        ("chain", with_classes(two_cell_xml(&chain, "prA prB")), 3),
        ("two-node focus", two_cell_xml(&pair, "prPair prVoice"), 3),
    ];
    for (name, xml, len) in grammars {
        let g = pg_grammar::load(&xml).expect("loads");
        let (checked, uncovered) = uncovered_bundles(&g, len);
        assert!(checked > 100, "{name}: only {checked} bundles checked");
        assert!(
            uncovered.is_empty(),
            "{name}: {} of {checked} bundles uncovered: {uncovered:?}",
            uncovered.len()
        );
    }
    let overlap = overlap_cell().load_grammar();
    let (checked, uncovered) = uncovered_bundles(&overlap, 2);
    assert!(
        checked > 100,
        "overlap fixture: only {checked} bundles checked"
    );
    assert!(
        uncovered.is_empty(),
        "overlap fixture: {} of {checked} bundles uncovered: {uncovered:?}",
        uncovered.len()
    );
}
