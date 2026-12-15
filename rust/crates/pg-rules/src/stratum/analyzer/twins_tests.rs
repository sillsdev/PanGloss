use super::twins::test_disable;
use super::*;
use crate::stratum::analyze_last_stratum;

const SEG: &str = r#"<SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cD"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
<SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>"#;

const ANY: &str = r#"<PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>"#;

/// A suffix rule with two allomorphs of one form, so a template slot unapplies it two ways to one shape.
fn doubled_suffix(id: &str, form: &str) -> String {
    let sub = |n: u8| {
        format!(
            r#"<MorphologicalSubrule id="{id}{n}"><MorphologicalInput>{ANY}</MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{form}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule>"#
        )
    };
    format!(
        r#"<MorphologicalRule id="{id}" outputPartOfSpeech="posN"><Name>{id}</Name><MorphemeId>{id}</MorphemeId><MorphologicalSubrules>{}{}</MorphologicalSubrules></MorphologicalRule>"#,
        sub(1),
        sub(2)
    )
}

/// An unordered stratum with a two-slot template of doubled suffixes, a short prefix, a null affix and one compounding rule.
fn grammar_xml() -> String {
    let (suf_d, suf_t) = (doubled_suffix("mrD", "d"), doubled_suffix("mrT", "t"));
    format!(
        r#"<HermitCrabInput><Language><Name>TwinGate</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{SEG}</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cM" /><Segment segment="cI" /><Segment segment="cD" /><Segment segment="cT" /><Segment segment="cA" /></SegmentNaturalClass></NaturalClasses>
<Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrPre mrNull mrC">
<Name>S</Name>
<MorphologicalRuleDefinitions>
{suf_d}{suf_t}
<MorphologicalRule id="mrPre" outputPartOfSpeech="posN"><Name>pre</Name><MorphemeId>PRE</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="subPre"><MorphologicalInput>{ANY}</MorphologicalInput><MorphologicalOutput><InsertSegments><PhoneticShape>a</PhoneticShape></InsertSegments><CopyFromInput index="stem" /></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
<MorphologicalRule id="mrNull" outputPartOfSpeech="posN"><Name>null</Name><MorphemeId>NUL</MorphemeId><MorphologicalSubrules><MorphologicalSubrule id="subNull"><MorphologicalInput>{ANY}</MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules></MorphologicalRule>
<CompoundingRule id="mrC"><Name>compound</Name><CompoundingSubrules><CompoundingSubrule>
<HeadMorphologicalInput><PhoneticSequence id="head"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></HeadMorphologicalInput>
<NonHeadMorphologicalInput><PhoneticSequence id="nonHead"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></NonHeadMorphologicalInput>
<MorphologicalOutput><CopyFromInput index="head" /><CopyFromInput index="nonHead" /></MorphologicalOutput>
</CompoundingSubrule></CompoundingSubrules></CompoundingRule>
</MorphologicalRuleDefinitions>
<AffixTemplates><AffixTemplate requiredPartsOfSpeech="posN"><Name>tpl</Name>
<Slot optional="true" morphologicalRules="mrD"><Name>s1</Name></Slot>
<Slot optional="true" morphologicalRules="mrT"><Name>s2</Name></Slot>
</AffixTemplate></AffixTemplates>
<LexicalEntries>
<LexicalEntry id="e1" partOfSpeech="posN"><MorphemeId>R1</MorphemeId><Allomorphs><Allomorph id="a1"><PhoneticShape>mi</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
<LexicalEntry id="e2" partOfSpeech="posN"><MorphemeId>R2</MorphemeId><Allomorphs><Allomorph id="a2"><PhoneticShape>ti</PhoneticShape></Allomorph></Allomorphs></LexicalEntry>
</LexicalEntries>
</Stratum></Strata></Language></HermitCrabInput>"#
    )
}

/// Words with both template slots filled, with a prefix, and with a compound under the suffixes.
const WORDS: [&str; 5] = ["midt", "amitd", "mitidt", "amimidt", "mitimidtd"];

struct Run {
    words: String,
    capped: bool,
    word_capped: bool,
    work: usize,
    peak: usize,
}

fn run(
    g: &Grammar,
    cache: &RuleCache,
    text: &str,
    twins: bool,
    work_cap: usize,
    word_cap: Option<usize>,
) -> Run {
    run_observed(g, cache, text, twins, work_cap, word_cap, None)
}

