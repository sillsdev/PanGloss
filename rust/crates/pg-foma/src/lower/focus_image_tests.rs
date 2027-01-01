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

fn soundness_screen(
    g: &std::sync::Arc<Grammar>,
) -> (pg_cascade::CascadeLayers, pg_cascade::screen::Screen) {
    let mut meter = pg_cascade::BuildMeter::default_limits();
    let (layers, _) = crate::cascade_intersect::build::build_cascade(g, false, &mut meter)
        .expect("cascade screen builds");
    let reduced = layers.screen_layers(pg_cascade::layer::ReduceCaps::default());
    let screen =
        pg_cascade::screen::Screen::new(&reduced.refs(), pg_cascade::screen::ScreenCaps::default());
    (layers, screen)
}

fn screen_accepts(
    layers: &pg_cascade::CascadeLayers,
    screen: &mut pg_cascade::screen::Screen,
    word: &str,
) -> bool {
    let toks: Vec<u32> = word
        .chars()
        .map(|c| *layers.char_ids.get(&c).expect("char id"))
        .collect();
    screen.screen(&toks) == pg_cascade::screen::Screened::Yes
}

fn assert_hc_and_screen_accept(g: &std::sync::Arc<Grammar>, word: &str) {
    let morpher = pg_parse::Morpher::new(g.clone(), 200_000);
    let parsed = morpher.parse_word(word);
    assert!(
        !parsed.analyses.is_empty(),
        "expected HC to parse {word} (invalid_shape={})",
        parsed.invalid_shape
    );
    let (layers, mut screen) = soundness_screen(g);
    assert!(
        screen_accepts(&layers, &mut screen, word),
        "screen falsely rejected HC-valid word {word}"
    );
}

fn grid_harmony_xml(
    segments: &str,
    extra_classes: &str,
    prules: &str,
    prule_ids: &str,
    mrules: &str,
    mrule_ids: &str,
    entries: &str,
) -> String {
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
    format!(
        r#"<HermitCrabInput><Language><Name>SoundGrid</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>{features}</PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <FeatureNaturalClass id="ncAny"><Name>any</Name></FeatureNaturalClass>
        <FeatureNaturalClass id="ncV"><Name>V</Name><FeatureValue feature="fCons" symbolValues="cV"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncLow"><Name>Lo</Name><FeatureValue feature="fCons" symbolValues="cV"/><FeatureValue feature="fHigh" symbolValues="hLo"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncHigh"><Name>Hi</Name><FeatureValue feature="fCons" symbolValues="cV"/><FeatureValue feature="fHigh" symbolValues="hHi"/></FeatureNaturalClass>
        {extra_classes}
      </NaturalClasses>
      <PhonologicalRuleDefinitions>{prules}</PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="{prule_ids}" morphologicalRules="{mrule_ids}"><Name>Main</Name>
        <MorphologicalRuleDefinitions>{mrules}</MorphologicalRuleDefinitions>
        <LexicalEntries>{entries}</LexicalEntries>
      </Stratum></Strata>
    </Language></HermitCrabInput>"#
    )
}

