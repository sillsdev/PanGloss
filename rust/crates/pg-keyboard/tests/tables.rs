//! The cost tables of the embedded layouts: geometry, layers and golden output.

use std::collections::BTreeMap;
use std::path::Path;

use pg_keyboard::{
    build_cost_table, costs, grid, key_grapheme, layout, layout_ids, table_key, Layer, Layout,
};
use serde_json::Value;

fn table(id: &str) -> Value {
    serde_json::to_value(build_cost_table(
        &layout(id).unwrap_or_else(|| panic!("layout {id}")),
    ))
    .unwrap()
}

fn sub_cost(t: &Value, intended: &str, typed: &str) -> Option<f64> {
    t["sub"][intended][typed].as_f64()
}

#[test]
fn neighbours_are_symmetric_in_every_layout() {
    for id in layout_ids() {
        let t = table(id);
        for (a, row) in t["sub"].as_object().unwrap() {
            for (b, cost) in row.as_object().unwrap() {
                assert_eq!(
                    sub_cost(&t, b, a),
                    cost.as_f64(),
                    "{id}: sub[{a}][{b}] has no equal mirror"
                );
            }
        }
    }
}

/// Every listed pair must come from two keys: next to each other on one layer, or on one ISO position of two layers.
#[test]
fn a_layer_switch_is_only_ever_on_the_same_iso_key() {
    for id in layout_ids() {
        let l = layout(id).unwrap();
        let t = table(id);
        let mut keys: Vec<(Layer, &str, String)> = Vec::new();
        for (layer, map) in &l.layers {
            for (iso, typed) in map {
                if let (Some(g), true) = (key_grapheme(typed), grid::key_position(iso).is_some()) {
                    keys.push((*layer, iso, g));
                }
            }
        }
        let mut allowed: std::collections::HashSet<(String, String)> =
            std::collections::HashSet::new();
        for x in &keys {
            for y in &keys {
                let (Some(a), Some(b)) = (table_key(&x.2), table_key(&y.2)) else {
                    continue;
                };
                let touches = if x.0 == y.0 {
                    grid::key_distance(x.1, y.1)
                        .is_some_and(|d| d > 0.0 && d <= costs::MAX_NEIGHBOUR_DISTANCE)
                } else {
                    x.1 == y.1
                };
                if touches {
                    allowed.insert((a, b));
                }
            }
        }
        for (a, row) in t["sub"].as_object().unwrap() {
            for (b, cost) in row.as_object().unwrap() {
                assert!(
                    allowed.contains(&(a.clone(), b.clone())),
                    "{id}: sub[{a}][{b}] = {cost} comes from no neighbour or layer pair"
                );
            }
        }
    }
}

#[test]
fn a_shifted_or_altgr_key_is_one_layer_slip_from_its_base_key() {
    let en = table("en-windows");
    assert_eq!(sub_cost(&en, "1", "!"), Some(costs::LAYER_SWITCH));
    assert_eq!(sub_cost(&en, "!", "1"), Some(costs::LAYER_SWITCH));
    // `1` and `p` share no ISO position, so no layer slip joins them.
    assert!(sub_cost(&en, "1", "p").is_none());
    let de = table("de-windows");
    assert_eq!(sub_cost(&de, "q", "@"), Some(costs::LAYER_SWITCH));
}

#[test]
fn distance_scales_the_neighbour_cost() {
    let en = table("en-windows");
    // Same row, next key: one key width.
    assert_eq!(sub_cost(&en, "a", "s"), Some(0.5));
    // Staggered rows: a diagonal neighbour is farther than a side one but inside 1.5 key widths.
    let diagonal = sub_cost(&en, "f", "v").unwrap();
    assert!(diagonal > 0.5 && diagonal < 0.8, "{diagonal}");
    // Far keys list nothing.
    assert!(sub_cost(&en, "a", "p").is_none());
}

#[test]
fn the_layout_decides_the_neighbours() {
    let en = table("en-windows");
    let fr = table("fr-windows");
    // `m` sits beside `n` on QWERTY and beside `l` on AZERTY.
    assert!(sub_cost(&en, "m", "n").is_some() && sub_cost(&fr, "m", "n").is_none());
    assert!(sub_cost(&fr, "m", "l").is_some() && sub_cost(&en, "m", "l").is_none());
    // `a` and `q` share a column on both, `a` and `s` touch only on QWERTY.
    assert!(sub_cost(&fr, "a", "q").is_some() && sub_cost(&en, "a", "s").is_some());
    assert!(sub_cost(&fr, "a", "s").is_none());
}