fn run_observed(
    g: &Grammar,
    cache: &RuleCache,
    text: &str,
    twins: bool,
    work_cap: usize,
    word_cap: Option<usize>,
    stats: Option<&crate::stats::StatsCollector>,
) -> Run {
    test_disable(!twins);
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], text).expect("word segments");
    let budget = WordBudget::new(work_cap).with_word_cap(word_cap);
    let out = analyze_last_stratum(
        g,
        StratumId(0),
        Word::new(shape, StratumId(0)),
        &AnalyzerConfig::default(),
        None,
        None,
        Some(cache),
        &budget,
        &SharedValues::default(),
        FinalTemplateAnalysisPolicy::default(),
        stats,
        &crate::trace::NoopSink,
        TraceHandle::DUMMY,
        None,
    )
    .into_analysis();
    test_disable(false);
    Run {
        words: format!("{:?}", out.words),
        capped: out.capped,
        word_capped: budget.word_capped(),
        work: budget.work_steps(),
        peak: budget.twin_peak_bytes(),
    }
}

fn fixture() -> (Grammar, RuleCache) {
    let g = pg_grammar::load(&grammar_xml()).expect("twin grammar loads");
    let cache = RuleCache::build(&g);
    (g, cache)
}

#[test]
fn replayed_twins_leave_the_analyses_and_their_order_identical_and_cost_less_work() {
    let (g, cache) = fixture();
    let mut replayed = 0;
    for text in WORDS {
        let off = run(&g, &cache, text, false, usize::MAX, None);
        let on = run(&g, &cache, text, true, usize::MAX, None);
        assert!(!off.capped && !on.capped, "{text}");
        assert!(
            off.words.matches("Word {").count() > 1,
            "{text}: nothing unapplied"
        );
        assert_eq!(on.words, off.words, "{text}");
        assert!(on.work <= off.work, "{text}: {} > {}", on.work, off.work);
        assert_eq!(off.peak, 0, "{text}");
        assert!(on.peak < 1 << 20, "{text}: {}", on.peak);
        replayed += usize::from(on.work < off.work);
    }
    assert!(
        replayed > 0,
        "no word replayed a twin; the fixture proves nothing"
    );
}

#[test]
fn replay_never_caps_a_word_the_search_completes_and_a_capped_run_repeats() {
    let (g, cache) = fixture();
    for text in ["amitd", "mitimidtd"] {
        let full = run(&g, &cache, text, false, usize::MAX, None);
        assert!(!full.capped);
        let step = (full.work / 80).max(1);
        for cap in (1..=full.work + step).step_by(step) {
            let off = run(&g, &cache, text, false, cap, None);
            let on = run(&g, &cache, text, true, cap, None);
            if !off.capped {
                assert!(!on.capped, "{text} at {cap}");
                assert_eq!(on.words, off.words, "{text} at {cap}");
            }
            let again = run(&g, &cache, text, true, cap, None);
            assert_eq!(
                (again.words, again.capped, again.work),
                (on.words, on.capped, on.work),
                "{text} at {cap}"
            );
        }
    }
}

#[test]
fn a_log_never_puts_a_word_over_its_memory_cap_the_search_stays_under() {
    let (g, cache) = fixture();
    let text = "mitimidtd";
    let metered = |twins: bool, cap: usize| run(&g, &cache, text, twins, usize::MAX, Some(cap));
    let (mut low, mut high) = (1usize, 1usize << 30);
    assert!(metered(false, low).word_capped);
    assert!(!metered(false, high).word_capped);
    while low + 1 < high {
        let mid = low + (high - low) / 2;
        if metered(false, mid).word_capped {
            low = mid;
        } else {
            high = mid;
        }
    }
    let peak = high;
    assert!(
        metered(true, peak * 2).peak > 0,
        "a log must be kept just above the peak"
    );
    for cap in (peak / 2..=peak * 2)
        .step_by((peak / 64).max(1))
        .chain([peak - 1, peak, peak + 1])
    {
        let off = metered(false, cap);
        let on = metered(true, cap);
        assert!(
            !on.word_capped || off.word_capped,
            "word cap {cap}, peak {peak}"
        );
        if !off.capped {
            assert_eq!(on.words, off.words, "word cap {cap}");
        }
    }
}

/// An observed run (a stats collector is installed) re-runs a twin for real, so it reports the same analyses and the same work steps as the ordinary replay, and the real run stays bounded.
#[test]
fn an_observed_run_reports_the_same_analyses_and_work_as_the_ordinary_replay() {
    let (g, cache) = fixture();
    for text in WORDS {
        let ordinary = run(&g, &cache, text, true, usize::MAX, None);
        let stats = crate::stats::StatsCollector::new(&g);
        let observed = run_observed(&g, &cache, text, true, usize::MAX, None, Some(&stats));
        let off = run(&g, &cache, text, false, usize::MAX, None);
        assert_eq!(observed.words, off.words, "{text}");
        assert_eq!(observed.work, ordinary.work, "{text}");
        assert!(!observed.capped, "{text}");
    }
}
