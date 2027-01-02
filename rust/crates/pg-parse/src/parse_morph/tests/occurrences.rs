//! Tests for `MorphOccurrence` application identity, `project_parse_analysis_occurrences`, and `why-not` multiplicity.

use std::sync::Arc;

use super::*;
use crate::{Morpher, ParseOptions, RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use pg_grammar_model::model::{AllomorphOwner, MorphRuleDef, MorphemeOwner};

const ROOT_ENTRY: &str = "b0000000-0000-4000-8000-000000000010";
const ROOT_FORM: &str = "c0000000-0000-4000-8000-000000000010";
const CAUS_GUID: &str = "a0000000-0000-4000-8000-000000000011";
const CAUS_FORM: &str = "d0000000-0000-4000-8000-000000000011";
const PRE_GUID: &str = "a0000000-0000-4000-8000-000000000012";
const PRE_FORM: &str = "d0000000-0000-4000-8000-000000000012";
const CIRC_GUID: &str = "a0000000-0000-4000-8000-000000000013";
const CIRC_FORM_L: &str = "d0000000-0000-4000-8000-000000000013";
const CIRC_FORM_R: &str = "d1000000-0000-4000-8000-000000000013";
const INF_GUID: &str = "a0000000-0000-4000-8000-000000000014";
const INF_FORM: &str = "d0000000-0000-4000-8000-000000000014";

fn assign_guids(grammar: &mut Grammar) {
    for (idx, info) in grammar.morphemes.iter_mut().enumerate() {
        let key = info
            .morph_id
            .as_deref()
            .unwrap_or(info.xml_key.as_str())
            .to_string();
        let (entry_guid, msa_guid) = match key.as_str() {
            "KAL" => (
                "b0000000-0000-4000-8000-000000000101".to_string(),
                "e0000000-0000-4000-8000-000000000101".to_string(),
            ),
            "TUM" => (
                "b0000000-0000-4000-8000-000000000102".to_string(),
                "e0000000-0000-4000-8000-000000000102".to_string(),
            ),
            "SOP" => (
                "b0000000-0000-4000-8000-000000000103".to_string(),
                "e0000000-0000-4000-8000-000000000103".to_string(),
            ),
            "NCA" => (
                "b0000000-0000-4000-8000-000000000201".to_string(),
                "e0000000-0000-4000-8000-000000000201".to_string(),
            ),
            "NCB" => (
                "b0000000-0000-4000-8000-000000000202".to_string(),
                "e0000000-0000-4000-8000-000000000202".to_string(),
            ),
            "CMPA" => (
                "b0000000-0000-4000-8000-000000000203".to_string(),
                "e0000000-0000-4000-8000-000000000203".to_string(),
            ),
            "CMPB" => (
                "b0000000-0000-4000-8000-000000000204".to_string(),
                "e0000000-0000-4000-8000-000000000204".to_string(),
            ),
            "KAT" | "eRoot" => (ROOT_ENTRY.to_string(), ROOT_ENTRY.to_string()),
            "CAUS" | "mrCaus" => (CAUS_GUID.to_string(), CAUS_GUID.to_string()),
            "PRE" | "mrPre" => (PRE_GUID.to_string(), PRE_GUID.to_string()),
            "CIRC" | "mrCirc" => (CIRC_GUID.to_string(), CIRC_GUID.to_string()),
            "INF" | "mrInf" => (INF_GUID.to_string(), INF_GUID.to_string()),
            _ => (
                format!("b0000000-0000-4000-8000-{:012}", idx + 1),
                format!("e0000000-0000-4000-8000-{:012}", idx + 1),
            ),
        };
        info.owner = Some(MorphemeOwner {
            entry_guid,
            keys_by_infl_type: false,
        });
        info.source_msa_guid = Some(msa_guid);
    }
    for (allo_idx, owner) in grammar.allomorph_owners.iter().copied().enumerate() {
        let source = &mut grammar.allomorph_sources[allo_idx];
        match owner {
            AllomorphOwner::Root(_, _) => {
                source.form_guids = vec![Some(ROOT_FORM.to_string())];
            }
            AllomorphOwner::Affix(rule_id, _) => {
                let morpheme = match &grammar.mrules[rule_id.0 as usize] {
                    MorphRuleDef::AffixProcess(def) => def.morpheme,
                    MorphRuleDef::Realizational(def) => def.morpheme,
                    MorphRuleDef::Compounding(_) => continue,
                };
                let info = &grammar.morphemes[morpheme.0 as usize];
                let key = info.morph_id.as_deref().unwrap_or(info.xml_key.as_str());
                source.form_guids = match key {
                    "CAUS" | "mrCaus" => vec![Some(CAUS_FORM.to_string())],
                    "PRE" | "mrPre" => vec![Some(PRE_FORM.to_string())],
                    "CIRC" | "mrCirc" => {
                        vec![Some(CIRC_FORM_L.to_string()), Some(CIRC_FORM_R.to_string())]
                    }
                    "INF" | "mrInf" => {
                        source.placement = SourceMorphPlacement::InsertBeforeLast;
                        vec![Some(INF_FORM.to_string())]
                    }
                    _ => vec![Some(format!(
                        "d0000000-0000-4000-8000-{:012}",
                        allo_idx + 1
                    ))],
                };
            }
        }
    }
}

fn multi_affix_grammar() -> Arc<Grammar> {
    const XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>OccurrenceMultiAffix</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrCaus mrPre mrCirc mrInf">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrCaus" multipleApplication="2" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>caus</Name>
            <MorphemeId>CAUS</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sCaus">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st" /><InsertSegments><PhoneticShape>is</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrPre" multipleApplication="2" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>pre</Name>
            <MorphemeId>PRE</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sPre">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>pa</PhoneticShape></InsertSegments><CopyFromInput index="st" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrCirc" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>circ</Name>
            <MorphemeId>CIRC</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sCirc">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments><CopyFromInput index="st" /><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrInf" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>inf</Name>
            <MorphemeId>INF</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="sInf">
                <MorphologicalInput><PhoneticSequence id="h"><SimpleContext naturalClass="ncAny" /></PhoneticSequence><PhoneticSequence id="tl"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h" /><InsertSegments><PhoneticShape>b</PhoneticShape></InsertSegments><CopyFromInput index="tl" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eRoot" partOfSpeech="posV">
            <MorphemeId>KAT</MorphemeId>
            <Allomorphs><Allomorph id="aRoot"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let mut g = pg_grammar::load(XML).expect("multi-affix grammar loads");
    assign_guids(&mut g);
    Arc::new(g)
}

#[test]
fn double_affix_preserves_both_occurrences_while_default_dedups() {
    let g = multi_affix_grammar();
    let m = Morpher::new(g.clone(), usize::MAX);
    let out = m.parse_word_opts("katisis", &ParseOptions::default());
    assert_eq!(out.analyses, vec![("KAT+CAUS".into(), "katisis".into())]);
    let wa = &out.structured[0];
    let default = project_parse_analysis(wa, &g).expect("default projects");
    assert_eq!(default.morphs.len(), 2, "HC/FW parity keeps KAT+CAUS");

    let occs = project_parse_analysis_occurrences(wa, &g).expect("occurrences project");
    assert_eq!(occs.len(), 3, "expected [KAT, CAUS, CAUS], got {occs:?}");
    let forms: Vec<_> = occs.iter().map(|o| o.form.as_deref()).collect();
    assert_eq!(
        forms,
        vec![Some(ROOT_FORM), Some(CAUS_FORM), Some(CAUS_FORM)]
    );
    let entries: Vec<_> = occs.iter().map(|o| o.entry.as_deref()).collect();
    assert_eq!(
        entries,
        vec![Some(ROOT_ENTRY), Some(CAUS_GUID), Some(CAUS_GUID)]
    );
    assert_ne!(
        occs[1].application, occs[2].application,
        "distinct affix applications must carry distinct application ids"
    );
    assert!(occs.iter().all(|o| o.application.is_some()));
    assert!(occs.iter().all(|o| o.subsumed.is_none()));
}

#[test]
fn single_circumfix_and_infixed_root_keep_one_application() {
    let g = multi_affix_grammar();
    let m = Morpher::new(g.clone(), usize::MAX);

    let circ = m.parse_word_opts("dkatd", &ParseOptions::default());
    assert_eq!(circ.analyses, vec![("CIRC+KAT".into(), "dkatd".into())]);
    let occs =
        project_parse_analysis_occurrences(&circ.structured[0], &g).expect("circumfix projects");
    assert_eq!(occs.len(), 3);
    assert_eq!(occs[0].form.as_deref(), Some(CIRC_FORM_L));
    assert_eq!(occs[1].form.as_deref(), Some(ROOT_FORM));
    assert_eq!(occs[2].form.as_deref(), Some(CIRC_FORM_R));
    assert_eq!(
        occs[0].application, occs[2].application,
        "both halves of one circumfix share one application id"
    );
    assert!(occs[0].application.is_some());

    let inf = m.parse_word_opts("kbat", &ParseOptions::default());
    assert_eq!(inf.analyses.len(), 1);
    let occs = project_parse_analysis_occurrences(&inf.structured[0], &g).expect("infix projects");
    assert_eq!(
        occs.len(),
        2,
        "split runs of one infixed root collapse to one occurrence: {occs:?}"
    );
    let forms: Vec<_> = occs.iter().map(|o| o.form.as_deref()).collect();
    assert_eq!(forms, vec![Some(INF_FORM), Some(ROOT_FORM)]);
}

#[test]
fn compound_with_repeated_affix_preserves_both_members_in_surface_order() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/compound-affixed-nonhead/grammar.xml"
    );
    let xml = std::fs::read_to_string(path).unwrap().replace(
        r#"<CompoundingRule id="cr1""#,
        r#"<CompoundingRule id="cr1" inflectBeforeCompounding="true""#,
    );
    let mut g = pg_grammar::load(&xml).expect("compound grammar loads");
    assign_guids(&mut g);
    let g = Arc::new(g);
    let m = Morpher::new(g.clone(), usize::MAX);

    let out = m.parse_word_opts("mtum-mtum", &ParseOptions::default());
    assert_eq!(
        out.analyses,
        vec![("NCA+TUM+CMPA".into(), "mtum-mtum".into())]
    );
    let wa = &out.structured[0];
    let default = project_parse_analysis(wa, &g).expect("default projects");
    let occs = project_parse_analysis_occurrences(wa, &g).expect("occurrences project");
    assert!(
        occs.len() > default.morphs.len(),
        "occurrences must preserve repeated compound affix/root: default={} occs={}",
        default.morphs.len(),
        occs.len()
    );
    let entries: Vec<_> = occs.iter().map(|o| o.entry.as_deref()).collect();
    assert_eq!(
        entries,
        vec![
            Some("b0000000-0000-4000-8000-000000000201"),
            Some("b0000000-0000-4000-8000-000000000102"),
            Some("b0000000-0000-4000-8000-000000000203"),
            Some("b0000000-0000-4000-8000-000000000102"),
        ]
    );
    assert_ne!(occs[1].application, occs[3].application);
}

