//! The screen against HC where a pair rule feeds a rule that reads an alpha variable: an env-bound alpha leaves "any value" rows in the closure, which must not turn an HC reading into a `no`.

mod cascade_fuzz;

use cascade_fuzz::hc;
use pg_cascade::BuildMeter;
use pg_foma::cascade_intersect::{build_cascade_screen, check_all};
use pg_foma_runtime::cascade_analyzer::CascadeAnalyzer;
use pg_grammar::model::Grammar;
use pg_parse::Morpher;

fn template(nodes: &str) -> String {
    format!("<PhoneticTemplate><PhoneticSequence>{nodes}</PhoneticSequence></PhoneticTemplate>")
}

fn all_words(alphabet: &[&str], len: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut layer = vec![String::new()];
    for _ in 0..len {
        layer = layer
            .iter()
            .flat_map(|w| alphabet.iter().map(move |c| format!("{w}{c}")))
            .collect();
        out.extend(layer.clone());
    }
    out
}

fn joint_close_xml(rules: &str, order: &str, roots: &[&str], partial: bool) -> String {
    let ids = 3;
    let symbols: String = (0..ids)
        .map(|i| format!("<Symbol id=\"id{i}\">id{i}</Symbol>"))
        .collect();
    let segment = |name: &str, glyph: char, class: &str, id: &str| {
        format!("<SegmentDefinition id=\"{name}\"><Representations><Representation>{glyph}</Representation></Representations><FeatureValue feature=\"featClass\" symbolValues=\"{class}\"/><FeatureValue feature=\"featId\" symbolValues=\"{id}\"/></SegmentDefinition>")
    };
    let mut segments = segment("cX", 'x', "symC", "idNone");
    if partial {
        // 'n': class a, ident left unset (archiphoneme).
        segments += "<SegmentDefinition id=\"cN\"><Representations><Representation>n</Representation></Representations><FeatureValue feature=\"featClass\" symbolValues=\"symA\"/></SegmentDefinition>";
    }
    for i in 0..ids {
        segments += &segment(
            &format!("cLo{i}"),
            (b'a' + i as u8) as char,
            "symA",
            &format!("id{i}"),
        );
        segments += &segment(
            &format!("cUp{i}"),
            (b'A' + i as u8) as char,
            "symB",
            &format!("id{i}"),
        );
    }
    let entries: String = roots.iter().enumerate().map(|(k, t)| format!("<LexicalEntry id=\"e{k}\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"e{k}a\"><PhoneticShape>{t}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R{k}</MorphemeId></LexicalEntry>")).collect();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?><HermitCrabInput><Language><Name>R1040</Name>
      <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
      <PhonologicalFeatureSystem>
        <SymbolicFeature id="featClass"><Name>class</Name><Symbols><Symbol id="symA">a</Symbol><Symbol id="symB">b</Symbol><Symbol id="symC">c</Symbol></Symbols></SymbolicFeature>
        <SymbolicFeature id="featId"><Name>ident</Name><Symbols><Symbol id="idNone">none</Symbol>{symbols}</Symbols></SymbolicFeature>
      </PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <FeatureNaturalClass id="ncA"><Name>A</Name><FeatureValue feature="featClass" symbolValues="symA"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncB"><Name>B</Name><FeatureValue feature="featClass" symbolValues="symB"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncC"><Name>C</Name><FeatureValue feature="featClass" symbolValues="symC"/></FeatureNaturalClass>
        <FeatureNaturalClass id="ncId1"><Name>Id1</Name><FeatureValue feature="featClass" symbolValues="symA"/><FeatureValue feature="featId" symbolValues="id1"/></FeatureNaturalClass>
      </NaturalClasses>
      <PhonologicalRuleDefinitions>{rules}</PhonologicalRuleDefinitions>
      <Strata><Stratum characterDefinitionTable="t1" phonologicalRules="{order}" morphologicalRuleOrder="linear"><Name>Main</Name><MorphologicalRuleDefinitions></MorphologicalRuleDefinitions><LexicalEntries>{entries}</LexicalEntries></Stratum></Strata>
    </Language></HermitCrabInput>"#
    )
}

fn joint_close_alpha(nc: &str) -> String {
    format!("<SimpleContext naturalClass=\"{nc}\"><AlphaVariables><AlphaVariable variableFeature=\"varId\" /></AlphaVariables></SimpleContext>")
}

fn joint_close_rule(id: &str, mode: &str, lhs: &str, rhs: &str, env: &str) -> String {
    format!("<PhonologicalRule id=\"{id}\" multipleApplicationOrder=\"{mode}\"><Name>{id}</Name><VariableFeatures><VariableFeature id=\"varId\" name=\"alpha\" phonologicalFeature=\"featId\" /></VariableFeatures><PhoneticInput><PhoneticSequence>{lhs}</PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{rhs}</PhoneticSequence></PhoneticOutput>{env}</PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>")
}

