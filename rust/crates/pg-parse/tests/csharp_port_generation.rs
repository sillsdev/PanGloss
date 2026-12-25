//! Ports `MorpherTests`' `GenerateWords_*`/`AnalyzeWord_CanAnalyze_ReturnsCorrectAnalysis` tests plus `CompoundingRuleTests.MorphosyntacticRules`'s bare-`LexEntry`-as-non-head case, covering the `WordAnalysis`/`GenerateWords` direct API this crate's other C# ports leave out of scope.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;
use csharp_port_common::{
    build_grammar, build_grammar_custom_lexicon, lex_entry_id, morpheme_ordinal, mrule_id,
};
use pg_featstruct::FeatureStruct;
use pg_grammar_model::model::AllomorphOwner;
use pg_parse::{AnalysisProvenance, GenMorpheme, GenerateWordsStopReason, Morpher, WordAnalysis};
use std::collections::BTreeSet;

const MULTI_ALLOMORPH_COMPOUND_RULE: &str = r#"
  <CompoundingRule id="mrC">
    <Name>compound</Name>
    <CompoundingSubrules><CompoundingSubrule>
      <HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
      <NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
      <MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput>
    </CompoundingSubrule></CompoundingSubrules>
  </CompoundingRule>
"#;

const MULTI_ALLOMORPH_LEXICON: &str = r#"
  <LexicalEntry id="root" partOfSpeech="posN"><MorphemeId>root</MorphemeId>
    <Allomorphs>
      <Allomorph id="root1"><PhoneticShape>ka</PhoneticShape></Allomorph>
      <Allomorph id="root2"><PhoneticShape>ta</PhoneticShape></Allomorph>
    </Allomorphs>
  </LexicalEntry>
  <LexicalEntry id="nonhead" partOfSpeech="posN"><MorphemeId>nonhead</MorphemeId>
    <Allomorphs>
      <Allomorph id="nonhead1"><PhoneticShape>mi</PhoneticShape></Allomorph>
      <Allomorph id="nonhead2"><PhoneticShape>ni</PhoneticShape></Allomorph>
    </Allomorphs>
  </LexicalEntry>
  <LexicalEntry id="lateZero" partOfSpeech="posN"><MorphemeId>lateZero</MorphemeId>
    <Allomorphs><Allomorph id="lateZero1"><PhoneticShape>ya</PhoneticShape></Allomorph></Allomorphs>
  </LexicalEntry>
"#;

fn multi_allomorph_compound_grammar() -> pg_grammar_model::model::Grammar {
    build_grammar_custom_lexicon(
        MULTI_ALLOMORPH_COMPOUND_RULE,
        "mrC",
        MULTI_ALLOMORPH_LEXICON,
    )
}

fn multi_allomorph_compound_words(
    morpher: &Morpher,
    grammar: &pg_grammar_model::model::Grammar,
) -> pg_parse::GenerateWordsOutcome {
    morpher.generate_words_bounded(
        lex_entry_id(grammar, "root"),
        &[GenMorpheme::NonHead(lex_entry_id(grammar, "nonhead"))],
        FeatureStruct::EMPTY,
    )
}

#[test]
fn bounded_generation_keeps_small_multi_allomorph_surface_set() {
    let grammar = std::sync::Arc::new(multi_allomorph_compound_grammar());
    let morpher = Morpher::new(grammar.clone(), 1_000);

    let outcome = multi_allomorph_compound_words(&morpher, &grammar);

    assert_eq!(outcome.stop_reason, None);
    assert_eq!(outcome.seed_choices, 4);
    assert_eq!(
        outcome.surfaces,
        vec![
            "kami".to_string(),
            "kani".to_string(),
            "tami".to_string(),
            "tani".to_string()
        ]
    );
}

#[test]
fn bounded_generation_shares_tiny_allowance_across_seed_choices() {
    let grammar = std::sync::Arc::new(multi_allomorph_compound_grammar());
    let morpher = Morpher::new(grammar.clone(), 100);

    let outcome = multi_allomorph_compound_words(&morpher, &grammar);

    assert_eq!(
        outcome.stop_reason,
        Some(GenerateWordsStopReason::WorkLimitReached { limit: 100 })
    );
    assert_eq!(outcome.seed_choices, 3, "{outcome:?}");
    assert!(outcome.seed_choices < 4, "{outcome:?}");
    assert!(outcome.work_units <= 100, "{outcome:?}");
}

#[test]
fn bounded_generation_refuses_overflowing_seed_product_before_visiting_it() {
    let grammar = std::sync::Arc::new(multi_allomorph_compound_grammar());
    let root = lex_entry_id(&grammar, "root");
    let nonhead = lex_entry_id(&grammar, "nonhead");
    let others = vec![GenMorpheme::NonHead(nonhead); 63];
    let morpher = Morpher::new(grammar.clone(), 100);

    let outcome = morpher.generate_words_bounded(root, &others, FeatureStruct::EMPTY);

    assert_eq!(
        outcome.stop_reason,
        Some(GenerateWordsStopReason::SeedProductExceedsBudget { limit: 100 })
    );
    assert_eq!(outcome.seed_choices, 0);
    assert_eq!(outcome.work_units, 0);
    assert!(outcome.surfaces.is_empty());
}

