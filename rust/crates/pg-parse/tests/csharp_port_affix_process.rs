//! Ports `AffixProcessRuleTests` (`SIL.Machine.Morphology.HermitCrab.Tests`) bucket-B/C rows not already covered by `pg-rules/tests/validity_gate.rs`/`redup_and_free_fluctuation_gate.rs`; each test below notes its own scope reduction from the full C# body.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;
use csharp_port_common::{assert_empty, assert_morphs_eq, build_grammar, lex_entry_id, mrule_id};
use pg_featstruct::{FeatureStruct, FeatureStructBuilder, FeatureValue, SymbolBits};
use pg_grammar_model::model::{Grammar, MorphRuleDef};
use pg_parse::identity::AnalysisIdentity;
use pg_parse::{GenMorpheme, Morpher, ParseOptions};
use pg_rules::stratum::{AnalyzerConfig, WordBudget};
use pg_rules::trace::{TraceHandle, TraceSource, TraceType, TreeTraceSink};
use pg_rules::word::MorphRecord;
use pg_rules::Word;

/// Projects every surviving analysis in `outcome` to its `AnalysisIdentity` and returns the sorted multiset (duplicates kept) -- unlike `assert_morphs_eq`'s gloss-string `BTreeSet`, two analyses with the same gloss join but different identities (or the same identity twice) stay distinguishable here.
fn identity_multiset(g: &Grammar, outcome: &pg_parse::ParseOutcome) -> Vec<AnalysisIdentity> {
    let mut ids: Vec<AnalysisIdentity> = outcome
        .structured
        .iter()
        .map(|a| AnalysisIdentity::project(a, g).expect("stable identity"))
        .collect();
    ids.sort();
    ids
}

fn copy_rule_grammar() -> Grammar {
    let rule = r#"
      <MorphologicalRule id="mrRed"><Name>full_copy</Name><MorphemeId>RED</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    build_grammar("", "", rule, "mrRed", "")
}

/// The analysis of `input` through `stratum` with no filter, no cache and the default final-template policy.
fn analyze_stratum(
    g: &pg_grammar_model::model::Grammar,
    stratum: pg_grammar_model::model::StratumId,
    input: pg_rules::Word,
    cfg: &pg_rules::stratum::AnalyzerConfig,
    budget: &pg_rules::stratum::WordBudget,
) -> pg_rules::stratum::StratumAnalysis {
    pg_rules::stratum::analyze_last_stratum(
        g,
        stratum,
        input,
        cfg,
        None,
        None,
        None,
        budget,
        &pg_rules::shared_values::SharedValues::default(),
        None,
        pg_rules::stratum::FinalTemplateAnalysisPolicy::default(),
        None,
        &pg_rules::trace::NoopSink,
        pg_rules::trace::TraceHandle::DUMMY,
        None,
    )
    .into_analysis()
}

