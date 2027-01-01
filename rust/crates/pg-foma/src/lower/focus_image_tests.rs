//! A one-token rule under the joint closure rewrites each focus row to its own image, never to every row its replacement class accepts.

use std::collections::BTreeSet;

use foma::options::FomaOptions;
use pg_grammar::model::{Grammar, PhonRuleDef, RewriteRuleDef, TableId};

use super::intermediate::IntermediateBundles;

use crate::cascade_parts::CascadeParts;

/// Archiphonemes `A` (low) and `I` (high) leave `back` and `round` unset; `q` and `b` have no vowel features at all.
fn harmony_xml(rules: &str, rule_ids: &str) -> String {
    let segment = |glyph: &str, values: &[(&str, &str)]| {
        let values: String = values
            .iter()
            .map(|(feature, symbol)| {
                format!("<FeatureValue feature=\"{feature}\" symbolValues=\"{symbol}\"/>")
            })
            .collect();
        format!("<SegmentDefinition id=\"c{glyph}\"><Representations><Representation>{glyph}</Representation></Representations>{values}</SegmentDefinition>")
    };
    let vowel = |glyph: &str, high: &str, back: &str, round: &str| {
        segment(
            glyph,
            &[
                ("fCons", "cV"),
                ("fHigh", high),
                ("fBack", back),
                ("fRound", round),
            ],
        )
    };
    let segments = [
        vowel("a", "hLo", "bPlus", "rMinus"),
        vowel("e", "hLo", "bMinus", "rMinus"),
        vowel("i", "hHi", "bMinus", "rMinus"),
        vowel("ı", "hHi", "bPlus", "rMinus"),
        vowel("u", "hHi", "bPlus", "rPlus"),
        vowel("y", "hHi", "bMinus", "rPlus"),
        segment("A", &[("fCons", "cV"), ("fHigh", "hLo")]),
        segment("I", &[("fCons", "cV"), ("fHigh", "hHi")]),
        segment("q", &[("fCons", "cC")]),
        segment("b", &[("fCons", "cC")]),
    ]
    .concat();
    let class = |id: &str, values: &[(&str, &str)]| {
        let values: String = values
            .iter()
            .map(|(feature, symbol)| {
                format!("<FeatureValue feature=\"{feature}\" symbolValues=\"{symbol}\"/>")
            })
            .collect();
        format!("<FeatureNaturalClass id=\"{id}\"><Name>{id}</Name>{values}</FeatureNaturalClass>")
    };
    let classes = [
        class("ncAny", &[]),
        class("ncV", &[("fCons", "cV")]),
        class("ncLow", &[("fCons", "cV"), ("fHigh", "hLo")]),
        class("ncHigh", &[("fCons", "cV"), ("fHigh", "hHi")]),
        class("ncRound", &[("fRound", "rPlus")]),
    ]
    .concat();
    let feature = |id: &str, symbols: &[&str]| {
        let symbols: String = symbols
            .iter()
            .map(|s| format!("<Symbol id=\"{s}\">{s}</Symbol>"))
            .collect();
        format!("<SymbolicFeature id=\"{id}\"><Name>{id}</Name><Symbols>{symbols}</Symbols></SymbolicFeature>")
    };
    let features = [
        feature("fCons", &["cC", "cV"]),
        feature("fHigh", &["hHi", "hLo"]),
        feature("fBack", &["bPlus", "bMinus"]),
        feature("fRound", &["rPlus", "rMinus"]),
    ]
    .concat();
    format!(
        r#"<HermitCrabInput><Language><Name>Harmony</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>{features}</PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>{classes}</NaturalClasses>
      <PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="{rule_ids}"><Name>Main</Name></Stratum></Strata>
    </Language></HermitCrabInput>"#
    )
}