#[test]
fn bounded_generation_keeps_late_zero_after_product_overflow() {
    let mut grammar = multi_allomorph_compound_grammar();
    let root = lex_entry_id(&grammar, "root");
    let nonhead = lex_entry_id(&grammar, "nonhead");
    let late_zero = lex_entry_id(&grammar, "lateZero");
    // The loader drops empty entries; clear this sentinel to exercise the exact product invariant.
    let removed_allos = grammar.entries[late_zero.0 as usize].allomorphs.len();
    let owner_boundary = grammar.allomorph_owners.len() - removed_allos;
    assert!(grammar.allomorph_owners[owner_boundary..]
        .iter()
        .all(|owner| matches!(owner, AllomorphOwner::Root(entry, _) if *entry == late_zero)));
    grammar.allomorph_owners.truncate(owner_boundary);
    grammar.allomorph_sources.truncate(owner_boundary);
    grammar.entries[late_zero.0 as usize].allomorphs.clear();
    let grammar = std::sync::Arc::new(grammar);
    let morpher = Morpher::new(grammar.clone(), 100);
    let mut others = vec![GenMorpheme::NonHead(nonhead); usize::BITS as usize];
    others.push(GenMorpheme::NonHead(late_zero));

    let outcome = morpher.generate_words_bounded(root, &others, FeatureStruct::EMPTY);

    assert_eq!(outcome.stop_reason, None);
    assert_eq!(outcome.seed_choices, 0);
    assert_eq!(outcome.work_units, 0);
    assert!(outcome.surfaces.is_empty());
}

/// `si+` prefix (3SG) + `+ɯd` suffix (PAST), the two `AffixProcessRule`s `GenerateWords_CanGenerate_ReturnsCorrectWord` builds inline in C#, ported here as XML.
const SI_ED_MRULES: &str = r#"
  <MorphologicalRule id="mrSi" requiredPartsOfSpeech="posV"><Name>si_prefix</Name><MorphemeId>3SG</MorphemeId>
    <MorphologicalSubrules><MorphologicalSubrule id="subSi">
      <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
      <MorphologicalOutput><InsertSegments><PhoneticShape>si+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
  </MorphologicalRule>
  <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>PAST</MorphemeId>
    <MorphologicalSubrules><MorphologicalSubrule id="subEd">
      <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
      <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
    </MorphologicalSubrule></MorphologicalSubrules>
  </MorphologicalRule>
"#;

/// PORT-CORRESPONDENCE: ports `GenerateWords_CanGenerate_ReturnsCorrectWord` -- root "33" with `si_prefix`/`ed_suffix` must generate exactly `"sisasɯd"` via `Morpher::generate_words_from_analysis`.
#[test]
fn generate_words_can_generate_returns_correct_word() {
    let g = std::sync::Arc::new(build_grammar("", "", SI_ED_MRULES, "mrSi mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let wa = WordAnalysis {
        morpheme_ids: vec![
            morpheme_ordinal(&g, "3SG"),
            morpheme_ordinal(&g, "33"),
            morpheme_ordinal(&g, "PAST"),
        ],
        morph_occurrences: vec![],
        root_morpheme_index: 1,
        pos_id: None,
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None; 3],
        compound_plan: None,
    };
    let words: BTreeSet<String> = m.generate_words_from_analysis(&wa).into_iter().collect();
    assert_eq!(words, BTreeSet::from(["sisasɯd".to_string()]));
}

/// PORT-CORRESPONDENCE: ports `GenerateWords_CannotGenerate_ReturnsEmptyEnumerable` -- a `PL`-suffix requiring `posN` cannot generate from a `posV` root, a POS mismatch on the required-syn-fs gate.
#[test]
fn generate_words_cannot_generate_returns_empty_enumerable() {
    let mrules = r#"
      <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posN"><Name>ed_suffix</Name><MorphemeId>PL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subPl">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrPl", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let wa = WordAnalysis {
        morpheme_ids: vec![morpheme_ordinal(&g, "32"), morpheme_ordinal(&g, "PL")],
        morph_occurrences: vec![],
        root_morpheme_index: 0,
        pos_id: None,
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None; 1],
        compound_plan: None,
    };
    assert!(m.generate_words_from_analysis(&wa).is_empty());
}

/// Direct-API sanity check, no C# citation: the same `ed_suffix` rule via `Morpher::generate_words` directly must reproduce "sas" + "+ɯd" (boundary stripped) = "sasɯd".
#[test]
fn direct_api_single_allomorph_suffix() {
    let mrules = r#"
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>PAST</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subEd">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+ɯd</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let root = lex_entry_id(&g, "33");
    let rule = mrule_id(&g, "PAST");
    let words = m.generate_words(root, &[GenMorpheme::Rule(rule)], FeatureStruct::EMPTY);
    assert_eq!(words, vec!["sasɯd".to_string()]);
}

/// PORT-CORRESPONDENCE: ports `CompoundingRuleTests.MorphosyntacticRules`'s `GenerateWords` call with a bare `LexEntry` as a compounding non-head (owning `CompoundingRule` unspecified); must produce `"pʰutdat"`.
#[test]
fn direct_api_compounding_non_head() {
    let mrules = r#"
      <CompoundingRule id="mrC" nonHeadPartsOfSpeech="posV">
        <Name>rule1</Name>
        <CompoundingSubrules><CompoundingSubrule>
          <HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
          <NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput>
        </CompoundingSubrule></CompoundingSubrules>
      </CompoundingRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrC", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let root = lex_entry_id(&g, "5");
    let non_head = lex_entry_id(&g, "9");
    let words = m.generate_words(
        root,
        &[GenMorpheme::NonHead(non_head)],
        FeatureStruct::EMPTY,
    );
    assert_eq!(words, vec!["pʰutdat".to_string()]);
}

