//! Machine #574: the analysis edge-segment prefilter changes matcher work only, never an analysis or a trace.

#[path = "csharp_port_common/mod.rs"]
mod csharp_port_common;

use csharp_port_common::{build_grammar, build_grammar_linear};
use pg_parse::{Morpher, ParseOptions, ParseRun};
use pg_rules::observations::{Decision, Recorder};
use pg_rules::trace::{TraceHandle, TreeTraceSink};

fn suffix(id: &str, shape: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posV"><Name>{id}</Name><MorphemeId>{id}M</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="{id}Sub">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
    )
}

fn prefix(id: &str, shape: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posV"><Name>{id}</Name><MorphemeId>{id}M</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="{id}Sub">
          <MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
          <MorphologicalOutput><InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
    )
}

/// Suffixes ending in a plain segment and in the digraph `ts`, and a prefix; entry "32" is "sag".
fn grammar() -> pg_grammar_model::model::Grammar {
    let rules = [
        suffix("sufD", "+d"),
        suffix("sufS", "+s"),
        suffix("sufTs", "+ts"),
        prefix("preU", "u+"),
    ]
    .concat();
    build_grammar("", "", &rules, "sufD sufS sufTs preU", "")
}

const WORDS: [&str; 7] = ["sag", "sagd", "sags", "sagts", "usag", "usagd", "xyz"];

fn sorted(mut v: Vec<(String, String)>) -> Vec<(String, String)> {
    v.sort();
    v
}

/// Every trace node in pre-order as (type, source, subrule, failure reason).
fn events(sink: &TreeTraceSink) -> Vec<String> {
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

#[test]
fn the_prefilter_keeps_every_analysis_and_trace_and_saves_matcher_work() {
    let g = std::sync::Arc::new(grammar());
    let on = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_prefilter: true,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_prefilter: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let (mut steps_on, mut steps_off) = (0, 0);
    for word in WORDS {
        let a = on.parse_word(word);
        let b = off.parse_word(word);
        assert_eq!(
            sorted(a.analyses.clone()),
            sorted(b.analyses.clone()),
            "{word}"
        );
        steps_on += a.work_steps;
        steps_off += b.work_steps;

        let (sink_on, sink_off) = (TreeTraceSink::new(), TreeTraceSink::new());
        let _ = on.parse_word_run(
            word,
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink_on),
        );
        let _ = off.parse_word_run(
            word,
            &ParseOptions::default(),
            &pg_parse::ParseRun::default().trace(&sink_off),
        );
        assert_eq!(
            events(&sink_on),
            events(&sink_off),
            "trace events for {word}"
        );
    }
    println!("edge prefilter work_steps off={steps_off} on={steps_on}");
    assert!(steps_on < steps_off, "on={steps_on} off={steps_off}");
    assert!(
        !on.parse_word("sagts").analyses.is_empty(),
        "digraph-ending suffix still parses"
    );
}

#[test]
fn the_index_skips_rules_and_uses_each_intermediate_form() {
    let g = std::sync::Arc::new(grammar());
    let on = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_index: true,
                rule_reachability: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_index: false,
                rule_reachability: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let plain_on = on.parse_word("sag");
    let plain_off = off.parse_word("sag");
    assert_eq!(sorted(plain_on.analyses), sorted(plain_off.analyses));
    assert!(plain_on.work_steps < plain_off.work_steps);

    let chained_on = on.parse_word("sagds");
    let chained_off = off.parse_word("sagds");
    assert!(!chained_off.analyses.is_empty());
    assert_eq!(sorted(chained_on.analyses), sorted(chained_off.analyses));
}

#[test]
fn the_index_uses_the_shape_restored_by_a_deletion_rule() {
    let delete = r#"<MorphologicalRule id="del" requiredPartsOfSpeech="posV"><Name>del</Name><MorphemeId>PRES</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="delSub"><MorphologicalInput>
          <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
          <PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
        </MorphologicalInput><MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#;
    let rules = format!("{}{delete}", suffix("sufU", "u"));
    let g = std::sync::Arc::new(build_grammar("", "", &rules, "sufU del", ""));
    let on = Morpher::new(g.clone(), usize::MAX).parse_word("tag");
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_index: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone())
        .parse_word("tag");
    assert_eq!(sorted(on.analyses.clone()), sorted(off.analyses.clone()));
    assert!(csharp_port_common::morphs_set(&off).contains("47 sufUM PRES"));
}

