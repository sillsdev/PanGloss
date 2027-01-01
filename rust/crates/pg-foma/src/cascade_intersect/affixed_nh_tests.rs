//! Differential (`Morpher` vs cascade screen) and planted-fault tests for affixed compound non-heads (#1658). Forms are invented.

use std::sync::Arc;

use pg_cascade::layer::ReduceCaps;
use pg_cascade::query::{with_query_screen, MarkSpec, QueryAnswer, QueryCaps};
use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::{BuildMeter, CascadeLayers, Tag};
use pg_grammar::model::{Grammar, MRuleId, MorphRuleDef};
use pg_parse::{Morpher, ParseOptions};

use super::build::{build_cascade, build_cascade_staged, TemplateStage};
use super::phon::OpCaps;
use super::query::{resolve, QueryObject, QuerySpec, KIND_AFFIX};
use super::zone::{AffixedFault, AFFIXED_FAULT};

const DATA: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../pg-parse/tests/data/compound-affixed-nonhead"
);

const INFLECT: &str = r#"inflectBeforeCompounding="true""#;
const DERIVE: &str = r#"deriveBeforeCompounding="true""#;
const BOTH: &str = r#"inflectBeforeCompounding="true" deriveBeforeCompounding="true""#;

struct FaultGuard;

impl FaultGuard {
    fn set(fault: AffixedFault) -> Self {
        AFFIXED_FAULT.with(|c| c.set(Some(fault)));
        FaultGuard
    }
}

impl Drop for FaultGuard {
    fn drop(&mut self) {
        AFFIXED_FAULT.with(|c| c.set(None));
    }
}

