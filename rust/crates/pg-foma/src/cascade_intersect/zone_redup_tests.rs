//! Soundness and precision tests for natural-class-constrained zone free copies (#1699). Forms are invented.

use std::sync::Arc;

use pg_cascade::layer::ReduceCaps;
use pg_cascade::screen::{Screen, ScreenCaps, Screened};
use pg_cascade::{BuildMeter, CascadeLayers};
use pg_grammar::model::Grammar;
use pg_parse::{Morpher, ParseOptions};

use super::build::build_cascade;
use super::zone::{
    classify, resolve_redup, AlloShape, CopyNodeTokens, CopySpec, Piece, MAX_FREE_BOUND,
};

fn grammar_xml(classes: &str, rules: &str, rule_ids: &str, stems: &[&str]) -> String {
    let entries: String = stems
        .iter()
        .enumerate()
        .map(|(i, s)| {
            format!(
                r#"<LexicalEntry id="le{i}" partOfSpeech="posN"><Allomorphs><Allomorph id="sa{i}"><PhoneticShape>{s}</PhoneticShape></Allomorph></Allomorphs><Gloss>g{i}</Gloss></LexicalEntry>"#
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>RedupNc</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="fCons"><Name>cons</Name><Symbols><Symbol id="fConsP">+</Symbol><Symbol id="fConsM">-</Symbol></Symbols></SymbolicFeature>
      <SymbolicFeature id="fVoice"><Name>voice</Name><Symbols><Symbol id="fVoiceP">+</Symbol><Symbol id="fVoiceM">-</Symbol></Symbols></SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sP"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fCons" symbolValues="fConsP" /><FeatureValue feature="fVoice" symbolValues="fVoiceM" /></SegmentDefinition>
        <SegmentDefinition id="sT"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fCons" symbolValues="fConsP" /><FeatureValue feature="fVoice" symbolValues="fVoiceM" /></SegmentDefinition>
        <SegmentDefinition id="sK"><Representations><Representation>k</Representation></Representations><FeatureValue feature="fCons" symbolValues="fConsP" /><FeatureValue feature="fVoice" symbolValues="fVoiceM" /></SegmentDefinition>
        <SegmentDefinition id="sB"><Representations><Representation>b</Representation></Representations><FeatureValue feature="fCons" symbolValues="fConsP" /><FeatureValue feature="fVoice" symbolValues="fVoiceP" /></SegmentDefinition>
        <SegmentDefinition id="sA"><Representations><Representation>a</Representation></Representations><FeatureValue feature="fCons" symbolValues="fConsM" /><FeatureValue feature="fVoice" symbolValues="fVoiceP" /></SegmentDefinition>
        <SegmentDefinition id="sI"><Representations><Representation>i</Representation></Representations><FeatureValue feature="fCons" symbolValues="fConsM" /><FeatureValue feature="fVoice" symbolValues="fVoiceP" /></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncC"><Name>C</Name><Segment segment="sP" /><Segment segment="sT" /><Segment segment="sK" /><Segment segment="sB" /></SegmentNaturalClass>
      <SegmentNaturalClass id="ncV"><Name>V</Name><Segment segment="sA" /><Segment segment="sI" /></SegmentNaturalClass>
      <FeatureNaturalClass id="ncCons"><Name>Cons</Name><FeatureValue feature="fCons" symbolValues="fConsP" /></FeatureNaturalClass>
      <FeatureNaturalClass id="ncVoiceless"><Name>Voiceless</Name><FeatureValue feature="fVoice" symbolValues="fVoiceM" /></FeatureNaturalClass>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      {classes}
    </NaturalClasses>
    <Strata>
      <Stratum id="st1" characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="{rule_ids}">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions>
        <LexicalEntries>{entries}</LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
    )
}

fn redup_rule(id: &str, lhs_parts: &[&str], rhs_actions: &str) -> String {
    let lhs: String = lhs_parts
        .iter()
        .enumerate()
        .map(|(i, body)| format!(r#"<PhoneticSequence id="{id}_p{i}">{body}</PhoneticSequence>"#))
        .collect();
    format!(
        r#"<MorphologicalRule id="{id}" maxNumberOfApplications="1" requiredPartsOfSpeech="posN">
          <Name>{id}</Name>
          <MorphologicalSubrules>
            <MorphologicalSubrule id="{id}_a0">
              <MorphologicalInput>{lhs}</MorphologicalInput>
              <MorphologicalOutput>{rhs_actions}</MorphologicalOutput>
            </MorphologicalSubrule>
          </MorphologicalSubrules>
        </MorphologicalRule>"#
    )
}

fn ctx(nc: &str) -> String {
    format!(r#"<SimpleContext naturalClass="{nc}" />"#)
}

fn quant(min: u32, max: Option<u32>, body: &str) -> String {
    let max_val = max.map_or(-1, |m| m as i32);
    format!(
        r#"<OptionalSegmentSequence min="{min}" max="{max_val}">{body}</OptionalSegmentSequence>"#
    )
}

fn copy(part: usize) -> String {
    format!(r#"<CopyFromInput index="r0_p{part}" />"#)
}

fn copy_id(rule_id: &str, part: usize) -> String {
    format!(r#"<CopyFromInput index="{rule_id}_p{part}" />"#)
}

struct BuiltScreen {
    layers: CascadeLayers,
    screen: Screen,
    zone_states: usize,
}

impl BuiltScreen {
    fn check(&mut self, word: &str) -> Screened {
        let chars: Vec<u32> = match word
            .chars()
            .map(|c| self.layers.char_ids.get(&c).copied())
            .collect()
        {
            Some(c) => c,
            None => return Screened::No,
        };
        self.screen.screen(&chars)
    }
}

fn build_screen(g: &Grammar) -> BuiltScreen {
    let mut meter = BuildMeter::default_limits();
    let (layers, _) = build_cascade(g, false, &mut meter).expect("build cascade");
    let zone_states = layers.layers[1].state_count();
    let reduced = layers.screen_layers(ReduceCaps::default());
    let screen = Screen::new(&reduced.refs(), ScreenCaps::default());
    BuiltScreen {
        layers,
        screen,
        zone_states,
    }
}

fn screen_verdict(g: &Grammar, word: &str) -> Screened {
    build_screen(g).check(word)
}

fn morpher_parses(g: Arc<Grammar>, word: &str) -> bool {
    let m = Morpher::new(g, 200_000);
    !m.parse_word_opts(word, &ParseOptions::default())
        .analyses
        .is_empty()
}

#[test]
fn cv_bounded_redup_rejects_off_class_and_accepts_matching_nc() {
    let rule = redup_rule(
        "r0",
        &[
            &format!("{}{}", ctx("ncC"), ctx("ncV")),
            &quant(0, None, &ctx("ncAny")),
        ],
        &format!("{}{}{}", copy(0), copy(0), copy(1)),
    );
    let g = Arc::new(pg_grammar::load(&grammar_xml("", &rule, "r0", &["pati"])).expect("load"));
    let mut bs = build_screen(&g);
    assert!(
        bs.zone_states <= 8,
        "CV free copy should stay O(L): {}",
        bs.zone_states
    );

    for ok in ["pati", "papati", "kapati", "tipati", "bipati"] {
        assert_eq!(bs.check(ok), Screened::Yes, "expected Yes for {ok}");
    }
    for bad in ["aapati", "iipati", "pppati", "appati", "ppapati", "apati"] {
        assert_eq!(bs.check(bad), Screened::No, "expected No for {bad}");
    }
    assert!(morpher_parses(g, "papati"));
}

#[test]
fn cvccvc_len6_redup_stays_bounded_and_linear() {
    let cvccvc = format!(
        "{}{}{}{}{}{}",
        ctx("ncC"),
        ctx("ncV"),
        ctx("ncC"),
        ctx("ncC"),
        ctx("ncV"),
        ctx("ncC")
    );
    let rule = redup_rule("r0", &[&cvccvc], &format!("{}{}", copy(0), copy(0)));
    let g = Arc::new(pg_grammar::load(&grammar_xml("", &rule, "r0", &["patkap"])).expect("load"));
    let mut bs = build_screen(&g);
    assert!(
        bs.zone_states <= 16,
        "len=6 CVCCVC free copy should stay O(L), got {}",
        bs.zone_states
    );
    assert_eq!(bs.check("patkap"), Screened::Yes);
    assert_eq!(bs.check("patkappatkap"), Screened::Yes);
    // Different segment inside the same NC is still accepted (Slice 1 enforces NC_i, not equality).
    assert_eq!(bs.check("patkappitkib"), Screened::Yes);
    // Off-class and wrong lengths (5 and 7) must be rejected now that MAX_FREE_BOUND == 6.
    for bad in [
        "patkappatka",   // len 5 copy
        "patkappatkapa", // len 7 copy
        "patkapaaaaa",   // len 5 VV
        "patkapaaaaaa",  // len 6 VV
        "patkappataat",  // V where C expected
        "patkappatkapx", // unknown char
    ] {
        assert_eq!(bs.check(bad), Screened::No, "expected No for {bad}");
    }
    assert!(morpher_parses(g, "patkappatkap"));
}

#[test]
fn feature_class_and_alpha_var_stay_sound() {
    let alpha_voiceless = r#"<SimpleContext naturalClass="ncVoiceless"><AlphaVariables><AlphaVariable variableFeature="vCons" /></AlphaVariables></SimpleContext>"#;
    let alpha_def = r#"<VariableFeature id="vCons" name="c" phonologicalFeature="fCons" />"#;
    let rule = format!(
        r#"<MorphologicalRule id="r0" maxNumberOfApplications="1" requiredPartsOfSpeech="posN">
          <Name>r0</Name>
          <MorphologicalSubrules>
            <MorphologicalSubrule id="a0">
              <VariableFeatures>{alpha_def}</VariableFeatures>
              <MorphologicalInput>
                <PhoneticSequence id="r0_p0">{}{}</PhoneticSequence>
                <PhoneticSequence id="r0_p1">{}</PhoneticSequence>
              </MorphologicalInput>
              <MorphologicalOutput>{}{}{}</MorphologicalOutput>
            </MorphologicalSubrule>
          </MorphologicalSubrules>
        </MorphologicalRule>"#,
        ctx("ncCons"),
        alpha_voiceless,
        quant(0, None, &ctx("ncAny")),
        copy(0),
        copy(0),
        copy(1),
    );
    let g = Arc::new(pg_grammar::load(&grammar_xml("", &rule, "r0", &["pa", "kp"])).expect("load"));
    let mut bs = build_screen(&g);
    // ncCons = {p, t, k, b}; ncVoiceless = {p, t, k}; vowels = {a, i} must be rejected.
    assert_eq!(bs.check("ptpa"), Screened::Yes);
    assert_eq!(bs.check("bkpa"), Screened::Yes);
    assert_eq!(bs.check("bppa"), Screened::Yes);
    assert_eq!(bs.check("aapa"), Screened::No);
    assert_eq!(bs.check("pipa"), Screened::No);
    assert_eq!(bs.check("ppkpa"), Screened::No);
    assert_eq!(bs.check("papa"), Screened::No);
    assert!(morpher_parses(g, "kpkp"));
}

#[test]
fn unbounded_var_and_class_plus_preserve_arbitrary_length() {
    let var_rule = redup_rule(
        "r0",
        &[&quant(0, None, &ctx("ncAny"))],
        &format!("{}{}", copy_id("r0", 0), copy_id("r0", 0)),
    );
    let g_var =
        Arc::new(pg_grammar::load(&grammar_xml("", &var_rule, "r0", &["pa"])).expect("load"));
    let mut s_var = build_screen(&g_var);
    for ok in ["pa", "paa", "papatkiba", "paaiaiaiaiai"] {
        assert_eq!(s_var.check(ok), Screened::Yes, "VAR must accept {ok}");
    }

    let c_plus = redup_rule(
        "r0",
        &[&quant(1, None, &ctx("ncC")), &quant(0, None, &ctx("ncAny"))],
        &format!(
            "{}{}{}",
            copy_id("r0", 0),
            copy_id("r0", 0),
            copy_id("r0", 1)
        ),
    );
    let g_cp = Arc::new(pg_grammar::load(&grammar_xml("", &c_plus, "r0", &["pat"])).expect("load"));
    let mut s_cp = build_screen(&g_cp);
    for ok in ["pat", "ppat", "ptkpat", "ptkptkppat"] {
        assert_eq!(s_cp.check(ok), Screened::Yes, "[C]+ must accept {ok}");
    }
    for bad in ["apat", "aapat", "ptkapat"] {
        assert_eq!(s_cp.check(bad), Screened::No, "[C]+ must reject {bad}");
    }
    assert!(morpher_parses(g_cp, "ppat"));
}

#[test]
fn optional_quantifier_and_over_cap_len7_are_sound() {
    let opt_cv = format!("{}{}", quant(0, Some(1), &ctx("ncC")), ctx("ncV"));
    let rule_opt = redup_rule(
        "r0",
        &[&opt_cv, &quant(0, None, &ctx("ncAny"))],
        &format!("{}{}{}", copy(0), copy(0), copy(1)),
    );
    let g_opt =
        Arc::new(pg_grammar::load(&grammar_xml("", &rule_opt, "r0", &["ap"])).expect("load"));
    let mut s_opt = build_screen(&g_opt);
    assert_eq!(s_opt.check("aap"), Screened::Yes);
    assert_eq!(s_opt.check("paap"), Screened::Yes);
    assert_eq!(s_opt.check("ppap"), Screened::No);
    assert_eq!(s_opt.check("aaap"), Screened::No);

    let len7 = format!(
        "{}{}{}{}{}{}{}",
        ctx("ncC"),
        ctx("ncV"),
        ctx("ncC"),
        ctx("ncV"),
        ctx("ncC"),
        ctx("ncV"),
        ctx("ncC")
    );
    assert_eq!(MAX_FREE_BOUND, 6);
    let rule_7 = redup_rule("r0", &[&len7], &format!("{}{}", copy(0), copy(0)));
    let g_7 =
        Arc::new(pg_grammar::load(&grammar_xml("", &rule_7, "r0", &["patikip"])).expect("load"));
    let a = &g_7.mrules[0].affix_allomorphs().expect("allos")[0];
    assert!(matches!(classify(a), AlloShape::Redup(_)));
    let resolved = resolve_redup(a, |_| CopyNodeTokens::Set {
        tokens: vec![1, 2],
        may_be_boundary: false,
    })
    .expect("resolved");
    assert_eq!(
        resolved.suf,
        vec![Piece::Constrained(CopySpec::Unbounded {
            min: MAX_FREE_BOUND,
            tokens: Some(vec![1, 2]),
        })]
    );
    assert_eq!(screen_verdict(&g_7, "patikippatikip"), Screened::Yes);
    assert_eq!(screen_verdict(&g_7, "patikippatikipai"), Screened::Yes);
    assert_eq!(screen_verdict(&g_7, "patikippatik"), Screened::No);
    assert!(morpher_parses(g_7, "patikippatikip"));
}

#[test]
fn zone_redup_has_zero_false_no_against_morpher() {
    let cv = format!("{}{}", ctx("ncC"), ctx("ncV"));
    let rule = redup_rule(
        "r0",
        &[&cv, &quant(0, None, &ctx("ncAny"))],
        &format!("{}{}{}", copy(0), copy(0), copy(1)),
    );
    let g = Arc::new(
        pg_grammar::load(&grammar_xml("", &rule, "r0", &["pa", "ta", "ki"])).expect("load"),
    );
    let mut bs = build_screen(&g);
    let morpher = Morpher::new(g, 200_000);
    let alpha = ["p", "t", "k", "a", "i"];
    for s1 in alpha {
        for s2 in alpha {
            for stem in ["pa", "ta", "ki"] {
                let w = format!("{s1}{s2}{stem}");
                let hc = !morpher
                    .parse_word_opts(&w, &ParseOptions::default())
                    .analyses
                    .is_empty();
                if hc {
                    assert_ne!(bs.check(&w), Screened::No, "false No on HC-accepted {w}");
                }
            }
        }
    }
}

fn boundary_grammar_xml(featured: bool, with_phon: bool, nc_id: &str) -> String {
    let features = if featured {
        r#"<PhonologicalFeatureSystem>
      <SymbolicFeature id="fCons"><Name>cons</Name><Symbols><Symbol id="fConsP">+</Symbol><Symbol id="fConsM">-</Symbol></Symbols></SymbolicFeature>
    </PhonologicalFeatureSystem>"#
    } else {
        ""
    };
    let fv = |plus: bool| {
        if featured {
            let sym = if plus { "fConsP" } else { "fConsM" };
            format!(r#"<FeatureValue feature="fCons" symbolValues="{sym}" />"#)
        } else {
            String::new()
        }
    };
    let phon_attr = if with_phon {
        r#" phonologicalRules="prNoop""#
    } else {
        ""
    };
    let phon_rule = if with_phon {
        r#"<PhonologicalRuleDefinitions>
      <PhonologicalRule id="prNoop" multipleApplicationOrder="leftToRightIterative">
        <Name>prNoop</Name>
        <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncA" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules>
          <PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncA" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule>
        </PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>"#
    } else {
        ""
    };
    let rule = redup_rule(
        "r0",
        &[&ctx(nc_id), &quant(0, None, &ctx("ncAny"))],
        &format!(
            "{}<InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments>{}{}",
            copy(0),
            copy(0),
            copy(1)
        ),
    );
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>BdryNc</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    {features}
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="sP"><Representations><Representation>p</Representation></Representations>{}</SegmentDefinition>
        <SegmentDefinition id="sA"><Representations><Representation>a</Representation></Representations>{}</SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncA"><Name>A</Name><Segment segment="sA" /></SegmentNaturalClass>
      <SegmentNaturalClass id="ncSegAndBdry"><Name>SegAndBdry</Name><Segment segment="sP" /><Segment segment="bPlus" /></SegmentNaturalClass>
      <SegmentNaturalClass id="ncBdryOnly"><Name>BdryOnly</Name><Segment segment="bPlus" /></SegmentNaturalClass>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
    </NaturalClasses>
    {phon_rule}
    <Strata>
      <Stratum id="st1" characterDefinitionTable="t1" morphologicalRuleOrder="linear" morphologicalRules="r0"{phon_attr}>
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>{rule}</MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="le0" partOfSpeech="posN"><Allomorphs><Allomorph id="sa0"><PhoneticShape>+pa</PhoneticShape></Allomorph></Allomorphs><Gloss>g0</Gloss></LexicalEntry>
          <LexicalEntry id="le1" partOfSpeech="posN"><Allomorphs><Allomorph id="sa1"><PhoneticShape>pa</PhoneticShape></Allomorph></Allomorphs><Gloss>g1</Gloss></LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#,
        fv(true),
        fv(false),
    )
}

#[test]
fn segment_nat_class_with_boundary_stays_sound_across_all_four_modes() {
    use super::phon::{compile_nets, OpCaps};
    use super::recipe::RecipeCtx;

    for featured in [false, true] {
        for with_phon in [false, true] {
            // 1. Mixed {p, +}: must be optional (`required: false`) and allow only `p` as non-boundary.
            let g_mix = Arc::new(
                pg_grammar::load(&boundary_grammar_xml(featured, with_phon, "ncSegAndBdry"))
                    .expect("load mix"),
            );
            let nets = compile_nets(
                &g_mix,
                super::build::FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                &pg_cascade::Interrupt::never(),
            )
            .expect("nets");
            assert_eq!(nets.is_some(), with_phon);
            let ctx = RecipeCtx::new(&g_mix, nets.as_ref().map(|n| n.parts())).expect("ctx");
            let units: Vec<u32> = (0..g_mix.char_tables[0].len() as u32).collect();
            let a = &g_mix.mrules[0].affix_allomorphs().expect("allos")[0];
            let p_id = g_mix.char_tables[0].lookup_nfd("p").expect("p").0;
            let a_id = g_mix.char_tables[0].lookup_nfd("a").expect("a").0;
            let resolved = resolve_redup(a, |n| ctx.copy_node_tokens(n, &units)).expect("resolved");
            match &resolved.pre[..] {
                [Piece::Constrained(CopySpec::Bounded(steps)), Piece::Tok(ins)] => {
                    assert_eq!(ins, &vec![a_id]);
                    assert_eq!(steps.len(), 1, "featured={featured} with_phon={with_phon}");
                    assert!(
                        !steps[0].required,
                        "boundary-bearing class must be optional (featured={featured}, with_phon={with_phon})"
                    );
                    let toks = steps[0].tokens.as_ref().expect("set");
                    assert!(
                        toks.contains(&p_id),
                        "expected p in {toks:?} (featured={featured}, with_phon={with_phon})"
                    );
                    if !featured {
                        assert_eq!(toks, &vec![p_id]);
                    }
                }
                other => {
                    panic!("unexpected pre {other:?} (featured={featured}, with_phon={with_phon})")
                }
            }
            let mut bs = build_screen(&g_mix);
            let m = Morpher::new(g_mix, 200_000);
            for w in ["pa", "apa", "papa", "aapa"] {
                let hc = !m
                    .parse_word_opts(w, &ParseOptions::default())
                    .analyses
                    .is_empty();
                if hc {
                    assert_ne!(
                        bs.check(w),
                        Screened::No,
                        "false No on {w} (mix, featured={featured}, with_phon={with_phon})"
                    );
                }
            }
            assert_eq!(bs.check("apa"), Screened::Yes);
            assert_eq!(bs.check("papa"), Screened::Yes);
            if !featured {
                assert_eq!(bs.check("aapa"), Screened::No);
            }

            // 2. Boundary-only {+}: must emit no dead required step (`Bounded([])`).
            let g_only = Arc::new(
                pg_grammar::load(&boundary_grammar_xml(featured, with_phon, "ncBdryOnly"))
                    .expect("load only"),
            );
            let nets_only = compile_nets(
                &g_only,
                super::build::FOMA_BUILD_UNITS,
                OpCaps::SCREEN,
                &pg_cascade::Interrupt::never(),
            )
            .expect("nets");
            let ctx_only =
                RecipeCtx::new(&g_only, nets_only.as_ref().map(|n| n.parts())).expect("ctx");
            let units_only: Vec<u32> = (0..g_only.char_tables[0].len() as u32).collect();
            let a_only = &g_only.mrules[0].affix_allomorphs().expect("allos")[0];
            let a_only_id = g_only.char_tables[0].lookup_nfd("a").expect("a").0;
            let resolved_only =
                resolve_redup(a_only, |n| ctx_only.copy_node_tokens(n, &units_only))
                    .expect("resolved");
            match &resolved_only.pre[..] {
                [Piece::Constrained(CopySpec::Bounded(steps)), Piece::Tok(ins)] => {
                    assert_eq!(ins, &vec![a_only_id]);
                    for s in steps {
                        assert!(
                            !s.required,
                            "boundary-only class must never emit a required step (featured={featured}, with_phon={with_phon})"
                        );
                    }
                    if !featured {
                        assert!(steps.is_empty(), "featured=false should skip dead step");
                    }
                }
                other => panic!(
                    "unexpected pre {other:?} (only, featured={featured}, with_phon={with_phon})"
                ),
            }
            let mut bs_only = build_screen(&g_only);
            let m_only = Morpher::new(g_only, 200_000);
            for w in ["pa", "apa", "papa"] {
                let hc = !m_only
                    .parse_word_opts(w, &ParseOptions::default())
                    .analyses
                    .is_empty();
                if hc {
                    assert_ne!(
                        bs_only.check(w),
                        Screened::No,
                        "false No on {w} (only, featured={featured}, with_phon={with_phon})"
                    );
                }
            }
            assert_eq!(bs_only.check("apa"), Screened::Yes);
            if !featured {
                assert_eq!(bs_only.check("papa"), Screened::No);
            }
        }
    }
}

#[test]
fn quantifier_over_zero_step_child_exits_immediately() {
    let body = quant(0, Some(100_000), &ctx("ncBdryOnly"));
    let rule = redup_rule(
        "r0",
        &[&body, &quant(0, None, &ctx("ncAny"))],
        &format!("{}{}{}", copy(0), copy(0), copy(1)),
    );
    let g = pg_grammar::load(&grammar_xml("", &rule, "r0", &["pa"]).replace(
        "</SegmentDefinitions>",
        r#"</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>"#,
    ).replace(
        "</NaturalClasses>",
        r#"<SegmentNaturalClass id="ncBdryOnly"><Name>BdryOnly</Name><Segment segment="bPlus" /></SegmentNaturalClass></NaturalClasses>"#,
    ))
    .expect("load");
    let a = &g.mrules[0].affix_allomorphs().expect("allos")[0];
    let resolved = resolve_redup(a, |_| CopyNodeTokens::Set {
        tokens: vec![],
        may_be_boundary: true,
    })
    .expect("resolved");
    assert_eq!(
        resolved.pre,
        vec![Piece::Constrained(CopySpec::Bounded(vec![]))]
    );
}
