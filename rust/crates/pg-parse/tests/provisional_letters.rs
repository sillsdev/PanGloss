//! Distinct provisional letters stay apart in root lookup, overlay lookup, and surface matching.

use std::sync::Arc;

use pg_grammar::model::{Grammar, StratumId};
use pg_parse::{AnalysisProvenance, Morpher, RootAuthority, SuppliedRoot, SuppliedRootOverlay};

fn build_grammar(with_rule: bool) -> Grammar {
    let rule_def = if with_rule {
        r#"<PhonologicalRule id="prSim" multipleApplicationOrder="simultaneous">
             <Name>nasalize</Name>
             <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncV" /></PhoneticSequence></PhoneticInput>
             <PhonologicalSubrules><PhonologicalSubrule>
               <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncNas" /></PhoneticSequence></PhoneticOutput>
             </PhonologicalSubrule></PhonologicalSubrules>
           </PhonologicalRule>"#
    } else {
        ""
    };
    let rule_ref = if with_rule {
        r#" phonologicalRules="prSim""#
    } else {
        ""
    };
    let xml = format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ProvisionalStrRep</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="fVoc"><Name>voc</Name><Symbols><Symbol id="vocP">+</Symbol><Symbol id="vocM">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="fNas"><Name>nas</Name><Symbols><Symbol id="nasP">+</Symbol><Symbol id="nasM">-</Symbol></Symbols></SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cp"><Representations><Representation>p</Representation></Representations>
          <FeatureValue feature="fVoc" symbolValues="vocM" />
          <FeatureValue feature="fNas" symbolValues="nasM" />
        </SegmentDefinition>
        <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="fVoc" symbolValues="vocP" />
          <FeatureValue feature="fNas" symbolValues="nasM" />
        </SegmentDefinition>
        <SegmentDefinition id="ce"><Representations><Representation>e</Representation></Representations>
          <FeatureValue feature="fVoc" symbolValues="vocP" />
          <FeatureValue feature="fNas" symbolValues="nasP" />
        </SegmentDefinition>
        <SegmentDefinition id="cq"><Representations><Representation>q</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cg"><Representations><Representation>g</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncV"><Name>V</Name><FeatureValue feature="fVoc" symbolValues="vocP" /></FeatureNaturalClass>
      <FeatureNaturalClass id="ncNas"><Name>Nas</Name><FeatureValue feature="fNas" symbolValues="nasP" /></FeatureNaturalClass>
    </NaturalClasses>
    <PhonologicalRuleDefinitions>{rule_def}</PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"{rule_ref}>
        <Name>S0</Name>
        <LexicalEntries>
          <LexicalEntry id="ePap" partOfSpeech="posN"><Allomorphs><Allomorph id="aPap"><PhoneticShape>pap</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R_pap</MorphemeId></LexicalEntry>
          <LexicalEntry id="ePqp" partOfSpeech="posN"><Allomorphs><Allomorph id="aPqp"><PhoneticShape>pqp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R_pqp</MorphemeId></LexicalEntry>
          <LexicalEntry id="ePgp" partOfSpeech="posN"><Allomorphs><Allomorph id="aPgp"><PhoneticShape>pgp</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R_pgp</MorphemeId></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
    );
    let mut grammar = pg_grammar::load(&xml).expect("provisional grammar loads");
    let q = grammar.char_tables[0].lookup_nfd("q").expect("q");
    let g = grammar.char_tables[0].lookup_nfd("g").expect("g");
    grammar.char_tables[0].mark_provisional(q);
    grammar.char_tables[0].mark_provisional(g);
    grammar
}

fn morphs(morpher: &Morpher, word: &str) -> Vec<String> {
    let mut ids: Vec<String> = morpher
        .parse_word(word)
        .analyses
        .into_iter()
        .map(|(ids, _)| ids)
        .collect();
    ids.sort();
    ids
}

#[test]
fn two_distinct_provisional_letters_stay_distinct() {
    let morpher = Morpher::new(Arc::new(build_grammar(false)), usize::MAX);
    assert_eq!(morphs(&morpher, "pqp"), vec!["R_pqp"]);
    assert_eq!(morphs(&morpher, "pgp"), vec!["R_pgp"]);
}

#[test]
fn a_provisional_letter_is_not_read_as_a_featured_segment_after_resynthesis() {
    let plain = Morpher::new(Arc::new(build_grammar(false)), usize::MAX);
    assert_eq!(morphs(&plain, "pap"), vec!["R_pap"]);
    assert_eq!(morphs(&plain, "pqp"), vec!["R_pqp"]);

    let ruled = Morpher::new(Arc::new(build_grammar(true)), usize::MAX);
    assert!(morphs(&ruled, "pap").is_empty());
    assert_eq!(morphs(&ruled, "pep"), vec!["R_pap"]);
    assert_eq!(morphs(&ruled, "pqp"), vec!["R_pqp"]);
    assert_eq!(morphs(&ruled, "pgp"), vec!["R_pgp"]);
}

#[test]
fn overlay_keeps_distinct_provisional_letters_apart() {
    let grammar = Arc::new(build_grammar(false));
    let like = &grammar.entries[0];
    let make = |id: &str, spelling: &str| SuppliedRoot {
        entry_id: id.into(),
        realization_id: format!("{id}:r"),
        lexical_spelling: spelling.into(),
        gloss: id.into(),
        syn_fs: grammar.fs_interner.get(like.syn_fs).clone(),
        mpr: like.mpr.clone(),
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let overlay = Arc::new(
        SuppliedRootOverlay::build(&grammar, vec![make("ov_pqp", "pqp"), make("ov_pgp", "pgp")])
            .expect("overlay builds"),
    );
    let morpher = Morpher::new_with_overlay(grammar, usize::MAX, overlay);
    let supplied_ids = |word: &str| -> Vec<String> {
        let mut ids: Vec<String> = morpher
            .parse_word(word)
            .structured
            .into_iter()
            .filter_map(|a| match a.provenance {
                AnalysisProvenance::Supplied { entry_id } => Some(entry_id),
                _ => None,
            })
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(supplied_ids("pqp"), vec!["ov_pqp"]);
    assert_eq!(supplied_ids("pgp"), vec!["ov_pgp"]);
}