fn analyze_copy_shape(
    g: &Grammar,
    shape: pg_shape::Shape,
    prune_disagreeing_copies: bool,
) -> Vec<Word> {
    let stratum = pg_grammar_model::model::StratumId(0);
    let config = AnalyzerConfig {
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    analyze_stratum(
        g,
        stratum,
        Word::new(shape, stratum),
        &config,
        &WordBudget::new(usize::MAX),
    )
    .words
    .into_iter()
    .filter(|word| !word.trail.is_empty())
    .collect()
}

fn copy_rule_analysis_outputs(input: &str, prune_disagreeing_copies: bool) -> Vec<Word> {
    let g = copy_rule_grammar();
    let shape = pg_rules::shape_feat::segment_with_features(&g, &g.char_tables[0], input)
        .expect("copy-agreement input should segment");
    analyze_copy_shape(&g, shape, prune_disagreeing_copies)
}

/// Ports C# `CopyAgreementPruneTests.FullCopyKeepsOnlyTheSplitWhoseCopiesAgree`.
#[test]
fn full_copy_keeps_only_the_split_whose_copies_agree() {
    let outputs_off = copy_rule_analysis_outputs("papa", false);
    let outputs_on = copy_rule_analysis_outputs("papa", true);
    assert_eq!(outputs_off.len(), 3);
    assert_eq!(outputs_on.len(), 1);
    assert_eq!(outputs_on[0].shape.len() - 2, 2);
}

/// Ports C# `CopyAgreementPruneTests.DisagreeingCopiesAreRemovedOnlyWhenPruning`.
#[test]
fn disagreeing_copies_are_removed_only_when_pruning() {
    let outputs_off = copy_rule_analysis_outputs("pa", false);
    let outputs_on = copy_rule_analysis_outputs("pa", true);
    assert_eq!(outputs_off.len(), 1);
    assert_eq!(outputs_on.len(), 0);
}

/// Unifiable copies survive even when their character definitions differ.
#[test]
fn unifiable_distinct_segments_survive_copy_agreement_pruning() {
    let g = copy_rule_grammar();
    let table = &g.char_tables[0];
    let pair = table
        .iter()
        .filter(|(_, cd)| cd.kind() == pg_grammar_model::chardef::CharDefKind::Segment)
        .flat_map(|(_, left)| {
            table
                .iter()
                .filter(|(_, right)| {
                    right.kind() == pg_grammar_model::chardef::CharDefKind::Segment
                })
                .filter(move |(_, right)| {
                    left.feature_lanes() != right.feature_lanes()
                        && pg_featstruct::flat_unifiable(
                            left.feature_lanes(),
                            right.feature_lanes(),
                        )
                })
                .map(move |(_, right)| {
                    (
                        left.representations()[0].clone(),
                        right.representations()[0].clone(),
                    )
                })
        })
        .next()
        .expect("shared character table contains distinct unifiable segments");
    let input = format!("{}{}", pair.0, pair.1);
    let shape = pg_rules::shape_feat::segment_with_features(&g, table, &input)
        .expect("unifiable segment pair should segment");
    assert_eq!(analyze_copy_shape(&g, shape.clone(), false).len(), 1);
    assert_eq!(analyze_copy_shape(&g, shape, true).len(), 1);
}

/// A copy with an optional node, including a leading one at the word start, is aligned (an optional node may be passed over or stand for a node of the other copy): only the aligned split `p?a|pa` stays, while `p?|apa` and the other empty-copy split are refused (divergence 049, #1588).
#[test]
fn optional_left_prefix_keeps_the_aligned_split() {
    let g = copy_rule_grammar();
    let shape = pg_rules::shape_feat::segment_with_features(&g, &g.char_tables[0], "papa")
        .expect("copy-agreement input should segment");
    let mut optional = pg_shape::ShapeBuilder::from_shape(&shape);
    let index = 1; // first shape node after the left anchor
    let char_def = shape.char_def(index);
    let lanes = shape.node_lanes(index).to_vec();
    optional.delete(index);
    optional.insert(
        index,
        pg_shape::NodeKind::Segment,
        char_def,
        pg_shape::NodeFlags(pg_shape::NodeFlags::OPTIONAL),
        &lanes,
    );
    let shape = optional.freeze();

    let outputs_off = analyze_copy_shape(&g, shape.clone(), false);
    let outputs_on = analyze_copy_shape(&g, shape, true);
    assert_eq!(outputs_off.len(), 3);
    assert_eq!(
        outputs_on.len(),
        1,
        "only the aligned split p?a|pa survives"
    );
}

/// Asserts `outcome`'s identity multiset equals `expected`, order-insensitive but duplicate-sensitive.
#[track_caller]
fn assert_identity_multiset_eq(
    g: &Grammar,
    outcome: &pg_parse::ParseOutcome,
    expected: &[AnalysisIdentity],
    msg: &str,
) {
    let got = identity_multiset(g, outcome);
    let mut want: Vec<AnalysisIdentity> = expected.to_vec();
    want.sort();
    assert_eq!(got, want, "{msg} (got {got:?}, want {want:?})");
}

/// `{pos: symbol}` for the given POS xml id -- the syntactic FS a bare category symbol produces, built the same way `pg_grammar::load`'s `intern_syn_fs` would.
fn pos_fs(g: &Grammar, xml_id: &str) -> FeatureStruct {
    let idx = g
        .syn_features
        .symbol_index(g.syn_features.pos, xml_id)
        .unwrap();
    let mut b = FeatureStructBuilder::new();
    b.add(
        g.syn_features.pos,
        FeatureValue::Symbolic(SymbolBits::single(idx)),
    );
    b.build()
}

/// Builds a bare root `Word` for the lexical entry whose `<MorphemeId>` text is `gloss`, driving `pg_rules::morph::synthesize` directly without the full `Morpher` pipeline.
fn root_word(g: &pg_grammar_model::model::Grammar, gloss: &str) -> Word {
    let (entry_idx, entry) = g
        .entries
        .iter()
        .enumerate()
        .find(|(_, e)| g.morphemes[e.morpheme.0 as usize].morph_id.as_deref() == Some(gloss))
        .unwrap_or_else(|| panic!("no entry with MorphemeId {gloss:?}"));
    let allo = &entry.allomorphs[0];
    let shape =
        pg_grammar_model::segment::segment(&g.char_tables[0], &allo.shape.text).expect("segments");
    let mut w = Word::new(shape, pg_grammar_model::model::StratumId(0));
    w.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
    w.root_allomorph = Some(allo.id);
    w.morphs = vec![MorphRecord::new(allo.id, entry.morpheme, 0)];
    let _ = entry_idx;
    w
}

/// Ports `AffixProcessRuleTests.MorphosyntacticRules` (cs:12-98), the 4 non-`LexFamily` reconfigurations of `s_suffix` applied to root "32" ("sag"), asserting on the output word's `syn_fs`.
#[test]
fn morphosyntactic_rules() {
    let mrule_xml = |gloss: &str, required: &str, output: &str| {
        format!(
            r#"<MorphologicalRule id="mrS" {required} {output}><Name>s_suffix</Name><MorphemeId>{gloss}</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="subS">
              <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
        )
    };

    // (1) required=V, output=N -> output category N.
    let g1 = build_grammar(
        "",
        "",
        &mrule_xml(
            "NMLZ",
            r#"requiredPartsOfSpeech="posV""#,
            r#"outputPartOfSpeech="posN""#,
        ),
        "mrS",
        "",
    );
    let stem1 = root_word(&g1, "32");
    let MorphRuleDef::AffixProcess(_) = &g1.mrules[0] else {
        panic!()
    };
    let out1 = pg_rules::morph::synthesize(&g1, &stem1, &g1.mrules[0]);
    assert_eq!(out1.len(), 1);
    assert_eq!(
        out1[0].syn_fs,
        pos_fs(&g1, "posN"),
        "required=V/output=N: output category must be N"
    );

    // (2) required=V, output=<empty> -> output category stays V (unchanged).
    let g2 = build_grammar(
        "",
        "",
        &mrule_xml("3.SG", r#"requiredPartsOfSpeech="posV""#, ""),
        "mrS",
        "",
    );
    let stem2 = root_word(&g2, "32");
    let out2 = pg_rules::morph::synthesize(&g2, &stem2, &g2.mrules[0]);
    assert_eq!(out2.len(), 1);
    assert_eq!(
        out2[0].syn_fs,
        pos_fs(&g2, "posV"),
        "required=V/output=<empty>: output category stays V"
    );

    // (3) required=<empty>, output=N -> output category N (root's own V is not required).
    let g3 = build_grammar(
        "",
        "",
        &mrule_xml("NMLZ", "", r#"outputPartOfSpeech="posN""#),
        "mrS",
        "",
    );
    let stem3 = root_word(&g3, "32");
    let out3 = pg_rules::morph::synthesize(&g3, &stem3, &g3.mrules[0]);
    assert_eq!(out3.len(), 1);
    assert_eq!(out3[0].syn_fs, pos_fs(&g3, "posN"));

    // (4) required=<empty>, output=<empty> -> unrestricted rule, category stays V.
    let g4 = build_grammar("", "", &mrule_xml("3.SG", "", ""), "mrS", "");
    let stem4 = root_word(&g4, "32");
    let out4 = pg_rules::morph::synthesize(&g4, &stem4, &g4.mrules[0]);
    assert_eq!(out4.len(), 1);
    assert_eq!(out4[0].syn_fs, pos_fs(&g4, "posV"));
}

/// Ports `AffixProcessRuleTests.PercolationRules` (cs:100-270), the first 2 of 7 reconfigurations: `rule1` requires/outputs `pers=2` against 5 `Perc*` roots varying `pers`, and only overlapping roots produce output.
#[test]
fn percolation_rules() {
    let mrule_xml = |required_pers: &str| -> String {
        format!(
            r#"<MorphologicalRule id="mrR" requiredPartsOfSpeech="posV"><Name>rule1</Name><MorphemeId>3SG</MorphemeId>
            <RequiredHeadFeatures><FeatureValue feature="featPers" symbolValues="{required_pers}" /></RequiredHeadFeatures>
            <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="{required_pers}" /></OutputHeadFeatures>
            <MorphologicalSubrules><MorphologicalSubrule id="subR">
              <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
        )
    };

    // Reconfiguration 1 (required/output pers=2): only Perc0 (unspecified, unifies with anything) and Perc3 (pers in {2,3}) overlap.
    let g1 = build_grammar("", "", &mrule_xml("symP2"), "mrR", "");
    let mut surviving: Vec<&str> = Vec::new();
    for gloss in ["Perc0", "Perc1", "Perc2", "Perc3", "Perc4"] {
        let stem = root_word(&g1, gloss);
        if !pg_rules::morph::synthesize(&g1, &stem, &g1.mrules[0]).is_empty() {
            surviving.push(gloss);
        }
    }
    assert_eq!(
        surviving,
        vec!["Perc0", "Perc3"],
        "reconfig 1 (pers=2): only Perc0/Perc3 survive"
    );

    // Reconfiguration 2 (required pers in {2,3}, disjunctive): Perc0/Perc2/Perc3/Perc4 overlap; Perc1 (pers=1 only) does not.
    let g2 = build_grammar("", "", &mrule_xml("symP2 symP3"), "mrR", "");
    let mut surviving2: Vec<&str> = Vec::new();
    for gloss in ["Perc0", "Perc1", "Perc2", "Perc3", "Perc4"] {
        let stem = root_word(&g2, gloss);
        if !pg_rules::morph::synthesize(&g2, &stem, &g2.mrules[0]).is_empty() {
            surviving2.push(gloss);
        }
    }
    assert_eq!(
        surviving2,
        vec!["Perc0", "Perc2", "Perc3", "Perc4"],
        "reconfig 2 (pers in {{2,3}}): Perc0/Perc2/Perc3/Perc4 survive, Perc1 does not"
    );
}

/// Ports `AffixProcessRuleTests.SuffixRules` (cs:272-467): phonologically-disjunctive suffix-allomorph selection for `s_suffix`/`ed_suffix`, plus its 5 `GenerateWords` round-trip assertions.
#[test]
fn suffix_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>s_suffix</Name><MorphemeId>3SG</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="symP3" /></OutputHeadFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subS1">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence><SimpleContext naturalClass="ncStrident" /></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>ɯz</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subS2">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence><SimpleContext naturalClass="ncVlCons" /></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subS3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>PAST</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featTense" symbolValues="symPast" /></OutputHeadFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subEd1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="2"><SimpleContext naturalClass="ncAlvStop" /></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><CopyFromInput index="2" /><InsertSegments><PhoneticShape>+ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subEd2">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence><SimpleContext naturalClass="ncVlCons" /></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+t</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subEd3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><InsertSimpleContext><SimpleContext naturalClass="ncDLike" /></InsertSimpleContext></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let prules = r#"
      <PhonologicalRule id="pr1"><Name>rule1</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncTSeg" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncUnasp" /></PhoneticSequence></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncC" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar(prules, "pr1", mrules, "mrS mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("sagz"), &["32 3SG"]);
    assert_morphs_eq(&m.parse_word("sagd"), &["32 PAST"]);
    assert_morphs_eq(&m.parse_word("sasɯz"), &["33 3SG"]);
    assert_morphs_eq(&m.parse_word("sast"), &["33 PAST"]);
    assert_morphs_eq(&m.parse_word("sazd"), &["34 PAST"]);
    assert_empty(&m.parse_word("sagɯs"));
    assert_empty(&m.parse_word("sags"));
    assert_empty(&m.parse_word("sasz"));
    assert_empty(&m.parse_word("sass"));
    assert_empty(&m.parse_word("satɯs"));
    assert_empty(&m.parse_word("satz"));

    // The 5 `GenerateWords` round-trip assertions (cs:418-437): direct-API synthesis must reproduce the surface forms the `ParseWord` assertions above already established.
    let s_suffix = mrule_id(&g, "3SG");
    let ed_suffix = mrule_id(&g, "PAST");
    assert_eq!(
        m.generate_words(
            lex_entry_id(&g, "32"),
            &[GenMorpheme::Rule(s_suffix)],
            FeatureStruct::EMPTY
        ),
        vec!["sagz".to_string()]
    );
    assert_eq!(
        m.generate_words(
            lex_entry_id(&g, "32"),
            &[GenMorpheme::Rule(ed_suffix)],
            FeatureStruct::EMPTY
        ),
        vec!["sagd".to_string()]
    );
    assert_eq!(
        m.generate_words(
            lex_entry_id(&g, "33"),
            &[GenMorpheme::Rule(s_suffix)],
            FeatureStruct::EMPTY
        ),
        vec!["sasɯz".to_string()]
    );
    assert_eq!(
        m.generate_words(
            lex_entry_id(&g, "33"),
            &[GenMorpheme::Rule(ed_suffix)],
            FeatureStruct::EMPTY
        ),
        vec!["sast".to_string()]
    );
    assert_eq!(
        m.generate_words(
            lex_entry_id(&g, "34"),
            &[GenMorpheme::Rule(ed_suffix)],
            FeatureStruct::EMPTY
        ),
        vec!["sazd".to_string()]
    );
}

const RECORDED_ALLOMORPH_RULES: &str = r#"
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>s_suffix</Name><MorphemeId>3SG</MorphemeId>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subS1">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
            <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subS2">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
            <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subS3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
            <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>PAST</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subEd">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;

/// Machine #560: confirmation need not try allomorphs after the one analysis unapplied.
#[test]
fn synthesis_stops_after_the_analysis_allomorph() {
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        RECORDED_ALLOMORPH_RULES,
        "mrS mrEd",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    let sink = TreeTraceSink::new();
    let outcome = m
        .parse_word_run(
            "sagsɯd",
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert_morphs_eq(&outcome, &["32 3SG PAST"]);
    fn collect(
        sink: &TreeTraceSink,
        h: TraceHandle,
        rule: pg_grammar_model::model::MRuleId,
        indices: &mut Vec<i32>,
    ) {
        let node = sink.node(h);
        if node.type_ == TraceType::MorphologicalRuleSynthesis
            && node.source == TraceSource::MorphRule(rule)
        {
            if let Some(i) = node.subrule_index.filter(|i| *i >= 0) {
                indices.push(i);
            }
        }
        for child in node.children {
            collect(sink, child, rule, indices);
        }
    }
    let mut indices = Vec::new();
    collect(
        &sink,
        sink.root().unwrap(),
        mrule_id(&g, "3SG"),
        &mut indices,
    );
    assert!(
        indices.contains(&0),
        "the recorded allomorph must be reached: {indices:?}"
    );
    assert!(
        indices.iter().all(|&i| i == 0),
        "later allomorphs must not be tried: {indices:?}"
    );
}

/// Machine #548: earlier matches are checked for blocking but cannot themselves be output.
#[test]
fn earlier_allomorph_is_checked_but_not_emitted() {
    use pg_rules::trace::FailureReason;
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        RECORDED_ALLOMORPH_RULES,
        "mrS mrEd",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    let sink = TreeTraceSink::new();
    let outcome = m
        .parse_word_run(
            "sagzɯd",
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert_morphs_eq(&outcome, &["32 3SG PAST"]);
    fn find_rejection(
        sink: &TreeTraceSink,
        h: TraceHandle,
        rule: pg_grammar_model::model::MRuleId,
    ) -> bool {
        let node = sink.node(h);
        (node.type_ == TraceType::MorphologicalRuleSynthesis
            && node.source == TraceSource::MorphRule(rule)
            && node.subrule_index == Some(0)
            && node.failure_reason == Some(FailureReason::AllomorphNotApplicable))
            || node
                .children
                .into_iter()
                .any(|child| find_rejection(sink, child, rule))
    }
    assert!(find_rejection(
        &sink,
        sink.root().unwrap(),
        mrule_id(&g, "3SG")
    ));
}

/// An earlier unconstrained match still prevents a recorded later allomorph from applying.
#[test]
fn earlier_unconstrained_allomorph_blocks_the_recorded_allomorph() {
    let env = "<RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass=\"ncV\" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>";
    let rules = RECORDED_ALLOMORPH_RULES.replacen(env, "", 1);
    let g = std::sync::Arc::new(build_grammar("", "", &rules, "mrS mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_empty(&m.parse_word("sagzɯd"));
    assert_morphs_eq(&m.parse_word("sagsɯd"), &["32 3SG PAST"]);
}

/// Ports `AffixProcessRuleTests.PrefixRules` (cs:469-692): the phonologically-disjunctive prefix-allomorph scenario for `s_prefix`/`ed_prefix`, plus an aspiration-neutralization rule.
#[test]
fn prefix_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>s_prefix</Name><MorphemeId>3SG</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="symP3" /></OutputHeadFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subS1">
            <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncStrident" /><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>zi</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subS2">
            <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncVlCons" /><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subS3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_prefix</Name><MorphemeId>PAST</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featTense" symbolValues="symPast" /></OutputHeadFeatures>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subEd1">
            <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncAlvStop2" /><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subEd2">
            <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncVlCons" /><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>t+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subEd3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>d+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let prules = r#"
      <PhonologicalRule id="pr_asp"><Name>aspiration</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncVlStop" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncUnasp" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar(prules, "pr_asp", mrules, "mrS mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("zisag"), &["3SG 32"]);
    assert_morphs_eq(&m.parse_word("stag"), &["3SG 47"]);
    assert_morphs_eq(&m.parse_word("zabba"), &["3SG 39", "3SG 40"]);
    assert_morphs_eq(&m.parse_word("ditag"), &["PAST 47"]);
    assert_morphs_eq(&m.parse_word("tpag"), &["PAST 48"]);
    assert_morphs_eq(&m.parse_word("dabba"), &["PAST 39", "PAST 40"]);
    assert_empty(&m.parse_word("zitag"));
    assert_empty(&m.parse_word("sabba"));
    assert_empty(&m.parse_word("ztag"));
    assert_empty(&m.parse_word("disag"));
    assert_empty(&m.parse_word("tabba"));
    assert_empty(&m.parse_word("dtag"));
}

/// Ports `AffixProcessRuleTests.SimulfixRules` (cs:856-965): `ModifyFromInput` combined with `Optional`/`Range` quantifiers on the targeted part.
/// See `docs/research/csharp-port-affix-process-divergences.md` for the char_def rendering bug this exercised and its fix.
#[test]
fn simulfix_rules() {
    // (1) suffix simulfix: copy(any+) + modify(bilabial-nasal-voiceless -> voiced). "pib" -> "41 SIMUL".
    let mrules1 = r#"
      <MorphologicalRule id="mrSim" requiredPartsOfSpeech="posV"><Name>simulfix</Name><MorphemeId>SIMUL</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="symP3" /></OutputHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncPLike" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><ModifyFromInput index="2"><SimpleContext naturalClass="ncVoiced" /></ModifyFromInput></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g1 = std::sync::Arc::new(build_grammar("", "", mrules1, "mrSim", ""));
    let m1 = Morpher::new(g1.clone(), usize::MAX);
    assert_morphs_eq(&m1.parse_word("pib"), &["41 SIMUL"]);

    // (2) prefix simulfix: modify(2) + copy(any+). "bip" -> "SIMUL 41".
    let mrules2 = r#"
      <MorphologicalRule id="mrSim" requiredPartsOfSpeech="posV"><Name>simulfix</Name><MorphemeId>SIMUL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncPLike" /></PhoneticSequence>
            <PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><ModifyFromInput index="1"><SimpleContext naturalClass="ncVoiced" /></ModifyFromInput><CopyFromInput index="2" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g2 = std::sync::Arc::new(build_grammar("", "", mrules2, "mrSim", ""));
    let m2 = Morpher::new(g2.clone(), usize::MAX);
    assert_morphs_eq(&m2.parse_word("bip"), &["SIMUL 41"]);

    // (3) optional leading consonant + modify a vowel to nonround. "bɯpu" -> "46 SIMUL".
    let mrules3 = r#"
      <MorphologicalRule id="mrSim" requiredPartsOfSpeech="posN"><Name>simulfix</Name><MorphemeId>SIMUL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="0" max="1"><SimpleContext naturalClass="ncC" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
            <PhoneticSequence id="3"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><ModifyFromInput index="2"><SimpleContext naturalClass="ncNonround" /></ModifyFromInput><CopyFromInput index="3" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g3 = std::sync::Arc::new(build_grammar("", "", mrules3, "mrSim", ""));
    let m3 = Morpher::new(g3.clone(), usize::MAX);
    assert_morphs_eq(&m3.parse_word("bɯpu"), &["46 SIMUL"]);

    // (4) same, but the vowel part is a Range(1,2) quantifier. "sɯɯpu" -> "50 SIMUL".
    let mrules4 = r#"
      <MorphologicalRule id="mrSim" requiredPartsOfSpeech="posN"><Name>simulfix</Name><MorphemeId>SIMUL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="0" max="1"><SimpleContext naturalClass="ncC" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="2"><SimpleContext naturalClass="ncV" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="3"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><ModifyFromInput index="2"><SimpleContext naturalClass="ncNonround" /></ModifyFromInput><CopyFromInput index="3" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g4 = std::sync::Arc::new(build_grammar("", "", mrules4, "mrSim", ""));
    let m4 = Morpher::new(g4.clone(), usize::MAX);
    assert_morphs_eq(&m4.parse_word("sɯɯpu"), &["50 SIMUL"]);
}

/// `simulfix_rules`'s underlying voicing mechanism, asserted at the lane level only, matching `morph_gate.rs::simulfix_synthesis_voices_target_segment`'s own assertion style.
#[test]
fn simulfix_rules_lane_level_modification_still_works() {
    let mrules1 = r#"
      <MorphologicalRule id="mrSim" requiredPartsOfSpeech="posV"><Name>simulfix</Name><MorphemeId>SIMUL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncPLike" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><ModifyFromInput index="2"><SimpleContext naturalClass="ncVoiced" /></ModifyFromInput></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g1 = build_grammar("", "", mrules1, "mrSim", "");
    let stem = root_word(&g1, "41"); // "pip"
    let out = pg_rules::morph::synthesize(&g1, &stem, &g1.mrules[0]);
    assert_eq!(out.len(), 1, "one synthesis output");
    let voi = g1.phon_features.flat_index("fVd").expect("fVd declared");
    let vp = g1.phon_features.symbol_index(voi, "fVd_p").unwrap();
    let voiced_bits = 1u64 << vp;
    // 5 nodes total (2 boundaries + 3 interior: p,i,p); interior index 3 is the modified final "p".
    assert_eq!(
        out[0].shape.node_lanes(3)[voi.0 as usize],
        voiced_bits,
        "target segment's voi lane is voiced"
    );
}

/// Ports `AffixProcessRuleTests.ReduplicationRules` (cs:967-1156), the first 2 of 6 reconfigurations: basic CV-reduplication, then its interaction with an intervening voicing rule.
#[test]
fn reduplication_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrRed" requiredPartsOfSpeech="posV"><Name>redup</Name><MorphemeId>RED</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="symP3" /></OutputHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncC" /><SimpleContext naturalClass="ncV" /></PhoneticSequence>
            <PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><CopyFromInput index="1" /><CopyFromInput index="2" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g1 = std::sync::Arc::new(build_grammar("", "", mrules, "mrRed", ""));
    for prune in [false, true] {
        let m1 = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: prune,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g1.clone());
        assert_morphs_eq(&m1.parse_word("sasag"), &["RED 32"]);
    }

    let prules = r#"
      <PhonologicalRule id="pr_voi"><Name>voicing</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncSSeg" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncVoiced" /></PhoneticSequence></PhoneticOutput>
            <Environment>
              <LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
              <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
            </Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    "#;
    let g2 = std::sync::Arc::new(build_grammar(prules, "pr_voi", mrules, "mrRed", ""));
    for prune in [false, true] {
        let m2 = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: prune,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g2.clone());
        assert_morphs_eq(&m2.parse_word("sazag"), &["RED 32"]);
    }
}

/// Ports `AffixProcessRuleTests.BoundaryRules` (cs:1475-1527): an affix-process `Lhs` explicitly matching a boundary marker (`+`) followed by a consonant then a vowel.
#[test]
fn boundary_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>s_suffix</Name><MorphemeId>3SG</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="symP3" /></OutputHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><BoundaryMarker boundary="cBnd" /><SimpleContext naturalClass="ncC" /><SimpleContext naturalClass="ncV" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><CopyFromInput index="2" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrS", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("abbas"), &["39 3SG"]);
}

/// Ports `AffixProcessRuleTests.WordSynthesisWithBoundaryAtBeginning` (cs:1530-1597): a `ht_suffix` inserting a boundary at the very start of the inserted material, asserting the synthesized word's first shape node is a boundary.
#[test]
fn word_synthesis_with_boundary_at_beginning() {
    let mrules = r#"
      <MorphologicalRule id="mrHt" requiredPartsOfSpeech="posV"><Name>ht_suffix</Name><MorphemeId>prefix</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="3"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
            <PhoneticSequence id="4"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <CopyFromInput index="1" /><InsertSegments><PhoneticShape>+pa</PhoneticShape></InsertSegments>
            <CopyFromInput index="2" /><InsertSegments><PhoneticShape>t</PhoneticShape></InsertSegments>
            <CopyFromInput index="3" /><CopyFromInput index="4" />
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>PST</MorphemeId>
        <OutputHeadFeatures><FeatureValue feature="featTense" symbolValues="symPast" /></OutputHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="sub2">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrHt mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    let out = m.parse_word("pastagɯd");
    assert_morphs_eq(&out, &["prefix 32 PST"]);
    assert_eq!(out.structured.len(), 1);
}

/// Ports `AffixProcessRuleTests.PartialRule` (cs:1600-1741): `IsPartial` rules interacting with two optional-slot templates (verb/noun).
#[test]
fn partial_rule() {
    let mrules = r#"
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>TEMP_VERB</MorphemeId>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="subEd1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="2"><SimpleContext naturalClass="ncAlvStop" /></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><CopyFromInput index="2" /><InsertSegments><PhoneticShape>ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subEd2">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence><SimpleContext naturalClass="ncVlCons" /></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>t</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="subEd3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV" partial="true"><Name>s_suffix</Name><MorphemeId>PART_VERB</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subS">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrNom" requiredPartsOfSpeech="posV" outputPartOfSpeech="posN"><Name>nominalizer</Name><MorphemeId>DERIV</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subNom">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>v</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrU" requiredPartsOfSpeech="posN" partial="true"><Name>u_suffix</Name><MorphemeId>PART_NOUN</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subU">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrP" requiredPartsOfSpeech="posN"><Name>p_suffix</Name><MorphemeId>TEMP_NOUN</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subP">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>p</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let templates_final = r#"
      <AffixTemplate requiredPartsOfSpeech="posV"><Name>verb</Name><Slot morphologicalRules="mrEd" optional="true"><Name>Sl1</Name></Slot></AffixTemplate>
      <AffixTemplate requiredPartsOfSpeech="posN"><Name>noun</Name><Slot morphologicalRules="mrP" optional="true"><Name>Sl2</Name></Slot></AffixTemplate>
    "#;
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        mrules,
        "mrS mrNom mrU",
        templates_final,
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("sagd"), &["32 TEMP_VERB"]);
    assert_morphs_eq(&m.parse_word("sagds"), &["32 TEMP_VERB PART_VERB"]);
    assert_morphs_eq(&m.parse_word("sagst"), &["32 PART_VERB TEMP_VERB"]);
    assert_morphs_eq(&m.parse_word("sags"), &["32 PART_VERB"]);
    assert_morphs_eq(&m.parse_word("sagsv"), &["32 PART_VERB DERIV"]);
    assert_morphs_eq(&m.parse_word("sagstv"), &["32 PART_VERB TEMP_VERB DERIV"]);
    assert_empty(&m.parse_word("sagdst"));
    assert_morphs_eq(&m.parse_word("sagvu"), &["32 DERIV PART_NOUN"]);
    assert_morphs_eq(&m.parse_word("sagvup"), &["32 DERIV PART_NOUN TEMP_NOUN"]);

    // The explicit policy bypasses the default path's inner partial-rule rescue.
    let enforced = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_always_enforce_final_templates(Some(true))
        .build(g.clone());
    assert_empty(&enforced.parse_word("sagds"));

    // Identity multisets pin the actual difference: enforced suppresses both final-slot rescues (sagds, sagstv) but agrees with default where no rescue is ever reached (sagst, sags).
    let sagds_identity = vec![AnalysisIdentity {
        morphemes: vec![
            Some("e32".to_string()),
            Some("mrEd".to_string()),
            Some("mrS".to_string()),
        ],
        root_index: 0,
        category: Some("posV".to_string()),
    }];
    let sagst_identity = vec![AnalysisIdentity {
        morphemes: vec![
            Some("e32".to_string()),
            Some("mrS".to_string()),
            Some("mrEd".to_string()),
        ],
        root_index: 0,
        category: Some("posV".to_string()),
    }];
    let sags_identity = vec![AnalysisIdentity {
        morphemes: vec![Some("e32".to_string()), Some("mrS".to_string())],
        root_index: 0,
        category: Some("posV".to_string()),
    }];
    let sagstv_identity = vec![AnalysisIdentity {
        morphemes: vec![
            Some("e32".to_string()),
            Some("mrS".to_string()),
            Some("mrEd".to_string()),
            Some("mrNom".to_string()),
        ],
        root_index: 0,
        category: Some("posN".to_string()),
    }];
    assert_identity_multiset_eq(
        &g,
        &m.parse_word("sagds"),
        &sagds_identity,
        "default sagds identity",
    );
    assert_identity_multiset_eq(
        &g,
        &enforced.parse_word("sagds"),
        &[],
        "enforced sagds identity",
    );
    assert_identity_multiset_eq(
        &g,
        &m.parse_word("sagst"),
        &sagst_identity,
        "default sagst identity",
    );
    assert_identity_multiset_eq(
        &g,
        &enforced.parse_word("sagst"),
        &sagst_identity,
        "enforced sagst identity (the final slot is already filled, so no rescue is needed)",
    );
    assert_identity_multiset_eq(
        &g,
        &m.parse_word("sags"),
        &sags_identity,
        "default sags identity",
    );
    assert_identity_multiset_eq(
        &g,
        &enforced.parse_word("sags"),
        &sags_identity,
        "enforced sags identity (the optional slot is left empty, so no rescue is needed)",
    );
    assert_identity_multiset_eq(
        &g,
        &m.parse_word("sagstv"),
        &sagstv_identity,
        "default sagstv identity",
    );
    assert_identity_multiset_eq(
        &g,
        &enforced.parse_word("sagstv"),
        &[],
        "enforced sagstv identity (same inner rescue dependency as sagds)",
    );

    // The same policy carried by the grammar (FieldWorks `<HC><MakePartialsFinal>`), with no builder call.
    assert!(!g.always_enforce_final_templates, "HC XML cannot carry it");
    let mut project_enforced = build_grammar("", "", mrules, "mrS mrNom mrU", templates_final);
    project_enforced.always_enforce_final_templates = true;
    let project_enforced = std::sync::Arc::new(project_enforced);
    let from_grammar = Morpher::new(project_enforced.clone(), usize::MAX);
    for (word, expected, what) in [
        ("sagds", &[][..], "grammar-enforced sagds"),
        ("sagstv", &[][..], "grammar-enforced sagstv"),
        ("sags", &sags_identity[..], "grammar-enforced sags"),
    ] {
        assert_identity_multiset_eq(
            &project_enforced,
            &from_grammar.parse_word(word),
            expected,
            what,
        );
    }
    let flag_off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_always_enforce_final_templates(Some(false))
        .build(project_enforced.clone());
    assert_identity_multiset_eq(
        &project_enforced,
        &flag_off.parse_word("sagds"),
        &sagds_identity,
        "an explicit false overrides the grammar",
    );

    // Rule-level partial markers protect rescue paths; lexical-entry partial markers do not, proven below by identity multiset rather than emptiness alone.
    let nonpartial_rules = mrules.replace(" partial=\"true\"", "");
    let mut nonpartial = build_grammar("", "", &nonpartial_rules, "mrS mrNom mrU", templates_final);
    for entry in &mut nonpartial.entries {
        entry.partial_reason =
            Some(pg_grammar_model::model::PartialMorphemeReason::StemWithoutCategory);
    }
    let nonpartial = std::sync::Arc::new(nonpartial);
    let nonpartial_morpher = Morpher::new(nonpartial.clone(), usize::MAX);
    let parsed = nonpartial_morpher.parse_word("sagds");
    assert_empty(&parsed);
    assert_identity_multiset_eq(
        &nonpartial,
        &parsed,
        &[],
        "entry-partial sagds must stay empty",
    );
    assert_ne!(
        identity_multiset(&nonpartial, &parsed),
        identity_multiset(&g, &m.parse_word("sagds")),
        "a lexical-entry partial marker must not stand in for the rule-partial rescue that lets the rule-partial grammar's sagds succeed"
    );

    let (with_stats, _, prune_rows) = {
        let stats = nonpartial_morpher.stats_collector();
        let out = nonpartial_morpher
            .parse_word_run(
                "sagds",
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().stats(&stats),
            )
            .0;
        (out, stats.rows(), stats.prune_rows())
    };
    assert_eq!(with_stats.signature(), parsed.signature());
    assert_eq!(
        prune_rows
            .iter()
            .map(|row| row.counters.template_batteries_skipped)
            .sum::<u64>(),
        1,
        "the all-final battery must be rejected before template entry"
    );
    assert_eq!(
        prune_rows
            .iter()
            .map(|row| row.counters.template_entries)
            .sum::<u64>(),
        2,
        "only legal template-first paths enter the battery"
    );
    assert_eq!(
        prune_rows
            .iter()
            .map(|row| row.counters.final_templates_skipped)
            .sum::<u64>(),
        0,
        "the rejected all-final battery must be hoisted before per-template selection"
    );

    let sink = TreeTraceSink::new();
    let traced = nonpartial_morpher
        .parse_word_run(
            "sagds",
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink),
        )
        .0;
    assert_eq!(
        traced.signature(),
        parsed.signature(),
        "tracing must not change the enforced prune result"
    );

    let templates_nonfinal = r#"
      <AffixTemplate requiredPartsOfSpeech="posV" final="false"><Name>verb</Name><Slot morphologicalRules="mrEd" optional="true"><Name>Sl1</Name></Slot></AffixTemplate>
      <AffixTemplate requiredPartsOfSpeech="posN"><Name>noun</Name><Slot morphologicalRules="mrP" optional="true"><Name>Sl2</Name></Slot></AffixTemplate>
    "#;
    let g2 = std::sync::Arc::new(build_grammar(
        "",
        "",
        mrules,
        "mrS mrNom mrU",
        templates_nonfinal,
    ));
    let m2 = Morpher::new(g2.clone(), usize::MAX);
    assert_empty(&m2.parse_word("sagds"));
}

