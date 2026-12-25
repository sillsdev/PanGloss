//! `parse` with `analyses: true` and `parse` with `traceDetails: true` name the same morph IDs below the work cap.

use std::path::Path;
use std::sync::Arc;

use pg_parse::EngineConfig;
use pg_service::{CallCtx, CancelToken, GrammarSource, LoadReport, Session};
use serde_json::{json, Value};

type MorphIds = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);
type AnalysisMultiset = Vec<Vec<MorphIds>>;

fn send(session: &Session, request: Value) -> Value {
    let cancel = CancelToken::new();
    let response = pg_service::handle_line(
        session,
        &request.to_string(),
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    serde_json::to_value(response).expect("response serializes")
}

fn opt_str(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

fn from_analyses(reply: &Value) -> AnalysisMultiset {
    let mut rows: AnalysisMultiset = reply["analyses"]
        .as_array()
        .unwrap_or_else(|| panic!("missing analyses: {reply}"))
        .iter()
        .map(|analysis| {
            analysis["morphs"]
                .as_array()
                .unwrap_or_else(|| panic!("missing morphs: {analysis}"))
                .iter()
                .map(|morph| {
                    (
                        opt_str(&morph["form"]),
                        opt_str(&morph["msa"]),
                        opt_str(&morph["inflType"]),
                        opt_str(&morph["guessedString"]),
                    )
                })
                .collect()
        })
        .collect();
    rows.sort();
    rows
}

fn from_trace_details(reply: &Value) -> AnalysisMultiset {
    let mut rows: AnalysisMultiset = reply["result"]["result"]["analyses"]
        .as_array()
        .unwrap_or_else(|| panic!("missing trace-details analyses: {reply}"))
        .iter()
        .map(|analysis| {
            analysis["morphs"]
                .as_array()
                .unwrap_or_else(|| panic!("missing morphs: {analysis}"))
                .iter()
                .map(|morph| {
                    let identity = &morph["identity"];
                    (
                        opt_str(&identity["formId"]),
                        opt_str(&identity["msaId"]),
                        opt_str(&identity["inflTypeId"]),
                        opt_str(&morph["guessedString"]),
                    )
                })
                .collect()
        })
        .collect();
    rows.sort();
    rows
}

fn assert_agree(session: &Session, label: &str, word: &str) -> AnalysisMultiset {
    let plain = send(
        session,
        json!({"id": "a", "op": "parse", "word": word, "analyses": true}),
    );
    let traced = send(
        session,
        json!({"id": "t", "op": "parse", "word": word, "traceDetails": true}),
    );
    assert_eq!(plain["status"], "ok", "{label}/{word}: {plain}");
    assert_eq!(traced["status"], "ok", "{label}/{word}: {traced}");
    assert_eq!(
        traced["result"]["schema"], "pangloss.trace-details",
        "{label}/{word}: {traced}"
    );
    assert!(
        plain["unavailable"].as_array().is_some_and(Vec::is_empty),
        "{label}/{word}: {plain}"
    );
    let plain_ids = from_analyses(&plain);
    let traced_ids = from_trace_details(&traced);
    assert_eq!(
        plain_ids, traced_ids,
        "{label}/{word}: analyses and traceDetails disagree"
    );
    plain_ids
}

fn is_canonical_guid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b.iter().enumerate().all(|(i, c)| {
            matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_digit() || matches!(c, b'a'..=b'f')
        })
        && b.iter()
            .enumerate()
            .any(|(i, c)| !matches!(i, 8 | 13 | 18 | 23) && *c != b'0')
}

fn session_for_fixture(name: &str) -> Session {
    let mut grammar = pg_conformance_fixtures::require_fixture("edge-cases", name).load_grammar();
    // Conformance XML omits FieldWorks GUIDs; assign non-nil canonical IDs so both replies project every morph.
    for (idx, morpheme) in grammar.morphemes.iter_mut().enumerate() {
        if !morpheme
            .source_msa_guid
            .as_deref()
            .is_some_and(is_canonical_guid)
        {
            morpheme.source_msa_guid = Some(format!("00000000-0000-0000-0001-{idx:012x}"));
        }
        if idx % 3 == 0
            && !morpheme
                .source_infl_type_guid
                .as_deref()
                .is_some_and(is_canonical_guid)
        {
            morpheme.source_infl_type_guid = Some(format!("00000000-0000-0000-0002-{idx:012x}"));
        }
    }
    for (midx, source) in grammar.allomorph_sources.iter_mut().enumerate() {
        if source.omitted {
            continue;
        }
        for (aidx, form_guid) in source.form_guids.iter_mut().enumerate() {
            if !form_guid.as_deref().is_some_and(is_canonical_guid) {
                *form_guid = Some(format!("00000000-0000-0003-{aidx:04x}-{midx:012x}"));
            }
        }
    }
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "ab".repeat(32),
            writing_system_digest: None,
        },
        EngineConfig::cli(),
        LoadReport::default(),
    )
}

