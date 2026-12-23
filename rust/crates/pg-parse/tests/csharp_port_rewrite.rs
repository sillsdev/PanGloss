//! Ports `RewriteRuleTests` (`RewriteRuleTests.cs`). `MergeRules`/`MultipleMergeRules`/`ExpandRules` are out of scope; each other scope reduction is noted at its own test.
//! Divergences found while porting: docs/research/csharp-port-rewrite-divergences.md.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;
use csharp_port_common::{assert_empty, assert_morphs_eq, build_grammar};
use pg_parse::Morpher;

/// Ports `RewriteRuleTests.CommonFeatureRules` (cs:846-894): a feature change reachable either as a feature bundle or as the literal segment "v".
/// Exercises the char_def-staleness fix; see docs/research/csharp-port-rewrite-divergences.md.
#[test]
fn common_feature_rules() {
    let g1 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr1"><Name>rule1</Name>
             <PhoneticInput><PhoneticSequence><Segment segment="cP" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncVdLabFric" /></PhoneticSequence></PhoneticOutput>
               <Environment>
                 <LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
                 <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
               </Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr1",
        "",
        "",
        "",
    ));
    let m1 = Morpher::new(g1.clone(), usize::MAX);
    assert_morphs_eq(&m1.parse_word("buvu"), &["46"]);

    let g2 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr1"><Name>rule1</Name>
             <PhoneticInput><PhoneticSequence><Segment segment="cP" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><Segment segment="cV" /></PhoneticSequence></PhoneticOutput>
               <Environment>
                 <LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
                 <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
               </Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr1",
        "",
        "",
        "",
    ));
    let m2 = Morpher::new(g2.clone(), usize::MAX);
    assert_morphs_eq(&m2.parse_word("buvu"), &["46"]);
}

/// Pins C#'s right-to-left Iterative epenthesis self-feed (cs: `Throws.TypeOf<InfiniteLoopException>()`): the word gets no parse here rather than a crash, and a collect-all engine wrongly parses it.
#[test]
fn epenthesis_rules_iterative_rtl_self_feed_declines_the_word() {
    let g = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr4" multipleApplicationOrder="rightToLeftIterative"><Name>rule4</Name>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticOutput>
               <Environment><LeftEnvironment><PhoneticTemplate initialBoundaryCondition="true" /></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr4",
        "",
        "",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    assert_empty(&m.parse_word("ipʰit"));
}

/// Ports `RewriteRuleTests.DeletionRules` (cs:1345-1559) reconfigurations 5-7 (the two-rules negative case); reconfigurations 1-4 are `deletion_rules_multi_position_reinsertion`.
#[test]
fn deletion_rules_negative_case() {
    let g5 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncBSeg" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment>
                 <LeftEnvironment><PhoneticTemplate initialBoundaryCondition="true" /></LeftEnvironment>
                 <RightEnvironment><PhoneticTemplate><PhoneticSequence><BoundaryMarker boundary="cBnd" /></PhoneticSequence></PhoneticTemplate></RightEnvironment>
               </Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>
           <PhonologicalRule id="pr5"><Name>rule5</Name>
             <PhoneticInput><PhoneticSequence>
               <SimpleContext naturalClass="ncUSeg" /><SimpleContext naturalClass="ncBSeg" /><SimpleContext naturalClass="ncUSeg" />
             </PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment>
                 <LeftEnvironment><PhoneticTemplate><PhoneticSequence><BoundaryMarker boundary="cBnd" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
                 <RightEnvironment><PhoneticTemplate finalBoundaryCondition="true" /></RightEnvironment>
               </Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr4 pr5",
        "",
        "",
        "",
    ));
    let m5 = Morpher::new(g5.clone(), usize::MAX);
    assert_empty(&m5.parse_word("b"));
}

/// C# reinsertion is a single analysis pass with optional-insert annotations expanded combinatorially downstream at root lookup, not an iterative power-set search; `ana_narrow_deletion` implements the same shape.
/// Full derivation and citations: docs/research/csharp-port-rewrite-divergences.md. Runs with the deletion star off, which is hc.dll's behaviour (divergence 141).
#[test]
fn deletion_rules_multi_position_reinsertion() {
    // (1) delete a high-front-unrounded vowel after a high vowel.
    let g1 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr4",
        "",
        "",
        "",
    ));
    let m1 = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(g1.clone());
    assert_morphs_eq(&m1.parse_word("bubu"), &["24", "25", "26", "19"]);

    // (2) delete before a consonant (RightEnvironment only).
    let g2 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncC" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr4",
        "",
        "",
        "",
    ));
    let m2 = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(g2.clone());
    assert_morphs_eq(&m2.parse_word("bubu"), &["25", "19"]);

    // (3) two-segment deletion target (same RightEnvironment).
    let g3 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncC" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr4",
        "",
        "",
        "",
    ));
    let m3 = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(g3.clone());
    assert_morphs_eq(&m3.parse_word("bubu"), &["29", "19"]);

    // (4) two-segment deletion target gated on a preceding back-round vowel.
    let g4 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncBackRndV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr4",
        "",
        "",
        "",
    ));
    let m4 = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_redundant_deletions(Some(false))
        .build(g4.clone());
    assert_morphs_eq(&m4.parse_word("bubu"), &["27", "19"]);
}