fn fixture(file: &str, attrs: &str) -> Grammar {
    let xml = std::fs::read_to_string(format!("{DATA}/{file}"))
        .unwrap_or_else(|e| panic!("read {file}: {e}"));
    let xml = xml.replace(
        r#"<CompoundingRule id="cr1""#,
        &format!(r#"<CompoundingRule id="cr1" {attrs}"#),
    );
    pg_grammar::load(&xml).unwrap_or_else(|e| panic!("load {file}: {e}"))
}

fn screen_of(layers: &CascadeLayers) -> Screen {
    let reduced = layers.screen_layers(ReduceCaps::default());
    Screen::new(&reduced.refs(), ScreenCaps::default())
}

fn build_screen(g: &Grammar) -> (CascadeLayers, Screen) {
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(g, false, &mut meter).expect("cascade builds");
    let screen = screen_of(&layers);
    (layers, screen)
}

fn encode(layers: &CascadeLayers, word: &str) -> Vec<u32> {
    word.chars()
        .map(|c| *layers.char_ids.get(&c).expect("char in alphabet"))
        .collect()
}

fn is_yes(layers: &CascadeLayers, screen: &mut Screen, word: &str) -> bool {
    let chars: Vec<u32> = match word
        .chars()
        .map(|c| layers.char_ids.get(&c).copied())
        .collect()
    {
        Some(c) => c,
        None => return false,
    };
    matches!(screen.screen(&chars), Screened::Yes)
}

fn is_yes_marked(layers: &CascadeLayers, word: &str, mark: &MarkSpec) -> bool {
    let chars = encode(layers, word);
    with_query_screen(&layers.layers, mark, QueryCaps::default(), |qs| {
        matches!(qs.answer(&chars), QueryAnswer::Maybe)
    })
}

fn parses(m: &Morpher, word: &str) -> bool {
    !m.parse_word_opts(word, &ParseOptions::default())
        .analyses
        .is_empty()
}

fn assert_sound_over(file: &str, attrs: &str, words: &[&str]) -> (usize, usize) {
    let g_parse = fixture(file, attrs);
    let g_screen = fixture(file, attrs);
    let m = Morpher::new(Arc::new(g_parse), usize::MAX);
    let (layers, mut screen) = build_screen(&g_screen);
    let mut parsed_count = 0;
    let mut no_count = 0;
    for &w in words {
        let p = parses(&m, w);
        let yes = is_yes(&layers, &mut screen, w);
        if p {
            parsed_count += 1;
            assert!(
                yes,
                "{file} ({attrs}): Morpher parses {w:?} but screen answered NO"
            );
        } else if !yes {
            no_count += 1;
        }
    }
    (parsed_count, no_count)
}

const SIX: [&str; 6] = [
    "mkal-mtum",
    "mtum-mkal",
    "mtum-mtum",
    "mtum-nsop",
    "nsop-mtum",
    "nsop-nsop",
];

#[test]
fn differential_compound_affixed_nonhead_fixtures_have_zero_false_no() {
    let words_txt = std::fs::read_to_string(format!("{DATA}/words.txt")).expect("words.txt");
    let mut base_words: Vec<&str> = words_txt.lines().filter(|l| !l.is_empty()).collect();
    base_words.extend([
        "zzzz",
        "mkal-ptos",
        "mkal-pmtum",
        "mkal-mptom",
        "mtum-pmtum",
    ]);

    for attrs in ["", INFLECT, DERIVE, BOTH] {
        let (parsed, rejected) = assert_sound_over("grammar.xml", attrs, &base_words);
        assert!(parsed > 0, "grammar.xml ({attrs}) should parse words");
        assert!(rejected > 0, "grammar.xml ({attrs}) should reject zzzz");
    }

    // grammar-genitive.xml: right-headed compounds with case=gen, stem name, and +^0 null genitive.
    let gen_words = [
        "baltok",
        "balstok",
        "dumtok",
        "dumartok",
        "saltok",
        "balstoki",
        "vornartok",
        "vardtok",
        "zzzz",
    ];
    for attrs in [INFLECT, BOTH] {
        let (parsed, rejected) = assert_sound_over("grammar-genitive.xml", attrs, &gen_words);
        assert!(parsed > 0, "grammar-genitive.xml ({attrs}) should parse");
        assert!(rejected > 0, "grammar-genitive.xml ({attrs}) should reject");
    }

    // grammar-derive.xml & grammar-derive-pos.xml (V -> N derivation on non-head).
    let derive_words = [
        "mkal-ptum",
        "mkal-ptos",
        "mkal-optum",
        "mkal-potum",
        "mkal-spkal",
        "mkal-opstum",
        "mtum-ptos",
        "zzzz",
    ];
    for attrs in [DERIVE, BOTH] {
        let (parsed, rejected) = assert_sound_over("grammar-derive.xml", attrs, &derive_words);
        assert!(parsed > 0, "grammar-derive.xml ({attrs})");
        assert!(rejected > 0, "grammar-derive.xml ({attrs})");
        let (parsed_pos, rejected_pos) =
            assert_sound_over("grammar-derive-pos.xml", attrs, &derive_words);
        assert!(parsed_pos > 0, "grammar-derive-pos.xml ({attrs})");
        assert!(rejected_pos > 0, "grammar-derive-pos.xml ({attrs})");
    }

    // grammar-null-affix.xml: null affixes ^0 on non-heads.
    let (parsed, rejected) = assert_sound_over("grammar-null-affix.xml", INFLECT, &base_words);
    assert!(parsed >= 6, "grammar-null-affix.xml should parse SIX");
    assert!(rejected > 0);

    // Remaining fixtures in compound-affixed-nonhead/ with words covering each fixture's derivations.
    let (parsed, rejected) = assert_sound_over(
        "grammar-template-tie.xml",
        BOTH,
        &["mkal-smtum", "mkal-mtum", "zzzz"],
    );
    assert!(parsed > 0, "grammar-template-tie.xml should parse");
    assert!(rejected > 0, "grammar-template-tie.xml should reject zzzz");
    let (parsed, rejected) = assert_sound_over("grammar-homophone.xml", BOTH, &base_words);
    assert!(parsed > 0, "grammar-homophone.xml should parse");
    assert!(rejected > 0, "grammar-homophone.xml should reject zzzz");
    let (parsed, rejected) = assert_sound_over(
        "grammar-derive-mpr.xml",
        BOTH,
        &["mkal-ptum", "mkal-otum", "mkal-tum", "zzzz"],
    );
    assert!(parsed > 0, "grammar-derive-mpr.xml should parse");
    assert!(rejected > 0, "grammar-derive-mpr.xml should reject zzzz");
}

#[test]
fn precision_rejects_unmatched_and_three_affix_words() {
    let g = fixture("grammar.xml", INFLECT);
    let (layers, mut screen) = build_screen(&g);
    // 3 prefix applications on the non-head exceeds the bound of 2 -> screen answers NO.
    assert!(!is_yes(&layers, &mut screen, "mkal-mmmtum"));
    assert!(!is_yes(&layers, &mut screen, "mkalntum"));
    assert!(is_yes(&layers, &mut screen, "mkal-mtum"));
    assert!(is_yes(&layers, &mut screen, "mkal-mmtum"));
}

#[test]
fn follow_non_head_names_catches_allowed_affix_rule_features() {
    let g = fixture("grammar-genitive.xml", INFLECT);
    let case_feat = g
        .syn_features
        .features
        .iter()
        .enumerate()
        .find(|(_, f)| f.name == "case")
        .map(|(i, _)| pg_featstruct::FeatId(i as u16))
        .expect("case feature");
    // `case=gen` is required by `gS`/`gAr`/`gZero` (non-final template), NOT by `cr1.non_head_required_syn_fs`.
    assert!(super::query::follow::non_head_names(&g, case_feat));
}

#[test]
fn bare_syn_fs_filter_fault_breaks_derive_pos() {
    let m = Morpher::new(
        Arc::new(fixture("grammar-derive-pos.xml", DERIVE)),
        usize::MAX,
    );
    assert!(
        parses(&m, "mkal-ptos"),
        "dV derives posV 'tos' -> posN for cr1"
    );
    let g = fixture("grammar-derive-pos.xml", DERIVE);
    let (layers, mut screen) = build_screen(&g);
    assert!(is_yes(&layers, &mut screen, "mkal-ptos"));
    // Planted fault: bare syn_fs pruning drops posV root 'tos' -> false NO.
    let _guard = FaultGuard::set(AffixedFault::BareSynFsFilter);
    let (layers_f, mut screen_f) = build_screen(&g);
    assert!(
        !is_yes(&layers_f, &mut screen_f, "mkal-ptos"),
        "BareSynFsFilter must cause a false NO on mkal-ptos"
    );
}

#[test]
fn depth_one_fault_breaks_two_affix_non_head() {
    let m = Morpher::new(Arc::new(fixture("grammar-derive.xml", DERIVE)), usize::MAX);
    assert!(
        parses(&m, "mkal-optum"),
        "2 derivational prefixes (d2 + d1) on non-head"
    );
    let g = fixture("grammar-derive.xml", DERIVE);
    let (layers, mut screen) = build_screen(&g);
    assert!(is_yes(&layers, &mut screen, "mkal-optum"));
    // Planted fault: depth 1 drops 2-affix non-head -> false NO.
    let _guard = FaultGuard::set(AffixedFault::DepthOne);
    let (layers_f, mut screen_f) = build_screen(&g);
    assert!(
        !is_yes(&layers_f, &mut screen_f, "mkal-optum"),
        "DepthOne must cause a false NO on mkal-optum"
    );
}

/// A 2-circumfix grammar where two applications emit `p = 2` prefix and `s = 2` suffix blocks on the non-head.
fn two_circumfix_grammar() -> Grammar {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>Circumfix2</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c4"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c5"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="cf cr1">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" deriveBeforeCompounding="true" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="cf" requiredPartsOfSpeech="posN" multipleApplication="2">
            <Name>cf</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_cf">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>p</PhoneticShape></InsertSegments><CopyFromInput index="st" /><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>CF</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="ekat" partOfSpeech="posN"><Allomorphs><Allomorph id="akat"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KAT</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    pg_grammar::load(xml).expect("load circumfix grammar")
}

#[test]
fn two_circumfix_non_head_is_sound_and_sum_cap_two_fault_breaks_it() {
    let m = Morpher::new(Arc::new(two_circumfix_grammar()), usize::MAX);
    assert!(parses(&m, "kat-ppkatss"), "2 circumfix applications");
    let g = two_circumfix_grammar();
    let (layers, mut screen) = build_screen(&g);
    assert!(is_yes(&layers, &mut screen, "kat-ppkatss"));
    // Planted fault: p + s <= 2 drops p=2, s=2 -> false NO.
    let _guard = FaultGuard::set(AffixedFault::SumCapTwo);
    let (layers_f, mut screen_f) = build_screen(&g);
    assert!(
        !is_yes(&layers_f, &mut screen_f, "kat-ppkatss"),
        "SumCapTwo must cause a false NO on kat-ppkatss"
    );
}

/// A 2-stratum grammar (#1701) with a stratum-0 root taking a stratum-1 non-final affix inside a stratum-1 compound.
fn two_stratum_grammar() -> Grammar {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>TwoStratum1701</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c4"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c5"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c6"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S0</Name>
        <LexicalEntries>
          <LexicalEntry id="etum" partOfSpeech="posN"><Allomorphs><Allomorph id="atum"><PhoneticShape>tum</PhoneticShape></Allomorph></Allomorphs><MorphemeId>TUM</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="cr1">
        <Name>S1</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" inflectBeforeCompounding="true" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="rcA" requiredPartsOfSpeech="posN">
            <Name>rcA</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rcA">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments><CopyFromInput index="st" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>CMPA</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="rOpt" requiredPartsOfSpeech="posN">
            <Name>rOpt</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rOpt">
                <MorphologicalInput><PhoneticSequence id="st_o"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st_o" /><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>OPT</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="posN"><Name>Main</Name><Slot morphologicalRules="rOpt" optional="true"><Name>Opt</Name></Slot></AffixTemplate>
          <AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rcA"><Name>NC.cmp</Name></Slot></AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="ekal" partOfSpeech="posN"><Allomorphs><Allomorph id="akal"><PhoneticShape>kal</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KAL</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    pg_grammar::load(xml).expect("load 2-stratum grammar")
}

#[test]
fn two_stratum_1701_affixed_non_head_is_sound_and_own_stratum_eq_fault_breaks_it() {
    let m = Morpher::new(Arc::new(two_stratum_grammar()), usize::MAX);
    assert!(
        parses(&m, "kal-mtum"),
        "S0 root 'tum' with S1 affix inside S1 compound"
    );
    let g = two_stratum_grammar();
    let (layers, mut screen) = build_screen(&g);
    assert!(is_yes(&layers, &mut screen, "kal-mtum"));
    assert!(!is_yes(&layers, &mut screen, "kal-mmmtum"));
    // Planted fault: own == stratum drops S0 root 'tum' -> false NO.
    let _guard = FaultGuard::set(AffixedFault::OwnStratumEq);
    let (layers_f, mut screen_f) = build_screen(&g);
    assert!(
        !is_yes(&layers_f, &mut screen_f, "kal-mtum"),
        "OwnStratumEq must cause a false NO on kal-mtum"
    );
}

#[test]
fn redup_linear_and_pass_zones_screen_affixed_non_heads_soundly() {
    // 1. Reduplication in non-final template.
    let redup_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>RedupNh</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="cr1">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" inflectBeforeCompounding="true" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="rRedup" requiredPartsOfSpeech="posN">
            <Name>rRedup</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rd">
                <MorphologicalInput>
                  <PhoneticSequence id="c"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>
                  <PhoneticSequence id="r"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="c" />
                  <CopyFromInput index="c" />
                  <CopyFromInput index="r" />
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>RD</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="rOpt" requiredPartsOfSpeech="posN">
            <Name>rOpt</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rOpt">
                <MorphologicalInput><PhoneticSequence id="st_o"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st_o" /><InsertSegments><PhoneticShape>t</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>OPT</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="posN"><Name>Main</Name><Slot morphologicalRules="rOpt" optional="true"><Name>Opt</Name></Slot></AffixTemplate>
          <AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rRedup"><Name>RD</Name></Slot></AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="ekat" partOfSpeech="posN"><Allomorphs><Allomorph id="akat"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KAT</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let m_rd = Morpher::new(
        Arc::new(pg_grammar::load(redup_xml).expect("load redup")),
        usize::MAX,
    );
    assert!(parses(&m_rd, "kat-kkat"));
    let g_rd = pg_grammar::load(redup_xml).expect("load redup");
    let (l_rd, mut s_rd) = build_screen(&g_rd);
    assert!(is_yes(&l_rd, &mut s_rd, "kat-kkat"));

    // 2. Linear (Ordered) stratum.
    let linear_xml = std::fs::read_to_string(format!("{DATA}/grammar.xml"))
        .expect("read")
        .replace(
            r#"morphologicalRuleOrder="unordered""#,
            r#"morphologicalRuleOrder="linear""#,
        )
        .replace(
            r#"<CompoundingRule id="cr1""#,
            r#"<CompoundingRule id="cr1" inflectBeforeCompounding="true""#,
        );
    let m_lin = Morpher::new(
        Arc::new(pg_grammar::load(&linear_xml).expect("load linear")),
        usize::MAX,
    );
    let g_lin = pg_grammar::load(&linear_xml).expect("load linear");
    let (l_lin, mut s_lin) = build_screen(&g_lin);
    let mut lin_parsed = 0;
    for w in SIX {
        if parses(&m_lin, w) {
            lin_parsed += 1;
            assert!(is_yes(&l_lin, &mut s_lin, w), "linear: false NO on {w}");
        }
    }
    assert!(
        lin_parsed > 0,
        "linear grammar should parse at least one word"
    );

    // 3. Unordered Pass zone (build_pass_zone via TemplateStage).
    let m_pass = Morpher::new(
        Arc::new(fixture("grammar-genitive.xml", INFLECT)),
        usize::MAX,
    );
    let g_pass = fixture("grammar-genitive.xml", INFLECT);
    let mut meter = BuildMeter::default_limits();
    let (l_pass, _) = build_cascade_staged(
        &g_pass,
        false,
        &mut meter,
        super::build::FOMA_BUILD_UNITS,
        OpCaps::SCREEN,
        Some(TemplateStage {
            required_slots: false,
        }),
    )
    .expect("pass-zone cascade builds");
    let mut s_pass = screen_of(&l_pass);
    let mut pass_parsed = 0;
    for w in [
        "baltok",
        "balstok",
        "dumtok",
        "dumartok",
        "saltok",
        "balstoki",
        "vornartok",
        "vardtok",
    ] {
        if parses(&m_pass, w) {
            pass_parsed += 1;
            assert!(is_yes(&l_pass, &mut s_pass, w), "pass: false NO on {w}");
        }
    }
    assert!(
        pass_parsed > 0,
        "pass-zone grammar should parse at least one word"
    );
}

