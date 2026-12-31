//! Unit and integration tests for `queryWords` (`#1747`).

use std::collections::BTreeMap;
use std::sync::Arc;

use pg_grammar::catalog::{
    CatalogAllomorph, CatalogEntry, CatalogLexicon, CatalogMsa, CatalogMsaKind, CatalogPos,
    CatalogSense,
};
use pg_grammar::model::{
    AllomorphSource, Grammar, MorphemeInfo, MorphemeOwner, PosInfo, SourceMorphPlacement,
};
use pg_lexicon::{AddRequest, EntryId};
use pg_parse::{EngineConfig, WordAnalysis};
use pg_snapshot::{FwClass, MorphType};
use serde_json::{json, Value};

use crate::verdict::{Status, WordVerdict};
use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Session};

const ROOTS_XML: &str = include_str!("../../../tests/data/screen-guess-roots-grammar.xml");
const TRACE_FAMILY_XML: &str = include_str!("../../../../pg-parse/tests/data/trace-family.xml");

fn session_of(grammar: Grammar) -> Session {
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli().with_guess(Some(false)),
        LoadReport::default(),
    )
}

fn call_raw(session: &Session, request: Value) -> Value {
    let cancel = CancelToken::new();
    let response = crate::handle_line(
        session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    serde_json::to_value(&response).expect("response serializes")
}

fn call_ok(session: &Session, request: Value) -> Value {
    let answer = call_raw(session, request);
    assert_eq!(answer["type"], "result", "{answer}");
    answer
}

fn morph_query(item: &str) -> Value {
    json!({
        "version": "motif.query.v2",
        "from": "wordforms",
        "where": { "morph": item }
    })
}

fn or_query(items: &[&str]) -> Value {
    json!({
        "version": "motif.query.v2",
        "from": "wordforms",
        "where": {
            "or": items.iter().map(|i| json!({ "morph": i })).collect::<Vec<_>>()
        }
    })
}

fn qw_req(query: Value, words: &[&str]) -> Value {
    json!({
        "id": "qw",
        "op": "queryWords",
        "query": query,
        "words": words,
    })
}

fn build_synthetic_multi_msa_grammar() -> Grammar {
    let mut g = pg_grammar::load(ROOTS_XML).expect("roots grammar loads");
    let e_a = "11111111-1111-1111-1111-111111111111";
    let e_b = "22222222-2222-2222-2222-222222222222";
    let m_a1 = "aaaa1111-1111-1111-1111-111111111111";
    let m_b1 = "bbbb1111-1111-1111-1111-111111111111";
    let infl_t = "cccc1111-1111-1111-1111-111111111111";
    let f_1 = "dddd1111-1111-1111-1111-111111111111";
    let f_2 = "eeee1111-1111-1111-1111-111111111111";
    let pos_parent = "99990000-0000-0000-0000-000000000001";
    let pos_child = "99990000-0000-0000-0000-000000000002";

    g.syn_features.set_pos_info(vec![
        PosInfo {
            bit: 0,
            guid: Some(pos_parent.into()),
            id: pos_parent.into(),
            name: Some("Noun".into()),
            abbreviation: "n".into(),
            parent_bit: None,
            parent_guid: None,
        },
        PosInfo {
            bit: 1,
            guid: Some(pos_child.into()),
            id: pos_child.into(),
            name: Some("Proper Noun".into()),
            abbreviation: "pn".into(),
            parent_bit: Some(0),
            parent_guid: Some(pos_parent.into()),
        },
    ]);

    g.morphemes.clear();
    g.morphemes.push(MorphemeInfo {
        xml_key: "m0".into(),
        source_msa_guid: Some(m_a1.into()),
        source_msa_class: Some(FwClass::MoStemMsa),
        source_infl_type_guid: Some(infl_t.into()),
        owner: Some(MorphemeOwner {
            entry_guid: e_a.into(),
            keys_by_infl_type: false,
        }),
        morph_id: Some("kat".into()),
        gloss: Some("AV".into()),
        stratum: pg_grammar::model::StratumId(0),
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });
    g.morphemes.push(MorphemeInfo {
        xml_key: "m1".into(),
        source_msa_guid: Some(m_b1.into()),
        source_msa_class: Some(FwClass::MoDerivAffMsa),
        source_infl_type_guid: None,
        owner: Some(MorphemeOwner {
            entry_guid: e_b.into(),
            keys_by_infl_type: false,
        }),
        morph_id: Some("sfx".into()),
        gloss: Some("CAUS".into()),
        stratum: pg_grammar::model::StratumId(0),
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });
    g.mpr_features.push(pg_grammar::model::MprFeatureDef {
        xml_id: "mpr-cls1".into(),
        name: "ClassOne".into(),
        abbreviation: Some("C1".into()),
        description: None,
    });
    if let Some(entry) = g.entries.first_mut() {
        entry.source_guid = Some(e_a.into());
        entry.morpheme = pg_grammar::model::MorphemeId(0);
        entry.mpr.insert(pg_grammar::model::MprId(0));
    }
    if g.allomorph_sources.is_empty() {
        g.allomorph_sources = vec![AllomorphSource {
            form_guids: vec![Some(f_1.into())],
            form_texts: vec![Some("kat".into())],
            omitted: false,
            placement: SourceMorphPlacement::Append,
        }];
    } else {
        g.allomorph_sources[0].form_guids = vec![Some(f_1.into())];
        if g.allomorph_sources.len() > 1 {
            g.allomorph_sources[1].form_guids = vec![Some(f_2.into())];
        }
    }

    let mut cat_entries = BTreeMap::new();
    cat_entries.insert(
        e_a.into(),
        CatalogEntry {
            citation_form: BTreeMap::new(),
            lexeme_form: BTreeMap::new(),
            morph_type: MorphType::Stem,
            homograph: None,
            allomorphs: vec![CatalogAllomorph {
                id: f_1.into(),
                forms: BTreeMap::new(),
                morph_type: MorphType::Stem,
            }],
            senses: vec![CatalogSense {
                id: "s1".into(),
                gloss: BTreeMap::from([("en".into(), "AV".into())]),
                definition: BTreeMap::new(),
                msa_id: Some(m_a1.into()),
            }],
            msas: vec![CatalogMsa {
                id: m_a1.into(),
                kind: CatalogMsaKind::Stem,
                part_of_speech: Some(pos_child.into()),
                from_part_of_speech: None,
                to_part_of_speech: None,
                sem_ops: None,
                inflection_class: None,
                feature_set: None,
            }],
            complex_form_links: Vec::new(),
            is_abstract: false,
        },
    );
    cat_entries.insert(
        e_b.into(),
        CatalogEntry {
            citation_form: BTreeMap::new(),
            lexeme_form: BTreeMap::new(),
            morph_type: MorphType::Suffix,
            homograph: None,
            allomorphs: Vec::new(),
            senses: vec![CatalogSense {
                id: "s2".into(),
                gloss: BTreeMap::from([("en".into(), "CAUS".into())]),
                definition: BTreeMap::new(),
                msa_id: Some(m_b1.into()),
            }],
            msas: vec![CatalogMsa {
                id: m_b1.into(),
                kind: CatalogMsaKind::Derivational,
                part_of_speech: None,
                from_part_of_speech: None,
                to_part_of_speech: None,
                sem_ops: None,
                inflection_class: None,
                feature_set: None,
            }],
            complex_form_links: Vec::new(),
            is_abstract: false,
        },
    );
    g.lexicon_catalog = Some(CatalogLexicon {
        default_analysis_ws: Some("en".into()),
        default_vernacular_ws: None,
        parts_of_speech: BTreeMap::from([(
            pos_parent.into(),
            CatalogPos {
                abbr: BTreeMap::from([("en".into(), "n".into())]),
                name: BTreeMap::from([("en".into(), "Noun".into())]),
                catalog_source_id: None,
            },
        )]),
        entries: cat_entries,
        links_kept: false,
        word_forms: None,
        translation_revision: None,
        ir_schema_version: None,
        sem_compile_warnings: vec![],
        wfi_glosses: BTreeMap::new(),
        inflection_classes: BTreeMap::new(),
        feature_defs: BTreeMap::new(),
        feature_values: BTreeMap::new(),
        feature_sets: vec![],
    });
    g
}

fn first_root_entry_id(grammar: &Grammar) -> String {
    let e = &grammar.entries[0];
    e.source_guid
        .as_deref()
        .unwrap_or(&e.authored_id)
        .to_string()
}

#[test]
fn unsupported_operators_and_unknown_ids_refuse_explicitly() {
    let session = session_of(pg_grammar::load(ROOTS_XML).expect("roots loads"));
    for op in ["and", "not", "seq", "phon", "env"] {
        let q = json!({
            "version": "motif.query.v2",
            "from": "wordforms",
            "where": { op: [] }
        });
        let err = call_raw(&session, qw_req(q, &["kat"]));
        assert_eq!(err["type"], "error", "{op}: {err}");
        assert_eq!(err["code"], "unsupported_query", "{op}: {err}");
    }
    for item in ["root:kat", "pfx:a", "sfx:b", "text:kat"] {
        let err = call_raw(&session, qw_req(morph_query(item), &["kat"]));
        assert_eq!(err["type"], "error", "{item}: {err}");
        assert_eq!(err["code"], "unsupported_query", "{item}: {err}");
    }
    let bogus_guid = "00000000-0000-0000-0000-000000000099";
    for item in [
        format!("entry:{bogus_guid}"),
        format!("msa:{bogus_guid}"),
        format!("form:{bogus_guid}"),
        bogus_guid.to_string(),
        "entry:pgl_missing123".to_string(),
    ] {
        let err = call_raw(&session, qw_req(morph_query(&item), &["kat"]));
        assert_eq!(err["type"], "error", "{item}: {err}");
        assert_eq!(err["code"], "query_refused", "{item}: {err}");
        assert_eq!(err["reason"], "mark.unknown-id", "{item}: {err}");
    }
}

#[test]
fn zero_match_category_or_gloss_returns_absent_status_and_not_used_rows() {
    let session = session_of(build_synthetic_multi_msa_grammar());
    let ans = call_ok(
        &session,
        qw_req(morph_query("root.class:nonexistent"), &["kat", "zzz"]),
    );
    assert_eq!(ans["queryStatus"]["state"], "absent");
    assert_eq!(ans["queryStatus"]["members"][0]["status"], "absent");
    assert_eq!(ans["queryStatus"]["members"][0]["kind"], "category");
    assert_eq!(ans["queryStatus"]["members"][0]["entries"], 0);
    assert_eq!(ans["queryStatus"]["members"][0]["msas"], 0);
    assert_eq!(ans["queryStatus"]["members"][0]["suppliedEntries"], 0);
    assert_eq!(ans["counts"]["notUsed"], 2);
    assert_eq!(ans["rows"][0]["answer"], "not-used");
    assert_eq!(ans["rows"][1]["answer"], "not-used");

    let gloss_ans = call_ok(&session, qw_req(morph_query("NOGLOSS"), &["kat"]));
    assert_eq!(gloss_ans["queryStatus"]["state"], "absent");
    assert_eq!(gloss_ans["queryStatus"]["members"][0]["status"], "absent");
    assert_eq!(gloss_ans["counts"]["notUsed"], 1);
}

#[test]
fn resolve_handles_entry_msa_pair_and_rejects_cross_morph_match() {
    let g = build_synthetic_multi_msa_grammar();
    let e_a = "11111111-1111-1111-1111-111111111111";
    let m_a1 = "aaaa1111-1111-1111-1111-111111111111";
    let m_b1 = "bbbb1111-1111-1111-1111-111111111111";

    // Wrong pairing (entry A with MSA B) must refuse.
    let targets =
        super::resolve::resolve_query(&morph_query(&format!("entry:{e_a}:{m_b1}")), &g, &[], None);
    assert!(targets.is_err());

    // Valid pairing (entry A with MSA A1) resolves solely to morpheme 0.
    let resolved =
        super::resolve::resolve_query(&morph_query(&format!("entry:{e_a}:{m_a1}")), &g, &[], None)
            .expect("valid entry:ID:MSA resolves");
    assert!(resolved.unconditional_keys.contains_grammar(0));
    assert!(!resolved.unconditional_keys.contains_grammar(1));

    // A verdict with entry A's OTHER morpheme (id 2) and MSA B (id 1) must NOT match!
    let cross_morph = WordVerdict {
        status: Status::Accepted,
        analyses: Vec::new(),
        structured: vec![WordAnalysis {
            morpheme_ids: vec![2, 1],
            morph_occurrences: Vec::new(),
            root_morpheme_index: 0,
            pos_id: Some(0),
            syn_fs: pg_featstruct::FeatureStruct::EMPTY,
            mpr: Default::default(),
            guessed: false,
            guessed_string: None,
            guessed_pattern: None,
            provenance: pg_parse::AnalysisProvenance::Grammar,
            supplied_root: None,
            morpheme_roots: Vec::new(),
            compound_plan: None,
        }],
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        invalid_shape: false,
        invalid_shape_position: None,
        timed_out: false,
        cancelled: false,
        guessed: false,
        candidates_generated: 1,
        work_steps: 1,
        had_duplicates: false,
        revision: pg_lexicon::Revision::initial(),
    };
    assert!(!resolved.verdict_matches(&cross_morph));

    // A verdict containing morpheme 0 (both entry A and MSA A1 on the same morph) MUST match.
    let same_morph = WordVerdict {
        structured: vec![WordAnalysis {
            morpheme_ids: vec![0, 1],
            ..cross_morph.structured[0].clone()
        }],
        ..cross_morph
    };
    assert!(resolved.verdict_matches(&same_morph));
}

#[test]
fn resolve_handles_class_gloss_union_and_transitive_root_class() {
    let g = build_synthetic_multi_msa_grammar();
    // Transitive root.class:Noun picks up Proper Noun child (morpheme 0).
    let cat = super::resolve::resolve_query(&morph_query("root.class:Noun"), &g, &[], None)
        .expect("category resolves");
    assert_eq!(cat.status.members[0].entries, 1);
    assert_eq!(cat.status.members[0].msas, 1);
    assert!(cat.unconditional_keys.contains_grammar(0));

    // Gloss union matches "av" case-insensitively.
    let gloss =
        super::resolve::resolve_query(&morph_query("av"), &g, &[], None).expect("gloss resolves");
    assert!(gloss.unconditional_keys.contains_grammar(0));
    assert!(!gloss.unconditional_keys.contains_grammar(1));

    // Morph kind matches "stem" -> 0, "derivational" -> 1.
    let stem = super::resolve::resolve_query(&morph_query("stem"), &g, &[], None)
        .expect("stem kind resolves");
    assert!(stem.unconditional_keys.contains_grammar(0));
    assert!(!stem.unconditional_keys.contains_grammar(1));

    let deriv = super::resolve::resolve_query(&morph_query("derivational"), &g, &[], None)
        .expect("derivational kind resolves");
    assert!(deriv.unconditional_keys.contains_grammar(1));
    assert!(!deriv.unconditional_keys.contains_grammar(0));

    // Inflection class (MPR feature name/abbr/xml_id) matches morpheme 0.
    for tok in ["classone", "c1", "mpr-cls1"] {
        let infl = super::resolve::resolve_query(&morph_query(tok), &g, &[], None)
            .expect("infl class resolves");
        assert!(infl.unconditional_keys.contains_grammar(0), "{tok}");
    }

    // `or` combines multiple clauses cleanly.
    let combined = super::resolve::resolve_query(&or_query(&["AV", "CAUS"]), &g, &[], None)
        .expect("or resolves");
    assert_eq!(combined.status.members.len(), 2);
    assert!(combined.unconditional_keys.contains_grammar(0));
    assert!(combined.unconditional_keys.contains_grammar(1));

    // Bare GUID matches entry, MSA, inflType, and form.
    for guid in [
        "11111111-1111-1111-1111-111111111111",
        "aaaa1111-1111-1111-1111-111111111111",
        "cccc1111-1111-1111-1111-111111111111",
        "dddd1111-1111-1111-1111-111111111111",
    ] {
        let res = super::resolve::resolve_query(&morph_query(guid), &g, &[], None)
            .expect("bare guid resolves");
        assert_eq!(
            res.status.state,
            super::resolve::QueryMemberState::Followed,
            "{guid}"
        );
        assert!(res.all_keys.contains_grammar(0), "{guid}");
    }
}

#[test]
fn or_with_form_filter_does_not_exclude_unconditional_entry_hits() {
    let g = build_synthetic_multi_msa_grammar();
    let e_b = "22222222-2222-2222-2222-222222222222";
    let f_1 = "dddd1111-1111-1111-1111-111111111111";

    let resolved = super::resolve::resolve_query(
        &or_query(&[&format!("form:{f_1}"), &format!("entry:{e_b}")]),
        &g,
        &[],
        None,
    )
    .expect("or with form resolves");
    assert!(resolved.has_form_filter());

    // Verdict using entry B (morpheme 1) with a DIFFERENT allomorph id (99) MUST match.
    let uses_e_b = WordVerdict {
        status: Status::Accepted,
        analyses: Vec::new(),
        structured: vec![WordAnalysis {
            morpheme_ids: vec![1],
            morph_occurrences: vec![pg_parse::MorphOccurrence {
                allomorph_id: 99,
                morpheme_id: 1,
                order: 0,
                application: None,
                subsumed: None,
            }],
            root_morpheme_index: 0,
            pos_id: Some(0),
            syn_fs: pg_featstruct::FeatureStruct::EMPTY,
            mpr: Default::default(),
            guessed: false,
            guessed_string: None,
            guessed_pattern: None,
            provenance: pg_parse::AnalysisProvenance::Grammar,
            supplied_root: None,
            morpheme_roots: Vec::new(),
            compound_plan: None,
        }],
        capped: false,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        invalid_shape: false,
        invalid_shape_position: None,
        timed_out: false,
        cancelled: false,
        guessed: false,
        candidates_generated: 1,
        work_steps: 1,
        had_duplicates: false,
        revision: pg_lexicon::Revision::initial(),
    };
    assert!(resolved.verdict_matches(&uses_e_b));

    // Verdict using morpheme 0 with a DIFFERENT allomorph id (99 != 0) must NOT match.
    let wrong_form = WordVerdict {
        structured: vec![WordAnalysis {
            morpheme_ids: vec![0],
            morph_occurrences: vec![pg_parse::MorphOccurrence {
                allomorph_id: 99,
                morpheme_id: 0,
                order: 0,
                application: None,
                subsumed: None,
            }],
            ..uses_e_b.structured[0].clone()
        }],
        ..uses_e_b
    };
    assert!(!resolved.verdict_matches(&wrong_form));
}

#[test]
fn multi_search_cache_proof_without_and_with_screen() {
    let g = pg_grammar::load(TRACE_FAMILY_XML).expect("trace-family loads");
    let entry_id = first_root_entry_id(&g);
    let session = session_of(g).without_screen();

    // Search 1: parses and fills VerdictCache + MorphemeIndex.
    let first = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{entry_id}")), &["tok", "zzz"]),
    );
    assert!(first["grammarId"].is_string());
    assert!(first["configHash"].is_string());
    assert!(first["inputsStamp"].is_string());
    assert!(first["cacheStats"]["parsed"].as_u64().unwrap() >= 1);
    assert_eq!(first["cacheStats"]["screened"], 0);

    // Search 2: served entirely from MorphemeIndex + VerdictCache with 0 parses and 0 screens.
    let second = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{entry_id}")), &["tok", "zzz"]),
    );
    assert_eq!(second["cacheStats"]["parsed"], 0, "{second}");
    assert_eq!(second["cacheStats"]["screened"], 0, "{second}");
    assert_eq!(second["cacheStats"]["indexHits"], 2, "{second}");
    assert_eq!(second["rows"][0]["source"], "index");
    assert_eq!(second["rows"][1]["source"], "index");
    let expected_rows: Value = Value::Array(
        first["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let mut copy = r.clone();
                copy["source"] = json!("index");
                copy
            })
            .collect(),
    );
    assert_eq!(second["rows"], expected_rows);
}

