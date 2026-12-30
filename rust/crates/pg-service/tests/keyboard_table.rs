//! The keyboard cost tables of `pg-keyboard` through `suggest` (#1052 slice 1).

use pg_keyboard::{build_cost_table, layout, layout_ids};
use pg_parse::EngineConfig;
use pg_service::cost_table::CostTableWire;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};
use serde_json::{json, Value};

const GRAMMAR: &str = include_str!("data/suggest-diacritic.xml");

fn table(id: &str) -> Value {
    serde_json::to_value(build_cost_table(&layout(id).expect("layout"))).unwrap()
}

#[test]
fn every_embedded_layout_passes_cost_table_validation() {
    let ids = layout_ids();
    assert!(ids.len() >= 60, "{} layouts", ids.len());
    for id in ids {
        let wire: CostTableWire =
            serde_json::from_value(table(id)).unwrap_or_else(|e| panic!("{id}: {e}"));
        wire.validate().unwrap_or_else(|e| panic!("{id}: {e}"));
    }
}

fn session() -> Session {
    let grammar = std::sync::Arc::new(pg_grammar::load(GRAMMAR).expect("fixture grammar loads"));
    Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    )
}

fn suggest(session: &Session, table: Option<Value>) -> Vec<(String, f64)> {
    let mut line =
        json!({"id": "s", "op": "suggest", "word": "vom", "maxEdits": 1, "maxSuggestions": 10});
    if let Some(table) = table {
        line["costTable"] = table;
    }
    let response = pg_service::handle(
        session,
        Request::from_value(line).unwrap(),
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    );
    let answer = serde_json::to_value(response).unwrap();
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"))
        .iter()
        .map(|s| {
            (
                s["word"].as_str().unwrap().to_string(),
                s["cost"].as_f64().unwrap_or(f64::NAN),
            )
        })
        .collect()
}

/// "vom" is one edit from `fom` (`f` beside `v` on QWERTY, a diagonal neighbour) and from `vem` (`e` and `o` are four keys apart): the keyboard table puts the near-key fix first, and charges it less than the far one.
#[test]
fn a_near_key_fix_outranks_a_far_one() {
    let session = session();
    let ranked = suggest(&session, Some(table("en-windows")));
    let at = |w: &str| {
        ranked
            .iter()
            .position(|(x, _)| x == w)
            .unwrap_or_else(|| panic!("{w} missing: {ranked:?}"))
    };
    assert!(at("fom") < at("vem"), "near key first: {ranked:?}");
    let cost = |w: &str| ranked[at(w)].1;
    assert!(cost("fom") < cost("vem"), "{ranked:?}");
    assert!(
        (cost("fom") - 0.559).abs() < 0.001 && (cost("vem") - 1.0).abs() < 0.001,
        "{ranked:?}"
    );
}

#[test]
fn the_keyboard_table_only_reorders() {
    let session = session();
    let mut with: Vec<String> = suggest(&session, Some(table("fr-windows")))
        .into_iter()
        .map(|s| s.0)
        .collect();
    let mut without: Vec<String> = suggest(&session, None).into_iter().map(|s| s.0).collect();
    with.sort();
    without.sort();
    assert_eq!(with, without);
}

fn ask(session: &Session, line: Value) -> Value {
    let response = match Request::from_value(line) {
        Ok(request) => pg_service::handle(
            session,
            request,
            &CallCtx {
                cancel: &CancelToken::new(),
                marks: None,
            },
        ),
        Err(refused) => *refused,
    };
    serde_json::to_value(response).unwrap()
}

fn op(session: &Session, fields: Value) -> Value {
    let mut line = fields;
    line["id"] = json!("k");
    line["op"] = json!("keyboardCostTable");
    ask(session, line)
}

/// The table the op answers is the table `suggest` takes, unchanged: a near-key fix outranks a far one, and the table is the one the builder makes.
#[test]
fn the_ops_table_goes_straight_into_suggest() {
    let session = session();
    let answer = op(&session, json!({"layout": "en-windows"}));
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["costTable"], table("en-windows"));
    let mut line =
        json!({"id": "s", "op": "suggest", "word": "vom", "maxEdits": 1, "maxSuggestions": 10});
    line["costTable"] = answer["costTable"].clone();
    let suggested = ask(&session, line);
    let words: Vec<(&str, f64)> = suggested["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("{suggested}"))
        .iter()
        .map(|s| (s["word"].as_str().unwrap(), s["cost"].as_f64().unwrap()))
        .collect();
    let at = |w: &str| words.iter().position(|(x, _)| *x == w).expect(w);
    assert!(at("fom") < at("vem"), "near key first: {words:?}");
    assert!(words[at("fom")].1 < words[at("vem")].1, "{words:?}");
}

