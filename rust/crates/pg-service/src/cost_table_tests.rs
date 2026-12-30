use serde_json::{json, Value};

use super::*;

fn doc(extra: Value) -> Value {
    let mut base = json!({"schema": "pangloss.costTable", "schemaVersion": 1, "id": "t", "version": "1", "source": "user"});
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

fn wire(value: Value) -> Result<CostTableWire, String> {
    serde_json::from_value(value).map_err(|e| e.to_string())
}

fn refusal(extra: Value) -> String {
    wire(doc(extra))
        .and_then(|w| w.validate())
        .expect_err("the table is refused")
}

#[test]
fn a_minimal_table_gets_the_documented_defaults() {
    let table = CostTables::default()
        .get(&wire(doc(json!({}))).unwrap())
        .unwrap();
    assert_eq!(
        [
            table.default_sub,
            table.default_ins,
            table.default_del,
            table.default_trans
        ],
        [UNIT, UNIT, UNIT, UNIT * 8 / 10]
    );
}

#[test]
fn a_refusal_names_the_field() {
    assert!(refusal(json!({"sub": {"e": {"w": -1.0}}})).contains("costTable.sub.e.w"));
    assert!(refusal(json!({"ins": {"e": 101.0}})).contains("costTable.ins.e"));
    assert!(refusal(json!({"defaultCosts": {"trans": 1000.0}}))
        .contains("costTable.defaultCosts.trans"));
    assert!(refusal(json!({"source": "qwerty"})).contains("costTable.source"));
    assert!(refusal(json!({"source": "keyman:"})).contains("costTable.source"));
    assert!(refusal(json!({"id": ""})).contains("costTable.id"));
    assert!(refusal(json!({"schemaVersion": 2})).contains("costTable.schemaVersion"));
    assert!(refusal(json!({"schema": "other"})).contains("costTable.schema"));
    assert!(wire(doc(json!({"keyboard": "x"})))
        .unwrap_err()
        .contains("keyboard"));
    assert!(wire(doc(json!({"sub": {"e": {"w": "high"}}}))).is_err());
}

#[test]
fn keys_are_one_lowercase_nfc_grapheme() {
    assert!(refusal(json!({"ins": {"ab": 0.5}})).contains("costTable.ins.ab"));
    assert!(refusal(json!({"ins": {"E": 0.5}})).contains("lowercase"));
    assert!(refusal(json!({"ins": {"e\u{301}": 0.5}})).contains("NFC"));
    assert!(refusal(json!({"sub": {"": {"a": 0.5}}})).contains("costTable.sub"));
    for key in ["\u{e9}", "k", "\u{1e3f}"] {
        wire(doc(json!({"ins": {key: 0.5}})))
            .unwrap()
            .validate()
            .unwrap_or_else(|e| panic!("{key:?}: {e}"));
    }
}

#[test]
fn an_uppercase_key_is_refused_with_its_lowercase() {
    let message = refusal(json!({"ins": {"Q": 0.5}}));
    assert!(message.contains("costTable.ins.Q"), "{message}");
    assert!(
        message.contains("must be lowercase: use \"q\""),
        "{message}"
    );
    let sub = refusal(json!({"sub": {"a": {"\u{c9}": 0.5}}}));
    assert!(sub.contains("use \"\u{e9}\""), "{sub}");
}

#[test]
fn symbols_apostrophes_and_tone_letters_are_valid_keys() {
    for key in ["'", "\u{2bb}", "\u{2bc}", "!", "\u{2e5}"] {
        wire(doc(json!({"ins": {key: 0.5}})))
            .unwrap()
            .validate()
            .unwrap_or_else(|e| panic!("{key:?}: {e}"));
    }
}

#[test]
fn a_table_lists_at_most_the_entry_cap() {
    let mut subs = serde_json::Map::new();
    for i in 0..=MAX_ENTRIES {
        subs.insert(
            format!("a{}", char::from_u32(0x4e00 + i as u32).unwrap()),
            json!(0.5),
        );
    }
    // Keys of two characters are refused as keys first; the cap is read before them.
    assert!(refusal(json!({"ins": subs})).contains("at most"));
}

#[test]
fn one_content_is_compiled_once_whatever_its_key_order() {
    let mut tables = CostTables::default();
    let a = wire(doc(json!({"ins": {"e": 0.5, "a": 0.4}}))).unwrap();
    let b = serde_json::from_str::<CostTableWire>(
        r#"{"ins":{"a":0.4,"e":0.5},"source":"user","version":"1","id":"t","schemaVersion":1,"schema":"pangloss.costTable"}"#,
    )
    .unwrap();
    let first = tables.get(&a).unwrap();
    let second = tables.get(&b).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &second));
    assert_eq!(tables.len(), 1);
    tables
        .get(&wire(doc(json!({"ins": {"e": 0.6}}))).unwrap())
        .unwrap();
    assert_eq!(tables.len(), 2);
}