#[test]
fn case_policy_script_filter_mixed_script_and_non_word_rules() {
    let g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let entry_id = first_root_entry_id(&g);
    let session = session_of(g).without_screen();
    call_ok(
        &session,
        json!({
            "op": "textPolicy",
            "id": "p",
            "document": "format = \"pangloss-text-policy/v1\"\n[non_word_rules]\ndigit_mixed = true\n"
        }),
    );

    // Keeps mixed-script words while ignoring non-word matches, letterless tokens, and foreign-script words.
    let mut req = qw_req(
        morph_query(&format!("entry:{entry_id}")),
        &["kat", "Kat", "a1b", "αβγ", "kβt", "1234"],
    );
    req["casePolicy"] = json!("written-then-lower");
    req["scriptFilter"] = json!(true);
    let ans = call_ok(&session, req);

    assert_eq!(ans["rows"][0]["answer"], "used");
    assert_eq!(ans["rows"][0]["form"], "written");
    assert_eq!(ans["rows"][1]["answer"], "used");
    assert_eq!(ans["rows"][1]["form"], "lowercase");
    assert_eq!(ans["rows"][2]["answer"], "ignored");
    assert!(
        ans["rows"][2]["ruleId"].is_string(),
        "digit_mixed ruleId: {}",
        ans["rows"][2]
    );
    assert_eq!(ans["rows"][3]["answer"], "ignored");
    assert_eq!(ans["rows"][3]["reason"], "script.outside");
    assert_ne!(
        ans["rows"][4]["answer"], "ignored",
        "mixed-script must be kept: {}",
        ans["rows"][4]
    );
    assert_eq!(ans["rows"][5]["answer"], "ignored");
    assert!(
        ans["rows"][5]["reason"] == "script.outside" || ans["rows"][5]["ruleId"].is_string(),
        "letterless token must be ignored: {}",
        ans["rows"][5]
    );

    // Without text policy, explicit scriptFilter still marks letterless tokens as script.outside.
    let mut no_policy = qw_req(
        morph_query(&format!("entry:{entry_id}")),
        &["1234", "αβγ", "kβt"],
    );
    no_policy["scriptFilter"] = json!(true);
    let np_ans = call_ok(&session, no_policy);
    assert_eq!(np_ans["rows"][0]["answer"], "ignored");
    assert_eq!(np_ans["rows"][0]["reason"], "script.outside");
    assert_eq!(np_ans["rows"][1]["answer"], "ignored");
    assert_eq!(np_ans["rows"][1]["reason"], "script.outside");
    assert_ne!(np_ans["rows"][2]["answer"], "ignored");

    // Under exact casePolicy, "Kat" is NOT used.
    let mut exact = qw_req(morph_query(&format!("entry:{entry_id}")), &["Kat"]);
    exact["casePolicy"] = json!("exact");
    let exact_ans = call_ok(&session, exact);
    assert_eq!(exact_ans["rows"][0]["answer"], "not-used");
}

