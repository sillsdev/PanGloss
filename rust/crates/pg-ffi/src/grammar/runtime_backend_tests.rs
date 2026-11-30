use super::*;
use crate::{hc_analyze_word_json, hc_buf_free, hc_lexicon_add_json, HcResultBuf, HC_OK};

const XML: &str = r#"<HermitCrabInput><Language><Name>BackendTest</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>N</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="official-a" partOfSpeech="p"><Allomorphs><Allomorph id="aa"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;

#[cfg(feature = "foma-tools")]
#[test]
fn foma_initialization_failure_explicitly_falls_back_to_official_morpher_analysis() {
    let grammar = pg_grammar::load(XML).unwrap();
    let handle = GrammarHandle::new_with_foma_result(grammar, XML, Err("forced".into()));
    let result = handle.analyze_word("a", false);
    assert!(result
        .structured
        .iter()
        .any(|analysis| matches!(analysis.provenance, pg_parse::AnalysisProvenance::Grammar)));
    assert_eq!(handle.backend_kind(), "morpherFallback");
    assert_eq!(
        handle.runtime.analysis_policy(),
        pg_lexicon::AnalysisPolicy::native_abi_v1()
    );
}

#[cfg(feature = "foma-tools")]
#[test]
fn analyzer_panic_is_enveloped_and_the_same_handle_remains_usable() {
    let grammar = pg_grammar::load(XML).unwrap();
    let handle = GrammarHandle::new(grammar, XML);
    handle.force_next_foma_panic();
    let raw = Box::into_raw(handle).cast();

    let request = br#"{"word":"a"}"#;
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_analyze_word_json(raw, request.as_ptr(), request.len(), &mut out) },
        HC_OK
    );
    let first: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(first["error"]["code"], "panic");
    unsafe { hc_buf_free(&mut out) };

    assert_eq!(
        unsafe { hc_analyze_word_json(raw, request.as_ptr(), request.len(), &mut out) },
        HC_OK
    );
    let second: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(second["ok"], true);
    assert_eq!(
        second["value"]["structured"][0]["provenance"]["kind"],
        "grammar"
    );
    unsafe {
        hc_buf_free(&mut out);
        crate::hc_grammar_free(raw)
    };
}

#[cfg(feature = "foma-tools")]
#[test]
fn injected_analyzer_panic_is_scoped_to_one_handle() {
    let first = GrammarHandle::new(pg_grammar::load(XML).unwrap(), XML);
    let second = GrammarHandle::new(pg_grammar::load(XML).unwrap(), XML);
    first.force_next_foma_panic();
    assert!(!second.analyze_word("a", false).structured.is_empty());
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || first.analyze_word("a", false)
    ))
    .is_err());
    assert!(!first.analyze_word("a", false).structured.is_empty());
}

