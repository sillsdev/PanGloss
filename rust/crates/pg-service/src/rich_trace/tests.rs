use pg_grammar::compile::test_support::compile_grammar;
use std::time::Duration;

use super::{analysis_id, envelope_json, TraceMetadata};
use pg_grammar::model::StratumId;
use pg_parse::ParseOutcome;
use pg_rules::stats::{Counters, Direction, ObjectKind, OverlayPhase, StatsRow};
use serde_json::{json, Value};

fn render_envelope_v2(
    trace: Value,
    word: &str,
    outcome: &ParseOutcome,
    rows: &[StatsRow],
    elapsed: Duration,
    metadata: &TraceMetadata,
) -> Result<String, String> {
    let analyses: Vec<Value> = outcome
        .analyses
        .iter()
        .enumerate()
        .map(|(index, (morphemes, surface))| {
            json!({
                "analysisId": analysis_id(index),
                "index": index,
                "morphemes": morphemes,
                "surface": surface,
                "projection": {
                    "profile": pg_parse::PARSE_ANALYSIS_PROFILE,
                    "status": "unavailable",
                    "error": "analysis projection requires the loaded grammar",
                    "errorCode": "GrammarUnavailable"
                },
                "morphs": []
            })
        })
        .collect();
    envelope_json(
        trace,
        word,
        outcome,
        rows,
        elapsed,
        metadata,
        analyses,
        None,
        &[],
    )
}

#[test]
fn envelope_keeps_tree_result_and_unmeasured_timing_explicit() {
    let outcome = ParseOutcome {
        partials: Vec::new(),
        analyses: vec![("root+past".into(), "sagd".into())],
        structured: Vec::new(),
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        memo_capped: false,
        memo_overflow: pg_parse::MemoOverflow::default(),
        invalid_shape: false,
        invalid_shape_position: None,
        work_steps: 41,
        timed_out: false,
        guessed: false,
        candidates_generated: 1,
        cost: None,
        wildcard: pg_parse::WildcardReport::default(),
        refused_listed_stem_guesses: Vec::new(),
    };
    let rows = vec![
        StatsRow {
            kind: ObjectKind::MorphRule,
            object_index: 0,
            stratum: StratumId(0),
            allomorph: 0,
            direction: Direction::Synthesis,
            counters: Counters {
                attempts: 2,
                work_steps: 5,
                not_applied: 1,
                self_time_ns: 11,
                ..Counters::default()
            },
        },
        StatsRow {
            kind: ObjectKind::MorphRule,
            object_index: 0,
            stratum: StratumId(0),
            allomorph: 1,
            direction: Direction::Synthesis,
            counters: Counters {
                not_applied: 2,
                work_steps: 7,
                self_time_ns: 7,
                ..Counters::default()
            },
        },
        StatsRow {
            kind: ObjectKind::Overlay,
            object_index: OverlayPhase::Search.index(),
            stratum: StratumId(0),
            allomorph: 0,
            direction: Direction::Analysis,
            counters: Counters {
                attempts: 1,
                work: 4,
                self_time_ns: 90,
                ..Counters::default()
            },
        },
        StatsRow {
            kind: ObjectKind::Overlay,
            object_index: OverlayPhase::Materialize.index(),
            stratum: StratumId(0),
            allomorph: 0,
            direction: Direction::Analysis,
            counters: Counters {
                attempts: 1,
                work: 3,
                self_time_ns: 9,
                ..Counters::default()
            },
        },
        StatsRow {
            kind: ObjectKind::PhonRule,
            object_index: 0,
            stratum: StratumId(0),
            allomorph: 0,
            direction: Direction::Analysis,
            counters: Counters {
                attempts: 3,
                self_time_ns: 77,
                ..Counters::default()
            },
        },
        StatsRow {
            kind: ObjectKind::RootIndex,
            object_index: 0,
            stratum: StratumId(0),
            allomorph: 0,
            direction: Direction::Analysis,
            counters: Counters {
                attempts: 4,
                self_time_ns: 23,
                ..Counters::default()
            },
        },
    ];
    let tree =
        json!({ "type": "WordAnalysis", "children": [{"type": "Successful", "children": []}] });
    let value: serde_json::Value = serde_json::from_str(
        &render_envelope_v2(
            tree.clone(),
            "sagd",
            &outcome,
            &rows,
            Duration::from_nanos(300),
            &TraceMetadata::default(),
        )
        .expect("rich envelope serializes"),
    )
    .expect("rich envelope is JSON");
    assert_eq!(value["schema"], "pangloss.trace-details");
    assert_eq!(value["schemaVersion"], 7);
    assert_eq!(value["trace"], tree);
    assert_eq!(value["search"]["completed"], true);
    assert_eq!(value["search"]["workSteps"], 41);
    assert_eq!(value["categories"]["morphRule"]["work_steps"], 12);
    assert_eq!(value["categories"]["unattributed"]["work_steps"], 29);
    assert_eq!(value["result"]["signature"], "root+past|sagd");
    assert_eq!(value["categories"]["morphRule"]["selfElapsedNs"], 18);
    assert_eq!(value["categories"]["morphRule"]["analysisSelfElapsedNs"], 0);
    assert_eq!(
        value["categories"]["morphRule"]["synthesisSelfElapsedNs"],
        18
    );
    assert_eq!(value["categories"]["morphRule"]["notApplied"], 1);
    assert_eq!(value["categories"]["morphRule"]["attempts"], 2);
    assert_eq!(value["categories"]["phonRule"]["attempts"], 3);
    assert_eq!(value["categories"]["phonRule"]["selfElapsedNs"], 77);
    assert_eq!(value["categories"]["phonRule"]["timingAvailable"], true);
    assert_eq!(value["categories"]["rootIndex"]["selfElapsedNs"], 23);
    assert_eq!(value["categories"]["rootIndex"]["timingAvailable"], true);
    assert_eq!(value["categories"]["overlay"]["selfElapsedNs"], 99);
    assert_eq!(value["categories"]["overlay"]["timingAvailable"], true);
    let phases = &value["categories"]["overlay"]["phases"];
    assert_eq!(
        phases["search"],
        json!({"attempts": 1, "work": 4, "selfElapsedNs": 90})
    );
    assert_eq!(
        phases["gate"],
        json!({"attempts": 0, "work": 0, "selfElapsedNs": 0})
    );
    assert_eq!(
        phases["materialize"],
        json!({"attempts": 1, "work": 3, "selfElapsedNs": 9})
    );
    assert_eq!(
        value["categories"]["overlay"]["synthesisSelfElapsedNs"],
        serde_json::Value::Null
    );
    assert_eq!(value["search"]["timedNs"], 217);
    assert_eq!(value["search"]["unattributedNs"], 83);
}

