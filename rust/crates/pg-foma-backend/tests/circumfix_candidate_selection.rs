//! Containment + order-independence tests for circumfix composite-mechanism precedence (C1/C2/C3).
//! See `docs/research/circumfix-composite-precedence-census.md`.

use pg_conformance_fixtures::SuiteCell;
use pg_foma::emit;
use pg_foma::peel::ReduplicationPeeler;
use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

/// The suite case holding the C1, C2 and C3 cells.
const SUITE_CASE: &str = "circumfix-infix-interior-action-precedence";

/// The suite folded the three single-purpose cases into one grammar; each is a cell with its own letters.
fn cell(suffix: &'static str, letters: &'static [(&'static str, &'static str)]) -> SuiteCell {
    SuiteCell {
        case: SUITE_CASE,
        suffix,
        letters,
    }
}

/// C1: a plain suffix then a circumfix allomorph of one rule.
fn load_c1() -> Grammar {
    cell(
        "non-first-allomorph",
        &[
            ("m", "j"),
            ("i", "g"),
            ("t", "p"),
            ("s", "o"),
            ("k", "h"),
            ("e", "f"),
            ("a", "d"),
            ("n", "l"),
        ],
    )
    .load_grammar()
}

/// C2: a circumfix whose allomorph also reduplicates.
fn load_c2() -> Grammar {
    cell("reduplication", &[]).load_grammar()
}

/// C2 with the retired ASCII letters written back into the cell's XML. It is the control for the `#[ignore]`d non-ASCII test below: the grammar is the same up to its letters.
fn load_c2_ascii() -> Grammar {
    let mut xml = cell("reduplication", &[]).load_grammar_xml();
    for (suite, ascii) in [
        ("\u{e0}", "t"),
        ("q", "a"),
        ("w", "m"),
        ("v", "k"),
        ("r", "e"),
        ("x", "n"),
    ] {
        xml = xml.replace(
            &format!("<Representation>{suite}</Representation>"),
            &format!("<Representation>{ascii}</Representation>"),
        );
    }
    for (suite, ascii) in [("vr", "ke"), ("qx", "an"), ("\u{e0}qw", "tam")] {
        xml = xml.replace(
            &format!("<PhoneticShape>{suite}</PhoneticShape>"),
            &format!("<PhoneticShape>{ascii}</PhoneticShape>"),
        );
    }
    pg_grammar::load(&xml).unwrap_or_else(|e| panic!("C2 ASCII twin failed to load: {e}"))
}

/// C3: a circumfix whose interior action is an infix.
fn load_c3() -> Grammar {
    cell("interior-action", &[]).load_grammar()
}

fn load(xml: &str) -> Grammar {
    pg_grammar::load(xml).unwrap_or_else(|e| panic!("fixture failed to load: {e}\n{xml}"))
}

/// Requires development proposals to retain an oracle analysis while production remains fail-closed.
fn assert_full_containment(g: &Grammar, surface: &str) {
    let (proposer, _) = pg_foma::analyzer::compile_proposer_unproven_with_profile(g);
    let mut proposer = proposer.expect("development-only proposer must compile");
    let morpher = Morpher::new(g.clone(), 2_000_000);
    let oracle = morpher.parse_word_opts(surface, &ParseOptions::default());
    assert!(
        !oracle.structured.is_empty(),
        "oracle word {surface:?} must parse against its own grammar -- oracle/parser \
         inconsistency, not a recall question"
    );
    let proposals = proposer.propose(surface);
    let any_reachable = oracle.structured.iter().any(|analysis| {
        proposals.iter().any(|candidate| {
            candidate
                .morphemes
                .iter()
                .map(|morpheme| morpheme.0)
                .eq(analysis.morpheme_ids.iter().copied())
                && candidate.root_index == analysis.root_morpheme_index
        })
    });
    assert!(
        any_reachable,
        "{surface:?} must be reachable with its own real tag sequence -- the census gap this \
         fixture pins is not closed"
    );
}

// C1: the non-first-allomorph cell.

#[test]
fn non_first_allomorph_circumfix_recall_parity() {
    let g = load_c1();
    // Allomorph 0 (ordinary suffix): over-inclusion once the rule is admitted must stay harmless.
    assert_full_containment(&g, "jgpo");
    // Allomorph 1 (circumfix, declared SECOND): the load-bearing census C1 case.
    assert_full_containment(&g, "hfjgpdl");
}