#[test]
fn include_analyses_attaches_readings_only_for_used_words_when_requested() {
    // 1. HC XML without authored GUIDs: projection fails honestly -> undecided(confirm.incomplete).
    let raw_g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let raw_id = first_root_entry_id(&raw_g);
    let raw_session = session_of(raw_g).without_screen();
    let mut hc_req = qw_req(morph_query(&format!("entry:{raw_id}")), &["kat"]);
    hc_req["includeAnalyses"] = json!(true);
    let hc_ans = call_ok(&raw_session, hc_req);
    assert_eq!(hc_ans["rows"][0]["answer"], "undecided");
    assert_eq!(hc_ans["rows"][0]["reason"], "confirm.incomplete");

    // 2. Grammar with FieldWorks MSA + MoForm GUIDs: attaches analyses only for used words, from cache on repeat.
    let mut g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let msa_guid = "aaaa0000-0000-0000-0000-000000000001";
    let form_guid = "bbbb0000-0000-0000-0000-000000000001";
    let m_idx = g.entries[0].morpheme.0 as usize;
    g.morphemes[m_idx].source_msa_guid = Some(msa_guid.into());
    let allo_idx = g.entries[0].allomorphs[0].id.0 as usize;
    g.allomorph_sources[allo_idx].form_guids = vec![Some(form_guid.into())];
    let entry_id = first_root_entry_id(&g);
    let session = session_of(g).without_screen();

    let plain = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{entry_id}")), &["kat", "zzz"]),
    );
    assert_eq!(plain["rows"][0]["answer"], "used");
    assert!(plain["rows"][0].get("analyses").is_none());

    let mut with_analyses = qw_req(morph_query(&format!("entry:{entry_id}")), &["kat", "zzz"]);
    with_analyses["includeAnalyses"] = json!(true);
    let ans = call_ok(&session, with_analyses);
    assert_eq!(ans["rows"][0]["answer"], "used");
    assert_eq!(ans["rows"][0]["source"], "index");
    let list = ans["rows"][0]["analyses"]
        .as_array()
        .expect("analyses array");
    assert!(!list.is_empty());
    assert!(list[0]["morphs"].is_array());
    assert_eq!(list[0]["morphs"][0]["msa"], msa_guid);
    assert_eq!(list[0]["morphs"][0]["form"], form_guid);
    assert_eq!(ans["rows"][1]["answer"], "not-used");
    assert!(ans["rows"][1].get("analyses").is_none());
}

