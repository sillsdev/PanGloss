use std::collections::BTreeMap;

use pg_grammar::model::PRuleId;

use super::{CodecError, DecodeLimits, CASCADE_CODEC_VERSION};
use crate::budget::{BuildMeter, Interrupt};
use crate::layer::{Input, NfaBuilder, Output, Tag, Token, TokenSet, NO_IMAGE};
use crate::query::{MarkSpec, QueryAnswer, QueryBase, QueryCaps};
use crate::screen::{Screen, ScreenCaps, ScreenReason, Screened};
use crate::stack::{CascadeLayers, PhonologyLayer};

fn sample_cascade() -> CascadeLayers {
    let mut meter = BuildMeter::default_limits();
    let universe = 5;

    // Layer 0: lexicon emitting tokens 0..2 with root, non-head, and rule tags.
    let mut l0 = NfaBuilder::new("lex", universe, &mut meter);
    let l0_s0 = l0.add_state(false).unwrap();
    let l0_s1 = l0.add_state(true).unwrap();
    let l0_s2 = l0.add_state(true).unwrap();
    l0.set_start(l0_s0);
    l0.add_arc(
        l0_s0,
        Input::Eps,
        Output::Tok(0),
        l0_s1,
        &[Tag::root(1), Tag::rule(7)],
        125,
        0,
    )
    .unwrap();
    l0.add_arc(
        l0_s0,
        Input::Eps,
        Output::Tok(1),
        l0_s2,
        &[Tag::nonhead(3)],
        0,
        0,
    )
    .unwrap();
    l0.add_arc(l0_s1, Input::Eps, Output::Tok(2), l0_s1, &[], 50, 0)
        .unwrap();
    l0.add_arc(l0_s2, Input::Eps, Output::Eps, l0_s2, &[], 0, 0)
        .unwrap();
    let layer0 = l0.finish();

    // Layer 1: phonological rule (tok 0 -> tok 3 via Image; identity elsewhere) with sites attached.
    let mut l1 = NfaBuilder::new("phon", universe, &mut meter);
    let l1_s0 = l1.add_state(true).unwrap();
    l1.set_start(l1_s0);
    let mut cls_tokens = TokenSet::new(universe);
    cls_tokens.insert(0);
    cls_tokens.insert(1);
    let cls_id = l1.add_set(cls_tokens).unwrap();
    let img_id = l1
        .add_image(vec![3, 1, NO_IMAGE, NO_IMAGE, NO_IMAGE])
        .unwrap();
    l1.add_arc(
        l1_s0,
        Input::Class(cls_id),
        Output::Image(img_id),
        l1_s0,
        &[Tag::rule(10)],
        0,
        0,
    )
    .unwrap();
    let all_set = l1.add_set(TokenSet::full(universe)).unwrap();
    l1.add_arc(l1_s0, Input::Class(all_set), Output::Same, l1_s0, &[], 0, 0)
        .unwrap();
    l1.add_arc(l1_s0, Input::Tok(2), Output::Tok(2), l1_s0, &[], 0, 0)
        .unwrap();
    let mut layer1 = l1.finish();

    // Sites layer restricts phonological skip-track to strings containing token 0.
    let mut sites_b = NfaBuilder::new("sites", universe, &mut meter);
    let st0 = sites_b.add_state(false).unwrap();
    let st1 = sites_b.add_state(true).unwrap();
    sites_b.set_start(st0);
    let s_all = sites_b.add_set(TokenSet::full(universe)).unwrap();
    sites_b
        .add_arc(st0, Input::Class(s_all), Output::Same, st0, &[], 0, 0)
        .unwrap();
    sites_b
        .add_arc(st0, Input::Tok(0), Output::Tok(0), st1, &[], 0, 0)
        .unwrap();
    sites_b
        .add_arc(st1, Input::Class(s_all), Output::Same, st1, &[], 0, 0)
        .unwrap();
    layer1 = layer1.with_sites(sites_b.finish());

    // Layer 2: surface identity on 0..4 with a non-zero start state and an edit arc on tok 4.
    let mut l2 = NfaBuilder::new("repr", universe, &mut meter);
    let dead = l2.add_state(false).unwrap();
    let start = l2.add_state(true).unwrap();
    l2.set_start(start);
    let repr_all = l2
        .add_set(TokenSet::from_tokens(universe, &[0, 1, 2, 3]))
        .unwrap();
    l2.add_arc(
        start,
        Input::Class(repr_all),
        Output::Same,
        start,
        &[],
        0,
        0,
    )
    .unwrap();
    l2.add_arc(start, Input::Tok(4), Output::Tok(4), dead, &[], 1000, 1)
        .unwrap();
    let layer2 = l2.finish();

    let mut char_ids = BTreeMap::new();
    char_ids.insert('a', 0);
    char_ids.insert('b', 1);
    char_ids.insert('c', 2);
    char_ids.insert('ŋ', 3);
    char_ids.insert('\u{0301}', 4);

    CascadeLayers {
        layers: vec![layer0, layer1, layer2],
        names: vec!["Lex".into(), "Phon_0".into(), "Repr".into()],
        phonology: vec![PhonologyLayer {
            layer: 1,
            rule: PRuleId(42),
        }],
        char_ids,
        supplied_roots: true,
    }
}

