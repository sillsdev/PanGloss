use super::merge::{build_snapshot, merge_policy};
use super::rewrite::{apply_equivalences, is_title_case, lowercase_for_locale};
use super::*;

#[test]
fn parses_full_document_and_strips_bom() {
    let doc = format!(
        "\u{feff}format = \"pangloss-text-policy/v1\"\n\
         language = \"tr-TR\"\n\
         \n\
         [pack]\n\
         url = \"https://example.org/policy.toml\"\n\
         sha256 = \"{}\"\n\
         \n\
         [normalization]\n\
         unicode = \"none\"\n\
         case_policy = \"title-case\"\n\
         case_locale = \"tr\"\n\
         \n\
         [[normalization.equivalences]]\n\
         id = \"glottal\"\n\
         from = \"\\u02BC\"\n\
         to = \"'\"\n\
         note = \"saltillo\"\n\
         \n\
         [segmentation]\n\
         joiners = [\"'\", \"-\"]\n\
         strippable_edge_chars = [\"\\\"\", \"'\"]\n\
         \n\
         [non_word_rules]\n\
         urls = true\n\
         all_caps = true\n\
         all_caps_min_len = 3\n\
         \n\
         [contact_languages]\n\
         ordered = [\"en\", \"fr\"]\n",
        "AB".repeat(32)
    );
    let delta = TextPolicyDelta::from_text(&doc).expect("valid policy parses");
    assert_eq!(delta.language.as_deref(), Some("tr-TR"));
    assert_eq!(delta.pack_sha256.as_deref(), Some(&*"ab".repeat(32)));
    assert_eq!(delta.unicode, Some(UnicodeNormalizationPolicy::None));
    assert_eq!(delta.case_policy, Some(PolicyCasePolicy::TitleCase));
    assert_eq!(delta.case_locale.as_deref(), Some("tr"));
    assert_eq!(delta.non_word_rules.urls, Some(true));
    assert_eq!(delta.non_word_rules.all_caps_min_len, Some(3));
}

#[test]
fn rejects_bad_format_unknown_keys_and_line_column() {
    let missing_format = "language = \"swh\"\n";
    assert!(TextPolicyDelta::from_text(missing_format).is_err());

    let wrong_format = "format = \"pangloss-text-policy/v99\"\n";
    let err = TextPolicyDelta::from_text(wrong_format).unwrap_err();
    assert!(err.message.contains("line 1"), "{}", err.message);

    let unknown_key = "format = \"pangloss-text-policy/v1\"\nbogus = 1\n";
    let err = TextPolicyDelta::from_text(unknown_key).unwrap_err();
    assert!(
        err.message.contains("bogus") && err.message.contains("line 2"),
        "{}",
        err.message
    );

    let unknown_table = "format = \"pangloss-text-policy/v1\"\n[unknown]\nx = 1\n";
    assert!(TextPolicyDelta::from_text(unknown_table).is_err());

    let bad_sha = "format = \"pangloss-text-policy/v1\"\n[pack]\nsha256 = \"not-hex\"\n";
    assert!(TextPolicyDelta::from_text(bad_sha).is_err());

    let zero_caps =
        "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nall_caps_min_len = 0\n";
    assert!(TextPolicyDelta::from_text(zero_caps).is_err());
}

