//! An iterative class-to-class rule keeps its exact pair relation (#957): the reference query over its focus class says yes to a word whose stop the rule could rewrite but HermitCrab did not.

use super::*;

fn grammar_xml() -> String {
    let segment = |name: &str, glyph: char, class: &str, place: &str| {
        format!(
            "<SegmentDefinition id=\"{name}\"><Representations><Representation>{glyph}</Representation></Representations><FeatureValue feature=\"featClass\" symbolValues=\"{class}\"/><FeatureValue feature=\"featPlace\" symbolValues=\"{place}\"/></SegmentDefinition>"
        )
    };
    let segments = [
        segment("sA", 'a', "symVow", "placeCor"),
        segment("sT", 't', "symStop", "placeCor"),
        segment("sK", 'k', "symStop", "placeDor"),
        segment("sS", 's', "symFric", "placeCor"),
        segment("sX", 'x', "symFric", "placeDor"),
    ]
    .concat();
    let class = |id: &str, value: &str| {
        format!(
            "<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name><FeatureValue feature=\"featClass\" symbolValues=\"{value}\"/></FeatureNaturalClass>"
        )
    };
    let context = |id: &str| format!("<SimpleContext naturalClass=\"{id}\" />");
    let entry = |k: usize, shape: &str| {
        format!("<LexicalEntry id=\"e{k}\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"e{k}a\"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R{k}</MorphemeId></LexicalEntry>")
    };
    let entries = [entry(0, "ata"), entry(1, "ta"), entry(2, "aka")].concat();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>IterativePair</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>
        <SymbolicFeature id="featClass"><Name>class</Name><Symbols><Symbol id="symStop">stop</Symbol><Symbol id="symFric">fric</Symbol><Symbol id="symVow">vow</Symbol></Symbols></SymbolicFeature>
        <SymbolicFeature id="featPlace"><Name>place</Name><Symbols><Symbol id="placeCor">cor</Symbol><Symbol id="placeDor">dor</Symbol></Symbols></SymbolicFeature>
      </PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>{}{}{}</NaturalClasses>
      <PhonologicalRuleDefinitions><PhonologicalRule id="prFric" multipleApplicationOrder="leftToRightIterative"><Name>prFric</Name>
        <PhoneticInput><PhoneticSequence>{}</PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{}</PhoneticSequence></PhoneticOutput>
          <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence>{}</PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
        </PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule></PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="prFric" morphologicalRuleOrder="linear"><Name>Main</Name><MorphologicalRuleDefinitions></MorphologicalRuleDefinitions><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata>
    </Language></HermitCrabInput>"#,
        class("ncStop", "symStop"),
        class("ncFric", "symFric"),
        class("ncV", "symVow"),
        context("ncStop"),
        context("ncFric"),
        context("ncV"),
    )
}

#[test]
fn an_iterative_class_rule_reference_query_matches_hermitcrab() {
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(&grammar_xml()).expect("fixture loads"),
    )));
    assert!(check_all(grammar, false).is_empty(), "the screen admits it");
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(grammar, false, &mut meter).expect("cascade builds");
    let c = Corpus {
        seed: 0,
        grammar,
        layers,
        words: Vec::new(),
        queries: Vec::new(),
    };
    let spec = GateSpec {
        name: "class ncStop".to_string(),
        refs: vec![("natural-class", "ncStop".to_string())],
        ..GateSpec::default()
    };
    let resolved = resolve_gate(grammar, &c.layers.phonology, &spec);
    assert!(resolved.undecided.is_none(), "{:?}", resolved.undecided);
    let mark = resolved.mark;
    let mut referee = Referee::start(Projection::new(&c, &mark));
    let mut spent = std::time::Duration::ZERO;
    let mut said_by_word = Vec::new();
    with_query_screen_fault(
        &c.layers.layers,
        &mark,
        QueryCaps::default(),
        MarkFault::None,
        |screen| {
            // asa: ata with its stop rewritten; ta: a stop the rule could not reach; axa: no stop at all
            for word in ["asa", "ta", "axa"] {
                let tokens: Vec<Token> = word.chars().map(|ch| c.layers.char_ids[&ch]).collect();
                let said = matches!(screen.answer(&tokens), QueryAnswer::Maybe);
                let projected = referee
                    .ask(&tokens, &mut spent, true)
                    .expect("referee answers");
                let may_say_more = !mark.changed_layers.is_empty() && said && !projected;
                assert!(
                    projected == said || may_say_more,
                    "{word}: marked {said}, projection {projected}"
                );
                said_by_word.push((word, said));
            }
        },
    );
    assert!(said_by_word[0].1, "the rewritten stop of asa is marked");
}