fn edit_free_cascade() -> CascadeLayers {
    let mut c = sample_cascade();
    // Replace layer 2 with an edit-0 identity layer so Screen and QueryBase evaluate verdicts.
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("repr_clean", 5, &mut meter);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    let all = b.add_set(TokenSet::full(5)).unwrap();
    b.add_arc(s, Input::Class(all), Output::Same, s, &[], 0, 0)
        .unwrap();
    c.layers[2] = b.finish();
    c
}

#[test]
fn round_trip_lossless_and_deterministic() {
    let orig = sample_cascade();
    let enc1 = orig.encode_bytes();
    let enc2 = orig.encode_bytes();
    assert_eq!(enc1, enc2, "encoding must be byte-identical");

    let decoded = CascadeLayers::decode_bytes(&enc1, DecodeLimits::default()).unwrap();
    assert_eq!(decoded, orig);

    let re_encoded = decoded.encode_bytes();
    assert_eq!(re_encoded, enc1, "re-encoding must be byte-identical");
}

#[test]
fn round_trip_empty_and_zero_universe_edge_cases() {
    let empty = CascadeLayers {
        layers: Vec::new(),
        names: Vec::new(),
        phonology: Vec::new(),
        char_ids: BTreeMap::new(),
        supplied_roots: false,
    };
    let bytes = empty.encode_bytes();
    let decoded = CascadeLayers::decode_bytes(&bytes, DecodeLimits::default()).unwrap();
    assert_eq!(decoded, empty);

    // Universe = 0 layer and multi-word TokenSet boundaries (64, 65, 130).
    let mut meter = BuildMeter::default_limits();
    let mut b0 = NfaBuilder::new("u0", 0, &mut meter);
    let s0 = b0.add_state(true).unwrap();
    b0.set_start(s0);
    b0.add_set(TokenSet::new(0)).unwrap();
    b0.add_image(Vec::new()).unwrap();
    b0.add_arc(s0, Input::Eps, Output::Eps, s0, &[], 0, 0)
        .unwrap();
    let l0 = b0.finish();

    let mut b1 = NfaBuilder::new("u130", 130, &mut meter);
    let s1 = b1.add_state(true).unwrap();
    b1.set_start(s1);
    let ts = b1
        .add_set(TokenSet::from_tokens(130, &[0, 63, 64, 129]))
        .unwrap();
    b1.add_arc(s1, Input::Class(ts), Output::Same, s1, &[], 0, 0)
        .unwrap();
    let l1 = b1.finish();

    for layer in [l0, l1] {
        let c = CascadeLayers {
            layers: vec![layer],
            names: vec!["edge".into()],
            phonology: Vec::new(),
            char_ids: BTreeMap::new(),
            supplied_roots: false,
        };
        let enc = c.encode_bytes();
        let dec = CascadeLayers::decode_bytes(&enc, DecodeLimits::default()).unwrap();
        assert_eq!(dec, c);
    }
}