#[test]
fn rejects_oversized_and_invalid_sparse_deltas() {
    let too_big = format!(
        "format = \"pangloss-text-policy/v1\"\n# {}\n",
        "x".repeat(MAX_TEXT_POLICY_BYTES + 1)
    );
    assert!(TextPolicyDelta::from_text(&too_big).is_err());

    let conflict_joiners = "format = \"pangloss-text-policy/v1\"\n\
        [segmentation.joiners]\n\
        replace = [\"'\"]\n\
        add = [\"-\"]\n";
    assert!(TextPolicyDelta::from_text(conflict_joiners).is_err());

    let conflict_eq = "format = \"pangloss-text-policy/v1\"\n\
        [normalization.equivalences]\n\
        replace = [{ id = \"a\", from = \"x\", to = \"y\" }]\n\
        remove = [\"a\"]\n";
    assert!(TextPolicyDelta::from_text(conflict_eq).is_err());

    let empty_from = "format = \"pangloss-text-policy/v1\"\n\
        [[normalization.equivalences]]\n\
        id = \"a\"\n\
        from = \"\"\n\
        to = \"y\"\n";
    assert!(TextPolicyDelta::from_text(empty_from).is_err());

    let dup_id = "format = \"pangloss-text-policy/v1\"\n\
        [normalization]\n\
        equivalences = [\n\
          { id = \"a\", from = \"x\", to = \"y\" },\n\
          { id = \"a\", from = \"z\", to = \"w\" }\n\
        ]\n";
    assert!(TextPolicyDelta::from_text(dup_id).is_err());

    let dup_from = "format = \"pangloss-text-policy/v1\"\n\
        [normalization]\n\
        equivalences = [\n\
          { id = \"a\", from = \"x\", to = \"y\" },\n\
          { id = \"b\", from = \"x\", to = \"w\" }\n\
        ]\n";
    assert!(TextPolicyDelta::from_text(dup_from).is_err());

    let over_eq_cap = {
        let mut s = String::from("format = \"pangloss-text-policy/v1\"\n");
        for i in 0..=MAX_EQUIVALENCES {
            s.push_str(&format!(
                "[[normalization.equivalences]]\nid = \"id{i}\"\nfrom = \"f{i}\"\nto = \"t\"\n"
            ));
        }
        s
    };
    assert!(TextPolicyDelta::from_text(&over_eq_cap).is_err());

    let over_list_cap = format!(
        "format = \"pangloss-text-policy/v1\"\n[contact_languages]\nordered = [{}]\n",
        (0..=MAX_LIST_ENTRIES)
            .map(|i| format!("\"l{i}\""))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(TextPolicyDelta::from_text(&over_list_cap).is_err());
}

#[test]
fn three_layer_sparse_merge_and_provenance_work() {
    let base = TextPolicyDelta::from_text(
        r#"
format = "pangloss-text-policy/v1"
language = "xx"

[normalization]
case_policy = "case-insensitive"
equivalences = [
  { id = "glottal", from = "ʼ", to = "'" },
  { id = "old", from = "–", to = "-" },
]

[segmentation]
joiners = ["'", "-"]

[non_word_rules]
urls = true
no_letter = true
all_caps_min_len = 3

[contact_languages]
ordered = ["en", "fr"]
"#,
    )
    .unwrap();

    let ws = TextPolicyDelta::from_text(
        r#"
format = "pangloss-text-policy/v1"

[normalization.equivalences]
remove = ["old"]
add = [{ id = "tilde", from = "~", to = "" }]

[segmentation.joiners]
remove = ["-"]
add = ["’"]

[non_word_rules]
urls = false
paths_and_dates = true

[contact_languages.ordered]
add = ["es"]
remove = ["fr"]
"#,
    )
    .unwrap();

    let (eff, prov) = merge_policy(Some(&base), Some(&ws)).expect("merge succeeds");
    assert_eq!(eff.language.as_deref(), Some("xx"));
    assert_eq!(prov.language, PolicyOrigin::Pgpack);
    assert_eq!(prov.normalization.unicode, PolicyOrigin::Default);
    assert_eq!(prov.normalization.case_policy, PolicyOrigin::Pgpack);
    assert_eq!(prov.normalization.equivalences, PolicyOrigin::Workspace);
    assert_eq!(eff.normalization.equivalences.len(), 2);
    assert_eq!(eff.normalization.equivalences[0].id, "glottal");
    assert_eq!(eff.normalization.equivalences[1].id, "tilde");
    assert_eq!(eff.segmentation.joiners, vec!["'", "’"]);
    assert_eq!(prov.segmentation.joiners, PolicyOrigin::Workspace);
    assert!(!eff.non_word_rules.urls);
    assert!(eff.non_word_rules.no_letter);
    assert!(eff.non_word_rules.paths_and_dates);
    assert_eq!(eff.non_word_rules.all_caps_min_len, 3);
    assert_eq!(prov.non_word_rules.urls, PolicyOrigin::Workspace);
    assert_eq!(prov.non_word_rules.no_letter, PolicyOrigin::Pgpack);
    assert_eq!(prov.non_word_rules.emails, PolicyOrigin::Default);
    assert_eq!(eff.contact_languages.ordered, vec!["en", "es"]);

    let default_snap = build_snapshot(None, None).unwrap();
    assert!(default_snap.is_default());
    assert_eq!(default_snap.stamp_sha256, None);

    let merged_snap = build_snapshot(Some(&base), Some(&ws)).unwrap();
    assert!(!merged_snap.is_default());
    assert!(merged_snap.has_pgpack_baseline);
    assert!(merged_snap.has_workspace_override);
    assert_eq!(
        merged_snap.stamp_sha256.as_deref(),
        Some(merged_snap.source_sha256.as_str())
    );

    let dup_add = TextPolicyDelta::from_text(
        r#"
format = "pangloss-text-policy/v1"
[normalization.equivalences]
add = [{ id = "other", from = "ʼ", to = "x" }]
"#,
    )
    .unwrap();
    assert!(merge_policy(Some(&base), Some(&dup_add)).is_err());
}

#[test]
fn equivalences_single_pass_non_recursive_and_reversible_offsets() {
    let rules = vec![
        EquivalenceRule {
            id: "r1".into(),
            from: "a".into(),
            to: "b".into(),
            note: None,
        },
        EquivalenceRule {
            id: "r2".into(),
            from: "b".into(),
            to: "c".into(),
            note: None,
        },
        EquivalenceRule {
            id: "r3".into(),
            from: "ab".into(),
            to: "X".into(),
            note: None,
        },
    ];
    let rw = apply_equivalences("aba", &rules);
    assert_eq!(rw.rewritten, "Xb");
    assert_eq!(apply_equivalences("a", &rules).rewritten, "b");
    assert_eq!(apply_equivalences("", &rules).rewritten, "");
    assert_eq!(apply_equivalences("zzz", &rules).replacements.len(), 0);

    let multibyte = vec![EquivalenceRule {
        id: "saltillo".into(),
        from: "\u{02bc}".into(),
        to: "'".into(),
        note: None,
    }];
    let orig = "ka\u{02bc}ta\u{02bc}z";
    let rw1 = apply_equivalences(orig, &multibyte);
    assert_eq!(rw1.rewritten, "ka'ta'z");
    assert_eq!(rw1.replacements.len(), 2);
    assert_eq!(rw1.map_rewritten_to_original(0, 0), (0, 0));
    assert_eq!(rw1.map_rewritten_to_original(2, 2), (2, 2));
    assert_eq!(rw1.map_rewritten_to_original(3, 3), (3, 4));
    assert_eq!(rw1.map_rewritten_to_original(5, 5), (5, 6));
    assert_eq!(rw1.map_rewritten_to_original(6, 6), (6, 8));

    let expand = vec![EquivalenceRule {
        id: "expand".into(),
        from: "'".into(),
        to: "\u{02bc}".into(),
        note: None,
    }];
    let rw2 = apply_equivalences("ka'ta", &expand);
    assert_eq!(rw2.rewritten, "ka\u{02bc}ta");
    assert_eq!(rw2.map_rewritten_to_original(2, 2), (2, 2));
    assert_eq!(rw2.map_rewritten_to_original(3, 4), (3, 3));

    let del = vec![EquivalenceRule {
        id: "zwsp".into(),
        from: "\u{200b}".into(),
        to: "".into(),
        note: None,
    }];
    let rw3 = apply_equivalences("a\u{200b}b", &del);
    assert_eq!(rw3.rewritten, "ab");
    assert_eq!(rw3.map_rewritten_to_original(1, 1), (2, 4));
}

#[test]
fn locale_aware_lowercase_and_title_case() {
    assert_eq!(
        lowercase_for_locale("IKAZI", Some("tr")),
        "\u{0131}kaz\u{0131}"
    );
    assert_eq!(lowercase_for_locale("\u{0130}BOKO", Some("tr-TR")), "iboko");
    assert_eq!(lowercase_for_locale("I\u{0307}BOKO", Some("az")), "iboko");
    assert_eq!(lowercase_for_locale("IKAZI", Some("en")), "ikazi");
    assert_eq!(lowercase_for_locale("IKAZI", None), "ikazi");

    assert!(is_title_case("Ikaz"));
    assert!(is_title_case("\u{0130}boko"));
    assert!(!is_title_case("IKAZ"));
    assert!(!is_title_case("ikaz"));
    assert!(!is_title_case("iKaz"));
    assert!(!is_title_case(""));
}

#[test]
fn parse_rejects_mixed_equivalences_forms_and_non_scalar_segmentation_entries() {
    // Mixing [[normalization.equivalences]] with [[normalization.equivalences.replace]] or .add fails loudly.
    let mixed_replace = r#"
format = "pangloss-text-policy/v1"

[[normalization.equivalences]]
id = "r1"
from = "a"
to = "b"

[[normalization.equivalences.replace]]
id = "r2"
from = "c"
to = "d"
"#;
    assert_eq!(
        TextPolicyDelta::from_text(mixed_replace).unwrap_err().code,
        crate::envelope::ErrorCode::BadRequest
    );

    let mixed_add = r#"
format = "pangloss-text-policy/v1"

[[normalization.equivalences]]
id = "r1"
from = "a"
to = "b"

[[normalization.equivalences.add]]
id = "r2"
from = "c"
to = "d"
"#;
    assert_eq!(
        TextPolicyDelta::from_text(mixed_add).unwrap_err().code,
        crate::envelope::ErrorCode::BadRequest
    );

    // Mixing [normalization.equivalences] add = [...] with [[normalization.equivalences.add]] fails loudly.
    let dup_add_a = r#"
format = "pangloss-text-policy/v1"

[normalization.equivalences]
add = [{ id = "r1", from = "a", to = "b" }]

[[normalization.equivalences.add]]
id = "r2"
from = "c"
to = "d"
"#;
    assert_eq!(
        TextPolicyDelta::from_text(dup_add_a).unwrap_err().code,
        crate::envelope::ErrorCode::BadRequest
    );

    let dup_add_b = r#"
format = "pangloss-text-policy/v1"

[[normalization.equivalences.add]]
id = "r1"
from = "a"
to = "b"

[normalization.equivalences]
add = [{ id = "r2", from = "c", to = "d" }]
"#;
    assert_eq!(
        TextPolicyDelta::from_text(dup_add_b).unwrap_err().code,
        crate::envelope::ErrorCode::BadRequest
    );

    // Multi-scalar or empty joiners / strippable_edge_chars fail loudly across direct and delta forms.
    for bad in [
        "format = \"pangloss-text-policy/v1\"\n[segmentation]\njoiners = [\"ab\"]\n",
        "format = \"pangloss-text-policy/v1\"\n[segmentation]\njoiners = { add = [\"-\", \"--\"] }\n",
        "format = \"pangloss-text-policy/v1\"\n[segmentation.joiners]\nremove = [\"\"]\n",
        "format = \"pangloss-text-policy/v1\"\n[segmentation]\nstrippable_edge_chars = [\"xy\"]\n",
        "format = \"pangloss-text-policy/v1\"\n[segmentation.strippable_edge_chars]\nreplace = [\"ab\"]\n",
        "format = \"pangloss-text-policy/v1\"\n[normalization.equivalences]\n[normalization]\nequivalences = [{ id = \"r1\", from = \"a\", to = \"b\" }]\n",
        "format = \"pangloss-text-policy/v1\"\nnormalization.equivalences.replace = []\n[[normalization.equivalences]]\nid = \"r1\"\nfrom = \"a\"\nto = \"b\"\n",
        "format = \"pangloss-text-policy/v1\"\n[[normalization.equivalences]]\nid = \"r1\"\nfrom = \"a\"\nto = \"b\"\nnormalization.equivalences.replace = []\n",
    ] {
        assert_eq!(
            TextPolicyDelta::from_text(bad).unwrap_err().code,
            crate::envelope::ErrorCode::BadRequest,
            "expected bad_request for:\n{bad}"
        );
    }
}

#[test]
fn normalize_nfc_with_map_tracks_composed_and_decomposed_offsets() {
    use super::rewrite::normalize_nfc_with_map;

    let r1 = normalize_nfc_with_map("a\u{0301}\u{0430}");
    assert_eq!(r1.rewritten, "\u{00E1}\u{0430}");
    assert_eq!(r1.map_rewritten_to_original(0, 0), (0, 0));
    assert_eq!(r1.map_rewritten_to_original(1, 2), (2, 3));

    let r2 = normalize_nfc_with_map("a\u{0301}\u{0302}x");
    assert_eq!(r2.rewritten, "\u{00E1}\u{0302}x");
    assert_eq!(r2.map_rewritten_to_original(1, 2), (2, 3));
    assert_eq!(r2.map_rewritten_to_original(2, 4), (3, 5));

    let r3 = normalize_nfc_with_map("\u{FB1D}\u{0430}");
    assert_eq!(r3.rewritten, "\u{05D9}\u{05B4}\u{0430}");
    assert_eq!(r3.map_rewritten_to_original(0, 0), (0, 0));
    assert_eq!(r3.map_rewritten_to_original(2, 4), (1, 3));
}

#[test]
fn positioned_refusals_emit_1_based_line_and_scalar_column_while_semantic_refusals_omit_them() {
    let bad_syntax = "format = \"pangloss-text-policy/v1\"\n# e\u{0301}\n[segmentation]\njoiners = [\"a\", ]\nbad = @\n";
    let err = TextPolicyDelta::from_text(bad_syntax).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(5));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(7));

    // Combining mark `e\u{0301}` on the same line counts as 2 Unicode scalar values.
    let combining =
        "format = \"pangloss-text-policy/v1\"\n[contact_languages]\nordered = [\"e\u{0301}\", 1]\n";
    let err = TextPolicyDelta::from_text(combining).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(18));
    assert!(
        err.message.contains("at line 3, column 18"),
        "{}",
        err.message
    );

    // Semantic refusal without a source span omits `line` and `column`.
    let missing_format = "language = \"swh\"\n";
    let err = TextPolicyDelta::from_text(missing_format).unwrap_err();
    assert!(!err.fields.contains_key("line") && !err.fields.contains_key("column"));

    // Unlocated duplicate [[normalization.equivalences]] omits `line` and `column` (no bogus line 1, column 1).
    let dup_table = "format = \"pangloss-text-policy/v1\"\n\
        [[normalization.equivalences]]\nid = \"a\"\nfrom = \"x\"\nto = \"y\"\n\
        [[normalization.equivalences]]\nid = \"a\"\nfrom = \"z\"\nto = \"w\"\n";
    let err = TextPolicyDelta::from_text(dup_table).unwrap_err();
    assert!(
        !err.fields.contains_key("line") && !err.fields.contains_key("column"),
        "unexpected line/column: {err:?}"
    );

    // Located inline equivalence duplicate keeps real `line` and `column`.
    let dup_inline = "format = \"pangloss-text-policy/v1\"\n\
        [normalization]\n\
        equivalences = [{ id = \"a\", from = \"x\", to = \"y\" }, { id = \"a\", from = \"z\", to = \"w\" }]\n";
    let err = TextPolicyDelta::from_text(dup_inline).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(16));
}

