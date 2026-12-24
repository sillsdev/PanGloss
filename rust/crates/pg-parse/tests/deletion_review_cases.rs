//! Divergence 141: readings that lean on a restored segment the derivation does not need, which a filter on deletion un-application must keep. The grammars are invented.

use pg_parse::Morpher;

/// Grammar, word and every analysis it has, as sorted morpheme ids.
const CASES: &[(&str, &str, &[&str])] = &[
    (
        include_str!("data/deletion-review/optional-left-environment-bare-root-segments.xml"),
        "ak",
        &["at"],
    ),
    (
        include_str!("data/deletion-review/optional-left-environment-bare-root-features.xml"),
        "ak",
        &["at"],
    ),
    (
        include_str!("data/deletion-review/optional-left-environment-deleting-segments.xml"),
        "aa",
        &["ata"],
    ),
    (
        include_str!("data/deletion-review/optional-left-environment-deleting-features.xml"),
        "aa",
        &["ata"],
    ),
    (
        include_str!("data/deletion-review/two-required-slots-segments.xml"),
        "t",
        &["t+-a_t0x0+-ay_t1x0"],
    ),
    (
        include_str!("data/deletion-review/two-required-slots-features.xml"),
        "t",
        &["t+-a_t0x0+-ay_t1x0"],
    ),
    (
        include_str!("data/deletion-review/two-required-slots-right-to-left-segments.xml"),
        "t",
        &["t+-a_t0x0+-ay_t1x0", "ta+-a_t0x0+-ay_t1x0"],
    ),
    (
        include_str!("data/deletion-review/two-required-slots-right-to-left-features.xml"),
        "t",
        &["t+-a_t0x0+-ay_t1x0", "ta+-a_t0x0+-ay_t1x0"],
    ),
    (
        include_str!("data/deletion-review/optional-vowel-after-deleted-trigger-segments.xml"),
        "i",
        &["ik+-y_t0x0"],
    ),
    (
        include_str!("data/deletion-review/optional-vowel-after-deleted-trigger-features.xml"),
        "i",
        &["ik+-y_t0x0"],
    ),
    (
        include_str!("data/deletion-review/root-deleted-by-class-rule-segments.xml"),
        "t",
        &["i+-it_m0"],
    ),
    (
        include_str!("data/deletion-review/root-deleted-by-class-rule-features.xml"),
        "t",
        &["i+-it_m0"],
    ),
    (
        include_str!("data/deletion-review/root-deleted-with-two-suffix-slots-segments.xml"),
        "t",
        &["i+-it_m0"],
    ),
    (
        include_str!("data/deletion-review/root-deleted-with-two-suffix-slots-features.xml"),
        "t",
        &["i+-it_m0"],
    ),
    (
        include_str!("data/deletion-review/root-partly-deleted-segments.xml"),
        "kt",
        &["ki+-it_m0"],
    ),
    (
        include_str!("data/deletion-review/root-partly-deleted-features.xml"),
        "kt",
        &["ki+-it_m0"],
    ),
];

#[test]
fn every_reading_that_leans_on_a_restored_segment_is_found() {
    for (index, (xml, word, expected)) in CASES.iter().enumerate() {
        let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
        let morpher = Morpher::new(grammar, usize::MAX);
        let mut analyses: Vec<String> = morpher
            .parse_word(word)
            .analyses
            .iter()
            .map(|(ids, _)| ids.clone())
            .collect();
        analyses.sort();
        analyses.dedup();
        assert_eq!(analyses, *expected, "case {index}, word {word}");
    }
}