#[test]
fn every_keyed_grapheme_is_cheaper_to_drop_or_add() {
    let en = table("en-windows");
    assert_eq!(en["ins"]["a"].as_f64(), Some(costs::INDEL_KEYED));
    assert_eq!(en["del"]["a"].as_f64(), Some(costs::INDEL_KEYED));
    assert!(en["ins"].get("é").is_none());
    assert_eq!(
        table("fr-windows")["ins"]["é"].as_f64(),
        Some(costs::INDEL_KEYED)
    );
}

#[test]
fn keys_are_lowercase_nfc_units() {
    assert_eq!(table_key("A").as_deref(), Some("a"));
    assert_eq!(table_key("E\u{301}").as_deref(), Some("\u{e9}"));
    assert_eq!(table_key("ab"), None);
    assert_eq!(key_grapheme(" "), None);
    assert_eq!(key_grapheme("\u{7f}"), None);
}

#[test]
fn language_tags_pick_a_layout() {
    assert_eq!(
        pg_keyboard::layout_for_language("fr-FR").unwrap().id,
        "fr-windows"
    );
    assert_eq!(
        pg_keyboard::layout_for_language("de").unwrap().id,
        "de-windows"
    );
    assert_eq!(pg_keyboard::default_layout_id(), "en-windows");
    let sw = pg_keyboard::layout_for_language("sw").unwrap();
    assert_eq!(sw.id, "en-windows");
    assert!(sw.uncertain);
    let swh = pg_keyboard::layout_for_language("swh").unwrap();
    assert_eq!(swh.id, "en-windows");
    assert!(swh.uncertain);
    let ceb = pg_keyboard::layout_for_language("ceb").unwrap();
    assert_eq!(ceb.id, "en-windows");
    assert!(ceb.uncertain);
    assert!(pg_keyboard::layout_for_language("xx").is_none());
    assert!(pg_keyboard::layout_for_language("am").is_none());
    assert!(pg_keyboard::layout_for_language("sr-Cyrl").is_none());
}

#[test]
fn latin_script_fallback_applies_only_without_a_specific_layout() {
    let latn = pg_keyboard::layout_for_script("Latn").unwrap();
    assert_eq!(latn.id, "en-windows");
    assert!(latn.uncertain);
    assert_eq!(pg_keyboard::layout_for_script("latn"), Some(latn.clone()));
    assert!(pg_keyboard::layout_for_script("Cyrl").is_none());
    assert!(pg_keyboard::layout_for_script("Taml").is_none());
    assert!(pg_keyboard::layout_for_script("Lat").is_none());
    assert_eq!(
        pg_keyboard::layout_for_language("sr-Latn"),
        Some(latn.clone())
    );
    assert_eq!(pg_keyboard::layout_for_language("xx-cmn-Latn"), Some(latn));
    for tag in ["am-x-latn", "sr-Cyrl-x-latn", "xx-t-k0-latn", "x-latn"] {
        assert!(
            pg_keyboard::layout_for_language(tag).is_none(),
            "{tag} should not match Latn script fallback"
        );
    }
    let fr = pg_keyboard::layout_for_language("fr-Latn-FR").unwrap();
    assert_eq!(fr.id, "fr-windows");
    assert!(!fr.uncertain);
}

#[test]
fn a_layout_carries_its_cldr_source() {
    let Layout {
        source, version, ..
    } = layout("de-CH-osx").unwrap_or_else(|| layout("de-CH-windows").unwrap());
    assert!(source.starts_with("cldr:de-CH-t-k0-"), "{source}");
    assert_eq!(version, "42");
    assert_eq!(
        layout("ar-windows-azerty").unwrap().source,
        "cldr:ar-t-k0-windows-azerty"
    );
}

/// `UPDATE_GOLDEN=1 cargo test -p pg-keyboard` rewrites the files; a review reads the diff.
#[test]
fn golden_tables_for_en_us_fr_and_de() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let names: BTreeMap<&str, &str> = [
        ("en-windows", "en-US.json"),
        ("fr-windows", "fr-AZERTY.json"),
        ("de-windows", "de.json"),
    ]
    .into_iter()
    .collect();
    for (id, file) in names {
        let got = format!("{}\n", serde_json::to_string_pretty(&table(id)).unwrap());
        let path = dir.join(file);
        if std::env::var("UPDATE_GOLDEN").is_ok() {
            std::fs::write(&path, &got).unwrap();
        }
        let want =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(
            got, want,
            "{id} differs from {file}; UPDATE_GOLDEN=1 rewrites it"
        );
    }
}

