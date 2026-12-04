//! Every retained path says why it stopped, from the closed code list in `docs/formats/rejection-trace-v1.md`.

use std::collections::BTreeMap;

use serde_json::Value;

use super::{
    early_root_grammar, event, lexical_pos_clash_grammar, parse, parse_with_search,
    rewrite_grammar, template_grammar, AMBIGUOUS_ROOTLESS_WORD, GRAMMAR,
};

const FULL: &[&str] = &["--trace-max-paths", "64", "--trace-max-events", "512"];

/// A grammar whose only template wants nouns, tried by a word the verb rules have already made a verb.
pub(super) fn noun_route_grammar() -> String {
    template_grammar()
        .replace(
            "</PartsOfSpeech>",
            r#"<PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>"#,
        )
        .replace(
            r#"<AffixTemplate requiredPartsOfSpeech="posV">"#,
            r#"<AffixTemplate requiredPartsOfSpeech="posN">"#,
        )
}

fn by_id<'a>(records: &'a [Value], kind: &str, key: &str) -> BTreeMap<u64, &'a Value> {
    records
        .iter()
        .filter(|record| record["type"] == kind)
        .map(|record| (record[key].as_u64().unwrap(), record))
        .collect()
}

/// The paths that are neither accepted nor an ancestor, with the stop event each names.
fn stopped_paths(records: &[Value]) -> Vec<(&Value, &Value)> {
    let events = by_id(records, "event", "eventId");
    records
        .iter()
        .filter(|record| record["type"] == "path")
        .filter(|path| !matches!(path["outcome"].as_str(), Some("accepted" | "intermediate")))
        .map(|path| {
            let stop = path["firstRejectEventId"]
                .as_u64()
                .unwrap_or_else(|| panic!("path without a stop event: {path}"));
            let event = events
                .get(&stop)
                .unwrap_or_else(|| panic!("stop event {stop} is not in the trace: {path}"));
            assert_eq!(event["pathId"], path["pathId"]);
            assert!(!event["reason"].as_str().unwrap().is_empty());
            (path, *event)
        })
        .collect()
}

#[test]
fn every_retained_path_names_its_stop_event() {
    let template = template_grammar();
    let cases = [
        parse(GRAMMAR, "kib", FULL),
        parse(GRAMMAR, "kibes", FULL),
        parse(GRAMMAR, "zzz", FULL),
        parse(&rewrite_grammar(), "kib", FULL),
        parse(&template, "kib", FULL),
        parse(&template, "kibes", FULL),
        parse(&lexical_pos_clash_grammar(), "kibes", FULL),
        parse(&early_root_grammar(), AMBIGUOUS_ROOTLESS_WORD, FULL),
    ];
    let mut stopped = 0;
    for records in &cases {
        stopped += stopped_paths(records).len();
    }
    assert!(
        stopped > 20,
        "the fixtures retained only {stopped} stopped paths"
    );
}

#[test]
fn an_observation_is_observed_and_points_at_its_event() {
    let records = parse(&template_grammar(), "kib", FULL);
    let observed: Vec<_> = stopped_paths(&records)
        .into_iter()
        .filter(|(path, _)| path["outcome"] == "observed")
        .collect();
    assert!(!observed.is_empty());
    assert!(observed.iter().all(|(_, event)| event["kind"] == "observe"));
}

#[test]
fn a_spent_work_budget_cuts_a_path_and_names_the_budget() {
    let cut = (4..400usize)
        .step_by(4)
        .map(|cap| parse_with_search(GRAMMAR, "kibes", &["--work-cap", &cap.to_string()], FULL))
        .find(|records| records.iter().any(|r| r["reason"] == "budget"))
        .expect("some work cap cuts a path");
    let budget = event(&cut, "budget", "none");
    assert_eq!(budget["kind"], "cut");
    assert_eq!(budget["stage"], "search");
    let path = cut
        .iter()
        .find(|r| r["type"] == "path" && r["pathId"] == budget["pathId"])
        .unwrap();
    assert_eq!(path["outcome"], "cut");
    assert_eq!(path["firstRejectEventId"], budget["eventId"]);
    stopped_paths(&cut);
}