/// A final-vowel deletion rule leaves an optional segment at the word edge in analysis, so the run test (not the single-segment one) decides these words.
#[test]
fn an_optional_word_edge_keeps_every_analysis_and_saves_matcher_work() {
    let delete = r#"<MorphologicalRule id="del" requiredPartsOfSpeech="posV"><Name>del</Name><MorphemeId>PRES</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="delSub"><MorphologicalInput>
          <PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
          <PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>
        </MorphologicalInput><MorphologicalOutput><CopyFromInput index="1" /></MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#;
    let rules = format!(
        "{}{}{}{delete}",
        suffix("sufU", "u"),
        suffix("sufD", "+d"),
        suffix("sufS", "+s")
    );
    let g = std::sync::Arc::new(build_grammar("", "", &rules, "sufU sufD sufS del", ""));
    let on = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .build(g.clone());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_prefilter: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let (mut steps_on, mut steps_off) = (0, 0);
    for word in ["tag", "tagd", "tags", "tagu", "sag", "sagd", "xyz"] {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        assert_eq!(sorted(a.analyses), sorted(b.analyses), "{word}");
        steps_on += a.work_steps;
        steps_off += b.work_steps;
    }
    assert!(steps_on < steps_off, "on={steps_on} off={steps_off}");
}

/// One affix rule whose output is `output`, over an input split into the parts of `input`.
fn affix(id: &str, input: &str, output: &str) -> String {
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posV"><Name>{id}</Name><MorphemeId>{id}M</MorphemeId>
        <MorphologicalSubrules><MorphologicalSubrule id="{id}Sub">
          <MorphologicalInput>{input}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput>
        </MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>"#
    )
}

/// Counts the allomorphs reported as matching nothing.
#[derive(Default)]
struct NoMatches(std::cell::Cell<usize>);

impl Recorder for NoMatches {
    fn record(&self, decision: Decision<'_>) {
        if matches!(decision, Decision::MorphPatternNoMatch { .. }) {
            self.0.set(self.0.get() + 1);
        }
    }
}

/// The work steps of a parse watched by a failure recorder, and the allomorphs it was told matched nothing.
fn recorded(m: &Morpher, word: &str) -> (usize, usize) {
    let recorder = NoMatches::default();
    let run = ParseRun::default().observer(&recorder);
    let out = m.parse_word_run(word, &ParseOptions::default(), &run).0;
    (out.work_steps, recorder.0.get())
}

/// Segment vectors a statistics parse says it built.
fn segment_builds(m: &Morpher, word: &str) -> u64 {
    let stats = m.stats_collector();
    let run = ParseRun::default().stats(&stats);
    let _ = m.parse_word_run(word, &ParseOptions::default(), &run);
    stats
        .prune_rows()
        .iter()
        .map(|row| row.counters.segs_of_builds)
        .sum()
}

/// The work steps of a parse that collects statistics.
fn counted(m: &Morpher, word: &str) -> usize {
    let stats = m.stats_collector();
    let run = ParseRun::default().stats(&stats);
    let out = m.parse_word_run(word, &ParseOptions::default(), &run).0;
    out.work_steps
}