#[test]
fn validate_text_policy_collects_multiple_errors_with_keys_and_positions() {
    let doc = "\
format = \"pangloss-text-policy/v1\"
bogus = 1
language = \"fr\"
[pack]
sha256 = \"nope\"
[normalization]
unicode = \"utf8\"
case_policy = \"shout\"
equivalences = [
  { id = \"a\", from = \"x\", to = \"y\" },
  { id = \"a\", from = \"z\", to = \"w\" },
  { id = \"b\", from = \"x\", to = \"v\" }
]
[non_word_rules]
all_caps_min_len = 0
[unknown_section]
ignored = true
[segmentation]
joiners = [\"ab\", \"cd\"]
";
    let parsed = parse::validate_text_policy(doc);
    let keys: Vec<_> = parsed
        .errors
        .iter()
        .filter_map(|e| e.key.as_deref())
        .collect();
    assert!(
        parsed.errors.len() >= 8,
        "expected >= 8 errors, got: {:?}",
        parsed.errors
    );
    for expected in [
        "bogus",
        "pack.sha256",
        "normalization.unicode",
        "normalization.case_policy",
        "normalization.equivalences",
        "non_word_rules.all_caps_min_len",
        "unknown_section",
        "segmentation.joiners",
    ] {
        assert!(
            keys.contains(&expected),
            "missing key {expected}: {:?}",
            parsed.errors
        );
    }
    assert_eq!(parsed.delta.language.as_deref(), Some("fr"));
    assert_eq!(parsed.language_pos, Some((3, 12)));
    // Every positioned error has 1-based line and column.
    let bogus = parsed
        .errors
        .iter()
        .find(|e| e.key.as_deref() == Some("bogus"))
        .unwrap();
    assert_eq!(bogus.line, Some(2));
    assert_eq!(bogus.column, Some(1));
    assert!(
        !keys.contains(&"unknown_section.ignored"),
        "unknown table body should be skipped: {:?}",
        parsed.errors
    );
}

#[test]
fn validate_text_policy_reports_syntax_error_and_over_cap() {
    let bad_syntax = "format = \"pangloss-text-policy/v1\"\n# e\u{0301}\nkey = @\n";
    let parsed = parse::validate_text_policy(bad_syntax);
    assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
    assert_eq!(parsed.errors[0].line, Some(3));
    assert_eq!(parsed.errors[0].column, Some(7));

    let too_big = format!(
        "format = \"pangloss-text-policy/v1\"\n# {}\n",
        "x".repeat(MAX_TEXT_POLICY_BYTES + 1)
    );
    let parsed = parse::validate_text_policy(&too_big);
    assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
    assert_eq!(parsed.errors[0].line, None);
    assert_eq!(parsed.errors[0].column, None);
    assert_eq!(parsed.errors[0].key, None);
    assert!(
        parsed.errors[0]
            .message
            .contains("maximum allowed byte limit"),
        "{:?}",
        parsed.errors[0]
    );
}

#[test]
fn validate_text_policy_does_not_touch_verdict_cache_or_active_policy() {
    let grammar = Arc::new(
        pg_grammar::load(include_str!(
            "../../../../tools/fixtures/supplied-lexicon-host-smoke.xml"
        ))
        .expect("toy fixture loads"),
    );
    let session = crate::session::Session::open(
        grammar,
        crate::session::GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: Some("cd".repeat(32)),
        },
        pg_parse::EngineConfig::cli().with_work_cap(5_000_000),
        crate::session::LoadReport {
            metadata: crate::rich_trace::TraceMetadata {
                vernacular_writing_systems: vec!["xx".to_string()],
                ..crate::rich_trace::TraceMetadata::default()
            },
            ..crate::session::LoadReport::default()
        },
    );
    let req = crate::envelope::Request::from_value(serde_json::json!({
        "id": "c1",
        "op": "check",
        "checks": [{"word": "foo"}]
    }))
    .unwrap();
    let _ = crate::handle(
        &session,
        req,
        &crate::bounds::CallCtx {
            cancel: &crate::bounds::CancelToken::new(),
            marks: None,
        },
    );
    let cache_before = session.verdict_cache_stats();
    let policy_before = session.text_policy();
    let stamp_before = session.ready().inputs_stamp;

    let vreq = crate::envelope::Request::from_value(serde_json::json!({
        "id": "v1",
        "op": "textPolicy",
        "mode": "validate",
        "document": "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\nurls = true\n"
    }))
    .unwrap();
    let resp = crate::handle(
        &session,
        vreq,
        &crate::bounds::CallCtx {
            cancel: &crate::bounds::CancelToken::new(),
            marks: None,
        },
    );
    let val = serde_json::to_value(resp).unwrap();
    assert_eq!(val["type"], "result", "{val}");
    assert_eq!(val["ok"], true, "{val}");
    assert_eq!(val["errors"], serde_json::json!([]), "{val}");
    assert_eq!(val["changed"], false, "{val}");
    assert_eq!(val["inputsStamp"], stamp_before, "{val}");
    assert_eq!(
        val["effectivePolicy"]["nonWordRules"]["urls"], true,
        "{val}"
    );
    assert_eq!(val["policy"]["nonWordRules"]["urls"], false, "{val}");
    assert_eq!(
        session.text_policy().source_sha256,
        policy_before.source_sha256
    );
    assert_eq!(session.ready().inputs_stamp, stamp_before);
    assert_eq!(session.verdict_cache_stats(), cache_before);
}