/// No C# citation: two `GenMorpheme::NonHead` items in one call pin that a nested compound resolves each non-head slot in turn, not by re-reading the same slot twice.
#[test]
fn direct_api_compounding_two_non_heads_resolve_distinct_slots() {
    let mrules = r#"
      <CompoundingRule id="mrC">
        <Name>rule1</Name>
        <CompoundingSubrules><CompoundingSubrule>
          <HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
          <NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="head" /><InsertSegments><PhoneticShape>+</PhoneticShape></InsertSegments><CopyFromInput index="nonHead" /></MorphologicalOutput>
        </CompoundingSubrule></CompoundingSubrules>
      </CompoundingRule>
    "#;
    // Unrestricted (no POS gates): the same rule must be free to re-confirm on its own output for the nested compounding step.
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrC", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let root = lex_entry_id(&g, "5"); // "pʰut"
    let dat = lex_entry_id(&g, "8"); // "dat" -- pushed FIRST (non_heads[0]), confirmed SECOND
    let bupu = lex_entry_id(&g, "46"); // "bupu" -- pushed SECOND (non_heads[1]), confirmed FIRST
    let words = m.generate_words(
        root,
        &[GenMorpheme::NonHead(dat), GenMorpheme::NonHead(bupu)],
        FeatureStruct::EMPTY,
    );
    assert_eq!(
        words,
        vec!["pʰutbupudat".to_string()],
        "each non-head must be used exactly once (bupu innermost, dat outermost); got {words:?} \
         (\"pʰutbupubupu\" would mean the second confirmation re-read the wrong non-head)"
    );
}

/// The prefix listed first is the outermost one (sillsdev/machine#735). The grammar's POS chain lets only `OUTER` then `INNER` apply, so `INNER` is outermost and listed first.
#[test]
fn generate_words_from_analysis_two_prefixes_confirm_in_the_correct_relative_order() {
    let mrules = r#"
      <MorphologicalRule id="mrOuter" requiredPartsOfSpeech="posV" outputPartOfSpeech="posA"><Name>outer</Name><MorphemeId>OUTER</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subOuter">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>o+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrInner" requiredPartsOfSpeech="posA" outputPartOfSpeech="posA"><Name>inner</Name><MorphemeId>INNER</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subInner">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>i+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrOuter mrInner", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    // Word-position order: INNER (leftmost) then OUTER (adjacent to root) then the root "32" ("sag", V).
    let wa = WordAnalysis {
        morpheme_ids: vec![
            morpheme_ordinal(&g, "INNER"),
            morpheme_ordinal(&g, "OUTER"),
            morpheme_ordinal(&g, "32"),
        ],
        morph_occurrences: vec![],
        root_morpheme_index: 2,
        pos_id: None,
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None; 3],
        compound_plan: None,
    };
    let words: BTreeSet<String> = m.generate_words_from_analysis(&wa).into_iter().collect();
    assert_eq!(words, BTreeSet::from(["iosag".to_string()]));
}

/// Every analysis the parser gives for `word` generates exactly `word` again.
fn assert_analyses_generate_their_word(mrules: &str, rules: &str, word: &str) {
    let g = std::sync::Arc::new(build_grammar("", "", mrules, rules, ""));
    let m = Morpher::new(g, usize::MAX);
    let analyses = m.parse_word(word).structured;
    assert!(!analyses.is_empty(), "{word} does not parse");
    for wa in analyses {
        let words = m.generate_words_from_analysis(&wa);
        assert_eq!(words, vec![word.to_string()], "{:?}", wa.morpheme_ids);
    }
}

#[test]
fn generate_words_from_analysis_applies_two_suffixes_in_the_parsed_order() {
    let mrules = r#"
      <MorphologicalRule id="mrD" requiredPartsOfSpeech="posV"><Name>mrD</Name><MorphemeId>PAST</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrD">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>mrS</Name><MorphemeId>PL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrS">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+s</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word(mrules, "mrD mrS", "sagds");
}

#[test]
fn generate_words_from_analysis_applies_two_prefixes_in_the_parsed_order() {
    let mrules = r#"
      <MorphologicalRule id="mrD" requiredPartsOfSpeech="posV"><Name>mrD</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrD">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrS" requiredPartsOfSpeech="posV"><Name>mrS</Name><MorphemeId>3SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrS">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>su+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word(mrules, "mrD mrS", "disusag");
}

#[test]
fn generate_words_from_analysis_places_an_infix_inside_a_prefix() {
    let mrules = r#"
      <MorphologicalRule id="mrDi" requiredPartsOfSpeech="posV"><Name>mrDi</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrDi">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrU" requiredPartsOfSpeech="posV"><Name>mrU</Name><MorphemeId>INF</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrU">
          <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncAny" /></PhoneticSequence><PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments><CopyFromInput index="2" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word(mrules, "mrDi mrU", "duisag");
}