#[test]
fn stopped_cached_verdict_is_undecided_never_not_used() {
    let g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let entry_id = first_root_entry_id(&g);
    let session = session_of(g).without_screen();
    let rev = session.parse_view_of(0).revision;

    let stopped = Arc::new(WordVerdict {
        status: Status::Incomplete,
        analyses: Vec::new(),
        structured: Vec::new(),
        capped: true,
        capture_capped: false,
        word_mem_capped: false,
        depth_capped: false,
        invalid_shape: false,
        invalid_shape_position: None,
        timed_out: false,
        cancelled: false,
        guessed: false,
        candidates_generated: 5,
        work_steps: 5,
        had_duplicates: false,
        revision: rev,
    });
    session.cache_verdict_of(0, "kat", stopped);

    let ans = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{entry_id}")), &["kat"]),
    );
    assert_eq!(ans["rows"][0]["answer"], "undecided");
    assert_eq!(ans["rows"][0]["reason"], "parse.work_limit");
    assert_eq!(ans["counts"]["undecided"], 1);
    assert_eq!(ans["counts"]["notUsed"], 0);
}

#[test]
fn cancel_returns_settled_prefix_with_stop_reason() {
    let g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let entry_id = first_root_entry_id(&g);
    let session = session_of(g).without_screen();

    let cancel = CancelToken::new();
    cancel.cancel();
    let req = qw_req(morph_query(&format!("entry:{entry_id}")), &["kat", "zzz"]);
    let response = crate::handle_line(
        &session,
        &req.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let ans: Value = serde_json::to_value(&response).unwrap();
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["stopReason"], "cancelled");
    assert!(ans["rows"].as_array().unwrap().is_empty());
}

