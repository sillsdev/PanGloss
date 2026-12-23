use super::*;

const VERSION: &str = "test-compiler-1";

const XML: &str =
    "<HermitCrabInput>\n  <Language>\n    <Name>X</Name>\n  </Language>\n</HermitCrabInput>\n";

#[test]
fn line_endings_move_the_source_hash_but_not_the_fingerprint() {
    // The exact case the two hashes exist for: one committed grammar, two checkouts.
    let lf = XML.to_string();
    let crlf = XML.replace('\n', "\r\n");

    assert_ne!(
        source_sha256(lf.as_bytes()),
        source_sha256(crlf.as_bytes()),
        "sourceSha256 identifies the file, so it must notice the bytes differ"
    );
    assert_eq!(
        model_fingerprint(SourceKind::HcXml, &lf, VERSION).unwrap(),
        model_fingerprint(SourceKind::HcXml, &crlf, VERSION).unwrap(),
        "modelFingerprint identifies what was analyzed, which did not change"
    );
}

#[test]
fn any_content_change_moves_the_fingerprint() {
    let changed = XML.replace("<Name>X</Name>", "<Name>Y</Name>");
    assert_ne!(
        model_fingerprint(SourceKind::HcXml, XML, VERSION).unwrap(),
        model_fingerprint(SourceKind::HcXml, &changed, VERSION).unwrap()
    );
}

#[test]
fn a_compiler_change_moves_the_fingerprint() {
    // Two compilers may turn identical source into different models, so the fingerprint has to name the compiler.
    assert_ne!(
        model_fingerprint(SourceKind::HcXml, XML, "compiler-1").unwrap(),
        model_fingerprint(SourceKind::HcXml, XML, "compiler-2").unwrap()
    );
}

#[test]
fn snapshot_key_order_and_whitespace_do_not_move_the_fingerprint() {
    let a = r#"{ "b": 1, "a": [2, 3] }"#;
    let b = r#"{"a":[2,3],"b":1}"#;
    assert_ne!(source_sha256(a.as_bytes()), source_sha256(b.as_bytes()));
    assert_eq!(
        model_fingerprint(SourceKind::Snapshot, a, VERSION).unwrap(),
        model_fingerprint(SourceKind::Snapshot, b, VERSION).unwrap()
    );
}

#[test]
fn snapshot_array_order_does_move_the_fingerprint() {
    // Arrays are sequences: reordering them is a content change, not formatting.
    let a = r#"{"a":[2,3]}"#;
    let b = r#"{"a":[3,2]}"#;
    assert_ne!(
        model_fingerprint(SourceKind::Snapshot, a, VERSION).unwrap(),
        model_fingerprint(SourceKind::Snapshot, b, VERSION).unwrap()
    );
}

#[test]
fn the_two_source_kinds_do_not_collide() {
    // Identical text under two source kinds compiles to different models.
    let text = "{}";
    assert_ne!(
        model_fingerprint(SourceKind::Snapshot, text, VERSION).unwrap(),
        model_fingerprint(SourceKind::HcXml, text, VERSION).unwrap()
    );
}

#[test]
fn unparsable_snapshot_still_yields_a_fingerprint() {
    // A failed compile still records what it tried to compile.
    let broken = "{ not json";
    assert!(model_fingerprint(SourceKind::Snapshot, broken, VERSION).is_ok());
}

#[test]
fn xml_attribute_order_moves_the_fingerprint_a_known_conservative_limit() {
    // Without real XML canonicalization this reports a difference that is only formatting; conservative, not silent, so the limit is visible rather than discovered.
    let a = r#"<E a="1" b="2"/>"#;
    let b = r#"<E b="2" a="1"/>"#;
    assert_ne!(
        model_fingerprint(SourceKind::HcXml, a, VERSION).unwrap(),
        model_fingerprint(SourceKind::HcXml, b, VERSION).unwrap()
    );
}

#[test]
fn a_parsed_snapshot_value_gives_the_fingerprint_of_its_text() {
    let documents = [
        r#"{ "b": 1, "a": [2, 3] }"#,
        r#"{"n":[0,-7,18446744073709551615,-9223372036854775808],"s":"\u00e9\n\"x","t":true,"z":null,"o":{"k":{}}}"#,
        "[]",
        "{}",
    ];
    for text in documents {
        let value = crate::jcs::parse_strict_json(text).unwrap();
        assert_eq!(
            snapshot_value_fingerprint(&value, VERSION).unwrap(),
            model_fingerprint(SourceKind::Snapshot, text, VERSION).unwrap(),
            "{text}"
        );
    }
}

#[test]
fn a_parsed_snapshot_value_fails_where_its_text_fails() {
    let text = r#"{"x":1.5}"#;
    let value = crate::jcs::parse_strict_json(text).unwrap();
    assert_eq!(
        snapshot_value_fingerprint(&value, VERSION)
            .unwrap_err()
            .to_string(),
        model_fingerprint(SourceKind::Snapshot, text, VERSION)
            .unwrap_err()
            .to_string()
    );
}

#[test]
fn streamed_model_fingerprints_match_the_materialized_preimage() {
    let snapshot = serde_json::json!({
        "z": ["é💡", "\"\\\n\r\t\u{0000}\u{001f}", i64::MIN, u64::MAX],
        "\u{e000}": true,
        "\u{10000}": null,
        "a": "é\"".repeat(10_000),
    });
    let snapshot_json = serde_json::to_string_pretty(&snapshot).unwrap();
    let compiler = "compiler\"\\💡";
    for (kind, source, canonical) in [
        (
            SourceKind::Snapshot,
            snapshot_json.as_str(),
            jcs::canonicalize(&snapshot).unwrap(),
        ),
        (
            SourceKind::Snapshot,
            "{\r\ninvalid\r",
            "{\ninvalid\n".into(),
        ),
        (
            SourceKind::HcXml,
            "<A \"\\\r\né\"/>",
            "<A \"\\\né\"/>".into(),
        ),
    ] {
        let preimage = jcs::canonicalize(&serde_json::json!({
            "projection": MODEL_PROJECTION,
            "value": {
                "sourceKind": kind.as_str(),
                "canonicalSource": canonical,
                "compilerVersion": compiler,
            },
        }))
        .unwrap();
        assert_eq!(
            model_fingerprint(kind, source, compiler).unwrap(),
            sha256_bytes(preimage.as_bytes())
        );
    }
}

#[test]
fn source_hash_and_model_fingerprints_are_pinned_to_their_published_values() {
    // Callers store these values, so a change to any of them invalidates what they stored.
    let xml = "<Invented>\r\n</Invented>\n";
    let snapshot = "{ \"b\": 2, \"a\": \"zu\\nk\" }";
    let compiler = "test-compiler 1.0";

    assert_eq!(
        source_sha256(xml.as_bytes()),
        "sha256:29a486c17636c339c5d34844add00794b5d03f0dced0a9a91026b0e25efedb56"
    );
    assert_eq!(
        model_fingerprint(SourceKind::HcXml, xml, compiler).unwrap(),
        "sha256:3db4f8528b8586a4404d4230423fda2797882fe488d1e3adfed53ae55907abe9"
    );
    assert_eq!(
        model_fingerprint(SourceKind::Snapshot, snapshot, compiler).unwrap(),
        "sha256:f3ffd1faa36396969cb5e861a55bed4ff46a93425bc43efe174cd1e3768ead63"
    );
}