#[test]
fn screen_and_query_equivalence_original_vs_decoded() {
    let orig = edit_free_cascade();
    let bytes = orig.encode_bytes();
    let dec = CascadeLayers::decode_bytes(&bytes, DecodeLimits::default()).unwrap();

    let words: &[&[Token]] = &[
        &[],
        &[0],
        &[1],
        &[3],
        &[0, 2],
        &[3, 2],
        &[1, 2],
        &[4],
        &[99],
    ];

    // Plain Screen verdicts must match identically.
    let orig_refs = orig.layer_refs();
    let dec_refs = dec.layer_refs();
    let mut orig_screen = Screen::new(&orig_refs, ScreenCaps::default());
    let mut dec_screen = Screen::new(&dec_refs, ScreenCaps::default());
    for &w in words {
        assert_eq!(dec_screen.screen(w), orig_screen.screen(w), "word {w:?}");
    }
    assert_eq!(dec_screen.screen(&[0]), Screened::Yes);
    assert_eq!(dec_screen.screen(&[3]), Screened::Yes);
    assert_eq!(dec_screen.screen(&[4]), Screened::No);
    assert_eq!(
        dec_screen.screen(&[99]),
        Screened::Undecided(ScreenReason::TokenOutsideAlphabet)
    );

    // Edit layer refusal must also match identically.
    let orig_edit = sample_cascade();
    let dec_edit =
        CascadeLayers::decode_bytes(&orig_edit.encode_bytes(), DecodeLimits::default()).unwrap();
    let orig_edit_refs = orig_edit.layer_refs();
    let dec_edit_refs = dec_edit.layer_refs();
    let mut s_orig_edit = Screen::new(&orig_edit_refs, ScreenCaps::default());
    let mut s_dec_edit = Screen::new(&dec_edit_refs, ScreenCaps::default());
    assert_eq!(
        s_dec_edit.screen(&[0]),
        Screened::Undecided(ScreenReason::EditLayer)
    );
    assert_eq!(s_dec_edit.screen(&[0]), s_orig_edit.screen(&[0]));

    // QueryBase + MarkedQuery (tag, nonhead, and skip-track phonological with sites).
    let mut tag_spec = MarkSpec::default();
    tag_spec.tags.insert(Tag::root(1));
    let nonhead_spec = MarkSpec {
        any_nonhead: true,
        ..MarkSpec::default()
    };
    let phon_spec = MarkSpec {
        changed_layers: vec![1],
        ..MarkSpec::default()
    };
    let specs = [&tag_spec, &nonhead_spec, &phon_spec];

    let orig_base =
        QueryBase::new(&orig.layers, QueryCaps::default(), &Interrupt::never()).unwrap();
    let dec_base = QueryBase::new(&dec.layers, QueryCaps::default(), &Interrupt::never()).unwrap();
    let orig_queries: Vec<_> = specs
        .iter()
        .map(|sp| orig_base.build_query(sp, &Interrupt::never()).unwrap())
        .collect();
    let dec_queries: Vec<_> = specs
        .iter()
        .map(|sp| dec_base.build_query(sp, &Interrupt::never()).unwrap())
        .collect();

    for (o, d) in orig_queries.iter().zip(&dec_queries) {
        assert_eq!(d.carriers(), o.carriers());
        assert_eq!(d.has_skip(), o.has_skip());
    }
    assert!(dec_queries[2].has_skip());

    let mut orig_set = orig_base.build_set(orig_queries);
    let mut dec_set = dec_base.build_set(dec_queries);
    for &w in words {
        let o = orig_set.answer(w, |_| true);
        let d = dec_set.answer(w, |_| true);
        assert_eq!(d, o, "query answers differ on word {w:?}");
    }
    // Check sites + skip-track behavior: token 0 fires to 3; token 1 is non-head without site 0.
    let ans_tok0 = dec_set.answer(&[0], |_| true);
    assert_eq!(ans_tok0[0], Some(QueryAnswer::Maybe));
    assert_eq!(ans_tok0[1], Some(QueryAnswer::No));
    assert_eq!(ans_tok0[2], Some(QueryAnswer::Maybe));
    let ans_tok1 = dec_set.answer(&[1], |_| true);
    assert_eq!(ans_tok1[0], Some(QueryAnswer::No));
    assert_eq!(ans_tok1[1], Some(QueryAnswer::Maybe));
    assert_eq!(ans_tok1[2], Some(QueryAnswer::No));
}

