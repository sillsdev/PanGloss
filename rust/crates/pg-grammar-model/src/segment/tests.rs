use super::*;
use crate::chardef::{CharDefTable, RawCharDef, RawFeatureValue};
use crate::featsys::PhonFeatureSystem;
use pg_shape::NodeKind;

fn seg(xml_id: &str, reps: &[&str]) -> RawCharDef {
    RawCharDef {
        xml_id: xml_id.to_string(),
        source_guid: None,
        kind: CharDefKind::Segment,
        representations: reps.iter().map(|s| s.to_string()).collect(),
        feature_values: Vec::<RawFeatureValue>::new(),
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

fn table(defs: Vec<RawCharDef>) -> CharDefTable {
    let feat_sys = PhonFeatureSystem::from_raw(vec![]).unwrap();
    CharDefTable::from_raw("t".to_string(), None, defs, &feat_sys).unwrap()
}

// --- Finding N3: root-allomorph PhoneticShape pattern-language fallback --------------------

fn segments_class(
    xml_id: &str,
    name: &str,
    members: Vec<crate::chardef::CharDefId>,
) -> NaturalClass {
    NaturalClass {
        xml_id: xml_id.to_string(),
        name: Some(name.to_string()),
        full_name: None,
        kind: NaturalClassKind::Segments(members),
    }
}

#[test]
fn bracket_class_reference_inserts_an_abstract_node_with_the_class_members() {
    let t = table(vec![
        seg("c_b", &["b"]),
        seg("c_t", &["t"]),
        seg("c_a", &["a"]),
        seg("c_e", &["e"]),
    ]);
    let a = t.lookup_nfd("a").unwrap();
    let e = t.lookup_nfd("e").unwrap();
    let nc = segments_class("nc1", "Vowel", vec![a, e]);
    let shape = segment_with_patterns(&t, std::slice::from_ref(&nc), "b[Vowel]t").unwrap();
    let interior: Vec<_> = shape.interior().collect();
    assert_eq!(interior.len(), 3, "b, [Vowel], t");
    assert_eq!(interior[0].2, t.lookup_nfd("b").unwrap().0);
    assert_eq!(interior[2].2, t.lookup_nfd("t").unwrap().0);
    // The middle node is the abstract class reference: NO_CHAR_DEF, not optional/iterative.
    assert_eq!(interior[1].2, pg_shape::NO_CHAR_DEF);
    assert!(!interior[1].3.is_optional());
    assert!(!interior[1].3.is_iterative());
    match shape.node_cd_set(interior[1].0) {
        pg_shape::EffectiveCdSet::Members(b) => {
            assert!(b.contains(a.0) && b.contains(e.0));
            assert_eq!(b.count(), 2);
        }
        other => panic!("expected Members, got {other:?}"),
    }
}

#[test]
fn natural_class_membership_uses_the_compiled_character_set() {
    let t = table(vec![seg("c_b", &["b"]), seg("c_a", &["a"])]);
    let a = t.lookup_nfd("a").unwrap();
    let b = t.lookup_nfd("b").unwrap();
    let nc = segments_class("nc1", "Vowel", vec![a]);

    let members = nat_class_member_ids(&t, &nc);
    assert!(members.contains(&a));
    assert!(!members.contains(&b));
}

#[test]
fn natural_class_member_ids_excludes_provisional_named_letters() {
    let mut t = table(vec![seg("authored", &["a"]), seg("provisional", &["b"])]);
    let a = t.lookup_nfd("a").unwrap();
    let b = t.lookup_nfd("b").unwrap();
    t.mark_provisional(b);
    let nc = segments_class("nc", "Letters", vec![a, b]);

    assert_eq!(nat_class_member_ids(&t, &nc), vec![a]);
}

#[test]
fn natural_class_member_ids_respects_feature_eligibility_and_wildcards() {
    use crate::featsys::RawFeature;
    use pg_featstruct::SymbolBits;

    let phon = PhonFeatureSystem::from_raw(vec![RawFeature {
        xml_id: "voice".into(),
        name: "voice".into(),
        symbols: vec![
            ("voiced".into(), "+".into()),
            ("unvoiced".into(), "-".into()),
        ],
        default_symbol: None,
    }])
    .unwrap();
    let mut defined = seg("defined", &["a"]);
    defined.feature_values.push(RawFeatureValue {
        feature_xml_id: "voice".into(),
        symbol_xml_ids: vec!["voiced".into()],
    });
    let mut t = CharDefTable::from_raw(
        "t".into(),
        None,
        vec![
            defined,
            seg("featureless", &["b"]),
            seg("provisional", &["c"]),
        ],
        &phon,
    )
    .unwrap();
    let a = t.lookup_nfd("a").unwrap();
    let b = t.lookup_nfd("b").unwrap();
    let c = t.lookup_nfd("c").unwrap();
    t.mark_provisional(c);
    let nc = NaturalClass {
        xml_id: "nc".into(),
        name: Some("Voiced".into()),
        full_name: None,
        kind: NaturalClassKind::Feature(vec![(phon.flat_index("voice").unwrap(), SymbolBits(1))]),
    };

    assert_eq!(nat_class_member_ids(&t, &nc), vec![a]);
    let wildcard = NaturalClass {
        kind: NaturalClassKind::Feature(vec![]),
        ..nc
    };
    assert_eq!(nat_class_member_ids(&t, &wildcard), vec![a, b, c]);
}

#[test]
fn bracket_class_lookup_is_by_name_not_by_xml_id() {
    // Lookup is keyed by `Name` ("Vowel"), never by the `id` attribute ("vwl") (XmlLanguageLoader.cs:704,719).
    let t = table(vec![seg("c_b", &["b"]), seg("c_a", &["a"])]);
    let a = t.lookup_nfd("a").unwrap();
    let nc = segments_class("vwl", "Vowel", vec![a]);
    assert!(segment_with_patterns(&t, std::slice::from_ref(&nc), "b[vwl]").is_err());
    assert!(segment_with_patterns(&t, std::slice::from_ref(&nc), "b[Vowel]").is_ok());
}

#[test]
fn optional_group_marks_the_class_node_optional_but_not_iterative() {
    let t = table(vec![seg("c_b", &["b"]), seg("c_a", &["a"])]);
    let a = t.lookup_nfd("a").unwrap();
    let nc = segments_class("nc1", "Vowel", vec![a]);
    let shape = segment_with_patterns(&t, std::slice::from_ref(&nc), "b([Vowel])").unwrap();
    let interior: Vec<_> = shape.interior().collect();
    assert_eq!(interior.len(), 2);
    assert!(interior[1].3.is_optional());
    assert!(!interior[1].3.is_iterative());
}

#[test]
fn kleene_star_marks_the_class_node_optional_and_iterative() {
    let t = table(vec![seg("c_b", &["b"]), seg("c_a", &["a"])]);
    let a = t.lookup_nfd("a").unwrap();
    let nc = segments_class("nc1", "Vowel", vec![a]);
    let shape = segment_with_patterns(&t, std::slice::from_ref(&nc), "b[Vowel]*").unwrap();
    let interior: Vec<_> = shape.interior().collect();
    assert_eq!(interior.len(), 2);
    assert!(interior[1].3.is_optional());
    assert!(interior[1].3.is_iterative());
}

#[test]
fn kleene_star_does_not_apply_after_an_optional_groups_close_paren() {
    // C#'s Kleene-star check is a literal "previous char is ']'" test, so `([Vowel])*` fails.
    let t = table(vec![seg("c_b", &["b"]), seg("c_a", &["a"])]);
    let a = t.lookup_nfd("a").unwrap();
    let nc = segments_class("nc1", "Vowel", vec![a]);
    assert!(segment_with_patterns(&t, std::slice::from_ref(&nc), "b([Vowel])*").is_err());
}

#[test]
fn malformed_optional_group_with_two_nodes_fails() {
    let t = table(vec![seg("c_a", &["a"]), seg("c_e", &["e"])]);
    let a = t.lookup_nfd("a").unwrap();
    let e = t.lookup_nfd("e").unwrap();
    let vowel = segments_class("nc1", "Vowel", vec![a]);
    let front = segments_class("nc2", "Front", vec![e]);
    // Two nodes before ')' fails C#'s `nodesList.Count == optionalCount + 1` guard.
    assert!(segment_with_patterns(&t, &[vowel, front], "([Vowel][Front])").is_err());
}

#[test]
fn unclosed_optional_group_fails_at_the_open_paren() {
    let t = table(vec![seg("c_b", &["b"]), seg("c_a", &["a"])]);
    let a = t.lookup_nfd("a").unwrap();
    let nc = segments_class("nc1", "Vowel", vec![a]);
    let err = segment_with_patterns(&t, std::slice::from_ref(&nc), "b([Vowel]").unwrap_err();
    assert_eq!(err.position, 1); // the '(' position
}

#[test]
fn segment_with_patterns_behaves_like_segment_when_no_pattern_syntax_is_present() {
    let t = table(vec![seg("c1", &["c"]), seg("c2", &["v"])]);
    let plain = segment(&t, "cvc").unwrap();
    let patterned = segment_with_patterns(&t, &[], "cvc").unwrap();
    assert_eq!(plain, patterned);
}

#[test]
fn unknown_class_name_fails_like_an_unmatched_literal() {
    let t = table(vec![seg("c_b", &["b"])]);
    assert!(segment_with_patterns(&t, &[], "b[NoSuchClass]").is_err());
}

#[test]
fn simple_cvc_segmentation() {
    let t = table(vec![seg("c1", &["c"]), seg("c2", &["v"])]);
    let shape = segment(&t, "cvc").unwrap();
    let interior: Vec<_> = shape.interior().map(|(_, k, _, _)| k).collect();
    assert_eq!(
        interior,
        vec![NodeKind::Segment, NodeKind::Segment, NodeKind::Segment]
    );
}

#[test]
fn greedy_longest_match_prefers_two_char_rep_over_two_singles() {
    // Greedy longest-match: "sy" must win over "s" + "y" (GetShapeNodes' descending `j` loop).
    let t = table(vec![
        seg("c_s", &["s"]),
        seg("c_y", &["y"]),
        seg("c_sy", &["sy"]),
    ]);
    let sy_id = t.lookup_nfd("sy").unwrap();
    let shape = segment(&t, "sy").unwrap();
    let interior: Vec<_> = shape.interior().collect();
    assert_eq!(
        interior.len(),
        1,
        "should be one node (the 2-char match), not two"
    );
    assert_eq!(interior[0].2, sy_id.0);
}

#[test]
fn segment_units_ids_equal_segments_on_known_letter_words() {
    let t = table(vec![
        seg("c_s", &["s"]),
        seg("c_y", &["y"]),
        seg("c_sy", &["sy"]),
        seg("c_a", &["a", "A"]),
        seg("c_e", &["e\u{301}"]),
        bnd("b1", &["+"]),
    ]);
    for word in ["sya", "ysAsy", "a+sy", "\u{e9}a", "SY"] {
        let ids: Vec<Option<u32>> = match segment(&t, word) {
            Ok(shape) => shape.interior().map(|(_, _, id, _)| Some(id)).collect(),
            Err(_) => continue,
        };
        let units: Vec<Option<u32>> = segment_units(&t, word)
            .iter()
            .map(|u| u.id.map(|i| i.0))
            .collect();
        assert_eq!(units, ids, "{word}");
    }
    let unknown = segment_units(&t, "azy");
    assert_eq!(
        unknown.iter().map(|u| u.id.is_some()).collect::<Vec<_>>(),
        [true, false, true]
    );
}

#[test]
fn boundary_becomes_optional_node() {
    let t = table(vec![seg("c1", &["a"]), bnd("b1", &["+"])]);
    let shape = segment(&t, "a+a").unwrap();
    let flags: Vec<_> = shape
        .interior()
        .map(|(_, k, _, f)| (k, f.is_optional()))
        .collect();
    assert_eq!(
        flags,
        vec![
            (NodeKind::Segment, false),
            (NodeKind::Boundary, true),
            (NodeKind::Segment, false),
        ]
    );
}

#[test]
fn segmentation_is_deterministic() {
    let t = table(vec![seg("c1", &["a"]), seg("c2", &["b"])]);
    let s1 = segment(&t, "ababab").unwrap();
    let s2 = segment(&t, "ababab").unwrap();
    assert_eq!(s1, s2);
}

#[test]
fn unmatched_character_fails_at_correct_position() {
    let t = table(vec![seg("c1", &["a"]), seg("c2", &["b"])]);
    let err = segment(&t, "abz").unwrap_err();
    assert_eq!(err.position, 2);
    assert_eq!(err.word, "abz");
}

#[test]
fn error_position_remaps_from_nfd_space_to_original_space() {
    // Chosen so the NFD failure index differs from the remapped original-string position.
    let t = table(vec![seg("c_e", &["e"]), seg("c_acc", &["\u{0301}"])]);
    let word = "\u{00e9}n"; // precomposed é (not NFD) followed by an undefined "n"
    assert!(!is_nfd(word));
    let err = segment(&t, word).unwrap_err();
    // The remap recomposes the consumed NFD prefix back to the original string's coordinates.
    assert_eq!(err.position, 1);
}

#[test]
fn representation_matches_after_nfd_normalization() {
    // The char def uses a combining sequence; a precomposed input word must still match it.
    let t = table(vec![seg("c1", &["e\u{0301}"])]); // e + combining acute
    let shape = segment(&t, "\u{00e9}").unwrap(); // precomposed é
    assert_eq!(shape.interior().count(), 1);
}

fn tables_under_test() -> Vec<CharDefTable> {
    vec![
        table(vec![
            seg("c_a", &["a"]),
            seg("c_s", &["s"]),
            seg("c_sy", &["sy", "S"]),
            seg("c_e", &["e", "e\u{301}"]),
            seg("c_aa", &["a\u{300}\u{323}"]),
            bnd("b1", &["+", "--"]),
        ]),
        // Overlapping keys of growing length: a, aa, aaa, aaab.
        table(vec![
            seg("c_a", &["a"]),
            seg("c_aa", &["aa"]),
            seg("c_aaa", &["aaa"]),
            seg("c_aaab", &["aaab"]),
            seg("c_b", &["b"]),
            bnd("b1", &["#"]),
        ]),
        // One long multi-char grapheme key and nothing else long.
        table(vec![
            seg("c_ngw", &["ngw"]),
            seg("c_n", &["n"]),
            seg("c_g", &["g"]),
            seg("c_w", &["w"]),
            seg("c_o", &["o\u{308}", "o"]),
            bnd("b1", &["-"]),
        ]),
        // Single-char keys only.
        table(vec![
            seg("c_x", &["x"]),
            seg("c_y", &["y"]),
            bnd("b1", &["."]),
        ]),
    ]
}

fn alphabet_of(t: &CharDefTable) -> Vec<char> {
    let mut a: Vec<char> = t
        .iter()
        .flat_map(|(_, cd)| cd.representations().iter())
        .flat_map(|r| r.chars())
        .collect();
    // Unknown chars, a precomposed letter (NFD-decomposes), and loose combining marks.
    a.extend([
        'z', '\u{e9}', '\u{f6}', '\u{301}', '\u{323}', '\u{308}', '\u{4e2d}',
    ]);
    a.sort_unstable();
    a.dedup();
    a
}

fn assert_same(t: &CharDefTable, w: &str) {
    assert_eq!(segment(t, w), segment_reference(t, w), "segment {w:?}");
    assert_eq!(
        segment_phonemes_only(t, w),
        segment_phonemes_only_reference(t, w),
        "phonemes {w:?}"
    );
}

#[test]
fn segment_agrees_with_the_reference_on_every_short_word_over_each_alphabet() {
    for t in tables_under_test() {
        let alphabet = alphabet_of(&t);
        let mut frontier = vec![String::new()];
        let mut seen = 0usize;
        assert_same(&t, "");
        for _ in 0..5 {
            let mut next = Vec::new();
            for w in &frontier {
                for &c in &alphabet {
                    let mut x = w.clone();
                    x.push(c);
                    assert_same(&t, &x);
                    seen += 1;
                    next.push(x);
                }
            }
            frontier = next;
            if seen > 150_000 {
                break;
            }
        }
    }
}

#[test]
fn segment_agrees_with_the_reference_on_random_long_words_over_each_alphabet() {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut rnd = move |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    for t in tables_under_test() {
        let alphabet = alphabet_of(&t);
        // Keys favoured so most words segment fully and the longest-key bound is exercised.
        let keys: Vec<String> = t
            .iter()
            .flat_map(|(_, cd)| cd.representations().iter().cloned())
            .collect();
        for _ in 0..20_000 {
            let len = rnd(14);
            let mut w = String::new();
            for _ in 0..len {
                if rnd(4) == 0 {
                    w.push(alphabet[rnd(alphabet.len())]);
                } else {
                    w.push_str(&keys[rnd(keys.len())]);
                }
            }
            assert_same(&t, &w);
        }
    }
}

#[test]
fn a_word_of_only_the_longest_key_segments_as_one_node() {
    // Pins the length bound from below: a bound one char short could never match the longest key.
    let t = &tables_under_test()[1];
    let shape = segment(t, "aaab").unwrap();
    assert_eq!(shape.interior().count(), 1);
}
