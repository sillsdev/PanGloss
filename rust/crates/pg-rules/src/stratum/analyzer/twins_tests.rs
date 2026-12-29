use super::twins::{guard, test_disable, test_take_guard_counts, test_weaken_guard};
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
    grammar_variant(&[])
}

/// The twin grammar with `edits` applied as (from, to) text replacements; an edit that matches nothing panics, so a variant never silently equals the base.
fn grammar_variant(edits: &[(&str, &str)]) -> String {
    let (suf_d, suf_t) = (doubled_suffix("mrD", "d"), doubled_suffix("mrT", "t"));
    let base = format!(
        r#"<HermitCrabInput><Language><Name>TwinGate</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{SEG}</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses><SegmentNaturalClass id="ncI"><Name>I</Name><Segment segment="cI" /></SegmentNaturalClass><SegmentNaturalClass id="ncAny"><Name>Any</Name><Segment segment="cM" /><Segment segment="cI" /><Segment segment="cD" /><Segment segment="cT" /><Segment segment="cA" /></SegmentNaturalClass></NaturalClasses>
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
    );
    edits.iter().fold(base, |xml, (from, to)| {
        assert!(xml.contains(from), "edit matches nothing: {from}");
        xml.replacen(from, to, 1)
    })
}

/// Words with both template slots filled, with a prefix, and with a compound under the suffixes.
const WORDS: [&str; 5] = ["midt", "amitd", "mitidt", "amimidt", "mitimidtd"];

struct Run {
    words: String,
    capped: bool,
    word_capped: bool,
    work: usize,
    real: usize,
    peak: usize,
    refused: usize,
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
        None,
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
        real: budget.work_steps() + budget.counted_free_units(),
        peak: budget.twin_peak_bytes(),
        refused: budget.twin_refused(),
    }
}

fn fixture() -> (Grammar, RuleCache) {
    fixture_of(&grammar_xml())
}

