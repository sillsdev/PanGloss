//! Differential, fallback, cache-invalidation, and build-cost tests for supplied-root `screen` (#1582, #1698).

use std::sync::Arc;
use std::time::Instant;

use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::{BuildMeter, ReduceCaps, SUPPLIED_TOP_MAX_BYTES};
use pg_foma::cascade_intersect::build_cascade;
use pg_lexicon::{AddRequest, SuppliedLexiconRuntime};
use pg_parse::{EngineConfig, Morpher};
use serde_json::{json, Value};

use super::supplied::{build_supplied_top, non_head_admits_any};
use crate::{CallCtx, CancelToken, Session};

const STAGE_GRAMMAR: &str = include_str!("../../tests/data/screen-template-stage-grammar.xml");
const TWO_ROOTS_XML: &str = include_str!("../../tests/data/screen-guess-roots-grammar.xml");
const COMPOUND_XML: &str = include_str!(
    "../../../pg-conformance-fixtures/tests/data/edge-cases/compound-first-member-after-optional-starts/grammar.xml"
);

fn open(xml: &str) -> Session {
    Session::open_hc_xml(xml, EngineConfig::cli().with_guess(Some(false))).unwrap()
}

fn send(session: &Session, request: &Value) -> Value {
    let cancel = CancelToken::new();
    let ctx = CallCtx {
        cancel: &cancel,
        marks: None,
    };
    let response = crate::handle_line(session, &request.to_string(), &ctx);
    let answer = serde_json::to_value(&response).unwrap();
    assert_eq!(answer["type"], "result", "{answer}");
    answer
}