#[test]
fn the_cache_keeps_the_newest_few() {
    let mut tables = CostTables::default();
    for i in 0..(KEPT_TABLES + 3) {
        tables
            .get(&wire(doc(json!({"ins": {"e": 0.01 * (i as f64 + 1.0)}}))).unwrap())
            .unwrap();
    }
    assert_eq!(tables.len(), KEPT_TABLES);
}

#[test]
fn a_refusal_names_every_offending_key() {
    let message = refusal(json!({"ins": {"ab": 0.5, "cd": 0.5, "e": 0.5}, "del": {"fg": 1.0}}));
    for key in ["costTable.ins.ab", "costTable.ins.cd", "costTable.del.fg"] {
        assert!(message.contains(key), "{message}");
    }
    assert!(!message.contains("costTable.ins.e\""), "{message}");
}

#[test]
fn a_precomposed_letter_whose_decomposition_has_a_mark_of_class_zero_is_one_key() {
    // U+0B94 is U+0B92 + U+0BD7 and U+0BCA is U+0BC6 + U+0BBE; standalone pulli U+0BCD is its own key.
    for key in ["\u{b94}", "\u{bca}", "\u{bcd}"] {
        wire(doc(json!({"ins": {key: 0.5}})))
            .unwrap()
            .validate()
            .unwrap_or_else(|e| panic!("{key:?}: {e}"));
    }
    assert!(refusal(json!({"ins": {"\u{b95}\u{bcd}": 0.5}})).contains("costTable.ins"));
}

/// The unit-id lookup prices every edit as the wire maps do: on a real keyboard table (the en-US layout, with transposition costs added), over every pair of the table's own units plus units it never names and ones with marks.
#[test]
fn cost_matches_the_wire_maps_on_a_keyboard_sized_table() {
    use unicode_normalization::UnicodeNormalization;
    let mut value = serde_json::to_value(pg_keyboard::build_cost_table(
        &pg_keyboard::layout("en-US")
            .or_else(|| pg_keyboard::layout(pg_keyboard::default_layout_id()))
            .expect("layout"),
    ))
    .unwrap();
    value["trans"] = json!({"t": {"h": 0.3}, "e": {"r": 0.25}, "\u{e9}": {"e": 0.4}});
    let wire = wire(value).unwrap();
    let table = wire.compiled().unwrap();
    let mut units: Vec<String> = wire
        .sub
        .keys()
        .chain(wire.ins.keys())
        .chain(wire.del.keys())
        .cloned()
        .collect();
    units.extend(["\u{3a9}", "\u{1f600}", "z\u{323}", "\u{e9}", "e\u{301}x"].map(String::from));
    units.sort();
    units.dedup();
    assert!(units.len() > 30, "{} units", units.len());
    let unit = |nfc: &str| -> String { nfc.nfd().collect() };
    let units: Vec<String> = units.iter().map(|u| unit(u)).collect();
    let of =
        |v: Option<&f64>, default: u64| v.map_or(default, |c| (c * UNIT as f64).round() as u64);
    let pair = |m: &BTreeMap<String, BTreeMap<String, f64>>, a: &str, b: &str, default| {
        of(
            m.get(&a.nfc().collect::<String>())
                .and_then(|row| row.get(&b.nfc().collect::<String>())),
            default,
        )
    };
    let one = |m: &BTreeMap<String, f64>, a: &str, default| {
        of(m.get(&a.nfc().collect::<String>()), default)
    };
    let mut seen = 0usize;
    for a in &units {
        assert_eq!(
            table.cost(EditOp::Delete { unit: a }),
            one(&wire.ins, a, table.default_ins),
            "delete {a:?}"
        );
        assert_eq!(
            table.cost(EditOp::Insert { unit: a }),
            one(&wire.del, a, table.default_del),
            "insert {a:?}"
        );
        for b in &units {
            assert_eq!(
                table.cost(EditOp::Substitute { from: a, to: b }),
                pair(&wire.sub, b, a, table.default_sub),
                "sub {a:?} {b:?}"
            );
            assert_eq!(
                table.cost(EditOp::Transpose {
                    first: a,
                    second: b
                }),
                pair(&wire.trans, b, a, table.default_trans),
                "trans {a:?} {b:?}"
            );
            seen += 2;
        }
    }
    assert!(seen > 2000, "{seen} lookups");
    assert_eq!(
        table.cost(EditOp::Transpose {
            first: "h",
            second: "t"
        }),
        UNIT * 3 / 10
    );
}