/// Ports `AffixProcessRuleTests.DisjunctiveAllomorphs` (cs:1744-1811): affix allomorph selection by stem phonological context (vowel-final vs consonant-final), combined with a second, environment-gated affix.
#[test]
fn disjunctive_allomorphs() {
    let mrules = r#"
      <MorphologicalRule id="mrEs" requiredPartsOfSpeech="posN"><Name>s_suffix</Name><MorphemeId>PL</MorphemeId>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="sub1">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="sub2">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>ɯs</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrGu" requiredPartsOfSpeech="posN"><Name>gu_suffix</Name><MorphemeId>3SG</MorphemeId>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="sub3">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>gun</PhoneticShape></InsertSegments></MorphologicalOutput>
            <RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>
          </MorphologicalSubrule>
          <MorphologicalSubrule id="sub4">
            <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>gu</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule>
        </MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrEs mrGu", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("pugunɯs"), &["52 3SG PL"]);
    assert_morphs_eq(&m.parse_word("pugus"), &["52 3SG PL"]);
    assert_empty(&m.parse_word("puguɯs"));
    assert_morphs_eq(&m.parse_word("pus"), &["52 PL"]);
    assert_empty(&m.parse_word("puɯs"));
}

/// Ports `AffixProcessRuleTests.SubsumedAffix` (cs:1814-1900): allomorph pattern subsumption ordering (a more specific "vowel-final" `Lhs` vs the general "any+" pattern other rules use).
const SUBSUMED_AFFIX_MRULES: &str = r#"
  <MorphologicalRule id="mrU" requiredPartsOfSpeech="posV"><Name>u_suffix</Name><MorphemeId>3SG</MorphemeId>
    <MorphologicalSubrules><MorphologicalSubrule id="sub1">
      <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
      <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments></MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
  </MorphologicalRule>
  <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>s_suffix</Name><MorphemeId>PAST</MorphemeId>
    <MorphologicalSubrules><MorphologicalSubrule id="sub2">
      <MorphologicalInput>
        <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
        <PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
      </MorphologicalInput>
      <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
  </MorphologicalRule>
  <MorphologicalRule id="mrNom" requiredPartsOfSpeech="posV" outputPartOfSpeech="posN"><Name>nominalizer</Name><MorphemeId>NOM</MorphemeId>
    <MorphologicalSubrules><MorphologicalSubrule id="sub3">
      <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
      <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>v</PhoneticShape></InsertSegments></MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
  </MorphologicalRule>
  <MorphologicalRule id="mrDel" requiredPartsOfSpeech="posV"><Name>delete_vowel_suffix</Name><MorphemeId>PRES</MorphemeId>
    <MorphologicalSubrules><MorphologicalSubrule id="sub4">
      <MorphologicalInput>
        <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
        <PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
      </MorphologicalInput>
      <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
  </MorphologicalRule>