fn add_root(session: &Session, stem: &str) -> pg_lexicon::EntryId {
    let lexicon = session.lexicon().expect("grammar takes stems");
    let sig = lexicon.catalog().signatures()[0].id.clone();
    lexicon
        .add(AddRequest {
            stem: stem.into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .expect("stem adds")
        .value
        .id
}

/// Build `STAGE_GRAMMAR` with additional root stems added as official `posV` entries.
fn grammar_with_roots(xml: &str, stems: &[&str]) -> Arc<pg_grammar::model::Grammar> {
    let mut extra = String::new();
    for (i, stem) in stems.iter().enumerate() {
        extra.push_str(&format!(
            "<LexicalEntry id=\"supE{i}\" partOfSpeech=\"posV\"><Allomorphs><Allomorph id=\"supA{i}\"><PhoneticShape>{stem}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>supM{i}</MorphemeId></LexicalEntry>"
        ));
    }
    let patched = xml.replace("</LexicalEntries>", &format!("{extra}</LexicalEntries>"));
    assert_ne!(patched, xml, "expected </LexicalEntries> marker");
    Arc::new(pg_grammar::load(&patched).unwrap())
}

#[test]
fn plain_screen_matches_hc_and_full_rebuild_with_supplied_roots() {
    let added = ["sat", "mas", "tata"];
    let session = open(STAGE_GRAMMAR);
    for stem in added {
        add_root(&session, stem);
    }

    // Build HC morpher with supplied-root overlay and a full cascade rebuild over `g + S`.
    let lex_rt = session.lexicon().unwrap();
    let snap = lex_rt.snapshot();
    let morpher = lex_rt.morpher(&snap);
    let g_plus = grammar_with_roots(STAGE_GRAMMAR, &added);
    let (rebuilt_layers, _) =
        build_cascade(&g_plus, false, &mut BuildMeter::default_limits()).unwrap();
    let rebuilt_sl = rebuilt_layers.screen_layers(ReduceCaps::default());
    let mut rebuilt_screen = Screen::new(&rebuilt_sl.refs(), ScreenCaps::default());

    // Build test words combining official stem ("ta"), added stems, inflections ("k", "s", "m"), and misses.
    let mut words = Vec::new();
    for stem in ["ta", "sat", "mas", "tata", "kak", "sam", "taka"] {
        for s0 in ["", "k"] {
            for s1 in ["", "s"] {
                for s2 in ["", "m"] {
                    words.push(format!("{stem}{s0}{s1}{s2}"));
                }
            }
        }
    }

    let answer = send(
        &session,
        &json!({"op": "screen", "id": "1", "words": words}),
    );
    let rows = answer["rows"].as_array().unwrap();
    let mut saw_yes_added = false;
    let mut saw_no = false;
    for (word, row) in words.iter().zip(rows) {
        let tokens: Vec<u32> = word.chars().map(|c| rebuilt_layers.char_ids[&c]).collect();
        let rebuilt_verdict = rebuilt_screen.screen(&tokens);
        let outcome = row["outcome"].as_str().unwrap();
        let expected = match rebuilt_verdict {
            Screened::Yes => "yes",
            Screened::No => "no",
            Screened::Undecided(_) => "undecided",
        };
        assert_eq!(
            outcome, expected,
            "overlay screen diverged from full rebuild on {word:?}: {row}"
        );

        let hc_accepted = !morpher.parse_word(word).analyses.is_empty();
        if hc_accepted {
            assert_ne!(
                outcome, "no",
                "soundness violation: HC accepted {word:?} but screen said no"
            );
        }
        if word == "satksm" && outcome == "yes" {
            saw_yes_added = true;
        }
        if outcome == "no" {
            saw_no = true;
        }
    }
    assert!(
        saw_yes_added,
        "inflected form of added stem sat+k+s+m must be yes"
    );
    assert!(saw_no, "unrelated words must be ruled out as no");
}

#[test]
fn replace_mode_matches_only_words_from_supplied_roots() {
    let g = Arc::new(pg_grammar::load(STAGE_GRAMMAR).unwrap());
    let (base_layers, _) = build_cascade(&g, false, &mut BuildMeter::default_limits()).unwrap();
    let base_sl = base_layers.screen_layers(ReduceCaps::default());
    let base = Screen::new(&base_sl.refs(), ScreenCaps::default());

    let lex_rt = SuppliedLexiconRuntime::new(Arc::clone(&g), STAGE_GRAMMAR).unwrap();
    let sig = lex_rt.catalog().signatures()[0].id.clone();
    lex_rt
        .add(AddRequest {
            stem: "sat".into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .unwrap();
    let snap = lex_rt.snapshot();
    let active: Vec<_> = snap.active_roots().values().collect();
    let top = build_supplied_top(&g, base.universe() as u32, active).unwrap();
    let mut replaced = base.with_replaced_top(top.extra_top().clone());

    let tok = |w: &str| -> Vec<u32> { w.chars().map(|c| base_layers.char_ids[&c]).collect() };
    let morpher = Morpher::new(Arc::clone(&g), 100_000);
    // Official-only words must be No under Replace(S).
    assert_eq!(replaced.screen(&tok("ta")), Screened::No);
    assert_eq!(replaced.screen(&tok("taksm")), Screened::No);
    assert!(!morpher.parse_word("taksm").analyses.is_empty());
    // Supplied-root words and their inflections must be Yes under Replace(S).
    for w in ["sat", "satk", "sats", "satm", "satksm"] {
        assert_eq!(
            replaced.screen(&tok(w)),
            Screened::Yes,
            "expected yes for {w}"
        );
    }
    // Words not derivable from `sat` must be No under Replace(S).
    assert_eq!(replaced.screen(&tok("sata")), Screened::No);
    // And under the template stage (with CoReach on Lex!), `satmk` violates template order -> No.
    let (staged_layers, _) = pg_foma::cascade_intersect::build_cascade_staged(
        &g,
        false,
        &mut BuildMeter::default_limits(),
        pg_foma::cascade_intersect::FOMA_BUILD_UNITS,
        pg_foma::cascade_intersect::OpCaps::SCREEN,
        Some(pg_foma::cascade_intersect::TemplateStage::default()),
    )
    .unwrap();
    let staged_sl = staged_layers.screen_layers(ReduceCaps::default());
    let mut staged_base = Screen::new(&staged_sl.refs(), ScreenCaps::default());
    staged_base
        .add_coreach(&mut BuildMeter::default_limits())
        .unwrap();
    let mut staged_replaced = staged_base.with_replaced_top(top.extra_top().clone());
    assert_eq!(staged_replaced.screen(&tok("ta")), Screened::No);
    assert_eq!(staged_replaced.screen(&tok("taksm")), Screened::No);
    assert_eq!(staged_replaced.screen(&tok("satksm")), Screened::Yes);
    assert_eq!(staged_replaced.screen(&tok("satmk")), Screened::No);
}

#[test]
fn compounding_non_head_match_uses_witness() {
    let session = open(COMPOUND_XML);
    let lexicon = session.lexicon().unwrap();
    // Pick the signature with `mprOk` (matches `cr` non-head) vs the one without `mprOk`.
    let sigs = lexicon.catalog().signatures();
    let with_mpr = sigs
        .iter()
        .find(|s| !s.mpr.is_empty())
        .expect("compound fixture has mprOk class");
    let without_mpr = sigs
        .iter()
        .find(|s| s.mpr.is_empty())
        .expect("compound fixture has non-mprOk class");

    // Non-mprOk root cannot be a compound non-head: overlay IS eligible and rules out misses.
    let safe_id = lexicon
        .add(AddRequest {
            stem: "bat".into(),
            gloss: String::new(),
            signatures: vec![without_mpr.id.clone()],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let snap = lexicon.snapshot();
    assert!(!non_head_admits_any(
        &session.grammars[0].grammar,
        &snap.active_roots().values().collect::<Vec<_>>()
    ));
    let safe_ans = send(
        &session,
        &json!({"op": "screen", "id": "safe", "words": ["bat", "bbb"]}),
    );
    assert_eq!(safe_ans["rows"][0]["outcome"], "yes", "{safe_ans}");
    assert_eq!(safe_ans["rows"][1]["outcome"], "no", "{safe_ans}");

    // Adding an mprOk root enables the non-head witness: compounds using `ban` stay undecided while unrelated words stay `no`.
    let unsafe_id = lexicon
        .add(AddRequest {
            stem: "ban".into(),
            gloss: String::new(),
            signatures: vec![with_mpr.id.clone()],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let snap2 = lexicon.snapshot();
    assert!(non_head_admits_any(
        &session.grammars[0].grammar,
        &snap2.active_roots().values().collect::<Vec<_>>()
    ));
    let wit_ans = send(
        &session,
        &json!({"op": "screen", "id": "wit", "words": ["ban", "banta", "banita", "bbb"]}),
    );
    assert_eq!(wit_ans["rows"][0]["outcome"], "yes", "{wit_ans}");
    assert_eq!(wit_ans["rows"][1]["outcome"], "undecided", "{wit_ans}");
    assert_eq!(
        wit_ans["rows"][1]["reason"], "lexicon.supplied-roots",
        "{wit_ans}"
    );
    assert_eq!(wit_ans["rows"][2]["outcome"], "undecided", "{wit_ans}");
    assert_eq!(
        wit_ans["rows"][2]["reason"], "lexicon.supplied-roots",
        "{wit_ans}"
    );
    assert_eq!(wit_ans["rows"][3]["outcome"], "no", "{wit_ans}");

    // Removing the mprOk root invalidates the cached Fallback and restores exact screening.
    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != unsafe_id);
    lexicon.import_document(doc).unwrap();
    let restored = send(
        &session,
        &json!({"op": "screen", "id": "rest", "words": ["bat", "bbb"]}),
    );
    assert_eq!(restored["rows"][0]["outcome"], "yes", "{restored}");
    assert_eq!(restored["rows"][1]["outcome"], "no", "{restored}");

    // Removing the remaining root restores base screening (bat becomes no).
    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != safe_id);
    lexicon.import_document(doc).unwrap();
    let cleared = send(
        &session,
        &json!({"op": "screen", "id": "clr", "words": ["bat"]}),
    );
    assert_eq!(cleared["rows"][0]["outcome"], "no", "{cleared}");
}

#[test]
fn non_head_witness_skips_earlier_stratum_phonology_and_applies_own_stratum() {
    const TWO_STRATA_COMPOUND_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>TwoStrataCompound</Name>
<PartsOfSpeech><PartOfSpeech id="n0"><Name>n0</Name></PartOfSpeech><PartOfSpeech id="n1"><Name>n1</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="pr0"><Name>a_to_b</Name><PhoneticInput><PhoneticSequence><Segment segment="cA" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="cB" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
<PhonologicalRule id="pr1"><Name>k_to_p</Name><PhoneticInput><PhoneticSequence><Segment segment="cK" /></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="cP" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata>
<Stratum characterDefinitionTable="t" phonologicalRules="pr0" morphologicalRuleOrder="unordered" morphologicalRules=""><Name>S0</Name>
<LexicalEntries><LexicalEntry id="e0" partOfSpeech="n0"><Allomorphs><Allomorph id="a0"><PhoneticShape>t</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R0</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum>
<Stratum characterDefinitionTable="t" phonologicalRules="pr1" morphologicalRuleOrder="unordered" morphologicalRules="cr"><Name>S1</Name>
<MorphologicalRuleDefinitions>
<CompoundingRule id="cr" headPartsOfSpeech="n1" nonHeadPartsOfSpeech="n1"><Name>cr</Name><CompoundingSubrules><CompoundingSubrule>
<HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="n0s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="n0s" /><CopyFromInput index="h0" /></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>
</MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="e1" partOfSpeech="n1"><Allomorphs><Allomorph id="a1"><PhoneticShape>tt</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R1</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum>
</Strata></Language></HermitCrabInput>"#;
    let session = open(TWO_STRATA_COMPOUND_XML);
    let lexicon = session.lexicon().unwrap();
    let s1_sig = lexicon
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.pos.as_ref().is_some_and(|p| p.id == "n1"))
        .expect("S1 signature")
        .id
        .clone();
    // Adding `ak` at S1 skips S0's `a -> b`, while S1's `k -> p` rewrites `ak` to `ap`.
    lexicon
        .add(AddRequest {
            stem: "ak".into(),
            gloss: String::new(),
            signatures: vec![s1_sig],
            expected_revision: None,
        })
        .unwrap();
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "s1w", "words": ["aptt", "bptt", "tttt", "bb"]}),
    );
    assert_eq!(ans["rows"][0]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][0]["reason"], "lexicon.supplied-roots", "{ans}");
    assert_eq!(ans["rows"][1]["outcome"], "no", "{ans}");
    assert_eq!(ans["rows"][2]["outcome"], "yes", "{ans}");
    assert_eq!(ans["rows"][3]["outcome"], "no", "{ans}");
}

#[test]
fn before_compounding_affix_grants_non_head_eligibility() {
    const DERIVE_BEFORE_COMPOUND_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>DeriveBeforeCompound</Name>
<PartsOfSpeech>
<PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
<PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
</PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<Strata>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="mz cr"><Name>S0</Name>
<MorphologicalRuleDefinitions>
<MorphologicalRule id="mz" requiredPartsOfSpeech="posV" outputPartOfSpeech="posN" multipleApplication="1"><Name>v_to_n</Name>
<MorphologicalSubrules><MorphologicalSubrule id="ms0">
<MorphologicalInput><PhoneticSequence id="mi0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
<MorphologicalOutput><CopyFromInput index="mi0" /><InsertSegments><PhoneticShape>i</PhoneticShape></InsertSegments></MorphologicalOutput>
</MorphologicalSubrule></MorphologicalSubrules><MorphemeId>MZ</MorphemeId></MorphologicalRule>
<CompoundingRule id="cr" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" deriveBeforeCompounding="true"><Name>cr</Name><CompoundingSubrules><CompoundingSubrule>
<HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="n0" /><CopyFromInput index="h0" /></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>
</MorphologicalRuleDefinitions>
<LexicalEntries>
<LexicalEntry id="e0" partOfSpeech="posN"><Allomorphs><Allomorph id="a0"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R0</MorphemeId></LexicalEntry>
<LexicalEntry id="eV" partOfSpeech="posV"><Allomorphs><Allomorph id="aV"><PhoneticShape>kk</PhoneticShape></Allomorph></Allomorphs><MorphemeId>RV</MorphemeId></LexicalEntry>
</LexicalEntries>
</Stratum>
</Strata></Language></HermitCrabInput>"#;
    let session = open(DERIVE_BEFORE_COMPOUND_XML);
    let lexicon = session.lexicon().unwrap();
    let v_sig = lexicon
        .catalog()
        .signatures()
        .iter()
        .find(|s| s.pos.as_ref().is_some_and(|p| p.id == "posV"))
        .expect("posV signature")
        .id
        .clone();
    // Root `ban` is `posV`, only eligible as `posN` non-head after `mz` adds `i` before compounding.
    lexicon
        .add(AddRequest {
            stem: "ban".into(),
            gloss: String::new(),
            signatures: vec![v_sig],
            expected_revision: None,
        })
        .unwrap();
    let snap = lexicon.snapshot();
    let active: Vec<_> = snap.active_roots().values().collect();
    assert!(
        non_head_admits_any(&session.grammars[0].grammar, &active),
        "deriveBeforeCompounding root must enter nh_roots via non_head_syn_closure"
    );
    let morpher = lexicon.morpher(&snap);
    // Verify the grammar derives `posV -> posN` non-heads on official `kk` (`kk+i+ta`); `screen` stays sound on supplied `ban` via `non_head_syn_closure`.
    assert!(
        !morpher.parse_word("kkita").analyses.is_empty(),
        "HC must parse derived non-head compound kkita"
    );
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "dbc", "words": ["banita", "ban", "ppp"]}),
    );
    assert_eq!(ans["rows"][0]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][0]["reason"], "lexicon.supplied-roots", "{ans}");
    assert_eq!(ans["rows"][1]["outcome"], "yes", "{ans}");
    assert_eq!(ans["rows"][2]["outcome"], "no", "{ans}");
}