/// A neighbouring-key slip on a composed vowel sign is priced by the keyboard table, with the unit the search cuts from the word.
#[test]
fn a_neighbouring_key_slip_on_a_composed_vowel_sign_is_cheap() {
    use pg_keyboard::{Layer, Layout};
    use unicode_normalization::UnicodeNormalization;
    for (first, second, word) in [
        ("\u{bca}", "\u{bcb}", "\u{b95}\u{bca}"),
        ("\u{9cb}", "\u{9cc}", "\u{995}\u{9cb}"),
        ("\u{ccb}", "\u{cc7}", "\u{c95}\u{ccb}"),
    ] {
        let keys = [("D01", first), ("D02", second), ("D03", "k")];
        let layout = Layout {
            id: "t".to_string(),
            name: "t".to_string(),
            version: "1".to_string(),
            source: "keyman:t@1".to_string(),
            layers: BTreeMap::from([(
                Layer::Base,
                keys.iter()
                    .map(|(i, k)| (i.to_string(), k.to_string()))
                    .collect(),
            )]),
        };
        let table = wire(serde_json::to_value(pg_keyboard::build_cost_table(&layout)).unwrap())
            .unwrap()
            .compiled()
            .unwrap();
        let nfd: String = word.nfd().collect();
        let typed_unit: String = second.nfd().collect();
        let units = crate::candidates::units(&nfd);
        let letter = units[1];
        assert_eq!(
            letter,
            first.nfd().collect::<String>(),
            "the search cuts the sign as one unit"
        );
        let neighbour = table.cost(EditOp::Substitute {
            from: letter,
            to: &typed_unit,
        });
        let far = table.cost(EditOp::Substitute {
            from: letter,
            to: "\u{e9}",
        });
        assert!(neighbour < far, "{first:?}: {neighbour} against {far}");
        assert_eq!(neighbour, (0.5 * UNIT as f64).round() as u64);
        assert!(
            table.cost(EditOp::Delete { unit: letter })
                < table.cost(EditOp::Delete { unit: "\u{e9}" })
        );
    }
}

#[test]
fn pg_keyboard_and_candidates_agree_on_one_unit() {
    use unicode_normalization::UnicodeNormalization;
    let is_format = |c: char| {
        matches!(
            c as u32,
            0x00AD | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFEFF
        )
    };
    for id in pg_keyboard::layout_ids() {
        let layout = pg_keyboard::layout(id).unwrap();
        for map in layout.layers.values() {
            for typed in map.values() {
                let nfc: String = typed.nfc().collect();
                let nfd: String = nfc.nfd().collect();
                let shared = pg_grammar::letter_edit::is_one_unit(&nfd);
                let search = crate::candidates::units(&nfd).len() == 1;
                assert_eq!(shared, search, "{id}: {typed:?} (nfd {nfd:?})");
                if nfc.is_empty()
                    || nfc
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace() || is_format(c))
                {
                    continue;
                }
                let kb = pg_keyboard::key_grapheme(typed).is_some();
                assert_eq!(
                    kb, search,
                    "{id}: {typed:?} (nfd {nfd:?}) kb={kb} search={search}"
                );
            }
        }
    }
    for (sample, want) in [
        ("\u{ccb}", true),           // Kannada ೋ (3-piece NFD)
        ("\u{cca}", true),           // Kannada ೊ (2-piece NFD)
        ("\u{b94}", true),           // Tamil ஔ (2-piece NFD)
        ("\u{bca}", true),           // Tamil ொ
        ("\u{9cb}", true),           // Bengali ো
        ("\u{d4a}", true),           // Malayalam ൊ
        ("\u{b95}\u{bcd}", false),   // Tamil consonant + pulli (separate units)
        ("\u{bcd}", true),           // Tamil standalone pulli
        ("e\u{323}\u{302}", true),   // stacked marks
        ("\u{1100}\u{1161}", false), // Hangul jamo
        ("\u{c95}\u{ccb}", false),   // Kannada consonant + vowel sign
        ("ab", false),
        ("", false),
    ] {
        let nfd: String = sample.nfd().collect();
        let search = crate::candidates::units(&nfd).len() == 1;
        let kb = pg_keyboard::key_grapheme(sample).is_some();
        assert_eq!(search, want, "search on {sample:?}");
        assert_eq!(kb, want, "pg-keyboard on {sample:?}");
    }
}