#[test]
fn analyses_and_trace_details_agree_on_conformance_words() {
    let cases: &[(&str, &[&str])] = &[
        // Affixation, infix, circumfix, CV/full/fixed-segmentism reduplication, truncation.
        (
            "backend-ordered-generic",
            &[
                "sumulat", "keadilan", "tutula", "tulatula", "titula", "hasaasa", "pur", "bahain",
            ],
        ),
        // Bracket-pattern reduplication prefix and suffix, including two-order ambiguity.
        (
            "bracket-pattern-reduplication-affix",
            &["kuma", "kukuma", "kumama", "kukumama", "titimas"],
        ),
        // Compounding with affixed non-heads and reused allomorph identities.
        (
            "compound-affixed-nonhead-inflect-before",
            &["mtum", "mkal-tum", "mkal-mtum", "mtum-nsop", "nsop-nsop"],
        ),
        (
            "compound-allomorph-identity-affix-reuse",
            &["a", "aa", "aaa", "aap", "apa"],
        ),
    ];

    let mut total_analyses = 0usize;
    let mut saw_ambiguous = false;
    let mut saw_form = false;
    let mut saw_msa = false;
    for (fixture, words) in cases {
        let session = session_for_fixture(fixture);
        for word in *words {
            let ids = assert_agree(&session, fixture, word);
            assert!(!ids.is_empty(), "{fixture}/{word} produced no analyses");
            total_analyses += ids.len();
            if ids.len() > 1 {
                saw_ambiguous = true;
            }
            for analysis in &ids {
                for (form, msa, _, _) in analysis {
                    saw_form |= form.is_some();
                    saw_msa |= msa.is_some();
                }
            }
        }
    }
    assert!(
        total_analyses >= 20,
        "expected >= 20 analyses, got {total_analyses}"
    );
    assert!(saw_ambiguous, "expected at least one multi-analysis word");
    assert!(saw_form, "expected non-null form ID on conformance words");
    assert!(saw_msa, "expected non-null msa ID on conformance words");
}

#[test]
fn analyses_and_trace_details_agree_on_fwdata_form_msa_and_infl_type_ids() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/check-spelling.fwdata");
    let loaded = pg_load::load(
        pg_load::Source::Path(&path),
        &pg_load::LoadOptions::default(),
    )
    .expect("check-spelling.fwdata loads");
    let snapshot = loaded.snapshot.expect("fwdata load returns snapshot");

    // Set an inflection-type GUID on the stem morpheme so non-null inflType IDs are exercised too.
    const INFL_TYPE_GUID: &str = "00000000-0000-0000-0000-000000009999";
    let mut grammar =
        Arc::try_unwrap(loaded.grammar).unwrap_or_else(|_| panic!("loaded grammar must be unique"));
    let mut marked_infl_type = false;
    for morpheme in &mut grammar.morphemes {
        if morpheme.source_msa_guid.as_deref() == Some("00000000-0000-0000-0000-000000000102") {
            morpheme.source_infl_type_guid = Some(INFL_TYPE_GUID.to_string());
            marked_infl_type = true;
        }
    }
    assert!(
        marked_infl_type,
        "expected root MSA 0102 in check-spelling.fwdata"
    );

    let metadata = pg_service::rich_trace::metadata_from_snapshot(snapshot, "fwdata");
    let source = GrammarSource {
        semantic_hash: metadata.grammar_hash.clone().expect("snapshot hashes"),
        writing_system_digest: metadata.writing_system_digest.clone(),
    };
    let session = Session::open(
        Arc::new(grammar),
        source,
        EngineConfig::cli(),
        LoadReport {
            metadata,
            ..Default::default()
        },
    );

    let mut saw_form = false;
    let mut saw_msa = false;
    let mut saw_infl_type = false;
    for word in ["d\u{00e9}", "t\u{00e9}", "tad\u{00e9}"] {
        let ids = assert_agree(&session, "check-spelling.fwdata", word);
        assert!(
            !ids.is_empty(),
            "check-spelling.fwdata/{word} produced no analyses"
        );
        for analysis in &ids {
            for (form, msa, infl_type, _) in analysis {
                saw_form |= form.is_some();
                saw_msa |= msa.is_some();
                saw_infl_type |= infl_type.as_deref() == Some(INFL_TYPE_GUID);
            }
        }
    }
    assert!(saw_form, "expected non-null form ID");
    assert!(saw_msa, "expected non-null msa ID");
    assert!(saw_infl_type, "expected non-null inflType ID");
}