/// Ports `RewriteRuleTests.DeletionRules` (cs:1457-1468): `Morpher.DeletionReapplications = 1` makes a second analysis pass re-insert the deleted vowel after the first pass's optional re-insertions, reaching entry 27 (`buiibuii`) from `bubu`.
#[test]
fn deletion_rules_deletion_reapplications() {
    let rule = r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#;
    let mut g = std::sync::Arc::new(build_grammar(rule, "pr4", "", "", ""));
    assert_eq!(
        g.deletion_reapplications, 0,
        "HC XML cannot carry the setting"
    );
    assert_morphs_eq(
        &pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_redundant_deletions(Some(false))
            .build(g.clone())
            .parse_word("bubu"),
        &["24", "25", "26", "19"],
    );

    std::sync::Arc::get_mut(&mut g)
        .expect("no parser holds the grammar")
        .deletion_reapplications = 1;
    assert_morphs_eq(
        &pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_redundant_deletions(Some(false))
            .build(g.clone())
            .parse_word("bubu"),
        &["24", "25", "26", "27", "19"],
    );
}
/// The same one-segment deletion with the default (deletion star, divergence 141): `bubu` reaches `buiibuii` (entry 27) with no reapplications, and the answer is the same at DelReapps 0 and 1.
#[test]
fn deletion_star_reaches_the_repeated_deletion_without_reapplications() {
    let rule = r#"<PhonologicalRule id="pr4"><Name>rule4</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHfuV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#;
    let mut g = std::sync::Arc::new(build_grammar(rule, "pr4", "", "", ""));
    for reapplications in 0..=1 {
        std::sync::Arc::get_mut(&mut g)
            .expect("no parser holds the grammar")
            .deletion_reapplications = reapplications;
        assert_morphs_eq(
            &Morpher::new(g.clone(), usize::MAX).parse_word("bubu"),
            &["24", "25", "26", "27", "19"],
        );
    }
}

/// Ports `RewriteRuleTests.MultipleApplicationRules` (cs:1809-1862): `Simultaneous` vs `Iterative` produce different results over overlapping-match input.
/// Required real `RewriteMode::Simultaneous` synthesis semantics, not just grammar-load acceptance; see docs/research/csharp-port-rewrite-divergences.md.
#[test]
fn multiple_application_rules() {
    let mrules = r#"
      <PhonologicalRule id="pr1" multipleApplicationOrder="simultaneous"><Name>rule1</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules><PhonologicalSubrule>
          <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncBackRnd" /></PhoneticSequence></PhoneticOutput>
          <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence>
            <SimpleContext naturalClass="ncHfuV" /><SimpleContext naturalClass="ncC" />
          </PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
        </PhonologicalSubrule></PhonologicalSubrules>
      </PhonologicalRule>
    "#;
    let g1 = std::sync::Arc::new(build_grammar(mrules, "pr1", "", "", ""));
    let m1 = Morpher::new(g1.clone(), usize::MAX);
    assert_morphs_eq(&m1.parse_word("gigugu"), &["44"]);

    let mrules_iter = replace_checked(mrules, r#" multipleApplicationOrder="simultaneous""#, "");
    let g2 = std::sync::Arc::new(build_grammar(&mrules_iter, "pr1", "", "", ""));
    let m2 = Morpher::new(g2.clone(), usize::MAX);
    assert_morphs_eq(&m2.parse_word("gigugi"), &["44"]);
}

/// Ports `RewriteRuleTests.LongDistanceRules` (cs:66-162): 3 reconfigurations of a rule with progressively longer/more-optional environments spanning multiple segments, exercising discontinuous morph reconstruction across a morpheme boundary.
#[test]
fn long_distance_rules() {
    // (1) LeftEnvironment = rndVowel, cons, lowVowel, cons (4 mandatory segments).
    let g1 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr3"><Name>rule3</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncBackRnd" /></PhoneticSequence></PhoneticOutput>
               <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence>
                 <SimpleContext naturalClass="ncRndV" /><SimpleContext naturalClass="ncC" />
                 <SimpleContext naturalClass="ncLowV" /><SimpleContext naturalClass="ncC" />
               </PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr3",
        "",
        "",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g1.clone(), usize::MAX).parse_word("bubabu"),
        &["13", "14"],
    );

    // (2) RightEnvironment = cons, lowVowel, cons, rndVowel (the mirror image of (1)).
    let g2 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr3"><Name>rule3</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncBackRnd" /></PhoneticSequence></PhoneticOutput>
               <Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence>
                 <SimpleContext naturalClass="ncC" /><SimpleContext naturalClass="ncLowV" />
                 <SimpleContext naturalClass="ncC" /><SimpleContext naturalClass="ncRndV" />
               </PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr3",
        "",
        "",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g2.clone(), usize::MAX).parse_word("bubabu"),
        &["13", "15"],
    );

    // (3) Mandatory highVowel+boundary with optional cons/cons/vowel around them.
    let g3 = std::sync::Arc::new(build_grammar(
        r#"<PhonologicalRule id="pr3"><Name>rule3</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHighV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncBackRnd" /></PhoneticSequence></PhoneticOutput>
               <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence>
                 <SimpleContext naturalClass="ncHighV" />
                 <OptionalSegmentSequence min="0" max="1"><SimpleContext naturalClass="ncC" /></OptionalSegmentSequence>
                 <BoundaryMarker boundary="cBnd" />
                 <OptionalSegmentSequence min="0" max="1"><SimpleContext naturalClass="ncC" /></OptionalSegmentSequence>
                 <OptionalSegmentSequence min="0" max="1"><SimpleContext naturalClass="ncV" /></OptionalSegmentSequence>
               </PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#,
        "pr3",
        "",
        "",
        "",
    ));
    assert_morphs_eq(
        &Morpher::new(g3.clone(), usize::MAX).parse_word("mimuu"),
        &["55"],
    );
}

/// `str::replace` that fails when `from` is absent, so a reformatted fixture cannot leave a test on the unpatched grammar.
fn replace_checked(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "patch pattern not found: {from}");
    text.replace(from, to)
}