#[test]
fn confusables_parse_validate_and_default_when_omitted() {
    let minimal = wire(doc(json!({}))).unwrap();
    assert!(minimal.confusables.is_empty());
    let serialized = serde_json::to_value(&minimal).unwrap();
    assert!(serialized.get("confusables").is_none());

    let with_pairs = wire(doc(json!({
        "confusables": [
            {"from": "ph", "to": "f", "cost": 0.3},
            {"from": "c", "to": "k", "cost": 0.4}
        ]
    })))
    .unwrap();
    let compiled = with_pairs.compiled().unwrap();
    assert_eq!(compiled.confusables().len(), 2);
    assert_eq!(compiled.confusables()[0].from, ["p", "h"]);
    assert_eq!(compiled.confusables()[0].to, ["f"]);
    assert_eq!(compiled.confusables()[0].cost, UNIT * 3 / 10);

    // Zero cost is allowed.
    wire(doc(
        json!({"confusables": [{"from": "ph", "to": "f", "cost": 0.0}]}),
    ))
    .unwrap()
    .validate()
    .unwrap();

    assert!(
        refusal(json!({"confusables": [{"from": "", "to": "f", "cost": 0.3}]}))
            .contains("costTable.confusables[0].from")
    );
    assert!(refusal(
        json!({"confusables": [{"from": "a".repeat(MAX_CONFUSABLE_CHARS + 1), "to": "f", "cost": 0.3}]})
    )
    .contains("costTable.confusables[0].from"));
    assert!(
        refusal(json!({"confusables": [{"from": "e\u{301}", "to": "e", "cost": 0.3}]}))
            .contains("lowercase NFC")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "p h", "to": "f", "cost": 0.3}]}))
            .contains("whitespace or control")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "p\th", "to": "f", "cost": 0.3}]}))
            .contains("whitespace or control")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "\u{301}", "to": "f", "cost": 0.3}]}))
            .contains("bare combining marks")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "ph", "to": "ph", "cost": 0.3}]}))
            .contains("costTable.confusables[0]")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "PH", "to": "f", "cost": 0.3}]}))
            .contains("lowercase")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "ph", "to": "f", "cost": -0.5}]}))
            .contains("costTable.confusables[0].cost")
    );
    assert!(
        refusal(json!({"confusables": [{"from": "ph", "to": "f", "cost": 100.5}]}))
            .contains("costTable.confusables[0].cost")
    );
    let mut nan_wire = wire(doc(
        json!({"confusables": [{"from": "ph", "to": "f", "cost": 0.3}]}),
    ))
    .unwrap();
    nan_wire.confusables[0].cost = f64::NAN;
    assert!(nan_wire
        .validate()
        .unwrap_err()
        .contains("costTable.confusables[0].cost"));
    // Batched key/pair refusals report all bad confusables in one message.
    let batched = refusal(json!({
        "confusables": [
            {"from": "PH", "to": "f", "cost": 0.3},
            {"from": "ck", "to": "ck", "cost": 0.3}
        ]
    }));
    assert!(
        batched.contains("costTable.confusables[0].from"),
        "{batched}"
    );
    assert!(batched.contains("costTable.confusables[1]"), "{batched}");
    // Confusables count toward MAX_ENTRIES.
    let too_many: Vec<Value> = (0..=MAX_ENTRIES)
        .map(|_| json!({"from": "ph", "to": "f", "cost": 0.3}))
        .collect();
    assert!(refusal(json!({"confusables": too_many})).contains("at most"));
    assert!(wire(doc(
        json!({"confusables": [{"from": "ph", "to": "f", "cost": 0.3, "extra": 1}]})
    ))
    .unwrap_err()
    .contains("extra"));
}

