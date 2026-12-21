//! `.pgpack` sessions in the browser adapter: `SCRN` screening, the parse-and-filter fallback, several packs, packs beside dictionaries, and the refusals.

use std::path::PathBuf;

use pg_wasm::session::{PanGlossSession, PanGlossSessionBuilder};
use serde_json::{json, Value};

fn fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/fixtures/wasm-session")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn builder_with(name: &str, language: Option<&str>) -> PanGlossSessionBuilder {
    PanGlossSessionBuilder::new()
        .pack(&fixture(name), language.map(str::to_owned))
        .unwrap_or_else(|e| panic!("{name}: {}", e.message))
}

fn open(name: &str) -> PanGlossSession {
    builder_with(name, None)
        .open()
        .unwrap_or_else(|e| panic!("{name}: {}", e.message))
}

fn call(session: &PanGlossSession, request: Value) -> Value {
    serde_json::from_str(&session.call(&request.to_string(), None)).unwrap()
}

fn words(answer: &Value) -> Vec<String> {
    answer["results"][0]["suggestions"]
        .as_array()
        .unwrap_or_else(|| panic!("{answer}"))
        .iter()
        .map(|s| s["word"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_pack_with_scrn_screens_suggest_from_its_layers_and_one_without_follows_the_build() {
    let screened = open("screen.pgpack");
    let plain = open("plain.pgpack");
    let request = json!({"id": "1", "op": "suggest", "word": "dax"});
    let (with, without) = (call(&screened, request.clone()), call(&plain, request));
    assert_eq!(with["screen"], "used", "{with}");
    assert_eq!(words(&with), ["da", "dada"], "{with}");
    assert_eq!(with["maxEditsApplied"], 2, "{with}");
    // No `screen` (the wasm32 build): no SCRN means parse-and-filter, capped at one edit, so no `dada`.
    #[cfg(not(feature = "screen"))]
    {
        assert_ne!(without["screen"], "used", "{without}");
        assert_eq!(words(&without), ["da"], "{without}");
        assert_eq!(without["maxEditsApplied"], 1, "{without}");
    }
    // With `screen` (native) a pack without SCRN builds its own screen at open.
    #[cfg(feature = "screen")]
    {
        assert_eq!(without["screen"], "used", "{without}");
        assert_eq!(words(&without), ["da", "dada"], "{without}");
        assert_eq!(without["maxEditsApplied"], 2, "{without}");
    }
}

#[test]
fn a_pack_whose_cascade_build_was_refused_opens_and_suggests_by_parse_and_filter() {
    let refused = open("refused.pgpack");
    let answer = call(
        &refused,
        json!({"id": "1", "op": "suggest", "word": "kemm"}),
    );
    assert_eq!(answer["type"], "result", "{answer}");
    assert_ne!(answer["screen"], "used", "{answer}");
}

#[test]
fn a_compressed_pack_answers_as_its_uncompressed_twin() {
    let request = json!({"id": "1", "op": "suggest", "word": "dax"});
    let compressed = open("screen-compressed.pgpack");
    let answer = call(&compressed, request.clone());
    assert_eq!(answer["screen"], "used", "{answer}");
    assert_eq!(
        words(&answer),
        words(&call(&open("screen.pgpack"), request))
    );
}

#[test]
fn packs_share_a_session_by_language_and_ready_lists_each() {
    let session = builder_with("screen.pgpack", Some("aa"))
        .pack(&fixture("plain.pgpack"), Some("bb".into()))
        .unwrap()
        .open()
        .unwrap();
    let ready: Value = serde_json::from_str(&session.ready()).unwrap();
    let grammars = ready["grammars"].as_array().expect("grammars[]");
    assert_eq!(grammars.len(), 2, "{ready}");
    assert_eq!(grammars[0]["languages"], json!(["aa"]));
    assert_eq!(grammars[1]["languages"], json!(["bb"]));
    let answer = call(
        &session,
        json!({"id": "1", "op": "check", "checks": [
            {"word": "tada", "languages": ["aa"]},
            {"word": "tada", "languages": ["bb"]},
            {"word": "zzzz", "languages": ["bb"]},
        ]}),
    );
    let statuses: Vec<&str> = answer["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses[..2], ["accepted", "accepted"], "{answer}");
    assert_ne!(statuses[2], "accepted", "{answer}");
}

#[test]
fn a_pack_and_a_dictionary_each_spell_their_own_language() {
    let service = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service/tests/data/dict");
    let text = |name: &str| std::fs::read_to_string(service.join(name)).unwrap();
    let session = builder_with("screen.pgpack", Some("aa"))
        .dictionary(
            "zz",
            &text("zz.aff"),
            &text("zz.dic"),
            &text("zz.pgdict.json"),
            None,
        )
        .unwrap()
        .open()
        .unwrap();
    let ready: Value = serde_json::from_str(&session.ready()).unwrap();
    assert_eq!(ready["dictionaries"][0]["language"], "zz", "{ready}");
    let answer = call(
        &session,
        json!({"id": "1", "op": "suggest", "word": "tabel", "languages": ["zz"]}),
    );
    assert_eq!(answer["results"][0]["source"], "dictionary", "{answer}");
    let clash = builder_with("screen.pgpack", Some("zz"))
        .dictionary(
            "zz",
            &text("zz.aff"),
            &text("zz.dic"),
            &text("zz.pgdict.json"),
            None,
        )
        .unwrap()
        .open();
    let error = clash.err().expect("one language, one spelling source");
    assert!(error.message.contains("zz"), "{}", error.message);
}

#[test]
fn what_cannot_load_is_an_error_with_a_code_and_never_a_partial_session() {
    let bytes = fixture("screen.pgpack");
    let code = |result: Result<PanGlossSessionBuilder, pg_lexicon::StructuredError>| {
        result.err().expect("refused").code
    };
    assert_eq!(
        code(PanGlossSessionBuilder::new().pack(b"not a pack", None)),
        "pack_container_invalid"
    );
    assert_eq!(
        code(PanGlossSessionBuilder::new().pack(&bytes[..bytes.len() / 2], None)),
        "pack_container_invalid"
    );
    let mut flipped = bytes.clone();
    flipped[bytes.len() / 2] ^= 1;
    assert_eq!(
        code(PanGlossSessionBuilder::new().pack(&flipped, None)),
        "pack_container_invalid"
    );
    assert_eq!(
        PanGlossSessionBuilder::new().open().err().unwrap().code,
        "bad_request"
    );
    let two_unlabelled = builder_with("screen.pgpack", None)
        .pack(&bytes, None)
        .unwrap()
        .open();
    assert!(two_unlabelled.is_err(), "two grammars need language tags");
    let same_language = builder_with("screen.pgpack", Some("aa"))
        .pack(&bytes, Some("aa".into()))
        .unwrap()
        .open();
    assert!(same_language.is_err(), "a language has one grammar");
    let bad_dictionary = PanGlossSessionBuilder::new().dictionary("zz", "", "", "{", None);
    assert_eq!(bad_dictionary.err().unwrap().code, "invalid_dictionary");
}

#[cfg(not(feature = "screen"))]
#[test]
fn the_screen_op_is_native_only_and_the_browser_says_so() {
    let session = open("screen.pgpack");
    let ready: Value = serde_json::from_str(&session.ready()).unwrap();
    assert!(!ready["capabilities"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c == "screen"));
    let answer = call(
        &session,
        json!({"id": "1", "op": "screen", "words": ["da"]}),
    );
    assert_eq!(answer["type"], "error", "{answer}");
    assert_eq!(answer["code"], "unknown_op", "{answer}");
}
