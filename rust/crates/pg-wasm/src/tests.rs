use super::*;
use pg_service::{CallCtx, CancelToken};

// A small, hand-built, original HermitCrab XML fixture, just enough to exercise the work-limit constructors; PanGlossGrammar's wasm-bindgen methods can't easily be driven from a plain cargo test, so these tests target the plain-Rust helpers directly.
const TEST_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>WasmWiringTest</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cH"><Representations><Representation>h</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cEAcute"><Representations><Representation>é</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cBang"><Representations><Representation>!</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
        <BoundaryDefinition id="cSpace"><Representations><Representation>&#x20;</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAll">
        <Name>All</Name>
        <Segment segment="cH" /><Segment segment="cO" /><Segment segment="cU" />
        <Segment segment="cS" /><Segment segment="cE" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrPl">
        <Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>plural</Name>
            <MorphemeId>PL</MorphemeId>
            <Gloss>pl</Gloss>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPl">
                <MorphologicalInput>
                  <PhoneticSequence id="stem1">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAll" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem1" />
                  <InsertSegments><PhoneticShape>+es</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eHouse" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aHouse"><PhoneticShape>house</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>house</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

#[test]
fn without_work_limits_removes_the_cap_that_new_keeps() {
    let limited = PanGlossGrammar::new(TEST_XML).expect("loads");
    let unlimited = PanGlossGrammar::without_work_limits(TEST_XML).expect("loads");
    assert_eq!(*limited.session.config(), pg_parse::EngineConfig::browser());
    assert_eq!(
        *unlimited.session.config(),
        pg_parse::EngineConfig::without_limits()
    );
}