#[test]
fn subsumed_child_is_never_merged_and_stays_flagged() {
    let mut g = grammar(Some(ROOT_ENTRY), None, vec![vec![Some(ROOT_FORM)]]);
    g.morphemes[0].owner = Some(MorphemeOwner {
        entry_guid: ROOT_ENTRY.to_string(),
        keys_by_infl_type: false,
    });
    let wa = analysis(
        vec![
            MorphOccurrence {
                allomorph_id: 0,
                morpheme_id: 0,
                order: 0,
                application: Some(1),
                subsumed: Some(true),
            },
            MorphOccurrence {
                allomorph_id: 0,
                morpheme_id: 0,
                order: 1,
                application: Some(1),
                subsumed: None,
            },
        ],
        None,
    );
    assert!(!wa.morph_occurrences[0].shares_application(&wa.morph_occurrences[1]));
    let occs = project_parse_analysis_occurrences(&wa, &g).expect("occurrences project");
    assert_eq!(occs.len(), 2);
    assert_eq!(occs[0].subsumed, Some(true));
    assert_eq!(occs[1].subsumed, None);
}

#[test]
fn bare_repeated_stem_compound_preserves_both_roots_for_grammar_and_supplied() {
    const COMPOUND: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput><Language><Name>BareRepeat</Name>
<PartsOfSpeech><PartOfSpeech id="pos"><Name>POS</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t"><Name>Main</Name><SegmentDefinitions>
  <SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
  <SegmentDefinition id="e"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><FeatureNaturalClass id="any"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="t" morphologicalRuleOrder="unordered" morphologicalRules="cmp">
  <Name>S</Name>
  <MorphologicalRuleDefinitions>
    <CompoundingRule id="cmp" headPartsOfSpeech="pos" nonHeadPartsOfSpeech="pos" outputPartOfSpeech="pos">
      <Name>cmp</Name><CompoundingSubrules><CompoundingSubrule>
        <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
        <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
        <MorphologicalOutput><CopyFromInput index="h" /><CopyFromInput index="n" /></MorphologicalOutput>
      </CompoundingSubrule></CompoundingSubrules>
    </CompoundingRule>
  </MorphologicalRuleDefinitions>
  <LexicalEntries><LexicalEntry id="eRoot" partOfSpeech="pos"><MorphemeId>KAT</MorphemeId><Allomorphs><Allomorph id="a0"><PhoneticShape>aa</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#;
    let mut g = pg_grammar::load(COMPOUND).expect("compound loads");
    assign_guids(&mut g);
    let g = Arc::new(g);

    // Grammar root repeated: default keeps 1 morph, occurrences keeps 2.
    let m = Morpher::new(g.clone(), usize::MAX);
    let out = m.parse_word_opts("aaaa", &ParseOptions::default());
    assert_eq!(out.analyses, vec![("KAT".into(), "aaaa".into())]);
    assert_eq!(
        project_parse_analysis(&out.structured[0], &g)
            .unwrap()
            .morphs
            .len(),
        1
    );
    let occs = project_parse_analysis_occurrences(&out.structured[0], &g).unwrap();
    assert_eq!(occs.len(), 2);
    assert_ne!(occs[0].application, occs[1].application);
    assert_eq!(occs[0].entry.as_deref(), Some(ROOT_ENTRY));
    assert_eq!(occs[1].entry.as_deref(), Some(ROOT_ENTRY));

    // Supplied root repeated: default keeps 1 morph, occurrences keeps 2.
    let model = &g.entries[0];
    let sup = SuppliedRoot {
        entry_id: "pgl_barn".into(),
        realization_id: "pgl_barn:sig0".into(),
        lexical_spelling: "ee".into(),
        gloss: String::new(),
        syn_fs: g.fs_interner.get(model.syn_fs).clone(),
        mpr: model.mpr.clone(),
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = SuppliedRootOverlay::build(&g, vec![sup]).unwrap();
    let ms = Morpher::new_with_overlay(g.clone(), usize::MAX, Arc::new(overlay));
    let out_s = ms.parse_word_opts("eeee", &ParseOptions::default());
    assert_eq!(
        project_parse_analysis(&out_s.structured[0], &g)
            .unwrap()
            .morphs
            .len(),
        1
    );
    let occs_s = project_parse_analysis_occurrences(&out_s.structured[0], &g).unwrap();
    assert_eq!(occs_s.len(), 2);
    assert_eq!(occs_s[0].supplied_entry.as_deref(), Some("pgl_barn"));
    assert_eq!(occs_s[1].supplied_entry.as_deref(), Some("pgl_barn"));
    assert_ne!(occs_s[0].application, occs_s[1].application);
}

#[test]
fn why_not_preserves_repeated_affix_multiplicity_and_root_index() {
    use crate::why_not::{why_not, Candidate, ExpectedMorph, WhyNotOutcome, WhyNotRequest};
    let g = multi_affix_grammar();
    let m = Morpher::new(g.clone(), usize::MAX);
    let ask = |word: &str, ids: &[&str]| {
        let req = WhyNotRequest {
            word,
            candidates: vec![Candidate {
                positions: ids.iter().map(|id| vec![ExpectedMorph::new(*id)]).collect(),
            }],
            root_index: None,
        };
        why_not(&m, &req).expect("why_not runs")
    };
    // Double causative accepts when both CAUS occurrences are expected.
    match &ask("katisis", &["eRoot", "mrCaus", "mrCaus"]).results[0].outcome {
        WhyNotOutcome::Accepted(acc) => {
            assert_eq!(acc.analysis.morphs.len(), 3);
            assert_eq!(acc.analysis.root_index, 0);
        }
        other => panic!("expected Accepted for double causative, got {other:?}"),
    }
    // Single causative must NOT falsely match double causative.
    assert!(
        !matches!(
            ask("katisis", &["eRoot", "mrCaus"]).results[0].outcome,
            WhyNotOutcome::Accepted(_)
        ),
        "KAT+CAUS must not falsely accept katisis (KAT+CAUS+CAUS)"
    );
    // Double prefix shifts root_index to 2 in occurrence space.
    match &ask("papakat", &["mrPre", "mrPre", "eRoot"]).results[0].outcome {
        WhyNotOutcome::Accepted(acc) => {
            assert_eq!(acc.analysis.morphs.len(), 3);
            assert_eq!(acc.analysis.root_index, 2);
        }
        other => panic!("expected Accepted for double prefix, got {other:?}"),
    }
}

#[test]
fn single_pass_with_occurrences_matches_separate_calls() {
    let g = multi_affix_grammar();
    let m = Morpher::new(g.clone(), usize::MAX);
    for word in ["katisis", "papakat", "dkatd", "kbat"] {
        let out = m.parse_word_opts(word, &ParseOptions::default());
        assert!(!out.structured.is_empty(), "{word} should parse");
        for wa in &out.structured {
            let expected_analysis = project_parse_analysis(wa, &g).unwrap();
            let expected_occs = project_parse_analysis_occurrences(wa, &g).unwrap();
            let (actual_analysis, actual_occs) =
                project_parse_analysis_with_occurrences(wa, &g).unwrap();
            assert_eq!(
                actual_analysis, expected_analysis,
                "analysis mismatch for {word}"
            );
            assert_eq!(
                actual_occs, expected_occs,
                "occurrences mismatch for {word}"
            );
        }
    }

    // Interleaved multi-application circumfix falls back to exact collapsed pairing.
    let circ = m.parse_word_opts("dkatd", &ParseOptions::default());
    let base = &circ.structured[0];
    let circ_occ = base
        .morph_occurrences
        .iter()
        .find(|o| {
            g.allomorph_sources[o.allomorph_id as usize]
                .form_guids
                .len()
                == 2
        })
        .expect("circumfix occurrence");
    let mut interleaved = base.clone();
    interleaved.morph_occurrences = vec![
        MorphOccurrence {
            order: 0,
            allomorph_id: circ_occ.allomorph_id,
            morpheme_id: circ_occ.morpheme_id,
            application: Some(1),
            subsumed: None,
        },
        MorphOccurrence {
            order: 1,
            allomorph_id: circ_occ.allomorph_id,
            morpheme_id: circ_occ.morpheme_id,
            application: Some(2),
            subsumed: None,
        },
        MorphOccurrence {
            order: 2,
            allomorph_id: circ_occ.allomorph_id,
            morpheme_id: circ_occ.morpheme_id,
            application: Some(2),
            subsumed: None,
        },
        MorphOccurrence {
            order: 3,
            allomorph_id: circ_occ.allomorph_id,
            morpheme_id: circ_occ.morpheme_id,
            application: Some(1),
            subsumed: None,
        },
    ];
    let expected_analysis = project_parse_analysis(&interleaved, &g).unwrap();
    let expected_occs = project_parse_analysis_occurrences(&interleaved, &g).unwrap();
    let (actual_analysis, actual_occs) =
        project_parse_analysis_with_occurrences(&interleaved, &g).unwrap();
    assert_eq!(actual_analysis, expected_analysis);
    assert_eq!(actual_occs, expected_occs);
}

#[test]
fn circumfix_split_by_infix_projects_prefix_suffix_and_both_halves() {
    let g = multi_affix_grammar();
    let m = Morpher::new(g.clone(), usize::MAX);
    let circ_base = &m
        .parse_word_opts("dkatd", &ParseOptions::default())
        .structured[0];
    let inf_base = &m
        .parse_word_opts("kbat", &ParseOptions::default())
        .structured[0];
    let root_occ = circ_base
        .morph_occurrences
        .iter()
        .find(|o| {
            g.allomorph_sources[o.allomorph_id as usize]
                .form_guids
                .len()
                == 1
        })
        .expect("root occurrence");
    let circ_occ = circ_base
        .morph_occurrences
        .iter()
        .find(|o| {
            g.allomorph_sources[o.allomorph_id as usize]
                .form_guids
                .len()
                == 2
        })
        .expect("circumfix occurrence");
    let inf_occ = inf_base
        .morph_occurrences
        .iter()
        .find(|o| {
            g.allomorph_sources[o.allomorph_id as usize]
                .form_guids
                .iter()
                .any(|f| f.as_deref() == Some(INF_FORM))
        })
        .expect("infix occurrence");

    let piece = |order: u32, src: &MorphOccurrence, application: Option<u8>| MorphOccurrence {
        order,
        allomorph_id: src.allomorph_id,
        morpheme_id: src.morpheme_id,
        application,
        subsumed: None,
    };

    let cases = [
        (
            "prefix split",
            vec![
                piece(0, circ_occ, Some(1)),
                piece(1, inf_occ, Some(2)),
                piece(2, circ_occ, Some(1)),
                piece(3, root_occ, Some(0)),
                piece(4, circ_occ, Some(1)),
            ],
            vec![
                Some(INF_FORM),
                Some(CIRC_FORM_L),
                Some(ROOT_FORM),
                Some(CIRC_FORM_R),
            ],
            vec![
                Some(INF_FORM),
                Some(CIRC_FORM_L),
                Some(ROOT_FORM),
                Some(CIRC_FORM_R),
            ],
        ),
        (
            "suffix split",
            vec![
                piece(0, circ_occ, Some(1)),
                piece(1, root_occ, Some(0)),
                piece(2, circ_occ, Some(1)),
                piece(3, inf_occ, Some(2)),
                piece(4, circ_occ, Some(1)),
            ],
            vec![
                Some(CIRC_FORM_L),
                Some(INF_FORM),
                Some(ROOT_FORM),
                Some(CIRC_FORM_R),
            ],
            vec![
                Some(CIRC_FORM_L),
                Some(INF_FORM),
                Some(ROOT_FORM),
                Some(CIRC_FORM_R),
            ],
        ),
        (
            "both halves split",
            vec![
                piece(0, circ_occ, Some(1)),
                piece(1, inf_occ, Some(2)),
                piece(2, circ_occ, Some(1)),
                piece(3, root_occ, Some(0)),
                piece(4, circ_occ, Some(1)),
                piece(5, inf_occ, Some(3)),
                piece(6, circ_occ, Some(1)),
            ],
            // Plain projection deduplicates the repeated INF morph; occurrences keep both.
            vec![
                Some(INF_FORM),
                Some(CIRC_FORM_L),
                Some(ROOT_FORM),
                Some(CIRC_FORM_R),
            ],
            vec![
                Some(INF_FORM),
                Some(CIRC_FORM_L),
                Some(INF_FORM),
                Some(ROOT_FORM),
                Some(CIRC_FORM_R),
            ],
        ),
    ];

    for (label, occs, expected_plain, expected_occs) in cases {
        let mut wa = circ_base.clone();
        wa.morph_occurrences = occs;
        let plain = project_parse_analysis(&wa, &g).unwrap_or_else(|e| panic!("{label}: {e}"));
        let projected_occs =
            project_parse_analysis_occurrences(&wa, &g).unwrap_or_else(|e| panic!("{label}: {e}"));
        let (combined_plain, combined_occs) = project_parse_analysis_with_occurrences(&wa, &g)
            .unwrap_or_else(|e| panic!("{label}: {e}"));
        let plain_forms: Vec<_> = plain.morphs.iter().map(|m| m.form.as_deref()).collect();
        let occ_forms: Vec<_> = projected_occs.iter().map(|o| o.form.as_deref()).collect();
        assert_eq!(plain_forms, expected_plain, "{label} plain");
        assert_eq!(occ_forms, expected_occs, "{label} occs");
        assert_eq!(combined_plain, plain, "{label} combined plain");
        assert_eq!(combined_occs, projected_occs, "{label} combined occs");
    }

    // Three unannotated pieces (`application: None`) must NOT be swallowed as one circumfix.
    let mut legacy_three = circ_base.clone();
    legacy_three.morph_occurrences = vec![
        piece(0, circ_occ, None),
        piece(1, root_occ, None),
        piece(2, circ_occ, None),
        piece(3, circ_occ, None),
    ];
    assert!(matches!(
        project_parse_analysis(&legacy_three, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));
    assert!(matches!(
        project_parse_analysis_occurrences(&legacy_three, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));

    // An unannotated `application: None` piece must NOT steal a later `Some(_)` piece.
    let mut mixed_none_some = circ_base.clone();
    mixed_none_some.morph_occurrences = vec![
        piece(0, circ_occ, None),
        piece(1, root_occ, Some(0)),
        piece(2, circ_occ, Some(1)),
    ];
    assert!(matches!(
        project_parse_analysis(&mixed_none_some, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));
    assert!(matches!(
        project_parse_analysis_occurrences(&mixed_none_some, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));

    // A trailing subsumed fragment sharing `Some(app)` must never become `CIRC_R`.
    let mut trailing_subsumed = circ_base.clone();
    let mut sub_piece = piece(4, circ_occ, Some(1));
    sub_piece.subsumed = Some(true);
    trailing_subsumed.morph_occurrences = vec![
        piece(0, circ_occ, Some(1)),
        piece(1, root_occ, Some(0)),
        piece(2, circ_occ, Some(1)),
        sub_piece,
    ];
    assert!(matches!(
        project_parse_analysis_occurrences(&trailing_subsumed, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));

    // Genuine missing second half still fails with MissingCircumfixOccurrence.
    let mut missing = circ_base.clone();
    missing.morph_occurrences = vec![piece(0, circ_occ, Some(1)), piece(1, root_occ, Some(0))];
    assert!(matches!(
        project_parse_analysis(&missing, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));
    assert!(matches!(
        project_parse_analysis_occurrences(&missing, &g),
        Err(ParseProjectionError::MissingCircumfixOccurrence {
            allomorph,
            occurrence: 1,
        }) if allomorph == circ_occ.allomorph_id
    ));
}
