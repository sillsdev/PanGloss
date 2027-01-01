//! Tests closure-aware representation matching for feature-equivalent char defs.
use super::*;
use pg_grammar_model::chardef::CharDefId;
use pg_shape::ShapeBuilder;

const FEATURE_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SurfaceP5</Name>
    <PartsOfSpeech><PartOfSpeech id="p"><Name>P</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="feat_voi">
        <Name>voi</Name>
        <Symbols><Symbol id="sym_vp">+</Symbol><Symbol id="sym_vm">-</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="char_x"><Representations><Representation>x</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_y"><Representations><Representation>y</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vp" />
        </SegmentDefinition>
        <SegmentDefinition id="char_z"><Representations><Representation>z</Representation></Representations>
          <FeatureValue feature="feat_voi" symbolValues="sym_vm" />
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
  </Language>
</HermitCrabInput>
"#;

const ZERO_FEAT_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>SurfaceP5Zero</Name>
    <PartsOfSpeech><PartOfSpeech id="p"><Name>P</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="char_x"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="char_y"><Representations><Representation>y</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
  </Language>
</HermitCrabInput>
"#;

fn find_cd(table: &CharDefTable, xml_id: &str) -> CharDefId {
    table
        .iter()
        .find(|(_, cd)| cd.xml_id() == xml_id)
        .map(|(id, _)| id)
        .unwrap_or_else(|| panic!("no char def {xml_id}"))
}

#[test]
fn literal_surface_matching_preserves_provisional_and_featureless_wildcards() {
    use pg_featstruct::SymbolBits;
    use pg_grammar_model::chardef::{RawCharDef, RawFeatureValue};
    use pg_grammar_model::model::{NaturalClass, NaturalClassKind};

    let grammar = pg_grammar::load(FEATURE_XML).unwrap();
    let mut displays = Vec::new();
    for provisional in [false, true] {
        let mut table = CharDefTable::from_raw(
            "wildcard".into(),
            None,
            ["t", "q", "v"]
                .into_iter()
                .map(|rep| RawCharDef {
                    xml_id: rep.into(),
                    source_guid: None,
                    kind: CharDefKind::Segment,
                    representations: vec![rep.into()],
                    feature_values: if rep == "v" {
                        vec![RawFeatureValue {
                            feature_xml_id: "feat_voi".into(),
                            symbol_xml_ids: vec!["sym_vp".into()],
                        }]
                    } else {
                        Vec::new()
                    },
                })
                .collect(),
            &grammar.phon_features,
        )
        .unwrap();
        let q = find_cd(&table, "q");
        if provisional {
            table.mark_provisional(q);
        }
        let mut literal = ShapeBuilder::with_features(pg_grammar_model::membership::width(
            &grammar.phon_features,
        ) as u32);
        literal.push_segment_with_lanes(q.0, &table.get(q).matching_lanes());
        let literal = literal.finish();
        displays.push(to_regex_display(&table, &literal));
        assert_eq!(
            is_match(&table, &literal, "t"),
            provisional,
            "provisional={provisional}"
        );

        for constrained in [false, true] {
            let mut pairs = vec![(
                table.type_feature(),
                SymbolBits(pg_grammar_model::featsys::TYPE_SEGMENT_BITS),
            )];
            if constrained {
                pairs.push((
                    grammar.phon_features.flat_index("feat_voi").unwrap(),
                    SymbolBits(1),
                ));
            }
            let class = NaturalClass {
                xml_id: "class".into(),
                name: None,
                full_name: None,
                kind: NaturalClassKind::Feature(pairs.clone()),
            };
            let mut lanes =
                vec![u64::MAX; pg_grammar_model::membership::width(&grammar.phon_features)];
            for (feature, bits) in pairs {
                lanes[feature.0 as usize] = bits.0;
            }
            let membership_lane = grammar.phon_features.len();
            lanes[membership_lane] =
                pg_grammar_model::membership::class_bits(&class, table.type_feature());
            let members = pg_grammar_model::segment::nat_class_cd_set(&table, &class);
            let mut wildcard = ShapeBuilder::with_features(lanes.len() as u32);
            wildcard.push_segment_with_lanes_and_set(&lanes, members);
            let wildcard = wildcard.finish();
            assert_eq!(
                to_regex_display(&table, &wildcard),
                if constrained { "v" } else { "[tqv]" }
            );
            assert_eq!(is_match(&table, &wildcard, "q"), !constrained);
            assert_eq!(is_match(&table, &wildcard, "t"), !constrained);
            assert!(is_match(&table, &wildcard, "v"));
        }
    }
    assert_eq!(displays, ["[qv]", "[tqv]"]);
}