#[test]
fn supplied_root_active_inactive_and_inputs_stamp_changes_on_edit() {
    let g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let session = session_of(g).without_screen();
    let lex = session.lexicon().unwrap();
    let mut doc = lex.export_document();
    doc.gloss_language = Some("en".into());
    lex.import_document(doc).expect("enable gloss language");
    let rev0 = session.parse_view_of(0).revision;
    let sig_id = lex.catalog().signatures()[0].id.clone();

    let before = call_ok(&session, qw_req(morph_query("zzz"), &["zzz"]));
    let stamp_before = before["inputsStamp"].as_str().unwrap().to_string();

    let added = lex
        .add(AddRequest {
            stem: "tak".into(),
            gloss: "NEWGLOSS".into(),
            signatures: vec![sig_id],
            expected_revision: Some(rev0),
        })
        .expect("add supplied root");
    let pgl_id: EntryId = added.value.id;

    let after = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{}", pgl_id.as_str())), &["tak"]),
    );
    let stamp_after = after["inputsStamp"].as_str().unwrap().to_string();
    assert_ne!(stamp_before, stamp_after);
    assert_eq!(after["queryStatus"]["state"], "followed");
    assert_eq!(after["queryStatus"]["members"][0]["suppliedEntries"], 1);
    assert_eq!(after["rows"][0]["answer"], "used");

    // Check gloss matches supplied root too.
    let by_gloss = call_ok(&session, qw_req(morph_query("newgloss"), &["tak"]));
    assert_eq!(by_gloss["queryStatus"]["members"][0]["suppliedEntries"], 1);
    assert_eq!(by_gloss["rows"][0]["answer"], "used");
}

#[test]
fn merged_msa_and_secondary_ws_gloss_resolve_cleanly() {
    let mut g = build_synthetic_multi_msa_grammar();
    let e_a = "11111111-1111-1111-1111-111111111111";
    let rep_msa = "aaaa1111-1111-1111-1111-111111111111";
    let merged_msa = "ffff1111-1111-1111-1111-111111111111";
    g.representative_msas
        .insert(merged_msa.into(), rep_msa.into());
    let cat_entry = g
        .lexicon_catalog
        .as_mut()
        .unwrap()
        .entries
        .get_mut(e_a)
        .unwrap();
    cat_entry.senses.push(CatalogSense {
        id: "s-merged".into(),
        gloss: BTreeMap::from([("fr".into(), "NOM_FR".into())]),
        definition: BTreeMap::new(),
        msa_id: Some(merged_msa.into()),
    });

    for item in [
        format!("msa:{merged_msa}"),
        format!("entry:{e_a}:{merged_msa}"),
        merged_msa.to_string(),
        "nom_fr".to_string(),
    ] {
        let resolved = super::resolve::resolve_query(&morph_query(&item), &g, &[], None)
            .unwrap_or_else(|e| panic!("{item}: {e:?}"));
        assert_eq!(
            resolved.status.state,
            super::resolve::QueryMemberState::Followed,
            "{item}"
        );
        assert!(resolved.unconditional_keys.contains_grammar(0), "{item}");
    }
}

#[test]
fn deferred_envelope_fields_return_unsupported_query() {
    let session = session_of(pg_grammar::load(ROOTS_XML).expect("roots loads"));
    for field in ["limit", "side", "group", "score", "fold"] {
        let mut q = morph_query("AV");
        q[field] = json!(1);
        let err = call_raw(&session, qw_req(q, &["kat"]));
        assert_eq!(err["type"], "error", "{field}: {err}");
        assert_eq!(err["code"], "unsupported_query", "{field}: {err}");
    }
}