#[test]
fn rejects_bad_magic_and_version_and_trailing_and_truncations() {
    let orig = sample_cascade();
    let encoded = orig.encode_bytes();

    assert_eq!(
        CascadeLayers::decode_bytes(&[], DecodeLimits::default()),
        Err(CodecError::Truncated)
    );

    let mut bad_magic = encoded.clone();
    bad_magic[0] = b'X';
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_magic, DecodeLimits::default()),
        Err(CodecError::BadMagic)
    );

    for bad_ver in [0u32, 2, u32::MAX] {
        let mut buf = encoded.clone();
        buf[4..8].copy_from_slice(&bad_ver.to_le_bytes());
        assert_eq!(
            CascadeLayers::decode_bytes(&buf, DecodeLimits::default()),
            Err(CodecError::UnsupportedVersion(bad_ver))
        );
    }

    for cut in 0..encoded.len() {
        assert_eq!(
            CascadeLayers::decode_bytes(&encoded[..cut], DecodeLimits::default()),
            Err(CodecError::Truncated),
            "truncation at offset {cut} must fail cleanly"
        );
    }

    let mut trailing = encoded.clone();
    trailing.push(0xAA);
    assert_eq!(
        CascadeLayers::decode_bytes(&trailing, DecodeLimits::default()),
        Err(CodecError::TrailingBytes)
    );
}

#[test]
fn rejects_absurd_lengths_without_oom_and_enforces_limits() {
    let orig = sample_cascade();
    let encoded = orig.encode_bytes();

    // Limit max_bytes via DecodeLimits::bounded.
    assert_eq!(
        CascadeLayers::decode_bytes(&encoded, DecodeLimits::bounded(encoded.len() - 1)),
        Err(CodecError::LimitExceeded {
            kind: "bytes",
            value: encoded.len(),
            limit: encoded.len() - 1,
        })
    );
    // Limit max_layers.
    assert_eq!(
        CascadeLayers::decode_bytes(
            &encoded,
            DecodeLimits {
                max_layers: 2,
                ..DecodeLimits::default()
            }
        ),
        Err(CodecError::LimitExceeded {
            kind: "layers",
            value: 3,
            limit: 2,
        })
    );
    // Limit max_states (sample_cascade has > 5 states across layers).
    assert!(matches!(
        CascadeLayers::decode_bytes(
            &encoded,
            DecodeLimits {
                max_states: 2,
                ..DecodeLimits::default()
            }
        ),
        Err(CodecError::LimitExceeded { kind: "states", .. })
    ));
    // Limit max_arcs.
    assert!(matches!(
        CascadeLayers::decode_bytes(
            &encoded,
            DecodeLimits {
                max_arcs: 2,
                ..DecodeLimits::default()
            }
        ),
        Err(CodecError::LimitExceeded { kind: "arcs", .. })
    ));

    // Corrupt u32::MAX counts at every count header offset in a minimal header.
    let mut header = Vec::new();
    header.extend_from_slice(b"PGCL");
    header.extend_from_slice(&CASCADE_CODEC_VERSION.to_le_bytes());
    header.push(0); // supplied_roots
    header.extend_from_slice(&u32::MAX.to_le_bytes()); // huge char_ids count
    assert_eq!(
        CascadeLayers::decode_bytes(&header, DecodeLimits::default()),
        Err(CodecError::Truncated)
    );

    // Huge names count.
    let mut bad_names = Vec::new();
    bad_names.extend_from_slice(b"PGCL");
    bad_names.extend_from_slice(&CASCADE_CODEC_VERSION.to_le_bytes());
    bad_names.push(0);
    bad_names.extend_from_slice(&0u32.to_le_bytes()); // char_ids
    bad_names.extend_from_slice(&u32::MAX.to_le_bytes()); // huge names count
    assert!(matches!(
        CascadeLayers::decode_bytes(&bad_names, DecodeLimits::default()),
        Err(CodecError::LimitExceeded { kind: "layers", .. })
    ));

    // Huge string length inside names.
    let mut bad_str = Vec::new();
    bad_str.extend_from_slice(b"PGCL");
    bad_str.extend_from_slice(&CASCADE_CODEC_VERSION.to_le_bytes());
    bad_str.push(0);
    bad_str.extend_from_slice(&0u32.to_le_bytes()); // char_ids
    bad_str.extend_from_slice(&1u32.to_le_bytes()); // 1 name
    bad_str.extend_from_slice(&u32::MAX.to_le_bytes()); // huge string len
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_str, DecodeLimits::default()),
        Err(CodecError::Truncated)
    );
}

