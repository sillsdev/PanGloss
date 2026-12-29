//! The compiled-keyboard reader: real keyboards, synthetic shapes and hostile bytes.

use pg_keyboard::{build_cost_table, decode_base64, key_grapheme, read_kmx, Layer, MAX_KMX_BYTES};

const ISVK: u32 = 0x4000;
const NCAPS: u32 = 0x0200;

struct Rule {
    vk: u16,
    flags: u32,
    out: &'static str,
    context: &'static str,
}

fn rule(vk: char, flags: u32, out: &'static str) -> Rule {
    Rule {
        vk: vk as u16,
        flags: ISVK | NCAPS | flags,
        out,
        context: "",
    }
}

fn u16z(s: &str) -> Vec<u8> {
    let mut b: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    b.extend([0, 0]);
    b
}

/// One group, using keys: header 64, group 24, rules 20 each, then the strings.
fn kmx(rules: &[Rule]) -> Vec<u8> {
    let key_off = 64 + 24;
    let mut at = key_off + 20 * rules.len();
    let mut strings = Vec::new();
    let mut put = |s: &str, at: &mut usize| -> u32 {
        if s.is_empty() {
            return 0;
        }
        let o = *at as u32;
        let b = u16z(s);
        *at += b.len();
        strings.extend(b);
        o
    };
    let mut keys = Vec::new();
    for r in rules {
        keys.extend(r.vk.to_le_bytes());
        keys.extend([0, 0]);
        keys.extend(0u32.to_le_bytes());
        keys.extend(r.flags.to_le_bytes());
        keys.extend(put(r.out, &mut at).to_le_bytes());
        keys.extend(put(r.context, &mut at).to_le_bytes());
    }
    let mut f = vec![0u8; 64];
    f[0..4].copy_from_slice(&0x5354_584Bu32.to_le_bytes());
    f[4..8].copy_from_slice(&0x0A00u32.to_le_bytes());
    f[28..32].copy_from_slice(&1u32.to_le_bytes());
    f[36..40].copy_from_slice(&64u32.to_le_bytes());
    let mut group = vec![0u8; 24];
    group[4..8].copy_from_slice(&(key_off as u32).to_le_bytes());
    group[16..20].copy_from_slice(&(rules.len() as u32).to_le_bytes());
    group[20..24].copy_from_slice(&1u32.to_le_bytes());
    f.extend(group);
    f.extend(keys);
    f.extend(strings);
    f
}

fn synthetic() -> Vec<u8> {
    kmx(&[
        rule('Q', 0, "a"),
        rule('A', 0, "q"),
        rule('Q', 0x10, "A"),
        rule('E', 0x08, "\u{1eb9}"),
        rule('W', 0, "wz"), // two graphemes: a sequence
        Rule {
            vk: 'S' as u16,
            flags: ISVK | NCAPS,
            out: "x",
            context: "n",
        },
        rule('D', 0, "\u{ffff}\u{4}\u{1}"),
        Rule {
            vk: 'Z' as u16,
            flags: ISVK | 0x0100,
            out: "y",
            context: "",
        }, // Caps Lock on
        rule('Q', 0, "b"), // second rule for a taken key
    ])
}

#[test]
fn a_synthetic_keyboard_recovers_its_plain_rules() {
    let k = read_kmx(&synthetic(), "azerty-ish", "1.0").unwrap();
    assert_eq!(k.report.keys_recovered, 4);
    assert_eq!(k.report.deadkey_rules, 1);
    assert_eq!(k.report.context_rules, 1);
    assert_eq!(k.report.other_skipped_rules, 2, "{:?}", k.report);
    assert_eq!(
        k.report.layers_recovered,
        [Layer::Base, Layer::Shift, Layer::AltGr]
    );
    assert_eq!(k.report.layers_not_recovered, [Layer::AltGrShift]);
    let base = &k.layout.layers[&Layer::Base];
    assert_eq!(base["D01"], "a", "the first rule for a key wins");
    assert_eq!(base["C01"], "q");
    assert!(
        !base.contains_key("D02"),
        "a sequence rule leaves the key out, not on its US letter"
    );
    assert_eq!(k.layout.layers[&Layer::Shift]["D01"], "A");
    assert_eq!(k.layout.layers[&Layer::AltGr]["D03"], "\u{1eb9}");
    assert_eq!(k.layout.source, "keyman:azerty-ish@1.0");
}

#[test]
fn a_recovered_keyboard_builds_a_table_with_its_own_neighbours() {
    let k = read_kmx(&synthetic(), "k", "2").unwrap();
    let t = serde_json::to_value(build_cost_table(&k.layout)).unwrap();
    assert_eq!(t["source"], "keyman:k@2");
    assert_eq!(t["id"], "keyman:k@2");
    // `a` sits on Q's key; `z` is Z's US character, D01 to B01 is far, but `a` next to `q` (on A's key) is near.
    assert_eq!(t["sub"]["a"]["q"].as_f64(), Some(0.515));
    assert!(t["ins"]["a"].is_number());
}