#[test]
fn cancelled_absent_query_returns_stop_reason_cancelled() {
    let session = session_of(build_synthetic_multi_msa_grammar());
    let cancel = CancelToken::new();
    cancel.cancel();
    let req = qw_req(morph_query("NOGLOSS"), &["kat"]);
    let resp = crate::handle_line(
        &session,
        &req.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    let ans: Value = serde_json::to_value(&resp).unwrap();
    assert_eq!(ans["type"], "result", "{ans}");
    assert_eq!(ans["stopReason"], "cancelled");
    assert!(ans["rows"].as_array().unwrap().is_empty());
}

#[test]
fn end_to_end_form_query_and_multi_grammar_inputs_stamp() {
    let mut g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let form_guid = "bbbb0000-0000-0000-0000-000000000001";
    let allo_idx = g.entries[0].allomorphs[0].id.0 as usize;
    g.allomorph_sources[allo_idx].form_guids = vec![Some(form_guid.into())];
    let session = session_of(g).without_screen();

    let first = call_ok(
        &session,
        qw_req(morph_query(&format!("form:{form_guid}")), &["kat", "zzz"]),
    );
    assert_eq!(first["rows"][0]["answer"], "used");
    assert_eq!(first["rows"][1]["answer"], "not-used");

    let second = call_ok(
        &session,
        qw_req(morph_query(&format!("form:{form_guid}")), &["kat", "zzz"]),
    );
    assert_eq!(second["cacheStats"]["parsed"], 0);
    assert_eq!(second["rows"][0]["source"], "index");
    assert_eq!(second["rows"][1]["source"], "index");

    // Multi-grammar inputsStamp matches ready.inputsStamp exactly.
    let g1 = Arc::new(pg_grammar::load(ROOTS_XML).expect("g1 loads"));
    let g2 = Arc::new(pg_grammar::load(TRACE_FAMILY_XML).expect("g2 loads"));
    let multi = Session::open_multi(vec![
        crate::GrammarInput {
            grammar: g1,
            source: GrammarSource {
                semantic_hash: "11".repeat(32),
                writing_system_digest: None,
            },
            config: EngineConfig::cli().with_guess(Some(false)),
            report: LoadReport::default(),
            language_override: Some("qa".into()),
        },
        crate::GrammarInput {
            grammar: g2,
            source: GrammarSource {
                semantic_hash: "22".repeat(32),
                writing_system_digest: None,
            },
            config: EngineConfig::cli().with_guess(Some(false)),
            report: LoadReport::default(),
            language_override: Some("qb".into()),
        },
    ])
    .expect("multi session opens");
    let ready_stamp = serde_json::to_value(multi.ready()).unwrap()["inputsStamp"]
        .as_str()
        .unwrap()
        .to_string();
    let mut multi_req = qw_req(morph_query("NOGLOSS"), &["kat"]);
    multi_req["language"] = json!("qa");
    let multi_ans = call_ok(&multi, multi_req);
    assert_eq!(multi_ans["inputsStamp"], ready_stamp);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn build_screen_specs_returns_empty_for_unresolvable_clitic_stem_or_owned_xml_key() {
    let mut g = build_synthetic_multi_msa_grammar();
    let e_a = "11111111-1111-1111-1111-111111111111";
    // Add an affix-like morpheme with owner set and no MSA/infl_type GUID (unresolvable by KIND_AFFIX).
    let unresolvable_m = g.morphemes.len() as u32;
    g.morphemes.push(MorphemeInfo {
        xml_key: "owned-no-guid".into(),
        source_msa_guid: None,
        source_msa_class: Some(FwClass::MoUnclassifiedAffixMsa),
        source_infl_type_guid: None,
        owner: Some(MorphemeOwner {
            entry_guid: e_a.into(),
            keys_by_infl_type: false,
        }),
        morph_id: None,
        gloss: Some("UNRES".into()),
        stratum: pg_grammar::model::StratumId(0),
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });
    let resolved = super::resolve::resolve_query(&morph_query("unres"), &g, &[], None)
        .expect("resolves unres");
    assert!(resolved.all_keys.contains_grammar(unresolvable_m));
    assert!(
        resolved.screen_specs.is_empty(),
        "must not emit unresolvable KIND_AFFIX: {:?}",
        resolved.screen_specs
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_screen_path_answers_and_subsequent_search_hits_index() {
    let g = pg_grammar::load(ROOTS_XML).expect("roots loads");
    let entry_id = first_root_entry_id(&g);
    let session = session_of(g);

    let first = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{entry_id}")), &["kat", "tak"]),
    );
    assert_eq!(first["rows"][0]["answer"], "used");
    assert_eq!(first["rows"][1]["answer"], "not-used");
    assert_eq!(first["rows"][1]["source"], "screen");
    assert_eq!(first["cacheStats"]["screened"], 2);

    // Search 2: "kat" is served from MorphemeIndex with 0 parses; "tak" was proven `no` by screen (not parsed).
    let second = call_ok(
        &session,
        qw_req(morph_query(&format!("entry:{entry_id}")), &["kat"]),
    );
    assert_eq!(second["cacheStats"]["indexHits"], 1);
    assert_eq!(second["cacheStats"]["screened"], 0);
    assert_eq!(second["cacheStats"]["parsed"], 0);
    assert_eq!(second["rows"][0]["source"], "index");
}

/// Three homophonous roots spelled `kat` (entries A, B, C) and one root `tak` (entry D).
fn homophone_grammar() -> Grammar {
    let entry = |id: &str, shape: &str| {
        format!(
            "<LexicalEntry id=\"{id}\" partOfSpeech=\"n\"><Allomorphs><Allomorph id=\"{id}-1\">\
             <PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs>\
             <Gloss>{id}</Gloss></LexicalEntry>"
        )
    };
    let entries = [
        ("le1", "kat"),
        ("le2", "kat"),
        ("le3", "kat"),
        ("le4", "tak"),
    ];
    let body: String = entries.iter().map(|(id, shape)| entry(id, shape)).collect();
    let start = ROOTS_XML.find("<LexicalEntry ").expect("has entries");
    let end = ROOTS_XML.find("</LexicalEntries>").expect("closes entries");
    let xml = format!("{}{body}{}", &ROOTS_XML[..start], &ROOTS_XML[end..]);
    let mut g = pg_grammar::load(&xml).expect("homophone grammar loads");

    let mut cat_entries = BTreeMap::new();
    g.morphemes.clear();
    let mut sources = Vec::new();
    for (i, gloss) in ["AV", "CAUS", "AV", "OTHER"].into_iter().enumerate() {
        let (entry_id, msa_id, form_id) = (
            homophone_id('e', i),
            homophone_id('a', i),
            homophone_id('f', i),
        );
        g.morphemes.push(MorphemeInfo {
            xml_key: format!("m{i}"),
            source_msa_guid: Some(msa_id.clone()),
            source_msa_class: Some(FwClass::MoStemMsa),
            source_infl_type_guid: None,
            owner: Some(MorphemeOwner {
                entry_guid: entry_id.clone(),
                keys_by_infl_type: false,
            }),
            morph_id: Some(form_id.clone()),
            gloss: Some(gloss.into()),
            stratum: pg_grammar::model::StratumId(0),
            properties: Vec::new(),
            co_occurrence: Vec::new(),
        });
        g.entries[i].source_guid = Some(entry_id.clone());
        g.entries[i].morpheme = pg_grammar::model::MorphemeId(i as u32);
        sources.push(AllomorphSource {
            form_guids: vec![Some(form_id.clone())],
            form_texts: vec![None],
            omitted: false,
            placement: SourceMorphPlacement::Append,
        });
        let pos = if i == 1 { "v" } else { "n" };
        cat_entries.insert(
            entry_id,
            CatalogEntry {
                citation_form: BTreeMap::new(),
                lexeme_form: BTreeMap::new(),
                morph_type: MorphType::Stem,
                homograph: None,
                allomorphs: Vec::new(),
                senses: vec![CatalogSense {
                    id: format!("s{i}"),
                    gloss: BTreeMap::from([("en".into(), gloss.into())]),
                    definition: BTreeMap::new(),
                    msa_id: Some(msa_id.clone()),
                }],
                msas: vec![CatalogMsa {
                    id: msa_id,
                    kind: CatalogMsaKind::Stem,
                    part_of_speech: Some(pos.into()),
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                }],
                complex_form_links: Vec::new(),
                is_abstract: false,
            },
        );
    }
    g.allomorph_sources = sources;
    g.syn_features.set_pos_info(
        [("n", "Noun"), ("v", "Verb")]
            .into_iter()
            .enumerate()
            .map(|(bit, (abbr, name))| PosInfo {
                bit: bit as u32 as _,
                guid: Some(abbr.into()),
                id: abbr.into(),
                name: Some(name.into()),
                abbreviation: abbr.into(),
                parent_bit: None,
                parent_guid: None,
            })
            .collect(),
    );
    g.lexicon_catalog = Some(CatalogLexicon {
        default_analysis_ws: Some("en".into()),
        default_vernacular_ws: None,
        parts_of_speech: BTreeMap::new(),
        entries: cat_entries,
        links_kept: false,
        word_forms: None,
        translation_revision: None,
        ir_schema_version: None,
        sem_compile_warnings: vec![],
        wfi_glosses: BTreeMap::new(),
        inflection_classes: BTreeMap::new(),
        feature_defs: BTreeMap::new(),
        feature_values: BTreeMap::new(),
        feature_sets: vec![],
    });
    g
}

fn homophone_id(kind: char, index: usize) -> String {
    format!("{kind}{kind}{kind}{kind}0000-0000-0000-0000-00000000000{index}")
}

/// The indices of `row`'s readings whose one morph carries the MSA of one of `entries`.
fn readings_of(row: &Value, entries: &[usize]) -> Vec<usize> {
    let msas: Vec<String> = entries.iter().map(|&i| homophone_id('a', i)).collect();
    row["analyses"]
        .as_array()
        .expect("analyses")
        .iter()
        .enumerate()
        .filter(|(_, a)| msas.iter().any(|m| a["morphs"][0]["msa"] == **m))
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn used_rows_name_the_matching_readings_from_parse_and_from_index() {
    let (entry, msa) = (homophone_id('e', 1), homophone_id('a', 1));
    let cases: Vec<(Value, &[usize])> = vec![
        (morph_query("AV"), &[0, 2]),
        (morph_query("root.class:v"), &[1]),
        (morph_query(&format!("entry:{entry}")), &[1]),
        (morph_query(&format!("msa:{msa}")), &[1]),
        (morph_query(&format!("form:{}", homophone_id('f', 2))), &[2]),
        (morph_query(&format!("entry:{entry}:{msa}")), &[1]),
        (
            or_query(&[
                &format!("entry:{entry}"),
                &format!("form:{}", homophone_id('f', 0)),
            ]),
            &[0, 1],
        ),
    ];
    for (query, entries) in cases {
        let session = session_of(homophone_grammar()).without_screen();
        let mut req = qw_req(query.clone(), &["kat"]);
        req["includeAnalyses"] = json!(true);
        for source in ["parse", "index"] {
            let answer = call_ok(&session, req.clone());
            let row = &answer["rows"][0];
            assert_eq!(row["source"], source, "{query}: {answer}");
            assert_eq!(row["analyses"].as_array().unwrap().len(), 3, "{answer}");
            let expected = readings_of(row, entries);
            assert_eq!(expected.len(), entries.len(), "{query}: {answer}");
            assert_eq!(
                row["matched"],
                json!(expected),
                "{query} {source}: {answer}"
            );
        }
    }
}

#[test]
fn matched_is_absent_without_analyses_and_on_rows_that_are_not_used() {
    let session = session_of(homophone_grammar()).without_screen();
    let answer = call_ok(&session, qw_req(morph_query("AV"), &["kat"]));
    assert!(answer["rows"][0].get("matched").is_none(), "{answer}");
    let mut req = qw_req(morph_query("AV"), &["tak"]);
    req["includeAnalyses"] = json!(true);
    let answer = call_ok(&session, req);
    assert_eq!(answer["rows"][0]["answer"], "not-used", "{answer}");
    assert!(answer["rows"][0].get("matched").is_none(), "{answer}");
}

fn resend_under_a_passed_deadline(session: &Session) -> usize {
    let words = [
        "kat", "tak", "ka", "ak", "akat", "kata", "taka", "tat", "kak", "atak",
    ];
    let mut done = 0;
    for call in 1..=words.len() {
        let mut req = qw_req(morph_query("AV"), &words[done..]);
        req["wordTimeoutMs"] = json!(1);
        let answer = crate::bounds::with_deadline_passed(|| call_ok(session, req));
        let rows = answer["rows"].as_array().unwrap().len();
        assert!(rows >= 1, "call {call} made no progress: {answer}");
        done += rows;
        if done == words.len() {
            return call;
        }
    }
    panic!("{done} of {} words after ten sends", words.len());
}

#[test]
fn a_passed_deadline_still_settles_the_first_word() {
    resend_under_a_passed_deadline(&session_of(homophone_grammar()).without_screen());
    // With a screen, first while its build is interrupted, then once it is built.
    resend_under_a_passed_deadline(&session_of(homophone_grammar()));
    let built = session_of(homophone_grammar());
    call_ok(&built, qw_req(morph_query("AV"), &["ttt"]));
    resend_under_a_passed_deadline(&built);
}

#[test]
fn a_passed_deadline_settles_both_case_forms_of_the_first_word() {
    let session = session_of(homophone_grammar()).without_screen();
    let mut req = qw_req(morph_query("AV"), &["Kat", "kat"]);
    req["casePolicy"] = json!("written-then-lower");
    req["wordTimeoutMs"] = json!(1);
    let answer = crate::bounds::with_deadline_passed(|| call_ok(&session, req));
    assert_eq!(answer["stopReason"], "deadline", "{answer}");
    assert_eq!(answer["rows"].as_array().unwrap().len(), 1, "{answer}");
    // Both forms are searched under the forced parse limit, and a search it stops is never `not-used`.
    assert_eq!(session.parse_runs(), 2, "{answer}");
    assert_eq!(answer["rows"][0]["answer"], "undecided", "{answer}");
    assert_eq!(answer["rows"][0]["reason"], "parse.deadline", "{answer}");
}

#[test]
fn a_spent_max_work_still_settles_the_first_word() {
    let session = session_of(homophone_grammar());
    let words = ["kat", "tak", "ka", "kat", "akat", "kat"];
    let mut done = 0;
    for call in 1..=words.len() {
        let mut req = qw_req(morph_query("AV"), &words[done..]);
        req["maxWork"] = json!(1);
        let answer = call_ok(&session, req);
        let rows = answer["rows"].as_array().unwrap().len();
        assert!(rows >= 1, "call {call} made no progress: {answer}");
        if call == 1 {
            assert_eq!(answer["stopReason"], "work_limit", "{answer}");
        }
        done += rows;
        if done == words.len() {
            return;
        }
    }
    panic!("{done} of {} words settled", words.len());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prepared_query_cache_hits_on_repeated_chunks_and_invalidates_on_query_grammar_and_stems() {
    use crate::screen::{PREPARED_BUILDS, PREPARED_HITS};

    let reset_counters = || {
        PREPARED_BUILDS.with(|c| c.set(0));
        PREPARED_HITS.with(|c| c.set(0));
    };
    let counts = || {
        (
            PREPARED_BUILDS.with(|c| c.get()),
            PREPARED_HITS.with(|c| c.get()),
        )
    };

    // Single grammar: first chunk builds, second chunk with new words hits.
    let session = session_of(homophone_grammar());
    reset_counters();
    let q_av = morph_query("AV");
    let first = call_ok(&session, qw_req(q_av.clone(), &["ttt"]));
    assert_eq!(counts(), (1, 0), "first chunk builds once: {first}");
    let second = call_ok(&session, qw_req(q_av.clone(), &["kat", "tak"]));
    assert_eq!(counts(), (1, 1), "second chunk reuses cache: {second}");
    assert_eq!(second["rows"][0]["answer"], "used", "{second}");
    assert_eq!(second["rows"][1]["answer"], "not-used", "{second}");

    // Query change invalidates cache.
    let q_class = morph_query("root.class:v");
    let third = call_ok(&session, qw_req(q_class.clone(), &["ttt"]));
    assert_eq!(counts(), (2, 1), "changed query rebuilds: {third}");

    // Added stems change invalidates cache via lexicon revision.
    let lex = session.lexicon().unwrap();
    let mut doc = lex.export_document();
    doc.gloss_language = Some("en".into());
    lex.import_document(doc).expect("enable gloss language");
    let rev0 = lex.snapshot().revision().clone();
    let sig_id = lex.catalog().signatures()[0].id.clone();
    lex.add(AddRequest {
        stem: "tat".into(),
        gloss: "newstem".into(),
        signatures: vec![sig_id],
        expected_revision: Some(rev0),
    })
    .expect("add supplied root");
    let fourth = call_ok(&session, qw_req(q_class, &["ttt"]));
    assert_eq!(counts(), (3, 1), "added stem rebuilds: {fourth}");

    // Multi-grammar session: each grammar slot owns its own cache entry.
    let input = |tag: &str| crate::GrammarInput {
        grammar: Arc::new(homophone_grammar()),
        source: crate::GrammarSource {
            semantic_hash: tag.repeat(16),
            writing_system_digest: None,
        },
        config: pg_parse::EngineConfig::cli(),
        report: crate::LoadReport {
            metadata: crate::rich_trace::TraceMetadata {
                vernacular_writing_systems: vec![tag.to_string()],
                ..Default::default()
            },
            ..Default::default()
        },
        language_override: None,
    };
    let multi = Session::open_multi(vec![input("qaa"), input("qab")]).unwrap();
    reset_counters();
    let mut r0 = qw_req(morph_query("AV"), &["kat"]);
    r0["language"] = json!("qaa");
    let _ = call_ok(&multi, r0);
    assert_eq!(counts(), (1, 0), "slot 0 builds");
    let mut r1 = qw_req(morph_query("AV"), &["kat"]);
    r1["language"] = json!("qab");
    let _ = call_ok(&multi, r1);
    assert_eq!(counts(), (2, 0), "slot 1 builds separately");
    let mut r0_again = qw_req(morph_query("AV"), &["ttt"]);
    r0_again["language"] = json!("qaa");
    let _ = call_ok(&multi, r0_again);
    assert_eq!(counts(), (2, 1), "slot 0 hits after slot 1 ran");

    // set_cache_profile clears PreparedQueryCache on every slot.
    multi
        .overlay
        .set_cache_profile(crate::ResourceProfile::LowMemory);
    assert!(multi.overlay.query_cache_of(0).lock().unwrap().is_empty());
    assert!(multi.overlay.query_cache_of(1).lock().unwrap().is_empty());
    let mut r0_after_clear = qw_req(morph_query("AV"), &["tak"]);
    r0_after_clear["language"] = json!("qaa");
    let _ = call_ok(&multi, r0_after_clear);
    assert_eq!(counts(), (3, 1), "set_cache_profile clears prepared cache");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prepared_query_cache_skips_retention_when_over_table_byte_cap() {
    use crate::screen::{PREPARED_BUILDS, PREPARED_HITS, PREPARED_SKIPPED_CAP};

    let session = session_of(homophone_grammar());
    let (screen, _) = session
        .screen_for_words(0, 1, &pg_cascade::Interrupt::never())
        .expect("screen builds");
    screen.set_query_table_bytes_for_test(1);
    PREPARED_BUILDS.with(|c| c.set(0));
    PREPARED_HITS.with(|c| c.set(0));
    PREPARED_SKIPPED_CAP.with(|c| c.set(0));

    let q_av = morph_query("AV");
    let first = call_ok(&session, qw_req(q_av.clone(), &["kat"]));
    assert_eq!(first["rows"][0]["answer"], "used", "{first}");
    let second = call_ok(&session, qw_req(q_av, &["tak"]));
    assert_eq!(second["rows"][0]["answer"], "not-used", "{second}");

    assert_eq!(PREPARED_BUILDS.with(|c| c.get()), 2);
    assert_eq!(PREPARED_HITS.with(|c| c.get()), 0);
    assert_eq!(PREPARED_SKIPPED_CAP.with(|c| c.get()), 2);
    assert!(session.overlay.query_cache_of(0).lock().unwrap().is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn prepared_query_cache_invalidates_on_table_limit_change() {
    use crate::screen::{PREPARED_BUILDS, PREPARED_HITS};

    let session = session_of(homophone_grammar());
    let (screen, _) = session
        .screen_for_words(0, 1, &pg_cascade::Interrupt::never())
        .expect("screen builds");
    PREPARED_BUILDS.with(|c| c.set(0));
    PREPARED_HITS.with(|c| c.set(0));

    let q_av = morph_query("AV");
    screen.set_query_table_bytes_for_test(4 * 1024 * 1024);
    let first = call_ok(&session, qw_req(q_av.clone(), &["kat"]));
    assert_eq!(first["rows"][0]["answer"], "used", "{first}");
    assert_eq!(
        (
            PREPARED_BUILDS.with(|c| c.get()),
            PREPARED_HITS.with(|c| c.get())
        ),
        (1, 0)
    );

    let second = call_ok(&session, qw_req(q_av.clone(), &["tak"]));
    assert_eq!(second["rows"][0]["answer"], "not-used", "{second}");
    assert_eq!(
        (
            PREPARED_BUILDS.with(|c| c.get()),
            PREPARED_HITS.with(|c| c.get())
        ),
        (1, 1)
    );

    // Changing table_limit without set_cache_profile must miss and rebuild.
    screen.set_query_table_bytes_for_test(8 * 1024 * 1024);
    let third = call_ok(&session, qw_req(q_av.clone(), &["ttt"]));
    assert_eq!(third["rows"][0]["answer"], "not-used", "{third}");
    assert_eq!(
        (
            PREPARED_BUILDS.with(|c| c.get()),
            PREPARED_HITS.with(|c| c.get())
        ),
        (2, 1)
    );

    let fourth = call_ok(&session, qw_req(q_av, &["kkk"]));
    assert_eq!(fourth["rows"][0]["answer"], "not-used", "{fourth}");
    assert_eq!(
        (
            PREPARED_BUILDS.with(|c| c.get()),
            PREPARED_HITS.with(|c| c.get())
        ),
        (2, 2)
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn query_words_screen_phase_stops_on_bounds_interrupt() {
    use crate::screen::PREPARED_BUILDS;

    let session = session_of(homophone_grammar());
    let _ = session
        .screen_for_words(0, 1, &pg_cascade::Interrupt::never())
        .expect("warm screen");
    let q_av = morph_query("AV");
    let cancel = CancelToken::new();
    let parsed: super::QueryWordsRequest =
        serde_json::from_value(json!({"query": q_av, "words": ["kat"]})).expect("request parses");
    let targets = super::resolve_query(&parsed.query, session.grammar_of(0), &[], None)
        .expect("targets resolve");
    let mut items = vec![super::WorkItem {
        index: 0,
        wordform: "kat".into(),
        variants: vec![super::WordVariant {
            form: super::CaseForm::Written,
            nfd: "kat".into(),
            state: super::VariantState::Pending,
        }],
        settled: None,
    }];
    let mut stats = super::QueryCacheStats::default();
    let requested = crate::envelope::Limits {
        time_ms: Some(10_000),
        ..Default::default()
    };
    let ceilings = crate::envelope::Limits::default();
    let bounds = crate::bounds::Bounds::new(Some(&requested), &ceilings, None, &cancel)
        .expect("bounds build");
    PREPARED_BUILDS.with(|c| c.set(0));
    let (stop, _) = crate::bounds::with_deadline_passed(|| {
        super::run_native_screen(&session, 0, None, &targets, &mut items, &mut stats, &bounds)
    })
    .expect("screen phase succeeds");
    assert_eq!(stop, Some(crate::StopReason::Deadline));
    assert_eq!(
        PREPARED_BUILDS.with(|c| c.get()),
        0,
        "bounds.interrupt() must stop PreparedQuery::build before finishing"
    );
}
