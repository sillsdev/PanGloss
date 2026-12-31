//! Service-level tests for `EngineConfig::refuse_listed_stem_guesses` and `refusedListedStemGuesses`.

use std::sync::Arc;

use pg_grammar::load;
use pg_grammar_model::model::StratumId;
use pg_parse::{
    EngineConfig, GuessRefusalReason, MatchedListedStem, Morpher, ParseOptions,
    RefusedListedStemGuess, RootAuthority, SuppliedRoot, SuppliedRootOverlay,
};
use serde_json::{json, Value};

use crate::{CallCtx, CancelToken, GrammarSource, LoadReport, Request, Session};

const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ServiceRefuseListedStemFixture</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
    </PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cTUpper"><Representations><Representation>T</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cApos"><Representations><Representation>'</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncStem">
        <Name>Stem</Name>
        <Segment segment="cTUpper" />
        <Segment segment="cT" />
        <Segment segment="cA" />
        <Segment segment="cL" />
        <Segment segment="cU" />
        <Segment segment="cP" />
        <Segment segment="cM" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrIn">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrIn" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>in_suffix</Name>
            <MorphemeId>IN</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subIn">
                <MorphologicalInput excludedMPRFeatures="mprBack">
                  <PhoneticSequence id="stem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem" />
                  <InsertSegments><PhoneticShape>+'in</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="ePattern" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Stem]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>talu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

fn open_session(config: EngineConfig) -> Session {
    let grammar = load(XML).expect("load fixture grammar");
    Session::open(
        Arc::new(grammar),
        GrammarSource {
            semantic_hash: "cd".repeat(32),
            writing_system_digest: None,
        },
        config,
        LoadReport::default(),
    )
}

fn ask(session: &Session, body: Value) -> Value {
    let req = Request::from_value(body).expect("valid request");
    let cancel = CancelToken::new();
    let resp = crate::handle(
        session,
        req,
        &CallCtx {
            cancel: &cancel,
            marks: None,
        },
    );
    serde_json::to_value(resp).expect("serialize response")
}

#[test]
fn parse_omits_refused_field_when_flag_is_off_and_emits_it_when_on() {
    let off = open_session(EngineConfig::cli().with_guess(Some(true)));
    let on = open_session(
        EngineConfig::cli()
            .with_guess(Some(true))
            .with_refuse_listed_stem_guesses(true),
    );
    assert_ne!(off.ready().config_hash, on.ready().config_hash);

    // Flag off: guessed analysis returned, field omitted from JSON.
    let off_plain = ask(&off, json!({"id": "1", "op": "parse", "word": "talu'in"}));
    assert_eq!(off_plain["guessed"], true);
    assert!(off_plain.get("refusedListedStemGuesses").is_none());

    let off_details = ask(
        &off,
        json!({"id": "2", "op": "parse", "word": "talu'in", "traceDetails": true}),
    );
    assert!(off_details.get("refusedListedStemGuesses").is_none());
    assert!(off_details["result"]["result"]
        .get("refusedListedStemGuesses")
        .is_none());

    // Flag on: refused guess omitted from analyses and reported on plain, analyses, and traceDetails replies.
    let expected = json!([{
        "guess": "talu",
        "matched": {
            "kind": "grammar",
            "entryId": "eTalu",
            "allomorphId": "aTalu",
        },
        "stratum": 0,
        "reason": "matches_listed_stem",
    }]);
    let on_plain = ask(&on, json!({"id": "3", "op": "parse", "word": "talu'in"}));
    assert_eq!(on_plain["guessed"], false);
    assert_eq!(on_plain["refusedListedStemGuesses"], expected);

    let on_analyses = ask(
        &on,
        json!({"id": "4", "op": "parse", "word": "talu'in", "analyses": true}),
    );
    assert_eq!(on_analyses["analyses"], json!([]));
    assert_eq!(on_analyses["refusedListedStemGuesses"], expected);

    let on_details = ask(
        &on,
        json!({"id": "5", "op": "parse", "word": "talu'in", "traceDetails": true}),
    );
    assert_eq!(on_details["refusedListedStemGuesses"], expected);
    assert_eq!(
        on_details["result"]["result"]["refusedListedStemGuesses"],
        expected
    );

    // Repeat traceDetails hits the cache and preserves refusedListedStemGuesses.
    let on_details_hit = ask(
        &on,
        json!({"id": "6", "op": "parse", "word": "talu'in", "traceDetails": true}),
    );
    assert_eq!(on_details_hit["refusedListedStemGuesses"], expected);
    assert_eq!(
        on_details_hit["result"]["result"]["refusedListedStemGuesses"],
        expected
    );

    // Case-sensitive: "Talu" differs from listed "talu", so it is guessed and the field is omitted.
    let upper = ask(&on, json!({"id": "7", "op": "parse", "word": "Talu'in"}));
    assert_eq!(upper["guessed"], true);
    assert!(upper.get("refusedListedStemGuesses").is_none());

    // Unlisted stem is guessed and the field is omitted.
    let unlisted = ask(&on, json!({"id": "8", "op": "parse", "word": "pumu'in"}));
    assert_eq!(unlisted["guessed"], true);
    assert!(unlisted.get("refusedListedStemGuesses").is_none());
}

#[test]
fn project_refused_listed_stem_guesses_formats_supplied_and_verdict_preserves_list() {
    let grammar = Arc::new(load(XML).expect("load fixture grammar"));
    let syn_fs = grammar.fs_interner.get(grammar.entries[0].syn_fs).clone();
    let back_mpr = grammar.entries[1].mpr.clone();
    let overlay = Arc::new(
        SuppliedRootOverlay::build(
            &grammar,
            vec![SuppliedRoot {
                entry_id: "supEntry1".to_string(),
                realization_id: "supReal1".to_string(),
                lexical_spelling: "pumu".to_string(),
                gloss: "supplied".to_string(),
                syn_fs,
                mpr: back_mpr,
                stratum: StratumId(0),
                authority: RootAuthority::Supplied,
            }],
        )
        .expect("build overlay"),
    );
    let morpher = Morpher::new_with_overlay(Arc::clone(&grammar), usize::MAX, overlay);
    let opts = ParseOptions::default()
        .with_guess_root(true)
        .with_refuse_listed_stem_guesses(true);
    let outcome = morpher.parse_word_opts("pumu'in", &opts);
    assert_eq!(outcome.refused_listed_stem_guesses.len(), 1);
    let projected =
        super::project_refused_listed_stem_guesses(&outcome.refused_listed_stem_guesses, &grammar);
    assert_eq!(
        serde_json::to_value(&projected).unwrap(),
        json!([{
            "guess": "pumu",
            "matched": {
                "kind": "supplied",
                "entryId": "supEntry1",
                "realizationId": "supReal1",
            },
            "stratum": 0,
            "reason": "matches_listed_stem",
        }])
    );

    // Confirm verdict_preserving_outcome does not drop refused_listed_stem_guesses.
    let synthetic = pg_parse::ParseOutcome {
        refused_listed_stem_guesses: vec![RefusedListedStemGuess {
            guess: "talu".to_string(),
            matched: MatchedListedStem::Supplied {
                entry_id: "e".to_string(),
                realization_id: "r".to_string(),
            },
            stratum: StratumId(0),
            reason: GuessRefusalReason::MatchesListedStem,
        }],
        ..pg_parse::ParseOutcome::not_searched()
    };
    let cloned = super::clone_outcome_for_verdict(&synthetic);
    assert_eq!(
        cloned.refused_listed_stem_guesses,
        synthetic.refused_listed_stem_guesses
    );
}