#[test]
fn a_spent_word_memory_ceiling_cuts_a_path_and_names_the_cap() {
    let cut = parse_with_search(
        &early_root_grammar(),
        AMBIGUOUS_ROOTLESS_WORD,
        &["--word-mem-cap-mib", "1"],
        FULL,
    );
    let capped = event(&cut, "path_cap", "none");
    assert_eq!(capped["kind"], "cut");
    let path = cut
        .iter()
        .find(|r| r["type"] == "path" && r["pathId"] == capped["pathId"])
        .unwrap();
    assert_eq!(path["outcome"], "cut");
    stopped_paths(&cut);
}

#[test]
fn a_noun_route_that_cannot_be_taken_is_named() {
    let records = parse(&noun_route_grammar(), "kib", FULL);
    let declined = event(&records, "template_ineligible", "synthesis");
    let path = records
        .iter()
        .find(|r| r["type"] == "path" && r["pathId"] == declined["pathId"])
        .unwrap();
    assert_eq!(path["outcome"], "observed");
    assert_eq!(path["route"]["names"], serde_json::json!(["n"]));
    assert_eq!(declined["operands"]["clause"], "syntactic");
    stopped_paths(&records);
}

#[test]
fn an_allomorph_that_fails_validity_is_a_rejection_with_a_code() {
    let records = parse(GRAMMAR, "kibuton", FULL);
    let rejected = event(&records, "validity_rejected", "synthesis");
    assert_eq!(rejected["kind"], "reject");
    assert_eq!(rejected["stage"], "validity");
    stopped_paths(&records);
}

fn rule(id: &str, tag: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="p" outputPartOfSpeech="p"><Name>{id}</Name>
        <MorphologicalSubrules><MorphologicalSubrule><MorphologicalInput><PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="nc" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{tag}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>"#
    )
}

/// A stratum whose final template is refused in analysis once the ordinary rule has applied.
fn final_policy_grammar() -> String {
    format!(
        r#"<HermitCrabInput><Language><Name>FinalPolicy</Name>
      <PartsOfSpeech><PartOfSpeech id="p"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions>
        <SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses><SegmentNaturalClass id="nc"><Name>Any</Name><Segment segment="cm" /><Segment segment="ct" /><Segment segment="co" /></SegmentNaturalClass></NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mrO">
        <Name>S</Name><MorphologicalRuleDefinitions>{}{}</MorphologicalRuleDefinitions>
        <AffixTemplates><AffixTemplate id="tpl" final="true"><Name>Tpl</Name><Slot morphologicalRules="mrT" /></AffixTemplate></AffixTemplates>
        <LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><MorphemeId>E</MorphemeId><Allomorphs><Allomorph id="a"><PhoneticShape>m</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#,
        rule("mrT", "t"),
        rule("mrO", "o"),
    )
}

#[test]
fn a_final_template_refused_by_policy_is_named_in_analysis() {
    let records = parse(&final_policy_grammar(), "mot", FULL);
    let refused = event(&records, "template_ineligible", "analysis");
    assert_eq!(refused["operands"]["clause"], "final_policy");
    stopped_paths(&records);
}

pub(super) fn tuple_fixtures() -> Vec<Vec<Value>> {
    vec![
        parse(&noun_route_grammar(), "kib", FULL),
        parse(GRAMMAR, "kibuton", FULL),
        parse(&final_policy_grammar(), "mot", FULL),
        parse_with_search(GRAMMAR, "kibes", &["--work-cap", "40"], FULL),
        parse_with_search(
            &early_root_grammar(),
            AMBIGUOUS_ROOTLESS_WORD,
            &["--word-mem-cap-mib", "1"],
            FULL,
        ),
    ]
}