"#;

#[test]
fn subsumed_affix() {
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        SUBSUMED_AFFIX_MRULES,
        "mrU mrS mrNom mrDel",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    // The one single-rule, non-zero-material analysis: live.
    assert_morphs_eq(&m.parse_word("tagu"), &["47 3SG"]);
}

/// Two morph-attribution drops surfaced downstream of `subsumed_affix`'s allomorph selection; see `docs/research/csharp-port-affix-process-divergences.md` for the root cause and fix in `pg_rules::morph::attribute_morphs`.
#[test]
fn subsumed_affix_findings() {
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        SUBSUMED_AFFIX_MRULES,
        "mrU mrS mrNom mrDel",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("tags"), &["47 3SG PAST"]);
    assert_morphs_eq(&m.parse_word("tagsv"), &["47 3SG PAST NOM"]);
    assert_morphs_eq(&m.parse_word("tag"), &["47 3SG PRES", "47"]);
    assert_morphs_eq(&m.parse_word("bubib"), &["42 PRES", "43 PRES"]);
}

/// Ports `AffixProcessRuleTests.ModifyFromInputRules` (cs:1903-1945): `ModifyFromInput` combined with `InsertSegments` in the same `Rhs`, after a captured vowel; exercises the same char_def fix as `simulfix_rules`.
#[test]
fn modify_from_input_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posN"><Name>s_suffix</Name><MorphemeId>PL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="sub1">
          <MorphologicalInput>
            <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <CopyFromInput index="1" /><CopyFromInput index="2" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments>
            <ModifyFromInput index="2"><SimpleContext naturalClass="ncLowRound" /></ModifyFromInput>
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrS", ""));
    for prune in [false, true] {
        let m = pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    prune_disagreeing_copies: prune,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        assert_morphs_eq(&m.parse_word("puso"), &["52 PL"]);
    }
}

