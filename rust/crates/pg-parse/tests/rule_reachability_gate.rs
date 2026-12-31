//! Per-word affix segment reachability and compounding/affix category propagation.

use pg_parse::engine_config::{CacheSwitches, EngineSwitches};
use pg_parse::{EngineConfig, Morpher, ParseOptions, ParseRun};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::{TraceHandle, TreeTraceSink};
use std::cell::Cell;
use std::sync::Arc;

#[derive(Default)]
struct NoMatchCounter(Cell<usize>);

impl Recorder for NoMatchCounter {
    fn record(&self, decision: Decision<'_>) {
        if matches!(decision, Decision::MorphPatternNoMatch { .. }) {
            self.0.set(self.0.get() + 1);
        }
    }
}

fn sorted(mut v: Vec<(String, String)>) -> Vec<(String, String)> {
    v.sort();
    v
}

fn build_pair(xml: &str) -> (Morpher, Morpher) {
    let g = Arc::new(pg_grammar::load(xml).unwrap_or_else(|e| panic!("load failed: {e}")));
    let on = EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                rule_reachability: true,
                ..CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let off = EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                rule_reachability: false,
                ..CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g);
    (on, off)
}

fn recorded(m: &Morpher, word: &str) -> (usize, usize) {
    let recorder = NoMatchCounter::default();
    let run = ParseRun::default().observer(&recorder);
    let out = m.parse_word_run(word, &ParseOptions::default(), &run).0;
    (out.work_steps, recorder.0.get())
}

fn counted(m: &Morpher, word: &str) -> usize {
    let stats = m.stats_collector();
    let run = ParseRun::default().stats(&stats);
    m.parse_word_run(word, &ParseOptions::default(), &run)
        .0
        .work_steps
}

fn trace_events(sink: &TreeTraceSink) -> Vec<String> {
    fn walk(sink: &TreeTraceSink, h: TraceHandle, out: &mut Vec<String>) {
        let n = sink.node(h);
        out.push(format!(
            "{:?} {:?} {:?} {:?}",
            n.type_, n.source, n.subrule_index, n.failure_reason
        ));
        for &c in &n.children {
            walk(sink, c, out);
        }
    }
    let mut out = Vec::new();
    if let Some(root) = sink.root() {
        walk(sink, root, &mut out);
    }
    out
}

fn assert_parity_and_reports(on: &Morpher, off: &Morpher, word: &str) -> (usize, usize) {
    let a = on.parse_word(word);
    let b = off.parse_word(word);
    assert_eq!(
        sorted(a.analyses.clone()),
        sorted(b.analyses.clone()),
        "analyses differ for {word}"
    );
    let (rec_on_steps, _rec_on_count) = recorded(on, word);
    assert_eq!(rec_on_steps, a.work_steps, "recorded steps for {word}");
    assert_eq!(counted(on, word), a.work_steps, "stats steps for {word}");

    let (sink_on, sink_off) = (TreeTraceSink::new(), TreeTraceSink::new());
    let _ = on.parse_word_run(
        word,
        &ParseOptions::default(),
        &ParseRun::default().trace(&sink_on),
    );
    let _ = off.parse_word_run(
        word,
        &ParseOptions::default(),
        &ParseRun::default().trace(&sink_off),
    );
    assert_eq!(
        trace_events(&sink_on),
        trace_events(&sink_off),
        "tree trace differs for {word}"
    );
    (a.work_steps, b.work_steps)
}

const ANY_STEM: &str = r#"<PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>"#;

fn prefix_rule(id: &str, seg: &str, req_pos: &str, out_pos: &str) -> String {
    let out_attr = if out_pos.is_empty() {
        String::new()
    } else {
        format!(r#" outputPartOfSpeech="{out_pos}""#)
    };
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{req_pos}"{out_attr}>
          <Name>{id}</Name><MorphemeId>{id}M</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="{id}Sub">
            <MorphologicalInput>{ANY_STEM}</MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>{seg}+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#
    )
}

fn suffix_rule(id: &str, seg: &str, req_pos: &str, out_pos: &str) -> String {
    let out_attr = if out_pos.is_empty() {
        String::new()
    } else {
        format!(r#" outputPartOfSpeech="{out_pos}""#)
    };
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="{req_pos}"{out_attr}>
          <Name>{id}</Name><MorphemeId>{id}M</MorphemeId>
          <MorphologicalSubrules><MorphologicalSubrule id="{id}Sub">
            <MorphologicalInput>{ANY_STEM}</MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+{seg}</PhoneticShape></InsertSegments></MorphologicalOutput>
          </MorphologicalSubrule></MorphologicalSubrules>
        </MorphologicalRule>"#
    )
}

