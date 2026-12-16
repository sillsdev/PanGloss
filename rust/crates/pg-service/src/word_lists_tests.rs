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
fn the_reader_refuses_other_toml_shapes_with_a_position() {
    for (body, needle) in [
        ("accepted = [1]\nignored = []\n", "line 3"),
        ("accepted = []\nignored = \"x\"\n", "an array of strings"),
        ("accepted = []\nignored = []\n[t]\n", "a table"),
        ("accepted = []\nignored = []\na.b = 1\n", "a dotted key"),
        ("accepted = []\naccepted = []\nignored = []\n", "twice"),
        ("accepted = [\"a\"\nignored = []\n", "line"),
        ("accepted = [\"bad\\q\"]\nignored = []\n", "line 3"),
    ] {
        let e = read(body).unwrap_err();
        assert!(e.message.contains(needle), "{body:?}: {}", e.message);
    }
}

#[test]
fn literal_strings_escapes_and_a_missing_final_newline_are_read() {
    let d = read("accepted = ['kit', \"caf\\u00e9\"]\nignored = []").unwrap();
    assert_eq!(d.accepted, ["cafe\u{301}", "kit"]);
}