/// A rule with a suffix allomorph and a prefix allomorph has no edge every allomorph inserts at, so the edge index cannot decide it and only the refusal at dispatch saves its attempt.
#[test]
fn an_affix_the_index_cannot_decide_is_refused_at_dispatch() {
    let rules = r#"<MorphologicalRule id="either" requiredPartsOfSpeech="posV"><Name>either</Name><MorphemeId>E</MorphemeId>
        <MorphologicalSubrules>
          <MorphologicalSubrule id="eitherSuf"><MorphologicalInput><PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><CopyFromInput index="1" /><InsertSegments><PhoneticShape>+d</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>
          <MorphologicalSubrule id="eitherPre"><MorphologicalInput><PhoneticSequence id="2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
            <MorphologicalOutput><InsertSegments><PhoneticShape>u+</PhoneticShape></InsertSegments><CopyFromInput index="2" /></MorphologicalOutput></MorphologicalSubrule>
        </MorphologicalSubrules></MorphologicalRule>"#;
    let g = std::sync::Arc::new(build_grammar("", "", rules, "either", ""));
    let on = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_index: true,
                rule_reachability: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    let off = pg_parse::EngineConfig::cli()
        .with_work_cap(usize::MAX)
        .with_switches(pg_parse::engine_config::EngineSwitches {
            cache: pg_parse::engine_config::CacheSwitches {
                edge_index: false,
                rule_reachability: false,
                ..pg_parse::engine_config::CacheSwitches::default()
            },
            ..Default::default()
        })
        .build(g.clone());
    for (word, reads) in [
        ("sag", true),
        ("sagd", true),
        ("usag", true),
        ("xyz", false),
    ] {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        assert_eq!(!a.analyses.is_empty(), reads, "{word}");
        assert_eq!(sorted(a.analyses), sorted(b.analyses), "{word}");
    }
    let (refused, attempted) = (on.parse_word("sag"), off.parse_word("sag"));
    assert!(
        refused.work_steps < attempted.work_steps,
        "on={} off={}",
        refused.work_steps,
        attempted.work_steps
    );
    // An observed parse takes the same decision, charges the same and reports what the full attempt reports.
    let (watched, reports) = recorded(&on, "sag");
    assert_eq!(watched, refused.work_steps);
    assert_eq!(counted(&on, "sag"), refused.work_steps);
    assert_eq!(reports, recorded(&off, "sag").1);
    assert!(
        reports >= 2,
        "both allomorphs of the refused rule: {reports}"
    );
    assert!(
        segment_builds(&on, "sag") > 0,
        "the dispatcher's build is counted"
    );
}