/// A single concrete `Segment` node whose lanes are exactly `cd`'s own, mimicking real segmentation which stamps a node's lanes from its char-def.
fn one_segment_shape(table: &CharDefTable, cd: CharDefId) -> Shape {
    let lanes = table.get(cd).feature_lanes().to_vec();
    let mut b = ShapeBuilder::with_features(lanes.len() as u32);
    b.push_segment_with_lanes(cd.0, &lanes);
    b.finish()
}

#[test]
fn closure_sibling_renders_in_to_regex_display_table_order() {
    let g = pg_grammar::load(FEATURE_XML).expect("grammar loads");
    let table = &g.char_tables[0];
    let shape = one_segment_shape(table, find_cd(table, "char_x"));
    // x and y are the P5 closure-sibling pair; z (voi-) is excluded; document order is x,y,z.
    assert_eq!(to_regex_display(table, &shape), "[xy]");
}

#[test]
fn closure_sibling_first_match_wins_to_plain_string() {
    let g = pg_grammar::load(FEATURE_XML).expect("grammar loads");
    let table = &g.char_tables[0];
    let shape = one_segment_shape(table, find_cd(table, "char_x"));
    // `to_plain_string` takes only the FIRST matching rep (table order): x's own spelling.
    assert_eq!(to_plain_string(table, &shape, false), "x");
}

#[test]
fn closure_sibling_spelling_is_accepted_by_is_match() {
    let g = pg_grammar::load(FEATURE_XML).expect("grammar loads");
    let table = &g.char_tables[0];
    let shape = one_segment_shape(table, find_cd(table, "char_x"));
    // The node is concretely "x", but "y" (its closure sibling) must also confirm: C#'s IsMatch is pure FeatureStruct unification for a feature-bearing table, no separate StrRep gate.
    assert!(
        is_match(table, &shape, "y"),
        "closure-sibling spelling must confirm"
    );
    assert!(
        is_match(table, &shape, "x"),
        "own spelling must still confirm"
    );
    assert!(
        !is_match(table, &shape, "z"),
        "non-unifying (voi-) spelling must still reject"
    );
}

#[test]
fn zero_feature_table_is_unaffected_by_closure_gate() {
    let g = pg_grammar::load(ZERO_FEAT_XML).expect("grammar loads");
    let table = &g.char_tables[0];
    assert!(
        g.phon_features.is_empty(),
        "sanity: zero authored phon features (Sena regime)"
    );
    let shape = one_segment_shape(table, find_cd(table, "char_x"));
    // No closure exists here, so rendering/matching stay identity-only: "y" would trivially lane-unify with "x" (both zero authored lanes) but must NOT confirm.
    assert_eq!(to_regex_display(table, &shape), "x");
    assert_eq!(to_plain_string(table, &shape, false), "x");
    assert!(is_match(table, &shape, "x"));
    assert!(
        !is_match(table, &shape, "y"),
        "zero-feature table must stay identity-gated (no closure)"
    );
}

#[test]
fn distinct_provisional_segments_do_not_match_each_other() {
    use pg_grammar_model::chardef::{RawCharDef, RawFeatureValue};

    let grammar = pg_grammar::load(FEATURE_XML).unwrap();
    let mut table = CharDefTable::from_raw(
        "two-provisional".into(),
        None,
        ["t", "q", "g", "v"]
            .into_iter()
            .map(|rep| RawCharDef {
                xml_id: rep.into(),
                source_guid: None,
                kind: CharDefKind::Segment,
                representations: vec![rep.into()],
                feature_values: if rep == "v" {
                    vec![RawFeatureValue {
                        feature_xml_id: "feat_voi".into(),
                        symbol_xml_ids: vec!["sym_vp".into()],
                    }]
                } else {
                    Vec::new()
                },
            })
            .collect(),
        &grammar.phon_features,
    )
    .unwrap();
    let q = find_cd(&table, "q");
    let g = find_cd(&table, "g");
    table.mark_provisional(q);
    table.mark_provisional(g);
    let shape_of = |id: CharDefId| {
        let mut b = ShapeBuilder::with_features(pg_grammar_model::membership::width(
            &grammar.phon_features,
        ) as u32);
        b.push_segment_with_lanes(id.0, &table.get(id).matching_lanes());
        b.finish()
    };
    let q_shape = shape_of(q);
    let g_shape = shape_of(g);
    assert!(is_match(&table, &q_shape, "q"));
    assert!(!is_match(&table, &q_shape, "g"));
    assert!(is_match(&table, &q_shape, "t"));
    assert!(is_match(&table, &q_shape, "v"));
    assert_eq!(to_regex_display(&table, &q_shape), "[tqv]");
    assert!(is_match(&table, &g_shape, "g"));
    assert!(!is_match(&table, &g_shape, "q"));
    assert_eq!(to_regex_display(&table, &g_shape), "[tgv]");
}