/// Ports `AffixProcessRuleTests.InfixRules` (cs:695-853): four Arabic-templatic-style `AffixProcessRule`s discontiguously interleaving the consonantal root "ktb" with vowels, plus a trailing aspiration-neutralization rule.
#[test]
fn infix_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrPerfAct" requiredPartsOfSpeech="posV"><Name>perf_act</Name><MorphemeId>PER.ACT</MorphemeId>
        <RequiredHeadFeatures>
          <FeatureValue feature="featAspect" symbolValues="symPerf" /><FeatureValue feature="featMood" symbolValues="symActive" />
        </RequiredHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="subPerfAct">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="3"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <CopyFromInput index="1" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
            <CopyFromInput index="2" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
            <CopyFromInput index="3" />
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrPerfPass" requiredPartsOfSpeech="posV"><Name>pref_pass</Name><MorphemeId>PER.PSV</MorphemeId>
        <RequiredHeadFeatures>
          <FeatureValue feature="featAspect" symbolValues="symPerf" /><FeatureValue feature="featMood" symbolValues="symPassive" />
        </RequiredHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="subPerfPass">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="3"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <CopyFromInput index="1" /><InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments>
            <CopyFromInput index="2" /><InsertSegments><PhoneticShape>i</PhoneticShape></InsertSegments>
            <CopyFromInput index="3" />
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrImperfAct" requiredPartsOfSpeech="posV"><Name>imperf_act</Name><MorphemeId>IMPF.ACT</MorphemeId>
        <RequiredHeadFeatures>
          <FeatureValue feature="featAspect" symbolValues="symImpf" /><FeatureValue feature="featMood" symbolValues="symActive" />
        </RequiredHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="subImperfAct">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncC" /><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments><CopyFromInput index="1" />
            <InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments><CopyFromInput index="2" />
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrImperfPass" requiredPartsOfSpeech="posV"><Name>imperf_pass</Name><MorphemeId>IMPF.PSV</MorphemeId>
        <RequiredHeadFeatures>
          <FeatureValue feature="featAspect" symbolValues="symImpf" /><FeatureValue feature="featMood" symbolValues="symPassive" />
        </RequiredHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="subImperfPass">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="3"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments>
            <CopyFromInput index="1" /><CopyFromInput index="2" />
            <InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
            <CopyFromInput index="3" />
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let prules = r#"
      <PhonologicalRule id="pr_asp"><Name>aspiration</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncVlStop" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule><PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncUnasp" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar(
        prules,
        "pr_asp",
        mrules,
        "mrPerfAct mrPerfPass mrImperfAct mrImperfPass",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("katab"), &["49 PER.ACT"]);
    assert_morphs_eq(&m.parse_word("kutib"), &["49 PER.PSV"]);
    assert_morphs_eq(&m.parse_word("aktub"), &["IMPF.ACT 49"]);
    assert_morphs_eq(&m.parse_word("uktab"), &["IMPF.PSV 49"]);
}

