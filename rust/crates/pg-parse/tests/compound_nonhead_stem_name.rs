//! A compound non-head root's required stem name is not enforced; its excluded stem names answer to its own features (machine#663, divergence 142).

use pg_conformance_fixtures::require_fixture;
use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};

/// The suite's own grammar (it carries MON, TAV and PEM) plus a pattern entry for the guessing test, which the suite lacks.
fn grammar_xml() -> String {
    let path = require_fixture("edge-cases", "compound-nonhead-stem-name").grammar_path();
    let xml = std::fs::read_to_string(path).expect("read fixture grammar");
    assert!(
        xml.contains("tavllu"),
        "the pinned suite must carry the TAV entry"
    );
    if xml.contains("id=\"ePat\"") {
        return xml;
    }
    let pattern = "<LexicalEntry id=\"ePat\"><Allomorphs><Allomorph id=\"aPat\" stemName=\"snIll\"><PhoneticShape>p[Any]*</PhoneticShape></Allomorph></Allomorphs><Gloss>pat</Gloss></LexicalEntry>\n          ";
    let at = "<LexicalEntry id=\"eK\"";
    assert!(xml.contains(at));
    xml.replacen(at, &format!("{pattern}{at}"), 1)
}

fn readings(morpher: &Morpher, word: &str) -> usize {
    let sig = morpher.parse_word(word).signature();
    if sig.is_empty() || sig == "-" {
        0
    } else {
        sig.split(';').count()
    }
}

fn signatures(morpher: &Morpher, word: &str) -> String {
    morpher.parse_word(word).signature()
}