#[test]
fn head_first_cross_boundary_phonology_and_boundary_eps() {
    const HEAD_FIRST_BOUNDARY_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>HeadFirstBoundary</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions>
<BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
</BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id="prCross"><Name>t_to_d_before_b</Name>
<PhoneticInput><PhoneticSequence><Segment segment="cT" /></PhoneticSequence></PhoneticInput>
<PhonologicalSubrules><PhonologicalSubrule>
<PhoneticOutput><PhoneticSequence><Segment segment="cD" /></PhoneticSequence></PhoneticOutput>
<Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="cB" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>
</PhonologicalRuleDefinitions>
<Strata>
<Stratum characterDefinitionTable="t" phonologicalRules="prCross" morphologicalRuleOrder="unordered" morphologicalRules="cr"><Name>S0</Name>
<MorphologicalRuleDefinitions>
<CompoundingRule id="cr" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN"><Name>cr</Name><CompoundingSubrules><CompoundingSubrule>
<HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="h0" /><CopyFromInput index="n0" /></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>
</MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="e0" partOfSpeech="posN"><Allomorphs><Allomorph id="a0"><PhoneticShape>at</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R0</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum>
</Strata></Language></HermitCrabInput>"#;
    let session = open(HEAD_FIRST_BOUNDARY_XML);
    let lexicon = session.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();
    // Supplied non-head contains a morpheme boundary `+` (tests `Output::Eps` bypass) and triggers cross-boundary `t -> d / _ b`.
    lexicon
        .add(AddRequest {
            stem: "b+an".into(),
            gloss: String::new(),
            signatures: vec![sig],
            expected_revision: None,
        })
        .unwrap();
    let snap = lexicon.snapshot();
    let morpher = lexicon.morpher(&snap);
    assert!(
        !morpher.parse_word("adban").analyses.is_empty(),
        "HC must parse head-first cross-boundary compound adban"
    );
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "hfb", "words": ["adban", "atban", "at", "kkk"]}),
    );
    assert_eq!(ans["rows"][0]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][0]["reason"], "lexicon.supplied-roots", "{ans}");
    assert_eq!(ans["rows"][1]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][2]["outcome"], "yes", "{ans}");
    assert_eq!(ans["rows"][3]["outcome"], "no", "{ans}");
}

