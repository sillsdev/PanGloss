//! Divergence 141: a compound member that takes a restored deletion beside its captured span is looked up with it (#1247). The grammars are invented.

use pg_parse::Morpher;

const COMPOUND: &str = include_str!("data/deletion-star/compound-star-reread.xml");
const FIXED_PARTS: &str = include_str!("data/deletion-star/compound-star-fixed-parts.xml");
const OPEN_MEMBER: &str = include_str!("data/deletion-star/compound-star-open-member.xml");
const LEADING: &str = include_str!("data/deletion-star/compound-star-lead.xml");

/// Each analysis of `word` as its morpheme ids, sorted, repeats kept.
fn analyses(xml: &str, word: &str) -> Vec<String> {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).expect("probe grammar loads"));
    let morpher = Morpher::new(grammar, usize::MAX);
    let mut ids: Vec<String> = morpher
        .parse_word(word)
        .analyses
        .iter()
        .map(|(ids, _)| ids.clone())
        .collect();
    ids.sort();
    ids
}

/// `pat+t` surfaces as `pa` with both `t` deleted; the compound exists with either member as head, and the second member of each split shares the restored `t`.
#[test]
fn both_compound_orders_share_the_restored_segment() {
    assert_eq!(
        analyses(COMPOUND, "pa"),
        ["PA", "PA+T", "PA+T", "PAT", "PAT+T", "PAT+T"]
    );
}

/// With no root spelled like the captured span alone, the first member `pat` is still reached through the restored `t` after that span.
#[test]
fn a_first_member_ending_at_a_restored_segment_is_not_masked() {
    let without_pa: String = COMPOUND
        .lines()
        .filter(|line| !line.contains("id=\"e_PA\""))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(analyses(&without_pa, "pa"), ["PAT", "PAT+T", "PAT+T"]);
}

/// `ta+p` surfaces as `ap`; the first member begins at the restored `t`.
#[test]
fn a_first_member_beginning_at_a_restored_segment_is_found() {
    assert_eq!(analyses(LEADING, "ap"), ["TA+P", "TA+P"]);
}

/// Both members are fixed segment strings, so the second reads the word-final restored `t` again: the head under one rule, the non-head under the other.
#[test]
fn a_member_reading_the_word_final_restored_segment_again_is_captured() {
    assert_eq!(analyses(FIXED_PARTS, "pa"), ["PA", "PAT", "PAT+T", "PAT+T"]);
}

/// An unbounded member that only re-reads the restored segment is that segment, not an empty member.
#[test]
fn an_unbounded_member_reading_the_restored_segment_again_is_not_empty() {
    assert_eq!(analyses(OPEN_MEMBER, "pa"), ["PA", "PAT", "PATT", "PATT+T"]);
}