#[test]
fn affix_tag_and_narrow_null_rules_mark_queries_and_planted_faults() {
    // Use `kal-mtum` so `rcA` cannot fire on the bare head `kal` and must come from the non-head's `P_{<=2}` arc.
    let g = fixture("grammar.xml", INFLECT);
    let rca_idx = g
        .mrules
        .iter()
        .position(
            |r| matches!(r, MorphRuleDef::AffixProcess(a) if a.name.as_deref() == Some("rcA")),
        )
        .expect("rcA rule");
    let mut mark = MarkSpec::default();
    mark.tags.insert(Tag::rule(rca_idx as u32));
    let (layers, _) = build_screen(&g);
    assert!(is_yes_marked(&layers, "kal-mtum", &mark));
    {
        let _guard = FaultGuard::set(AffixedFault::DropAffixTag);
        let (layers_f, _) = build_screen(&g);
        assert!(
            !is_yes_marked(&layers_f, "kal-mtum", &mark),
            "DropAffixTag must break non-head affix mark query"
        );
    }

    // Mixed-POS grammar (`posV` head, `posN` non-head, `posN`-only null suffix `rz1`) so `narrow_null_rules` fires.
    let mixed_null_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>MixedNullNh</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c4"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c5"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions><BoundaryDefinition id="bnull"><Representations><Representation>^0</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="cr1">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" inflectBeforeCompounding="true" headPartsOfSpeech="posV" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posV">
            <Name>VN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="rz1" requiredPartsOfSpeech="posN">
            <Name>rz1</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rz1">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st" /><InsertSegments><PhoneticShape>^0</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>Z1</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rz1"><Name>Z1</Name></Slot></AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="etum" partOfSpeech="posN"><Allomorphs><Allomorph id="atum"><PhoneticShape>tum</PhoneticShape></Allomorph></Allomorphs><MorphemeId>TUM</MorphemeId></LexicalEntry>
          <LexicalEntry id="etos" partOfSpeech="posV"><Allomorphs><Allomorph id="atos"><PhoneticShape>tos</PhoneticShape></Allomorph></Allomorphs><MorphemeId>TOS</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let m_null = Morpher::new(
        Arc::new(pg_grammar::load(mixed_null_xml).expect("load mixed null")),
        usize::MAX,
    );
    assert!(parses(&m_null, "tos-tum"));
    let mut g_null = pg_grammar::load(mixed_null_xml).expect("load mixed null");
    let rz1_morpheme = g_null
        .mrules
        .iter()
        .find_map(|r| match r {
            MorphRuleDef::AffixProcess(a) if a.name.as_deref() == Some("rz1") => Some(a.morpheme),
            _ => None,
        })
        .expect("rz1 morpheme");
    g_null.morphemes[rz1_morpheme.0 as usize].source_msa_guid = Some("guid-z1".to_string());
    let spec = QuerySpec {
        name: "rz1".to_string(),
        objects: vec![QueryObject {
            kind: KIND_AFFIX.to_string(),
            id: Some("guid-z1".to_string()),
            may_be_absent: false,
        }],
    };
    let (l_null, _) = build_screen(&g_null);
    let q = resolve(&g_null, &l_null.phonology, &spec);
    assert!(
        is_yes_marked(&l_null, "tos-tum", &q.mark),
        "null affix on non-head must pass mark query"
    );
    {
        let _guard = FaultGuard::set(AffixedFault::NarrowNullNoNonHead);
        let q_f = resolve(&g_null, &l_null.phonology, &spec);
        assert!(
            !is_yes_marked(&l_null, "tos-tum", &q_f.mark),
            "NarrowNullNoNonHead must break null-affix mark query on tos-tum"
        );
    }
}