#[test]
fn lexicon_search_and_predict_reject_non_empty_confusables() {
    use crate::envelope::OpRequest;
    let lex: crate::ops::lexicon_search::LexiconSearchRequest = serde_json::from_value(json!({
        "query": "kat",
        "costTable": doc(json!({"confusables": [{"from": "ph", "to": "f", "cost": 0.3}]}))
    }))
    .unwrap();
    assert!(lex
        .validate()
        .unwrap_err()
        .contains("costTable.confusables"));
    let pred: crate::ops::predict::PredictRequest = serde_json::from_value(json!({
        "prefix": "kat",
        "costTable": doc(json!({"confusables": [{"from": "ph", "to": "f", "cost": 0.3}]}))
    }))
    .unwrap();
    assert!(pred
        .validate()
        .unwrap_err()
        .contains("costTable.confusables"));
}

#[test]
fn cheapest_edit_matches_flat_defaults_and_every_edit_map_without_confusables() {
    let flat = CostTable::flat([UNIT * 2, UNIT * 3, UNIT, UNIT * 4]);
    assert_eq!(flat.cheapest_edit(), UNIT);
    assert_eq!(flat.content_hash(), None);

    let defaults_only = wire(doc(json!({}))).unwrap().compiled().unwrap();
    assert_eq!(defaults_only.cheapest_edit(), UNIT * 8 / 10);

    let custom_defaults = wire(doc(json!({
        "defaultCosts": {"sub": 0.9, "ins": 0.7, "del": 0.6, "trans": 0.5}
    })))
    .unwrap()
    .compiled()
    .unwrap();
    assert_eq!(custom_defaults.cheapest_edit(), UNIT * 5 / 10);

    for (extra, expected) in [
        (json!({"sub": {"a": {"b": 0.25}}}), UNIT * 25 / 100),
        (json!({"ins": {"a": 0.2}}), UNIT * 20 / 100),
        (json!({"del": {"a": 0.15}}), UNIT * 15 / 100),
        (json!({"trans": {"a": {"b": 0.1}}}), UNIT * 10 / 100),
        // Confusables do not lower cheapest_edit (single-edit lower bound).
        (
            json!({"confusables": [{"from": "ph", "to": "f", "cost": 0.05}]}),
            UNIT * 8 / 10,
        ),
    ] {
        let table = wire(doc(extra)).unwrap().compiled().unwrap();
        assert_eq!(table.cheapest_edit(), expected);
    }
}

#[test]
fn streaming_content_hash_matches_vec_digest_and_is_recorded_by_cost_tables() {
    let sample = wire(doc(json!({
        "ins": {"e": 0.5, "a": 0.4},
        "sub": {"a": {"b": 0.3}},
        "del": {"z": 0.7},
        "trans": {"t": {"h": 0.2}}
    })))
    .unwrap();
    let expected: [u8; 32] = Sha256::digest(serde_json::to_vec(&sample).unwrap()).into();
    assert_eq!(sample.content_hash(), expected);
    let expected_hex: String = expected.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(sample.content_hash_hex(), expected_hex);

    let mut tables = CostTables::default();
    let compiled = tables.get(&sample).unwrap();
    assert_eq!(compiled.content_hash(), Some(expected));
    // Re-fetching returns the cached Arc with the same stored hash.
    let cached = tables.get(&sample).unwrap();
    assert!(std::sync::Arc::ptr_eq(&compiled, &cached));
    assert_eq!(cached.content_hash(), Some(expected));
}

