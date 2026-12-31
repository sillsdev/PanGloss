//! Every retained path says why it stopped, from the closed code list in `docs/formats/rejection-trace-v1.md`.

use std::collections::BTreeMap;

use serde_json::{json, Value};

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

/// A noun compounding rule whose first member must be a bare root, and a plural suffix that makes `kibes`, which is not one.
fn compound_grammar() -> String {
    include_str!("../../../pg-parse/tests/data/trace-compound-nonhead.xml").to_owned()
}

/// HermitCrab `AnalysisCompoundingRule.cs:66` drops a split whose first member is not a root; the trace names it.
#[test]
fn a_compound_whose_non_head_is_not_a_root_is_named() {
    let grammar = compound_grammar();
    let records = parse(&grammar, "kibeszod", FULL);
    let stop = event(&records, "compound_nonhead_not_root", "analysis");
    let examples = stop["operands"]["examples"].as_array().unwrap();
    assert!(!examples.is_empty() && examples.len() <= 3, "{stop}");
    assert_eq!(stop["operands"]["built"]["value"], examples[0]);
    assert!(stop["operands"]["occurrences"].as_u64().unwrap() >= examples.len() as u64);
    assert_eq!(stop["kind"], "observe");
    assert_eq!(stop["stage"], "morphology");
    assert_eq!(stop["operands"]["kind"], "shape");
    assert_eq!(stop["operands"]["status"], "captured");
    let shapes: Vec<_> = records
        .iter()
        .filter(|r| r["reason"] == "compound_nonhead_not_root")
        .flat_map(|r| r["operands"]["examples"].as_array().unwrap().clone())
        .map(|shape| shape.as_str().unwrap().to_owned())
        .collect();
    assert!(
        shapes.iter().any(|shape| shape.contains("kibe")),
        "the dropped first members are named: {shapes:?}"
    );
    let owner = stop["objectRefs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["role"] == "subject")
        .unwrap();
    assert_eq!(owner["kind"], "rule", "{stop}");
    stopped_paths(&records);
}

/// A first member that is a root is no stop, and the word still parses.
#[test]
fn a_compound_of_two_roots_records_no_such_stop_for_its_own_split() {
    let records = parse(&compound_grammar(), "kibzod", FULL);
    assert!(!records
        .iter()
        .any(|r| r["reason"] == "compound_nonhead_not_root"
            && r["operands"]["built"]["value"] == "kib"));
}

/// The default 16 paths keep the stop that says no root matched the stem, however many splits a compound drops.
#[test]
fn compound_stops_do_not_crowd_the_default_capture() {
    let records = parse(&compound_grammar(), "kibesbeskibes", &[]);
    let reasons = |reason: &str| records.iter().filter(|r| r["reason"] == reason).count();
    assert!(reasons("lookup_no_seed") >= 1, "lookup_no_seed survives");
    let compound = reasons("compound_nonhead_not_root");
    assert!((1..=4).contains(&compound), "{compound} compound stops");
}

const MPR_DEFS: &str = r#"<MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mprNeed">Needed</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><Strata>"#;

/// The compounding rule requires an MPR feature on `side` that neither `kib` nor `zod` carries; for `head`, a short prefix root `z` carries `mprNeed` so `compound_head_gate` keeps `zod` open for synthesis `head_productivity_features`.
fn compound_productivity_grammar(side: &str) -> String {
    let xml = compound_grammar().replace("<Strata>", MPR_DEFS).replace(
        r#"outputPartOfSpeech="p"><Name>nounNoun"#,
        &format!(
            r#"outputPartOfSpeech="p" {side}ProdRestrictionsMprFeatures="mprNeed"><Name>nounNoun"#
        ),
    );
    if side == "head" {
        xml.replace(
            "</LexicalEntries>",
            r#"<LexicalEntry id="eZ" partOfSpeech="p" ruleFeatures="mprNeed"><MorphemeId>Z</MorphemeId><Allomorphs><Allomorph id="aZ"><PhoneticShape>z</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>"#,
        )
    } else {
        xml
    }
}

fn subject_and_owner(event: &Value) -> (Value, Option<Value>) {
    let role = |role: &str| {
        event["objectRefs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|reference| reference["role"] == role)
            .cloned()
    };
    (role("subject").unwrap(), role("constraint_owner"))
}

/// Two roots that each lack the head productivity feature the rule needs: synthesis stops on the rule, and says so.
#[test]
fn a_head_without_the_productivity_feature_is_the_rules_stop() {
    let records = parse(&compound_productivity_grammar("head"), "kibzod", FULL);
    let stop = event(&records, "head_productivity_features", "synthesis");
    assert_eq!(stop["kind"], "reject");
    assert_eq!(stop["stage"], "morphology");
    assert_eq!(stop["operands"]["kind"], "features");
    assert_eq!(stop["operands"]["status"], "captured");
    assert_eq!(stop["operands"]["required"].as_array().unwrap().len(), 1);
    assert_eq!(stop["operands"]["actual"], json!([]));
    let (subject, owner) = subject_and_owner(stop);
    assert_eq!(subject["kind"], "rule");
    assert!(owner.is_none(), "the gate belongs to the rule: {stop}");
    let rejected = stopped_paths(&records)
        .into_iter()
        .filter(|(path, _)| path["outcome"] == "rejected")
        .map(|(_, event)| event["reason"].clone())
        .collect::<Vec<_>>();
    assert!(
        rejected.contains(&json!("head_productivity_features")),
        "{rejected:?}"
    );
}

/// A root the rule's non-head productivity restriction refuses is named for its subrule; it is an observe, since the split is only one of several.
#[test]
fn a_non_head_without_the_productivity_feature_is_named_for_its_subrule() {
    let records = parse(&compound_productivity_grammar("nonHead"), "kibzod", FULL);
    let stop = event(&records, "nonhead_productivity_features", "analysis");
    assert_eq!(stop["kind"], "observe");
    assert_eq!(stop["operands"]["kind"], "features");
    assert_eq!(stop["operands"]["required"].as_array().unwrap().len(), 1);
    let (subject, owner) = subject_and_owner(stop);
    assert_eq!(subject["kind"], "rule");
    assert_eq!(owner.unwrap()["kind"], "subrule");
    stopped_paths(&records);
}

/// With a phonological rule that also stops words, the compounding rule's reject is the rejected path's stop, so a reader can tell a feature failure from a missing rewrite output.
#[test]
fn the_compound_reject_is_a_stop_beside_the_phonology_observation() {
    let grammar = compound_productivity_grammar("head")
        .replace("<Strata>", super::SWAP)
        .replace(
            r#"morphologicalRuleOrder="unordered""#,
            r#"phonologicalRules="prSwap" morphologicalRuleOrder="unordered""#,
        );
    let records = parse(&grammar, "kibzod", FULL);
    let rejected: Vec<_> = stopped_paths(&records)
        .into_iter()
        .filter(|(path, _)| path["outcome"] == "rejected")
        .map(|(_, event)| event["reason"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        rejected
            .iter()
            .any(|reason| reason == "head_productivity_features"),
        "{rejected:?}"
    );
    assert!(
        !rejected.iter().any(|reason| reason == "pattern_no_output"),
        "pattern_no_output is an observe, never a reject: {rejected:?}"
    );
}

/// Naming compounding failures changes no answer: the same words parse the same with the trace on and off, and the grammar with a refusing productivity gate still refuses.
#[test]
fn compound_events_leave_the_analyses_unchanged() {
    for grammar in [
        compound_grammar(),
        compound_productivity_grammar("head"),
        compound_productivity_grammar("nonHead"),
    ] {
        for word in ["kibzod", "zodkib", "kibeszod"] {
            // `parse` checks the traced stdout equals the plain stdout.
            parse(&grammar, word, FULL);
        }
    }
}

fn unattributed(records: &[Value]) -> usize {
    records
        .iter()
        .filter(|record| record["reason"] == "cut_unattributed")
        .count()
}

/// Every work cap must name the path it cut; one test per word keeps each under the 600 s kill.
fn every_cap_is_attributed(xml: &str, word: &str) {
    let mut cut = 0;
    for cap in 1..=120 {
        let records = parse_with_search(xml, word, &["--work-cap", &cap.to_string()], FULL);
        assert_eq!(unattributed(&records), 0, "{word} at work cap {cap}");
        cut += records.iter().filter(|r| r["reason"] == "budget").count();
    }
    assert!(
        cut > 150,
        "the sweep of {word} recorded only {cut} budget cuts"
    );
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_plain_word() {
    every_cap_is_attributed(GRAMMAR, "kibes");
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_second_word() {
    every_cap_is_attributed(GRAMMAR, "kibuton");
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_template_word() {
    every_cap_is_attributed(&template_grammar(), "kibes");
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_template_longer_word() {
    every_cap_is_attributed(&template_grammar(), "kibeson");
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_rewrite_word() {
    every_cap_is_attributed(&rewrite_grammar(), "kib");
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_lexical_pos_clash() {
    every_cap_is_attributed(&lexical_pos_clash_grammar(), "kibes");
}

#[test]
fn no_work_cap_leaves_a_cut_unattributed_early_root() {
    every_cap_is_attributed(&early_root_grammar(), AMBIGUOUS_ROOTLESS_WORD);
}

/// A word-memory ceiling is a retention cut and is named as one.
#[test]
fn a_word_memory_ceiling_is_a_path_cap_not_unattributed() {
    let records = parse_with_search(
        &early_root_grammar(),
        AMBIGUOUS_ROOTLESS_WORD,
        &["--word-mem-cap-mib", "1"],
        FULL,
    );
    assert_eq!(unattributed(&records), 0);
    event(&records, "path_cap", "none");
}

pub(super) fn tuple_fixtures() -> Vec<Vec<Value>> {
    vec![
        parse(&noun_route_grammar(), "kib", FULL),
        parse(GRAMMAR, "kibuton", FULL),
        parse(&final_policy_grammar(), "mot", FULL),
        parse(&compound_grammar(), "kibeszod", FULL),
        parse(&compound_productivity_grammar("head"), "kibzod", FULL),
        parse(&compound_productivity_grammar("nonHead"), "kibzod", FULL),
        parse_with_search(GRAMMAR, "kibes", &["--work-cap", "85"], FULL),
        excluded_environment_records(),
        parse(&environment_grammar(&side("Right")), "kib", FULL),
        parse_with_search(
            &early_root_grammar(),
            AMBIGUOUS_ROOTLESS_WORD,
            &["--word-mem-cap-mib", "1"],
            FULL,
        ),
    ]
}

fn environment_grammar(sides: &str) -> String {
    environment_grammar_with("RequiredEnvironments", sides)
}

fn environment_grammar_with(element: &str, sides: &str) -> String {
    GRAMMAR
        .replace(
            r#"<Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape>"#,
            &format!(
                r#"<Allomorph id="aKib"><PhoneticShape>kib</PhoneticShape>
            <{element}><Environment id="needsCa">{sides}</Environment></{element}>"#
            ),
        )
        .replace(
            r#"<LexicalEntry id="eKib" partOfSpeech="posV">"#,
            r#"<LexicalEntry id="eOtherKib" partOfSpeech="posV"><MorphemeId>other</MorphemeId><Allomorphs>
             <Allomorph id="aOtherKib"><PhoneticShape>kib</PhoneticShape></Allomorph>
           </Allomorphs></LexicalEntry><LexicalEntry id="eKib" partOfSpeech="posV">"#,
        )
}

fn side(name: &str) -> String {
    side_of(name, "ca")
}

fn side_of(name: &str, segment: &str) -> String {
    format!(
        r#"<{name}Environment><PhoneticTemplate><PhoneticSequence><Segment segment="{segment}" /></PhoneticSequence></PhoneticTemplate></{name}Environment>"#
    )
}

/// An excluded environment the morph meets is the plain `environment` rejection; only unmet required ones are `environment_unmet`.
fn excluded_environment_records() -> Vec<Value> {
    parse(
        &environment_grammar_with("ExcludedEnvironments", &side_of("Right", "ce")),
        "kibes",
        FULL,
    )
}

/// The `environment_unmet` event of a parse, as its owner, the `unmet` entries and the sides.
fn unmet_event(sides: &str) -> (Value, Vec<String>) {
    let records = parse(&environment_grammar(sides), "kib", FULL);
    let found = event(&records, "environment_unmet", "synthesis");
    assert_eq!(found["kind"], "reject");
    assert_eq!(found["stage"], "validity");
    assert_eq!(found["operands"]["kind"], "environment_unmet");
    let unmet = found["operands"]["unmet"].as_array().unwrap();
    assert_eq!(unmet.len(), 1, "{found}");
    assert_eq!(unmet[0]["environment"]["kind"], "environment", "{found}");
    let owner = found["objectRefs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|reference| reference["role"] == "subject")
        .unwrap_or_else(|| panic!("no subject in {found}"));
    assert_eq!(owner["kind"], "allomorph", "{found}");
    let sides = unmet
        .iter()
        .map(|entry| entry["side"].as_str().unwrap().to_owned())
        .collect();
    (owner.clone(), sides)
}

#[test]
fn an_affix_blocked_by_its_right_environment_names_the_right_side() {
    assert_eq!(unmet_event(&side("Right")).1, ["right"]);
}

#[test]
fn an_allomorph_blocked_by_its_left_environment_names_the_left_side() {
    assert_eq!(unmet_event(&side("Left")).1, ["left"]);
}

#[test]
fn an_allomorph_blocked_on_both_sides_names_both() {
    assert_eq!(
        unmet_event(&format!("{}{}", side("Left"), side("Right"))).1,
        ["both"]
    );
}

#[test]
fn an_excluded_environment_the_morph_meets_is_still_environment() {
    let records = excluded_environment_records();
    let found = event(&records, "environment", "synthesis");
    assert_eq!(found["operands"]["polarity"], "excluded");
    assert!(records.iter().all(|r| r["reason"] != "environment_unmet"));
}

/// The paths a `kibes` parse at work cap `cap` cut for the budget, each of which must hang off the search tree.
fn budget_cut_paths(cap: u32) -> Vec<Value> {
    let records = parse_with_search(GRAMMAR, "kibes", &["--work-cap", &cap.to_string()], FULL);
    assert_eq!(unattributed(&records), 0, "cap {cap}");
    let paths = by_id(&records, "path", "pathId");
    records
        .iter()
        .filter(|r| r["type"] == "event" && r["reason"] == "budget")
        .map(|cut| paths[&cut["pathId"].as_u64().unwrap()].clone())
        .collect()
}

/// Work cap 80 stops the search inside the root lookup, before the lookup completes.
#[test]
fn a_cap_inside_the_root_lookup_cuts_the_lookup_path() {
    let records = parse_with_search(GRAMMAR, "kibes", &["--work-cap", "80"], FULL);
    assert!(records.iter().all(|r| r["reason"] != "lookup_completed"));
    let cut = event(&records, "budget", "none");
    assert_eq!(cut["kind"], "cut");
    assert_eq!(cut["stage"], "search");
}

/// Caps 86 to 89 stop a synthesis candidate while its alternatives are expanded or just after; each cut names that candidate's path.
#[test]
fn a_cap_inside_the_alternative_expansion_names_the_candidate() {
    for cap in 86..=89 {
        let cuts = budget_cut_paths(cap);
        assert!(!cuts.is_empty(), "cap {cap} recorded no budget cut");
        assert!(
            cuts.iter().all(|path| path["outcome"] == "cut"),
            "cap {cap}"
        );
    }
}

/// From cap 90 the stop falls inside synthesis proper, and every abandoned word hangs off the retained tree.
#[test]
fn a_cap_inside_synthesis_cuts_words_with_a_parent() {
    let cuts = budget_cut_paths(90);
    assert!(!cuts.is_empty());
    assert!(
        cuts.iter().all(|path| !path["parentPathId"].is_null()),
        "{cuts:?}"
    );
}

#[test]
fn a_depth_capped_affixed_non_head_reports_depth_limit_without_a_budget_cut() {
    let xml =
        include_str!("../../../pg-parse/tests/data/compound-affixed-nonhead/grammar-derive.xml")
            .replace(
                r#"<CompoundingRule id="cr1""#,
                r#"<CompoundingRule id="cr1" deriveBeforeCompounding="true""#,
            );
    let data = parse_with_search(&xml, "mkal-soptum", &[], FULL);
    let end = &data[data.len() - 2];
    assert_eq!(end["search"]["status"], "stopped");
    assert_eq!(end["search"]["stopReasons"], json!(["depth_limit"]));
    assert!(
        !data
            .iter()
            .any(|record| record["type"] == "path" && record["outcome"] == "cut"),
        "a depth-only stop must not emit an unattributed budget cut: {data:?}"
    );
}
