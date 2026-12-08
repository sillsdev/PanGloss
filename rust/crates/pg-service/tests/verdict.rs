//! The word verdict: what a grammar and a supplied lexicon give one word, through `Session::check_word`.

use std::sync::Arc;

use pg_lexicon::{AddRequest, SetGlossLanguageRequest};
use pg_parse::{AnalysisProvenance, EngineConfig, StopReasons};
use pg_service::{OfficialOutcome, Session, Status};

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
    let outcome = session.morpher().parse_word(word);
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
    let before = session.check_word("lumi");
    assert_eq!(before.status, Status::Misspelled);
    assert!(before.structured.is_empty());
    add(&session, "lumi");
    let after = session.check_word("lumi");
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
    let first = session.check_word("milu");
    assert!(Arc::ptr_eq(&first, &session.check_word("milu")));
    assert!(!Arc::ptr_eq(&first, &session.check_word("Milu")));
    session
        .lexicon()
        .unwrap()
        .set_gloss_language(SetGlossLanguageRequest {
            gloss_language: Some("en".into()),
            expected_revision: None,
        })
        .unwrap();
    let second = session.check_word("milu");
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
        let verdict = session.check_word("gag");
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
    let shape = run(StopReasons {
        invalid_shape: true,
        ..Default::default()
    });
    assert!(shape.invalid_shape);
}

#[test]
fn a_small_work_cap_makes_the_verdict_incomplete_and_none_makes_it_accepted() {
    let small = open_with(TOY_XML, EngineConfig::cli().with_work_cap(1));
    let capped = small.check_word("milusi");
    assert!(capped.capped);
    assert_eq!(capped.status, Status::Incomplete);
    let roomy = open_with(TOY_XML, EngineConfig::without_limits());
    let verdict = roomy.check_word("milusi");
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