#[test]
fn generate_words_from_analysis_places_a_circumfix_around_a_suffix() {
    let mrules = r#"
      <MorphologicalRule id="mrC" requiredPartsOfSpeech="posV"><Name>mrC</Name><MorphemeId>CIRC</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrC">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>da+</PhoneticShape></InsertSegments><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+s</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrD" requiredPartsOfSpeech="posV"><Name>mrD</Name><MorphemeId>PAST</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrD">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word_among_others(mrules, "mrD mrC", "dasagds");
}

#[test]
fn generate_words_from_analysis_places_a_truncation_under_a_prefix() {
    let mrules = r#"
      <MorphologicalRule id="mrT" requiredPartsOfSpeech="posV"><Name>mrT</Name><MorphemeId>TRUNC</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrT">
          <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncAny" /></PhoneticSequence><PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="2" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrDi" requiredPartsOfSpeech="posV"><Name>mrDi</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrDi">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word_among_others(mrules, "mrT mrDi", "diag");
}

#[test]
fn generate_words_from_analysis_places_a_copying_prefix_under_a_prefix() {
    let mrules = r#"
      <MorphologicalRule id="mrR" requiredPartsOfSpeech="posV"><Name>mrR</Name><MorphemeId>RED</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrR">
          <MorphologicalInput><PhoneticSequence id="1"><SimpleContext naturalClass="ncAny" /></PhoneticSequence><PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><CopyFromInput index="1" /><CopyFromInput index="2" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrDi" requiredPartsOfSpeech="posV"><Name>mrDi</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrDi">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word_among_others(mrules, "mrR mrDi", "dissag");
}

/// An analysis naming `morphemes` in this order, `root` among them being the root.
fn hand_built_analysis(
    g: &pg_grammar_model::model::Grammar,
    morphemes: &[&str],
    root: i32,
) -> WordAnalysis {
    WordAnalysis {
        morpheme_ids: morphemes.iter().map(|m| morpheme_ordinal(g, m)).collect(),
        morph_occurrences: vec![],
        root_morpheme_index: root,
        pos_id: None,
        syn_fs: pg_featstruct::FeatureStruct::EMPTY,
        mpr: pg_grammar_model::model::MprSet::EMPTY,
        guessed: false,
        guessed_string: None,
        guessed_pattern: None,
        provenance: AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None; morphemes.len()],
        compound_plan: None,
    }
}

/// Every analysis the parser gives for `word` generates `word`, possibly among other words in the same morpheme order.
fn assert_analyses_generate_their_word_among_others(mrules: &str, rules: &str, word: &str) {
    let g = std::sync::Arc::new(build_grammar("", "", mrules, rules, ""));
    let m = Morpher::new(g, usize::MAX);
    let analyses = m.parse_word(word).structured;
    assert!(!analyses.is_empty(), "{word} does not parse");
    for wa in analyses {
        let words = m.generate_words_from_analysis(&wa);
        assert!(
            words.iter().any(|w| w == word),
            "{:?} gave {words:?}",
            wa.morpheme_ids
        );
        let traced = m
            .generate_words_from_analysis_traced(&wa, &pg_rules::trace::TreeTraceSink::new())
            .expect("a parsed analysis traces")
            .surfaces;
        assert_eq!(traced, words, "{:?}", wa.morpheme_ids);
    }
}

#[test]
fn generate_words_from_analysis_applies_a_zero_realizational_affix() {
    let mrules = r#"

      <RealizationalRule id="rrZ"><Name>rrZ</Name>
        <MorphologicalSubrules><MorphologicalSubrule id="subrrZ">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules><RealizationalFeatures><FeatureValue feature="featTense" symbolValues="symPast" /></RealizationalFeatures><MorphemeId>RZERO</MorphemeId>
      </RealizationalRule>
      <MorphologicalRule id="mrDi" requiredPartsOfSpeech="posV"><Name>mrDi</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrDi">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let template = r#"<AffixTemplate requiredPartsOfSpeech="posV"><Name>t</Name><Slot optional="true" morphologicalRules="rrZ"><Name>s</Name></Slot></AffixTemplate>"#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrDi", template));
    let m = Morpher::new(g, 1_000_000);
    for word in ["sag", "disag"] {
        let analyses = m.parse_word(word).structured;
        assert!(
            analyses.iter().any(|wa| wa.morpheme_ids.len() > 1),
            "{word}"
        );
        for wa in analyses {
            let words = m.generate_words_from_analysis(&wa);
            assert_eq!(words, vec![word.to_string()], "{:?}", wa.morpheme_ids);
        }
    }
}

#[test]
fn generate_words_from_analysis_lets_no_wrong_word_through_two_zero_affixes() {
    let mrules = r#"
      <MorphologicalRule id="mrY" requiredPartsOfSpeech="posV"><Name>mrY</Name><MorphemeId>Y</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrY">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrZ" requiredPartsOfSpeech="posV"><Name>mrZ</Name><MorphemeId>Z</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrZ">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posV"><Name>mrPl</Name><MorphemeId>PL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrPl">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    assert_analyses_generate_their_word(mrules, "mrY mrPl mrZ", "sagd");
}

