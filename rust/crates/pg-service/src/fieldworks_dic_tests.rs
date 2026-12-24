use super::*;

const DIC: &str = "3\nXXPatternWordDoNotDeleteXX/C\nchenchihi\nembunduki/C\nna\\/me po:n\n";

fn words(text: &str) -> Vec<String> {
    parse_dic(text).expect("a dictionary").words
}

#[test]
fn reads_the_words_dropping_count_placeholder_flags_and_morphology() {
    assert_eq!(words(DIC), ["chenchihi", "embunduki", "na/me"]);
}

#[test]
fn a_file_holding_only_the_placeholder_is_no_words() {
    assert!(words("1\nXXPatternWordDoNotDeleteXX/C\n").is_empty());
}

#[test]
fn crlf_bom_blank_lines_and_comments_are_skipped() {
    let text = "\u{feff}2\r\nXXPatternWordDoNotDeleteXX\r\n# note\r\n\r\n  kitabu  \r\n";
    assert_eq!(words(text), ["kitabu"]);
}

#[test]
fn only_line_zero_is_a_count() {
    assert_eq!(words("2\nXXPatternWordDoNotDeleteXX\n42\n"), ["42"]);
}

#[test]
fn a_leading_slash_or_a_lone_backslash_gives_no_word() {
    assert_eq!(
        words("1\nXXPatternWordDoNotDeleteXX\n/abc\n\\\nok\\\n"),
        ["ok"]
    );
}

#[test]
fn an_escaped_slash_is_part_of_the_word() {
    assert_eq!(words("1\nXXPatternWordDoNotDeleteXX\na\\/b/F\n"), ["a/b"]);
}

#[test]
fn an_escaped_space_entry_is_skipped_and_counted() {
    let got = parse_dic("2\nXXPatternWordDoNotDeleteXX\na\\ b\nplain\n").unwrap();
    assert_eq!(got.words, ["plain"]);
    assert_eq!(got.skipped.len(), 1);
    assert_eq!(
        (got.skipped[0].line, got.skipped[0].reason),
        (3, "whitespace")
    );
}

#[test]
fn nfc_and_nfd_spellings_are_one_word_stored_as_nfd() {
    let got = words("2\nXXPatternWordDoNotDeleteXX\ncaf\u{e9}\ncafe\u{301}\n");
    assert_eq!(got, ["cafe\u{301}"]);
}

#[test]
fn u0085_ends_no_word_but_is_not_a_word_character_either() {
    // vern kept `a\u{85}b`; an entry holds no white space (U+0085 counts), so it is left out and counted.
    let got = parse_dic("1\nXXPatternWordDoNotDeleteXX\na\u{85}b\nok\n").unwrap();
    assert_eq!(got.words, ["ok"]);
    assert_eq!(got.skipped.len(), 1);
    assert_eq!(
        (got.skipped[0].line, got.skipped[0].reason),
        (3, "whitespace")
    );
}

#[test]
fn text_that_is_no_dictionary_is_refused() {
    assert_eq!(parse_dic(""), Err(DicError::Empty));
    assert_eq!(parse_dic(" \r\n\n"), Err(DicError::Empty));
    assert_eq!(parse_dic("12\0ab\n"), Err(DicError::Binary));
    assert_eq!(
        parse_dic("# only a comment\n"),
        Err(DicError::NotADictionary)
    );
}

#[test]
fn a_single_bare_word_is_a_dictionary_without_a_count() {
    assert_eq!(words("kitabu\n"), ["kitabu"]);
}

#[test]
fn turns_a_dictionary_id_into_a_tag() {
    assert_eq!(dictionary_tag_of("fil_Latn_PH"), "fil-Latn-PH");
    assert_eq!(dictionary_tag_of("x_kal"), "x-kal");
}

#[test]
fn chains_a_tag_from_specific_to_general() {
    assert_eq!(tag_chain("fil-Latn-PH"), ["fil-Latn-PH", "fil-Latn", "fil"]);
}

#[test]
fn a_tag_whose_language_is_named_after_x_is_not_shortened_past_that_name() {
    for primary in ["qaa", "qtz", "mis", "mul", "und", "QAA"] {
        let tag = format!("{primary}-x-abc");
        assert_eq!(tag_chain(&tag), std::slice::from_ref(&tag));
        assert_eq!(tag_chain(primary), [primary]);
    }
    assert_eq!(tag_chain("x-abc"), ["x-abc"]);
    assert_eq!(
        tag_chain("qaa-Latn-X-abc-PH"),
        ["qaa-Latn-X-abc-PH", "qaa-Latn-X-abc"]
    );
    assert_eq!(tag_chain("qaa-Latn"), ["qaa-Latn"]);
    for tag in ["qua-x-abc", "fil-x-abc"] {
        assert_eq!(tag_chain(tag).len(), 3, "{tag}");
    }
    assert_eq!(dictionary_file_for("qaa-x-abc", &["qaa.dic"]), None);
    assert_eq!(
        dictionary_file_for("qaa-x-abc", &["qaa.dic", "qaa_x_abc.dic"]),
        Some("qaa_x_abc.dic")
    );
}

#[test]
fn picks_the_file_of_a_language_ignoring_case_and_other_files() {
    let files = [
        "fil_Latn_PH.dic",
        "fil.dic",
        "ngq.aff",
        "ngq.dic",
        "SEH.dic",
    ];
    assert_eq!(
        dictionary_file_for("fil-Latn-PH", &files),
        Some("fil_Latn_PH.dic")
    );
    assert_eq!(dictionary_file_for("fil-Latn", &files), Some("fil.dic"));
    assert_eq!(dictionary_file_for("seh", &files), Some("SEH.dic"));
    assert_eq!(dictionary_file_for("swh", &files), None);
    assert_eq!(dictionary_file_for("ngq", &["ngq.aff"]), None);
}

#[test]
fn finds_appdata_hunspell_only_on_windows() {
    assert_eq!(
        default_dictionary_dir(true, Some("C:\\Users\\u\\AppData\\Roaming")),
        Some(Path::new("C:\\Users\\u\\AppData\\Roaming").join("hunspell"))
    );
    assert_eq!(default_dictionary_dir(false, Some("x")), None);
    assert_eq!(default_dictionary_dir(true, None), None);
}

#[test]
fn a_skipped_entry_names_its_line_and_text() {
    let got = parse_dic("2\nXXPatternWordDoNotDeleteXX\n\nok\na\\ b\n").unwrap();
    assert_eq!(
        got.skipped,
        [SkippedEntry {
            line: 5,
            entry: "a b".to_string(),
            reason: "whitespace"
        }]
    );
}

#[test]
fn two_files_with_one_tag_pick_the_later_name() {
    assert_eq!(
        dictionary_file_for("fil", &["FIL.dic", "fil.dic"]),
        Some("fil.dic")
    );
}
