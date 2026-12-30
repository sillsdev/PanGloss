use super::*;

fn add(list: WordListName, words: &[&str]) -> WordListEdit {
    WordListEdit::Add {
        list,
        words: words.iter().map(|w| w.to_string()).collect(),
        on_conflict: WordListConflict::Move,
    }
}

fn add_skip(list: WordListName, words: &[&str]) -> WordListEdit {
    WordListEdit::Add {
        list,
        words: words.iter().map(|w| w.to_string()).collect(),
        on_conflict: WordListConflict::Skip,
    }
}

fn remove(list: WordListName, words: &[&str]) -> WordListEdit {
    WordListEdit::Remove {
        list,
        words: words.iter().map(|w| w.to_string()).collect(),
    }
}

#[test]
fn creates_fresh_canonical_document_when_input_is_absent_or_blank() {
    for input in [None, Some(""), Some("   \r\n"), Some("\u{feff}  \n")] {
        let out = patch_word_lists(
            input,
            Some("swh"),
            &[add(WordListName::Accepted, &["kitabu", "caf\u{e9}"])],
        )
        .unwrap();
        assert!(out.document_changed);
        assert_eq!(out.document.language, "swh");
        assert_eq!(out.document.accepted, ["cafe\u{301}", "kitabu"]);
        assert!(out.document.ignored.is_empty());
        assert_eq!(
            out.text,
            "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"cafe\u{301}\",\n  \"kitabu\",\n]\nignored = []\n"
        );
    }

    let err = patch_word_lists(None, None, &[add(WordListName::Accepted, &["a"])]).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    let err = patch_word_lists(
        Some("  "),
        Some(" "),
        &[add(WordListName::Accepted, &["a"])],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
}

#[test]
fn add_skip_move_remove_and_nfd_codepoint_sort() {
    let input = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"alpha\",\n  \"zeta\",\n]\nignored = [\n  \"cafe\u{301}\",\n]\n";

    // Duplicate NFC add is a byte-for-byte no-op.
    let noop = patch_word_lists(
        Some(input),
        None,
        &[add(WordListName::Ignored, &["caf\u{e9}"])],
    )
    .unwrap();
    assert!(!noop.document_changed);
    assert_eq!(noop.text, input);

    // onConflict: skip leaves café in ignored.
    let skipped = patch_word_lists(
        Some(input),
        None,
        &[add_skip(WordListName::Accepted, &["caf\u{e9}", "beta"])],
    )
    .unwrap();
    assert!(skipped.document_changed);
    assert_eq!(skipped.document.accepted, ["alpha", "beta", "zeta"]);
    assert_eq!(skipped.document.ignored, ["cafe\u{301}"]);

    // Default onConflict: move shifts café from ignored -> accepted in NFD codepoint order.
    let moved = patch_word_lists(
        Some(input),
        None,
        &[add(WordListName::Accepted, &["caf\u{e9}", "Bwana"])],
    )
    .unwrap();
    assert!(moved.document_changed);
    assert_eq!(
        moved.document.accepted,
        ["Bwana", "alpha", "cafe\u{301}", "zeta"]
    );
    assert!(moved.document.ignored.is_empty());
    assert_eq!(
        moved.text,
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"Bwana\",\n  \"alpha\",\n  \"cafe\u{301}\",\n  \"zeta\",\n]\nignored = []\n"
    );

    // Remove missing word is a no-op.
    let missing = patch_word_lists(
        Some(input),
        None,
        &[remove(WordListName::Accepted, &["nonexistent"])],
    )
    .unwrap();
    assert!(!missing.document_changed);
    assert_eq!(missing.text, input);

    // Add then remove same word in one batch cancels out cleanly.
    let cancel = patch_word_lists(
        Some(input),
        None,
        &[
            add(WordListName::Accepted, &["temp"]),
            remove(WordListName::Accepted, &["temp"]),
        ],
    )
    .unwrap();
    assert!(!cancel.document_changed);
    assert_eq!(cancel.text, input);
}

#[test]
fn preserves_comments_blank_lines_quoted_keys_and_raw_spelling() {
    let input = concat!(
        "# top comment\n",
        "format = \"pangloss-word-lists/v2\" # format note\n",
        "language = \"swh\"\n",
        "\n",
        "# accepted words\n",
        "\"accepted\" = [ # open comment\n",
        "  'alpha', # keep alpha\n",
        "  # middle comment\n",
        "\n",
        "  \"old\", # comment on removed\n",
        "  \"\\u007aeta\" # no trailing comma\n",
        "  # before close\n",
        "] # after accepted\n",
        "\n",
        "'ignored' = [\"bwana\", \"old2\"] # inline note\n",
    );

    let out = patch_word_lists(
        Some(input),
        Some("SWH"),
        &[
            remove(WordListName::Accepted, &["old"]),
            add(WordListName::Accepted, &["kitabu", "zzz"]),
            remove(WordListName::Ignored, &["old2"]),
            add(WordListName::Ignored, &["alpha2"]),
        ],
    )
    .unwrap();
    assert!(out.document_changed);
    assert_eq!(out.document.accepted, ["alpha", "kitabu", "zeta", "zzz"]);
    assert_eq!(out.document.ignored, ["alpha2", "bwana"]);

    let expected = concat!(
        "# top comment\n",
        "format = \"pangloss-word-lists/v2\" # format note\n",
        "language = \"swh\"\n",
        "\n",
        "# accepted words\n",
        "\"accepted\" = [ # open comment\n",
        "  'alpha', # keep alpha\n",
        "  # middle comment\n",
        "\n",
        "  # comment on removed\n",
        "  \"kitabu\",\n",
        "  \"\\u007aeta\", # no trailing comma\n",
        "  \"zzz\",\n",
        "  # before close\n",
        "] # after accepted\n",
        "\n",
        "'ignored' = [\"alpha2\", \"bwana\"] # inline note\n",
    );
    assert_eq!(out.text, expected);
}

#[test]
fn preserves_inline_array_styles_and_commented_empty_array() {
    let spaced = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [ \"alpha\", \"gamma\", ]\nignored = [\"a\",\"c\"]\n";
    let out = patch_word_lists(
        Some(spaced),
        None,
        &[
            add(WordListName::Accepted, &["beta"]),
            add(WordListName::Ignored, &["b"]),
        ],
    )
    .unwrap();
    assert_eq!(
        out.text,
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [ \"alpha\", \"beta\", \"gamma\", ]\nignored = [\"a\",\"b\",\"c\"]\n"
    );

    let commented_empty = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  # keep me\n  \"only\",\n]\nignored = []\n";
    let cleared = patch_word_lists(
        Some(commented_empty),
        None,
        &[remove(WordListName::Accepted, &["only"])],
    )
    .unwrap();
    assert!(cleared.text.contains("# keep me"));
    assert!(cleared.document.accepted.is_empty());

    let added_back = patch_word_lists(
        Some(&cleared.text),
        None,
        &[add(WordListName::Accepted, &["new"])],
    )
    .unwrap();
    assert!(added_back.text.contains("# keep me"));
    assert_eq!(added_back.document.accepted, ["new"]);
}

#[test]
fn handles_crlf_bom_and_multi_item_lines() {
    let crlf_bom = "\u{feff}# header\r\nformat = \"pangloss-word-lists/v2\"\r\nlanguage = \"swh\"\r\naccepted = [\r\n  \"a\", \"b\"\r\n]\r\nignored = []\r\n";
    let out = patch_word_lists(
        Some(crlf_bom),
        None,
        &[
            remove(WordListName::Accepted, &["a", "b"]),
            add(WordListName::Ignored, &["x"]),
        ],
    )
    .unwrap();
    assert!(out.text.starts_with('\u{feff}'));
    assert!(!out.text.replace("\r\n", "").contains('\n'));
    assert_eq!(
        out.text,
        "\u{feff}# header\r\nformat = \"pangloss-word-lists/v2\"\r\nlanguage = \"swh\"\r\naccepted = []\r\nignored = [\r\n  \"x\",\r\n]\r\n"
    );

    let same_line_bracket = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\",\n  \"b\"]\nignored = []\n";
    let out2 = patch_word_lists(
        Some(same_line_bracket),
        None,
        &[
            remove(WordListName::Accepted, &["b"]),
            add(WordListName::Accepted, &["c"]),
        ],
    )
    .unwrap();
    assert_eq!(out2.document.accepted, ["a", "c"]);
}

#[test]
fn refuses_invalid_toml_shapes_language_mismatch_and_bad_edits() {
    for (bad_toml, expected_line) in [
        (
            "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n[t]\n",
            5,
        ),
        (
            "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\nignored = []\na.b = 1\n",
            5,
        ),
        (
            "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\nignored = {}\n",
            4,
        ),
        ("\u{feff}{\"bad\": 1}", 1),
    ] {
        let err = patch_word_lists(
            Some(bad_toml),
            None,
            &[add(WordListName::Accepted, &["ok"])],
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest);
        assert_eq!(
            err.fields.get("line").and_then(|v| v.as_u64()),
            Some(expected_line),
            "{bad_toml:?}: {err:?}"
        );
        assert!(err.fields.contains_key("column"), "{bad_toml:?}: {err:?}");
    }

    let valid =
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n";
    let mismatch = patch_word_lists(
        Some(valid),
        Some("ceb"),
        &[add(WordListName::Accepted, &["ok"])],
    )
    .unwrap_err();
    assert_eq!(mismatch.code, ErrorCode::BadRequest);
    assert!(mismatch.message.contains("does not match"));

    let bad_word = patch_word_lists(
        Some(valid),
        None,
        &[add(WordListName::Accepted, &["two words"])],
    )
    .unwrap_err();
    assert_eq!(bad_word.code, ErrorCode::BadRequest);

    let empty_edits = patch_word_lists(Some(valid), None, &[]).unwrap_err();
    assert_eq!(empty_edits.code, ErrorCode::BadRequest);
}

#[test]
fn handles_next_line_commas_multiline_strings_and_comment_before_comma() {
    let next_line_comma = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\"\n  ,\n  \"b\",\n]\nignored = []\n";
    let out = patch_word_lists(
        Some(next_line_comma),
        None,
        &[remove(WordListName::Accepted, &["a"])],
    )
    .unwrap();
    assert_eq!(out.document.accepted, ["b"]);
    assert_eq!(
        out.text,
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"b\",\n]\nignored = []\n"
    );

    let comment_before_comma = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\" # keep\n  ,\n  \"b\",\n]\nignored = []\n";
    let out_comment = patch_word_lists(
        Some(comment_before_comma),
        None,
        &[remove(WordListName::Accepted, &["a"])],
    )
    .unwrap();
    assert_eq!(out_comment.document.accepted, ["b"]);
    assert!(out_comment.text.contains("# keep"), "{}", out_comment.text);

    let add_after_next_line_comma = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\"\n  ,\n]\nignored = []\n";
    let out_add = patch_word_lists(
        Some(add_after_next_line_comma),
        None,
        &[add(WordListName::Accepted, &["b"])],
    )
    .unwrap();
    assert_eq!(out_add.document.accepted, ["a", "b"]);

    let multiline_str = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"\"\"\nalpha\"\"\",\n]\nignored = []\n";
    let out_multi = patch_word_lists(
        Some(multiline_str),
        None,
        &[remove(WordListName::Accepted, &["alpha"])],
    )
    .unwrap();
    assert!(out_multi.document.accepted.is_empty());
    assert_eq!(
        out_multi.text,
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n"
    );

    let multiline_str_kept = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"\"\"\nalpha\"\"\",\n  \"beta\",\n]\nignored = []\n";
    let out_multi_kept = patch_word_lists(
        Some(multiline_str_kept),
        None,
        &[remove(WordListName::Accepted, &["alpha"])],
    )
    .unwrap();
    assert_eq!(out_multi_kept.document.accepted, ["beta"]);
}

#[test]
fn remove_last_on_multi_item_line_without_trailing_comma_and_add_at_end() {
    let two_items = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\", \"b\"\n]\nignored = []\n";
    let out = patch_word_lists(
        Some(two_items),
        None,
        &[
            remove(WordListName::Accepted, &["b"]),
            add(WordListName::Accepted, &["c"]),
        ],
    )
    .unwrap();
    assert_eq!(out.document.accepted, ["a", "c"]);
    assert_eq!(
        out.text,
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\",\n  \"c\",\n]\nignored = []\n"
    );

    let three_items = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\", \"b\", \"c\"\n]\nignored = []\n";
    let out3 = patch_word_lists(
        Some(three_items),
        None,
        &[
            remove(WordListName::Accepted, &["c"]),
            add(WordListName::Accepted, &["d"]),
        ],
    )
    .unwrap();
    assert_eq!(out3.document.accepted, ["a", "b", "d"]);
    assert_eq!(
        out3.text,
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"a\", \"b\",\n  \"d\",\n]\nignored = []\n"
    );
}

#[test]
fn patch_handles_accept_without_suggest_and_preserves_overrides() {
    let with_ov = "# keep header\nformat = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\"alpha\"]\nignored = []\n\n[overrides]\n# keep override comment\n\"teh\" = \"the\"\n";
    let added = patch_word_lists(
        Some(with_ov),
        None,
        &[add(WordListName::AcceptWithoutSuggest, &["quiet"])],
    )
    .unwrap();
    assert!(added.document_changed);
    assert!(added.text.contains("# keep header"));
    assert!(added
        .text
        .contains("# keep override comment\n\"teh\" = \"the\"\n"));
    assert_eq!(added.document.accept_without_suggest, ["quiet"]);
    assert_eq!(
        added.document.overrides.get("teh").map(String::as_str),
        Some("the")
    );

    // Move from accepted to acceptWithoutSuggest, skip when in ignored.
    let moved = patch_word_lists(
        Some(&added.text),
        None,
        &[
            add(WordListName::Ignored, &["skipme"]),
            add(WordListName::AcceptWithoutSuggest, &["alpha"]),
            add_skip(WordListName::AcceptWithoutSuggest, &["skipme"]),
        ],
    )
    .unwrap();
    assert_eq!(moved.document.accepted, Vec::<String>::new());
    assert_eq!(moved.document.ignored, ["skipme"]);
    assert_eq!(moved.document.accept_without_suggest, ["alpha", "quiet"]);
    assert_eq!(
        moved.document.overrides.get("teh").map(String::as_str),
        Some("the")
    );
}

#[test]
fn patch_inserts_accept_without_suggest_before_non_canonical_overrides_headers() {
    for header in [
        "[overrides] # trailing comment",
        "[ overrides ]",
        "[\"overrides\"]",
    ] {
        let doc = format!(
            "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n\n{header}\n\"teh\" = \"the\"\n"
        );
        let out = patch_word_lists(
            Some(&doc),
            None,
            &[add(WordListName::AcceptWithoutSuggest, &["quiet"])],
        )
        .unwrap_or_else(|e| panic!("failed for header {header:?}: {e:?}"));
        assert!(out.document_changed, "{header}");
        assert_eq!(out.document.accept_without_suggest, ["quiet"], "{header}");
        assert_eq!(
            out.document.overrides.get("teh").map(String::as_str),
            Some("the"),
            "{header}"
        );
        assert!(out.text.contains(header), "{header}: {}", out.text);
        let arr_at = out.text.find("accept_without_suggest = [").unwrap();
        let hdr_at = out.text.find(header).unwrap();
        assert!(arr_at < hdr_at, "{header}: {}", out.text);
    }
}