/// An analysis built for another language can list a prefix after the root or a suffix before it.
#[test]
fn generate_words_from_analysis_keeps_the_word_for_an_order_the_surface_does_not_have() {
    let mrules = r#"
      <MorphologicalRule id="mrDi" requiredPartsOfSpeech="posV"><Name>mrDi</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrDi">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrPl" requiredPartsOfSpeech="posV"><Name>mrPl</Name><MorphemeId>PL</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrPl">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrDi mrPl", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    for (morphemes, root, word) in [
        (["32", "1SG"].as_slice(), 0, "disag"),
        (&["PL", "32"], 1, "sagd"),
        (&["PL", "32", "1SG"], 1, "disagd"),
    ] {
        let wa = hand_built_analysis(&g, morphemes, root);
        assert_eq!(m.generate_words_from_analysis(&wa), vec![word.to_string()]);
    }
}

#[test]
fn a_cancelled_generation_from_an_analysis_says_it_stopped() {
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        r#"
      <MorphologicalRule id="mrDi" requiredPartsOfSpeech="posV"><Name>mrDi</Name><MorphemeId>1SG</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="submrDi">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#,
        "mrDi",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    let cancel = pg_fst::work::CancelFlag::default();
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let bounds = pg_parse::bounded::RunBounds {
        cancel: Some(cancel),
        ..Default::default()
    };
    let wa = hand_built_analysis(&g, &["32", "1SG"], 0);
    let (words, stopped) = m.generate_words_from_analysis_bounded(&wa, &bounds);
    assert!(
        words.is_empty() && stopped.is_some(),
        "{words:?} {stopped:?}"
    );
}