#[test]
fn wide_mpr_browser_payload_round_trips_supplied_generation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let host = PanGlossGrammar::without_work_limits(&xml).unwrap();
    let signature = host
        .session
        .lexicon()
        .unwrap()
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.mpr.iter().any(|m| m.id == "ic299"))
        .unwrap()
        .id
        .clone();
    host.session
        .lexicon()
        .unwrap()
        .add(pg_lexicon::AddRequest {
            stem: "pala".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let parsed = host.session.check_word(
        "palasaaaaaai",
        &pg_service::CallCtx {
            cancel: &pg_service::CancelToken::new(),
            marks: None,
        },
    );
    let analysis = parsed
        .structured
        .iter()
        .find(|a| a.supplied_root.is_some())
        .unwrap();
    let json = serde_json::to_value(analysis).unwrap();
    assert_eq!(
        json["suppliedRoot"]["mpr"],
        serde_json::json!({"version":1,"ids":[299]})
    );
    let decoded = serde_json::from_value(json).unwrap();
    let generated = host
        .session
        .lexicon()
        .unwrap()
        .generate_host_analysis(pg_lexicon::GenerationRequest {
            revision: parsed.revision.clone(),
            analysis: decoded,
        })
        .unwrap();
    assert_eq!(generated.words, vec!["palasaaaaaai"]);
}

#[path = "../../pg-service/tests/support/in_process.rs"]
mod in_process;
#[path = "../../pg-service/tests/support/transcript.rs"]
mod transcript;

/// The binding's session answers every service transcript, a root added to it included, as serve and the C ABI do.
#[test]
fn every_service_transcript_replays_on_the_browser_session() {
    let service = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../pg-service");
    let mut paths: Vec<_> = std::fs::read_dir(service.join("transcripts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "transcript"))
        .collect();
    paths.sort();
    let mut replayed = 0;
    let mut skipped = Vec::new();
    for path in paths {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        if !transcript::dictionaries_of(&text).is_empty() || !transcript::marks_of(&text).is_empty()
        {
            skipped.push(name);
            continue;
        }
        let project = match transcript::project_of(&text) {
            Some(named) if !named.ends_with(".xml") => continue,
            Some(named) => service.join(named),
            None => service.join("../pg-parse/tests/data/trace-family.xml"),
        };
        let xml = std::fs::read_to_string(project).unwrap();
        let host = PanGlossGrammar::new(&xml).expect("the transcript's grammar loads");
        if let Err(failure) = transcript::run_transcript(
            &mut in_process::InProcess(host.session(), Default::default()),
            &name,
            &text,
        ) {
            panic!("{failure}");
        }
        replayed += 1;
    }
    assert!(replayed >= 8, "only {replayed} transcripts replayed");
    assert_eq!(
        skipped,
        ["check-marks-document", "dictionaries", "suggest-dictionary"],
        "transcripts that load packs or marks are skipped here: this host has no startup flag for them"
    );
}

#[test]
fn document_stats_limits_are_tunable_and_parity_matches_pg_service() {
    let disabled = PanGlossGrammar::new(TEST_XML)
        .expect("loads")
        .with_document_stats_limits(0, 0);
    let err: serde_json::Value = serde_json::from_str(&disabled.call(
        r#"{"id":"1","op":"documentStats","documentId":"d1","replace":"house"}"#,
        None,
    ))
    .unwrap();
    assert_eq!(err["type"], "error");
    assert_eq!(err["code"], "bad_request");
    assert_eq!(err["reason"], "documents_full");

    let custom = PanGlossGrammar::new(TEST_XML)
        .expect("loads")
        .with_document_stats_limits(64 * 1024, 2);
    let ok: serde_json::Value = serde_json::from_str(&custom.call(
        r#"{"id":"2","op":"documentStats","documentId":"d1","replace":"house houses unknown","include":"stats"}"#,
        None,
    ))
    .unwrap();
    assert_eq!(ok["type"], "result", "{ok}");
    assert_eq!(
        ok["limits"],
        serde_json::json!({"maxBytes": 65536, "maxDocs": 2})
    );
    assert_eq!(ok["coverage"]["state"], "complete");
    assert_eq!(ok["coverage"]["tokens"], 3);

    // Parity with native pg_service::handle_line on the same grammar and limits.
    let native = Session::open_hc_xml(TEST_XML, pg_parse::EngineConfig::browser())
        .unwrap()
        .with_document_stats_limits(pg_service::DocumentStatsLimits::new(64 * 1024, 2));
    let native_ok = serde_json::to_value(pg_service::handle_line(
        &native,
        r#"{"id":"2","op":"documentStats","documentId":"d1","replace":"house houses unknown","include":"stats"}"#,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    ))
    .unwrap();
    assert_eq!(ok, native_ok);
}

#[test]
fn single_grammar_and_session_builders_return_structured_errors() {
    let bad_xml = PanGlossGrammar::open_with_policy("<broken", pg_parse::EngineConfig::browser())
        .err()
        .expect("invalid XML must fail");
    assert_eq!(bad_xml.code, "grammar_load_failed");
    assert!(bad_xml.message.starts_with("load grammar: "));

    let builder_bad_xml = crate::session::PanGlossSessionBuilder::new()
        .grammar_xml("<broken", None)
        .unwrap()
        .open()
        .err()
        .expect("invalid XML in session builder must fail");
    assert_eq!(builder_bad_xml.code, "grammar_load_failed");
    assert!(builder_bad_xml.message.starts_with("load grammar: "));

    assert_eq!(word_mem_cap_bytes(0).unwrap(), None);
    assert_eq!(word_mem_cap_bytes(16).unwrap(), Some(16 * 1024 * 1024));
    let overflow_mib = u32::MAX;
    if usize::try_from(overflow_mib)
        .ok()
        .and_then(|value| value.checked_mul(1024 * 1024))
        .is_none()
    {
        let err = PanGlossGrammar::open_with_word_mem_cap(TEST_XML, overflow_mib)
            .err()
            .expect("overflowing cap must fail");
        assert_eq!(err.code, "bad_request");
        assert!(err
            .message
            .contains("word memory cap exceeds address space"));

        let session_err = crate::session::PanGlossSessionBuilder::new()
            .grammar_xml(TEST_XML, None)
            .unwrap()
            .with_word_mem_cap_mib(overflow_mib)
            .open()
            .err()
            .expect("overflowing session cap must fail");
        assert_eq!(session_err.code, "bad_request");
    }
}