#[test]
fn rejects_invalid_tags_states_discriminants_and_invariants() {
    // Minimal 1-layer cascade builder for targeted byte mutations.
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("m", 3, &mut meter);
    let s0 = b.add_state(true).unwrap();
    b.set_start(s0);
    let set0 = b.add_set(TokenSet::from_tokens(3, &[0, 1])).unwrap();
    let img0 = b.add_image(vec![1, 2, NO_IMAGE]).unwrap();
    b.add_arc(
        s0,
        Input::Class(set0),
        Output::Image(img0),
        s0,
        &[Tag::rule(3)],
        0,
        0,
    )
    .unwrap();
    b.add_arc(s0, Input::Tok(1), Output::Tok(2), s0, &[], 0, 0)
        .unwrap();
    let layer = b.finish();
    let c = CascadeLayers {
        layers: vec![layer],
        names: vec!["m".into()],
        phonology: vec![PhonologyLayer {
            layer: 0,
            rule: PRuleId(0),
        }],
        char_ids: BTreeMap::from([('a', 0), ('b', 1)]),
        supplied_roots: false,
    };
    let base = c.encode_bytes();

    // Invalid supplied_roots bool at offset 8.
    let mut bad_bool = base.clone();
    bad_bool[8] = 2;
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_bool, DecodeLimits::default()),
        Err(CodecError::InvalidBool(2))
    );

    // Invalid char scalar (surrogate 0xD800) in first char_ids entry (offset 13..17).
    let mut bad_char = base.clone();
    bad_char[13..17].copy_from_slice(&0xD800u32.to_le_bytes());
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_char, DecodeLimits::default()),
        Err(CodecError::InvalidChar(0xD800))
    );

    // Unsorted char_ids keys (second char <= first char: 'a' <= 'a').
    let mut unsorted_chars = base.clone();
    unsorted_chars[21..25].copy_from_slice(&u32::from('a').to_le_bytes());
    assert_eq!(
        CascadeLayers::decode_bytes(&unsorted_chars, DecodeLimits::default()),
        Err(CodecError::UnsortedKeys)
    );

    // Invalid UTF-8 in name ("m" byte at offset 37).
    let mut bad_utf8 = base.clone();
    bad_utf8[37] = 0xFF;
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_utf8, DecodeLimits::default()),
        Err(CodecError::InvalidUtf8)
    );

    // Hand-craft a minimal single-layer buffer to hit every layer-level invariant directly.
    let make_single = |start: u32,
                       has_edits: u8,
                       set_uni: u32,
                       set_word: u64,
                       img_len: u32,
                       img_tok0: u32,
                       in_disc: u8,
                       in_val: Option<u32>,
                       out_disc: u8,
                       out_val: Option<u32>,
                       to: u32,
                       tag_raw: u32,
                       edits: u8,
                       eps_refs: &[u32],
                       tok_refs: &[(u32, u32)],
                       class_refs: &[u32],
                       sites_flag: u8,
                       phon_layer: u64| {
        let mut out = Vec::new();
        out.extend_from_slice(b"PGCL");
        out.extend_from_slice(&CASCADE_CODEC_VERSION.to_le_bytes());
        out.push(0); // supplied_roots
        out.extend_from_slice(&0u32.to_le_bytes()); // char_ids
        out.extend_from_slice(&0u32.to_le_bytes()); // names
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 layer
        out.extend_from_slice(&3u32.to_le_bytes()); // universe = 3
        out.extend_from_slice(&start.to_le_bytes());
        out.push(has_edits);
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 set
        out.extend_from_slice(&set_uni.to_le_bytes());
        for _ in 0..(set_uni as usize).div_ceil(64) {
            out.extend_from_slice(&set_word.to_le_bytes());
        }
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 image
        out.extend_from_slice(&img_len.to_le_bytes());
        for i in 0..img_len {
            let v = if i == 0 { img_tok0 } else { NO_IMAGE };
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 arc
        out.push(in_disc);
        if let Some(v) = in_val {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.push(out_disc);
        if let Some(v) = out_val {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&to.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 tag
        out.extend_from_slice(&tag_raw.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // weight
        out.push(edits);
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 state
        out.push(1); // is_final
        out.extend_from_slice(&(eps_refs.len() as u32).to_le_bytes());
        for &ai in eps_refs {
            out.extend_from_slice(&ai.to_le_bytes());
        }
        out.extend_from_slice(&(tok_refs.len() as u32).to_le_bytes());
        for &(t, ai) in tok_refs {
            out.extend_from_slice(&t.to_le_bytes());
            out.extend_from_slice(&ai.to_le_bytes());
        }
        out.extend_from_slice(&(class_refs.len() as u32).to_le_bytes());
        for &ai in class_refs {
            out.extend_from_slice(&ai.to_le_bytes());
        }
        out.push(sites_flag);
        out.extend_from_slice(&1u32.to_le_bytes()); // 1 phonology entry
        out.extend_from_slice(&phon_layer.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    };

    // Valid baseline from helper.
    let valid = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert!(CascadeLayers::decode_bytes(&valid, DecodeLimits::default()).is_ok());

    // Out-of-range start state.
    let bad_start = make_single(
        1,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_start, DecodeLimits::default()),
        Err(CodecError::InvalidState {
            state: 1,
            state_count: 1,
        })
    );

    // Out-of-range arc.to state.
    let bad_to = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        9,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_to, DecodeLimits::default()),
        Err(CodecError::InvalidState {
            state: 9,
            state_count: 1,
        })
    );

    // Invalid tag (top two bits = 11).
    let bad_tag = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        0xC000_0001,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_tag, DecodeLimits::default()),
        Err(CodecError::InvalidTag(0xC000_0001))
    );

    // Invalid input discriminant.
    let bad_in = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        9,
        None,
        0,
        None,
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_in, DecodeLimits::default()),
        Err(CodecError::InvalidDiscriminant {
            kind: "input",
            value: 9,
        })
    );

    // Invalid output discriminant.
    let bad_out = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        0,
        None,
        9,
        None,
        0,
        Tag::rule(1).0,
        0,
        &[0],
        &[],
        &[],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_out, DecodeLimits::default()),
        Err(CodecError::InvalidDiscriminant {
            kind: "output",
            value: 9,
        })
    );

    // Invalid set index, image index, token, image length, set bits, has_edits, and phonology layer.
    let bad_set_idx = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(1),
        2,
        None,
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_set_idx, DecodeLimits::default()),
        Err(CodecError::InvalidIndex {
            kind: "set",
            index: 1,
            len: 1,
        })
    );

    let bad_img_idx = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(1),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_img_idx, DecodeLimits::default()),
        Err(CodecError::InvalidIndex {
            kind: "image",
            index: 1,
            len: 1,
        })
    );

    let bad_tok = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        1,
        Some(3),
        2,
        None,
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_tok, DecodeLimits::default()),
        Err(CodecError::InvalidToken {
            token: 3,
            universe: 3,
        })
    );

    let bad_img_tok = make_single(
        0,
        0,
        3,
        0b11,
        3,
        5,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_img_tok, DecodeLimits::default()),
        Err(CodecError::InvalidToken {
            token: 5,
            universe: 3,
        })
    );

    let bad_set_bits = make_single(
        0,
        0,
        3,
        0b1000,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert!(matches!(
        CascadeLayers::decode_bytes(&bad_set_bits, DecodeLimits::default()),
        Err(CodecError::InvalidLayer(_))
    ));

    let bad_has_edits = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        1,
        &[],
        &[],
        &[0],
        0,
        0,
    );
    assert!(matches!(
        CascadeLayers::decode_bytes(&bad_has_edits, DecodeLimits::default()),
        Err(CodecError::InvalidLayer(_))
    ));

    let bad_eps_same = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        0,
        None,
        2,
        None,
        0,
        Tag::rule(1).0,
        0,
        &[0],
        &[],
        &[],
        0,
        0,
    );
    assert!(matches!(
        CascadeLayers::decode_bytes(&bad_eps_same, DecodeLimits::default()),
        Err(CodecError::InvalidLayer(_))
    ));

    let bad_tok_img = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        1,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[(0, 0)],
        &[],
        0,
        0,
    );
    assert!(matches!(
        CascadeLayers::decode_bytes(&bad_tok_img, DecodeLimits::default()),
        Err(CodecError::InvalidLayer(_))
    ));

    let bad_phon = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        0,
        1,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_phon, DecodeLimits::default()),
        Err(CodecError::InvalidIndex {
            kind: "phonology_layer",
            index: 1,
            len: 1,
        })
    );

    let bad_sites_disc = make_single(
        0,
        0,
        3,
        0b11,
        3,
        1,
        2,
        Some(0),
        3,
        Some(0),
        0,
        Tag::rule(1).0,
        0,
        &[],
        &[],
        &[0],
        2,
        0,
    );
    assert_eq!(
        CascadeLayers::decode_bytes(&bad_sites_disc, DecodeLimits::default()),
        Err(CodecError::InvalidDiscriminant {
            kind: "sites",
            value: 2,
        })
    );

    // Unsorted st.toks entries (tok 1 before tok 0) must fail so binary search stays valid.
    let mut unsorted_toks = Vec::new();
    unsorted_toks.extend_from_slice(b"PGCL");
    unsorted_toks.extend_from_slice(&CASCADE_CODEC_VERSION.to_le_bytes());
    unsorted_toks.push(0);
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // char_ids
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // names
    unsorted_toks.extend_from_slice(&1u32.to_le_bytes()); // 1 layer
    unsorted_toks.extend_from_slice(&2u32.to_le_bytes()); // universe = 2
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // start = 0
    unsorted_toks.push(0); // has_edits = false
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // 0 sets
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // 0 images
    unsorted_toks.extend_from_slice(&2u32.to_le_bytes()); // 2 arcs
    for t in [0u32, 1u32] {
        unsorted_toks.push(1);
        unsorted_toks.extend_from_slice(&t.to_le_bytes());
        unsorted_toks.push(2); // Output::Same
        unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // to = 0
        unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // 0 tags
        unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // weight
        unsorted_toks.push(0); // edits
    }
    unsorted_toks.extend_from_slice(&1u32.to_le_bytes()); // 1 state
    unsorted_toks.push(1); // is_final
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // 0 eps
    unsorted_toks.extend_from_slice(&2u32.to_le_bytes()); // 2 toks
    unsorted_toks.extend_from_slice(&1u32.to_le_bytes()); // tok 1 first
    unsorted_toks.extend_from_slice(&1u32.to_le_bytes());
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // tok 0 second
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes());
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // 0 classes
    unsorted_toks.push(0); // no sites
    unsorted_toks.extend_from_slice(&0u32.to_le_bytes()); // 0 phonology
    assert_eq!(
        CascadeLayers::decode_bytes(&unsorted_toks, DecodeLimits::default()),
        Err(CodecError::UnsortedKeys)
    );

    // Excessively nested sites layers hit the depth limit.
    let mut meter = BuildMeter::default_limits();
    let mut b = NfaBuilder::new("base", 1, &mut meter);
    let s = b.add_state(true).unwrap();
    b.set_start(s);
    let mut nested = b.finish();
    for _ in 0..9 {
        let mut outer_b = NfaBuilder::new("outer", 1, &mut meter);
        let os = outer_b.add_state(true).unwrap();
        outer_b.set_start(os);
        nested = outer_b.finish().with_sites(nested);
    }
    let deep = CascadeLayers {
        layers: vec![nested],
        names: vec!["deep".into()],
        phonology: Vec::new(),
        char_ids: BTreeMap::new(),
        supplied_roots: false,
    };
    let deep_bytes = deep.encode_bytes();
    assert!(matches!(
        CascadeLayers::decode_bytes(&deep_bytes, DecodeLimits::default()),
        Err(CodecError::LimitExceeded {
            kind: "sites_depth",
            ..
        })
    ));
}