#[test]
fn v2_retains_analysis_when_projection_is_unavailable() {
    let outcome = ParseOutcome {
        partials: Vec::new(),
        analyses: vec![("root".into(), "sagd".into())],
        structured: Vec::new(),
        capped: true,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        memo_capped: false,
        memo_overflow: pg_parse::MemoOverflow::default(),
        invalid_shape: false,
        invalid_shape_position: None,
        work_steps: 0,
        timed_out: false,
        guessed: false,
        candidates_generated: 1,
        cost: None,
        wildcard: pg_parse::WildcardReport::default(),
        refused_listed_stem_guesses: Vec::new(),
    };
    let value: serde_json::Value = serde_json::from_str(
        &render_envelope_v2(
            json!({"type": "WordAnalysis", "children": []}),
            "sagd",
            &outcome,
            &[],
            Duration::from_nanos(7),
            &TraceMetadata {
                grammar_name: Some("Test".into()),
                grammar_hash: Some("abc".into()),
                grammar_hash_semantics: Some("source-bytes-v1".into()),
                source_kind: "xml".into(),
                ..TraceMetadata::default()
            },
        )
        .expect("v2 envelope serializes"),
    )
    .expect("v2 envelope is JSON");
    assert_eq!(value["schema"], "pangloss.trace-details");
    assert_eq!(value["schemaVersion"], 7);
    assert_eq!(value["provenance"]["grammar"]["name"], "Test");
    assert_eq!(
        value["provenance"]["grammar"]["grammarHashSemantics"],
        "source-bytes-v1"
    );
    assert_eq!(value["search"]["completed"], false);
    assert_eq!(
        value["result"]["analyses"][0]["projection"]["status"],
        "unavailable"
    );
    assert_eq!(value["trace"]["children"].as_array().unwrap().len(), 0);
}
#[test]
fn rich_tree_preserves_nodes_beyond_default_json_parse_depth() {
    use pg_rules::trace::TraceSink;
    let grammar = std::sync::Arc::new(pg_grammar::load(&filter_pass_xml("exact-span")).unwrap());
    let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let (outcome, rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                "matinlu",
                &pg_parse::ParseOptions::default(),
                &pg_parse::ParseRun::default().trace(&sink).stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    let root = sink.root().unwrap();
    let input = sink.node(root).input.unwrap();
    let mut cursor = root;
    for _ in 0..80 {
        cursor = sink.begin_apply_stratum(cursor, StratumId(0), &input);
    }
    let ordinary = crate::trace_render::render_json(&grammar, &sink, root);
    assert!(serde_json::from_str::<serde_json::Value>(&ordinary).is_err());
    let rich = super::render(
        &grammar,
        &sink,
        Some(root),
        "matinlu",
        &outcome,
        &rows,
        Duration::ZERO,
        &TraceMetadata::default(),
        None,
    )
    .unwrap();
    assert_eq!(rich.matches("\"type\":").count(), sink.len());
    assert_eq!(ordinary.matches("\"type\":").count(), sink.len());
    assert!(rich.contains("\"schema\":\"pangloss.trace-details\""));
    assert!(rich.contains("\"schemaVersion\":7"));
}

#[test]
fn authored_morph_keeps_lexeme_headword_when_citation_is_absent() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/fixture.fwdata");
    let (mut snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    let entry = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|entry| entry.citation_form.iter().any(|form| form.form == "ranna"))
        .unwrap();
    entry.citation_form.clear();
    let lexeme = entry.allomorphs.last().unwrap();
    let form_id = lexeme.guid.clone();
    let expected = lexeme.forms[0].form.clone();
    let msa_id = entry.msas[0].guid().to_string();
    let snapshot = super::TraceSnapshot::from(snapshot);
    let morph = super::rich_morph(
        &super::RichCtx::new(Some(&snapshot), None),
        &pg_parse::ParseMorph {
            form: Some(form_id.clone()),
            msa: Some(msa_id),
            infl_type: None,
            guessed_string: None,
            supplied_entry: None,
            overrides_entry: None,
        },
        None,
    );
    assert_eq!(morph["headword"]["text"], expected);
    assert_eq!(morph["headword"]["sourceId"], form_id);
    assert_eq!(morph["identity"]["quality"], "authored");
    assert!(!morph["msa"].is_null());
}

fn trace_details_with_options(
    xml: &str,
    word: &str,
    opts: &pg_parse::ParseOptions,
) -> serde_json::Value {
    let grammar = std::sync::Arc::new(pg_grammar::load(xml).unwrap());
    trace_details_for_grammar(&grammar, word, opts)
}

fn trace_details_for_grammar(
    grammar: &std::sync::Arc<pg_grammar::model::Grammar>,
    word: &str,
    opts: &pg_parse::ParseOptions,
) -> serde_json::Value {
    let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let (outcome, rows) = {
        let stats = morpher.stats_collector();
        let out = morpher
            .parse_word_run(
                word,
                opts,
                &pg_parse::ParseRun::default().trace(&sink).stats(&stats),
            )
            .0;
        (out, stats.rows())
    };
    let plain = morpher.parse_word_opts(word, opts);
    assert_eq!(
        parse_identity_multiset(&outcome),
        parse_identity_multiset(&plain),
        "rich tracing must preserve the complete parse identity multiset"
    );
    assert_eq!(outcome.signature(), plain.signature());
    let comparison_sink = pg_rules::trace::TreeTraceSink::with_failure_context();
    let traced_without_stats = morpher
        .parse_word_run(
            word,
            opts,
            &pg_parse::ParseRun::default().trace(&comparison_sink),
        )
        .0;
    assert_eq!(outcome.work_steps, traced_without_stats.work_steps);
    assert!(!outcome.capped && !outcome.timed_out && !outcome.invalid_shape);
    assert!(!plain.capped && !plain.timed_out && !plain.invalid_shape);
    let details: serde_json::Value = serde_json::from_str(
        &super::render(
            grammar,
            &sink,
            sink.root(),
            word,
            &outcome,
            &rows,
            Duration::ZERO,
            &TraceMetadata::default(),
            None,
        )
        .unwrap(),
    )
    .unwrap();
    let total: u64 = details["categories"]
        .as_object()
        .unwrap()
        .values()
        .map(|category| category["work_steps"].as_u64().unwrap())
        .sum();
    assert_eq!(total, details["search"]["workSteps"].as_u64().unwrap());
    details
}