#[test]
fn validate_matches_compile_errors_and_order_without_building_maps() {
    for extra in [
        json!({"schema": "other"}),
        json!({"schemaVersion": 2}),
        json!({"id": ""}),
        json!({"version": ""}),
        json!({"source": "qwerty"}),
        json!({"ins": {"AB": 0.5}, "del": {"c": -1.0}}),
        json!({"defaultCosts": {"sub": -1.0, "ins": -2.0}}),
        json!({"sub": {"a": {"b": -1.0}}, "ins": {"a": -2.0}}),
        json!({"ins": {"a": -1.0}, "del": {"a": -2.0}}),
        json!({"del": {"a": -1.0}, "trans": {"a": {"b": -2.0}}}),
        json!({"trans": {"a": {"b": -1.0}}, "confusables": [{"from": "ph", "to": "f", "cost": -2.0}]}),
        json!({"confusables": [{"from": "ph", "to": "f", "cost": 101.0}]}),
    ] {
        let parsed = wire(doc(extra)).unwrap();
        assert_eq!(
            parsed.validate(),
            parsed.compile().map(drop),
            "validate and compile must agree on error message and order"
        );
    }
}

#[test]
fn obeys_triangle_inequality_checks_defaults_overrides_and_confusables() {
    assert!(CostTable::flat([UNIT, UNIT, UNIT, UNIT]).obeys_triangle_inequality());
    assert!(CostTable::flat([0, 0, 0, 0]).obeys_triangle_inequality());
    assert!(
        CostTable::flat([UNIT, UNIT * 6 / 10, UNIT * 6 / 10, UNIT * 8 / 10])
            .obeys_triangle_inequality()
    );
    assert!(
        !CostTable::flat([UNIT, UNIT * 3 / 10, UNIT * 3 / 10, UNIT]).obeys_triangle_inequality()
    );

    // Default minimal table (1.0, 1.0, 1.0, 0.8) and en-US keyboard table (adjacent 0.5, indel 0.6, trans 0.8, default 1.0) are metric.
    assert!(wire(doc(json!({})))
        .unwrap()
        .compiled()
        .unwrap()
        .obeys_triangle_inequality());
    let kb_wire = wire(
        serde_json::to_value(pg_keyboard::build_cost_table(
            &pg_keyboard::layout("en-US")
                .or_else(|| pg_keyboard::layout(pg_keyboard::default_layout_id()))
                .expect("layout"),
        ))
        .unwrap(),
    )
    .unwrap();
    assert!(kb_wire.compiled().unwrap().obeys_triangle_inequality());

    // Explicit override at exactly half the default still obeys triangle inequality; anything lower fails.
    assert!(wire(doc(json!({"sub": {"a": {"b": 0.5}}})))
        .unwrap()
        .compiled()
        .unwrap()
        .obeys_triangle_inequality());
    assert!(!wire(doc(json!({"sub": {"a": {"b": 0.49}}})))
        .unwrap()
        .compiled()
        .unwrap()
        .obeys_triangle_inequality());
    // Keyboard table with adjacent 0.25 vs distant 1.0 fails.
    assert!(!wire(doc(json!({"sub": {"e": {"w": 0.25, "r": 0.25}}})))
        .unwrap()
        .compiled()
        .unwrap()
        .obeys_triangle_inequality());
    // Cheap del + ins < sub fails.
    assert!(!wire(doc(
        json!({"defaultCosts": {"sub": 1.0, "ins": 0.3, "del": 0.3, "trans": 1.0}})
    ))
    .unwrap()
    .compiled()
    .unwrap()
    .obeys_triangle_inequality());
    // Cheap sub + sub < expensive trans override fails.
    assert!(!wire(doc(
        json!({"sub": {"a": {"b": 0.5}}, "trans": {"a": {"b": 1.5}}})
    ))
    .unwrap()
    .compiled()
    .unwrap()
    .obeys_triangle_inequality());
    // Cheap trans + trans < sub fails.
    assert!(!wire(doc(json!({"trans": {"a": {"b": 0.4}}})))
        .unwrap()
        .compiled()
        .unwrap()
        .obeys_triangle_inequality());
    // Non-empty confusables always return false even when numeric edit costs are uniform.
    assert!(!wire(doc(json!({
        "defaultCosts": {"sub": 1.0, "ins": 1.0, "del": 1.0, "trans": 1.0},
        "confusables": [{"from": "ph", "to": "f", "cost": 1.0}]
    })))
    .unwrap()
    .compiled()
    .unwrap()
    .obeys_triangle_inequality());
}