/// `focus` takes each `(feature, polarity)` of the vowel to its left, across any consonant.
fn harmony_rule(id: &str, focus: &str, agreements: &[(&str, &str)]) -> String {
    let vars: String = agreements
        .iter()
        .map(|(feature, _)| {
            format!("<VariableFeature id=\"{id}{feature}\" name=\"{feature}\" phonologicalFeature=\"{feature}\"/>")
        })
        .collect();
    let uses = |polarity: fn(&str) -> &str| -> String {
        let uses: String = agreements
            .iter()
            .map(|(feature, p)| {
                format!(
                    "<AlphaVariable variableFeature=\"{id}{feature}\" polarity=\"{}\"/>",
                    polarity(p)
                )
            })
            .collect();
        format!("<AlphaVariables>{uses}</AlphaVariables>")
    };
    let (output, source) = (uses(|p| p), uses(|_| "plus"));
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="leftToRightIterative"><Name>{id}</Name>
          <VariableFeatures>{vars}</VariableFeatures>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="{focus}"/></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncAny">{output}</SimpleContext></PhoneticSequence></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV">{source}</SimpleContext></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#
    )
}

/// The attested spellings the composed joint cascade allows for `input`.
fn spellings(g: &Grammar, input: &str) -> BTreeSet<String> {
    let rules: Vec<&PhonRuleDef> = g.prules.iter().collect();
    let opts = FomaOptions::default();
    let parts = CascadeParts::build_joint_within(&opts, g, &rules, &crate::meter::Meter::default())
        .expect("joint cascade builds");
    let (net, _) = parts.compose(&opts).expect("composes");
    let table = &g.char_tables[0];
    let upper: String = input
        .chars()
        .map(|c| parts.token(table.lookup_nfd(&c.to_string()).expect("segment")))
        .collect();
    let glyph = |token: char| {
        let (_, def) = table
            .iter()
            .find(|(id, _)| parts.token(*id) == token)
            .expect("an attested token");
        def.representations_nfd()[0].clone()
    };
    let outputs: Vec<String> = foma::apply::apply_init(&net).down(&upper).collect();
    outputs
        .iter()
        .map(|o| o.chars().map(glyph).collect())
        .collect()
}

/// What the second segment of `input` may be written as.
fn second(g: &Grammar, input: &str) -> BTreeSet<char> {
    spellings(g, input)
        .iter()
        .map(|word| word.chars().nth(1).expect("two segments"))
        .collect()
}

fn set(glyphs: &str) -> BTreeSet<char> {
    glyphs.chars().collect()
}

#[test]
fn an_alpha_harmony_archiphoneme_keeps_its_own_features() {
    let rules = harmony_rule("prA", "ncLow", &[("fBack", "plus")]);
    let g = pg_grammar::load(&harmony_xml(&rules, "prA")).expect("loads");
    assert_eq!(second(&g, "uA"), set("aeA"));
    assert!(!second(&g, "uq").contains(&'a'));
}

#[test]
fn a_two_variable_harmony_widens_only_its_own_lanes() {
    let rules = harmony_rule("prI", "ncHigh", &[("fBack", "plus"), ("fRound", "minus")]);
    let g = pg_grammar::load(&harmony_xml(&rules, "prI")).expect("loads");
    assert_eq!(second(&g, "eI"), set("iıuyI"));
}

/// The first rule makes a row no character spells alone (`I` rounded); the harmony rewrites it and keeps the rounding.
#[test]
fn a_private_row_keeps_its_features_through_a_later_harmony() {
    let round = r#"<PhonologicalRule id="prRound" multipleApplicationOrder="simultaneous"><Name>round</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHigh"/></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncRound"/></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#;
    let rules = format!(
        "{round}{}",
        harmony_rule("prI", "ncHigh", &[("fBack", "plus")])
    );
    let g = pg_grammar::load(&harmony_xml(&rules, "prRound prI")).expect("loads");
    assert_eq!(second(&g, "eI"), set("iıuyI"));
}