#[test]
fn alpha_allomorph_environment_preserves_work_category_total() {
    use pg_grammar::model::{EnvironmentDef, PhonRuleDef};
    let mut grammar = pg_grammar::load(include_str!(
        "../../../pg-parse/tests/data/alpha-optional-environment.xml"
    ))
    .unwrap();
    let PhonRuleDef::Rewrite(rule) = &grammar.prules[0] else {
        panic!("expected the alpha rewrite rule");
    };
    let pattern = rule.subrules[0].right_env.clone().unwrap();
    grammar.entries[0].allomorphs[0]
        .environments
        .push(EnvironmentDef::new(false, None, Some(pattern)));
    // The helper asserts that every category, including unattributed work, sums to workSteps.
    let grammar = std::sync::Arc::new(grammar);
    let details = trace_details_for_grammar(&grammar, "bg", &pg_parse::ParseOptions::default());
    assert!(
        details["categories"]["lexEntry"]["work_steps"]
            .as_u64()
            .unwrap()
            > 0
    );
}

#[test]
fn snapshot_environment_guid_text_and_form_identity_reach_json() {
    let mut snapshot: pg_snapshot::Snapshot = serde_json::from_str(include_str!(
        "../../../../../docs/formats/examples/trace-details-v2-sample.snapshot.json"
    ))
    .unwrap();
    let env_guid = "00000000-0000-0000-0000-000000000501";
    let authored_text = "/ _ k";
    snapshot
        .phonology
        .environments
        .push(pg_snapshot::phonology::Environment {
            guid: env_guid.into(),
            name: "before k".into(),
            representation: authored_text.into(),
        });
    let root = &mut snapshot.lexicon.entries[0].allomorphs[0];
    let form_guid = root.guid.clone();
    root.environments.push(env_guid.into());
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let details = trace_details_for_grammar(&grammar, "kumata", &pg_parse::ParseOptions::default());
    let mut failed = Vec::new();
    nodes_of_type(&details["trace"], "Failed", &mut failed);
    let gates: Vec<_> = failed
        .into_iter()
        .filter(|node| node["failureReason"] == "Environments")
        .collect();
    assert!(!gates.is_empty());
    for node in gates {
        let evidence = &node["failureContext"]["evidence"];
        assert_eq!(
            evidence["failedObject"]["sourceFormIds"],
            json!([form_guid])
        );
        let alternatives = evidence["alternatives"].as_array().unwrap();
        assert_eq!(alternatives.len(), 1);
        assert_eq!(alternatives[0]["sourceIdentity"]["id"], env_guid);
        assert_eq!(alternatives[0]["authoredText"], authored_text);
        assert_eq!(alternatives[0]["sourceStatus"], "captured");
        assert_eq!(alternatives[0]["accepted"], false);
    }
}

fn trace_details_for(xml: &str, word: &str) -> serde_json::Value {
    trace_details_with_options(xml, word, &pg_parse::ParseOptions::default())
}

fn parse_identity_multiset(outcome: &pg_parse::ParseOutcome) -> Vec<(String, String, String)> {
    assert_eq!(outcome.analyses.len(), outcome.structured.len());
    let mut identities: Vec<_> = outcome
        .analyses
        .iter()
        .zip(&outcome.structured)
        .map(|((morphemes, surface), structured)| {
            (
                morphemes.clone(),
                surface.clone(),
                serde_json::to_string(structured).expect("structured analysis serializes"),
            )
        })
        .collect();
    identities.sort();
    identities
}

fn nodes_of_type<'a>(
    node: &'a serde_json::Value,
    kind: &str,
    out: &mut Vec<&'a serde_json::Value>,
) {
    if node["type"] == kind {
        out.push(node);
    }
    for child in node["children"].as_array().into_iter().flatten() {
        nodes_of_type(child, kind, out);
    }
}

const FAMILY_XML: &str = include_str!("../../../pg-parse/tests/data/trace-family.xml");

#[test]
fn family_blocking_records_reason_and_replacement_entry() {
    let details = trace_details_for(FAMILY_XML, "zodut");
    assert_eq!(details["result"]["signature"], "-");
    let mut blocked = Vec::new();
    nodes_of_type(&details["trace"], "Blocked", &mut blocked);
    assert!(!blocked.is_empty(), "zodut must exercise family blocking");
    for node in blocked {
        assert_eq!(node["sourceIdentity"]["id"], "mrPast2");
        assert_eq!(node["blockReason"], "LexicalFamilyReplacement");
        assert_eq!(
            node["blockedByEntry"],
            json!({ "kind": "lexEntry", "id": "eVem", "quality": "authored" })
        );
        assert_eq!(node["outputShape"], "vem");
    }
    let mut failed = Vec::new();
    nodes_of_type(&details["trace"], "Failed", &mut failed);
    assert!(failed.iter().all(|node| node.get("blockReason").is_none()));
}

fn filter_pass_xml(name: &str) -> String {
    pg_conformance_fixtures::discover_filter_passes()
        .into_iter()
        .find(|fixture| fixture.name == name)
        .unwrap_or_else(|| panic!("required filter-pass fixture {name:?} is missing"))
        .load_grammar_xml()
}

fn edge_case_xml(name: &str) -> String {
    pg_conformance_fixtures::require_fixture("edge-cases", name).load_grammar_xml()
}