/// Ports `AffixProcessRuleTests.CircumfixRules` (cs:1446-1472): an unrestricted `circumfix` rule composes with an unrestricted `s_suffix` on the same stratum.
#[test]
fn circumfix_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrCircum"><Name>circumfix</Name><MorphemeId>OBJ</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subCircum">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index="1" /><InsertSegments><PhoneticShape>od</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrS"><Name>s_suffix</Name><MorphemeId>3SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subS">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrCircum mrS", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("tasagods"), &["OBJ 32 3SG"]);
}

/// Ports `AffixProcessRuleTests.TruncateRules` (cs:1159-1266): 5 reconfigurations of a single `truncate` rule, each dropping (or, in the 5th, ambiguously restoring) part of the matched input rather than copying it.
#[test]
fn truncate_rules() {
    // (1) drop a trailing literal "g": "sa" (root "32"="sag" minus "g") -> "32 3SG".
    let g1 = std::sync::Arc::new(build_grammar(
        "",
        "",
        r#"<MorphologicalRule id="mrT" requiredPartsOfSpeech="posV"><Name>truncate</Name><MorphemeId>3SG</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="2"><SimpleContext naturalClass="ncGSeg" /></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#,
        "mrT",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g1.clone(), usize::MAX).parse_word("sa"),
        &["32 3SG"],
    );

    // (2) drop a leading literal "s": "ag" (root "32"="sag" minus leading "s") -> "32 3SG".
    let g2 = std::sync::Arc::new(build_grammar(
        "",
        "",
        r#"<MorphologicalRule id="mrT" requiredPartsOfSpeech="posV"><Name>truncate</Name><MorphemeId>3SG</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><SimpleContext naturalClass="ncSSeg" /></PhoneticSequence>
              <PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="2" /></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#,
        "mrT",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g2.clone(), usize::MAX).parse_word("ag"),
        &["32 3SG"],
    );

    // (3) drop a leading FRICATIVE (natural class): same "ag" result, now via `ncFric` matching "s" rather than the segment-literal `ncSSeg` above.
    let g3 = std::sync::Arc::new(build_grammar(
        "",
        "",
        r#"<MorphologicalRule id="mrT" requiredPartsOfSpeech="posV"><Name>truncate</Name><MorphemeId>3SG</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><SimpleContext naturalClass="ncFric" /></PhoneticSequence>
              <PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="2" /></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#,
        "mrT",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g3.clone(), usize::MAX).parse_word("ag"),
        &["32 3SG"],
    );

    // (4) drop a trailing VELAR STOP (natural class): "sa" again, now via `ncVelarC` matching "g" rather than the segment-literal `ncGSeg` in (1).
    let g4 = std::sync::Arc::new(build_grammar(
        "",
        "",
        r#"<MorphologicalRule id="mrT" requiredPartsOfSpeech="posV"><Name>truncate</Name><MorphemeId>3SG</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="2"><SimpleContext naturalClass="ncVelarC" /></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#,
        "mrT",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g4.clone(), usize::MAX).parse_word("sa"),
        &["32 3SG"],
    );

    // (5) OPTIONAL leading "s" truncated, "g" always prepended: unapplying "gas"/"gbubibi" tries both restoring and not restoring the "s", and only the reconstruction with a real matching root survives.
    let g5 = std::sync::Arc::new(build_grammar(
        "",
        "",
        r#"<MorphologicalRule id="mrT" requiredPartsOfSpeech="posV"><Name>truncate</Name><MorphemeId>3SG</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="sub1">
            <MorphologicalInput>
              <PhoneticSequence id="1"><OptionalSegmentSequence min="0" max="1"><SimpleContext naturalClass="ncSSeg" /></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>g</PhoneticShape></InsertSegments><CopyFromInput index="2" /></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#,
        "mrT",
        "",
    ));
    let m5 = Morpher::new(g5.clone(), usize::MAX);
    assert_morphs_eq(&m5.parse_word("gas"), &["3SG 33"]);
    assert_morphs_eq(&m5.parse_word("gbubibi"), &["3SG 42"]);
}

