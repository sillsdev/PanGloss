//! The word verdict: what a grammar and a supplied lexicon give one word, through `Session::check_word`.

use std::sync::Arc;

use pg_lexicon::{AddRequest, EntryAuthority, EntryId};
use pg_parse::{AnalysisProvenance, EngineConfig, StopReasons};
use pg_service::{CallCtx, CancelToken, OfficialOutcome, Session, Status, WordVerdict};

const TOY_XML: &str = include_str!("../../../tools/fixtures/supplied-lexicon-host-smoke.xml");

/// A grammar with one genuine lexical-PATTERN root (`[Any]*`), the only kind a guess can come from.
const GUESS_PATTERN_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>VerdictGuessProbe</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cG"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1">
        <Name>S</Name>
        <LexicalEntries>
          <LexicalEntry id="ePattern">
            <MorphemeId>PATTERN</MorphemeId>
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Any]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn open_with(xml: &str, config: EngineConfig) -> Session {
    Session::open_hc_xml(xml, config).expect("the fixture loads")
}

fn open() -> Session {
    open_with(TOY_XML, EngineConfig::cli())
}

fn check(session: &Session, word: &str) -> Arc<WordVerdict> {
    session.check_word(
        word,
        &CallCtx {
            cancel: &CancelToken::new(),
            marks: None,
        },
    )
}