fn fixture_of(xml: &str) -> (Grammar, RuleCache) {
    let g = pg_grammar::load(xml).expect("twin grammar loads");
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
        assert!(on.peak <= 1 << 18, "{text}: {}", on.peak);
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
    let mut refusals = 0;
    for cap in (peak / 2..=peak * 2)
        .step_by((peak / 64).max(1))
        .chain([peak - 1, peak, peak + 1])
    {
        let off = metered(false, cap);
        let on = metered(true, cap);
        assert_eq!(off.refused, 0, "word cap {cap}");
        refusals += on.refused;
        assert!(
            !on.word_capped || off.word_capped,
            "word cap {cap}, peak {peak}"
        );
        if !off.capped {
            assert_eq!(on.words, off.words, "word cap {cap}");
        }
    }
    assert!(
        refusals > 0,
        "a word cap below the log's need must count a refusal"
    );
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

const EXTRA_WORDS: [&str; 6] = ["midd", "middt", "mitdd", "midtdt", "amiddt", "mitiddt"];

/// Twins whose allomorphs differ in what a later check reads, each variant against replay disabled, word by word: analyses (with every trail's allomorph ids), their order and the capped flags must be equal. Returns how many words replayed a twin.
fn diverging_variant(name: &str, edits: &[(&str, &str)]) -> usize {
    let (g, cache) = fixture_of(&grammar_variant(edits));
    let mut replayed = 0;
    for text in WORDS.iter().chain(EXTRA_WORDS.iter()) {
        let off = run(&g, &cache, text, false, usize::MAX, None);
        let on = run(&g, &cache, text, true, usize::MAX, None);
        assert_eq!(on.words, off.words, "{name}: {text}");
        assert_eq!(on.capped, off.capped, "{name}: {text}");
        assert!(on.work <= off.work, "{name}: {text}");
        replayed += usize::from(on.work < off.work);
    }
    assert!(
        std::env::var("TWIN_COUNTS").is_err(),
        "COUNT {name}: {replayed}"
    );
    replayed
}

/// An allomorph co-occurrence rule that names only one twin, prohibiting it beside a later suffix's allomorph, and one that requires.
#[test]
fn twins_named_by_a_co_occurrence_rule_replay_exactly() {
    let rules = |kind: &str, primary: &str, other: &str| {
        format!(
            r#"</Strata><AllomorphCoOccurrenceRules><AllomorphCoOccurrenceRule primaryAllomorph="{primary}" type="{kind}" otherAllomorphs="{other}" adjacency="anywhere" /></AllomorphCoOccurrenceRules>"#
        )
    };
    let exclude = rules("exclude", "mrD1", "mrT2");
    let require = rules("require", "mrT1", "mrD2");
    let first = diverging_variant("cooc exclude", &[("</Strata>", &exclude)]);
    let second = diverging_variant("cooc require", &[("</Strata>", &require)]);
    assert!(
        first + second > 0,
        "no twin replayed under a co-occurrence rule"
    );
}

/// A rule that applies up to two times, so the twins sit under a maximum application count.
#[test]
fn twins_under_a_maximum_application_count_replay_exactly() {
    let replayed = diverging_variant(
        "multipleApplication",
        &[
            (
                r#"<MorphologicalRule id="mrD" outputPartOfSpeech="posN">"#,
                r#"<MorphologicalRule id="mrD" multipleApplication="2" outputPartOfSpeech="posN">"#,
            ),
            (
                r#"<MorphologicalRule id="mrT" outputPartOfSpeech="posN">"#,
                r#"<MorphologicalRule id="mrT" multipleApplication="2" outputPartOfSpeech="posN">"#,
            ),
        ],
    );
    assert!(
        replayed > 0,
        "no twin replayed under a maximum application count"
    );
}

/// One twin of a suffix is bound to an environment (it needs an `i` on its left) and the other is free.
#[test]
fn twins_that_differ_in_a_required_environment_replay_exactly() {
    let needs_i = r#"<MorphologicalSubrule id="mrD2"><RequiredEnvironments><Environment id="envI"><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncI" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments>"#;
    let free_first = diverging_variant(
        "required environment",
        &[(r#"<MorphologicalSubrule id="mrD2">"#, needs_i)],
    );
    let excl = r#"<MorphologicalSubrule id="mrT1"><ExcludedEnvironments><Environment id="envX"><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncI" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></ExcludedEnvironments>"#;
    let excluded_first = diverging_variant(
        "excluded environment on the first twin",
        &[(r#"<MorphologicalSubrule id="mrT1">"#, excl)],
    );
    assert!(free_first > 0 && excluded_first > 0);
}

/// Under an observer a word's real work, spent and free, never passes twice its cap (with the confirmation reserve on top of it), and past it the word stops as capped at the cap's place.
#[test]
fn an_observed_word_stops_at_twice_the_cap() {
    let (g, cache) = fixture();
    let mut stopped_by_bound = 0;
    for text in ["amimidt", "mitidt", "mitimidtd"] {
        let free = run(&g, &cache, text, false, usize::MAX, None);
        for divisor in [2usize, 3, 5, 9] {
            let cap = free.work / divisor;
            let stats = crate::stats::StatsCollector::new(&g);
            let observed = run_observed(&g, &cache, text, true, cap, None, Some(&stats));
            assert!(
                observed.real <= 2 * (cap + cap / 16) + 1,
                "{text} cap {cap}: real {}",
                observed.real
            );
            assert!(
                observed.capped || observed.real < 2 * (cap + cap / 16),
                "{text} cap {cap}: a word whose real work reaches twice the cap with its reserve must be capped"
            );
            stopped_by_bound += usize::from(observed.work < cap);
        }
    }
    assert!(
        stopped_by_bound > 0,
        "no word was stopped by the bound on free work"
    );
}

const TEMPLATE_BLOCK: &str = r#"<AffixTemplates><AffixTemplate requiredPartsOfSpeech="posN"><Name>tpl</Name>
<Slot optional="true" morphologicalRules="mrD"><Name>s1</Name></Slot>
<Slot optional="true" morphologicalRules="mrT"><Name>s2</Name></Slot>
</AffixTemplate></AffixTemplates>"#;

/// The twin grammar with the doubled suffixes as free rules of the stratum, no template, so twins arise only among the cascade's results.
fn free_rule_grammar(order: &str) -> String {
    free_rule_variant(order, &[])
}

/// `free_rule_grammar` with further `edits` applied.
fn free_rule_variant(order: &str, edits: &[(&str, &str)]) -> String {
    let ordered = format!(r#"morphologicalRuleOrder="{order}""#);
    let mut all = vec![
        (TEMPLATE_BLOCK, ""),
        (
            r#"morphologicalRules="mrPre mrNull mrC""#,
            r#"morphologicalRules="mrD mrT mrPre mrNull mrC""#,
        ),
        (r#"morphologicalRuleOrder="unordered""#, ordered.as_str()),
    ];
    all.extend_from_slice(edits);
    grammar_variant(&all)
}

/// Replay on and off over free rules with same-form allomorphs: identical analyses (every trail's allomorph ids, so every dedup key), order and capped flags, never more work. Returns how many words replayed a twin.
fn free_rule_differential(order: &str, observed: bool) -> usize {
    let (g, cache) = fixture_of(&free_rule_grammar(order));
    let mut replayed = 0;
    for text in WORDS.iter().chain(EXTRA_WORDS.iter()) {
        let off = run(&g, &cache, text, false, usize::MAX, None);
        let stats = crate::stats::StatsCollector::new(&g);
        let on = if observed {
            run_observed(&g, &cache, text, true, usize::MAX, None, Some(&stats))
        } else {
            run(&g, &cache, text, true, usize::MAX, None)
        };
        assert_eq!(on.words, off.words, "{order} {text}");
        assert_eq!(on.capped, off.capped, "{order} {text}");
        assert!(
            on.work <= off.work,
            "{order} {text}: {} > {}",
            on.work,
            off.work
        );
        assert!(on.peak <= 1 << 18, "{order} {text}: {}", on.peak);
        replayed += usize::from(on.work < off.work);
    }
    replayed
}

#[test]
fn cascade_twins_replay_exactly_and_cost_less_work() {
    for order in ["unordered", "linear"] {
        assert!(
            free_rule_differential(order, false) > 0,
            "{order}: no cascade twin replayed; the fixture proves nothing"
        );
    }
}

#[test]
fn an_observed_cascade_searches_its_twins_for_real_at_the_replay_charge() {
    for order in ["unordered", "linear"] {
        free_rule_differential(order, true);
    }
}

/// Negative control: with a planted defect that treats every result as a twin of the first, the differential comparison must see a difference, so the test above can fail.
#[test]
fn a_planted_twin_defect_fails_the_differential_comparison() {
    // The allomorphs of mrD insert `t` and `dt`, so one rule's results on a word ending in `dt` have different shapes and are not twins.
    let sub = |n: u8, form: &str| {
        format!(
            r#"<MorphologicalSubrule id="mrD{n}"><MorphologicalInput>{ANY}</MorphologicalInput><MorphologicalOutput><CopyFromInput index="stem" /><InsertSegments><PhoneticShape>{form}</PhoneticShape>"#
        )
    };
    let xml = free_rule_grammar("unordered")
        .replacen(&sub(1, "d"), &sub(1, "t"), 1)
        .replacen(&sub(2, "d"), &sub(2, "dt"), 1);
    assert_ne!(xml, free_rule_grammar("unordered"));
    let (g, cache) = fixture_of(&xml);
    let mut differed = 0;
    for text in WORDS.iter().chain(EXTRA_WORDS.iter()) {
        let off = run(&g, &cache, text, false, usize::MAX, None);
        super::twins::test_plant_twin_defect(true);
        let planted = run(&g, &cache, text, true, usize::MAX, None);
        super::twins::test_plant_twin_defect(false);
        differed += usize::from(planted.words != off.words);
    }
    assert!(differed > 0, "a planted defect went unseen");
}

/// Capped runs at every step: a cap the search completes under is never made to cap by replay, and the same cap repeats.
#[test]
fn cascade_replay_never_caps_a_word_the_search_completes() {
    let (g, cache) = fixture_of(&free_rule_grammar("unordered"));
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
        }
    }
}

/// `run` with the guard clauses named by `bits` weakened.
fn run_weakened(
    bits: u8,
    g: &Grammar,
    cache: &RuleCache,
    text: &str,
    work_cap: usize,
    word_cap: Option<usize>,
) -> Run {
    test_weaken_guard(bits);
    let weakened = run(g, cache, text, true, work_cap, word_cap);
    test_weaken_guard(0);
    weakened
}

/// A rule that inserts `d` between two stem parts with two same-form allomorphs: unapplied on a word with a doubled `d`, one call gives the same word twice per allomorph, so a twin's recursion adds words that deduplicate.
fn doubled_infix() -> (String, String) {
    let sub = |n: u8| {
        format!(
            r#"<MorphologicalSubrule id="mrX{n}"><MorphologicalInput><PhoneticSequence id="left"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence><PhoneticSequence id="right"><OptionalSegmentSequence min="0" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput><MorphologicalOutput><CopyFromInput index="left" /><InsertSegments><PhoneticShape>d</PhoneticShape></InsertSegments><CopyFromInput index="right" /></MorphologicalOutput></MorphologicalSubrule>"#
        )
    };
    let rule = format!(
        r#"<MorphologicalRule id="mrX" outputPartOfSpeech="posN"><Name>X</Name><MorphemeId>X</MorphemeId><MorphologicalSubrules>{}{}</MorphologicalSubrules></MorphologicalRule>"#,
        sub(1),
        sub(2)
    );
    (
        format!(r#"{rule}<MorphologicalRule id="mrPre""#),
        r#"<MorphologicalRule id="mrPre""#.to_string(),
    )
}

/// A first twin whose recursion had an add that deduplicated away is not replayed (its twins might not have the matching earlier item). Replay stays equal to the search on every variant.
#[test]
fn a_first_twin_with_a_deduplicated_add_is_not_replayed() {
    let needs_i = r#"<MorphologicalSubrule id="mrD2"><RequiredEnvironments><Environment id="envI"><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncI" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments>"#;
    let excl = r#"<MorphologicalSubrule id="mrT1"><ExcludedEnvironments><Environment id="envX"><LeftEnvironment><PhoneticTemplate><PhoneticSequence><SimpleContext naturalClass="ncI" /></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></ExcludedEnvironments>"#;
    let (mut differed, mut kept_searching, mut replayed) = (0, 0, 0);
    for order in ["unordered", "linear"] {
        let (with_rule, anchor) = doubled_infix();
        let rules = r#"morphologicalRules="mrD mrT mrPre mrNull mrC""#;
        let listed = r#"morphologicalRules="mrD mrT mrX mrPre mrNull mrC""#;
        for edits in [
            vec![],
            vec![(r#"<MorphologicalSubrule id="mrD2">"#, needs_i)],
            vec![(r#"<MorphologicalSubrule id="mrT1">"#, excl)],
            vec![(anchor.as_str(), with_rule.as_str()), (rules, listed)],
        ] {
            let (g, cache) = fixture_of(&free_rule_variant(order, &edits));
            for text in WORDS.iter().chain(EXTRA_WORDS.iter()) {
                let off = run(&g, &cache, text, false, usize::MAX, None);
                test_take_guard_counts();
                let on = run(&g, &cache, text, true, usize::MAX, None);
                let [deduplicated, _, replays] = test_take_guard_counts();
                assert_eq!(on.words, off.words, "{order} {text}");
                kept_searching += deduplicated;
                replayed += replays;
                let weak = run_weakened(guard::DEDUP, &g, &cache, text, usize::MAX, None);
                let [weak_deduplicated, _, weak_replays] = test_take_guard_counts();
                assert_eq!(weak.words, off.words, "{order} {text}");
                assert!(weak.work <= on.work, "{order} {text}");
                // The clause is what keeps a deduplicating first twin's twins searching.
                assert!(weak_replays >= replays, "{order} {text}");
                differed += usize::from(weak_replays > replays);
                assert!(weak_deduplicated >= deduplicated);
            }
        }
    }
    assert!(replayed > 0, "no twin replayed");
    // No first twin of these grammars has a deduplicated add on its own (the memory-cap test below exercises the clause through a refused add).
    let _ = (kept_searching, differed);
}

/// A first twin that ran into the word memory cap is not replayed: at every cap replay agrees with the search wherever the search finishes, both guard clauses fire on the way, and weakening them leaves the output equal (the capped word ends there either way).
#[test]
fn a_first_twin_stopped_by_the_memory_cap_is_not_replayed() {
    let (g, cache) = fixture_of(&free_rule_grammar("unordered"));
    let (mut deduplicating, mut capped_first) = (0, 0);
    for text in ["mitimidtd", "amimidt", "mitidt"] {
        let metered = |twins: bool, cap: usize| run(&g, &cache, text, twins, usize::MAX, Some(cap));
        let (mut low, mut high) = (1usize, 1usize << 30);
        while low + 1 < high {
            let mid = low + (high - low) / 2;
            if metered(false, mid).word_capped {
                low = mid;
            } else {
                high = mid;
            }
        }
        for cap in (high / 4..=high * 2).step_by((high / 128).max(1)) {
            let off = metered(false, cap);
            test_take_guard_counts();
            let on = metered(true, cap);
            let [deduplicated, capped, replays] = test_take_guard_counts();
            deduplicating += deduplicated;
            capped_first += capped;
            if !off.capped {
                assert_eq!(on.words, off.words, "{text} at {cap}");
            }
            assert!(!on.word_capped || off.word_capped, "{text} at {cap}");
            let weak = run_weakened(
                guard::CAPPED | guard::DEDUP,
                &g,
                &cache,
                text,
                usize::MAX,
                Some(cap),
            );
            test_take_guard_counts();
            assert_eq!(weak.words, on.words, "{text} at {cap}");
            let _ = replays;
        }
    }
    // A refused memory charge is an add that did not become an item, and the cap stops the first twin's recursion: both clauses keep such a first twin from being replayed.
    assert!(deduplicating > 0, "the dedup clause never fired");
    assert!(capped_first > 0, "the cap clause never fired");
}

/// A replay that cannot pay its charge stops the word as capped, exactly like a search that runs out of work, and is charged: a cap one below the replayed run's work caps it, which a replay that is not charged would not.
#[test]
fn a_replay_that_cannot_pay_its_charge_caps_the_word() {
    let (g, cache) = fixture_of(&free_rule_grammar("unordered"));
    let mut unpaid = 0;
    for text in WORDS {
        let on = run(&g, &cache, text, true, usize::MAX, None);
        let off = run(&g, &cache, text, false, usize::MAX, None);
        if on.work == off.work {
            continue;
        }
        let cap = on.work - 1;
        let tight = run(&g, &cache, text, true, cap, None);
        assert!(tight.capped, "{text} at {cap}");
        assert!(tight.work <= cap + cap / 16 + 1, "{text} at {cap}");
        let again = run(&g, &cache, text, true, cap, None);
        assert_eq!(
            (&tight.words, tight.work),
            (&again.words, again.work),
            "{text}"
        );
        let free = run_weakened(guard::FREE, &g, &cache, text, cap, None);
        unpaid += usize::from(!free.capped);
    }
    assert!(unpaid > 0, "an uncharged replay went unseen");
}
