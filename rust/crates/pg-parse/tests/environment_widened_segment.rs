//! A rewrite environment reads a segment that analysis has already widened. The grammar is invented.

use pg_parse::Morpher;

const TWO_CHANGED_VOWELS: &str =
    include_str!("data/environment-widened-segment/two-changed-vowels.xml");

/// `V -> k / _ V* x` changes both vowels of `iixk`, so un-applying the second change reads the first one's widened segment as a `V`.
#[test]
fn an_environment_reads_a_segment_analysis_has_widened() {
    let grammar =
        std::sync::Arc::new(pg_grammar::load(TWO_CHANGED_VOWELS).expect("probe grammar loads"));
    let morpher = Morpher::new(grammar, usize::MAX);
    let analyses: Vec<String> = morpher
        .parse_word("kkxk")
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    assert_eq!(analyses, ["ROOT+INNER+OUTER"]);
}