/// Readings and traces with the refusal at dispatch are those of the full attempt for every affix shape.
#[test]
fn a_refusal_at_dispatch_keeps_every_analysis_and_trace_of_every_affix_shape() {
    let any = |id: &str| {
        format!(
            r#"<PhoneticSequence id="{id}"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>"#
        )
    };
    let one = any("1");
    let split = format!(
        r#"<PhoneticSequence id="0"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>{one}"#
    );
    let truncating = format!(
        r#"{one}<PhoneticSequence id="2"><SimpleContext naturalClass="ncV" /></PhoneticSequence>"#
    );
    let copy = r#"<CopyFromInput index="1" />"#;
    let insert = |shape: &str| {
        format!("<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>")
    };
    let rules = [
        suffix("sufD", "+d"),
        suffix("sufS", "+s"),
        suffix("sufU", "u"),
        prefix("preU", "u+"),
        prefix("preS", "s+"),
        affix("del", &truncating, copy),
        affix("zero", &one, copy),
        affix("bound", &one, &format!("{copy}{}", insert("+"))),
        affix(
            "infix",
            &split,
            &format!(r#"<CopyFromInput index="0" />{}{copy}"#, insert("u")),
        ),
        affix(
            "circum",
            &one,
            &format!("{}{copy}{}", insert("d+"), insert("+d")),
        ),
        affix("redup", &one, &format!("{copy}{}{copy}", insert("+"))),
        suffix("sufDU", "+du"),
        format!(
            r#"<CompoundingRule id="comp"><Name>comp</Name><CompoundingSubrules><CompoundingSubrule>
              <HeadMorphologicalInput>{}</HeadMorphologicalInput><NonHeadMorphologicalInput>{}</NonHeadMorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="h" /><CopyFromInput index="n" /></MorphologicalOutput>
            </CompoundingSubrule></CompoundingSubrules></CompoundingRule>"#,
            any("h"),
            any("n")
        ),
    ]
    .concat();
    let ids = "sufD sufS sufU preU preS del zero bound infix circum redup sufDU comp";
    // Final `u` is deleted, so analysis restores it as an optional segment at the word edge.
    let delete_u = r#"<PhonologicalRule id="delU" multipleApplicationOrder="leftToRightIterative"><Name>delU</Name><PhoneticInput><PhoneticSequence><Segment segment="cU"/></PhoneticSequence></PhoneticInput><PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput/><Environment><RightEnvironment><PhoneticTemplate finalBoundaryCondition="true"><PhoneticSequence/></PhoneticTemplate></RightEnvironment></Environment></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>"#;
    let g = std::sync::Arc::new(build_grammar(delete_u, "delU", &rules, ids, ""));
    let build = |edge_index| {
        pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                cache: pg_parse::engine_config::CacheSwitches {
                    edge_index,
                    ..pg_parse::engine_config::CacheSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone())
    };
    let (on, off) = (build(true), build(false));
    let words = [
        "sag", "sagd", "tag", "tagd", "tags", "usag", "susag", "usagds", "sugag", "dsagd",
        "sagsag", "sagtag", "sagtagd", "usagtag", "xyz",
    ];
    let mut read = 0;
    for word in words {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        assert_eq!(sorted(a.analyses.clone()), sorted(b.analyses), "{word}");
        let ((watched, reports_on), (_, reports_off)) = (recorded(&on, word), recorded(&off, word));
        assert_eq!(watched, a.work_steps, "recorded {word}");
        // A refusal by the edge index reports nothing.
        assert!(reports_on <= reports_off, "reports for {word}");
        assert_eq!(counted(&on, word), a.work_steps, "statistics {word}");
        read += usize::from(!a.analyses.is_empty());

        let (sink_on, sink_off) = (TreeTraceSink::new(), TreeTraceSink::new());
        for (morpher, sink) in [(&on, &sink_on), (&off, &sink_off)] {
            let _ = morpher.parse_word_run(
                word,
                &ParseOptions::default(),
                &pg_parse::ParseRun::default().trace(sink),
            );
        }
        assert_eq!(
            events(&sink_on),
            events(&sink_off),
            "trace events for {word}"
        );
    }
    assert!(read > 5, "only {read} words read");
    for word in ["sagtag", "sagd"] {
        assert!(!on.parse_word(word).analyses.is_empty(), "{word} reads");
    }
}

/// Parses with the edge index and the refusal on and off, expecting equal readings, equal reports and `reads` to be read; returns the steps of each.
fn refusal_agrees(
    g: pg_grammar_model::model::Grammar,
    words: &[&str],
    reads: &[&str],
) -> (usize, usize) {
    let g = std::sync::Arc::new(g);
    let build = |edge_index| {
        pg_parse::EngineConfig::cli()
            .with_work_cap(usize::MAX)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                cache: pg_parse::engine_config::CacheSwitches {
                    edge_index,
                    rule_reachability: false,
                    ..pg_parse::engine_config::CacheSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone())
    };
    let (on, off) = (build(true), build(false));
    let (mut steps_on, mut steps_off) = (0, 0);
    for word in words {
        let (a, b) = (on.parse_word(word), off.parse_word(word));
        assert_eq!(!b.analyses.is_empty(), reads.contains(word), "{word} reads");
        assert_eq!(sorted(a.analyses), sorted(b.analyses), "{word}");
        assert_eq!(
            recorded(&on, word).1,
            recorded(&off, word).1,
            "reports for {word}"
        );
        assert_eq!(recorded(&on, word).0, a.work_steps, "recorded {word}");
        assert_eq!(counted(&on, word), a.work_steps, "statistics {word}");
        steps_on += a.work_steps;
        steps_off += b.work_steps;
    }
    (steps_on, steps_off)
}

/// One affix rule with the given allomorphs, each an (input, output) pair.
fn allomorphs(id: &str, pairs: &[(&str, &str)]) -> String {
    let subrules: String = pairs
        .iter()
        .enumerate()
        .map(|(i, (input, output))| {
            format!(
                r#"<MorphologicalSubrule id="{id}Sub{i}"><MorphologicalInput>{input}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule>"#
            )
        })
        .collect();
    format!(
        r#"<MorphologicalRule id="{id}" requiredPartsOfSpeech="posV"><Name>{id}</Name><MorphemeId>{id}M</MorphemeId><MorphologicalSubrules>{subrules}</MorphologicalSubrules></MorphologicalRule>"#
    )
}

const ANY_STEM: &str = r#"<PhoneticSequence id="1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>"#;
const COPY: &str = r#"<CopyFromInput index="1" />"#;

fn inserted(shape: &str) -> String {
    format!("<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>")
}

/// A prefix allomorph and a suffix allomorph under one rule, which the edge index cannot decide.
fn either(id: &str, before: &str, after: &str) -> String {
    let prefixed = format!("{}{COPY}", inserted(before));
    let suffixed = format!("{COPY}{}", inserted(after));
    allomorphs(id, &[(ANY_STEM, &prefixed), (ANY_STEM, &suffixed)])
}

/// No rule here lets the edge index decide anything, so every step saved is the refusal at dispatch.
#[test]
fn a_refusal_without_the_edge_index_keeps_every_analysis_and_report() {
    let split = format!(
        r#"<PhoneticSequence id="0"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>{ANY_STEM}"#
    );
    let infix = format!(r#"<CopyFromInput index="0" />{}{COPY}"#, inserted("u"));
    let stem_and_consonant = format!(
        r#"{ANY_STEM}<PhoneticSequence id="2"><SimpleContext naturalClass="ncC" /></PhoneticSequence>"#
    );
    let devoice = format!(
        r#"{COPY}<ModifyFromInput index="2"><SimpleContext naturalClass="ncVlCons" /></ModifyFromInput>"#
    );
    let rules = [
        either("either", "u+", "+d"),
        allomorphs("process", &[(&stem_and_consonant, &devoice)]),
        allomorphs("infix", &[(&split, &infix)]),
    ]
    .concat();
    let words = ["sag", "sagd", "usag", "sak", "suag", "xyz"];
    let (on, off) = refusal_agrees(
        build_grammar("", "", &rules, "either process infix", ""),
        &words,
        &["sag", "sagd", "usag", "sak", "suag"],
    );
    assert!(on < off, "on={on} off={off}");
}

/// The first allomorph passes the edge test and reads nothing, so the one after it must still be tried.
#[test]
fn an_allomorph_after_the_first_that_fits_is_still_tried() {
    let rules = either("later", "s+", "+d");
    refusal_agrees(
        build_grammar("", "", &rules, "later", ""),
        &["sag", "sagd"],
        &["sag", "sagd"],
    );
}

#[test]
fn a_refusal_in_a_template_slot_keeps_every_analysis_and_report() {
    let rules = [either("tplD", "u+", "+d"), either("tplS", "s+", "+s")].concat();
    let template = r#"<AffixTemplate requiredPartsOfSpeech="posV"><Name>verb</Name><Slot morphologicalRules="tplD tplS" optional="true"><Name>Sl1</Name></Slot></AffixTemplate>"#;
    let (on, off) = refusal_agrees(
        build_grammar("", "", &rules, "", template),
        &["sag", "sagd", "sags", "usag", "ssag", "xyz"],
        &["sag", "sagd", "sags", "usag", "ssag"],
    );
    assert!(on < off, "on={on} off={off}");
}

#[test]
fn a_refusal_in_a_linear_stratum_keeps_every_analysis_and_report() {
    let rules = either("either", "u+", "+d");
    let (on, off) = refusal_agrees(
        build_grammar_linear("", "", &rules, "either"),
        &["sag", "sagd", "usag", "xyz"],
        &["sag", "sagd", "usag"],
    );
    assert!(on < off, "on={on} off={off}");
}

/// Parses the first `PANGLOSS_EDGE_SAMPLE` (default 120) words of each reference corpus with the prefilter off and on, and prints `work_steps` per corpus. Words that hit the work cap in either arm are left out of both.
#[test]
#[ignore = "needs the private reference corpora (PANGLOSS_CORPUS_ROOT); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse -Filter the_prefilter_keeps_reference_corpus_analyses_and_reports_work_steps"]
fn the_prefilter_keeps_reference_corpus_analyses_and_reports_work_steps() {
    use pg_conformance_fixtures::corpus;
    let sample: usize = std::env::var("PANGLOSS_EDGE_SAMPLE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let cap: usize = std::env::var("PANGLOSS_EDGE_CAP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000_000);
    for (name, skip) in [
        ("indonesian", 0),
        ("aweti", 0),
        ("amharic", 4),
        ("mbugwe", 0),
        ("sena", 0),
    ] {
        let xml = std::fs::read_to_string(corpus::require(&format!("{name}-hc.xml"))).unwrap();
        let g =
            std::sync::Arc::new(pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{name}: {e}")));
        let words = std::fs::read_to_string(corpus::words_for(name)).unwrap();
        let on = Morpher::new(g.clone(), cap);
        let off = pg_parse::EngineConfig::cli()
            .with_work_cap(cap)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                cache: pg_parse::engine_config::CacheSwitches {
                    edge_prefilter: false,
                    ..pg_parse::engine_config::CacheSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        let (mut steps_on, mut steps_off, mut compared) = (0, 0, 0);
        let (mut capped, mut invalid) = (0, 0);
        for word in words.lines().skip(skip).take(sample).map(str::trim) {
            let (a, b) = (on.parse_word(word), off.parse_word(word));
            if a.invalid_shape || b.invalid_shape {
                invalid += 1;
                continue;
            }
            if a.capped || b.capped {
                capped += 1;
                continue;
            }
            assert_eq!(sorted(a.analyses), sorted(b.analyses), "{name} {word}");
            steps_on += a.work_steps;
            steps_off += b.work_steps;
            compared += 1;
        }
        corpus::record_cases(name, compared);
        println!(
            "EDGE {name}: words={compared} capped={capped} invalid={invalid} work_steps off={steps_off} on={steps_on}"
        );
    }
}

/// Same sample as above, measuring the lookup-time stem-name and MPR replay: `work_steps` with it off and on, plus the replay's own feature-set operations.
#[test]
#[ignore = "needs the private reference corpora (PANGLOSS_CORPUS_ROOT); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-parse -Filter the_lookup_replay_keeps_reference_corpus_analyses_and_reports_work_steps"]
fn the_lookup_replay_keeps_reference_corpus_analyses_and_reports_work_steps() {
    use pg_conformance_fixtures::corpus;
    let sample: usize = std::env::var("PANGLOSS_EDGE_SAMPLE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120);
    let cap: usize = std::env::var("PANGLOSS_EDGE_CAP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5_000_000);
    for (name, skip) in [
        ("indonesian", 0),
        ("aweti", 0),
        ("amharic", 4),
        ("mbugwe", 0),
        ("sena", 0),
    ] {
        let xml = std::fs::read_to_string(corpus::require(&format!("{name}-hc.xml"))).unwrap();
        let g =
            std::sync::Arc::new(pg_grammar::load(&xml).unwrap_or_else(|e| panic!("{name}: {e}")));
        let words = std::fs::read_to_string(corpus::words_for(name)).unwrap();
        let on = Morpher::new(g.clone(), cap);
        let off = pg_parse::EngineConfig::cli()
            .with_work_cap(cap)
            .with_switches(pg_parse::engine_config::EngineSwitches {
                search: pg_parse::engine_config::SearchSwitches {
                    lookup_replay: false,
                    ..pg_parse::engine_config::SearchSwitches::default()
                },
                ..Default::default()
            })
            .build(g.clone());
        let (mut steps_on, mut steps_off, mut compared) = (0, 0, 0);
        for word in words.lines().skip(skip).take(sample).map(str::trim) {
            let (a, b) = (on.parse_word(word), off.parse_word(word));
            if a.invalid_shape || b.invalid_shape || a.capped || b.capped {
                continue;
            }
            assert_eq!(sorted(a.analyses), sorted(b.analyses), "{name} {word}");
            steps_on += a.work_steps;
            steps_off += b.work_steps;
            compared += 1;
        }
        corpus::record_cases(name, compared);
        println!(
            "REPLAY {name}: words={compared} work_steps off={steps_off} on={steps_on} replay_ops={}",
            on.lookup_replay_work()
        );
    }
}