fn assert_lookup_result(node: &serde_json::Value, mode: &str) -> usize {
    let result = &node["lookupResult"];
    assert_eq!(result["completed"], true);
    assert_eq!(result["mode"], mode);
    let count = result["matchCount"]
        .as_u64()
        .expect("completed lookup records an integer candidate count") as usize;
    assert_eq!(
        result["status"],
        if count == 0 { "zeroMatches" } else { "matches" }
    );
    count
}

#[test]
fn empty_lexical_lookup_records_completed_zero_matches() {
    let details = trace_details_for(&filter_pass_xml("exact-span"), "matinolu");
    let mut lookups = Vec::new();
    nodes_of_type(&details["trace"], "LexicalLookup", &mut lookups);
    assert!(!lookups.is_empty(), "matinolu must reach lexical lookup");
    for node in lookups {
        assert_eq!(assert_lookup_result(node, "lexicon"), 0);
    }
}

#[test]
fn positive_lexical_lookup_counts_materialized_candidates() {
    let details = trace_details_for(&filter_pass_xml("exact-span"), "matinlu");
    let mut lookups = Vec::new();
    nodes_of_type(&details["trace"], "LexicalLookup", &mut lookups);
    assert!(!lookups.is_empty(), "matinlu must reach lexical lookup");
    let counts: Vec<_> = lookups
        .iter()
        .map(|node| assert_lookup_result(node, "lexicon"))
        .collect();
    assert!(
        counts.iter().any(|&count| count > 0),
        "matinlu must have a completed lexicon lookup with materialized candidates"
    );
}

#[test]
fn guesser_lookup_records_mode_and_positive_match_count() {
    let opts = pg_parse::ParseOptions::default().with_guess_only(true);
    let details = trace_details_with_options(
        include_str!("../../tests/data/trace-guess.xml"),
        "gag",
        &opts,
    );
    let mut lookups = Vec::new();
    nodes_of_type(&details["trace"], "LexicalLookup", &mut lookups);
    assert!(
        !lookups.is_empty(),
        "guess-only input must reach the guesser"
    );
    let counts: Vec<_> = lookups
        .iter()
        .map(|node| assert_lookup_result(node, "guesser"))
        .collect();
    assert!(
        counts.iter().any(|&count| count > 0),
        "gag must have a completed guesser lookup with materialized candidates"
    );
}