/// The same rule shape as the staged fixture above, inline so the order-independence variant below can swap the two allomorphs.
const SUFFIX_THEN_CIRCUMFIX_XML: &str = r#"<HermitCrabInput><Language><Name>OrderSuffixThenCircumfix</Name>
  <PartsOfSpeech><PartOfSpeech id="posRoot"><Name>root</Name></PartOfSpeech></PartsOfSpeech>
  <CharacterDefinitionTable id="t1"><Name>Main</Name>
    <SegmentDefinitions>
      <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
    </SegmentDefinitions>
  </CharacterDefinitionTable>
  <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
  <Strata>
    <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrMixed">
      <Name>Main</Name>
      <MorphologicalRuleDefinitions>
        <MorphologicalRule id="mrMixed" requiredPartsOfSpeech="posRoot" outputPartOfSpeech="posRoot">
          <Name>mixed</Name>
          <MorphologicalSubrules>
            <MorphologicalSubrule id="subSuffix">
              <MorphologicalInput><PhoneticSequence id="stemA"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="stemA" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule>
            <MorphologicalSubrule id="subCircum">
              <MorphologicalInput><PhoneticSequence id="stemB"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><InsertSegments><PhoneticShape>ke</PhoneticShape></InsertSegments><CopyFromInput index="stemB" /><InsertSegments><PhoneticShape>an</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule>
          </MorphologicalSubrules>
          <MorphemeId>MIXED</MorphemeId>
        </MorphologicalRule>
      </MorphologicalRuleDefinitions>
      <LexicalEntries>
        <LexicalEntry id="eRoot" partOfSpeech="posRoot">
          <Allomorphs><Allomorph id="aRoot"><PhoneticShape>mit</PhoneticShape></Allomorph></Allomorphs>
          <MorphemeId>ROOT</MorphemeId>
        </LexicalEntry>
      </LexicalEntries>
    </Stratum>
  </Strata>
</Language></HermitCrabInput>"#;

/// Identical rule to `SUFFIX_THEN_CIRCUMFIX_XML` with the two allomorphs swapped; both orders must now select identically.
const CIRCUMFIX_THEN_SUFFIX_XML: &str = r#"<HermitCrabInput><Language><Name>OrderCircumfixThenSuffix</Name>
  <PartsOfSpeech><PartOfSpeech id="posRoot"><Name>root</Name></PartOfSpeech></PartsOfSpeech>
  <CharacterDefinitionTable id="t1"><Name>Main</Name>
    <SegmentDefinitions>
      <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
    </SegmentDefinitions>
  </CharacterDefinitionTable>
  <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
  <Strata>
    <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrMixed">
      <Name>Main</Name>
      <MorphologicalRuleDefinitions>
        <MorphologicalRule id="mrMixed" requiredPartsOfSpeech="posRoot" outputPartOfSpeech="posRoot">
          <Name>mixed</Name>
          <MorphologicalSubrules>
            <MorphologicalSubrule id="subCircum">
              <MorphologicalInput><PhoneticSequence id="stemB"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><InsertSegments><PhoneticShape>ke</PhoneticShape></InsertSegments><CopyFromInput index="stemB" /><InsertSegments><PhoneticShape>an</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule>
            <MorphologicalSubrule id="subSuffix">
              <MorphologicalInput><PhoneticSequence id="stemA"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="stemA" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule>
          </MorphologicalSubrules>
          <MorphemeId>MIXED</MorphemeId>
        </MorphologicalRule>
      </MorphologicalRuleDefinitions>
      <LexicalEntries>
        <LexicalEntry id="eRoot" partOfSpeech="posRoot">
          <Allomorphs><Allomorph id="aRoot"><PhoneticShape>mit</PhoneticShape></Allomorph></Allomorphs>
          <MorphemeId>ROOT</MorphemeId>
        </LexicalEntry>
      </LexicalEntries>
    </Stratum>
  </Strata>
</Language></HermitCrabInput>"#;

#[test]
fn circumfix_allomorph_selection_is_order_independent() {
    let g_a = load(SUFFIX_THEN_CIRCUMFIX_XML);
    let g_b = load(CIRCUMFIX_THEN_SUFFIX_XML);

    let diag_a = emit::composite_candidate_rules(&g_a);
    let diag_b = emit::composite_candidate_rules(&g_b);
    assert_eq!(
        diag_a.structural_candidate_count, 1,
        "order A (suffix declared first) must admit mrMixed as a structural candidate"
    );
    assert_eq!(
        diag_b.structural_candidate_count, 1,
        "order B (circumfix declared first) must admit mrMixed as a structural candidate"
    );
    assert_eq!(
        diag_a.structural_candidate_count, diag_b.structural_candidate_count,
        "declaration order of mrMixed's two allomorphs must not change whether the rule is \
         selected as a structural candidate -- this is the invariant census C1's bug violated"
    );

    // Not just the counter: full proposer-to-confirm containment in both declaration orders.
    assert_full_containment(&g_a, "kemitan");
    assert_full_containment(&g_b, "kemitan");
}

