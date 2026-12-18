use super::*;
use crate::guess::WildcardGuess;
use crate::{RootAuthority, SuppliedRoot, SuppliedRootOverlay};
use pg_featstruct::FeatureStruct;
use pg_rules::shape_feat::segment_with_features;

fn applicability_grammar() -> Arc<Grammar> {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ApplicabilityProbe</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t">
      <Name>T</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t">
        <Name>S0</Name>
        <LexicalEntries>
          <LexicalEntry id="grammar-n" partOfSpeech="posN">
            <Gloss>grammar-n</Gloss>
            <Allomorphs><Allomorph id="grammar-n-a"><PhoneticShape>ab</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
          <LexicalEntry id="exemplar-v" partOfSpeech="posV">
            <Gloss>exemplar-v</Gloss>
            <Allomorphs><Allomorph id="exemplar-v-a"><PhoneticShape>c</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
      <Stratum characterDefinitionTable="t">
        <Name>S1</Name>
        <LexicalEntries />
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
    Arc::new(pg_grammar::load(xml).expect("applicability probe grammar loads"))
}

#[test]
fn wildcard_and_supplied_root_of_same_class_are_admitted_for_exact_same_analysis_words() {
    let g = applicability_grammar();
    let noun_entry = g
        .entries
        .iter()
        .find(|e| e.authored_id == "grammar-n")
        .unwrap();
    let verb_entry = g
        .entries
        .iter()
        .find(|e| e.authored_id == "exemplar-v")
        .unwrap();
    let grammar_n_allo = noun_entry.allomorphs[0].id;
    let noun_fs = g.fs_interner.get(noun_entry.syn_fs).clone();
    let verb_fs = g.fs_interner.get(verb_entry.syn_fs).clone();

    let supplied = SuppliedRoot {
        entry_id: "pgl_class".into(),
        realization_id: "pgl_class:n".into(),
        lexical_spelling: "ab".into(),
        gloss: "supplied-n".into(),
        syn_fs: noun_fs.clone(),
        mpr: MprSet::EMPTY,
        stratum: StratumId(0),
        authority: RootAuthority::Supplied,
    };
    let mut wildcard = supplied.clone();
    wildcard.lexical_spelling.clear();
    let wildcard_data = wildcard.to_data();

    let overlay = Arc::new(SuppliedRootOverlay::build(&g, vec![supplied]).unwrap());
    let morpher = Morpher::new_with_overlay(g.clone(), 100_000, overlay);

    let table = &g.char_tables[g.strata[0].table.0 as usize];
    let shape = segment_with_features(&g, table, "ab").unwrap();

    let cases = [
        (
            "matching stratum and syn_fs",
            StratumId(0),
            noun_fs.clone(),
            true,
        ),
        (
            "matching stratum and underspecified syn_fs",
            StratumId(0),
            FeatureStruct::EMPTY,
            true,
        ),
        (
            "matching stratum and non-matching syn_fs",
            StratumId(0),
            verb_fs.clone(),
            false,
        ),
        (
            "non-matching stratum and matching syn_fs",
            StratumId(1),
            noun_fs,
            false,
        ),
        (
            "non-matching stratum and non-matching syn_fs",
            StratumId(1),
            verb_fs,
            false,
        ),
    ];

    let search_cache = Mutex::new(crate::root_search_cache::RootSearchCache::new(
        g.strata.len(),
    ));
    let budget = pg_rules::stratum::WordBudget::without_reserve(100_000);
    let _scope = budget.enter();

    for (label, stratum, syn_fs, expected) in cases {
        let mut aw = Word::new(shape.clone(), stratum);
        aw.syn_fs = syn_fs;

        let looked_up = morpher.lexical_lookup_filtered(
            &aw,
            None,
            &NoopSink,
            pg_rules::trace::TraceMode::Off,
            TraceHandle::DUMMY,
            None,
            &search_cache,
            &budget,
        );
        let supplied_admitted = looked_up
            .iter()
            .any(|w| w.root_runtime_id() == Some("pgl_class:n"));
        let grammar_admitted = looked_up
            .iter()
            .any(|w| w.root_allomorph == Some(grammar_n_allo));
        let wildcard_applies = WildcardGuess::applies(&wildcard_data, &aw);
        let guess = WildcardGuess::new(
            &g,
            std::slice::from_ref(&wildcard_data),
            &aw,
            "ab",
            None,
            &NoopSink,
            TraceHandle::DUMMY,
        );
        let wildcard_guess_admitted = guess.lanes() == 1 && guess.lane_remaining(0) == 1;

        assert_eq!(supplied_admitted, expected, "{label}: supplied root");
        assert_eq!(grammar_admitted, expected, "{label}: grammar root");
        assert_eq!(
            wildcard_applies, expected,
            "{label}: WildcardGuess::applies"
        );
        assert_eq!(
            wildcard_guess_admitted, expected,
            "{label}: WildcardGuess::new"
        );
    }
}