/// The word the parser reads back may have morphemes that generation lists in another order.
#[test]
fn generate_words_from_analysis_keeps_a_word_whose_order_a_truncation_hides() {
    let affix = |id: &str, morpheme: &str, output: &str| {
        format!(
            r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posV"><Name>{id}</Name><MorphemeId>{morpheme}</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="sub{id}"><MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>{output}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
        )
    };
    let cut = r#"<MorphologicalRule id="mrCut" requiredPartsOfSpeech="posV"><Name>cut</Name><MorphemeId>CUT</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="subCut"><MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="2"><SimpleContext naturalClass="ncAny" /></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#;
    let mrules = format!(
        "{cut}{}{}",
        affix("mrD", "PAST", "+d"),
        affix("mrS", "PL", "+s")
    );
    let g = std::sync::Arc::new(build_grammar("", "", &mrules, "mrCut mrD mrS", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    let order: Vec<u32> = ["32", "CUT", "PAST", "PL"]
        .iter()
        .map(|id| morpheme_ordinal(&g, id))
        .collect();
    let wa = m
        .parse_word("sags")
        .structured
        .into_iter()
        .find(|wa| wa.morpheme_ids == order)
        .expect("sags has this analysis");
    let words = m.generate_words_from_analysis(&wa);
    assert!(words.contains(&"sags".to_string()), "{words:?}");
    assert!(words.contains(&"sads".to_string()), "{words:?}");
    let traced = m
        .generate_words_from_analysis_traced(&wa, &pg_rules::trace::TreeTraceSink::new())
        .expect("the analysis traces")
        .surfaces;
    assert_eq!(traced, words);
}

#[test]
fn generate_words_from_analysis_applies_a_realizational_suffix() {
    let mrules = r#"
      <RealizationalRule id="rrD"><Name>rrD</Name>
        <MorphologicalSubrules><MorphologicalSubrule id="subrrD">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules><RealizationalFeatures><FeatureValue feature="featTense" symbolValues="symPast" /></RealizationalFeatures><MorphemeId>RPAST</MorphemeId>
      </RealizationalRule>
    "#;
    let template = r#"<AffixTemplate requiredPartsOfSpeech="posV"><Name>t</Name><Slot optional="true" morphologicalRules="rrD"><Name>s</Name></Slot></AffixTemplate>"#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "", template));
    let m = Morpher::new(g, 1_000_000);
    let analyses = m.parse_word("sagd").structured;
    assert!(!analyses.is_empty());
    for wa in analyses {
        assert_eq!(
            m.generate_words_from_analysis(&wa),
            vec!["sagd".to_string()]
        );
    }
}

/// The word `word` parses to the analysis listing `order`, and generating from that analysis gives it.
fn assert_word_comes_back(
    m: &Morpher,
    g: &pg_grammar_model::model::Grammar,
    order: &[&str],
    word: &str,
) {
    let order: Vec<u32> = order.iter().map(|id| morpheme_ordinal(g, id)).collect();
    let wa = m
        .parse_word(word)
        .structured
        .into_iter()
        .find(|wa| wa.morpheme_ids == order)
        .unwrap_or_else(|| panic!("{word} has no analysis {order:?}"));
    let words = m.generate_words_from_analysis(&wa);
    assert!(
        words.contains(&word.to_string()),
        "{order:?} gave {words:?}"
    );
}

const WHOLE: &str = r#"<PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>"#;

fn affix(morpheme: &str, input: &str, output: &str) -> String {
    format!(
        r#"<MorphologicalRule id="mr{morpheme}" requiredPartsOfSpeech="posV"><Name>{morpheme}</Name><MorphemeId>{morpheme}</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="sub{morpheme}"><MorphologicalInput>{input}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
    )
}

/// The cases sillsdev/machine#736 reports as lost there: zero affixes and an infix leave the order unreadable.
#[test]
fn generate_words_from_analysis_keeps_a_word_with_zero_affixes_around_an_infix() {
    let copy = r#"<CopyFromInput index="1" />"#;
    let prefix =
        format!(r#"<InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments>{copy}"#);
    let suffix =
        format!(r#"{copy}<InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments>"#);
    let split = format!(
        r#"<PhoneticSequence id="1"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>{}"#,
        WHOLE.replace(r#"id="1""#, r#"id="2""#)
    );
    let infix = format!(
        r#"{copy}<InsertSegments><PhoneticShape>u</PhoneticShape></InsertSegments><CopyFromInput index="2" />"#
    );
    let mrules = [
        affix("1SG", WHOLE, &prefix),
        affix("INF", &split, &infix),
        affix("Y", WHOLE, copy),
        affix("Z", WHOLE, copy),
        affix("PL", WHOLE, &suffix),
    ]
    .concat();
    let g = std::sync::Arc::new(build_grammar(
        "",
        "",
        &mrules,
        "mr1SG mrINF mrY mrZ mrPL",
        "",
    ));
    let m = Morpher::new(g.clone(), usize::MAX);
    for (first, second) in [("Z", "Y"), ("Y", "Z")] {
        let order = ["1SG", first, "INF", "32", second, "PL"];
        assert_word_comes_back(&m, &g, &order, "duisagd");
    }
}

/// The other two cases of sillsdev/machine#736: a truncation lets two words share the analysis.
#[test]
fn generate_words_from_analysis_keeps_both_words_of_a_truncated_suffix_pair() {
    let copy = r#"<CopyFromInput index="1" />"#;
    let insert = |shape: &str| {
        format!(r#"{copy}<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>"#)
    };
    let all_but_last = format!(
        r#"{WHOLE}<PhoneticSequence id="2"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>"#
    );
    let mrules = [
        affix("PAST", WHOLE, &insert("+d")),
        affix("PL", WHOLE, &insert("+s")),
        affix("TRUNC", &all_but_last, copy),
    ]
    .concat();
    let g = std::sync::Arc::new(build_grammar("", "", &mrules, "mrPAST mrPL mrTRUNC", ""));
    let m = Morpher::new(g.clone(), usize::MAX);
    // Every parsed analysis keeps its word; the literal machine#736 orders are not parsed here and fall back to Earlier.
    for word in ["sass", "sasd"] {
        let analyses = m.parse_word(word).structured;
        assert!(!analyses.is_empty(), "{word} has no analyses");
        for wa in analyses {
            let words = m.generate_words_from_analysis(&wa);
            assert!(
                words.contains(&word.to_string()),
                "{word} {:?} gave {words:?}",
                wa.morpheme_ids
            );
        }
    }
    let template = m.parse_word("sass").structured[0].clone();
    for (order, fallback) in [
        (["33", "PAST", "TRUNC", "PL"], "sasd"),
        (["33", "PL", "TRUNC", "PAST"], "sass"),
    ] {
        let mut wa = template.clone();
        wa.morpheme_ids = order.iter().map(|id| morpheme_ordinal(&g, id)).collect();
        wa.root_morpheme_index = 0;
        let words = m.generate_words_from_analysis(&wa);
        assert_eq!(words, vec![fallback.to_string()], "{order:?}");
    }
}

/// A work cap reached in the second order keeps the earlier order's words; traced passes do not share one cap.
#[test]
fn generate_words_from_analysis_keeps_earlier_words_when_second_order_hits_the_cap() {
    let copy = r#"<CopyFromInput index="1" />"#;
    let insert = |shape: &str| {
        format!(r#"{copy}<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>"#)
    };
    let all_but_last = format!(
        r#"{WHOLE}<PhoneticSequence id="2"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>"#
    );
    let mrules = [
        affix("CUT", &all_but_last, copy),
        affix("D", WHOLE, &insert("+d")),
        affix("S", WHOLE, &insert("+s")),
        affix(
            "DI",
            WHOLE,
            &format!(
                r#"<InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments>{copy}"#
            ),
        ),
    ]
    .concat();
    let g = std::sync::Arc::new(build_grammar("", "", &mrules, "mrCUT mrD mrS mrDI", ""));
    let full = Morpher::new(g.clone(), usize::MAX);
    let order: Vec<u32> = ["32", "CUT", "D", "S"]
        .iter()
        .map(|id| morpheme_ordinal(&g, id))
        .collect();
    let wa = full
        .parse_word("sags")
        .structured
        .into_iter()
        .find(|wa| wa.morpheme_ids == order)
        .expect("sags has this analysis");
    // Earlier and Outermost each get `self.work_cap`, while parse-back shares one `self.work_cap` across candidates.
    for cap in [139, 145, 200] {
        let m = Morpher::new(g.clone(), cap);
        let plain = m.generate_words_from_analysis(&wa);
        assert!(plain.contains(&"sags".to_string()), "cap {cap}: {plain:?}");
        let traced = m
            .generate_words_from_analysis_traced(&wa, &pg_rules::trace::TreeTraceSink::new())
            .expect("the analysis traces");
        assert!(
            traced.surfaces.contains(&"sags".to_string()),
            "cap {cap}: {traced:?}"
        );
    }
    let sads_steps = full.parse_word("sads").work_steps;
    let sags_steps = full.parse_word("sags").work_steps;
    let roomy_cap = sads_steps + sags_steps + 200;
    let roomy = Morpher::new(g.clone(), roomy_cap)
        .generate_words_from_analysis_traced(&wa, &pg_rules::trace::TreeTraceSink::new())
        .expect("the analysis traces");
    assert!(roomy.surfaces.contains(&"sags".to_string()), "{roomy:?}");
    assert_eq!(
        roomy.incomplete_reason, None,
        "sads={sads_steps} sags={sags_steps} roomy_cap={roomy_cap}: {roomy:?}"
    );
}

/// A parse-back cap (or second-pass cap) surfaces `incomplete_reason` while keeping earlier words.
#[test]
fn generate_words_from_analysis_surfaces_work_cap_while_keeping_earlier_words() {
    let copy = r#"<CopyFromInput index="1" />"#;
    let insert = |shape: &str| {
        format!(r#"{copy}<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>"#)
    };
    let all_but_last = format!(
        r#"{WHOLE}<PhoneticSequence id="2"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>"#
    );
    let mrules = [
        affix("CUT", &all_but_last, copy),
        affix("D", WHOLE, &insert("+d")),
        affix("S", WHOLE, &insert("+s")),
        affix(
            "DI",
            WHOLE,
            &format!(
                r#"<InsertSegments><PhoneticShape>di+</PhoneticShape></InsertSegments>{copy}"#
            ),
        ),
    ]
    .concat();
    let g = std::sync::Arc::new(build_grammar("", "", &mrules, "mrCUT mrD mrS mrDI", ""));
    let full = Morpher::new(g.clone(), usize::MAX);
    let order: Vec<u32> = ["32", "CUT", "D", "S"]
        .iter()
        .map(|id| morpheme_ordinal(&g, id))
        .collect();
    let wa = full
        .parse_word("sags")
        .structured
        .into_iter()
        .find(|wa| wa.morpheme_ids == order)
        .expect("sags has this analysis");
    let mut saw_capped_with_earlier = false;
    for cap in (1..140).rev() {
        let m = Morpher::new(g.clone(), cap);
        let traced = m
            .generate_words_from_analysis_traced(&wa, &pg_rules::trace::TreeTraceSink::new())
            .expect("the analysis traces");
        if traced.incomplete_reason.is_some() && traced.surfaces.contains(&"sags".to_string()) {
            assert_eq!(traced.incomplete_reason, Some("synthesis work cap reached"));
            let (bounded_words, reason) = m.generate_words_from_analysis_bounded(
                &wa,
                &pg_parse::bounded::RunBounds::default(),
            );
            assert!(
                bounded_words.contains(&"sags".to_string()),
                "cap {cap}: {bounded_words:?}"
            );
            assert_eq!(
                reason,
                Some(pg_parse::morpher::TracedStopReason::WorkLimit { limit: cap }),
                "cap {cap}"
            );
            saw_capped_with_earlier = true;
            break;
        }
    }
    assert!(
        saw_capped_with_earlier,
        "expected a cap in 1..140 to stop parse-back or pass 2 while retaining Earlier's `sags`"
    );
}

/// A truncating affix lets one analysis fit two words; each word the parser reads back stays.
#[test]
fn generate_words_from_analysis_keeps_every_word_a_truncation_allows() {
    let mrules = r#"
      <MorphologicalRule id="mrCut" requiredPartsOfSpeech="posV"><Name>cut</Name><MorphemeId>CUT</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subCut">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="2"><SimpleContext naturalClass="ncAny" /></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
      <MorphologicalRule id="mrD" requiredPartsOfSpeech="posV"><Name>d</Name><MorphemeId>PAST</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subD">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    for word in ["sag", "sad"] {
        assert_analyses_generate_their_word_among_others(mrules, "mrCut mrD", word);
    }
}

/// PORT-CORRESPONDENCE: ports `AnalyzeWord_CanAnalyze_ReturnsCorrectAnalysis` -- the structured `WordAnalysis`-return path (`ParseOutcome::structured`), unlike the sibling port that checks only the signature string.
#[test]
fn analyze_word_can_analyze_returns_correct_analysis() {
    let mrules = r#"
      <MorphologicalRule id="mrEd" requiredPartsOfSpeech="posV"><Name>ed_suffix</Name><MorphemeId>PAST</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="subEd">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules>
      </MorphologicalRule>
    "#;
    let g = std::sync::Arc::new(build_grammar("", "", mrules, "mrEd", ""));
    let m = Morpher::new(g.clone(), usize::MAX);

    let outcome = m.parse_word("sagd");
    let want_pos = g
        .syn_features
        .symbol_index(g.syn_features.pos, "posV")
        .expect("posV symbol");
    let want = WordAnalysis {
        morpheme_ids: vec![morpheme_ordinal(&g, "32"), morpheme_ordinal(&g, "PAST")],
        morph_occurrences: outcome.structured[0].morph_occurrences.clone(),
        root_morpheme_index: 0,
        pos_id: Some(want_pos),
        syn_fs: outcome.structured[0].syn_fs.clone(),
        mpr: outcome.structured[0].mpr.clone(),
        guessed: false,
        guessed_string: outcome.structured[0].guessed_string.clone(),
        guessed_pattern: None,
        provenance: AnalysisProvenance::Grammar,
        supplied_root: None,
        morpheme_roots: vec![None; 2],
        compound_plan: None,
    };
    assert_eq!(
        outcome.structured,
        vec![want],
        "structured WordAnalysis mismatch (got {:?})",
        outcome.structured
    );
}

#[test]
fn simultaneous_overlapping_expansion_keeps_csharp_synthesis() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "simultaneous-overlap-expansion");
    let grammar = std::sync::Arc::new(pg_grammar::load(&fixture.load_grammar_xml()).unwrap());
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let outcome =
        morpher.generate_words_bounded(lex_entry_id(&grammar, "ROOT"), &[], FeatureStruct::EMPTY);
    assert_eq!(outcome.stop_reason, None);
    assert_eq!(outcome.surfaces, ["iiiaiii"]);
}

fn first_allomorph(
    grammar: &pg_grammar_model::model::Grammar,
    entry: &str,
) -> pg_grammar_model::model::AllomorphId {
    grammar.entries[lex_entry_id(grammar, entry).0 as usize].allomorphs[0].id
}

#[test]
fn forcing_a_stem_form_runs_only_its_seeds_and_each_equals_the_unforced_seed() {
    use pg_parse::morpher::{AllomorphFilter, TracedGenerateLimits};
    let grammar = std::sync::Arc::new(multi_allomorph_compound_grammar());
    let root = lex_entry_id(&grammar, "root");
    let nonhead = lex_entry_id(&grammar, "nonhead");
    let morpher = Morpher::new(grammar.clone(), 1_000);
    let limits = TracedGenerateLimits {
        work_limit: 1_000,
        timeout: None,
        max_seeds: 100,
        max_trace_nodes: None,
    };
    let run = |others: &[GenMorpheme], filter: &AllomorphFilter| {
        morpher.generate_words_traced_filtered(root, others, FeatureStruct::EMPTY, &limits, filter)
    };

    // One stem slot: forcing nonhead1 keeps the two seeds that use it, under their unforced keys.
    let one = [GenMorpheme::NonHead(nonhead)];
    let all = run(&one, &AllomorphFilter::default());
    assert_eq!(all.seeds.len(), 4);
    let forced = run(
        &one,
        &AllomorphFilter {
            root: None,
            others: vec![Some(vec![first_allomorph(&grammar, "nonhead")])],
        },
    );
    assert_eq!(forced.seed_choices, 2);
    for seed in &forced.seeds {
        let unforced = all
            .seeds
            .iter()
            .find(|s| s.seed_key == seed.seed_key)
            .unwrap();
        assert_eq!(seed, unforced, "a forced seed equals its unforced seed");
        assert_eq!(seed.items[1].shape.as_deref(), Some("mi"));
    }
    let surfaces: Vec<&str> = forced
        .seeds
        .iter()
        .flat_map(|s| s.surfaces.iter().map(|x| x.surface.as_str()))
        .collect();
    assert_eq!(surfaces, ["kami", "tami"]);

    // The forms of the stem together are the unforced run, seed keys and surfaces.
    let mut union: Vec<_> = grammar.entries[nonhead.0 as usize]
        .allomorphs
        .iter()
        .flat_map(|a| {
            run(
                &one,
                &AllomorphFilter {
                    root: None,
                    others: vec![Some(vec![a.id])],
                },
            )
            .seeds
        })
        .collect();
    union.sort_by(|a, b| a.seed_key.cmp(&b.seed_key));
    let mut expected = all.seeds.clone();
    expected.sort_by(|a, b| a.seed_key.cmp(&b.seed_key));
    assert_eq!(union, expected);

    // Two stem slots: a filter on slot 1 constrains the second morpheme, not the first.
    let two = [GenMorpheme::NonHead(nonhead), GenMorpheme::NonHead(nonhead)];
    let second = run(
        &two,
        &AllomorphFilter {
            root: None,
            others: vec![None, Some(vec![first_allomorph(&grammar, "nonhead")])],
        },
    );
    assert_eq!(second.seed_choices, 4, "half of the eight seeds");
    let shapes = |slot: usize| -> BTreeSet<String> {
        second
            .seeds
            .iter()
            .map(|s| s.items[slot].shape.clone().unwrap())
            .collect()
    };
    assert_eq!(shapes(2), BTreeSet::from(["mi".to_string()]));
    assert_eq!(
        shapes(1),
        BTreeSet::from(["mi".to_string(), "ni".to_string()]),
        "the unconstrained slot still varies"
    );
    let unforced_two = run(&two, &AllomorphFilter::default());
    for seed in &second.seeds {
        let unforced = unforced_two
            .seeds
            .iter()
            .find(|s| s.seed_key == seed.seed_key)
            .unwrap();
        assert_eq!(seed, unforced);
    }

    // The bounded path agrees: forcing the stem narrows the surface set.
    let bounded = morpher.generate_words_bounded_filtered(
        root,
        &one,
        FeatureStruct::EMPTY,
        &AllomorphFilter {
            root: None,
            others: vec![Some(vec![first_allomorph(&grammar, "nonhead")])],
        },
    );
    assert_eq!(bounded.surfaces, ["kami", "tami"]);
    assert_eq!(bounded.seed_choices, 2);
}