#[test]
fn nonhead_default_allomorph_survives_the_heads_case_and_required_stem_name_is_waived() {
    let grammar = std::sync::Arc::new(load(&grammar_xml()).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    // Excluded direction: non-head LST under an illative head. The default `dan` is no longer excluded by the head's case=ill (hc.dll: no parse).
    assert!(readings(&morpher, "dangilii") > 0, "dangilii");
    // Required direction: the stem-named `da` fits an illative head's case (in snIll's region) with or without waiving, as in hc.dll.
    assert!(readings(&morpher, "dagilii") > 0, "dagilii");
    // Required direction, head outside the region (a Sg Nom head): `da` is not required-matched for a non-head, so it parses (hc.dll: no parse).
    assert!(readings(&morpher, "dagilma") > 0, "dagilma");
    // Controls unchanged.
    assert!(readings(&morpher, "dangilma") > 0, "dangilma");
    assert!(readings(&morpher, "korgilii") > 0, "korgilii");
}

#[test]
fn oblique_first_member_parses_under_every_head_cell() {
    let grammar = std::sync::Arc::new(load(&grammar_xml()).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    // The oblique stem `tavllu` before a head cell inside snIll's region (illative) and before one outside it (the feature-less cell), .
    assert!(readings(&morpher, "tavllupemraii") > 0, "ill head");
    assert!(readings(&morpher, "tavllupemrama") > 0, "plain head");
    // The default shape is not excluded by the head's case either .
    assert!(readings(&morpher, "tavlupemraii") > 0, "default, ill head");
    assert!(
        readings(&morpher, "tavlupemrama") > 0,
        "default, plain head"
    );
}

#[test]
fn nonhead_readings_are_one_per_surface_allomorph() {
    let grammar = std::sync::Arc::new(load(&grammar_xml()).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    // `tavllu` and `tavlu` are different surface shapes, so waiving the required match gives each word exactly the readings it had for its own allomorph (no twin from the other shape).
    let a = signatures(&morpher, "tavllupemrama");
    let b = signatures(&morpher, "tavlupemrama");
    assert_eq!(
        a.matches("TAV").count(),
        b.matches("TAV").count(),
        "{a} / {b}"
    );
}

#[test]
fn head_root_stem_names_are_still_enforced() {
    let grammar = std::sync::Arc::new(load(&grammar_xml()).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    // A head root is checked against the whole word: `mon` is excluded by case=ill, `mo` is required by it.
    assert_eq!(readings(&morpher, "kormonii"), 0, "kormonii");
    assert!(readings(&morpher, "kormoii") > 0, "kormoii");
    assert_eq!(readings(&morpher, "kormoma"), 0, "kormoma");
    assert!(readings(&morpher, "kormonma") > 0, "kormonma");
}

#[test]
fn guessed_head_root_keeps_the_whole_word_required_match() {
    let grammar = std::sync::Arc::new(load(&grammar_xml()).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    let guess = ParseOptions::default().with_guess_only(true);
    // The guessed root `pdda` is a head, so its stem-named pattern allomorph is required-matched against the whole word: only the illative word fits snIll.
    let n = |w: &str| morpher.parse_word_opts(w, &guess).analyses.len();
    assert!(n("pddaii") > 0, "pddaii");
    assert_eq!(n("pddama"), 0, "pddama");
}

/// Invented entries, each with allomorphs whose free fluctuation a conditioned one breaks, so the disjunctive re-check compares them (PanGloss#1819). Stem name snX is second=yes, snY is yes or no; heads PEM (unstated), PUL (yes), POL (no). SAF: `sof` (snX), `sof` / _n, `saf`. BUR: `bur`, `bor` / _n, `bir` (snX). GOD: `bad` (snX, / _p), `bid` (snX), `bud`. NOD: `nad` / _p, `nid` (snX), `nud`. ROD: `rad` (snX), `rod` / _n, `rid` (snY), `rud`. KEL: `kel` (snY), `kil` (snY, / _n), `kol` (snX).
const RECHECK: &str = r#"<HermitCrabInput>
  <Language>
    <Name>CompoundNonheadStemNameRecheck</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>n</Name></PartOfSpeech></PartsOfSpeech>
    <HeadFeatures><SymbolicFeature id="featSecond"><Name>second</Name><Symbols><Symbol id="symYes">yes</Symbol><Symbol id="symNo">no</Symbol></Symbols></SymbolicFeature></HeadFeatures>
    <StemNames>
<StemName id="snX" partsOfSpeech="posN"><Name>second</Name><Regions><Region><AssignedHeadFeatures><FeatureValue feature="featSecond" symbolValues="symYes" /></AssignedHeadFeatures></Region></Regions></StemName>
<StemName id="snY" partsOfSpeech="posN"><Name>both</Name><Regions><Region><AssignedHeadFeatures><FeatureValue feature="featSecond" symbolValues="symYes" /></AssignedHeadFeatures></Region><Region><AssignedHeadFeatures><FeatureValue feature="featSecond" symbolValues="symNo" /></AssignedHeadFeatures></Region></Regions></StemName></StemNames>
    <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
<SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cb"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="ce"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cf"><Representations><Representation>f</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="ci"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="ck"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cl"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cm"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cn"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="co"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cr"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cd"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cs"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cu"><Representations><Representation>u</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="crN">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <CompoundingRule id="crN" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN">
            <Name>NN</Name>
            <CompoundingSubrules><CompoundingSubrule>
              <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
              <NonHeadMorphologicalInput><PhoneticSequence id="nh"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="nh" /><CopyFromInput index="h" /></MorphologicalOutput>
            </CompoundingSubrule></CompoundingSubrules>
          </CompoundingRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
<LexicalEntry id="eA" partOfSpeech="posN"><Allomorphs><Allomorph id="aS" stemName="snX"><PhoneticShape>sof</PhoneticShape></Allomorph><Allomorph id="aC"><PhoneticShape>sof</PhoneticShape><RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segments><PhoneticShape>n</PhoneticShape></Segments></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments></Allomorph><Allomorph id="aD"><PhoneticShape>saf</PhoneticShape></Allomorph></Allomorphs><MorphemeId>SAF</MorphemeId><Gloss>saf</Gloss></LexicalEntry>
<LexicalEntry id="eB" partOfSpeech="posN"><Allomorphs><Allomorph id="bD"><PhoneticShape>bur</PhoneticShape></Allomorph><Allomorph id="bC"><PhoneticShape>bor</PhoneticShape><RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segments><PhoneticShape>n</PhoneticShape></Segments></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments></Allomorph><Allomorph id="bS" stemName="snX"><PhoneticShape>bir</PhoneticShape></Allomorph></Allomorphs><MorphemeId>BUR</MorphemeId><Gloss>bur</Gloss></LexicalEntry>
<LexicalEntry id="eH" partOfSpeech="posN"><Allomorphs><Allomorph id="aH"><PhoneticShape>pem</PhoneticShape></Allomorph></Allomorphs><MorphemeId>PEM</MorphemeId><Gloss>pem</Gloss></LexicalEntry>
<LexicalEntry id="eK" partOfSpeech="posN"><Allomorphs><Allomorph id="aK"><PhoneticShape>pul</PhoneticShape></Allomorph></Allomorphs><AssignedHeadFeatures><FeatureValue feature="featSecond" symbolValues="symYes" /></AssignedHeadFeatures><MorphemeId>PUL</MorphemeId><Gloss>pul</Gloss></LexicalEntry>
<LexicalEntry id="god" partOfSpeech="posN"><Allomorphs><Allomorph id="god0" stemName="snX"><PhoneticShape>bad</PhoneticShape><RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segments><PhoneticShape>p</PhoneticShape></Segments></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments></Allomorph><Allomorph id="god1" stemName="snX"><PhoneticShape>bid</PhoneticShape></Allomorph><Allomorph id="god2"><PhoneticShape>bud</PhoneticShape></Allomorph></Allomorphs><MorphemeId>GOD</MorphemeId><Gloss>god</Gloss></LexicalEntry>
<LexicalEntry id="nod" partOfSpeech="posN"><Allomorphs><Allomorph id="nod0"><PhoneticShape>nad</PhoneticShape><RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segments><PhoneticShape>p</PhoneticShape></Segments></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments></Allomorph><Allomorph id="nod1" stemName="snX"><PhoneticShape>nid</PhoneticShape></Allomorph><Allomorph id="nod2"><PhoneticShape>nud</PhoneticShape></Allomorph></Allomorphs><MorphemeId>NOD</MorphemeId><Gloss>nod</Gloss></LexicalEntry>
<LexicalEntry id="rod" partOfSpeech="posN"><Allomorphs><Allomorph id="rod0" stemName="snX"><PhoneticShape>rad</PhoneticShape></Allomorph><Allomorph id="rod1"><PhoneticShape>rod</PhoneticShape><RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segments><PhoneticShape>n</PhoneticShape></Segments></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments></Allomorph><Allomorph id="rod2" stemName="snY"><PhoneticShape>rid</PhoneticShape></Allomorph><Allomorph id="rod3"><PhoneticShape>rud</PhoneticShape></Allomorph></Allomorphs><MorphemeId>ROD</MorphemeId><Gloss>rod</Gloss></LexicalEntry>
<LexicalEntry id="kel" partOfSpeech="posN"><Allomorphs><Allomorph id="kel0" stemName="snY"><PhoneticShape>kel</PhoneticShape></Allomorph><Allomorph id="kel1" stemName="snY"><PhoneticShape>kil</PhoneticShape><RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segments><PhoneticShape>n</PhoneticShape></Segments></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments></Allomorph><Allomorph id="kel2" stemName="snX"><PhoneticShape>kol</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KEL</MorphemeId><Gloss>kel</Gloss></LexicalEntry>
<LexicalEntry id="pol" partOfSpeech="posN"><Allomorphs><Allomorph id="pol0"><PhoneticShape>pol</PhoneticShape></Allomorph></Allomorphs><AssignedHeadFeatures><FeatureValue feature="featSecond" symbolValues="symNo" /></AssignedHeadFeatures><MorphemeId>POL</MorphemeId><Gloss>pol</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

/// The first member is bare, so nothing is known about it: each row is the stem, and whether it parses before each head.
fn assert_first_member(entry: &str, stems: &[(&str, bool)]) {
    let grammar = std::sync::Arc::new(load(RECHECK).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    for &(stem, parses) in stems {
        for head in ["pem", "pul", "pol"] {
            let word = format!("{stem}{head}");
            let expected = if parses {
                format!("{entry}+{}|{word}", head.to_uppercase())
            } else {
                "-".to_string()
            };
            assert_eq!(signatures(&morpher, &word), expected, "{word}");
        }
    }
}

#[test]
fn a_default_listed_after_a_stem_named_allomorph_is_not_blocked_on_unstated_features() {
    assert_first_member("SAF", &[("saf", true), ("sof", true)]);
}

#[test]
fn a_default_listed_before_a_stem_named_allomorph_never_blocks_it() {
    assert_first_member("BUR", &[("bur", true), ("bir", true)]);
}

#[test]
fn an_allomorph_without_a_stem_name_never_blocks_a_stem_named_one_even_where_it_fits() {
    assert_first_member("NOD", &[("nad", true), ("nid", true), ("nud", false)]);
}

#[test]
fn the_same_stem_name_blocks_where_the_earlier_environment_holds() {
    assert_first_member("GOD", &[("bad", true), ("bid", false), ("bud", true)]);
}

#[test]
fn a_stem_name_that_covers_more_is_not_blocked_by_a_narrower_one() {
    assert_first_member("ROD", &[("rad", true), ("rid", true), ("rud", true)]);
}

#[test]
fn a_different_stem_name_blocks_where_its_regions_cover_the_later_ones() {
    assert_first_member("KEL", &[("kel", true), ("kil", false), ("kol", false)]);
}

#[test]
fn a_plain_word_still_needs_the_region_for_a_stem_named_allomorph() {
    let grammar = std::sync::Arc::new(load(RECHECK).expect("load grammar"));
    let morpher = Morpher::new(grammar.clone(), usize::MAX);
    for (word, count) in [("saf", 1), ("sof", 0), ("bur", 1), ("bir", 0)] {
        assert_eq!(readings(&morpher, word), count, "{word}");
    }
}
