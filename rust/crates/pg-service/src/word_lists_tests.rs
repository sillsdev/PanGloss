use super::*;

fn doc(accepted: &[&str], ignored: &[&str]) -> Result<WordListsDocument, ErrorBody> {
    WordListsDocument::from_lists("swh", accepted.iter().copied(), ignored.iter().copied())
}

#[test]
fn normalizes_to_nfd_sorts_and_dedupes() {
    let d = doc(&["zeta", "caf\u{e9}", "cafe\u{301}", "alpha"], &["Bwana"]).unwrap();
    assert_eq!(d.accepted, ["alpha", "cafe\u{301}", "zeta"]);
    assert_eq!(d.ignored, ["Bwana"]);
}

#[test]
fn one_document_has_one_hash_in_any_order_and_normalization() {
    let a = doc(&["caf\u{e9}", "kitabu"], &[]).unwrap();
    let b = doc(&["kitabu", "cafe\u{301}"], &[]).unwrap();
    assert_eq!(a.sha256(), b.sha256());
    assert_ne!(a.sha256(), doc(&["kitabu"], &[]).unwrap().sha256());
}

#[test]
fn a_word_in_both_lists_is_refused_naming_it_and_the_language() {
    let e = doc(&["kitabu"], &["kitabu"]).unwrap_err();
    assert!(
        e.message.contains("\"kitabu\"") && e.message.contains("both"),
        "{}",
        e.message
    );
    assert_eq!(e.fields["language"], "swh");
    let composed_vs_decomposed = doc(&["caf\u{e9}"], &["cafe\u{301}"]).unwrap_err();
    assert!(composed_vs_decomposed.message.contains("both"));
}

#[test]
fn an_empty_entry_or_one_with_whitespace_is_refused() {
    assert!(doc(&[""], &[])
        .unwrap_err()
        .message
        .contains("not a single word"));
    assert!(doc(&[], &["two words"])
        .unwrap_err()
        .message
        .contains("\"ignored\""));
    assert!(doc(&[" lead"], &[]).is_err());
}

const HEAD: &str = "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\n";

fn read(body: &str) -> Result<WordListsDocument, ErrorBody> {
    WordListsDocument::from_text(&format!("{HEAD}{body}"))
}

#[test]
fn the_reader_refuses_an_unknown_key_naming_it() {
    let e = read("accepted = []\nignored = []\nextra = 1\n").unwrap_err();
    assert!(e.message.contains("extra"), "{}", e.message);
}

#[test]
fn the_reader_refuses_a_missing_member_naming_it() {
    let e = read("accepted = []\n").unwrap_err();
    assert!(e.message.contains("ignored"), "{}", e.message);
}

#[test]
fn the_reader_refuses_an_empty_language_and_non_toml() {
    let empty =
        "format = \"pangloss-word-lists/v2\"\nlanguage = \" \"\naccepted = []\nignored = []\n";
    assert!(WordListsDocument::from_text(empty).is_err());
    let e = WordListsDocument::from_text("{\"format\": 1}").unwrap_err();
    assert!(e.message.contains("line 1"), "{}", e.message);
}

#[test]
fn the_reader_refuses_a_whitespace_or_empty_entry_and_a_word_in_both() {
    assert!(read("accepted = [\"a b\"]\nignored = []\n").is_err());
    assert!(read("accepted = [\"\"]\nignored = []\n").is_err());
    let e = read("accepted = [\"kitabu\"]\nignored = [\"kitabu\"]\n").unwrap_err();
    assert!(e.message.contains("both"), "{}", e.message);
}

#[test]
fn comments_blank_lines_and_layout_are_read_and_do_not_change_the_hash() {
    let commented = read(
        "# words accepted as correct\naccepted = [\n  \"zeta\", # last\n  \"alpha\",\n]\n\n# not words of the language\nignored = [\"Bwana\"]\n",
    )
    .unwrap();
    assert_eq!(commented.accepted, ["alpha", "zeta"]);
    assert_eq!(commented.ignored, ["Bwana"]);
    assert_eq!(
        commented.sha256(),
        doc(&["alpha", "zeta"], &["Bwana"]).unwrap().sha256()
    );
}

#[test]
fn the_file_text_is_canonical_toml_one_word_per_line() {
    let d = doc(&["kitabu", "alpha"], &[]).unwrap();
    assert_eq!(
        d.to_file_text(),
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\n  \"alpha\",\n  \"kitabu\",\n]\nignored = []\n"
    );
    assert_eq!(d.canonical_bytes(), d.to_file_text().into_bytes());
}

#[test]
fn the_file_text_reads_back_to_the_same_document() {
    let d = doc(&["kitabu", "q\"uo\\te"], &["Bwana"]).unwrap();
    assert_eq!(WordListsDocument::from_text(&d.to_file_text()).unwrap(), d);
}

#[test]
fn an_empty_document_is_valid() {
    assert!(doc(&[], &[]).unwrap().accepted.is_empty());
}