#[test]
fn trie_cache_alias_fault_is_caught_by_shared_bare_and_affixed_rules() {
    // Two compounding rules (one bare, one affixed) sharing the same `after` / `to` / `lexicon`.
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>BareAndAffixed</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c4"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c5"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c6"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="crBare crAff">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="crBare" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>Bare</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <CompoundingRule id="crAff" inflectBeforeCompounding="true" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>Aff</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h1" /><InsertSegments><PhoneticShape>-</PhoneticShape></InsertSegments><CopyFromInput index="n1" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="rcA" requiredPartsOfSpeech="posN">
            <Name>rcA</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rcA">
                <MorphologicalInput><PhoneticSequence id="st"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments><CopyFromInput index="st" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>CMPA</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="rOpt" requiredPartsOfSpeech="posN">
            <Name>rOpt</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_rOpt">
                <MorphologicalInput><PhoneticSequence id="st_o"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="st_o" /><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>OPT</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="posN"><Name>Main</Name><Slot morphologicalRules="rOpt" optional="true"><Name>Opt</Name></Slot></AffixTemplate>
          <AffixTemplate requiredPartsOfSpeech="posN" final="false"><Name>Cmp</Name><Slot morphologicalRules="rcA"><Name>NC.cmp</Name></Slot></AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="ekal" partOfSpeech="posN"><Allomorphs><Allomorph id="akal"><PhoneticShape>kal</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KAL</MorphemeId></LexicalEntry>
          <LexicalEntry id="etum" partOfSpeech="posN"><Allomorphs><Allomorph id="atum"><PhoneticShape>tum</PhoneticShape></Allomorph></Allomorphs><MorphemeId>TUM</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let m = Morpher::new(
        Arc::new(pg_grammar::load(xml).expect("load bare+affixed")),
        usize::MAX,
    );
    assert!(parses(&m, "kal-mtum"));
    let g = pg_grammar::load(xml).expect("load bare+affixed");
    let cr_aff = g
        .mrules
        .iter()
        .position(|r| matches!(r, MorphRuleDef::Compounding(c) if c.xml_id == "crAff"))
        .expect("crAff");
    let mut mark = MarkSpec::default();
    mark.tags.insert(Tag::rule(MRuleId(cr_aff as u32).0));
    let (layers, mut screen) = build_screen(&g);
    assert!(is_yes(&layers, &mut screen, "kal-mtum"));
    assert!(is_yes_marked(&layers, "kal-mtum", &mark));
    // Planted fault: TrieCache aliases crAff onto crBare's bare trie -> false NO.
    let _guard = FaultGuard::set(AffixedFault::TrieCacheAlias);
    let (layers_f, mut screen_f) = build_screen(&g);
    assert!(
        !is_yes(&layers_f, &mut screen_f, "kal-mtum"),
        "TrieCacheAlias must cause a false NO on kal-mtum"
    );
}