#[test]
fn a_language_tag_is_read_in_any_case_and_a_malformed_one_names_nothing() {
    assert_eq!(
        pg_keyboard::layout_for_language("FR-ca").unwrap().id,
        pg_keyboard::layout_for_language("fr-CA").unwrap().id
    );
    assert!(pg_keyboard::layout_for_language("fr--CA").is_none());
    assert!(pg_keyboard::layout_for_language("").is_none());
    assert!(pg_keyboard::layout_for_language("not a tag").is_none());
    assert_eq!(
        pg_keyboard::layout_list().len(),
        pg_keyboard::layout_ids().len()
    );
}

/// The CLDR Tamil, Bengali, Malayalam and Kannada layouts type letters that are one code point in NFC and two in NFD; they are keys of the table.
#[test]
fn composed_vowel_signs_of_the_indic_layouts_are_table_keys() {
    for (id, letter) in [
        ("ta-windows", "\u{bca}"),
        ("ta-windows", "\u{bcc}"),
        ("bn-windows", "\u{9cb}"),
        ("ml-windows", "\u{d4a}"),
        ("kn-windows", "\u{cca}"),
        ("kn-windows", "\u{ccb}"),
    ] {
        let t = table(id);
        assert!(
            t["ins"][letter].is_number(),
            "{id}: {letter:?} is not a key"
        );
        assert!(
            t["sub"][letter].as_object().is_some_and(|r| !r.is_empty()),
            "{id}: {letter:?} has no neighbour"
        );
    }
}

#[test]
fn north_sami_letters_have_keys_in_the_se_layout() {
    assert_eq!(
        pg_keyboard::layout_for_language("se").unwrap().id,
        "se-windows"
    );
    let l = layout("se-windows").unwrap();
    let t = table("se-windows");
    for letter in ["á", "č", "đ", "ŋ", "š", "ŧ", "ž"] {
        assert!(
            l.layers
                .values()
                .any(|keys| keys.values().any(|v| v == letter)),
            "{letter} has no key in se-windows"
        );
        assert!(
            t["ins"][letter].is_number(),
            "se-windows: {letter:?} is not a table key"
        );
        assert!(
            t["sub"][letter].as_object().is_some_and(|r| !r.is_empty()),
            "se-windows: {letter:?} has no neighbour"
        );
    }
}

#[test]
fn icelandic_letters_have_keys_in_the_is_layout() {
    for tag in ["is", "isl", "is-IS"] {
        let choice = pg_keyboard::layout_for_language(tag).unwrap();
        assert_eq!(choice.id, "is-windows");
        assert!(!choice.uncertain);
    }
    let l = layout("is-windows").unwrap();
    assert_eq!(l.source, "cldr:is-t-k0-windows");
    assert_eq!(l.version, "42");
    let t = table("is-windows");
    for letter in ["ð", "þ", "æ", "ö"] {
        assert!(
            l.layers
                .values()
                .any(|keys| keys.values().any(|v| v == letter)),
            "{letter} has no key in is-windows"
        );
        assert!(
            t["ins"][letter].is_number(),
            "is-windows: {letter:?} is not a table key"
        );
        assert!(
            t["sub"][letter].as_object().is_some_and(|r| !r.is_empty()),
            "is-windows: {letter:?} has no neighbour"
        );
    }
}

#[test]
fn confusable_pairs_roundtrip_and_omit_when_empty() {
    let mut t = build_cost_table(&layout("en-windows").unwrap());
    let plain = serde_json::to_value(&t).unwrap();
    assert!(plain.get("confusables").is_none());
    let pair: pg_keyboard::ConfusablePair =
        serde_json::from_str(r#"{"from":"ph","to":"f","cost":0.3}"#).unwrap();
    assert_eq!(pair.from, "ph");
    assert_eq!(pair.to, "f");
    assert_eq!(pair.cost, 0.3);
    t.confusables.push(pair.clone());
    let with_rep = serde_json::to_value(&t).unwrap();
    let parsed: Vec<pg_keyboard::ConfusablePair> =
        serde_json::from_value(with_rep["confusables"].clone()).unwrap();
    assert_eq!(parsed, vec![pair]);
}