/// Screen answers for every word HC accepts; returns the HC-accepted words the screen says no to.
fn joint_close_losses(
    xml: &str,
    alphabet: &[&str],
    len: usize,
) -> (Vec<String>, Vec<String>, String) {
    use pg_cascade::layer::ReduceCaps;
    use pg_cascade::screen::{Screen, ScreenCaps, Screened};
    let grammar: &'static std::sync::Arc<Grammar> = Box::leak(Box::new(std::sync::Arc::new(
        pg_grammar::load(xml).unwrap_or_else(|e| panic!("{e}\n{xml}")),
    )));
    let refusals: Vec<String> = check_all(grammar, false).iter().map(|r| r.text()).collect();
    if !refusals.is_empty() {
        return (vec![], vec![], format!("refused {refusals:?}"));
    }
    let morpher = Morpher::new(grammar.clone(), 2_000_000);
    let mut meter = BuildMeter::default_limits();
    let (layers, _) =
        build_cascade_screen(grammar, false, &mut meter).unwrap_or_else(|e| panic!("{}", e.text()));
    let analyzer: &'static CascadeAnalyzer = Box::leak(Box::new(CascadeAnalyzer::new(layers)));
    let refs = analyzer.layers().layer_refs();
    let reduced = analyzer.layers().screen_layers(ReduceCaps::default());
    let reduced_refs = reduced.refs();
    let mut screen = Screen::new(&reduced_refs, ScreenCaps::default());
    let mut raw = Screen::new(&refs, ScreenCaps::default());
    let (mut lost, mut accepted) = (Vec::new(), Vec::new());
    for w in all_words(alphabet, len) {
        if w.is_empty() {
            continue;
        }
        let hc_count = hc::parse(&morpher, grammar, &w).analysis_count();
        let ids = &analyzer.layers().char_ids;
        let Some(tokens) = pg_grammar::nfd::nfd(&w)
            .chars()
            .map(|c| ids.get(&c).copied())
            .collect::<Option<Vec<u32>>>()
        else {
            continue;
        };
        let a = screen.screen(&tokens);
        let b = raw.screen(&tokens);
        if hc_count > 0 {
            accepted.push(format!("{w}:{a:?}/{b:?}"));
            if matches!(a, Screened::No) || matches!(b, Screened::No) {
                lost.push(format!("{w} (reduced {a:?}, raw {b:?})"));
            }
        }
    }
    (lost, accepted, String::new())
}

#[test]
fn joint_close_env_bound_alpha_feeds_block_agreement() {
    let a = joint_close_alpha;
    let r1 = joint_close_rule(
        "prX",
        "simultaneous",
        "<SimpleContext naturalClass=\"ncC\" />",
        &a("ncA"),
        &format!(
            "<Environment><RightEnvironment>{}</RightEnvironment></Environment>",
            template(&a("ncA"))
        ),
    );
    let r2 = joint_close_rule(
        "prG",
        "leftToRightIterative",
        &format!("{}{}", a("ncA"), a("ncA")),
        &format!("{}{}", a("ncB"), a("ncB")),
        "",
    );
    let x = joint_close_xml(&format!("{r1}{r2}"), "prX prG", &["xb", "ab", "xc"], false);
    let (lost, accepted, note) = joint_close_losses(&x, &["a", "b", "c", "A", "B", "C", "x"], 2);
    eprintln!("JOINTCLOSE env-bound: note={note} accepted={accepted:?} lost={lost:?}");
    assert!(lost.is_empty(), "screen no on HC-accepted: {lost:?}");
}

#[test]
fn joint_close_partial_segment_in_pair_and_block() {
    let a = joint_close_alpha;
    // Pair rule: ncId1 -> ncB / _ x ; n (ident unset) unifies with id1.
    let r1 = joint_close_rule(
        "prP",
        "simultaneous",
        "<SimpleContext naturalClass=\"ncId1\" />",
        "<SimpleContext naturalClass=\"ncB\" />",
        &format!(
            "<Environment><RightEnvironment>{}</RightEnvironment></Environment>",
            template("<SimpleContext naturalClass=\"ncC\" />")
        ),
    );
    let x = joint_close_xml(&r1, "prP", &["nx", "bx", "ax"], true);
    let (lost1, acc1, note1) = joint_close_losses(&x, &["a", "b", "n", "A", "B", "N", "x"], 2);
    eprintln!("JOINTCLOSE partial pair: note={note1} accepted={acc1:?} lost={lost1:?}");
    // Block rule with agreement: n next to b.
    let r2 = joint_close_rule(
        "prG",
        "leftToRightIterative",
        &format!("{}{}", a("ncA"), a("ncA")),
        &format!("{}{}", a("ncB"), a("ncB")),
        "",
    );
    let x2 = joint_close_xml(&r2, "prG", &["nb", "bn", "nn", "ab"], true);
    let (lost2, acc2, note2) = joint_close_losses(&x2, &["a", "b", "n", "A", "B", "C", "x"], 2);
    eprintln!("JOINTCLOSE partial block: note={note2} accepted={acc2:?} lost={lost2:?}");
    assert!(
        lost1.is_empty() && lost2.is_empty(),
        "screen no on HC-accepted: {lost1:?} {lost2:?}"
    );
}