#[test]
fn mutation_panic_is_structured_and_same_handle_remains_mutable_and_analyzable() {
    let handle = GrammarHandle::new(pg_grammar::load(XML).unwrap(), XML);
    let signature = handle.runtime.catalog().signatures()[0].id.as_str();
    let request = serde_json::json!({"stem":"a", "gloss":"", "signatures":[signature]});
    let bytes = serde_json::to_vec(&request).unwrap();
    handle.runtime.force_next_mutation_panic_for_test();
    let raw = Box::into_raw(handle).cast();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_lexicon_add_json(raw, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    let first: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(first["error"]["code"], "panic");
    unsafe { hc_buf_free(&mut out) };

    assert_eq!(
        unsafe { hc_lexicon_add_json(raw, bytes.as_ptr(), bytes.len(), &mut out) },
        HC_OK
    );
    let second: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(second["ok"], true);
    unsafe { hc_buf_free(&mut out) };

    let analyze = br#"{"word":"a"}"#;
    assert_eq!(
        unsafe { hc_analyze_word_json(raw, analyze.as_ptr(), analyze.len(), &mut out) },
        HC_OK
    );
    let third: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(third["ok"], true);
    unsafe {
        hc_buf_free(&mut out);
        crate::hc_grammar_free(raw)
    };
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[cfg(feature = "foma-tools")]
#[test]
fn batch_confirmation_uses_requested_parallelism_outside_backend_lock() {
    let handle = GrammarHandle::new(pg_grammar::load(XML).unwrap(), XML);
    let words = vec!["a".to_string(); 8];
    let (sequential, sequential_probe) = handle
        .analyze_words_with_confirmation_concurrency_probe(&words, 1, false)
        .unwrap();
    assert_eq!(sequential_probe.max_active(), 1);
    let pools_before = handle.pool_build_count_for_test();
    let (outcomes, parallel_probe) = handle
        .analyze_words_with_confirmation_concurrency_probe(&words, 2, false)
        .unwrap();
    assert_eq!(outcomes.len(), words.len());
    assert_eq!(parallel_probe.max_active(), 2);
    assert_eq!(handle.pool_build_count_for_test() - pools_before, 1);
    assert!(outcomes
        .iter()
        .all(|(outcome, _)| !outcome.structured.is_empty()));
    for ((expected, _), (actual, _)) in sequential.iter().zip(&outcomes) {
        assert_eq!(expected.analyses, actual.analyses);
        assert_eq!(expected.structured, actual.structured);
        assert_eq!(expected.guessed, actual.guessed);
        assert_eq!(expected.capped, actual.capped);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn batch_pool_build_failure_maps_to_invalid_argument_and_handle_is_reusable() {
    let handle = GrammarHandle::new(pg_grammar::load(XML).unwrap(), XML);
    handle.force_next_pool_build_failure_for_test();
    let raw = Box::into_raw(handle).cast();
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { crate::hc_parse_batch(raw, std::ptr::null(), 0, 2, &mut out) },
        crate::HC_ERR_INVALID_ARG
    );
    assert!(out.data.is_null());
    assert_eq!(
        unsafe { borrow(raw) }.unwrap().pool_build_count_for_test(),
        0
    );
    assert_eq!(
        unsafe { crate::hc_parse_batch(raw, std::ptr::null(), 0, 2, &mut out) },
        HC_OK
    );
    assert_eq!(
        unsafe { borrow(raw) }.unwrap().pool_build_count_for_test(),
        1
    );
    unsafe { hc_buf_free(&mut out) };
    assert_eq!(
        unsafe { crate::hc_parse_word(raw, b"a".as_ptr(), 1, &mut out) },
        HC_OK
    );
    unsafe {
        hc_buf_free(&mut out);
        crate::hc_grammar_free(raw)
    };
}

#[test]
fn wide_mpr_native_json_round_trips_supplied_generation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let handle = GrammarHandle::new(pg_grammar::load(&xml).unwrap(), &xml);
    let signature = handle
        .runtime
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.mpr.iter().any(|m| m.id == "ic299"))
        .unwrap()
        .id
        .clone();
    handle
        .runtime
        .add(pg_lexicon::AddRequest {
            stem: "pala".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let raw = Box::into_raw(handle).cast();
    let request = br#"{"word":"palasaaaaaai"}"#;
    let mut out = HcResultBuf::EMPTY;
    assert_eq!(
        unsafe { hc_analyze_word_json(raw, request.as_ptr(), request.len(), &mut out) },
        HC_OK
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    unsafe { hc_buf_free(&mut out) };
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["value"]["capped"], false);
    let analysis = parsed["value"]["structured"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| !a["suppliedRoot"].is_null())
        .unwrap();
    assert_eq!(
        analysis["suppliedRoot"]["mpr"],
        serde_json::json!({"version":1,"ids":[299]})
    );
    let generation = serde_json::to_vec(
        &serde_json::json!({"revision":parsed["value"]["revision"], "analysis":analysis}),
    )
    .unwrap();
    assert_eq!(
        unsafe {
            crate::hc_generate_words_json(raw, generation.as_ptr(), generation.len(), &mut out)
        },
        HC_OK
    );
    let generated: serde_json::Value =
        serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) }).unwrap();
    assert_eq!(generated["ok"], true);
    assert_eq!(
        generated["value"]["words"],
        serde_json::json!(["palasaaaaaai"])
    );
    unsafe {
        hc_buf_free(&mut out);
        crate::hc_grammar_free(raw);
    }
}
#[path = "../../../../test-support/mpr_allocation.rs"]
mod mpr_allocation;

