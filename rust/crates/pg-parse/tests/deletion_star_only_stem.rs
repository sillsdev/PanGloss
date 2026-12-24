//! Divergence 141: a stem that is nothing but the deletion star its suffix also reads. The grammars are invented.

use pg_parse::Morpher;

const CASES: [(&str, &str); 4] = [
    (
        "with a second deletion, segments",
        include_str!("data/star-only-stem/root-deleted-beside-suffix-segments.xml"),
    ),
    (
        "with a second deletion, features",
        include_str!("data/star-only-stem/root-deleted-beside-suffix-features.xml"),
    ),
    (
        "one deletion, segments",
        include_str!("data/star-only-stem/root-deleted-beside-suffix-one-rule-segments.xml"),
    ),
    (
        "one deletion, features",
        include_str!("data/star-only-stem/root-deleted-beside-suffix-one-rule-features.xml"),
    ),
];

/// `i` + `-it` surfaces as `t`, both `i`s deleted: the root and the suffix read the one restored `i`.
#[test]
fn a_root_deleted_whole_beside_a_suffix_is_read_from_the_suffix_star() {
    for (case, xml) in CASES {
        let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
        let morpher = Morpher::new(grammar, usize::MAX);
        let analyses: Vec<String> = morpher
            .parse_word("t")
            .analyses
            .iter()
            .map(|(ids, _)| ids.clone())
            .collect();
        assert_eq!(analyses, ["ROOT+IT"], "{case}");
    }
}