#[test]
fn no_field_means_us_qwerty_and_a_language_picks_its_layout() {
    let session = session();
    let default = op(&session, json!({}));
    assert_eq!(default["layout"], "en-windows", "{default}");
    assert_eq!(default["chosenBy"], "default");
    assert_eq!(default["uncertain"], false);
    assert_eq!(default["costTable"], table("en-windows"));
    let french = op(&session, json!({"language": "fr-fr"}));
    assert_eq!(french["layout"], "fr-windows", "{french}");
    assert_eq!(french["chosenBy"], "language");
    assert_eq!(french["costTable"], table("fr-windows"));
    let guess = op(&session, json!({"language": "pt"}));
    assert_eq!(guess["uncertain"], true, "{guess}");
    for tag in ["is", "isl"] {
        let icelandic = op(&session, json!({"language": tag}));
        assert_eq!(icelandic["layout"], "is-windows", "{tag}: {icelandic}");
        assert_eq!(icelandic["chosenBy"], "language");
        assert_eq!(icelandic["uncertain"], false);
        assert_eq!(icelandic["costTable"], table("is-windows"));
    }
    for tag in ["sw", "swh", "ceb", "sr-Latn"] {
        let latin = op(&session, json!({"language": tag}));
        assert_eq!(latin["layout"], "en-windows", "{tag}: {latin}");
        assert_eq!(latin["chosenBy"], "language");
        assert_eq!(latin["uncertain"], true);
        assert_eq!(latin["costTable"], table("en-windows"));
    }
}

#[test]
fn an_unknown_layout_or_language_is_refused_naming_the_field() {
    let session = session();
    for (fields, field) in [
        (json!({"layout": "qwertz-9000"}), "layout"),
        (json!({"language": "xx"}), "language"),
        (json!({"language": "am"}), "language"),
        (json!({"language": "sr-Cyrl"}), "language"),
        (json!({"language": "not a tag"}), "language"),
    ] {
        let answer = op(&session, fields.clone());
        assert_eq!(answer["type"], "error", "{fields}: {answer}");
        assert_eq!(answer["code"], "unknown_keyboard", "{answer}");
        assert_eq!(answer["field"], field, "{answer}");
        assert!(answer["hint"].is_string(), "{answer}");
    }
}

#[test]
fn both_fields_an_empty_field_and_an_unknown_field_are_bad_requests() {
    let session = session();
    for fields in [
        json!({"layout": "en-windows", "language": "en"}),
        json!({"layout": ""}),
        json!({"language": ""}),
        json!({"layout": "x".repeat(65)}),
        json!({"layout": 3}),
        json!({"keyboard": "en-windows"}),
    ] {
        let answer = op(&session, fields.clone());
        assert_eq!(answer["type"], "error", "{fields}: {answer}");
        assert_eq!(answer["code"], "bad_request", "{fields}: {answer}");
    }
}

const CAMEROON: &[u8] = include_bytes!("../../pg-keyboard/tests/fixtures/sil_cameroon_qwerty.kmx");
const IPA: &[u8] = include_bytes!("../../pg-keyboard/tests/fixtures/sil_ipa.kmx");

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn kmx(bytes: &[u8]) -> Value {
    json!({"kmx": base64(bytes), "keyboardId": "sil_cameroon_qwerty", "keyboardVersion": "6.1.3"})
}

#[test]
fn a_kmx_answers_its_table_and_says_what_it_recovered() {
    let session = session();
    let answer = op(&session, kmx(CAMEROON));
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["chosenBy"], "kmx");
    assert_eq!(answer["layout"], "keyman:sil_cameroon_qwerty");
    assert_eq!(
        answer["costTable"]["source"],
        "keyman:sil_cameroon_qwerty@6.1.3"
    );
    assert_eq!(answer["kmx"]["keysRecovered"], 169, "{answer}");
    assert_eq!(answer["kmx"]["layersNotRecovered"], json!([]));
    assert!(answer["kmx"]["keysNotRecovered"].is_number(), "{answer}");
    let wire: CostTableWire = serde_json::from_value(answer["costTable"].clone()).unwrap();
    wire.validate().unwrap();
    // The table is a plain costTable: suggest takes it.
    let mut line =
        json!({"id": "s", "op": "suggest", "word": "vom", "maxEdits": 1, "maxSuggestions": 10});
    line["costTable"] = answer["costTable"].clone();
    assert_eq!(ask(&session, line)["type"], "result");
}