#[test]
fn untrusted_mpr_ids_do_not_expand_before_host_validation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let raw = Box::into_raw(GrammarHandle::new(pg_grammar::load(&xml).unwrap(), &xml)).cast();
    for handle in [std::ptr::null_mut(), raw] {
        for id in [0, 67_108_863, 268_435_455] {
            let request = serde_json::to_vec(&mpr_allocation::request(id)).unwrap();
            let mut out = HcResultBuf::EMPTY;
            let (code, largest) = mpr_allocation::measured(|| unsafe {
                crate::hc_generate_words_json(handle, request.as_ptr(), request.len(), &mut out)
            });
            let response: serde_json::Value =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) })
                    .unwrap();
            unsafe { hc_buf_free(&mut out) };
            assert_eq!(code, HC_OK);
            assert!(largest < 65_536, "ID {id} allocated {largest} bytes");
            assert_eq!(response["ok"], false);
            assert_eq!(
                response["error"]["code"],
                if handle.is_null() {
                    "null_handle"
                } else {
                    "revision_conflict"
                }
            );
        }
    }
    unsafe { crate::hc_grammar_free(raw) };
}

#[test]
fn host_generation_rejects_out_of_inventory_mpr_in_every_payload_before_expansion() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let grammar = pg_grammar::load(&xml).unwrap();
    assert_eq!(grammar.mpr_features.len(), 303);
    let handle = GrammarHandle::new(grammar, &xml);
    let revision = serde_json::to_value(handle.runtime.snapshot().revision()).unwrap();
    let raw = Box::into_raw(handle).cast();
    for id in [303, 67_108_863, 268_435_455, u32::MAX] {
        for location in 0..3 {
            let mut request = mpr_allocation::request_at(id, location);
            request["revision"] = revision.clone();
            let request = serde_json::to_vec(&request).unwrap();
            let mut out = HcResultBuf::EMPTY;
            let (code, largest) = mpr_allocation::measured(|| unsafe {
                crate::hc_generate_words_json(raw, request.as_ptr(), request.len(), &mut out)
            });
            let response: serde_json::Value =
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(out.data, out.len) })
                    .unwrap();
            unsafe { hc_buf_free(&mut out) };
            assert_eq!(code, HC_OK);
            assert!(
                largest < 65_536,
                "ID {id} at {location} allocated {largest} bytes"
            );
            assert_eq!(response["ok"], false);
            assert_eq!(response["error"]["code"], "invalid_mpr_id", "{response}");
        }
    }
    unsafe { crate::hc_grammar_free(raw) };
}

#[cfg(all(feature = "foma-tools", not(target_arch = "wasm32")))]
#[test]
fn a_stopped_official_confirmation_sets_its_flag_on_the_single_word_and_batch_paths() {
    let grammar = pg_grammar::load(XML).unwrap();
    let handle = GrammarHandle::new(grammar, XML);
    assert_eq!(handle.backend_kind(), "foma");

    let calm = handle.analyze_word("a", false);
    assert!(!calm.word_mem_capped && !calm.structured.is_empty());

    handle.arm_confirm_word_mem_cap(1);
    let single = handle.analyze_word("a", false);
    assert!(
        single.word_mem_capped,
        "single word: memory stop must keep its own flag"
    );

    let words = vec!["a".to_string()];
    let batch = handle.analyze_words(&words, 1, false).expect("batch");
    assert!(
        batch[0].0.word_mem_capped,
        "batch: memory stop must keep its own flag"
    );
}

#[cfg(all(feature = "foma-tools", not(target_arch = "wasm32")))]
#[test]
fn the_confirming_parser_carries_the_native_work_cap_not_unbounded() {
    let grammar = pg_grammar::load(XML).unwrap();
    let handle = GrammarHandle::new(grammar, XML);
    assert_eq!(handle.backend_kind(), "foma");
    assert_eq!(
        handle.confirming_morpher().work_cap(),
        crate::DEFAULT_WORK_CAP
    );
    assert_ne!(handle.confirming_morpher().work_cap(), usize::MAX);
}

#[cfg(all(feature = "foma-tools", not(target_arch = "wasm32")))]
#[test]
fn a_runaway_official_confirmation_stops_at_the_work_cap_on_the_single_word_and_batch_paths() {
    let grammar = pg_grammar::load(XML).unwrap();
    let handle = GrammarHandle::new(grammar, XML);

    let calm = handle.analyze_word("a", false);
    assert!(!calm.capped && !calm.structured.is_empty());

    handle.arm_confirm_work_cap(1);
    let single = handle.analyze_word("a", false);
    assert!(
        single.capped,
        "single word: the work cap must stop confirmation and say so"
    );
    assert!(
        single.structured.is_empty(),
        "a stopped confirmation returns no analyses"
    );

    let words = vec!["a".to_string()];
    let batch = handle.analyze_words(&words, 1, false).expect("batch");
    assert!(
        batch[0].0.capped,
        "batch: the work cap must stop confirmation and say so"
    );
    assert!(batch[0].0.structured.is_empty());
}