#[test]
fn another_version_or_a_missing_format_is_refused_naming_it() {
    let e = WordListsDocument::from_text(
        "format = \"pangloss-word-lists/v1\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n",
    )
    .unwrap_err();
    assert!(
        e.message.contains("v1") && e.message.contains("v2"),
        "{}",
        e.message
    );
    let e = WordListsDocument::from_text("language = \"swh\"\n").unwrap_err();
    assert!(e.message.contains("\"format\""), "{}", e.message);
}

#[test]
fn a_byte_order_mark_is_accepted() {
    let text = format!("\u{feff}{}", doc(&["kitabu"], &[]).unwrap().to_file_text());
    assert_eq!(
        WordListsDocument::from_text(&text).unwrap().accepted,
        ["kitabu"]
    );
}

#[test]
fn a_language_with_surrounding_white_space_is_refused() {
    assert!(WordListsDocument::from_lists(" swh", [], []).is_err());
}

#[test]
fn a_word_twice_in_one_list_is_kept_once() {
    assert_eq!(doc(&["a", "a"], &[]).unwrap().accepted, ["a"]);
}

#[test]
fn the_reader_refuses_other_toml_shapes_naming_the_key_or_position() {
    for (body, needles) in [
        (
            "accepted = [1]\nignored = []\n",
            &["line 3", "not a string"][..],
        ),
        (
            "accepted = []\nignored = \"x\"\n",
            &["\"ignored\"", "array of strings"],
        ),
        (
            "accepted = 5\nignored = []\n",
            &["\"accepted\"", "array of strings"],
        ),
        (
            "accepted = []\nignored = []\n[t]\n",
            &["unknown table", "line 5"],
        ),
        ("accepted = []\nignored = []\n[[t]]\n", &["table"]),
        (
            "accepted = []\nignored = []\na.b = 1\n",
            &["dotted key", "line 5"],
        ),
        (
            "accepted = []\naccepted = []\nignored = []\n",
            &["\"accepted\"", "twice"],
        ),
        (
            "accepted = []\nignored = []\nignored = []\n",
            &["\"ignored\"", "twice"],
        ),
        ("accepted = [\"a\"\nignored = []\n", &["line"]),
        ("accepted = [\"bad\\q\"]\nignored = []\n", &["line 3"]),
        (
            "accepted = [{a = \"x\"}]\nignored = []\n",
            &["inline table"],
        ),
        ("accepted = []\nignored = {}\n", &["inline table"]),
        ("accepted = [[\"a\"]]\nignored = []\n", &["nested array"]),
        ("accepted = [1979-05-27]\nignored = []\n", &["not a string"]),
        (
            "accepted = []\nignored = []\nwhen = 1979-05-27\n",
            &["\"when\""],
        ),
    ] {
        let e = read(body).unwrap_err();
        for needle in needles {
            assert!(
                e.message.contains(needle),
                "{body:?} lacks {needle:?}: {}",
                e.message
            );
        }
    }
    let e = WordListsDocument::from_text(
        "format = \"pangloss-word-lists/v2\"\nformat = \"x\"\nlanguage = \"s\"\naccepted = []\nignored = []\n",
    )
    .unwrap_err();
    assert!(
        e.message.contains("\"format\"") && e.message.contains("twice"),
        "{}",
        e.message
    );
}

#[test]
fn the_reader_accepts_every_toml_spelling_of_the_same_lists() {
    let want = read("accepted = [\"a\", \"b\"]\nignored = [\"c\"]\n").unwrap();
    for body in [
        "accepted = [\"a\", \"b\",]\nignored = [\"c\",]\n",
        "accepted = [ # open\n  \"a\", # one\n  # whole-line comment\n\n  'b',\n  # before close\n]\nignored = [\n  \"\"\"c\"\"\"\n]\n",
        "accepted = ['a', '''b''']\nignored = ['c']\n",
        "\"accepted\" = [\"a\", \"\\u0062\"]\n'ignored' = [\"c\"]\n",
        "ignored = [\"c\"] # trailing\n# lead\naccepted = [\"b\", \"a\"]",
        "accepted = [\"a\",\r\n \"b\"\r\n]\r\nignored = [\"c\"]\r\n",
    ] {
        assert_eq!(read(body).unwrap(), want, "{body:?}");
    }
    let multi = WordListsDocument::from_text(
        "format = \"\"\"pangloss-word-lists/v2\"\"\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n",
    )
    .unwrap();
    assert_eq!(multi.language, "swh");
}

#[test]
fn literal_strings_escapes_and_a_missing_final_newline_are_read() {
    let d = read("accepted = ['kit', \"caf\\u00e9\"]\nignored = []").unwrap();
    assert_eq!(d.accepted, ["cafe\u{301}", "kit"]);
}