fn digit_and_hyphen_grammar(
    order: &str,
    extra_prules: &str,
    extra_prule_refs: &str,
    extra_mrules: &str,
    extra_mrule_refs: &str,
) -> String {
    let mut segs = String::new();
    let mut nc = String::new();
    for ch in [
        "k", "i", "t", "a", "p", "l", "r", "e", "v", "m", "n", "s", "d", "o", "u", "x", "-", "0",
        "1", "2", "3", "4", "5", "6", "7", "8", "9",
    ] {
        let id = match ch {
            "-" => "cHyp".to_string(),
            _ => format!("c{ch}"),
        };
        segs.push_str(&format!(
            r#"<SegmentDefinition id="{id}"><Representations><Representation>{ch}</Representation></Representations></SegmentDefinition>"#
        ));
        nc.push_str(&format!(r#"<Segment segment="{id}" />"#));
    }
    let mut rules = String::new();
    let mut refs = String::new();
    // Ordinary suffixes used by test words.
    for (id, shape) in [("sufL", "ler"), ("sufM", "im"), ("sufK", "ta")] {
        rules.push_str(&suffix_rule(id, shape, "posN", ""));
        refs.push_str(&format!("{id} "));
    }
    // Ten digit prefixes.
    for d in '0'..='9' {
        let id = format!("preD{d}");
        rules.push_str(&prefix_rule(&id, &d.to_string(), "posN", ""));
        refs.push_str(&format!("{id} "));
    }
    // Hyphen prefix producing a category no root holds, chained through two compound rules.
    rules.push_str(&prefix_rule("preHyp", "-", "posN", "posHyp"));
    refs.push_str("preHyp ");
    rules.push_str(
        r#"<CompoundingRule id="cpdHyp" headPartsOfSpeech="posHyp" nonHeadPartsOfSpeech="posN" outputPartOfSpeech="posCpd">
          <Name>cpdHyp</Name>
          <CompoundingSubrules><CompoundingSubrule>
            <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
            <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="n" /><CopyFromInput index="h" /></MorphologicalOutput>
          </CompoundingSubrule></CompoundingSubrules>
        </CompoundingRule>
        <CompoundingRule id="cpdChain" headPartsOfSpeech="posCpd" nonHeadPartsOfSpeech="posN">
          <Name>cpdChain</Name>
          <CompoundingSubrules><CompoundingSubrule>
            <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
            <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="n" /><CopyFromInput index="h" /></MorphologicalOutput>
          </CompoundingSubrule></CompoundingSubrules>
        </CompoundingRule>"#,
    );
    refs.push_str("cpdHyp cpdChain ");
    rules.push_str(extra_mrules);
    refs.push_str(extra_mrule_refs);

    let prule_block = if extra_prules.is_empty() {
        String::new()
    } else {
        format!("<PhonologicalRuleDefinitions>{extra_prules}</PhonologicalRuleDefinitions>")
    };
    let prule_ref_attr = if extra_prule_refs.is_empty() {
        String::new()
    } else {
        format!(r#" phonologicalRules="{extra_prule_refs}""#)
    };

    format!(
        r#"<HermitCrabInput><Language><Name>Reachability</Name>
          <PartsOfSpeech>
            <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
            <PartOfSpeech id="posHyp"><Name>Hyp</Name></PartOfSpeech>
            <PartOfSpeech id="posCpd"><Name>Cpd</Name></PartOfSpeech>
          </PartsOfSpeech>
          <CharacterDefinitionTable id="t1"><Name>Main</Name>
            <SegmentDefinitions>{segs}</SegmentDefinitions>
            <BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
          </CharacterDefinitionTable>
          <NaturalClasses>
            <SegmentNaturalClass id="ncAny"><Name>Any</Name>{nc}</SegmentNaturalClass>
          </NaturalClasses>
          {prule_block}
          <Strata>
            <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="{order}" morphologicalRules="{refs}"{prule_ref_attr}>
              <Name>Main</Name>
              <MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions>
              <LexicalEntries>
                <LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>tap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
                <LexicalEntry id="e2" partOfSpeech="posN"><MorphemeId>R2</MorphemeId><Allomorphs><Allomorph id="a2"><PhoneticShape>ev</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
                <LexicalEntry id="e3" partOfSpeech="posN"><MorphemeId>R3</MorphemeId><Allomorphs><Allomorph id="a3"><PhoneticShape>pal</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
              </LexicalEntries>
            </Stratum>
          </Strata>
        </Language></HermitCrabInput>"#
    )
}

fn bare_turkish_like_grammar(order: &str) -> String {
    let mut segs = String::new();
    let mut nc = String::new();
    for ch in [
        "k", "i", "t", "a", "p", "l", "r", "e", "v", "m", "n", "s", "d", "o", "u", "x",
    ] {
        let id = format!("c{ch}");
        segs.push_str(&format!(
            r#"<SegmentDefinition id="{id}"><Representations><Representation>{ch}</Representation></Representations></SegmentDefinition>"#
        ));
        nc.push_str(&format!(r#"<Segment segment="{id}" />"#));
    }
    let mut rules = String::new();
    let mut refs = String::new();
    for (id, shape) in [("sufL", "ler"), ("sufM", "im"), ("sufK", "ta")] {
        rules.push_str(&suffix_rule(id, shape, "posN", ""));
        refs.push_str(&format!("{id} "));
    }
    format!(
        r#"<HermitCrabInput><Language><Name>BareReachability</Name>
          <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
          <CharacterDefinitionTable id="t1"><Name>Main</Name>
            <SegmentDefinitions>{segs}</SegmentDefinitions>
            <BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
          </CharacterDefinitionTable>
          <NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name>{nc}</SegmentNaturalClass></NaturalClasses>
          <Strata>
            <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="{order}" morphologicalRules="{refs}">
              <Name>Main</Name>
              <MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions>
              <LexicalEntries>
                <LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>tap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
                <LexicalEntry id="e2" partOfSpeech="posN"><MorphemeId>R2</MorphemeId><Allomorphs><Allomorph id="a2"><PhoneticShape>ev</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
                <LexicalEntry id="e3" partOfSpeech="posN"><MorphemeId>R3</MorphemeId><Allomorphs><Allomorph id="a3"><PhoneticShape>pal</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
              </LexicalEntries>
            </Stratum>
          </Strata>
        </Language></HermitCrabInput>"#
    )
}

#[test]
fn digit_prefixes_and_hyphen_compound_are_skipped_without_surface_trigger() {
    let xml = digit_and_hyphen_grammar("unordered", "", "", "", "");
    let (on, off) = build_pair(&xml);

    let mut plain_on = 0;
    let mut plain_off = 0;
    for word in ["tap", "tapler", "tapim", "tapta", "evler", "evim", "paller"] {
        let (s_on, s_off) = assert_parity_and_reports(&on, &off, word);
        assert!(
            !on.parse_word(word).analyses.is_empty(),
            "{word} must parse"
        );
        plain_on += s_on;
        plain_off += s_off;
    }
    eprintln!(
        "digit_and_hyphen unordered: on={plain_on} off={plain_off} ({:.1}%)",
        (plain_on as f64 / plain_off as f64 - 1.0) * 100.0
    );
    assert!(
        plain_on < plain_off,
        "expected step reduction without digits/hyphen: on={plain_on} off={plain_off}"
    );
    // Compare directly against a bare grammar without any digit/hyphen/compound rules.
    let bare_xml = bare_turkish_like_grammar("unordered");
    let bare_g = Arc::new(pg_grammar::load(&bare_xml).unwrap());
    let bare = EngineConfig::cli().with_work_cap(usize::MAX).build(bare_g);
    let bare_steps: usize = ["tap", "tapler", "tapim", "tapta", "evler", "evim", "paller"]
        .iter()
        .map(|w| bare.parse_word(w).work_steps)
        .sum();
    eprintln!(
        "digit_and_hyphen vs bare: on={plain_on} bare={bare_steps} ({:.1}%)",
        (plain_on as f64 / bare_steps as f64 - 1.0) * 100.0
    );
    assert_eq!(
        plain_on, bare_steps,
        "dead digit/hyphen/compound rules must add zero work steps"
    );

    // Words containing digits or hyphens keep exact readings.
    for word in ["0tap", "3evler", "9tapim", "-tap", "ev-tap"] {
        assert_parity_and_reports(&on, &off, word);
        assert!(
            !on.parse_word(word).analyses.is_empty(),
            "{word} must still parse"
        );
    }
    // Three-stem word respects default max_stem_count parity.
    assert_parity_and_reports(&on, &off, "pal-ev-tap");
}

#[test]
fn linear_stratum_skips_dead_digit_and_hyphen_rules() {
    let xml = digit_and_hyphen_grammar("linear", "", "", "", "");
    let (on, off) = build_pair(&xml);

    let mut plain_on = 0;
    let mut plain_off = 0;
    for word in ["tap", "tapler", "evler", "paller"] {
        let (s_on, s_off) = assert_parity_and_reports(&on, &off, word);
        plain_on += s_on;
        plain_off += s_off;
    }
    eprintln!(
        "digit_and_hyphen linear: on={plain_on} off={plain_off} ({:.1}%)",
        (plain_on as f64 / plain_off as f64 - 1.0) * 100.0
    );
    assert!(
        plain_on < plain_off,
        "expected step reduction in linear stratum: on={plain_on} off={plain_off}"
    );
    for word in ["0tap", "-tap", "ev-tap"] {
        assert_parity_and_reports(&on, &off, word);
        assert!(
            !on.parse_word(word).analyses.is_empty(),
            "{word} must still parse"
        );
    }
}

#[test]
fn many_absent_affixes_drop_before_cascade() {
    let mut segs = String::new();
    let mut nc = String::new();
    let base_chars = ['t', 'a', 'p', 'e', 'v', 'l', 'r', 'i', 'm'];
    for ch in base_chars {
        segs.push_str(&format!(
            r#"<SegmentDefinition id="c{ch}"><Representations><Representation>{ch}</Representation></Representations></SegmentDefinition>"#
        ));
        nc.push_str(&format!(r#"<Segment segment="c{ch}" />"#));
    }
    let absent_chars: Vec<char> = ('b'..='z')
        .filter(|c| !base_chars.contains(c))
        .chain('0'..='9')
        .collect();
    for ch in &absent_chars {
        segs.push_str(&format!(
            r#"<SegmentDefinition id="c{ch}"><Representations><Representation>{ch}</Representation></Representations></SegmentDefinition>"#
        ));
        nc.push_str(&format!(r#"<Segment segment="c{ch}" />"#));
    }
    let mut rules = String::new();
    let mut refs = String::new();
    for (id, shape) in [("sufL", "ler"), ("sufM", "im")] {
        rules.push_str(&suffix_rule(id, shape, "posN", ""));
        refs.push_str(&format!("{id} "));
    }
    for (i, ch) in absent_chars.iter().take(20).enumerate() {
        let p = format!("preA{i}");
        let s = format!("sufA{i}");
        rules.push_str(&prefix_rule(&p, &ch.to_string(), "posN", ""));
        rules.push_str(&suffix_rule(&s, &ch.to_string(), "posN", ""));
        refs.push_str(&format!("{p} {s} "));
    }
    let xml = format!(
        r#"<HermitCrabInput><Language><Name>FortyAffixes</Name>
          <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
          <CharacterDefinitionTable id="t1"><Name>Main</Name>
            <SegmentDefinitions>{segs}</SegmentDefinitions>
            <BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
          </CharacterDefinitionTable>
          <NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name>{nc}</SegmentNaturalClass></NaturalClasses>
          <Strata>
            <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="{refs}">
              <Name>Main</Name>
              <MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions>
              <LexicalEntries>
                <LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>tap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
              </LexicalEntries>
            </Stratum>
          </Strata>
        </Language></HermitCrabInput>"#
    );
    let (on, off) = build_pair(&xml);
    let (s_on, s_off) = assert_parity_and_reports(&on, &off, "taplerim");
    assert_eq!(
        recorded(&on, "taplerim").1,
        recorded(&off, "taplerim").1,
        "recorder count must match for segment-dead affixes"
    );
    assert!(!on.parse_word("taplerim").analyses.is_empty());
    eprintln!(
        "40 absent affixes: on={s_on} off={s_off} ({:.1}%)",
        (s_on as f64 / s_off as f64 - 1.0) * 100.0
    );
    assert!(
        s_on + 100 < s_off,
        "expected >100 fewer steps with 40 absent affixes: on={s_on} off={s_off}"
    );
    let trigger = format!("{}tap", absent_chars[0]);
    assert_parity_and_reports(&on, &off, &trigger);
    assert!(!on.parse_word(&trigger).analyses.is_empty());
}

#[test]
fn deletion_prule_keeps_hyphen_prefix_and_compound_live() {
    // Delete hyphen anywhere, so surface "evtap" still derives from "ev-tap".
    let prule = r#"<PhonologicalRule id="delHyp" multipleApplicationOrder="leftToRightIterative">
      <Name>delHyp</Name>
      <PhoneticInput><PhoneticSequence><Segment segment="cHyp" /></PhoneticSequence></PhoneticInput>
      <PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput /></PhonologicalSubrule></PhonologicalSubrules>
    </PhonologicalRule>"#;
    let xml = digit_and_hyphen_grammar("unordered", prule, "delHyp", "", "");
    let (on, off) = build_pair(&xml);
    for word in ["tap", "evtap"] {
        assert_parity_and_reports(&on, &off, word);
    }
    let readings = on.parse_word("evtap").analyses;
    assert!(
        readings.iter().any(|(gloss, _)| gloss.contains("preHypM")),
        "deletion prule must keep preHyp and cpdHyp live: {readings:?}"
    );
}

#[test]
fn mutation_prule_keeps_hyphen_prefix_and_compound_live() {
    // Turn hyphen into 'x', so surface "evxtap" derives from "ev-tap".
    let prule = r#"<PhonologicalRule id="hypToX" multipleApplicationOrder="leftToRightIterative">
      <Name>hypToX</Name>
      <PhoneticInput><PhoneticSequence><Segment segment="cHyp" /></PhoneticSequence></PhoneticInput>
      <PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment="cx" /></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules>
    </PhonologicalRule>"#;
    let xml = digit_and_hyphen_grammar("unordered", prule, "hypToX", "", "");
    let (on, off) = build_pair(&xml);
    assert_parity_and_reports(&on, &off, "evxtap");
    let readings = on.parse_word("evxtap").analyses;
    assert!(
        readings.iter().any(|(gloss, _)| gloss.contains("preHypM")),
        "mutation prule must keep preHyp and cpdHyp live: {readings:?}"
    );
    // A word without 'x' or '-' still drops preHyp and cpdHyp safely.
    let (s_on, s_off) = assert_parity_and_reports(&on, &off, "tapler");
    assert!(s_on < s_off, "on={s_on} off={s_off}");
}

#[test]
fn impure_truncating_affix_keeps_hyphen_prefix_and_compound_live() {
    // A suffix that deletes trailing '-', restoring '-' during analysis before preHyp runs.
    let trunc = r#"<MorphologicalRule id="truncHyp" requiredPartsOfSpeech="posHyp">
      <Name>truncHyp</Name><MorphemeId>truncHypM</MorphemeId>
      <MorphologicalSubrules><MorphologicalSubrule id="truncHypSub">
        <MorphologicalInput>
          <PhoneticSequence id="h"><Segment segment="cHyp" /></PhoneticSequence>
          <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
        </MorphologicalInput>
        <MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
      </MorphologicalSubrule></MorphologicalSubrules>
    </MorphologicalRule>"#;
    let xml = digit_and_hyphen_grammar("unordered", "", "", trunc, "truncHyp");
    let (on, off) = build_pair(&xml);
    assert_parity_and_reports(&on, &off, "tap");
    assert_parity_and_reports(&on, &off, "evtap");
}

#[test]
fn featured_natural_class_prule_keeps_affix_live() {
    let xml = r#"<HermitCrabInput><Language><Name>FeaturedReachability</Name>
      <PartsOfSpeech>
        <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
        <PartOfSpeech id="posX"><Name>X</Name></PartOfSpeech>
      </PartsOfSpeech>
      <PhonologicalFeatureSystem>
        <SymbolicFeature id="fVoice"><Name>voice</Name><Symbols>
          <Symbol id="vPlus">+</Symbol>
          <Symbol id="vMinus">-</Symbol>
        </Symbols></SymbolicFeature>
        <SymbolicFeature id="fPlace"><Name>place</Name><Symbols>
          <Symbol id="vLab">lab</Symbol>
          <Symbol id="vAlv">alv</Symbol>
        </Symbols></SymbolicFeature>
      </PhonologicalFeatureSystem>
      <CharacterDefinitionTable id="t1"><Name>Main</Name>
        <SegmentDefinitions>
          <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations><FeatureValue feature="fVoice" symbolValues="vMinus" /><FeatureValue feature="fPlace" symbolValues="vLab" /></SegmentDefinition>
          <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations><FeatureValue feature="fVoice" symbolValues="vPlus" /><FeatureValue feature="fPlace" symbolValues="vLab" /></SegmentDefinition>
          <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations><FeatureValue feature="fVoice" symbolValues="vMinus" /><FeatureValue feature="fPlace" symbolValues="vAlv" /></SegmentDefinition>
          <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        </SegmentDefinitions>
        <BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
      </CharacterDefinitionTable>
      <NaturalClasses>
        <SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cP" /><Segment segment="cB" /><Segment segment="cT" /><Segment segment="cA" /></SegmentNaturalClass>
        <FeatureNaturalClass id="ncVoicePlus"><Name>voiced</Name><FeatureValue feature="fVoice" symbolValues="vPlus" /></FeatureNaturalClass>
        <FeatureNaturalClass id="ncVoiceMinus"><Name>voiceless</Name><FeatureValue feature="fVoice" symbolValues="vMinus" /></FeatureNaturalClass>
      </NaturalClasses>
      <PhonologicalRuleDefinitions>
        <PhonologicalRule id="devoice" multipleApplicationOrder="leftToRightIterative">
          <Name>devoice</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncVoicePlus" /></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncVoiceMinus" /></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>
      </PhonologicalRuleDefinitions>
      <Strata>
        <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" phonologicalRules="devoice" morphologicalRules="preB cpdX">
          <Name>Main</Name>
          <MorphologicalRuleDefinitions>
            <MorphologicalRule id="preB" requiredPartsOfSpeech="posN" outputPartOfSpeech="posX">
              <Name>preB</Name><MorphemeId>preBM</MorphemeId>
              <MorphologicalSubrules><MorphologicalSubrule id="preBSub">
                <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>b+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
              </MorphologicalSubrule></MorphologicalSubrules>
            </MorphologicalRule>
            <CompoundingRule id="cpdX" headPartsOfSpeech="posX" nonHeadPartsOfSpeech="posN">
              <Name>cpdX</Name>
              <CompoundingSubrules><CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="n" /><CopyFromInput index="h" /></MorphologicalOutput>
              </CompoundingSubrule></CompoundingSubrules>
            </CompoundingRule>
          </MorphologicalRuleDefinitions>
          <LexicalEntries>
            <LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>ta</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
          </LexicalEntries>
        </Stratum>
      </Strata>
    </Language></HermitCrabInput>"#;
    let (on, off) = build_pair(xml);
    // Surface "p" can unapply devoicing to "b", so preB and cpdX must stay live.
    assert_parity_and_reports(&on, &off, "tapa");
    // Surface "pta" derives from "b+ta" (preB on root "ta") devoiced to "pta".
    assert_parity_and_reports(&on, &off, "pta");
    let readings = on.parse_word("pta").analyses;
    assert!(
        readings.iter().any(|(gloss, _)| gloss.contains("preBM")),
        "devoicing prule must keep preB live: {readings:?}"
    );
    // Surface "t" also matches ncVoiceMinus -> devoiced -> ncVoicePlus, so parity holds.
    assert_parity_and_reports(&on, &off, "tata");
}

#[test]
fn non_head_mpr_and_template_slots_respect_reachability() {
    let xml = r#"<HermitCrabInput><Language><Name>TemplateAndMpr</Name>
      <PartsOfSpeech>
        <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      </PartsOfSpeech>
      <MorphologicalPhonologicalRuleFeatures>
        <MorphologicalPhonologicalRuleFeature id="mHyp">hyp</MorphologicalPhonologicalRuleFeature>
      </MorphologicalPhonologicalRuleFeatures>
      <CharacterDefinitionTable id="t1"><Name>Main</Name>
        <SegmentDefinitions>
          <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cHyp"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="c0"><Representations><Representation>0</Representation></Representations></SegmentDefinition>
        </SegmentDefinitions>
        <BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
      </CharacterDefinitionTable>
      <NaturalClasses>
        <SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cT" /><Segment segment="cA" /><Segment segment="cP" /><Segment segment="cHyp" /><Segment segment="c0" /></SegmentNaturalClass>
      </NaturalClasses>
      <Strata>
        <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="cpdMpr">
          <Name>Main</Name>
          <MorphologicalRuleDefinitions>
            <MorphologicalRule id="preHyp" requiredPartsOfSpeech="posN" isTemplateRule="true">
              <Name>preHyp</Name><MorphemeId>preHypM</MorphemeId>
              <MorphologicalSubrules><MorphologicalSubrule id="preHypSub" outputMprFeatures="mHyp">
                <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>-+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
              </MorphologicalSubrule></MorphologicalSubrules>
            </MorphologicalRule>
            <MorphologicalRule id="preZero" requiredPartsOfSpeech="posN" isTemplateRule="true">
              <Name>preZero</Name><MorphemeId>preZeroM</MorphemeId>
              <MorphologicalSubrules><MorphologicalSubrule id="preZeroSub">
                <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>0+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
              </MorphologicalSubrule></MorphologicalSubrules>
            </MorphologicalRule>
            <CompoundingRule id="cpdMpr" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posN" nonHeadProdRestrictionsMprFeatures="mHyp" inflectBeforeCompounding="true">
              <Name>cpdMpr</Name>
              <CompoundingSubrules><CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput><PhoneticSequence id="n"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="n" /><CopyFromInput index="h" /></MorphologicalOutput>
              </CompoundingSubrule></CompoundingSubrules>
            </CompoundingRule>
          </MorphologicalRuleDefinitions>
          <AffixTemplates>
            <AffixTemplate requiredPartsOfSpeech="posN">
              <Name>tpl</Name>
              <Slot morphologicalRules="preHyp preZero" optional="true"><Name>S1</Name></Slot>
            </AffixTemplate>
          </AffixTemplates>
          <LexicalEntries>
            <LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>tap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
          </LexicalEntries>
        </Stratum>
      </Strata>
    </Language></HermitCrabInput>"#;
    let (on, off) = build_pair(xml);
    let (s_on, s_off) = assert_parity_and_reports(&on, &off, "tap");
    eprintln!(
        "template + non-head MPR: on={s_on} off={s_off} ({:.1}%)",
        (s_on as f64 / s_off as f64 - 1.0) * 100.0
    );
    assert!(s_on < s_off, "on={s_on} off={s_off}");
    assert_parity_and_reports(&on, &off, "0tap");
    assert_parity_and_reports(&on, &off, "-tap");
}

#[test]
fn impure_non_head_compounding_keeps_affix_and_compound_live() {
    let xml = r#"<HermitCrabInput><Language><Name>ImpureNonHead</Name>
      <PartsOfSpeech>
        <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
        <PartOfSpeech id="posHyp"><Name>Hyp</Name></PartOfSpeech>
      </PartsOfSpeech>
      <CharacterDefinitionTable id="t1"><Name>Main</Name>
        <SegmentDefinitions>
          <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cV"><Representations><Representation>v</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
          <SegmentDefinition id="cHyp"><Representations><Representation>-</Representation></Representations></SegmentDefinition>
        </SegmentDefinitions>
        <BoundaryDefinitions><BoundaryDefinition id="bPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>
      </CharacterDefinitionTable>
      <NaturalClasses>
        <SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cE" /><Segment segment="cV" /><Segment segment="cT" /><Segment segment="cA" /><Segment segment="cP" /><Segment segment="cHyp" /></SegmentNaturalClass>
      </NaturalClasses>
      <Strata>
        <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="preHyp cpdImpure">
          <Name>Main</Name>
          <MorphologicalRuleDefinitions>
            <MorphologicalRule id="preHyp" requiredPartsOfSpeech="posN" outputPartOfSpeech="posHyp">
              <Name>preHyp</Name><MorphemeId>preHypM</MorphemeId>
              <MorphologicalSubrules><MorphologicalSubrule id="preHypSub">
                <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><InsertSegments><PhoneticShape>-+</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
              </MorphologicalSubrule></MorphologicalSubrules>
            </MorphologicalRule>
            <CompoundingRule id="cpdImpure" headPartsOfSpeech="posN" nonHeadPartsOfSpeech="posHyp" deriveBeforeCompounding="true">
              <Name>cpdImpure</Name>
              <CompoundingSubrules><CompoundingSubrule>
                <HeadMorphologicalInput><PhoneticSequence id="h"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
                <NonHeadMorphologicalInput>
                  <PhoneticSequence id="n0"><Segment segment="cHyp" /></PhoneticSequence>
                  <PhoneticSequence id="n1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                </NonHeadMorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="n1" /><CopyFromInput index="h" /></MorphologicalOutput>
              </CompoundingSubrule></CompoundingSubrules>
            </CompoundingRule>
          </MorphologicalRuleDefinitions>
          <LexicalEntries>
            <LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>ev</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
            <LexicalEntry id="e2" partOfSpeech="posN"><MorphemeId>R2</MorphemeId><Allomorphs><Allomorph id="a2"><PhoneticShape>tap</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
          </LexicalEntries>
        </Stratum>
      </Strata>
    </Language></HermitCrabInput>"#;
    let (on, off) = build_pair(xml);
    assert_parity_and_reports(&on, &off, "evtap");
    let readings = on.parse_word("evtap").analyses;
    assert!(
        readings
            .iter()
            .any(|(gloss, form)| gloss == "R1+R2" && form == "evtap"),
        "impure non-head compounding must keep preHyp and cpdImpure live: {readings:?}"
    );
}

#[derive(Default)]
struct SaturatedCounter {
    events: Cell<usize>,
    skipped: Cell<usize>,
}

impl Recorder for SaturatedCounter {
    fn record(&self, _decision: Decision<'_>) {
        self.events.set(self.events.get() + 1);
    }

    fn is_saturated(&self) -> bool {
        true
    }

    fn note_skipped_replay(&self) {
        self.skipped.set(self.skipped.get() + 1);
    }
}

#[test]
fn saturated_recorder_stats_isolation_and_tight_work_cap_preserve_parity() {
    let xml = digit_and_hyphen_grammar("unordered", "", "", "", "");
    let g = Arc::new(pg_grammar::load(&xml).unwrap());
    let on = EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                rule_reachability: true,
                ..CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let word = "tapler";
    let plain = on.parse_word(word);

    // Saturated recorder skips dead-rule replay and records the skip.
    let sat = SaturatedCounter::default();
    let sat_out = on
        .parse_word_run(
            word,
            &ParseOptions::default(),
            &ParseRun::default().observer(&sat),
        )
        .0;
    let off = EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                rule_reachability: false,
                ..CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let sat_off = SaturatedCounter::default();
    let _ = off.parse_word_run(
        word,
        &ParseOptions::default(),
        &ParseRun::default().observer(&sat_off),
    );
    assert_eq!(sat_out.work_steps, plain.work_steps);
    assert!(sat.skipped.get() > 0, "expected saturated replay skip");
    assert!(
        sat.events.get() < sat_off.events.get(),
        "saturated recorder must skip dead-rule events: on={} off={}",
        sat.events.get(),
        sat_off.events.get()
    );

    // Combined observer + stats matches stats-only identically.
    let stats_only = on.stats_collector();
    let stats_both = on.stats_collector();
    let observer = NoMatchCounter::default();
    let _ = on.parse_word_run(
        word,
        &ParseOptions::default(),
        &ParseRun::default().stats(&stats_only),
    );
    let _ = on.parse_word_run(
        word,
        &ParseOptions::default(),
        &ParseRun::default().observer(&observer).stats(&stats_both),
    );
    let attempts_of = |s: &pg_rules::stats::StatsCollector| -> Vec<_> {
        s.rows()
            .iter()
            .map(|r| (r.kind, r.object_index, r.counters.attempts))
            .collect()
    };
    assert_eq!(attempts_of(&stats_both), attempts_of(&stats_only));

    // Tight work_cap right at plain.work_steps keeps observed parity (does not burn 2x cap).
    let tight = EngineConfig::cli()
        .with_work_cap(plain.work_steps)
        .with_switches(EngineSwitches {
            cache: CacheSwitches {
                rule_reachability: true,
                ..CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g);
    let tight_plain = tight.parse_word(word);
    let tight_obs_rec = NoMatchCounter::default();
    let tight_obs = tight
        .parse_word_run(
            word,
            &ParseOptions::default(),
            &ParseRun::default().observer(&tight_obs_rec),
        )
        .0;
    assert_eq!(tight_obs.work_steps, tight_plain.work_steps);
    assert_eq!(tight_obs.capped, tight_plain.capped);
    assert_eq!(sorted(tight_obs.analyses), sorted(tight_plain.analyses));
}

#[test]
fn partials_parse_preserves_parity_and_work_steps() {
    let xml = digit_and_hyphen_grammar("unordered", "", "", "", "");
    let (on, off) = build_pair(&xml);
    let opts = ParseOptions::default().with_partials(3);
    let a = on.parse_word_opts("tapler", &opts);
    let b = off.parse_word_opts("tapler", &opts);
    assert_eq!(sorted(a.analyses), sorted(b.analyses));
    assert_eq!(a.partials, b.partials);
    assert_eq!(a.work_steps, on.parse_word("tapler").work_steps);
}
