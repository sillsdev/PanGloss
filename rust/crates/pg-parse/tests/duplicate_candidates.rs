//! Divergence gh-1904: undoing an affix leaves several candidate stems, and none is dropped as a duplicate that accepts a stem of its own. The grammars are invented.
use pg_parse::Morpher;

fn readings(xml: &str, word: &str) -> Vec<String> {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
    let outcome = Morpher::new(grammar, usize::MAX).parse_word(word);
    let mut ids: Vec<String> = outcome
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    ids.sort();
    ids
}

/// `ppqppp` is undone to `(p)p(q)pp(p)`, and the circumfix `p- -p` leaves `p(q)p` and `(q)pp`.
#[test]
fn a_circumfix_leaves_stems_that_differ_only_in_where_a_segment_was_inserted() {
    let xml = include_str!("data/duplicate-candidates/circumfix.xml");
    assert_eq!(readings(xml, "ppqppp"), ["P-P+pqp", "P-P+qpp"]);
}

/// `pqpppp`: the prefix `p-` leaves a longer stem that needs a segment where the shorter one, which alone accepts the root `pp`, does not.
#[test]
fn a_shorter_stem_survives_a_longer_one_that_requires_more() {
    let xml = include_str!("data/duplicate-candidates/prefix.xml");
    assert_eq!(readings(xml, "pqpppp"), ["p-p+pp"]);
}
