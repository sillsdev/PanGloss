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

#[test]
fn the_reader_refuses_an_unknown_member_format_or_empty_language() {
    let read = WordListsDocument::from_text;
    assert!(read(
        r#"{"format":"pangloss-word-lists/v1","language":"swh","accepted":[],"ignored":[],"x":1}"#
    )
    .is_err());
    assert!(read(
        r#"{"format":"pangloss-word-lists/v2","language":"swh","accepted":[],"ignored":[]}"#
    )
    .unwrap_err()
    .message
    .contains("v2"));
    assert!(read(
        r#"{"format":"pangloss-word-lists/v1","language":" ","accepted":[],"ignored":[]}"#
    )
    .is_err());
    assert!(read(r#"{"format":"pangloss-word-lists/v1","language":"swh","accepted":[]}"#).is_err());
    assert!(read("not json").unwrap_err().message.contains("not JSON"));
}

#[test]
fn the_file_text_reads_back_to_the_same_document() {
    let d = doc(&["kitabu"], &["Bwana"]).unwrap();
    assert!(d.to_file_text().ends_with("}\n"));
    assert_eq!(WordListsDocument::from_text(&d.to_file_text()).unwrap(), d);
}

#[test]
fn an_empty_document_is_valid() {
    assert!(doc(&[], &[]).unwrap().accepted.is_empty());
}

#[test]
fn another_version_with_another_shape_names_both_versions() {
    let e =
        WordListsDocument::from_text(r#"{"format":"pangloss-word-lists/v2","lists":{"swh":[]}}"#)
            .unwrap_err();
    assert!(
        e.message.contains("v2") && e.message.contains("v1"),
        "{}",
        e.message
    );
    let e = WordListsDocument::from_text(r#"{"language":"swh"}"#).unwrap_err();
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