/// The screen reads each rule's own net, before anything spells an any-value row, so a segment synthesis fills completely must be in it.
#[test]
fn a_single_rule_net_relates_an_archiphoneme_to_the_segment_it_becomes() {
    let rules = harmony_rule("prI", "ncHigh", &[("fBack", "plus"), ("fRound", "plus")]);
    let g = pg_grammar::load(&harmony_xml(&rules, "prI")).expect("loads");
    let rules: Vec<&PhonRuleDef> = g.prules.iter().collect();
    let opts = FomaOptions::default();
    let parts =
        CascadeParts::build_joint_within(&opts, &g, &rules, &crate::meter::Meter::default())
            .expect("joint cascade builds");
    let table = &g.char_tables[0];
    let word = |glyphs: &str| -> String {
        glyphs
            .chars()
            .map(|c| parts.token(table.lookup_nfd(&c.to_string()).expect("segment")))
            .collect()
    };
    let outputs: Vec<String> = foma::apply::apply_init(&parts.rules[0].net)
        .down(&word("uI"))
        .collect();
    assert!(outputs.contains(&word("uu")), "I cannot become u");
    for other in ["uq", "ub", "ua", "ue"] {
        assert!(!outputs.contains(&word(other)), "I became {other}");
    }
}

/// The lowering for an oversized context-free rule crosses every focus row with every replacement row, so it takes the same per-row filter.
#[test]
fn the_context_free_lowering_keeps_each_focus_row_to_its_own_images() {
    let back = r#"<PhonologicalRule id="prBack" multipleApplicationOrder="simultaneous"><Name>back</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncLow"/></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncRound"/></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#;
    let g = pg_grammar::load(&harmony_xml(back, "prBack")).expect("loads");
    let rules: Vec<&RewriteRuleDef> = g
        .prules
        .iter()
        .map(|rule| match rule {
            PhonRuleDef::Rewrite(rule) => rule,
            PhonRuleDef::Metathesis(_) => panic!("rewrite rules only"),
        })
        .collect();
    let bundles = IntermediateBundles::build_joint(&g, TableId(0), &rules).expect("closes");
    let meter = crate::meter::Meter::default();
    let opts = FomaOptions::default();
    let net = super::compile_context_free_optional(&meter, &opts, &g, &bundles, rules[0])
        .expect("lowers");
    let table = &g.char_tables[0];
    let id = |c: &str| table.lookup_nfd(c).expect("segment");
    let input = crate::replace::chardef_token(id("A")).to_string();
    let outputs: Vec<String> = foma::apply::apply_init(&net).down(&input).collect();
    assert!(outputs.contains(&input), "{outputs:?}");
    for other in ["q", "b", "a", "e", "i"] {
        let other_token = crate::replace::chardef_token(id(other)).to_string();
        assert!(!outputs.contains(&other_token), "A became {other}");
    }
    assert_eq!(
        outputs.len(),
        2,
        "itself and its rounded image: {outputs:?}"
    );
}