#[test]
fn ordinary_trace_omits_rich_lookup_results() {
    use pg_rules::trace::{TraceType, TreeTraceSink};

    let grammar = std::sync::Arc::new(
        pg_grammar::load(&filter_pass_xml("exact-span")).expect("exact-span grammar loads"),
    );
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let sink = TreeTraceSink::new();
    let outcome = morpher
        .parse_word_run(
            "matinlu",
            &pg_parse::ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert_eq!(
        parse_identity_multiset(&outcome),
        parse_identity_multiset(&morpher.parse_word("matinlu"))
    );
    let root = sink.root().expect("traced parse has a root");
    let mut lookups = Vec::new();
    collect_nodes(&sink, root, &mut lookups);
    let lookups: Vec<_> = lookups
        .into_iter()
        .filter(|node| node.type_ == TraceType::LexicalLookup)
        .collect();
    assert!(!lookups.is_empty());
    assert!(lookups.iter().all(|node| node.lookup_result.is_none()));
    let ordinary_json = crate::trace_render::render_json(&grammar, &sink, root);
    assert!(!ordinary_json.contains("lookupResult"));
}

fn collect_nodes(
    sink: &pg_rules::trace::TreeTraceSink,
    handle: pg_rules::trace::TraceHandle,
    out: &mut Vec<pg_rules::trace::TraceNode>,
) {
    let node = sink.node(handle);
    out.push(node.clone());
    for child in node.children {
        collect_nodes(sink, child, out);
    }
}

#[test]
fn template_slots_and_partial_causes_are_owner_published_in_json() {
    let details = trace_details_for(&edge_case_xml("optional-template-composite"), "sipu");
    let mut outputs = Vec::new();
    nodes_of_type(&details["trace"], "TemplateSynthesisOutput", &mut outputs);
    assert!(outputs.iter().any(|node| {
        node["slots"].as_array().is_some_and(|slots| {
            slots.iter().any(|slot| slot["status"] == "Applied")
                && slots
                    .iter()
                    .filter(|slot| slot["status"] == "OptionalSkipped")
                    .count()
                    == 2
        })
    }));
    for node in outputs {
        for slot in node["slots"].as_array().unwrap() {
            assert_eq!(slot["slotIdentity"]["quality"], "grammar-local");
            assert!(
                slot.get("reason").is_none(),
                "a failed batch has no single rule-level cause"
            );
            if slot["status"] == "Applied" {
                assert_eq!(slot["selectedRule"]["kind"], "morphRule");
            }
        }
    }
    let details = trace_details_for(&filter_pass_xml("exact-span"), "matinlu");
    let mut failed = Vec::new();
    nodes_of_type(&details["trace"], "Failed", &mut failed);
    let partials: Vec<_> = failed
        .into_iter()
        .filter(|node| node["failureReason"] == "PartialParse")
        .collect();
    assert!(!partials.is_empty());
    for node in partials {
        assert!(node["partialParseCause"].is_string());
        assert!(node["stepId"].is_string());
        assert!(node.get("causedByStepId").is_none());
    }
}

#[test]
fn compound_analysis_attempts_keep_owner_reason_and_subrule() {
    let details = trace_details_for(&edge_case_xml("compounding-non-recursive"), "fasu");
    let mut compounds = Vec::new();
    nodes_of_type(&details["trace"], "CompoundingRuleAnalysis", &mut compounds);
    assert!(
        !compounds.is_empty(),
        "bare fasu must attempt the compound rule"
    );
    assert!(compounds
        .iter()
        .any(|node| node["inputShape"] == "fasu" && node["failureReason"] == "Pattern"));
    for node in compounds {
        assert_eq!(node["sourceIdentity"]["id"], "cr1");
        assert!(node["subrule"].is_number());
    }
    let details = trace_details_for(&edge_case_xml("compounding-non-recursive"), "fasubel");
    let mut compounds = Vec::new();
    nodes_of_type(&details["trace"], "CompoundingRuleAnalysis", &mut compounds);
    assert!(compounds.iter().any(|node| node["outputShape"].is_string()));
}

#[test]
fn phonological_non_unapplication_keeps_unknown_reason_explicit() {
    let details = trace_details_for(
        &edge_case_xml("rewrite-analysis-feature-neutralization"),
        "n",
    );
    let mut attempts = Vec::new();
    nodes_of_type(&details["trace"], "PhonologicalRuleAnalysis", &mut attempts);
    let failures: Vec<_> = attempts
        .into_iter()
        .filter(|node| node.get("outputShape").is_none())
        .collect();
    assert!(!failures.is_empty());
    for node in failures {
        assert_eq!(node["nonUnapplicationReason"]["status"], "unavailable");
        assert_eq!(
            node["nonUnapplicationReason"]["unavailableReason"],
            "evaluator-returned-boolean-only"
        );
        assert!(node.get("failureReason").is_none());
        assert!(node["inputShape"].is_string());
        assert!(node["subrule"].is_number());
    }
}

#[test]
fn environments_record_failed_allomorph_span_and_actual_alternative_results() {
    let details = trace_details_for(&filter_pass_xml("allomorph-compatibility"), "kapita");
    let mut failed = Vec::new();
    nodes_of_type(&details["trace"], "Failed", &mut failed);
    let envs: Vec<_> = failed
        .into_iter()
        .filter(|node| node["failureReason"] == "Environments")
        .collect();
    assert!(!envs.is_empty());
    for node in envs {
        let evidence = &node["failureContext"]["evidence"];
        assert_eq!(evidence["kind"], "environments");
        assert_eq!(evidence["failedObject"]["kind"], "allomorph");
        assert_eq!(evidence["span"]["coordinateSystem"], "interior-inclusive");
        let alternatives = evidence["alternatives"].as_array().unwrap();
        assert!(!alternatives.is_empty());
        for env in alternatives {
            assert_eq!(env["accepted"], false);
            assert_eq!(env["sourceStatus"], "unavailable");
            assert!(env["authoredText"].is_null());
        }
    }
}

#[test]
fn authored_environment_provenance_reaches_json_without_changing_legacy_display() {
    let xml = &filter_pass_xml("allomorph-compatibility");
    let baseline = trace_details_for(xml, "kapita");
    let authored = xml.replace(
        "<Environment>",
        "<Environment id=\"env-authored\">/_ [Vowel]",
    );
    let details = trace_details_for(&authored, "kapita");
    let mut baseline_nodes = Vec::new();
    let mut authored_nodes = Vec::new();
    nodes_of_type(&baseline["trace"], "Failed", &mut baseline_nodes);
    nodes_of_type(&details["trace"], "Failed", &mut authored_nodes);
    let env_nodes = |nodes: Vec<&serde_json::Value>| {
        nodes
            .into_iter()
            .filter(|node| node["failureReason"] == "Environments")
            .cloned()
            .collect::<Vec<_>>()
    };
    let baseline_envs = env_nodes(baseline_nodes);
    let authored_envs = env_nodes(authored_nodes);
    assert!(!authored_envs.is_empty());
    assert_eq!(authored_envs.len(), baseline_envs.len());
    for (before, after) in baseline_envs.iter().zip(&authored_envs) {
        assert_eq!(
            after["failureContext"]["environment"],
            before["failureContext"]["environment"]
        );
        for env in after["failureContext"]["evidence"]["alternatives"]
            .as_array()
            .unwrap()
        {
            assert_eq!(env["sourceStatus"], "captured");
            assert_eq!(env["sourceIdentity"]["id"], "env-authored");
            assert_eq!(env["authoredText"].as_str().unwrap().trim(), "/_ [Vowel]");
            assert_eq!(env["accepted"], false);
        }
    }
}

#[test]
fn compound_head_mpr_rejection_records_operands() {
    let details = trace_details_for(&edge_case_xml("compounding-non-recursive"), "numobel");
    let mut failed = Vec::new();
    nodes_of_type(&details["trace"], "CompoundingRuleSynthesis", &mut failed);
    let gates: Vec<_> = failed
        .into_iter()
        .filter(|node| node["failureReason"] == "HeadProdRestrictMprFeatures")
        .collect();
    assert!(!gates.is_empty());
    for node in gates {
        let evidence = &node["failureContext"]["evidence"];
        assert_eq!(evidence["kind"], "mprFeatures");
        assert_eq!(evidence["failedObject"]["id"], "cr1");
        assert!(!evidence["operands"]["required"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(evidence["operands"]["actual"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}

#[test]
fn morpheme_co_occurrence_rejection_preserves_the_ordered_partner_list() {
    let xml = &filter_pass_xml("co-occurrence");
    let xml = xml.replace(
        "otherMorphemes=\"mrFut\"",
        "otherMorphemes=\"mrFut mrEmph\"",
    );
    let details = trace_details_for(&xml, "tarosiluna");
    let mut failed = Vec::new();
    nodes_of_type(&details["trace"], "Failed", &mut failed);
    let gates: Vec<_> = failed
        .into_iter()
        .filter(|node| node["failureReason"] == "MorphemeCoOccurrenceRules")
        .collect();
    assert!(!gates.is_empty());
    for node in gates {
        let evidence = &node["failureContext"]["evidence"];
        assert_eq!(evidence["kind"], "coOccurrence");
        assert_eq!(evidence["failedObject"]["kind"], "morpheme");
        assert_eq!(evidence["failedObject"]["id"], "mrPast");
        assert_eq!(evidence["constraintOwner"], evidence["failedObject"]);
        assert_eq!(evidence["require"], false);
        assert_eq!(evidence["ruleIndex"], 0);
        let others = evidence["others"].as_array().unwrap();
        assert_eq!(others.len(), 2);
        assert_eq!(others[0]["id"], "mrFut");
        assert_eq!(others[1]["id"], "mrEmph");
        assert!(others.iter().all(|other| other["kind"] == "morpheme"));
        assert_eq!(evidence["actual"].as_array().unwrap().len(), 4);
    }
}

#[test]
fn a_blocked_allomorph_names_both_allomorphs_in_the_evidence() {
    for (xml, word) in [
        (
            include_str!("../../tests/data/trace-allomorph-blocked.xml"),
            "wakta",
        ),
        (
            // The `fe` cell of the suite case `same-form-allomorphs-by-class`; `banku` is `qpwvz` in its letters.
            pg_conformance_fixtures::SuiteCell {
                case: "same-form-allomorphs-by-class",
                suffix: "fe",
                letters: &[],
            }
            .load_grammar_xml()
            .as_str(),
            "qpwvz",
        ),
    ] {
        let details = trace_details_for(xml, word);
        let mut failed = Vec::new();
        nodes_of_type(&details["trace"], "Failed", &mut failed);
        let nodes: Vec<_> = failed
            .into_iter()
            .filter(|node| node["failureReason"] == "DisjunctiveAllomorph")
            .collect();
        assert!(!nodes.is_empty(), "{word}");
        for node in nodes {
            assert_eq!(node["failureContext"]["status"], "captured", "{word}");
            let evidence = &node["failureContext"]["evidence"];
            assert_eq!(evidence["kind"], "allomorphBlocked", "{word}");
            assert_eq!(evidence["failedObject"]["kind"], "allomorph", "{word}");
            assert_eq!(evidence["blocker"]["kind"], "allomorph", "{word}");
            assert_ne!(
                evidence["failedObject"]["id"], evidence["blocker"]["id"],
                "{word}: an allomorph cannot block itself"
            );
        }
    }
}

#[path = "tests/prerelease_evidence_tests.rs"]
mod prerelease_evidence_tests;

#[test]
fn render_indexes_resolve_the_first_linear_match() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/fixture.fwdata");
    let (snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    let snapshot = super::TraceSnapshot::from(snapshot);
    let ctx = super::RichCtx::new(Some(&snapshot), None);
    let entries = &snapshot.entries;
    let mut checked = 0;
    for allomorph in entries.iter().flat_map(|entry| &entry.allomorphs) {
        let (entry, found) = entries
            .iter()
            .find_map(|entry| {
                entry
                    .allomorphs
                    .iter()
                    .find(|a| a.guid == allomorph.guid)
                    .map(|a| (entry, a))
            })
            .unwrap();
        let (indexed_entry, indexed) = ctx.allomorph_by_guid[allomorph.guid.as_str()];
        assert!(std::ptr::eq(entry, indexed_entry) && std::ptr::eq(found, indexed));
        checked += 1;
    }
    for msa in entries.iter().flat_map(|entry| &entry.msas) {
        let found = entries
            .iter()
            .flat_map(|entry| &entry.msas)
            .find(|m| m.guid() == msa.guid())
            .unwrap();
        assert!(std::ptr::eq(found, ctx.msa_by_guid[msa.guid()]));
        let sense = entries
            .iter()
            .flat_map(|entry| &entry.senses)
            .find(|s| s.msa.as_deref() == Some(msa.guid()));
        assert_eq!(
            sense.map(|s| s as *const _),
            ctx.sense_by_msa.get(msa.guid()).map(|s| *s as *const _)
        );
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn render_indexes_keep_first_match_on_duplicates() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/fixture.fwdata");
    let (mut snapshot, _) = pg_fwdata::import_file(&path).unwrap();
    let template = snapshot
        .lexicon
        .entries
        .iter()
        .find(|e| !e.allomorphs.is_empty() && !e.msas.is_empty() && !e.senses.is_empty())
        .unwrap()
        .clone();
    let msa = template.msas[0].guid().to_string();
    let sense = |guid: &str, msa: Option<&str>| {
        let mut s = template.senses[0].clone();
        s.guid = guid.to_string();
        s.msa = msa.map(str::to_string);
        s
    };
    let mut first = template.clone();
    first.guid = "e1".into();
    first.senses = vec![
        sense("s-none", None),
        sense("s-first", Some(&msa)),
        sense("s-second", Some(&msa)),
    ];
    let mut second = template.clone();
    second.guid = "e2".into();
    second.senses = vec![sense("s-other-entry", Some(&msa))];
    let mut empty = template.clone();
    empty.guid = "e3".into();
    empty.senses.clear();
    snapshot.lexicon.entries = vec![first, second, empty];

    let snapshot = super::TraceSnapshot::from(snapshot);
    let ctx = super::RichCtx::new(Some(&snapshot), None);
    let entries = &snapshot.entries;
    for allomorph in entries.iter().flat_map(|e| &e.allomorphs) {
        let (entry, found) = entries
            .iter()
            .find_map(|e| {
                e.allomorphs
                    .iter()
                    .find(|a| a.guid == allomorph.guid)
                    .map(|a| (e, a))
            })
            .unwrap();
        let (ie, ia) = ctx.allomorph_by_guid[allomorph.guid.as_str()];
        assert!(std::ptr::eq(entry, ie) && std::ptr::eq(found, ia));
        assert_eq!(ie.guid, "e1");
    }
    for m in entries.iter().flat_map(|e| &e.msas) {
        let found = entries
            .iter()
            .flat_map(|e| &e.msas)
            .find(|x| x.guid() == m.guid())
            .unwrap();
        assert!(std::ptr::eq(found, ctx.msa_by_guid[m.guid()]));
        let linear = entries
            .iter()
            .flat_map(|e| &e.senses)
            .find(|s| s.msa.as_deref() == Some(m.guid()));
        assert_eq!(
            linear.map(|s| s as *const _),
            ctx.sense_by_msa.get(m.guid()).map(|s| *s as *const _)
        );
    }
    assert_eq!(ctx.sense_by_msa[msa.as_str()].guid, "s-first");
    assert_eq!(ctx.sense_by_msa.len(), 1);
}

fn sample_snapshot() -> pg_snapshot::Snapshot {
    serde_json::from_str(include_str!(
        "../../../../../docs/formats/examples/trace-details-v2-sample.snapshot.json"
    ))
    .unwrap()
}

fn multi_slot_snapshot(two_templates: bool) -> (pg_snapshot::Snapshot, String, String) {
    let mut snapshot = sample_snapshot();
    let slot_first = "00000000-0000-0000-0000-00000000010c".to_string();
    let slot_second = "00000000-0000-0000-0000-000000000102".to_string();
    let pos = &mut snapshot.morphology.parts_of_speech[0];
    pos.affix_slots.insert(
        0,
        pg_snapshot::AffixSlot {
            guid: slot_first.clone(),
            name: "First".into(),
            optional: true,
        },
    );
    if two_templates {
        pos.affix_templates[0].suffix_slots = vec![slot_first.clone()];
        pos.affix_templates.push(pg_snapshot::AffixTemplate {
            guid: "00000000-0000-0000-0000-00000000010d".into(),
            name: "NounTemplateSecond".into(),
            disabled: false,
            prefix_slots: Vec::new(),
            suffix_slots: vec![slot_second.clone()],
            is_final: true,
        });
    }
    let msa = &mut snapshot.lexicon.entries[1].msas[0];
    let pg_snapshot::Msa::Inflectional { slots, .. } = msa else {
        panic!("expected inflectional MSA");
    };
    *slots = vec![slot_first.clone(), slot_second.clone()];
    (snapshot, slot_first, slot_second)
}

#[test]
fn single_slot_msa_falls_back_to_sole_slot_without_assignment() {
    let snapshot = sample_snapshot();
    let affix = &snapshot.lexicon.entries[1];
    let form_id = affix.allomorphs[0].guid.clone();
    let msa_id = affix.msas[0].guid().to_string();
    let trace_snapshot = super::TraceSnapshot::from(snapshot);
    let morph = super::rich_morph(
        &super::RichCtx::new(Some(&trace_snapshot), None),
        &pg_parse::ParseMorph {
            form: Some(form_id),
            msa: Some(msa_id),
            infl_type: None,
            guessed_string: None,
            supplied_entry: None,
            overrides_entry: None,
        },
        None,
    );
    assert_eq!(morph["slot"]["id"], "00000000-0000-0000-0000-000000000102");
    assert_eq!(
        morph["msa"]["slot"]["id"],
        "00000000-0000-0000-0000-000000000102"
    );
    assert_eq!(morph["msa"]["slots"].as_array().unwrap().len(), 1);
}

#[test]
fn multi_slot_msa_without_assignment_reports_null_slot_and_keeps_all_slots() {
    let (snapshot, slot_first, slot_second) = multi_slot_snapshot(false);
    let affix = &snapshot.lexicon.entries[1];
    let form_id = affix.allomorphs[0].guid.clone();
    let msa_id = affix.msas[0].guid().to_string();
    let trace_snapshot = super::TraceSnapshot::from(snapshot);
    let morph = super::rich_morph(
        &super::RichCtx::new(Some(&trace_snapshot), None),
        &pg_parse::ParseMorph {
            form: Some(form_id),
            msa: Some(msa_id),
            infl_type: None,
            guessed_string: None,
            supplied_entry: None,
            overrides_entry: None,
        },
        None,
    );
    assert!(morph["slot"].is_null());
    assert!(morph["msa"]["slot"].is_null());
    let slots = morph["msa"]["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0]["id"], slot_first);
    assert_eq!(slots[1]["id"], slot_second);
}

#[test]
fn multi_slot_affix_reports_filled_slot_even_when_not_first() {
    let (snapshot, slot_first, slot_second) = multi_slot_snapshot(false);
    let metadata = super::metadata_from_snapshot(snapshot.clone(), "snapshot");
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let opts = pg_parse::ParseOptions::default().with_rules_fired(true);
    let (outcome, reports) =
        morpher.parse_word_run("kumata", &opts, &pg_parse::ParseRun::default().trace(&sink));
    assert_eq!(outcome.analyses.len(), 1);
    let with_rules: serde_json::Value = serde_json::from_str(
        &super::render_with_details(
            &grammar,
            &sink,
            sink.root(),
            "kumata",
            &outcome,
            &[],
            Duration::ZERO,
            &metadata,
            None,
            true,
            Some(&reports.rules_fired),
        )
        .unwrap(),
    )
    .unwrap();
    let analysis = &with_rules["result"]["analyses"][0];
    for key in ["morphs", "morphOccurrences"] {
        let affix = &analysis[key][1];
        assert_eq!(affix["slot"]["id"], slot_second, "{key}");
        assert_eq!(affix["msa"]["slot"]["id"], slot_second, "{key}");
        let slots = affix["msa"]["slots"].as_array().unwrap();
        assert_eq!(slots[0]["id"], slot_first, "{key}");
        assert_eq!(slots[1]["id"], slot_second, "{key}");
    }
    let from_sink: serde_json::Value = serde_json::from_str(
        &super::render_with_occurrences(
            &grammar,
            &sink,
            sink.root(),
            "kumata",
            &outcome,
            &[],
            Duration::ZERO,
            &metadata,
            None,
            true,
        )
        .unwrap(),
    )
    .unwrap();
    let sink_affix = &from_sink["result"]["analyses"][0]["morphs"][1];
    assert_eq!(sink_affix["slot"]["id"], slot_second);
    assert_eq!(sink_affix["msa"]["slot"]["id"], slot_second);
}

#[test]
fn multi_slot_affix_via_serve_parse_and_ambiguous_sink_fallback() {
    let (snapshot, slot_first, slot_second) = multi_slot_snapshot(false);
    let metadata = super::metadata_from_snapshot(snapshot.clone(), "snapshot");
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let semantic_hash = metadata.grammar_hash.clone().unwrap_or_default();
    let session = crate::Session::open(
        std::sync::Arc::new(grammar),
        crate::GrammarSource {
            semantic_hash,
            writing_system_digest: metadata.writing_system_digest.clone(),
        },
        pg_parse::EngineConfig::browser(),
        crate::LoadReport {
            metadata,
            ..crate::LoadReport::default()
        },
    );
    let response = crate::handle_line(
        &session,
        r#"{"id":"1","op":"parse","word":"kumata","traceDetails":true,"morphOccurrences":true}"#,
        &crate::CallCtx {
            cancel: &crate::CancelToken::new(),
            marks: None,
        },
    );
    let value = serde_json::to_value(response).unwrap();
    let analysis = &value["result"]["result"]["analyses"][0];
    assert_eq!(analysis["morphs"][1]["slot"]["id"], slot_second, "{value}");
    assert_eq!(
        analysis["morphOccurrences"][1]["slot"]["id"], slot_second,
        "{value}"
    );
    assert_eq!(analysis["morphs"][1]["msa"]["slots"][0]["id"], slot_first);
    assert_eq!(analysis["morphs"][1]["msa"]["slots"][1]["id"], slot_second);
}

#[test]
fn ambiguous_multi_slot_sink_fallback_reports_null_instead_of_first() {
    let (snapshot, slot_first, slot_second) = multi_slot_snapshot(true);
    let metadata = super::metadata_from_snapshot(snapshot.clone(), "snapshot");
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let (outcome, reports) = morpher.parse_word_run(
        "kumata",
        &pg_parse::ParseOptions::default().with_rules_fired(true),
        &pg_parse::ParseRun::default().trace(&sink),
    );
    assert_eq!(outcome.analyses.len(), 1);
    let mut fired_first = reports.rules_fired[0].clone();
    let mut fired_second = reports.rules_fired[0].clone();
    let (tid_first, tid_second) = (
        pg_grammar::model::TemplateId(0),
        pg_grammar::model::TemplateId(1),
    );
    for rule in &mut fired_first {
        if let pg_rules::extras::FiredRule::Morphological { slot, .. } = rule {
            *slot = Some((tid_first, 0));
        }
    }
    for rule in &mut fired_second {
        if let pg_rules::extras::FiredRule::Morphological { slot, .. } = rule {
            *slot = Some((tid_second, 0));
        }
    }
    let both = ParseOutcome {
        partials: Vec::new(),
        analyses: vec![outcome.analyses[0].clone(), outcome.analyses[0].clone()],
        structured: vec![outcome.structured[0].clone(), outcome.structured[0].clone()],
        capped: outcome.capped,
        capture_capped: outcome.capture_capped,
        word_mem_capped: outcome.word_mem_capped,
        depth_capped: outcome.depth_capped,
        memo_capped: outcome.memo_capped,
        memo_overflow: outcome.memo_overflow,
        invalid_shape: outcome.invalid_shape,
        invalid_shape_position: outcome.invalid_shape_position,
        work_steps: outcome.work_steps,
        timed_out: outcome.timed_out,
        guessed: outcome.guessed,
        candidates_generated: outcome.candidates_generated,
        cost: outcome.cost,
        wildcard: outcome.wildcard,
        refused_listed_stem_guesses: Vec::new(),
    };
    let per_reading = vec![fired_first, fired_second];
    let with_rules: serde_json::Value = serde_json::from_str(
        &super::render_with_details(
            &grammar,
            &sink,
            sink.root(),
            "kumata",
            &both,
            &[],
            Duration::ZERO,
            &metadata,
            None,
            true,
            Some(&per_reading),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        with_rules["result"]["analyses"][0]["morphs"][1]["slot"]["id"],
        slot_first
    );
    assert_eq!(
        with_rules["result"]["analyses"][1]["morphs"][1]["slot"]["id"],
        slot_second
    );
    // Synthesize a conflicting TemplateSynthesisOutput event to confirm the sink-only fallback refuses to guess.
    let root = sink.root().unwrap();
    let word = sink.node(root).input.unwrap();
    let rid =
        pg_grammar::model::MRuleId(grammar.templates[tid_first.0 as usize].slots[0].rules[0].0);
    use pg_rules::trace::TraceSink;
    let first_ev = [pg_rules::trace::TemplateSlotOutcome {
        slot_index: 0,
        status: pg_rules::trace::TemplateSlotStatus::Applied,
        selected_rule: Some(rid),
    }];
    let second_ev = [pg_rules::trace::TemplateSlotOutcome {
        slot_index: 0,
        status: pg_rules::trace::TemplateSlotStatus::Applied,
        selected_rule: Some(rid),
    }];
    sink.end_apply_template_with_slots(root, tid_first, &word, true, &first_ev);
    sink.end_apply_template_with_slots(root, tid_second, &word, true, &second_ev);
    let from_sink: serde_json::Value = serde_json::from_str(
        &super::render(
            &grammar,
            &sink,
            Some(root),
            "kumata",
            &outcome,
            &[],
            Duration::ZERO,
            &metadata,
            None,
        )
        .unwrap(),
    )
    .unwrap();
    assert!(from_sink["result"]["analyses"][0]["morphs"][1]["slot"].is_null());
    assert_eq!(
        from_sink["result"]["analyses"][0]["morphs"][1]["msa"]["slots"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn failed_template_synthesis_event_does_not_pollute_sink_fallback() {
    let (mut snapshot, slot_first, slot_second) = multi_slot_snapshot(false);
    snapshot.morphology.parts_of_speech[0].affix_templates[0].suffix_slots =
        vec![slot_first, slot_second.clone()];
    let metadata = super::metadata_from_snapshot(snapshot.clone(), "snapshot");
    let (grammar, _) = compile_grammar(&snapshot).unwrap();
    let grammar = std::sync::Arc::new(grammar);
    let sink = pg_rules::trace::TreeTraceSink::with_failure_context();
    let morpher = pg_parse::Morpher::new(grammar.clone(), usize::MAX);
    let outcome = morpher
        .parse_word_run(
            "kumata",
            &pg_parse::ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert_eq!(outcome.analyses.len(), 1);
    let root = sink.root().unwrap();
    let word = sink.node(root).input.unwrap();
    let tid = pg_grammar::model::TemplateId(0);
    let rid = pg_grammar::model::MRuleId(grammar.templates[0].slots[0].rules[0].0);
    use pg_rules::trace::TraceSink;
    let applied_slot = [pg_rules::trace::TemplateSlotOutcome {
        slot_index: 0,
        status: pg_rules::trace::TemplateSlotStatus::Applied,
        selected_rule: Some(rid),
    }];
    sink.end_apply_template_with_slots(root, tid, &word, false, &applied_slot);
    let from_sink: serde_json::Value = serde_json::from_str(
        &super::render(
            &grammar,
            &sink,
            Some(root),
            "kumata",
            &outcome,
            &[],
            Duration::ZERO,
            &metadata,
            None,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        from_sink["result"]["analyses"][0]["morphs"][1]["slot"]["id"],
        slot_second
    );
}