#[test]
fn kasopta_depth_three_has_no_depth_two_reading_and_screen_matches() {
    // #2161 (Option A1): 3 non-head prefixes exceed MAX_AFFIXES = 2, so parse is depth-capped and screen answers `No`.
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput>
  <Language>
    <Name>DepthThreeProbeInvented</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="table1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c0"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c1"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c2"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c3"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c4"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c5"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1" morphologicalRuleOrder="unordered" morphologicalRules="cr1 dp do ds">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="cr1" deriveBeforeCompounding="true" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules>
              <CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="h0" /><CopyFromInput index="n0" /></MorphologicalOutput>
              </CompoundingSubrule>
            </CompoundingSubrules>
          </CompoundingRule>
          <MorphologicalRule id="dp" requiredPartsOfSpeech="posN">
            <Name>dp</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_dp">
                <MorphologicalInput><PhoneticSequence id="st_dp"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>p</PhoneticShape></InsertSegments><CopyFromInput index="st_dp" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>PREF_P</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="do" requiredPartsOfSpeech="posN">
            <Name>do</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_do">
                <MorphologicalInput><PhoneticSequence id="st_do"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>o</PhoneticShape></InsertSegments><CopyFromInput index="st_do" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>PREF_O</MorphemeId>
          </MorphologicalRule>
          <MorphologicalRule id="ds" requiredPartsOfSpeech="posN">
            <Name>ds</Name>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="s_ds">
                <MorphologicalInput><PhoneticSequence id="st_ds"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>s</PhoneticShape></InsertSegments><CopyFromInput index="st_ds" /></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <MorphemeId>PREF_S</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eka" partOfSpeech="posN"><Allomorphs><Allomorph id="aka"><PhoneticShape>ka</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KA</MorphemeId></LexicalEntry>
          <LexicalEntry id="eta" partOfSpeech="posN"><Allomorphs><Allomorph id="ata"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>TA</MorphemeId></LexicalEntry>
          <LexicalEntry id="ekata" partOfSpeech="posN"><Allomorphs><Allomorph id="akata"><PhoneticShape>kata</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KATA</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    let g = Arc::new(pg_grammar::load(xml).expect("load depth-3 probe grammar"));
    let m = Morpher::new(Arc::clone(&g), usize::MAX);
    let (layers, mut screen) = build_screen(&g);

    let kata = m.parse_word_opts("kata", &ParseOptions::default());
    assert!(!kata.analyses.is_empty(), "kata should parse");
    assert!(!kata.depth_capped, "kata should not hit depth cap");
    assert!(!kata.capped, "kata should not be capped");
    assert!(matches!(
        screen.screen(&encode(&layers, "kata")),
        Screened::Yes
    ));

    let kaopta = m.parse_word_opts("kaopta", &ParseOptions::default());
    assert!(
        !kaopta.analyses.is_empty(),
        "kaopta (depth-2 non-head) should parse"
    );
    assert!(!kaopta.depth_capped, "kaopta should not hit depth cap");
    assert!(!kaopta.capped, "kaopta should not be capped");
    assert!(matches!(
        screen.screen(&encode(&layers, "kaopta")),
        Screened::Yes
    ));

    let kasopta = m.parse_word_opts("kasopta", &ParseOptions::default());
    assert!(
        kasopta.analyses.is_empty(),
        "kasopta (depth-3 non-head) must have no depth-2 reading, got {:?}",
        kasopta.analyses
    );
    assert!(kasopta.depth_capped, "kasopta should probe depth 3");
    assert!(
        kasopta.capped,
        "kasopta currently sets capped with depth_capped"
    );
    assert!(
        matches!(screen.screen(&encode(&layers, "kasopta")), Screened::No),
        "depth-2 screen should reject kasopta with Screened::No"
    );
}