#[test]
fn syntax_and_shape_refusals_emit_1_based_line_and_scalar_column_while_semantic_refusals_omit_them()
{
    // Combining mark `e\u{0301}` counts as 2 Unicode scalar values (1 for `e`, 1 for U+0301).
    let line3 = "accepted = [\"e\u{0301}\", 1]\nignored = []\n";
    let err = read(line3).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(19));
    assert!(
        err.message.contains("at line 3, column 19"),
        "{}",
        err.message
    );

    // Non-BMP emoji counts as 1 Unicode scalar value (not 2 UTF-16 units, not 4 UTF-8 bytes).
    let emoji = "accepted = [\"\u{1f600}\", 1]\nignored = []\n";
    let err = read(emoji).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(18));

    // Leading UTF-8 BOM is stripped before line/column counting.
    let bom = "\u{feff}{\"bad\": 1}";
    let err = WordListsDocument::from_text(bom).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(1));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(1));

    // CRLF line endings count lines on `\n` identically to LF.
    let crlf = "format = \"pangloss-word-lists/v2\"\r\nlanguage = \"swh\"\r\naccepted = [\"e\u{0301}\", 1]\r\nignored = []\r\n";
    let err = WordListsDocument::from_text(crlf).unwrap_err();
    assert_eq!(err.fields.get("line").and_then(|v| v.as_u64()), Some(3));
    assert_eq!(err.fields.get("column").and_then(|v| v.as_u64()), Some(19));

    // Semantic / whole-document refusals omit `line` and `column`.
    for text in [
        "language = \"swh\"\naccepted = []\nignored = []\n",
        "format = \"pangloss-word-lists/v1\"\nlanguage = \"swh\"\naccepted = []\nignored = []\n",
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = []\n",
        "format = \"pangloss-word-lists/v2\"\nlanguage = \" \"\naccepted = []\nignored = []\n",
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\"a b\"]\nignored = []\n",
        "format = \"pangloss-word-lists/v2\"\nlanguage = \"swh\"\naccepted = [\"dup\"]\nignored = [\"dup\"]\n",
    ] {
        let err = WordListsDocument::from_text(text).unwrap_err();
        assert!(
            !err.fields.contains_key("line") && !err.fields.contains_key("column"),
            "semantic refusal should omit line/column for {text:?}: {err:?}"
        );
    }
}

#[test]
fn accept_without_suggest_and_overrides_round_trip_and_validate() {
    let base = doc(&["kitabu"], &["Bwana"]).unwrap();
    let base_text = base.to_file_text();
    assert!(!base_text.contains("accept_without_suggest"));
    assert!(!base_text.contains("[overrides]"));

    let full = doc(&["kitabu"], &["Bwana"])
        .unwrap()
        .with_accept_without_suggest(["caf\u{e9}", "cafe\u{301}", "nosh"])
        .unwrap()
        .with_overrides([("teh", "the"), ("caf\u{e9}", "cafe\u{301}")])
        .unwrap();
    assert_eq!(full.accept_without_suggest, ["cafe\u{301}", "nosh"]);
    assert_eq!(
        full.overrides.get("cafe\u{301}").map(String::as_str),
        Some("cafe\u{301}")
    );
    assert_eq!(full.overrides.get("teh").map(String::as_str), Some("the"));
    let text = full.to_file_text();
    assert!(text.contains("accept_without_suggest = ["));
    assert!(text.contains("[overrides]"));
    let reparsed = WordListsDocument::from_text(&text).unwrap();
    assert_eq!(reparsed, full);
    assert_ne!(full.sha256(), base.sha256());

    let only_no_sugg = doc(&[], &[])
        .unwrap()
        .with_accept_without_suggest(["quiet"])
        .unwrap();
    assert!(!only_no_sugg.is_empty());
    let only_ov = doc(&[], &[])
        .unwrap()
        .with_overrides([("teh", "the")])
        .unwrap();
    assert!(!only_ov.is_empty());
    assert!(doc(&[], &[]).unwrap().is_empty());

    // Disjointness across all three lists.
    assert!(doc(&["dup"], &[])
        .unwrap()
        .with_accept_without_suggest(["dup"])
        .unwrap_err()
        .message
        .contains("both"));
    assert!(doc(&[], &["dup"])
        .unwrap()
        .with_accept_without_suggest(["dup"])
        .unwrap_err()
        .message
        .contains("both"));
    assert!(doc(&["caf\u{e9}"], &[])
        .unwrap()
        .with_accept_without_suggest(["cafe\u{301}"])
        .unwrap_err()
        .message
        .contains("both"));

    // Invalid entries in accept_without_suggest and overrides.
    assert!(doc(&[], &[])
        .unwrap()
        .with_accept_without_suggest(["two words"])
        .is_err());
    assert!(doc(&[], &[])
        .unwrap()
        .with_accept_without_suggest([""])
        .is_err());
    assert!(doc(&[], &[]).unwrap().with_overrides([("", "ok")]).is_err());
    assert!(doc(&[], &[])
        .unwrap()
        .with_overrides([("ok", "two words")])
        .is_err());
    assert!(
        read("accepted = []\nignored = []\naccept_without_suggest = \"x\"\n")
            .unwrap_err()
            .message
            .contains("array of strings")
    );
    assert!(read("accepted = []\nignored = []\n[overrides]\nteh = 1\n")
        .unwrap_err()
        .message
        .contains("a string"));
    assert!(read(
        "accepted = []\nignored = []\n[overrides]\n\"caf\u{e9}\" = \"a\"\n\"cafe\u{301}\" = \"b\"\n"
    )
    .unwrap_err()
    .message
    .contains("twice"));
}
