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

const DEL_P: &str = r#"<PhonologicalRule id="d1" multipleApplicationOrder="leftToRightIterative"><Name>d1</Name><PhoneticInput><PhoneticSequence><Segment segment="c_p"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput/><Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
const DEL_A: &str = r#"<PhonologicalRule id="d2" multipleApplicationOrder="leftToRightIterative"><Name>d2</Name><PhoneticInput><PhoneticSequence><Segment segment="c_a"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput/><Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;

fn with_del_p(xml: &str) -> String {
    let out = xml
        .replace(
            "</PhonologicalRuleDefinitions>",
            &format!("{DEL_P}</PhonologicalRuleDefinitions>"),
        )
        .replace(r#"phonologicalRules="d0""#, r#"phonologicalRules="d0 d1""#);
    assert_ne!(out, xml);
    out
}

fn with_del_p_and_a(xml: &str) -> String {
    let out = with_del_p(xml)
        .replace(
            "</PhonologicalRuleDefinitions>",
            &format!("{DEL_A}</PhonologicalRuleDefinitions>"),
        )
        .replace(
            r#"phonologicalRules="d0 d1""#,
            r#"phonologicalRules="d0 d1 d2""#,
        );
    assert_ne!(out, xml);
    out
}

fn with_roots(xml: &str, entries: &[(&str, &str)]) -> String {
    let defs: String = entries
        .iter()
        .map(|(id, shape)| {
            format!(
                r#"<LexicalEntry id="e_{shape}" partOfSpeech="posN"><Allomorphs><Allomorph id="x_{shape}"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{id}</MorphemeId></LexicalEntry>"#
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let start = xml.find("<LexicalEntries>").expect("LexicalEntries start");
    let end = xml.find("</LexicalEntries>").expect("LexicalEntries end");
    format!(
        "{}<LexicalEntries>\n{defs}</LexicalEntries>{}",
        &xml[..start],
        &xml[end + "</LexicalEntries>".len()..]
    )
}

/// Adding a second deletion rule that restores a different segment beside `t*` must not hide the reread of `t*`.
#[test]
fn an_unbounded_run_reading_the_restored_segment_again_beside_another_deletion_is_not_empty() {
    let xml = with_del_p(MERGED_RUN);
    assert_eq!(analyses(&xml, "t"), ["AFF0+TTT", "T", "TT", "TTT"]);
}

/// Merged unbounded `r0h1=t+ r0h2=p+` re-reads `t*` and consumes `p*`: the raw span is `[p*]` alone, so both `t*` and `p*` must be kept (#1732).
#[test]
fn merged_unbounded_part_rereading_t_and_consuming_p_keeps_both_stars() {
    let xml = with_roots(
        &with_del_p(MERGED_RUN).replace(
            r#"<PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence>"#,
            r#"<PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_p"/></OptionalSegmentSequence></PhoneticSequence>"#,
        ),
        &[("T", "t"), ("TP", "tp"), ("TTP", "ttp"), ("TTTP", "tttp")],
    );
    assert_eq!(
        analyses(&xml, "t"),
        ["AFF0+TTP", "AFF0+TTTP", "T", "TP", "TTP", "TTTP"]
    );
}

/// Unmerged single part `r0h1=t p` re-reads `t*` and consumes `p*`: the raw span is `[p*]` alone, so both `t*` and `p*` must be kept (#1732).
#[test]
fn unmerged_single_part_rereading_t_and_consuming_p_keeps_both_stars() {
    let base = with_del_p(MERGED_RUN)
        .replace(
            r#"<PhoneticSequence id="r0h1"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence>"#,
            r#"<PhoneticSequence id="r0h1"><Segment segment="c_t"/><Segment segment="c_p"/></PhoneticSequence>"#,
        )
        .replace(
            r#"<CopyFromInput index="r0h1"/><CopyFromInput index="r0h2"/>"#,
            r#"<CopyFromInput index="r0h1"/>"#,
        );
    let xml = with_roots(&base, &[("T", "t"), ("TP", "tp"), ("TTP", "ttp")]);
    assert_eq!(analyses(&xml, "t"), ["AFF0+TTP", "T", "TP", "TTP"]);
}

/// Bounded merged parts `r0h1=t r0h2=p` re-read `t*` and consume `p*`: the raw span is `[p*]` alone, so both `t*` and `p*` must be kept (#1732).
#[test]
fn bounded_merged_part_rereading_t_and_consuming_p_keeps_both_stars() {
    let base = with_del_p(MERGED_RUN).replace(
        r#"<PhoneticSequence id="r0h1"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence>"#,
        r#"<PhoneticSequence id="r0h1"><Segment segment="c_t"/></PhoneticSequence><PhoneticSequence id="r0h2"><Segment segment="c_p"/></PhoneticSequence>"#,
    );
    let xml = with_roots(&base, &[("T", "t"), ("TP", "tp"), ("TTP", "ttp")]);
    assert_eq!(analyses(&xml, "t"), ["AFF0+TTP", "T", "TP", "TTP"]);
}

/// Compound rule with a copied head claiming `t*` and `n0=t+ p+` re-reading `t*` and consuming `p*` keeps both stars (#1732).
#[test]
fn compound_non_head_rereading_t_and_consuming_p_keeps_both_stars() {
    let compound = r#"<CompoundingRule id="r0" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN"><Name>r0</Name><CompoundingSubrules><CompoundingSubrule><HeadMorphologicalInput><PhoneticSequence id="r0h0"><SimpleContext naturalClass="ncany"/></PhoneticSequence></HeadMorphologicalInput><NonHeadMorphologicalInput><PhoneticSequence id="r0n0"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_p"/></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput><MorphologicalOutput><CopyFromInput index="r0h0"/><CopyFromInput index="r0h0"/><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="r0n0"/></MorphologicalOutput></CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#;
    let base = with_del_p(MERGED_RUN);
    let start = base
        .find("<MorphologicalRuleDefinitions>")
        .expect("mrule start");
    let end = base
        .find("</MorphologicalRuleDefinitions>")
        .expect("mrule end");
    let replaced = format!(
        "{}<MorphologicalRuleDefinitions>\n{compound}</MorphologicalRuleDefinitions>{}",
        &base[..start],
        &base[end + "</MorphologicalRuleDefinitions>".len()..]
    );
    let xml = with_roots(&replaced, &[("T", "t"), ("TP", "tp"), ("TTP", "ttp")]);
    assert_eq!(analyses(&xml, "t"), ["T", "T+TP", "T+TTP", "TP", "TTP"]);
}

/// Featureless grammar with `r0h1=t+ r0h2=p+` re-reading `t*` and consuming `p*` keeps both stars (#1732).
#[test]
fn featureless_merged_part_rereading_t_and_consuming_p_keeps_both_stars() {
    let base = with_del_p(MERGED_RUN)
        .replace(
            r#"<PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence>"#,
            r#"<PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_p"/></OptionalSegmentSequence></PhoneticSequence>"#,
        )
        .replace(
            r#"<PhonologicalFeatureSystem><SymbolicFeature id="fCons"><Name>cons</Name><Symbols><Symbol id="consP">+</Symbol><Symbol id="consM">-</Symbol></Symbols></SymbolicFeature><SymbolicFeature id="fAlv"><Name>alv</Name><Symbols><Symbol id="alvP">+</Symbol><Symbol id="alvM">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>"#,
            "",
        )
        .replace(
            r#"<FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fAlv" symbolValues="alvM"/>"#,
            "",
        )
        .replace(
            r#"<FeatureValue feature="fCons" symbolValues="consM"/><FeatureValue feature="fAlv" symbolValues="alvM"/>"#,
            "",
        )
        .replace(
            r#"<FeatureValue feature="fCons" symbolValues="consP"/><FeatureValue feature="fAlv" symbolValues="alvP"/>"#,
            "",
        )
        .replace(
            r#"<FeatureNaturalClass id="ncany"><Name>any</Name></FeatureNaturalClass>"#,
            r#"<SegmentNaturalClass id="ncany"><Name>any</Name><Segment segment="c_p"/><Segment segment="c_a"/><Segment segment="c_t"/></SegmentNaturalClass>"#,
        );
    let xml = with_roots(&base, &[("T", "t"), ("TP", "tp"), ("TTP", "ttp")]);
    assert_eq!(analyses(&xml, "t"), ["AFF0+TTP", "T", "TP", "TTP"]);
}

/// Three deletions (`t` after `t`, `p` at `#`, `a` at `#`): `r0h1=t+ r0h2=p+` re-reading `t*`, consuming `p*`, and skipping `a*` keeps `t*` and `p*` without accepting `ttpa` (#1732).
#[test]
fn three_deletions_merged_part_rereading_t_and_consuming_p_keeps_both_stars() {
    let base = with_del_p_and_a(MERGED_RUN)
        .replace(
            r#"<LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncAT"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment>"#,
            r#"<LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c_t"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment>"#,
        )
        .replace(
            r#"<PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_t"/></OptionalSegmentSequence></PhoneticSequence>"#,
            r#"<PhoneticSequence id="r0h2"><OptionalSegmentSequence min="1" max="-1"><Segment segment="c_p"/></OptionalSegmentSequence></PhoneticSequence>"#,
        );
    let xml = with_roots(
        &base,
        &[("T", "t"), ("TP", "tp"), ("TTP", "ttp"), ("TTPA", "ttpa")],
    );
    assert_eq!(analyses(&xml, "t"), ["AFF0+TTP", "T", "TP", "TTP"]);
}

struct NoopRecorder;

impl pg_rules::observations::Recorder for NoopRecorder {
    fn record(&self, _decision: pg_rules::observations::Decision<'_>) {}
}

#[test]
fn observed_parse_spends_the_steps_of_an_ordinary_one_beside_two_deletions() {
    let xml = with_del_p(MERGED_RUN);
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