#[test]
fn real_cameroon_qwerty_recovers_the_reference_key_count() {
    let bytes = include_bytes!("fixtures/sil_cameroon_qwerty.kmx");
    let k = read_kmx(bytes, "sil_cameroon_qwerty", "6.1.3").unwrap();
    // 169 = 46 base + 48 shift + 38 AltGr + 37 AltGr+Shift, the count an independent reader of the format gives.
    assert_eq!(k.report.keys_recovered, 169, "{:?}", k.report);
    assert!(k.report.layers_not_recovered.is_empty());
    assert!(build_cost_table(&k.layout).sub.len() > 100);
}

#[test]
fn a_sequence_driven_keyboard_names_what_it_could_not_recover() {
    let bytes = include_bytes!("fixtures/sil_ipa.kmx");
    let k = read_kmx(bytes, "sil_ipa", "2.0.2").unwrap();
    assert_eq!(k.report.keys_recovered, 0, "{:?}", k.report);
    assert_eq!(
        k.report.layers_not_recovered,
        [Layer::Base, Layer::Shift, Layer::AltGr, Layer::AltGrShift]
    );
    assert!(k.report.context_rules + k.report.deadkey_rules > 0);
}

#[test]
fn every_truncation_is_an_error_or_a_reading_never_a_panic() {
    for bytes in [
        synthetic(),
        include_bytes!("fixtures/sil_cameroon_qwerty.kmx").to_vec(),
    ] {
        for n in 0..bytes.len() {
            let _ = read_kmx(&bytes[..n], "k", "1");
        }
    }
    assert!(read_kmx(&synthetic()[..63], "k", "1").is_err());
    assert!(
        read_kmx(&synthetic()[..90], "k", "1").is_err(),
        "the group's rules are cut off"
    );
}

#[test]
fn corrupted_offsets_and_counts_are_named_refusals() {
    let base = synthetic();
    let set = |at: usize, v: u32| {
        let mut b = base.clone();
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        read_kmx(&b, "k", "1")
    };
    for (at, what) in [(36, "group array offset"), (28, "group count")] {
        for v in [0xFFFF_FFFF, 0x7FFF_FFFF, 1_000_000] {
            let r = set(at, v);
            assert!(r.is_err(), "{what} {v:#x} was accepted: {r:?}");
        }
    }
    for at in [64 + 4, 64 + 16] {
        assert!(set(at, 0xFFFF_FFFF).is_err(), "group field {at}");
    }
    // A rule's output offset past the end, and a string that never ends.
    assert!(set(88 + 12, 0xFFFF_FFF0).is_err());
    let mut b = base.clone();
    let end = b.len();
    b[end - 2..].copy_from_slice(&[0x41, 0]);
    let msg = read_kmx(&b, "k", "1").unwrap_err().0;
    assert!(msg.contains("no end"), "{msg}");
    assert!(set(0, 0).unwrap_err().0.contains("KXTS"));
    assert!(set(4, 0x300).unwrap_err().0.contains("Keyman"));
}

#[test]
fn a_huge_rule_count_allocates_nothing_and_is_refused() {
    let mut b = synthetic();
    b[64 + 16..64 + 20].copy_from_slice(&u32::MAX.to_le_bytes());
    let msg = read_kmx(&b, "k", "1").unwrap_err().0;
    assert!(msg.contains("do not fit"), "{msg}");
}

#[test]
fn an_oversized_input_is_refused_before_it_is_read() {
    let msg = read_kmx(&vec![0u8; MAX_KMX_BYTES + 1], "k", "1")
        .unwrap_err()
        .0;
    assert!(msg.contains("at most"), "{msg}");
}

/// A seeded xorshift stream: the same bytes every run.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn seeded_random_bytes_never_panic() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..1000 {
        let len = (next(&mut state) % 300) as usize;
        let bytes: Vec<u8> = (0..len).map(|_| next(&mut state) as u8).collect();
        let _ = read_kmx(&bytes, "k", "1");
    }
    // Valid files with a few bytes changed anywhere: header, groups, rule records, strings and the store records after them.
    let seeds = [
        synthetic(),
        include_bytes!("fixtures/sil_cameroon_qwerty.kmx").to_vec(),
        include_bytes!("fixtures/sil_ipa.kmx").to_vec(),
    ];
    let (mut read, mut refused) = (0, 0);
    for round in 0..6000 {
        let mut b = seeds[round % seeds.len()].clone();
        for _ in 0..1 + next(&mut state) % 4 {
            let at = (next(&mut state) as usize) % b.len();
            b[at] = next(&mut state) as u8;
        }
        match read_kmx(&b, "k", "1") {
            Ok(_) => read += 1,
            Err(_) => refused += 1,
        }
    }
    assert!(
        read > 1000 && refused > 100,
        "read {read}, refused {refused}"
    );
}