/// Ports `AffixProcessRuleTests.NonContiguousRules` (cs:1948-2030): the same `perf_act` infix shape as `infix_rules`, but followed by an iterative `RewriteRule` raising a low vowel to `[i]` after a voiced consonant, discontiguous from the affixation rule's own insertion sites.
#[test]
fn non_contiguous_rules() {
    let mrules = r#"
      <MorphologicalRule id="mrPerfAct" requiredPartsOfSpeech="posV"><Name>perf_act</Name><MorphemeId>PER.ACT</MorphemeId>
        <RequiredHeadFeatures>
          <FeatureValue feature="featAspect" symbolValues="symPerf" /><FeatureValue feature="featMood" symbolValues="symActive" />
        </RequiredHeadFeatures>
        <MorphologicalSubrules><MorphologicalSubrule id="subPerfAct">
          <MorphologicalInput>
            <PhoneticSequence id="1"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
            <PhoneticSequence id="3"><SimpleContext naturalClass="ncC" /></PhoneticSequence>
          </MorphologicalInput>
          <MorphologicalOutput>
            <CopyFromInput index="1" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
            <CopyFromInput index="2" /><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>
            <CopyFromInput index="3" /><InsertSegments><PhoneticShape>ɯd</PhoneticShape></InsertSegments>
          </MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let prules = r#"
      <PhonologicalRule id="pr1"><Name>rule1</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncLowV" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncISeg" /></PhoneticSequence></PhoneticOutput>
            <Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncVoicedCons" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar(prules, "pr1", mrules, "mrPerfAct", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_morphs_eq(&m.parse_word("katibɯd"), &["49 PER.ACT"]);
}