#[test]
fn a_keyboard_with_no_plain_rules_names_what_it_could_not_recover() {
    let answer = op(
        &session(),
        json!({"kmx": base64(IPA), "keyboardId": "sil_ipa", "keyboardVersion": "2"}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
    assert_eq!(answer["kmx"]["keysRecovered"], 0);
    assert_eq!(
        answer["kmx"]["layersNotRecovered"],
        json!(["base", "shift", "altgr", "altgr-shift"])
    );
    assert!(
        answer["kmx"]["notes"].as_array().unwrap().len() >= 2,
        "{answer}"
    );
}

#[test]
fn a_bad_kmx_is_a_bad_request_naming_the_field() {
    let session = session();
    let mut corrupt = CAMEROON.to_vec();
    corrupt[36..40].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut not_kmx = CAMEROON.to_vec();
    not_kmx[0] = b'Z';
    let cases = [
        kmx(&CAMEROON[..CAMEROON.len() / 2]),
        kmx(&CAMEROON[..10]),
        kmx(&corrupt),
        kmx(&not_kmx),
        kmx(&vec![0u8; pg_keyboard::MAX_KMX_BYTES + 1]),
        json!({"kmx": "not base64!", "keyboardId": "k", "keyboardVersion": "1"}),
    ];
    for fields in cases {
        let answer = op(&session, fields.clone());
        assert_eq!(answer["type"], "error", "{answer}");
        assert_eq!(answer["code"], "bad_request", "{answer}");
        assert_eq!(answer["field"], "kmx", "{answer}");
    }
}

#[test]
fn kmx_is_exclusive_and_needs_its_id_and_version() {
    let session = session();
    let b = base64(IPA);
    for fields in [
        json!({"kmx": b, "keyboardId": "k", "keyboardVersion": "1", "layout": "en-windows"}),
        json!({"kmx": b, "keyboardId": "k", "keyboardVersion": "1", "language": "en"}),
        json!({"kmx": b}),
        json!({"kmx": b, "keyboardId": "k"}),
        json!({"kmx": b, "keyboardVersion": "1"}),
        json!({"keyboardId": "k", "keyboardVersion": "1"}),
        json!({"layout": "en-windows", "keyboardId": "k"}),
        json!({"kmx": "", "keyboardId": "k", "keyboardVersion": "1"}),
        json!({"kmx": b, "keyboardId": "a@b", "keyboardVersion": "1"}),
        json!({"kmx": b, "keyboardId": "", "keyboardVersion": "1"}),
        json!({"kmx": b, "keyboardId": "k", "keyboardVersion": "v".repeat(65)}),
    ] {
        let answer = op(&session, fields.clone());
        assert_eq!(answer["type"], "error", "{fields}: {answer}");
        assert_eq!(answer["code"], "bad_request", "{fields}: {answer}");
    }
}

#[test]
fn kannada_vowel_sign_oo_is_one_unit_and_gets_its_neighbour_cost() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Kn</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="s0"><Representations><Representation>&#xC95;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s1"><Representations><Representation>&#xCCB;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s2"><Representations><Representation>&#xCC7;</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="s3"><Representations><Representation>&#xCBF;</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions></MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="e0" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a0"><PhoneticShape>&#xC95;&#xCCB;</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M0</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="e1" partOfSpeech="posN">
            <Allomorphs><Allomorph id="a1"><PhoneticShape>&#xC95;&#xCBF;</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>M1</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
        <MorphologicalRules></MorphologicalRules>
        <PhonologicalRules></PhonologicalRules>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("kannada fixture loads"));
    let session = Session::open(
        grammar,
        GrammarSource {
            semantic_hash: "kn".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_work_cap(5_000_000),
        LoadReport::default(),
    );
    // On kn-windows, C01 (ೋ) and C02 (ೇ) are adjacent, while D03 (ಿ) is far.
    let answer = ask(
        &session,
        json!({
            "id": "s",
            "op": "suggest",
            "word": "\u{c95}\u{cc7}",
            "maxEdits": 1,
            "maxSuggestions": 10,
            "costTable": table("kn-windows"),
        }),
    );
    let suggestions = answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("no suggestions: {answer}"));
    let oo = suggestions
        .iter()
        .find(|s| s["word"].as_str() == Some("\u{c95}\u{ccb}"))
        .unwrap_or_else(|| panic!("missing ಕೋ in {suggestions:?}"));
    let ii = suggestions
        .iter()
        .find(|s| s["word"].as_str() == Some("\u{c95}\u{cbf}"))
        .unwrap_or_else(|| panic!("missing ಕಿ in {suggestions:?}"));
    assert_eq!(oo["cost"].as_f64(), Some(0.5), "{suggestions:?}");
    assert_eq!(ii["cost"].as_f64(), Some(1.0), "{suggestions:?}");
}
