use super::*;

fn table_with(defs: Vec<RawCharDef>) -> Result<CharDefTable, ModelError> {
    let feat_sys = PhonFeatureSystem::from_raw(vec![]).unwrap();
    CharDefTable::from_raw("table1".to_string(), None, defs, &feat_sys)
}

fn seg(xml_id: &str, reps: &[&str]) -> RawCharDef {
    RawCharDef {
        xml_id: xml_id.to_string(),
        source_guid: None,
        kind: CharDefKind::Segment,
        representations: reps.iter().map(|s| s.to_string()).collect(),
        feature_values: vec![],
    }
}

fn bnd(xml_id: &str, reps: &[&str]) -> RawCharDef {
    RawCharDef {
        xml_id: xml_id.to_string(),
        source_guid: None,
        kind: CharDefKind::Boundary,
        representations: reps.iter().map(|s| s.to_string()).collect(),
        feature_values: vec![],
    }
}

#[test]
fn multi_representation_char_def_shares_one_id() {
    let table = table_with(vec![seg("char4", &["m", "n"])]).unwrap();
    assert_eq!(table.len(), 1);
    let id_m = table.lookup_nfd("m").unwrap();
    let id_n = table.lookup_nfd("n").unwrap();
    assert_eq!(id_m, id_n);
    assert_eq!(table.get(id_m).representations(), &["m", "n"]);
}

#[test]
fn duplicate_representation_across_defs_skips_the_later_one_whole() {
    let table = table_with(vec![
        seg("char1", &["s"]),
        seg("char2", &["s", "z"]),
        bnd("char3", &["+"]),
        bnd("char4", &["+", "#"]),
    ])
    .unwrap();
    assert_eq!(table.len(), 2);
    assert_eq!(table.get(table.lookup_nfd("s").unwrap()).xml_id(), "char1");
    assert!(table.lookup_nfd("z").is_none());
    assert!(table.lookup_nfd("#").is_none());
    let skipped = table.skipped_duplicates();
    assert_eq!(skipped.len(), 2);
    assert_eq!(
        (
            skipped[0].xml_id.as_str(),
            skipped[0].kind,
            skipped[0].claimed_by.as_str()
        ),
        ("char2", CharDefKind::Segment, "char1")
    );
    assert_eq!(
        (
            skipped[1].xml_id.as_str(),
            skipped[1].kind,
            skipped[1].claimed_by.as_str()
        ),
        ("char4", CharDefKind::Boundary, "char3")
    );
}

#[test]
fn boundary_kind_is_preserved() {
    // A boundary's `feature_lanes()` is not empty: it is `feat_sys.len()`-wide with `Type` pinned to `Boundary`-only bits.
    let table = table_with(vec![bnd("char41", &["+"])]).unwrap();
    let id = table.lookup_nfd("+").unwrap();
    let cd = table.get(id);
    assert_eq!(cd.kind(), CharDefKind::Boundary);
    assert_eq!(cd.feature_lanes(), &[crate::featsys::TYPE_BOUNDARY_BITS]);
}

#[test]
fn representations_are_normalized_to_nfd_for_lookup() {
    // U+00E9 (precomposed é) must be found via its NFD key (e + combining acute).
    let table = table_with(vec![seg("char1", &["\u{00e9}"])]).unwrap();
    assert!(table.lookup_nfd("e\u{0301}").is_some());
    assert!(table.lookup_nfd("\u{00e9}").is_none()); // precomposed form is not the lookup key
}

#[test]
fn feature_lanes_default_to_full_mask_and_override_on_explicit_value() {
    // Build a tiny 2-feature system by hand via the raw path used elsewhere in the crate.
    use crate::featsys::RawFeature;
    let feat_sys = PhonFeatureSystem::from_raw(vec![
        RawFeature {
            xml_id: "feat1".into(),
            name: "voice".into(),
            symbols: vec![("symP".into(), "+".into()), ("symM".into(), "-".into())],
            default_symbol: None,
        },
        RawFeature {
            xml_id: "feat2".into(),
            name: "place".into(),
            symbols: vec![("symA".into(), "lab".into()), ("symB".into(), "vel".into())],
            default_symbol: None,
        },
    ])
    .unwrap();
    let raw = vec![RawCharDef {
        xml_id: "char1".to_string(),
        source_guid: None,
        kind: CharDefKind::Segment,
        representations: vec!["p".to_string()],
        feature_values: vec![RawFeatureValue {
            feature_xml_id: "feat1".to_string(),
            symbol_xml_ids: vec!["symM".to_string()],
        }],
    }];
    let table = CharDefTable::from_raw("t".to_string(), None, raw, &feat_sys).unwrap();
    let id = table.lookup_nfd("p").unwrap();
    let lanes = table.get(id).feature_lanes();
    // 2 authored features + the always-appended synthetic `Type` feature.
    assert_eq!(lanes.len(), 3);
    assert_eq!(lanes[0], 0b10); // feat1 explicitly set to symM (index 1)
    assert_eq!(lanes[1], feat_sys.mask(FlatIndex(1))); // feat2 unmentioned -> full mask
                                                       // Type is pinned to Segment-only bits, never left at the default full mask.
    assert_eq!(
        lanes[feat_sys.type_flat().0 as usize],
        crate::featsys::TYPE_SEGMENT_BITS
    );
}

#[test]
fn explicit_full_set_is_recorded_apart_from_an_absent_feature() {
    use crate::featsys::RawFeature;
    let feature = |id: &str| RawFeature {
        xml_id: id.into(),
        name: id.into(),
        symbols: vec![("symP".into(), "+".into()), ("symM".into(), "-".into())],
        default_symbol: None,
    };
    let feat_sys =
        PhonFeatureSystem::from_raw(vec![feature("f1"), feature("f2"), feature("f3")]).unwrap();
    let value = |feature: &str, symbols: &[&str]| RawFeatureValue {
        feature_xml_id: feature.to_string(),
        symbol_xml_ids: symbols.iter().map(|s| s.to_string()).collect(),
    };
    let mut raw = seg("c1", &["p"]);
    // f1 authored with both symbols, f2 with one, f3 absent.
    raw.feature_values = vec![value("f1", &["symP", "symM"]), value("f2", &["symP"])];
    let table = CharDefTable::from_raw("t".to_string(), None, vec![raw], &feat_sys).unwrap();
    let def = table.get(table.lookup_nfd("p").unwrap());
    assert_eq!(def.feature_lanes()[0], def.feature_lanes()[2]);
    assert_eq!(def.explicit_full_features(), &[0]);
    assert!(!def.feature_is_defaulted(FlatIndex(0)));
    assert!(def.feature_is_defaulted(FlatIndex(2)));
}

#[test]
fn greedy_longest_match_prefers_two_char_rep() {
    // The table itself doesn't do the matching (that's segment.rs), but confirm "s", "y", and "sy" are all independently resolvable so its greedy scan has real work to do.
    let table = table_with(vec![
        seg("c1", &["s"]),
        seg("c2", &["y"]),
        seg("c3", &["sy"]),
    ])
    .unwrap();
    assert!(table.lookup_nfd("s").is_some());
    assert!(table.lookup_nfd("y").is_some());
    assert!(table.lookup_nfd("sy").is_some());
    assert_ne!(table.lookup_nfd("s"), table.lookup_nfd("sy"));
}