#[test]
fn witness_fallback_when_strata_exceed_cap() {
    const FIVE_STRATA_COMPOUND_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput><Language><Name>FiveStrata</Name>
<PartsOfSpeech>
<PartOfSpeech id="p0"><Name>p0</Name></PartOfSpeech>
<PartOfSpeech id="p1"><Name>p1</Name></PartOfSpeech>
<PartOfSpeech id="p2"><Name>p2</Name></PartOfSpeech>
<PartOfSpeech id="p3"><Name>p3</Name></PartOfSpeech>
<PartOfSpeech id="p4"><Name>p4</Name></PartOfSpeech>
</PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<Strata>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules=""><Name>S0</Name><LexicalEntries><LexicalEntry id="e0" partOfSpeech="p0"><Allomorphs><Allomorph id="a0"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R0</MorphemeId></LexicalEntry></LexicalEntries></Stratum>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules=""><Name>S1</Name><LexicalEntries><LexicalEntry id="e1" partOfSpeech="p1"><Allomorphs><Allomorph id="a1"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R1</MorphemeId></LexicalEntry></LexicalEntries></Stratum>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules=""><Name>S2</Name><LexicalEntries><LexicalEntry id="e2" partOfSpeech="p2"><Allomorphs><Allomorph id="a2"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R2</MorphemeId></LexicalEntry></LexicalEntries></Stratum>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules=""><Name>S3</Name><LexicalEntries><LexicalEntry id="e3" partOfSpeech="p3"><Allomorphs><Allomorph id="a3"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R3</MorphemeId></LexicalEntry></LexicalEntries></Stratum>
<Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cr"><Name>S4</Name>
<MorphologicalRuleDefinitions>
<CompoundingRule id="cr" headPartsOfSpeech="p4" nonHeadPartsOfSpeech="p0 p1 p2 p3 p4"><Name>cr</Name><CompoundingSubrules><CompoundingSubrule>
<HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="n0" /><CopyFromInput index="h0" /></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>
</MorphologicalRuleDefinitions>
<LexicalEntries><LexicalEntry id="e4" partOfSpeech="p4"><Allomorphs><Allomorph id="a4"><PhoneticShape>t</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R4</MorphemeId></LexicalEntry></LexicalEntries>
</Stratum>
</Strata></Language></HermitCrabInput>"#;
    let session = open(FIVE_STRATA_COMPOUND_XML);
    let lexicon = session.lexicon().unwrap();
    for (i, pos_id) in ["p0", "p1", "p2", "p3", "p4"].iter().enumerate() {
        let sig = lexicon
            .catalog()
            .signatures()
            .iter()
            .find(|s| s.pos.as_ref().is_some_and(|p| p.id == *pos_id))
            .expect("stratum signature")
            .id
            .clone();
        lexicon
            .add(AddRequest {
                stem: "a".repeat(i + 1),
                gloss: String::new(),
                signatures: vec![sig],
                expected_revision: None,
            })
            .unwrap();
    }
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "fb5", "words": ["kkk"]}),
    );
    assert_eq!(ans["rows"][0]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][0]["reason"], "lexicon.supplied-roots", "{ans}");
}

#[test]
fn screen_query_with_supplied_non_head_witness() {
    let session = open(COMPOUND_XML);
    let lexicon = session.lexicon().unwrap();
    let with_mpr = lexicon
        .catalog()
        .signatures()
        .iter()
        .find(|s| !s.mpr.is_empty())
        .expect("compound fixture has mprOk class")
        .id
        .clone();
    let sup_id = lexicon
        .add(AddRequest {
            stem: "ban".into(),
            gloss: String::new(),
            signatures: vec![with_mpr],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let ans = send(
        &session,
        &json!({
            "op": "screen",
            "id": "sqw",
            "words": ["ban", "banta", "bbb"],
            "queries": [
                {"name": "sup", "objects": [{"kind": "root", "id": sup_id.as_str()}]}
            ]
        }),
    );
    assert_eq!(ans["queries"]["sup"]["status"], "followed", "{ans}");
    let rows = ans["rows"].as_array().unwrap();
    // Compound `banta` must never be falsely ruled out by plain screen or query.
    assert_ne!(rows[1]["outcome"], "no", "{ans}");
    assert_ne!(rows[1]["affected"], "no", "{ans}");
}

#[test]
fn oversized_overlay_falls_back_to_undecided() {
    let session = open(TWO_ROOTS_XML);
    let lexicon = session.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();
    // Use a deterministic PRNG so stems share minimal prefixes and blow past SUPPLIED_TOP_MAX_BYTES.
    let alphabet = ['a', 't', 'k'];
    let mut state: u64 = 0x5eed_cafe_1234_5678;
    for _ in 0..1200usize {
        let mut stem = String::with_capacity(20);
        for _ in 0..20 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            stem.push(alphabet[((state >> 32) as usize) % alphabet.len()]);
        }
        lexicon
            .add(AddRequest {
                stem,
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "big", "words": ["ttt"]}),
    );
    assert_eq!(ans["rows"][0]["outcome"], "undecided", "{ans}");
    assert_eq!(ans["rows"][0]["reason"], "lexicon.supplied-roots", "{ans}");
}

#[test]
fn live_add_update_and_remove_invalidate_cached_overlay() {
    let session = open(TWO_ROOTS_XML);
    let id = add_root(&session, "tak");
    let a1 = send(
        &session,
        &json!({"op": "screen", "id": "1", "words": ["tak", "ata"]}),
    );
    assert_eq!(a1["rows"][0]["outcome"], "yes", "{a1}");
    assert_eq!(a1["rows"][1]["outcome"], "no", "{a1}");

    let lexicon = session.lexicon().unwrap();
    let mut doc = lexicon.export_document();
    doc.entries.iter_mut().find(|e| e.id == id).unwrap().stem = "ata".into();
    lexicon.import_document(doc).unwrap();
    let a2 = send(
        &session,
        &json!({"op": "screen", "id": "2", "words": ["tak", "ata"]}),
    );
    assert_eq!(a2["rows"][0]["outcome"], "no", "{a2}");
    assert_eq!(a2["rows"][1]["outcome"], "yes", "{a2}");

    let mut doc = lexicon.export_document();
    doc.entries.retain(|e| e.id != id);
    lexicon.import_document(doc).unwrap();
    let a3 = send(
        &session,
        &json!({"op": "screen", "id": "3", "words": ["tak", "ata"]}),
    );
    assert_eq!(a3["rows"][0]["outcome"], "no", "{a3}");
    assert_eq!(a3["rows"][1]["outcome"], "no", "{a3}");
}

#[test]
fn measure_100_supplied_roots_build_time_and_bytes() {
    let g = Arc::new(pg_grammar::load(STAGE_GRAMMAR).unwrap());
    let (base_layers, _) = build_cascade(&g, false, &mut BuildMeter::default_limits()).unwrap();
    let uni = base_layers.layers[0].universe();
    let lex_rt = SuppliedLexiconRuntime::new(Arc::clone(&g), STAGE_GRAMMAR).unwrap();
    let sig = lex_rt.catalog().signatures()[0].id.clone();
    let alphabet = ['a', 't', 'k', 's', 'm'];
    let mut state: u64 = 0x1582_0000_0000_0064;
    for _ in 0..100usize {
        let mut stem = String::with_capacity(8);
        for _ in 0..8 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            stem.push(alphabet[((state >> 32) as usize) % alphabet.len()]);
        }
        lex_rt
            .add(AddRequest {
                stem,
                gloss: String::new(),
                signatures: vec![sig.clone()],
                expected_revision: None,
            })
            .unwrap();
    }
    let snap = lex_rt.snapshot();
    let active: Vec<_> = snap.active_roots().values().collect();
    let t0 = Instant::now();
    let top = build_supplied_top(&g, uni, active).expect("100 stems fit under 1 MiB");
    let elapsed_us = t0.elapsed().as_micros();
    assert!(top.bytes() <= SUPPLIED_TOP_MAX_BYTES);
    eprintln!(
        "MEASURE supplied_top 100 stems: bytes={} states={} build_us={elapsed_us}",
        top.bytes(),
        top.state_count()
    );
}