/// Complete vowel grid with a two-variable harmony rule: the harmony private row must not emit epsilon in `Repr` or let the screen drop suffix vowels.
#[test]
fn complete_vowel_harmony_private_row_does_not_emit_epsilon() {
    let seg = |glyph: &str, values: &[(&str, &str)]| {
        let fv: String = values
            .iter()
            .map(|(f, s)| format!(r#"<FeatureValue feature="{f}" symbolValues="{s}"/>"#))
            .collect();
        format!(
            r#"<SegmentDefinition id="c{glyph}"><Representations><Representation>{glyph}</Representation></Representations>{fv}</SegmentDefinition>"#
        )
    };
    let vowel = |glyph: &str, high: &str, back: &str, round: &str| {
        seg(
            glyph,
            &[
                ("fCons", "cV"),
                ("fHigh", high),
                ("fBack", back),
                ("fRound", round),
            ],
        )
    };
    let segments = [
        vowel("a", "hLo", "bPlus", "rMinus"),
        vowel("e", "hLo", "bMinus", "rMinus"),
        vowel("o", "hLo", "bPlus", "rPlus"),
        vowel("q", "hLo", "bMinus", "rPlus"),
        vowel("z", "hHi", "bPlus", "rMinus"),
        vowel("i", "hHi", "bMinus", "rMinus"),
        vowel("u", "hHi", "bPlus", "rPlus"),
        vowel("w", "hHi", "bMinus", "rPlus"),
        seg("I", &[("fCons", "cV"), ("fHigh", "hHi")]),
        seg("t", &[("fCons", "cC")]),
        seg("y", &[("fCons", "cC")]),
    ]
    .concat();
    let feat = |id: &str, syms: &[&str]| {
        let s: String = syms
            .iter()
            .map(|v| format!(r#"<Symbol id="{v}">{v}</Symbol>"#))
            .collect();
        format!(
            r#"<SymbolicFeature id="{id}"><Name>{id}</Name><Symbols>{s}</Symbols></SymbolicFeature>"#
        )
    };
    let features = [
        feat("fCons", &["cC", "cV"]),
        feat("fHigh", &["hHi", "hLo"]),
        feat("fBack", &["bPlus", "bMinus"]),
        feat("fRound", &["rPlus", "rMinus"]),
    ]
    .concat();
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>FullHarmony</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>{features}</PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <FeatureNaturalClass id="ncAny"><Name>any</Name></FeatureNaturalClass>
        <FeatureNaturalClass id="ncV"><Name>V</Name><FeatureValue feature="fCons" symbolValues="cV"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncHigh"><Name>Hi</Name><FeatureValue feature="fCons" symbolValues="cV"/><FeatureValue feature="fHigh" symbolValues="hHi"/></FeatureNaturalClass>
      </NaturalClasses>
      <PhonologicalRuleDefinitions>{}</PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="prI" morphologicalRules="mrSuf"><Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrSuf" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1">
            <Name>S</Name>
            <MorphologicalSubrules><MorphologicalSubrule id="mrSufS0">
              <MorphologicalInput><PhoneticSequence id="mrSufIn0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="mrSufIn0"/><InsertSegments><PhoneticShape>yI</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
            <MorphemeId>MS</MorphemeId>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>ta</Gloss></LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="posN"><Allomorphs><Allomorph id="le2a"><PhoneticShape>te</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M2</MorphemeId><Gloss>te</Gloss></LexicalEntry>
          <LexicalEntry id="le3" partOfSpeech="posN"><Allomorphs><Allomorph id="le3a"><PhoneticShape>to</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M3</MorphemeId><Gloss>to</Gloss></LexicalEntry>
          <LexicalEntry id="le4" partOfSpeech="posN"><Allomorphs><Allomorph id="le4a"><PhoneticShape>tq</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M4</MorphemeId><Gloss>tq</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum></Strata>
    </Language></HermitCrabInput>"#,
        harmony_rule("prI", "ncHigh", &[("fBack", "plus"), ("fRound", "plus")])
    );
    let g = pg_grammar::load(&xml).expect("full harmony loads");
    assert_eq!(g.mrules.len(), 1, "suffix rule must load");
    assert_eq!(g.entries.len(), 4, "all four stems must load");
    let mut meter = pg_cascade::BuildMeter::default_limits();
    let (layers, _) = crate::cascade_intersect::build::build_cascade(&g, false, &mut meter)
        .expect("cascade screen builds");
    let reduced = layers.screen_layers(pg_cascade::layer::ReduceCaps::default());
    let mut screen =
        pg_cascade::screen::Screen::new(&reduced.refs(), pg_cascade::screen::ScreenCaps::default());
    let accepts = |screen: &mut pg_cascade::screen::Screen, word: &str| {
        let toks: Vec<u32> = word
            .chars()
            .map(|c| *layers.char_ids.get(&c).expect("char id"))
            .collect();
        screen.screen(&toks) == pg_cascade::screen::Screened::Yes
    };
    for valid in ["ta", "te", "to", "tq", "tayz", "teyi", "toyu", "tqyw"] {
        assert!(accepts(&mut screen, valid), "screen dropped {valid}");
    }
    for stripped in ["tay", "tey", "toy", "tqy"] {
        assert!(
            !accepts(&mut screen, stripped),
            "screen accepted {stripped}"
        );
    }
}