fn add(session: &Session, stem: &str) {
    let lexicon = session.lexicon().unwrap();
    let signature = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(AddRequest {
            stem: stem.into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
}

fn official(session: &Session, word: &str) -> OfficialOutcome {
    let outcome =
        pg_parse::Morpher::new(Arc::clone(session.grammar_arc()), usize::MAX).parse_word(word);
    OfficialOutcome {
        analyses: outcome.analyses,
        structured: outcome.structured,
        candidates_generated: outcome.candidates_generated,
        confirmation_stop: StopReasons::default(),
    }
}

#[test]
fn a_root_added_to_the_session_changes_the_verdict_and_nothing_else_does() {
    let session = open();
    let before = check(&session, "lumi");
    assert_eq!(before.status, Status::Misspelled);
    assert!(before.structured.is_empty());
    add(&session, "lumi");
    let after = check(&session, "lumi");
    assert_eq!(after.status, Status::Accepted);
    assert!(after
        .structured
        .iter()
        .all(|a| matches!(a.provenance, AnalysisProvenance::Supplied { .. })));
    assert_ne!(before.revision, after.revision);
}

#[test]
fn the_verdict_is_cached_per_revision_and_exact_spelling() {
    let session = open();
    let first = check(&session, "milu");
    assert!(Arc::ptr_eq(&first, &check(&session, "milu")));
    assert!(!Arc::ptr_eq(&first, &check(&session, "Milu")));
    let mut document = session.lexicon().unwrap().export_document();
    document.gloss_language = Some("en".into());
    session
        .lexicon()
        .unwrap()
        .import_document(document)
        .unwrap();
    let second = check(&session, "milu");
    assert!(!Arc::ptr_eq(&first, &second));
    assert_ne!(first.revision, second.revision);
    assert_eq!(first.structured, second.structured);
}

#[test]
fn confirmed_official_and_supplied_paths_union_without_guessing_or_case_folding() {
    let session = open();
    add(&session, "milu");
    let outcome = session.check_word_proposed("milu", official(&session, "milu"));
    assert!(outcome
        .structured
        .iter()
        .any(|a| matches!(a.provenance, AnalysisProvenance::Grammar)));
    assert!(outcome
        .structured
        .iter()
        .any(|a| matches!(a.provenance, AnalysisProvenance::Supplied { .. })));
    assert!(!outcome.guessed);
    let upper = session.check_word_proposed("MILU", official(&session, "MILU"));
    assert!(
        upper.invalid_shape || upper.structured.is_empty(),
        "analysis must preserve authored case, not lowercase input"
    );
}

#[test]
fn duplicate_confirmed_records_dedup_but_supplied_homographs_remain_distinct() {
    let session = open();
    add(&session, "milu");
    add(&session, "milu");
    let mut proposed = official(&session, "milu");
    proposed.analyses.push(proposed.analyses[0].clone());
    proposed.structured.push(proposed.structured[0].clone());
    let outcome = session.check_word_proposed("milu", proposed);
    let count = |kind: fn(&AnalysisProvenance) -> bool| {
        outcome
            .structured
            .iter()
            .filter(|a| kind(&a.provenance))
            .count()
    };
    assert_eq!(count(|p| matches!(p, AnalysisProvenance::Grammar)), 1);
    assert_eq!(
        count(|p| matches!(p, AnalysisProvenance::Supplied { .. })),
        2
    );
}

#[test]
fn a_proposer_rejection_of_a_grammar_root_is_not_reintroduced() {
    let session = open();
    let rejected = OfficialOutcome {
        analyses: vec![],
        structured: vec![],
        candidates_generated: 0,
        confirmation_stop: StopReasons::default(),
    };
    let outcome = session.check_word_proposed("milu", rejected);
    assert!(!outcome
        .structured
        .iter()
        .any(|a| matches!(a.provenance, AnalysisProvenance::Grammar)));
}

#[test]
fn the_verdict_never_guesses_even_where_the_grammar_could() {
    for config in [
        EngineConfig::cli().with_guess(Some(true)),
        EngineConfig::cli(),
    ] {
        let session = open_with(GUESS_PATTERN_XML, config);
        let verdict = check(&session, "gag");
        assert_eq!(verdict.status, Status::Misspelled, "{config:?}");
        assert!(verdict.structured.is_empty() && !verdict.guessed);
    }
}

#[test]
fn a_stopped_confirmation_surfaces_its_own_reason_and_is_incomplete() {
    let session = open();
    let run = |confirmation_stop| {
        session.check_word_proposed(
            "milu",
            OfficialOutcome {
                analyses: vec![],
                structured: vec![],
                candidates_generated: 0,
                confirmation_stop,
            },
        )
    };
    let calm = run(StopReasons::default());
    assert!(!calm.capped);
    assert_eq!(calm.status, Status::Misspelled);
    let work = run(StopReasons {
        capped: true,
        ..Default::default()
    });
    assert!(work.capped && !work.word_mem_capped && !work.timed_out);
    assert_eq!(work.status, Status::Incomplete);
    let memory = run(StopReasons {
        word_mem_capped: true,
        ..Default::default()
    });
    assert!(memory.word_mem_capped && !memory.capped);
    let time = run(StopReasons {
        timed_out: true,
        ..Default::default()
    });
    assert!(time.timed_out && !time.capped);
    let capture = run(StopReasons {
        capture_capped: true,
        ..Default::default()
    });
    assert!(capture.capture_capped && capture.capped);
    let depth = run(StopReasons {
        depth_capped: true,
        ..Default::default()
    });
    assert!(depth.depth_capped && depth.capped);
    assert!(depth
        .limits()
        .contains(&pg_analyzer::LimitReason::DepthCapped));
    let depth_json = serde_json::to_value(&depth).expect("serialize depth-capped verdict");
    assert_eq!(depth_json["depthCapped"], true);
    let calm_json = serde_json::to_value(&calm).expect("serialize calm verdict");
    assert!(calm_json.get("depthCapped").is_none());
    let shape = run(StopReasons {
        invalid_shape: true,
        ..Default::default()
    });
    assert!(shape.invalid_shape);
}

#[test]
fn a_small_work_cap_makes_the_verdict_incomplete_and_none_makes_it_accepted() {
    let small = open_with(TOY_XML, EngineConfig::cli().with_work_cap(1));
    let capped = check(&small, "milusi");
    assert!(capped.capped);
    assert_eq!(capped.status, Status::Incomplete);
    let roomy = open_with(TOY_XML, EngineConfig::without_limits());
    let verdict = check(&roomy, "milusi");
    assert!(!verdict.capped);
    assert_eq!(verdict.status, Status::Accepted);
}

#[test]
fn the_status_names_are_the_resident_check_vocabulary() {
    let names: Vec<String> = [
        Status::Accepted,
        Status::Misspelled,
        Status::UnknownLanguage,
        Status::Mixed,
        Status::Incomplete,
        Status::Skipped,
    ]
    .iter()
    .map(|status| {
        serde_json::to_value(status)
            .unwrap()
            .as_str()
            .unwrap()
            .to_string()
    })
    .collect();
    assert_eq!(
        names,
        [
            "accepted",
            "misspelled",
            "unknown-language",
            "mixed",
            "incomplete",
            "skipped"
        ]
    );
}

#[test]
fn a_word_stopped_by_its_deadline_is_recomputed_not_cached() {
    let session = open_with(
        TOY_XML,
        EngineConfig::cli().with_word_timeout(Some(std::time::Duration::ZERO)),
    );
    let first = check(&session, "milusi");
    assert!(first.timed_out, "a zero deadline stops the search");
    assert_eq!(first.status, Status::Incomplete);
    assert!(!Arc::ptr_eq(&first, &check(&session, "milusi")));
}

#[test]
fn a_work_cap_stop_is_deterministic_so_it_is_cached() {
    let session = open_with(TOY_XML, EngineConfig::cli().with_work_cap(1));
    let first = check(&session, "milusi");
    assert!(first.capped && !first.timed_out);
    assert!(Arc::ptr_eq(&first, &check(&session, "milusi")));
}

#[test]
fn an_override_imported_through_the_lexicon_hides_the_official_root_and_keeps_its_own_provenance() {
    let official_id = "00000000-0000-0000-0000-000000000000";
    let xml = TOY_XML.replace("id=\"eHouse\"", &format!("id=\"{official_id}\""));
    let session = open_with(&xml, EngineConfig::cli());
    add(&session, "milu");
    let lexicon = session.lexicon().unwrap();
    let mut document = lexicon.export_document();
    document.entries[0].id = EntryId::from_bytes([0; 16]);
    document.entries[0].authority = EntryAuthority::SuppliedOverride {
        official_entry_id: official_id.into(),
        note: None,
    };
    lexicon.import_document(document).unwrap();
    for outcome in [
        session.check_word_proposed("milu", official(&session, "milu")),
        (*check(&session, "milu")).clone(),
    ] {
        assert!(!outcome
            .structured
            .iter()
            .any(|a| matches!(a.provenance, AnalysisProvenance::Grammar)));
        assert!(outcome.structured.iter().any(|a| matches!(a.provenance, AnalysisProvenance::SuppliedOverride { ref overridden_grammar_entry_id, .. } if overridden_grammar_entry_id == official_id)));
    }
}

#[test]
fn a_cancelled_word_is_incomplete_and_never_cached() {
    let session = open();
    let cancel = CancelToken::new();
    cancel.cancel();
    let stopped = session.check_word(
        "milusi",
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    assert!(stopped.cancelled);
    assert_eq!(stopped.status, Status::Incomplete);
    let after = check(&session, "milusi");
    assert!(!after.cancelled);
    assert_eq!(after.status, Status::Accepted);
    assert!(Arc::ptr_eq(&after, &check(&session, "milusi")));
}

#[test]
fn invalid_shape_verdict_serializes_without_raw_nfd_position_field() {
    let session = open();
    let verdict = check(&session, "miluz");
    assert!(verdict.invalid_shape);
    assert_eq!(verdict.invalid_shape_position, Some(4));
    let json = serde_json::to_value(&*verdict).unwrap();
    assert_eq!(json["invalidShape"], true);
    assert!(json.get("invalidShapePosition").is_none(), "{json}");
}
