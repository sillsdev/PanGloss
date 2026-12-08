use super::*;

// A small, hand-built, original HermitCrab XML fixture, just enough to exercise affix_glosses/build_realize_map; PanGlossGrammar's wasm-bindgen methods can't easily be driven from a plain cargo test, so these tests target the plain-Rust helpers directly.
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
fn affix_glosses_includes_rule_glosses_but_not_root_glosses() {
    let g = pg_grammar::load(TEST_XML).expect("test fixture loads");
    let glosses = affix_glosses(&g);
    assert!(
        glosses.iter().any(|s| s == "pl"),
        "the plural rule's gloss must be included: {glosses:?}"
    );
    assert!(
        !glosses.iter().any(|s| s == "house"),
        "a lexical-entry (root) gloss must not be treated as an affix gloss: {glosses:?}"
    );
}

#[test]
fn build_realize_map_infers_from_affix_glosses_when_no_sidecar() {
    let g = pg_grammar::load(TEST_XML).expect("test fixture loads");
    let map = build_realize_map(&g, None).expect("builds base map");
    assert_eq!(
        map.lookup("pl"),
        Some(pg_realize::FeatureAssignment::Num(pg_realize::Num::Pl)),
        "the built-in English alias table must recognize the affix rule's 'pl' gloss"
    );
}

#[test]
fn build_realize_map_lets_sidecar_override_the_inferred_base() {
    let g = pg_grammar::load(TEST_XML).expect("test fixture loads");
    let sidecar = "[features]\n\"pl\" = \"Ignore\"\n";
    let map = build_realize_map(&g, Some(sidecar)).expect("builds overridden map");
    assert_eq!(
        map.lookup("pl"),
        Some(pg_realize::FeatureAssignment::Ignore),
        "an explicit sidecar mapping must win over the inferred base for the same gloss key"
    );
}

#[test]
fn build_realize_map_treats_blank_sidecar_the_same_as_none() {
    let g = pg_grammar::load(TEST_XML).expect("test fixture loads");
    let with_none = build_realize_map(&g, None).expect("builds with None");
    let with_blank = build_realize_map(&g, Some("   \n")).expect("builds with blank sidecar");
    assert_eq!(with_none, with_blank);
}

#[test]
fn without_work_limits_removes_the_cap_that_new_keeps() {
    let limited = PanGlossGrammar::new(TEST_XML, None).expect("loads");
    let unlimited = PanGlossGrammar::without_work_limits(TEST_XML, None).expect("loads");
    assert_eq!(
        limited.runtime.analysis_policy(),
        pg_lexicon::AnalysisPolicy::browser_default()
    );
    assert_eq!(
        unlimited.runtime.analysis_policy(),
        pg_lexicon::AnalysisPolicy::without_limits()
    );
}

#[test]
fn wide_mpr_browser_payload_round_trips_supplied_generation() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "mpr-wide-inflection-classes");
    let xml = fixture.load_grammar_xml();
    let host = PanGlossGrammar::without_work_limits(&xml, None).unwrap();
    let signature = host
        .runtime
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.mpr.iter().any(|m| m.id == "ic299"))
        .unwrap()
        .id
        .clone();
    host.runtime
        .add(pg_lexicon::AddRequest {
            stem: "pala".into(),
            gloss: String::new(),
            signatures: vec![signature],
            expected_revision: None,
        })
        .unwrap();
    let parsed = host.runtime.analyze_word("palasaaaaaai", None);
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
        .runtime
        .generate_host_analysis(pg_lexicon::GenerationRequest {
            revision: parsed.revision,
            analysis: decoded,
        })
        .unwrap();
    assert_eq!(generated.words, vec!["palasaaaaaai"]);
}

fn texts<'a>(pieces: &[Piece<'a>]) -> Vec<(bool, &'a str)> {
    pieces
        .iter()
        .map(|p| match p {
            Piece::Word(s) => (true, *s),
            Piece::Other(s) => (false, *s),
        })
        .collect()
}

#[test]
fn analyze_text_without_profile_is_refused_not_split_at_joiners() {
    // Issue #577: the silent empty profile split "don't" (and ZWJ/ZWNJ/U+2019 words) into pieces.
    let err = segment_text("don't", None)
        .err()
        .expect("no profile must be an error");
    assert!(err.contains("requires a segmentation profile"), "{err}");
}

#[test]
fn analyze_text_with_profile_keeps_configured_joiners_whole() {
    let profile = pg_analyzer::SegmentationProfile {
        version: 1,
        source_id: "t".into(),
        source_sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
        word_forming: vec!['\'', '\u{2019}', '\u{200d}', '\u{200c}'],
    };
    let text = "don't don\u{2019}t a\u{200d}b c\u{200c}d";
    let words: Vec<&str> = texts(&segment_text(text, Some(&profile)).unwrap())
        .into_iter()
        .filter(|(w, _)| *w)
        .map(|(_, s)| s)
        .collect();
    assert_eq!(words, ["don't", "don\u{2019}t", "a\u{200d}b", "c\u{200c}d"]);
}

#[test]
fn the_wasm_entry_analyze_and_the_segment_scanner_differ_only_in_the_joiner_policy() {
    let profile = pg_analyzer::SegmentationProfile::from_word_forming("t", []);
    let text = "don't zup-lim 'tis ka\u{2019}b";
    let wasm: Vec<&str> = texts(&segment_text(text, Some(&profile)).unwrap())
        .into_iter()
        .filter(|(w, _)| *w)
        .map(|(_, s)| s)
        .collect();
    let of = |o: &[pg_analyzer::Occurrence]| o.iter().map(|x| x.text.clone()).collect::<Vec<_>>();
    let forming: Vec<bool> = text
        .chars()
        .map(|c| pg_analyzer::is_word_forming(&profile, c))
        .collect();
    assert_eq!(wasm, of(&pg_analyzer::scan_runs(text, &forming, false)));
    assert_eq!(wasm, ["don", "t", "zup", "lim", "tis", "ka", "b"]);
    let joined = pg_analyzer::segment_words(text, &profile);
    assert_eq!(of(&joined), ["don't", "zup", "lim", "tis", "ka\u{2019}b"]);
}