#[test]
fn base64_round_trips_and_refuses_bad_text() {
    assert_eq!(decode_base64("").unwrap(), b"");
    assert_eq!(decode_base64("TWE=").unwrap(), b"Ma");
    assert_eq!(decode_base64("TQ==").unwrap(), b"M");
    assert_eq!(decode_base64("TWFu").unwrap(), b"Man");
    for bad in ["TWF", "TW=u", "TWFu\n", "T===", "TW!u", "====", "é123"] {
        assert!(decode_base64(bad).is_err(), "{bad:?}");
    }
    let big = "A".repeat(MAX_KMX_BYTES.div_ceil(3) * 4 + 4);
    assert!(decode_base64(&big).is_err());
}

#[test]
fn composed_vowel_signs_are_one_letter() {
    // Bengali U+09CB/U+09CC and Tamil U+0BCA/U+0BCB/U+0BCC are one code point in NFC and a base plus a spacing sign in NFD.
    for typed in [
        "\u{9cb}", "\u{9cc}", "\u{bca}", "\u{bcb}", "\u{bcc}", "\u{b94}", "\u{bcd}",
    ] {
        assert_eq!(key_grapheme(typed).as_deref(), Some(typed), "{typed:?}");
    }
    for several in [
        "ab",
        "\u{b95}\u{b95}",
        "\u{b95}\u{bcd}",
        "\u{1100}\u{1161}",
        " ",
    ] {
        assert_eq!(key_grapheme(several), None, "{several:?}");
    }
    let k = read_kmx(
        &kmx(&[
            rule('Q', 0, "\u{9cb}"),
            rule('W', 0, "\u{9cc}"),
            rule('E', 0, "\u{bca}"),
            rule('R', 0, "\u{bcb}"),
            rule('T', 0, "\u{bcc}"),
        ]),
        "k",
        "1",
    )
    .unwrap();
    assert_eq!(k.report.keys_recovered, 5, "{:?}", k.report);
    assert_eq!(k.report.other_skipped_rules, 0);
    let base = &k.layout.layers[&Layer::Base];
    assert_eq!(base["D01"], "\u{9cb}");
    assert_eq!(base["D05"], "\u{bcc}");
}

#[test]
fn a_key_whose_rule_was_skipped_is_not_recovered_and_gets_no_us_letter() {
    let k = read_kmx(
        &kmx(&[
            rule('A', 0, "ab"),                    // several letters
            rule('S', 0, "\u{ffff}\u{4}\u{1}"),    // deadkey
            rule('F', 0x10, "\u{ffff}\u{4}\u{1}"), // Shift layer only
            rule('Q', 0, "a"),
        ]),
        "k",
        "1",
    )
    .unwrap();
    let base = &k.layout.layers[&Layer::Base];
    let shift = &k.layout.layers[&Layer::Shift];
    for iso in ["C01", "C02"] {
        assert!(!base.contains_key(iso), "{iso} got {:?}", base.get(iso));
    }
    assert!(!shift.contains_key("C04"));
    assert_eq!(
        base["C04"], "f",
        "F has a rule only on Shift: its base key types its US letter"
    );
    assert_eq!(shift["C01"], "A", "A has no Shift rule");
    assert_eq!(k.report.keys_recovered, 1);
    assert_eq!(k.report.keys_not_recovered, 3, "{:?}", k.report);
}

#[test]
fn a_context_only_key_gets_its_us_letter_while_deadkey_and_nul_keys_get_none() {
    let k = read_kmx(
        &kmx(&[
            Rule {
                vk: 'D' as u16,
                flags: ISVK | NCAPS,
                out: "x",
                context: "\u{ffff}\u{1}\u{17}", // depends on an earlier accent key
            },
            rule('S', 0, "\u{ffff}\u{8}\u{1}"), // deadkey (dk)
            rule('G', 0, "\u{ffff}\u{7}"),      // nul: types nothing
        ]),
        "k",
        "1",
    )
    .unwrap();
    let base = &k.layout.layers[&Layer::Base];
    assert_eq!(
        base.get("C03").map(String::as_str),
        Some("d"),
        "context-only D falls back to its US letter when typed alone"
    );
    assert!(!base.contains_key("C02"), "deadkey S gets no US letter");
    assert!(!base.contains_key("C05"), "nul G gets no US letter");
    assert_eq!(k.report.context_rules, 1);
    assert_eq!(k.report.deadkey_rules, 2);
    assert_eq!(k.report.keys_not_recovered, 2, "{:?}", k.report);
}