fn seg_def(glyph: &str, values: &[(&str, &str)]) -> String {
    let fv: String = values
        .iter()
        .map(|(f, s)| format!(r#"<FeatureValue feature="{f}" symbolValues="{s}"/>"#))
        .collect();
    format!(
        r#"<SegmentDefinition id="c{glyph}"><Representations><Representation>{glyph}</Representation></Representations>{fv}</SegmentDefinition>"#
    )
}

fn vowel_def(glyph: &str, high: &str, back: &str, round: &str) -> String {
    seg_def(
        glyph,
        &[
            ("fCons", "cV"),
            ("fHigh", high),
            ("fBack", back),
            ("fRound", round),
        ],
    )
}

fn suffix_rule(id: &str, shape: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1">
          <Name>{id}</Name>
          <MorphologicalSubrules><MorphologicalSubrule id="{id}S0">
            <MorphologicalInput><PhoneticSequence id="{id}In0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="{id}In0"/><InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
          <MorphemeId>M{id}</MorphemeId>
        </MorphologicalRule>"#
    )
}

fn epenthesis_rule(id: &str, output: &str, left: &str, right: &str) -> String {
    format!(
        r#"<PhonologicalRule id="{id}" multipleApplicationOrder="simultaneous"><Name>{id}</Name>
          <PhoneticInput/>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="{output}"/></PhoneticSequence></PhoneticOutput>
            <Environment>
              <LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="{left}"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment>
              <RightEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="{right}"/></PhoneticSequence></PhoneticTemplate></RightEnvironment>
            </Environment>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#
    )
}

/// (a) Incomplete vowel grid: missing high back rounded vowel makes the harmonized archiphoneme spell as empty in HC, and the screen must still accept it.
#[test]
fn incomplete_vowel_grid_keeps_epsilon_for_hc_valid_word() {
    let segments = [
        vowel_def("a", "hLo", "bPlus", "rMinus"),
        vowel_def("e", "hLo", "bMinus", "rMinus"),
        vowel_def("o", "hLo", "bPlus", "rPlus"),
        vowel_def("q", "hLo", "bMinus", "rPlus"),
        vowel_def("z", "hHi", "bPlus", "rMinus"),
        vowel_def("i", "hHi", "bMinus", "rMinus"),
        // `u` (hHi, bPlus, rPlus) intentionally omitted; no underspecified `I` segment either, so `[cV, hHi, bPlus, rPlus]` matches no segment.
        vowel_def("w", "hHi", "bMinus", "rPlus"),
        seg_def("t", &[("fCons", "cC")]),
    ]
    .concat();
    let classes = r#"<FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="fCons" symbolValues="cC"/></FeatureNaturalClass>"#;
    let prules = format!(
        "{}{}",
        epenthesis_rule("prEpen", "ncHigh", "ncLow", "ncC"),
        harmony_rule("prI", "ncHigh", &[("fBack", "plus"), ("fRound", "plus")]),
    );
    let xml = grid_harmony_xml(
        &segments,
        classes,
        &prules,
        "prEpen prI",
        &suffix_rule("mrSuf", "t"),
        "mrSuf",
        r#"<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>to</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>to</Gloss></LexicalEntry>"#,
    );
    let g = std::sync::Arc::new(pg_grammar::load(&xml).expect("loads"));
    assert_hc_and_screen_accept(&g, "tot");
}

/// (b) Negated alpha (`polarity="minus"`) binding an underspecified segment negates `full_mask` to zero in synthesis, dropping the focus node to empty in HC.
#[test]
fn negated_alpha_on_underspecified_binder_keeps_epsilon_for_hc_valid_word() {
    let segments = [
        vowel_def("a", "hLo", "bPlus", "rMinus"),
        vowel_def("e", "hLo", "bMinus", "rMinus"),
        vowel_def("o", "hLo", "bPlus", "rPlus"),
        vowel_def("q", "hLo", "bMinus", "rPlus"),
        vowel_def("z", "hHi", "bPlus", "rMinus"),
        vowel_def("i", "hHi", "bMinus", "rMinus"),
        vowel_def("u", "hHi", "bPlus", "rPlus"),
        vowel_def("w", "hHi", "bMinus", "rPlus"),
        seg_def("A", &[("fCons", "cV"), ("fHigh", "hLo")]),
        seg_def("I", &[("fCons", "cV"), ("fHigh", "hHi")]),
        seg_def("t", &[("fCons", "cC")]),
    ]
    .concat();
    let classes = r#"<FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="fCons" symbolValues="cC"/></FeatureNaturalClass>"#;
    let prules = format!(
        "{}{}",
        epenthesis_rule("prEpen", "ncHigh", "ncLow", "ncC"),
        harmony_rule("prNeg", "ncHigh", &[("fBack", "minus")]),
    );
    let xml = grid_harmony_xml(
        &segments,
        classes,
        &prules,
        "prEpen prNeg",
        &suffix_rule("mrSuf", "t"),
        "mrSuf",
        r#"<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>tA</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>tA</Gloss></LexicalEntry>"#,
    );
    let g = std::sync::Arc::new(pg_grammar::load(&xml).expect("loads"));
    assert_hc_and_screen_accept(&g, "tAt");
}

/// (c) Non-Cartesian `SegmentNaturalClass` `Modify` narrows `cd_set` beyond its lane pins; HC drops an incompatible realization and the screen must still accept it.
#[test]
fn non_cartesian_segment_class_modify_keeps_epsilon_for_hc_valid_word() {
    let segments = [
        vowel_def("a", "hLo", "bPlus", "rMinus"),
        vowel_def("e", "hLo", "bMinus", "rMinus"),
        vowel_def("o", "hLo", "bPlus", "rPlus"),
        vowel_def("q", "hLo", "bMinus", "rPlus"),
        vowel_def("z", "hHi", "bPlus", "rMinus"),
        vowel_def("i", "hHi", "bMinus", "rMinus"),
        vowel_def("u", "hHi", "bPlus", "rPlus"),
        vowel_def("w", "hHi", "bMinus", "rPlus"),
        seg_def("I", &[("fCons", "cV"), ("fHigh", "hHi")]),
        seg_def("t", &[("fCons", "cC")]),
    ]
    .concat();
    // `ncDiagonal` mixes opposite back/round values so lane pins leave all combinations open.
    let classes = r#"<SegmentNaturalClass id="ncDiag"><Name>diag</Name><Segment segment="ca"/><Segment segment="cq"/><Segment segment="cz"/><Segment segment="cu"/></SegmentNaturalClass>"#;
    let mrules = format!(
        "{}{}",
        suffix_rule("mrSuf", "it"),
        r#"<MorphologicalRule id="mrMod" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1">
          <Name>mrMod</Name>
          <MorphologicalSubrules><MorphologicalSubrule id="mrModS0">
            <MorphologicalInput>
              <PhoneticSequence id="mrModIn0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="mrModIn1"><SimpleContext naturalClass="ncHigh"/></PhoneticSequence>
              <PhoneticSequence id="mrModIn2"><SimpleContext naturalClass="ncAny"/></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput>
              <CopyFromInput index="mrModIn0"/>
              <ModifyFromInput index="mrModIn1"><SimpleContext naturalClass="ncDiag"/></ModifyFromInput>
              <CopyFromInput index="mrModIn2"/>
            </MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
          <MorphemeId>MM</MorphemeId>
        </MorphologicalRule>"#
    );
    let xml = grid_harmony_xml(
        &segments,
        classes,
        "",
        "",
        &mrules,
        "mrSuf mrMod",
        r#"<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>te</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>te</Gloss></LexicalEntry>"#,
    );
    let mut g = pg_grammar::load(&xml).expect("loads");
    // XML `SegmentNaturalClass` collapses to `SharedFeatures` on featured grammars; set `Segments` directly to exercise non-Cartesian `cd_set`.
    let table = &g.char_tables[0];
    let diag_ids: Vec<_> = ["a", "q", "z", "u"]
        .iter()
        .map(|s| table.lookup_nfd(s).expect("diag segment"))
        .collect();
    let diag_idx = g
        .natural_classes
        .iter()
        .position(|nc| nc.xml_id == "ncDiag")
        .expect("ncDiag");
    g.natural_classes[diag_idx].kind = pg_grammar::model::NaturalClassKind::Segments(diag_ids);
    let diag_ctx = pg_grammar::model::SimpleContext {
        nat_class: pg_grammar::model::NatClassId(diag_idx as u32),
        vars: Vec::new(),
    };
    let width = g.phon_features.len();
    let type_lane = g.phon_features.type_flat().0 as usize;
    let diag_pins = pg_rules::morph::lanes::ctx_pins(&g, TableId(0), &diag_ctx);
    assert!(super::intermediate::context_may_be_empty(
        &g,
        &g.char_tables[0],
        &diag_ctx,
        &diag_pins,
        width,
        type_lane,
    ));
    let g = std::sync::Arc::new(g);
    let morpher = pg_parse::Morpher::new(g.clone(), 200_000);
    let generated = morpher.generate_words(
        pg_grammar::model::LexEntryId(0),
        &[
            pg_parse::GenMorpheme::Rule(pg_grammar::model::MRuleId(1)),
            pg_parse::GenMorpheme::Rule(pg_grammar::model::MRuleId(0)),
        ],
        Default::default(),
    );
    assert!(
        generated.iter().any(|w| w == "tet"),
        "expected HC to generate tet, got {generated:?}"
    );
    // Also verify `private_row_forms` itself keeps epsilon on an unattested private row from `Modify(ncDiag)`.
    let segs_no_arch = [
        vowel_def("a", "hLo", "bPlus", "rMinus"),
        vowel_def("e", "hLo", "bMinus", "rMinus"),
        vowel_def("o", "hLo", "bPlus", "rPlus"),
        vowel_def("q", "hLo", "bMinus", "rPlus"),
        vowel_def("z", "hHi", "bPlus", "rMinus"),
        vowel_def("i", "hHi", "bMinus", "rMinus"),
        vowel_def("u", "hHi", "bPlus", "rPlus"),
        vowel_def("w", "hHi", "bMinus", "rPlus"),
        seg_def("t", &[("fCons", "cC")]),
    ]
    .concat();
    let mrules_priv = format!(
        "{}{}",
        r#"<MorphologicalRule id="mrIns" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1">
          <Name>mrIns</Name>
          <MorphologicalSubrules><MorphologicalSubrule id="mrInsS0">
            <MorphologicalInput><PhoneticSequence id="mrInsIn0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="mrInsIn0"/><InsertContext><SimpleContext naturalClass="ncHigh"/></InsertContext></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
          <MorphemeId>MI</MorphemeId>
        </MorphologicalRule>"#,
        r#"<MorphologicalRule id="mrMod" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN" multipleApplication="1">
          <Name>mrMod</Name>
          <MorphologicalSubrules><MorphologicalSubrule id="mrModS0">
            <MorphologicalInput>
              <PhoneticSequence id="mrModIn0"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence>
              <PhoneticSequence id="mrModIn1"><SimpleContext naturalClass="ncHigh"/></PhoneticSequence>
            </MorphologicalInput>
            <MorphologicalOutput>
              <CopyFromInput index="mrModIn0"/>
              <ModifyFromInput index="mrModIn1"><SimpleContext naturalClass="ncDiag"/></ModifyFromInput>
            </MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
          <MorphemeId>MM</MorphemeId>
        </MorphologicalRule>"#,
    );
    let mut g_priv = pg_grammar::load(&grid_harmony_xml(
        &segs_no_arch,
        classes,
        "",
        "",
        &mrules_priv,
        "mrIns mrMod",
        r#"<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>te</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>te</Gloss></LexicalEntry>"#,
    ))
    .expect("loads");
    let diag_ids_priv: Vec<_> = ["a", "q", "z", "u"]
        .iter()
        .map(|s| g_priv.char_tables[0].lookup_nfd(s).expect("diag segment"))
        .collect();
    let diag_idx_priv = g_priv
        .natural_classes
        .iter()
        .position(|nc| nc.xml_id == "ncDiag")
        .expect("ncDiag");
    g_priv.natural_classes[diag_idx_priv].kind =
        pg_grammar::model::NaturalClassKind::Segments(diag_ids_priv);
    let bundles = IntermediateBundles::build_joint(&g_priv, TableId(0), &[]).expect("joint builds");
    let priv_rows = bundles.private_rows(&g_priv);
    let diag_priv = priv_rows
        .iter()
        .find(|row| {
            bundles
                .rows
                .iter()
                .find(|(id, _)| *id == row.id)
                .is_some_and(|(_, lanes)| {
                    !super::intermediate::row_may_be_empty(&g_priv, &g_priv.char_tables[0], lanes)
                })
        })
        .expect("expected unattested private row covered by the full vowel grid");
    assert!(
        diag_priv.may_be_empty,
        "non-Cartesian SegmentNaturalClass Modify must mark private row may_be_empty"
    );
    let forms =
        crate::cascade_intersect::build::private_row_forms(&g_priv.char_tables[0], diag_priv);
    assert!(
        forms.contains(&Vec::new()),
        "private_row_forms must retain epsilon for non-Cartesian private row"
    );
    let _ = g_priv;

    let (layers, mut screen) = soundness_screen(&g);
    assert!(
        screen_accepts(&layers, &mut screen, "tet"),
        "screen falsely rejected HC-generated word tet"
    );
}

/// (d) A row made empty by a negated-alpha rule feeding a second positive-alpha rule must propagate `may_be_empty` transitively.
#[test]
fn transitive_empty_alpha_propagation_keeps_epsilon_for_hc_valid_word() {
    let segments = [
        vowel_def("a", "hLo", "bPlus", "rMinus"),
        vowel_def("e", "hLo", "bMinus", "rMinus"),
        vowel_def("o", "hLo", "bPlus", "rPlus"),
        vowel_def("q", "hLo", "bMinus", "rPlus"),
        vowel_def("z", "hHi", "bPlus", "rMinus"),
        vowel_def("i", "hHi", "bMinus", "rMinus"),
        vowel_def("u", "hHi", "bPlus", "rPlus"),
        vowel_def("w", "hHi", "bMinus", "rPlus"),
        seg_def("A", &[("fCons", "cV"), ("fHigh", "hLo")]),
        seg_def("I", &[("fCons", "cV"), ("fHigh", "hHi")]),
        seg_def("t", &[("fCons", "cC")]),
    ]
    .concat();
    let classes = r#"<FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="fCons" symbolValues="cC"/></FeatureNaturalClass>"#;
    let prules = format!(
        "{}{}{}",
        epenthesis_rule("prEpen", "ncHigh", "ncLow", "ncC"),
        harmony_rule("prNeg", "ncHigh", &[("fBack", "minus")]),
        harmony_rule("prRound", "ncHigh", &[("fRound", "plus")]),
    );
    let xml = grid_harmony_xml(
        &segments,
        classes,
        &prules,
        "prEpen prNeg prRound",
        &suffix_rule("mrSuf", "t"),
        "mrSuf",
        r#"<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>tA</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>tA</Gloss></LexicalEntry>"#,
    );
    let g = std::sync::Arc::new(pg_grammar::load(&xml).expect("loads"));
    assert_hc_and_screen_accept(&g, "tAt");
}

/// (e) Negated alpha (`polarity="minus"`) on the *binder* (`left_env`) with positive alpha on the RHS negates `full_mask` to zero in synthesis, dropping the focus node to empty in HC.
#[test]
fn negated_alpha_on_binder_keeps_epsilon_for_hc_valid_word() {
    let segments = [
        vowel_def("a", "hLo", "bPlus", "rMinus"),
        vowel_def("e", "hLo", "bMinus", "rMinus"),
        vowel_def("o", "hLo", "bPlus", "rPlus"),
        vowel_def("q", "hLo", "bMinus", "rPlus"),
        vowel_def("z", "hHi", "bPlus", "rMinus"),
        vowel_def("i", "hHi", "bMinus", "rMinus"),
        vowel_def("u", "hHi", "bPlus", "rPlus"),
        vowel_def("w", "hHi", "bMinus", "rPlus"),
        seg_def("A", &[("fCons", "cV"), ("fHigh", "hLo")]),
        seg_def("I", &[("fCons", "cV"), ("fHigh", "hHi")]),
        seg_def("t", &[("fCons", "cC")]),
    ]
    .concat();
    let classes = r#"<FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="fCons" symbolValues="cC"/></FeatureNaturalClass>"#;
    let binder_neg_rule = r#"<PhonologicalRule id="prNegBind" multipleApplicationOrder="leftToRightIterative"><Name>prNegBind</Name>
          <VariableFeatures><VariableFeature id="vBack" name="back" phonologicalFeature="fBack"/></VariableFeatures>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncHigh"/></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncAny"><AlphaVariables><AlphaVariable variableFeature="vBack" polarity="plus"/></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticOutput>
            <Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncV"><AlphaVariables><AlphaVariable variableFeature="vBack" polarity="minus"/></AlphaVariables></SimpleContext></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#;
    let prules = format!(
        "{}{}",
        epenthesis_rule("prEpen", "ncHigh", "ncLow", "ncC"),
        binder_neg_rule,
    );
    let xml = grid_harmony_xml(
        &segments,
        classes,
        &prules,
        "prEpen prNegBind",
        &suffix_rule("mrSuf", "t"),
        "mrSuf",
        r#"<LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="le1a"><PhoneticShape>tA</PhoneticShape></Allomorph></Allomorphs><MorphemeId>M1</MorphemeId><Gloss>tA</Gloss></LexicalEntry>"#,
    );
    let g = std::sync::Arc::new(pg_grammar::load(&xml).expect("loads"));
    assert_hc_and_screen_accept(&g, "tAt");
}
