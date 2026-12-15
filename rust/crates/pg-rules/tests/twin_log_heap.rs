//! The twin replay log's real heap bytes and peak, read from the allocator, stay inside its own accounting.
#![cfg(all(target_os = "linux", target_env = "gnu"))]

use pg_grammar_model::model::StratumId;
use pg_rules::stratum::{
    analyze_last_stratum, AnalyzerConfig, FinalTemplateAnalysisPolicy, TwinLog, WordBudget,
};
use pg_rules::{shared_values::SharedValues, trail::Trail, word::Word};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

extern "C" {
    fn malloc_usable_size(ptr: *mut std::ffi::c_void) -> usize;
}

thread_local! {
    static LIVE: Cell<isize> = const { Cell::new(0) };
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

/// Counts the allocator's real chunk sizes (usable bytes plus the 8-byte header) on this thread, with the peak.
struct Real;

fn chunk(ptr: *mut u8) -> isize {
    if ptr.is_null() {
        0
    } else {
        (unsafe { malloc_usable_size(ptr.cast()) } + 8) as isize
    }
}

fn add(delta: isize) {
    let _ = LIVE.try_with(|live| {
        live.set(live.get() + delta);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(live.get())));
    });
}

unsafe impl GlobalAlloc for Real {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        add(chunk(ptr));
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        add(-chunk(ptr));
        System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let old = chunk(ptr);
        let new = System.realloc(ptr, layout, new_size);
        add(chunk(new) - old);
        new
    }
}

#[global_allocator]
static ALLOCATOR: Real = Real;

fn live() -> isize {
    LIVE.with(Cell::get)
}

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

fn analysed(
    g: &pg_grammar_model::model::Grammar,
    cache: &pg_rules::cache::RuleCache,
    text: &str,
) -> Vec<Word> {
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], text).expect("word segments");
    analyze_last_stratum(
        g,
        StratumId(0),
        Word::new(shape, StratumId(0)),
        &AnalyzerConfig::default(),
        None,
        None,
        Some(cache),
        &WordBudget::new(usize::MAX),
        &SharedValues::default(),
        FinalTemplateAnalysisPolicy::default(),
        None,
        &pg_rules::trace::NoopSink,
        pg_rules::trace::TraceHandle::DUMMY,
        None,
    )
    .into_analysis()
    .words
}

/// The log's accounted peak covers the heap the allocator really holds for it; the accounting reserves buffer growth ahead, so it overstates by design and only the under-count is a failure.
#[test]
fn a_log_tracks_the_allocator_at_several_sizes() {
    let g = pg_grammar::load(&grammar_xml()).expect("twin grammar loads");
    let cache = pg_rules::cache::RuleCache::build(&g);
    let words: Vec<Word> = ["mitidt", "amimidt", "midt"]
        .iter()
        .flat_map(|text| analysed(&g, &cache, text))
        .collect();
    assert!(
        words.iter().any(|w| !w.non_heads().is_empty()),
        "the fixture must log a compound"
    );
    for pushes in [3usize, 40, 400, 3000] {
        let budget = WordBudget::new(usize::MAX);
        let before = live();
        PEAK.with(|peak| peak.set(before));
        let mut log = TwinLog::new(&budget, Trail::default());
        for word in words.iter().cycle().take(pushes) {
            log.push(word);
            if !log.is_whole() {
                break;
            }
        }
        let real = (live() - before) as usize;
        let peak = (PEAK.with(Cell::get) - before) as usize;
        let accounted = budget.twin_peak_bytes();
        println!("{pushes} pushes: accounted {accounted}, real {real}, real peak {peak}");
        assert!(
            peak <= accounted,
            "under-counted: real peak {peak} over accounted {accounted}"
        );
        drop(log);
    }
}