#[test]
fn affix_and_pgl_queries_screen_over_supplied_roots_and_rule_out_misses() {
    let session = open(STAGE_GRAMMAR);
    let id_sat = add_root(&session, "sat");
    let id_mas = add_root(&session, "mas");
    let pgl_sat = id_sat.as_str().to_string();
    let pgl_mas = id_mas.as_str().to_string();

    let words = vec![
        "ta", "tak", "tas", "tam", "sat", "satk", "sats", "satm", "satksm", "mas", "mask", "kak",
    ];
    let ans = send(
        &session,
        &json!({
            "op": "screen",
            "id": "q1",
            "words": words,
            "queries": [
                {"name": "affix-k", "objects": [{"kind": "affix", "id": "mr0"}]},
                {"name": "sup-sat", "objects": [{"kind": "root", "id": pgl_sat}]},
                {"name": "mixed-mas-s", "objects": [{"kind": "root", "id": pgl_mas}, {"kind": "affix", "id": "mr1"}]},
                {"name": "cat-v", "objects": [{"kind": "category", "id": "posV"}]},
                {"name": "off-ta", "objects": [{"kind": "root", "id": "le1"}]}
            ]
        }),
    );

    let rows = ans["rows"].as_array().unwrap();
    let uses = |w: &str| -> Vec<String> {
        let i = words.iter().position(|x| *x == w).unwrap();
        rows[i]["uses"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    };
    let row = |w: &str| {
        let i = words.iter().position(|x| *x == w).unwrap();
        &rows[i]
    };

    // Unrelated word is ruled out cleanly as `no`, never `undecided(lexicon.supplied-roots)`.
    assert_eq!(row("kak")["outcome"], "no", "{ans}");
    assert!(row("kak").get("reason").is_none(), "{ans}");
    assert_eq!(row("kak")["affected"], "no", "{ans}");
    assert!(row("kak").get("queryReasons").is_none(), "{ans}");

    // Affix query hits inflected supplied stem `satk` and rules out bare `sat`/`ta`.
    assert!(uses("satk").contains(&"affix-k".to_string()), "{ans}");
    assert!(uses("satksm").contains(&"affix-k".to_string()), "{ans}");
    assert!(uses("tak").contains(&"affix-k".to_string()), "{ans}");
    assert!(!uses("sat").contains(&"affix-k".to_string()), "{ans}");
    assert!(!uses("ta").contains(&"affix-k".to_string()), "{ans}");

    // Active `pgl_...` query matches its own bare and inflected forms only.
    assert!(uses("sat").contains(&"sup-sat".to_string()), "{ans}");
    assert!(uses("satksm").contains(&"sup-sat".to_string()), "{ans}");
    assert!(!uses("ta").contains(&"sup-sat".to_string()), "{ans}");
    assert!(!uses("tak").contains(&"sup-sat".to_string()), "{ans}");
    assert!(!uses("mas").contains(&"sup-sat".to_string()), "{ans}");
    assert!(!uses("mask").contains(&"sup-sat".to_string()), "{ans}");

    // Mixed `pgl_...` + affix query matches either.
    assert!(uses("mas").contains(&"mixed-mas-s".to_string()), "{ans}");
    assert!(uses("mask").contains(&"mixed-mas-s".to_string()), "{ans}");
    assert!(uses("sats").contains(&"mixed-mas-s".to_string()), "{ans}");
    assert!(uses("tas").contains(&"mixed-mas-s".to_string()), "{ans}");
    assert!(!uses("sat").contains(&"mixed-mas-s".to_string()), "{ans}");
    assert!(!uses("tak").contains(&"mixed-mas-s".to_string()), "{ans}");

    // Category query includes supplied roots in posV.
    assert!(uses("sat").contains(&"cat-v".to_string()), "{ans}");
    assert!(uses("mas").contains(&"cat-v".to_string()), "{ans}");
    assert!(uses("ta").contains(&"cat-v".to_string()), "{ans}");

    // Official root query still excludes supplied roots.
    assert!(uses("ta").contains(&"off-ta".to_string()), "{ans}");
    assert!(!uses("sat").contains(&"off-ta".to_string()), "{ans}");
}

#[test]
fn pgl_queries_cover_superseded_inactive_override_and_error_contracts() {
    use pg_lexicon::{EntryAuthority, EntryId, ValidationState};

    let guid = "07070707-0707-0707-0707-070707070707";
    let xml = STAGE_GRAMMAR.replace("id=\"le1\"", &format!("id=\"{guid}\""));
    let session = open(&xml);
    let lexicon = session.lexicon().unwrap();
    let sig = lexicon.catalog().signatures()[0].id.clone();

    // Start with ONLY a Superseded and an Inactive entry (`active_roots()` is empty!).
    let id_sup = EntryId::from_bytes([7; 16]);
    let id_ina = lexicon
        .add(AddRequest {
            stem: "sat".into(),
            gloss: String::new(),
            signatures: vec![sig.clone()],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let mut doc = lexicon.export_document();
    let now = doc.entries[0].date_created.clone();
    // Make `id_ina` unsegmentable so import_document reconciles it to `Inactive`.
    doc.entries[0].stem = "z".into();
    // Add an entry whose EntryId matches `guid` so import_document reconciles it to `Superseded`.
    doc.entries.push(pg_lexicon::SuppliedEntry {
        id: id_sup.clone(),
        stem: "ta".into(),
        gloss: String::new(),
        signatures: vec![sig.clone()],
        date_created: now.clone(),
        date_modified: now.clone(),
        authority: EntryAuthority::Supplied,
        state: ValidationState::Active,
    });
    let report = lexicon.import_document(doc).unwrap();
    assert!(report.superseded_entries.contains(&id_sup), "{report:?}");
    assert!(report.inactive_entries.contains(&id_ina), "{report:?}");
    assert!(lexicon.snapshot().active_roots().is_empty());

    let ans_empty = send(
        &session,
        &json!({
            "op": "screen",
            "id": "e1",
            "words": ["ta", "tak", "sat", "mas"],
            "queries": [
                {"name": "sup", "objects": [{"kind": "root", "id": id_sup.as_str()}]},
                {"name": "ina", "objects": [{"kind": "root", "id": id_ina.as_str()}]},
                {"name": "unk", "objects": [{"kind": "root", "id": "pgl_nonexistent"}]},
                {"name": "bad-kind", "objects": [{"kind": "affix", "id": id_sup.as_str()}]}
            ]
        }),
    );
    assert_eq!(
        ans_empty["queries"]["sup"]["status"], "followed",
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["sup"]["counts"],
        json!({"maybe": 2, "no": 2, "undecided": 0}),
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["ina"]["status"], "absent",
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["ina"]["counts"],
        json!({"maybe": 0, "no": 4, "undecided": 0}),
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["unk"]["status"], "refused",
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["unk"]["code"], "mark.unknown-id",
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["bad-kind"]["status"], "refused",
        "{ans_empty}"
    );
    assert_eq!(
        ans_empty["queries"]["bad-kind"]["code"], "mark.kind-mismatch",
        "{ans_empty}"
    );

    // Now replace the entry for `guid` ("ta") with an active override of `guid` -> "mas" (same 128-bit id).
    let mut doc = lexicon.export_document();
    let ov_entry = doc.entries.iter_mut().find(|e| e.id == id_sup).unwrap();
    ov_entry.stem = "mas".into();
    ov_entry.authority = EntryAuthority::SuppliedOverride {
        official_entry_id: guid.into(),
        note: None,
    };
    ov_entry.state = ValidationState::Active;
    lexicon.import_document(doc).unwrap();

    let ans_ov = send(
        &session,
        &json!({
            "op": "screen",
            "id": "ov1",
            "words": ["mas", "mask", "sat"],
            "queries": [
                {"name": "by-pgl", "objects": [{"kind": "root", "id": id_sup.as_str()}]},
                {"name": "by-guid", "objects": [{"kind": "root", "id": guid}]}
            ]
        }),
    );
    // Both match the active override stem `mas` and its inflection `mask`, and reject `sat`.
    for q in ["by-pgl", "by-guid"] {
        assert_eq!(ans_ov["queries"][q]["status"], "followed", "{q}: {ans_ov}");
        assert_eq!(
            ans_ov["queries"][q]["counts"],
            json!({"maybe": 2, "no": 1, "undecided": 0}),
            "{q}: {ans_ov}"
        );
    }
}

#[test]
fn case_policy_written_then_lower_and_fallback_work_with_queries() {
    let session = open(STAGE_GRAMMAR);
    let id_sat = add_root(&session, "sat");
    let ans = send(
        &session,
        &json!({
            "op": "screen",
            "id": "cp1",
            "casePolicy": "written-then-lower",
            "words": ["Satk", "Sat", "Kak"],
            "queries": [
                {"name": "affix-k", "objects": [{"kind": "affix", "id": "mr0"}]},
                {"name": "sup-sat", "objects": [{"kind": "root", "id": id_sat.as_str()}]}
            ]
        }),
    );
    assert_eq!(ans["rows"][0]["form"], "lowercase", "{ans}");
    assert_eq!(
        ans["rows"][0]["uses"],
        json!(["affix-k", "sup-sat"]),
        "{ans}"
    );
    assert_eq!(ans["rows"][1]["uses"], json!(["sup-sat"]), "{ans}");
    assert_eq!(ans["rows"][2]["outcome"], "no", "{ans}");
    assert_eq!(ans["rows"][2]["affected"], "no", "{ans}");

    // Compounding non-head fallback marks active supplied ids undecided and refuses unknown ids.
    let csession = open(COMPOUND_XML);
    let clex = csession.lexicon().unwrap();
    let with_mpr = clex
        .catalog()
        .signatures()
        .iter()
        .find(|s| !s.mpr.is_empty())
        .unwrap()
        .clone();
    let id_bad = clex
        .add(AddRequest {
            stem: "ban".into(),
            gloss: String::new(),
            signatures: vec![with_mpr.id],
            expected_revision: None,
        })
        .unwrap()
        .value
        .id;
    let fb = send(
        &csession,
        &json!({
            "op": "screen",
            "id": "fb1",
            "words": ["ban", "bbb"],
            "queries": [
                {"name": "sup-bad", "objects": [{"kind": "root", "id": id_bad.as_str()}]},
                {"name": "unk", "objects": [{"kind": "root", "id": "pgl_nonexistent"}]}
            ]
        }),
    );
    assert_eq!(fb["queries"]["sup-bad"]["status"], "followed", "{fb}");
    assert_eq!(
        fb["queries"]["sup-bad"]["counts"],
        json!({"maybe": 0, "no": 0, "undecided": 2}),
        "{fb}"
    );
    assert_eq!(
        fb["rows"][0]["queryReasons"]["sup-bad"], "lexicon.supplied-roots",
        "{fb}"
    );
    assert_eq!(fb["queries"]["unk"]["status"], "refused", "{fb}");
    assert_eq!(fb["queries"]["unk"]["code"], "mark.unknown-id", "{fb}");
}

#[test]
fn differential_queries_match_hc_and_full_rebuild_with_supplied_roots() {
    let added = ["sat", "mas"];
    let session = open(STAGE_GRAMMAR);
    let ids: Vec<_> = added.iter().map(|s| add_root(&session, s)).collect();

    let lex_rt = session.lexicon().unwrap();
    let snap = lex_rt.snapshot();
    let morpher = lex_rt.morpher(&snap);
    let g_plus = grammar_with_roots(STAGE_GRAMMAR, &added);
    let (rebuilt_layers, _) =
        build_cascade(&g_plus, false, &mut BuildMeter::default_limits()).unwrap();

    let mut words = Vec::new();
    for stem in ["ta", "sat", "mas", "kak"] {
        for s0 in ["", "k"] {
            for s1 in ["", "s"] {
                for s2 in ["", "m"] {
                    words.push(format!("{stem}{s0}{s1}{s2}"));
                }
            }
        }
    }

    let queries = json!([
        {"name": "affix-k", "objects": [{"kind": "affix", "id": "mr0"}]},
        {"name": "affix-s", "objects": [{"kind": "affix", "id": "mr1"}]},
        {"name": "affix-m", "objects": [{"kind": "affix", "id": "mr2"}]},
        {"name": "cat-v", "objects": [{"kind": "category", "id": "posV"}]},
        {"name": "sup-0", "objects": [{"kind": "root", "id": ids[0].as_str()}]},
        {"name": "sup-1", "objects": [{"kind": "root", "id": ids[1].as_str()}]},
        {"name": "mixed", "objects": [{"kind": "root", "id": ids[0].as_str()}, {"kind": "affix", "id": "mr2"}]}
    ]);
    let ans = send(
        &session,
        &json!({"op": "screen", "id": "diff1", "words": words, "queries": queries}),
    );
    assert_eq!(ans["queriesRefused"], 0, "{ans}");

    // Compare against full rebuild over `g_plus` (mapping `sup-0`/`sup-1` to `supE0`/`supE1`).
    let rebuilt_specs = [
        ("affix-k", "affix", "mr0"),
        ("affix-s", "affix", "mr1"),
        ("affix-m", "affix", "mr2"),
        ("cat-v", "category", "posV"),
        ("sup-0", "root", "supE0"),
        ("sup-1", "root", "supE1"),
    ];
    let word_toks: Vec<Vec<u32>> = words
        .iter()
        .map(|w| w.chars().map(|c| rebuilt_layers.char_ids[&c]).collect())
        .collect();
    let word_refs: Vec<Option<&[u32]>> = word_toks.iter().map(|w| Some(w.as_slice())).collect();
    let tasks: Vec<_> = rebuilt_specs
        .iter()
        .map(|(name, kind, id)| {
            let spec = pg_foma::cascade_intersect::query::QuerySpec {
                name: (*name).into(),
                objects: vec![pg_foma::cascade_intersect::query::QueryObject {
                    kind: (*kind).into(),
                    id: Some((*id).into()),
                    may_be_absent: false,
                }],
            };
            let resolved = pg_foma::cascade_intersect::query::resolve(
                &g_plus,
                &rebuilt_layers.phonology,
                &spec,
            );
            assert_eq!(
                resolved.status,
                pg_foma::cascade_intersect::query::MemberStatus::Followed,
                "query {name} must resolve: {resolved:?}"
            );
            assert_eq!(ans["queries"][*name]["status"], "followed", "{ans}");
            pg_cascade::QueryTask {
                passes: vec![pg_cascade::QueryPass {
                    mark: resolved.mark,
                    needs: pg_cascade::BitSet::filled(words.len(), true),
                }],
            }
        })
        .collect();
    let plain_no = vec![false; words.len()];
    let rebuilt = pg_cascade::QueryEngine::run(
        &rebuilt_layers.layers,
        &word_refs,
        &tasks,
        &plain_no,
        pg_cascade::QueryEngineConfig::default(),
        &pg_cascade::Interrupt::never(),
    );

    let rows = ans["rows"].as_array().unwrap();
    for (wi, word) in words.iter().enumerate() {
        let uses: Vec<&str> = rows[wi]["uses"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect())
            .unwrap_or_default();
        for (qi, (qname, _, _)) in rebuilt_specs.iter().enumerate() {
            let got_maybe = uses.contains(qname);
            let exp_maybe = rebuilt.queries[qi].answers[wi] == Some(pg_cascade::QueryAnswer::Maybe);
            assert_eq!(
                got_maybe, exp_maybe,
                "query {qname} on {word:?} diverged from full rebuild"
            );
        }
        // Zero wrong `no` against HC for affix-k / affix-s / affix-m / sup-0 / sup-1.
        let parsed = morpher.parse_word(word);
        for analysis in &parsed.analyses {
            let text = format!("{analysis:?}");
            if text.contains(ids[0].as_str()) {
                assert!(
                    uses.contains(&"sup-0"),
                    "HC used sup-0 on {word:?} but screen missed it"
                );
                assert!(
                    uses.contains(&"mixed"),
                    "HC used sup-0 on {word:?} but mixed missed it"
                );
            }
            if text.contains(ids[1].as_str()) {
                assert!(
                    uses.contains(&"sup-1"),
                    "HC used sup-1 on {word:?} but screen missed it"
                );
            }
        }
    }
}

#[test]
fn planted_faults_narrow_null_rules_and_drop_override_tag_go_red() {
    use pg_foma::cascade_intersect::query::{
        resolve_with_supplied_fault, QueryObject, QuerySpec, ResolveFault, SuppliedQueryEntry,
        SuppliedQueryState, SuppliedRealization,
    };

    // Null-rule narrowing fault: two official entries make narrowing strictly drop the supplied posV root.
    let null_xml = r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>n</Name><PartsOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t1"><Name>t1</Name><SegmentDefinitions><SegmentDefinition id="c0"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="c1"><Representations><Representation>t</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrNull"><Name>S</Name><MorphologicalRuleDefinitions><MorphologicalRule id="mrNull" requiredPartsOfSpeech="posV" outputPartOfSpeech="posN" multipleApplication="1"><Name>null</Name><MorphologicalSubrules><MorphologicalSubrule id="ms0"><MorphologicalInput><PhoneticSequence id="mi0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="mi0" /></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>Mnull</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id="le1" partOfSpeech="posV"><Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle1</MorphemeId></LexicalEntry><LexicalEntry id="le2" partOfSpeech="posN"><Allomorphs><Allomorph id="a2"><PhoneticShape>at</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rle2</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    let g_null = pg_grammar::load(null_xml).unwrap();
    let sup_tag = pg_cascade::Tag::root(g_null.entries.len() as u32);
    let supplied_null = [SuppliedQueryEntry {
        id: "pgl_nulltest".into(),
        state: SuppliedQueryState::Active {
            tag: sup_tag,
            overrides_official_id: None,
            realizations: vec![SuppliedRealization {
                stratum: 0,
                syn_fs: g_null.fs_interner.get(g_null.entries[0].syn_fs).clone(),
                mpr: g_null.entries[0].mpr.clone(),
            }],
        },
    }];
    let spec_null = QuerySpec {
        name: "null-affix".into(),
        objects: vec![QueryObject {
            kind: "affix".into(),
            id: Some("mrNull".into()),
            may_be_absent: false,
        }],
    };
    let rule_tag = pg_cascade::Tag::rule(0);
    let good =
        resolve_with_supplied_fault(&g_null, &[], &spec_null, &supplied_null, ResolveFault::None);
    assert!(
        good.mark.tags.contains(&rule_tag),
        "safe resolve must keep null rule tag when supplied roots are active: {:?}",
        good.mark.tags
    );
    let faulty = resolve_with_supplied_fault(
        &g_null,
        &[],
        &spec_null,
        &supplied_null,
        ResolveFault::NarrowNullRulesWithSupplied,
    );
    assert!(
        !faulty.mark.tags.contains(&rule_tag) && !faulty.mark.tags.contains(&sup_tag),
        "planted NarrowNullRulesWithSupplied fault must drop the rule tag and miss the supplied root: {:?}",
        faulty.mark.tags
    );

    // 2. DropOverrideTag fault: official GUID query with active override must carry override tag.
    let guid = "22222222-2222-2222-2222-222222222222";
    let g_ov =
        pg_grammar::load(&STAGE_GRAMMAR.replace("id=\"le1\"", &format!("id=\"{guid}\""))).unwrap();
    let ov_tag = pg_cascade::Tag::root(g_ov.entries.len() as u32);
    let supplied_ov = [SuppliedQueryEntry {
        id: "pgl_ovtest".into(),
        state: SuppliedQueryState::Active {
            tag: ov_tag,
            overrides_official_id: Some(guid.into()),
            realizations: vec![SuppliedRealization {
                stratum: 0,
                syn_fs: g_ov.fs_interner.get(g_ov.entries[0].syn_fs).clone(),
                mpr: g_ov.entries[0].mpr.clone(),
            }],
        },
    }];
    let spec_ov = QuerySpec {
        name: "off".into(),
        objects: vec![QueryObject {
            kind: "root".into(),
            id: Some(guid.into()),
            may_be_absent: false,
        }],
    };
    let good_ov =
        resolve_with_supplied_fault(&g_ov, &[], &spec_ov, &supplied_ov, ResolveFault::None);
    assert!(
        good_ov.mark.tags.contains(&ov_tag),
        "safe resolve must include active override tag"
    );
    let faulty_ov = resolve_with_supplied_fault(
        &g_ov,
        &[],
        &spec_ov,
        &supplied_ov,
        ResolveFault::DropOverrideTag,
    );
    assert!(
        !faulty_ov.mark.tags.contains(&ov_tag),
        "planted DropOverrideTag fault must drop the override tag"
    );
}

#[test]
fn template_slot_and_feature_queries_include_supplied_roots() {
    use pg_foma::cascade_intersect::query::{
        resolve_with_supplied, QueryObject, QuerySpec, SuppliedQueryEntry, SuppliedQueryState,
        SuppliedRealization,
    };

    // Official entry is `posN` (empty for `posV` template/slot); supplied entry is `posV` with feature and MPR.
    let xml = r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>f</Name><PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>v</Name></PartOfSpeech></PartsOfSpeech><HeadFeatures><SymbolicFeature id="sfNum"><Name>num</Name><Symbols><Symbol id="sfSg"><Name>sg</Name></Symbol></Symbols></SymbolicFeature></HeadFeatures><MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id="mprA">mprA</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures><CharacterDefinitionTable id="t1"><Name>t1</Name><SegmentDefinitions><SegmentDefinition id="c0"><Representations><Representation>a</Representation></Representations></SegmentDefinition><SegmentDefinition id="c1"><Representations><Representation>t</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules=""><Name>S</Name><MorphologicalRuleDefinitions><MorphologicalRule id="mr0" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" multipleApplication="1"><Name>mr0</Name><MorphologicalSubrules><MorphologicalSubrule id="ms0"><MorphologicalInput><PhoneticSequence id="mi0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="mi0" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>M0</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions><AffixTemplates><AffixTemplate final="true" requiredPartsOfSpeech="posV"><Name>tv</Name><Slot optional="true" morphologicalRules="mr0"><Name>sv</Name></Slot></AffixTemplate></AffixTemplates><LexicalEntries><LexicalEntry id="leN" partOfSpeech="posN"><Allomorphs><Allomorph id="aN"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>Rn</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
    let mut g = pg_grammar::load(xml).unwrap();
    g.templates[0].source_guid = Some("tmpl-v-guid".into());
    g.templates[0].slots[0].source_guid = Some("slot-v-guid".into());

    let sf_num = g
        .syn_features
        .features
        .iter()
        .position(|f| f.xml_id == "sfNum")
        .expect("sfNum loaded");
    let mpr_a = g
        .mpr_features
        .iter()
        .position(|f| f.xml_id == "mprA")
        .expect("mprA loaded");
    let mut b = pg_featstruct::FeatureStructBuilder::new();
    b.add(
        g.syn_features.pos,
        pg_featstruct::FeatureValue::Symbolic(pg_featstruct::SymbolBits(1 << 1)),
    );
    b.add(
        pg_featstruct::FeatId(sf_num as u16),
        pg_featstruct::FeatureValue::Symbolic(pg_featstruct::SymbolBits(1)),
    );
    let sup_fs = b.build();
    let mut sup_mpr = pg_grammar::model::MprSet::default();
    sup_mpr.insert(pg_grammar::model::MprId::try_from(mpr_a).unwrap());

    let sup_tag = pg_cascade::Tag::root(g.entries.len() as u32);
    let supplied = [SuppliedQueryEntry {
        id: "pgl_feat".into(),
        state: SuppliedQueryState::Active {
            tag: sup_tag,
            overrides_official_id: None,
            realizations: vec![SuppliedRealization {
                stratum: 0,
                syn_fs: sup_fs,
                mpr: sup_mpr,
            }],
        },
    }];

    for (kind, id) in [
        ("template", "tmpl-v-guid"),
        ("slot", "slot-v-guid"),
        ("feature", "sfNum"),
        ("feature", "mprA"),
        ("category", "posV"),
    ] {
        let spec = QuerySpec {
            name: format!("{kind}:{id}"),
            objects: vec![QueryObject {
                kind: kind.into(),
                id: Some(id.into()),
                may_be_absent: false,
            }],
        };
        let resolved = resolve_with_supplied(&g, &[], &spec, &supplied);
        assert!(
            resolved.mark.tags.contains(&sup_tag),
            "{kind} query {id} must include supplied root tag {sup_tag:?}: {resolved:?}"
        );
    }
}
