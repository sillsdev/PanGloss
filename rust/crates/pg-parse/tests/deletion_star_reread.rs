//! Divergence 141: a compound member that takes a restored deletion beside its captured span is looked up with it (#1247). The grammars are invented.

use pg_parse::Morpher;

const COMPOUND: &str = include_str!("data/deletion-star/compound-star-reread.xml");
const FIXED_PARTS: &str = include_str!("data/deletion-star/compound-star-fixed-parts.xml");
const OPEN_MEMBER: &str = include_str!("data/deletion-star/compound-star-open-member.xml");
const LEADING: &str = include_str!("data/deletion-star/compound-star-lead.xml");
const TWO_TARGETS: &str = include_str!("data/deletion-star/compound-star-two-targets.xml");
const COPIED_HEAD: &str =
    include_str!("data/deletion-star/compound-star-two-targets-copied-head.xml");
const MERGED_RUN: &str = include_str!("data/deletion-star/affix-star-merged-run.xml");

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

/// Two rules delete different segments, so the star read again cannot spell `tpt`; the part is left open to any segment instead.
#[test]
fn a_member_reading_again_after_two_deletions_keeps_any_segment_the_rules_could_delete() {
    assert_eq!(analyses(TWO_TARGETS, "p"), ["P", "P+TPT"]);
}

/// The same two deletions, with a last part of any length that only reads a restored segment again.
#[test]
fn an_unbounded_part_reading_again_after_two_deletions_keeps_any_segment_the_rules_could_delete() {
    let part = |body: &str| format!("<PhoneticSequence id=\"r0n2\">{body}</PhoneticSequence>");
    let one = r#"<SimpleContext naturalClass="ncany"/>"#;
    let open =
        format!(r#"<OptionalSegmentSequence min="1" max="-1">{one}</OptionalSegmentSequence>"#);
    let grammar = TWO_TARGETS.replace(&part(one), &part(&open));
    assert_ne!(grammar, TWO_TARGETS);
    assert_eq!(analyses(&grammar, "p"), ["P", "P+TPT"]);
}

/// Two deletions and a head copied twice: the non-head is still found by its captured span, with restored segments of both kinds around it.
#[test]
fn a_first_member_is_found_by_its_capture_where_two_segments_were_restored() {
    assert_eq!(analyses(COPIED_HEAD, "pat"), ["PA+T"]);
}

/// An affix copies one segment twice and two unbounded runs once, as one captured run that only reads the restored `t` again; the run is that segment, so the longest root is reached.
#[test]
fn an_unbounded_run_reading_the_restored_segment_again_is_not_empty() {
    assert_eq!(analyses(MERGED_RUN, "t"), ["AFF0+TTT", "T", "TT", "TTT"]);
}

/// Adding a second deletion rule that restores a different segment beside `t*` must not hide the reread of `t*`.
#[test]
fn an_unbounded_run_reading_the_restored_segment_again_beside_another_deletion_is_not_empty() {
    let del_p = r#"<PhonologicalRule id="d1" multipleApplicationOrder="leftToRightIterative"><Name>d1</Name><PhoneticInput><PhoneticSequence><Segment segment="c_p"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput/><Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
    let xml = MERGED_RUN
        .replace(
            "</PhonologicalRuleDefinitions>",
            &format!("{del_p}</PhonologicalRuleDefinitions>"),
        )
        .replace(r#"phonologicalRules="d0""#, r#"phonologicalRules="d0 d1""#);
    assert_ne!(xml, MERGED_RUN);
    assert_eq!(analyses(&xml, "t"), ["AFF0+TTT", "T", "TT", "TTT"]);
}

struct NoopRecorder;

impl pg_rules::observations::Recorder for NoopRecorder {
    fn record(&self, _decision: pg_rules::observations::Decision<'_>) {}
}

#[test]
fn observed_parse_spends_the_steps_of_an_ordinary_one_beside_two_deletions() {
    let del_p = r#"<PhonologicalRule id="d1" multipleApplicationOrder="leftToRightIterative"><Name>d1</Name><PhoneticInput><PhoneticSequence><Segment segment="c_p"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput/><Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
    let xml = MERGED_RUN
        .replace(
            "</PhonologicalRuleDefinitions>",
            &format!("{del_p}</PhonologicalRuleDefinitions>"),
        )
        .replace(r#"phonologicalRules="d0""#, r#"phonologicalRules="d0 d1""#);
    for (gxml, word) in [(&xml[..], "t"), (TWO_TARGETS, "p")] {
        let grammar = std::sync::Arc::new(pg_grammar::load(gxml).expect("probe grammar loads"));
        let parser = Morpher::new(grammar, usize::MAX);
        let options = pg_parse::ParseOptions::default();
        let plain = parser.parse_word_opts(word, &options);
        let run = pg_parse::ParseRun::default().observer(&NoopRecorder);
        let observed = parser.parse_word_run(word, &options, &run).0;
        assert_eq!(plain.analyses, observed.analyses);
        assert_eq!(plain.work_steps, observed.work_steps);
    }
}

const TWO_SLOTS: &str = include_str!("data/deletion-star/required-slots-one-star-two-slots.xml");
const TWO_SLOTS_AFTER_VOWEL: &str =
    include_str!("data/deletion-star/required-slots-one-star-two-slots-after-vowel.xml");

/// `a+y+xa` surfaces as `aa`: both required slots take their deleted segment from the one restored place, so the required-slot look-ahead must let one star serve both.
#[test]
fn two_required_slots_may_share_one_restored_place() {
    assert_eq!(analyses(TWO_SLOTS, "aa"), ["ROOT+INNER+OUTER"]);
}

/// `t+iy+y` surfaces as `ti`: the outer slot's whole material and the end of the inner one's are restored at one place.
#[test]
fn an_inner_slot_may_end_at_the_restored_place_the_outer_slot_used() {
    assert_eq!(analyses(TWO_SLOTS_AFTER_VOWEL, "ti"), ["ROOT+INNER+OUTER"]);
}