// C3: the interior-action cell.

#[test]
fn circumfix_infix_interior_action_recall_parity() {
    let g = load_c3();
    assert_full_containment(&g, "kebzatan");
}

/// The ownership-handoff check: once the allomorph reclassifies `CircumfixPrefix`, `crate::preexpand` must drop it cleanly.
/// See `docs/research/circumfix-composite-precedence-census.md`.
#[test]
fn circumfix_infix_ownership_handoff_is_clean() {
    let g = load_c3();
    let diag = emit::composite_candidate_rules(&g);
    assert!(
        diag.preexpand_candidates.is_empty(),
        "mrCircInfix must NOT be claimed by crate::preexpand's own candidate set once it \
         classifies CircumfixPrefix (Infix's old claim must be relinquished): {:?}",
        diag.preexpand_candidates
    );
    assert_eq!(
        diag.structural_candidate_count, 1,
        "the cell's circumfix rule must be exactly one structural-composite candidate"
    );
}

// C2: the reduplication cell.

/// The ASCII twin of `circumfix_reduplication_recall_parity`: the same cell in the retired ASCII letters passes, so the failure of the non-ASCII test is the letters (#608).
#[test]
fn circumfix_reduplication_recall_parity_ascii_twin() {
    let g = load_c2_ascii();
    assert_full_containment(&g, "ketamtaman");
}

#[test]
#[ignore = "sillsdev/PanGloss#608: the proposer misses this cell's non-ASCII spelling; broken until that issue is fixed"]
fn circumfix_reduplication_recall_parity() {
    let g = load_c2();
    assert_full_containment(&g, "vr\u{e0}qw\u{e0}qwqx");
}

/// The ownership-handoff check for the other direction: `crate::peel::ReduplicationPeeler` must relinquish the rule entirely, not merely stop preferring it.
/// See `docs/research/circumfix-composite-precedence-census.md`.
#[test]
fn peel_relinquishes_circumfix_reduplication_cleanly() {
    let g = load_c2();
    let peeler = ReduplicationPeeler::new(&g);
    assert!(
        !peeler.has_redup_rules(),
        "mrCircRedup must NOT be classified as a reduplication rule by \
         crate::peel::ReduplicationPeeler once its allomorph reclassifies CircumfixPrefix -- the \
         peel's one-sided scan kinds cannot recall a genuine wrap-both-sides-plus-reduplication \
         surface, so it must relinquish this rule entirely, not merely stop being preferred"
    );

    let diag = emit::composite_candidate_rules(&g);
    assert_eq!(
        diag.structural_candidate_count, 1,
        "the cell's circumfix rule must be exactly one structural-composite candidate"
    );
}

/// A required pin: C1's and C3's selection outcomes must be unperturbed by the C2 fix.
#[test]
fn c1_and_c3_selection_is_unperturbed_by_the_c2_fix() {
    // C1: the circumfix allomorph must still be selected and the plain-suffix one still harmless.
    let g_c1 = load_c1();
    let diag_c1 = emit::composite_candidate_rules(&g_c1);
    assert_eq!(
        diag_c1.structural_candidate_count, 1,
        "C2's fix must not change C1's own structural-candidate selection count"
    );
    assert_full_containment(&g_c1, "jgpo");
    assert_full_containment(&g_c1, "hfjgpdl");

    // C3: still `CircumfixPrefix`, still handed off cleanly away from `crate::preexpand`.
    let g_c3 = load_c3();
    let diag_c3 = emit::composite_candidate_rules(&g_c3);
    assert!(
        diag_c3.preexpand_candidates.is_empty(),
        "C2's fix must not resurrect mrCircInfix in crate::preexpand's own candidate set: {:?}",
        diag_c3.preexpand_candidates
    );
    assert_eq!(
        diag_c3.structural_candidate_count, 1,
        "C2's fix must not change C3's own structural-candidate selection count"
    );
    assert_full_containment(&g_c3, "kebzatan");
}
