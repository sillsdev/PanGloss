use super::*;
use crate::required_slots;
use crate::word::key::WordKey;

const XML: &str = r#"
<HermitCrabInput>
  <Language>
    <Name>RequiredSlotLookahead</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cY"><Representations><Representation>y</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cZ"><Representations><Representation>z</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <SegmentNaturalClass id="ncAny"><Name>Any</Name>
        <Segment segment="cM" /><Segment segment="cI" /><Segment segment="cY" /><Segment segment="cZ" />
      </SegmentNaturalClass>
      <SegmentNaturalClass id="ncY"><Name>Y</Name><Segment segment="cY" /></SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered">
        <Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrY"><Name>y suffix</Name><MorphemeId>Y</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="subY">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>y</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrY2"><Name>second y suffix</Name><MorphemeId>Y2</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="subY2">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>y</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrZ"><Name>z suffix</Name><MorphemeId>Z</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="subZ">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrW"><Name>y deleter</Name><MorphemeId>W</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="subW">
              <MorphologicalInput>
                <PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                <PhoneticSequence id="gone"><SimpleContext naturalClass="ncY" /></PhoneticSequence>
              </MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrN"><Name>null affix</Name><MorphemeId>N</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="subN">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate><Name>y then two optional z</Name>
            <Slot morphologicalRules="mrY"><Name>y</Name></Slot>
            <Slot morphologicalRules="mrZ" optional="true"><Name>z1</Name></Slot>
            <Slot morphologicalRules="mrZ" optional="true"><Name>z2</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>y then impure</Name>
            <Slot morphologicalRules="mrY"><Name>y</Name></Slot>
            <Slot morphologicalRules="mrW" optional="true"><Name>w</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>all optional</Name>
            <Slot morphologicalRules="mrY" optional="true"><Name>y</Name></Slot>
            <Slot morphologicalRules="mrZ" optional="true"><Name>z</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>null affix required</Name>
            <Slot morphologicalRules="mrN"><Name>n</Name></Slot>
            <Slot morphologicalRules="mrZ" optional="true"><Name>z</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>y then optional y</Name>
            <Slot morphologicalRules="mrY" ><Name>y</Name></Slot>
            <Slot morphologicalRules="mrY2" optional="true"><Name>y2</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
          <LexicalEntry id="eV" partOfSpeech="posV"><MorphemeId>V</MorphemeId>
            <Allomorphs><Allomorph id="aV"><PhoneticShape>mi</PhoneticShape></Allomorph></Allomorphs>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

const Y_THEN_Z: TemplateId = TemplateId(0);
const Y_THEN_IMPURE: TemplateId = TemplateId(1);

fn grammar() -> Grammar {
    pg_grammar::load(XML).expect("required-slot grammar loads")
}

pub(super) fn config(mode: RequiredSlotLookahead) -> AnalyzerConfig {
    AnalyzerConfig {
        switches: crate::stratum::AnalysisSwitches {
            required_slot_lookahead: mode,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    }
}

/// One template's analysis outputs and the work it cost, in `mode`.
pub(super) fn run(
    g: &Grammar,
    mode: RequiredSlotLookahead,
    tid: TemplateId,
    text: &str,
) -> (Vec<WordKey>, usize) {
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], text).expect("word segments");
    let input = Word::new(shape, StratumId(0));
    let budget = WordBudget::new(usize::MAX);
    let _scope = budget.enter();
    let values = crate::shared_values::SharedValues::default();
    let a = StratumAnalyzer::new(
        g,
        StratumId(0),
        config(mode),
        None,
        None,
        None,
        &budget,
        &values,
        None,
        FinalTemplateAnalysisPolicy::default(),
        None,
        &crate::trace::NoopSink,
        TraceHandle::DUMMY,
    );
    let keys = a
        .analyze_template(tid, &input)
        .into_vec()
        .iter()
        .map(Word::dedup_key)
        .collect();
    (keys, budget.work_steps())
}

/// Every template's outputs from the shared battery, and the work it cost, in `mode`.
fn run_shared(g: &Grammar, mode: RequiredSlotLookahead, text: &str) -> (Vec<Vec<WordKey>>, usize) {
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], text).expect("word segments");
    let input = Word::new(shape, StratumId(0));
    let budget = WordBudget::new(usize::MAX);
    let _scope = budget.enter();
    let values = crate::shared_values::SharedValues::default();
    let a = StratumAnalyzer::new(
        g,
        StratumId(0),
        config(mode),
        None,
        None,
        None,
        &budget,
        &values,
        None,
        FinalTemplateAnalysisPolicy::default(),
        None,
        &crate::trace::NoopSink,
        TraceHandle::DUMMY,
    );
    let keys = a
        .shared_slot_battery(&input)
        .into_iter()
        .map(|words| words.into_vec().iter().map(Word::dedup_key).collect())
        .collect();
    (keys, budget.work_steps())
}

pub(super) fn words_up_to(len: usize) -> Vec<String> {
    let mut all = Vec::new();
    let mut frontier = vec![String::new()];
    for _ in 0..len {
        frontier = frontier
            .iter()
            .flat_map(|w| ["m", "i", "y", "z"].map(|c| format!("{w}{c}")))
            .collect();
        all.extend(frontier.iter().cloned());
    }
    all
}

#[test]
fn prunes_a_template_whose_required_slot_has_no_material() {
    let g = grammar();
    let (off_out, off_work) = run(&g, RequiredSlotLookahead::Off, Y_THEN_Z, "mizz");
    let (on_out, on_work) = run(&g, RequiredSlotLookahead::On, Y_THEN_Z, "mizz");
    assert_eq!(on_out, off_out);
    assert!(off_out.is_empty(), "no y to unapply, so no output");
    assert!(
        on_work < off_work,
        "pruning at the root skips the optional slots: on {on_work}, off {off_work}"
    );
}

#[test]
fn keeps_a_template_whose_required_material_is_present() {
    let g = grammar();
    let (off_out, off_work) = run(&g, RequiredSlotLookahead::Off, Y_THEN_Z, "miyz");
    let (on_out, on_work) = run(&g, RequiredSlotLookahead::On, Y_THEN_Z, "miyz");
    assert!(!off_out.is_empty());
    assert_eq!(on_out, off_out);
    assert!(
        on_work >= off_work,
        "a check that prunes nothing only adds work"
    );
}

#[test]
fn an_impure_slot_between_stops_the_look_ahead() {
    // `w` unapplies by restoring the `y` it deleted, so "mi" completes although it has no `y` to begin with.
    let g = grammar();
    let (off_out, _) = run(&g, RequiredSlotLookahead::Off, Y_THEN_IMPURE, "mi");
    let (on_out, _) = run(&g, RequiredSlotLookahead::On, Y_THEN_IMPURE, "mi");
    assert!(
        !off_out.is_empty(),
        "the walk through the impure slot completes"
    );
    assert_eq!(on_out, off_out);
}

#[test]
fn a_null_affix_slot_and_optional_slots_are_never_pruned() {
    let g = grammar();
    for tid in [TemplateId(2), TemplateId(3)] {
        for text in words_up_to(3) {
            let (off_out, _) = run(&g, RequiredSlotLookahead::Off, tid, &text);
            let (on_out, _) = run(&g, RequiredSlotLookahead::On, tid, &text);
            assert_eq!(on_out, off_out, "template {tid:?}, word {text}");
        }
    }
    let (out, _) = run(&g, RequiredSlotLookahead::On, TemplateId(3), "mi");
    assert!(!out.is_empty(), "the null affix unapplies on any word");
}

#[test]
fn every_template_gives_the_same_outputs_with_the_look_ahead_on_and_off() {
    let g = grammar();
    let mut nonempty = 0;
    for tid in (0..g.templates.len() as u32).map(TemplateId) {
        for text in words_up_to(4) {
            let (off_out, _) = run(&g, RequiredSlotLookahead::Off, tid, &text);
            let (on_out, _) = run(&g, RequiredSlotLookahead::On, tid, &text);
            nonempty += usize::from(!off_out.is_empty());
            assert_eq!(on_out, off_out, "template {tid:?}, word {text}");
        }
    }
    assert!(
        nonempty > 100,
        "the sweep must exercise real outputs, saw {nonempty}"
    );
}

#[test]
fn shadow_counts_fired_checks_and_never_prunes() {
    let g = grammar();
    required_slots::take_shadow();
    let (off_out, off_work) = run(&g, RequiredSlotLookahead::Off, Y_THEN_Z, "mizz");
    let (shadow_out, shadow_work) = run(&g, RequiredSlotLookahead::Shadow, Y_THEN_Z, "mizz");
    let shadow = required_slots::take_shadow();
    assert_eq!(shadow_out, off_out);
    assert!(shadow_work >= off_work, "shadow does the whole walk");
    assert!(shadow.fired > 0, "{shadow:?}");
    assert_eq!((shadow.violated, shadow.completed_under_fired), (0, 0));

    for tid in (0..g.templates.len() as u32).map(TemplateId) {
        for text in words_up_to(4) {
            run(&g, RequiredSlotLookahead::Shadow, tid, &text);
        }
    }
    let sweep = required_slots::take_shadow();
    assert!(sweep.fired > 0);
    assert_eq!(
        (sweep.violated, sweep.completed_under_fired),
        (0, 0),
        "a violation means the look-ahead pruned a partial that completes: {sweep:?}"
    );
}

#[test]
fn the_shared_walk_gives_each_template_its_own_walks_outputs_with_the_look_ahead() {
    let g = grammar();
    let mut nonempty = 0;
    for text in words_up_to(4) {
        let (on, _) = run_shared(&g, RequiredSlotLookahead::On, &text);
        let (off, _) = run_shared(&g, RequiredSlotLookahead::Off, &text);
        assert_eq!(on, off, "word {text}");
        for (i, keys) in on.iter().enumerate() {
            let (own, _) = run(&g, RequiredSlotLookahead::On, TemplateId(i as u32), &text);
            assert_eq!(*keys, own, "template {i}, word {text}");
            nonempty += usize::from(!own.is_empty());
        }
    }
    assert!(
        nonempty > 100,
        "the sweep must exercise real outputs, saw {nonempty}"
    );
}

#[test]
fn a_dead_template_stops_collecting_while_its_siblings_share_the_walk_on() {
    // No `y`: the first template is dead at the root, while the two that share its first slot go on.
    let g = grammar();
    let (off, off_work) = run_shared(&g, RequiredSlotLookahead::Off, "mizz");
    let (on, on_work) = run_shared(&g, RequiredSlotLookahead::On, "mizz");
    assert_eq!(on, off);
    assert!(on[0].is_empty());
    assert!(
        !on[2].is_empty() && !on[3].is_empty(),
        "siblings still complete"
    );
    assert!(on_work < off_work, "on {on_work}, off {off_work}");
}

#[test]
fn shadow_on_the_shared_walk_counts_fired_checks_and_no_violation() {
    let g = grammar();
    required_slots::take_shadow();
    let mut shadow_work = 0;
    let mut off_work = 0;
    for text in words_up_to(4) {
        let (off, w) = run_shared(&g, RequiredSlotLookahead::Off, &text);
        off_work += w;
        let (shadow, w) = run_shared(&g, RequiredSlotLookahead::Shadow, &text);
        shadow_work += w;
        assert_eq!(shadow, off, "shadow must not prune: word {text}");
    }
    let counts = required_slots::take_shadow();
    assert!(counts.fired > 0, "{counts:?}");
    assert_eq!(
        (counts.violated, counts.completed_under_fired),
        (0, 0),
        "{counts:?}"
    );
    assert!(shadow_work >= off_work);
}

#[test]
fn a_template_dead_in_one_branch_is_alive_in_the_branch_that_skips_the_slot() {
    // Unapplying the optional `y2` removes the only `y`, so that branch is dead; skipping it keeps the `y` the required slot needs.
    let g = grammar();
    let y_then_y2 = TemplateId(4);
    let (off, _) = run_shared(&g, RequiredSlotLookahead::Off, "miy");
    let (on, _) = run_shared(&g, RequiredSlotLookahead::On, "miy");
    assert!(!off[y_then_y2.0 as usize].is_empty());
    assert_eq!(on, off);
}

#[derive(Default)]
struct UnfilledRecorder {
    unfilled: std::cell::RefCell<Vec<(TemplateId, usize)>>,
}

impl crate::observations::Recorder for UnfilledRecorder {
    fn record(&self, decision: Decision<'_>) {
        if let Decision::RequiredSlotUnfilled {
            template,
            slot,
            analysis: true,
        } = decision
        {
            self.unfilled.borrow_mut().push((template, slot));
        }
    }
}

#[test]
fn cached_fail_still_records_shadow_and_required_slot_unfilled_decisions() {
    let xml = r#"<HermitCrabInput><Language><Name>C1Shadow</Name>
      <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cC"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <SegmentNaturalClass id="ncAny"><Name>Any</Name>
          <Segment segment="cA" /><Segment segment="cB" /><Segment segment="cC" />
        </SegmentNaturalClass>
      </NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrB"><Name>b</Name><MorphemeId>B</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sb">
              <MorphologicalInput><PhoneticSequence id="x"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="x" /><InsertSegments><PhoneticShape>b</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrC"><Name>c</Name><MorphemeId>C</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sc">
              <MorphologicalInput><PhoneticSequence id="x"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="x" /><InsertSegments><PhoneticShape>c</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate><Name>T0</Name>
            <Slot morphologicalRules="mrB"><Name>b</Name></Slot>
            <Slot morphologicalRules="mrC" optional="true"><Name>c</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>T1</Name>
            <Slot morphologicalRules="mrB"><Name>b</Name></Slot>
            <Slot morphologicalRules="mrC" optional="true"><Name>c</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries><LexicalEntry id="eV" partOfSpeech="posV"><MorphemeId>V</MorphemeId>
          <Allomorphs><Allomorph id="aV"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs>
        </LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#;
    let g = pg_grammar::load(xml).expect("shadow grammar loads");
    let cache = RuleCache::build(&g);
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], "a").expect("segments");
    let input = Word::new(shape, StratumId(0));

    // Shadow mode: both templates share slot mrB and must both increment shadow.fired.
    required_slots::take_shadow();
    {
        let budget = WordBudget::new(usize::MAX);
        let _scope = budget.enter();
        let values = crate::shared_values::SharedValues::default();
        let a = StratumAnalyzer::new(
            &g,
            StratumId(0),
            config(RequiredSlotLookahead::Shadow),
            None,
            None,
            Some(&cache),
            &budget,
            &values,
            None,
            FinalTemplateAnalysisPolicy::default(),
            None,
            &crate::trace::NoopSink,
            TraceHandle::DUMMY,
        );
        let _ = a.shared_slot_battery(&input);
    }
    let counts = required_slots::take_shadow();
    assert_eq!(counts.fired, 2, "both templates must fire shadow count");
    assert_eq!((counts.violated, counts.completed_under_fired), (0, 0));

    // On mode with ObservationTrace recorder: both templates must emit RequiredSlotUnfilled.
    let recorder = UnfilledRecorder::default();
    let trace = crate::observations::ObservationTrace(&recorder);
    {
        let budget = WordBudget::new(usize::MAX);
        let _scope = budget.enter();
        let values = crate::shared_values::SharedValues::default();
        let a = StratumAnalyzer::new(
            &g,
            StratumId(0),
            config(RequiredSlotLookahead::On),
            None,
            None,
            Some(&cache),
            &budget,
            &values,
            None,
            FinalTemplateAnalysisPolicy::default(),
            None,
            &trace,
            TraceHandle::DUMMY,
        );
        let _ = a.shared_slot_battery(&input);
    }
    assert_eq!(
        *recorder.unfilled.borrow(),
        vec![(TemplateId(0), 0), (TemplateId(1), 0)],
        "cached Fail must still emit RequiredSlotUnfilled for every failing template"
    );
}

fn supply_grammar() -> Grammar {
    let xml = r#"<HermitCrabInput><Language><Name>SupplyLookahead</Name>
      <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
      <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cX"><Representations><Representation>x</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cY"><Representations><Representation>y</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cZ"><Representations><Representation>z</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions></CharacterDefinitionTable>
      <NaturalClasses>
        <SegmentNaturalClass id="ncAny"><Name>Any</Name>
          <Segment segment="cM" /><Segment segment="cI" /><Segment segment="cX" /><Segment segment="cY" /><Segment segment="cZ" />
        </SegmentNaturalClass>
        <SegmentNaturalClass id="ncY"><Name>Y</Name><Segment segment="cY" /></SegmentNaturalClass>
        <SegmentNaturalClass id="ncZ"><Name>Z</Name><Segment segment="cZ" /></SegmentNaturalClass>
      </NaturalClasses>
      <Strata><Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered"><Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrZ"><Name>z suffix</Name><MorphemeId>Z</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sZ">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>z</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrY"><Name>y suffix</Name><MorphemeId>Y</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sY">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>y</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrYY"><Name>yy suffix</Name><MorphemeId>YY</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sYY">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>yy</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrX"><Name>x suffix</Name><MorphemeId>X</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sX">
              <MorphologicalInput><PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><InsertSegments><PhoneticShape>x</PhoneticShape></InsertSegments></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrDelY"><Name>delete y</Name><MorphemeId>DY</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sDY">
              <MorphologicalInput>
                <PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                <PhoneticSequence id="g"><SimpleContext naturalClass="ncY" /></PhoneticSequence>
              </MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrDelZ"><Name>delete z</Name><MorphemeId>DZ</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sDZ">
              <MorphologicalInput>
                <PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                <PhoneticSequence id="g"><SimpleContext naturalClass="ncZ" /></PhoneticSequence>
              </MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrModZ"><Name>modify to y</Name><MorphemeId>MZ</MorphemeId>
            <MorphologicalSubrules><MorphologicalSubrule id="sMZ">
              <MorphologicalInput>
                <PhoneticSequence id="s"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence></PhoneticSequence>
                <PhoneticSequence id="t"><SimpleContext naturalClass="ncAny" /></PhoneticSequence>
              </MorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="s" /><ModifyFromInput index="t"><SimpleContext naturalClass="ncY" /></ModifyFromInput></MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate><Name>z behind delY and pure x</Name>
            <Slot morphologicalRules="mrZ"><Name>z</Name></Slot>
            <Slot morphologicalRules="mrDelY" optional="true"><Name>dy</Name></Slot>
            <Slot morphologicalRules="mrX" optional="true"><Name>x</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>y behind delY</Name>
            <Slot morphologicalRules="mrY"><Name>y</Name></Slot>
            <Slot morphologicalRules="mrDelY" optional="true"><Name>dy</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>yy behind delY</Name>
            <Slot morphologicalRules="mrYY"><Name>yy</Name></Slot>
            <Slot morphologicalRules="mrDelY" optional="true"><Name>dy</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>z behind modify</Name>
            <Slot morphologicalRules="mrZ"><Name>z</Name></Slot>
            <Slot morphologicalRules="mrModZ" optional="true"><Name>mod</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>z behind delZ</Name>
            <Slot morphologicalRules="mrZ"><Name>z</Name></Slot>
            <Slot morphologicalRules="mrDelZ" optional="true"><Name>dz</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>y behind delY with pure x</Name>
            <Slot morphologicalRules="mrY"><Name>y</Name></Slot>
            <Slot morphologicalRules="mrDelY" optional="true"><Name>dy</Name></Slot>
            <Slot morphologicalRules="mrX" optional="true"><Name>x</Name></Slot>
          </AffixTemplate>
          <AffixTemplate><Name>y behind delZ with pure x</Name>
            <Slot morphologicalRules="mrY"><Name>y</Name></Slot>
            <Slot morphologicalRules="mrDelZ" optional="true"><Name>dz</Name></Slot>
            <Slot morphologicalRules="mrX" optional="true"><Name>x</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries><LexicalEntry id="eV" partOfSpeech="posV"><MorphemeId>V</MorphemeId>
          <Allomorphs><Allomorph id="aV"><PhoneticShape>mi</PhoneticShape></Allomorph></Allomorphs>
        </LexicalEntry></LexicalEntries>
      </Stratum></Strata></Language></HermitCrabInput>"#;
    pg_grammar::load(xml).expect("supply grammar loads")
}

#[test]
fn pure_required_slot_behind_unrelated_impure_slot_is_pruned() {
    let g = supply_grammar();
    let tid = TemplateId(0);
    required_slots::take_shadow();
    let (off_out, off_work) = run(&g, RequiredSlotLookahead::Off, tid, "mix");
    let (on_out, on_work) = run(&g, RequiredSlotLookahead::On, tid, "mix");
    let (shadow_out, _) = run(&g, RequiredSlotLookahead::Shadow, tid, "mix");
    let counts = required_slots::take_shadow();
    assert!(off_out.is_empty());
    assert_eq!(on_out, off_out);
    assert_eq!(shadow_out, off_out);
    assert!(counts.fired > 0, "look-ahead must fire past mrDelY");
    assert_eq!((counts.violated, counts.completed_under_fired), (0, 0));
    assert!(
        on_work < off_work,
        "pruning at root saves work: on {on_work}, off {off_work}"
    );
}

#[test]
fn pure_required_slot_satisfied_by_impure_or_modify_slot_is_not_pruned() {
    let g = supply_grammar();
    // Case 1: mrDelY deletes y, so it restores y and satisfies mrY on "mi".
    let (off_y, _) = run(&g, RequiredSlotLookahead::Off, TemplateId(1), "mi");
    let (on_y, _) = run(&g, RequiredSlotLookahead::On, TemplateId(1), "mi");
    assert!(!off_y.is_empty(), "mrDelY supplies the missing y");
    assert_eq!(on_y, off_y);

    // Case 2: mrModZ uses ModifyFromInput, so look-ahead stops before it and keeps "miy".
    let material = required_slots::RequiredSlotMaterial::build(&g, TemplateId(3), None);
    assert!(
        !material.can_walk_past(1),
        "modify rule cannot be walked past"
    );
    let (off_mod, _) = run(&g, RequiredSlotLookahead::Off, TemplateId(3), "miy");
    let (on_mod, _) = run(&g, RequiredSlotLookahead::On, TemplateId(3), "miy");
    assert!(!off_mod.is_empty(), "mrModZ can undo modification to z");
    assert_eq!(on_mod, off_mod);
}

#[test]
fn supplier_budget_limits_missing_required_segments() {
    let g = supply_grammar();
    let tid = TemplateId(2);
    // "mi" lacks two y segments, while mrDelY supplies at most one.
    required_slots::take_shadow();
    let (off_two, off_work) = run(&g, RequiredSlotLookahead::Off, tid, "mi");
    let (on_two, on_work) = run(&g, RequiredSlotLookahead::On, tid, "mi");
    let (_, _) = run(&g, RequiredSlotLookahead::Shadow, tid, "mi");
    let counts = required_slots::take_shadow();
    assert!(off_two.is_empty());
    assert_eq!(on_two, off_two);
    assert!(counts.fired > 0, "two missing > budget 1 must prune");
    assert_eq!((counts.violated, counts.completed_under_fired), (0, 0));
    assert!(on_work < off_work, "on {on_work}, off {off_work}");

    // "miy" lacks only one y segment, within mrDelY's budget of 1.
    let (off_one, _) = run(&g, RequiredSlotLookahead::Off, tid, "miy");
    let (on_one, _) = run(&g, RequiredSlotLookahead::On, tid, "miy");
    assert!(!off_one.is_empty());
    assert_eq!(on_one, off_one);
}

#[test]
fn shared_walk_keeps_supplier_verdicts_distinct_across_templates() {
    let g = supply_grammar();
    let (off, _) = run_shared(&g, RequiredSlotLookahead::Off, "mi");
    let (on, _) = run_shared(&g, RequiredSlotLookahead::On, "mi");
    assert_eq!(on, off);
    assert!(
        !off[5].is_empty(),
        "template 5 (delY) supplies y for slot 0 on 'mi'"
    );
    assert!(
        off[6].is_empty(),
        "template 6 (delZ) does not supply y for slot 0 on 'mi'"
    );
    assert_eq!(on[5], off[5]);
    assert_eq!(on[6], off[6]);

    // Sweep short words across all supply templates with shadow verification.
    let letters = ["m", "i", "x", "y", "z"];
    let mut words = Vec::new();
    let mut frontier = vec![String::new()];
    for _ in 0..4 {
        frontier = frontier
            .iter()
            .flat_map(|w| letters.map(|c| format!("{w}{c}")))
            .collect();
        words.extend(frontier.iter().cloned());
    }
    required_slots::take_shadow();
    let mut nonempty = 0;
    for text in &words {
        let (off, _) = run_shared(&g, RequiredSlotLookahead::Off, text);
        let (on, _) = run_shared(&g, RequiredSlotLookahead::On, text);
        let (shadow, _) = run_shared(&g, RequiredSlotLookahead::Shadow, text);
        assert_eq!(on, off, "word {text}");
        assert_eq!(shadow, off, "word {text}");
        nonempty += off.iter().map(Vec::len).sum::<usize>();
    }
    let sweep = required_slots::take_shadow();
    assert!(nonempty > 50, "expected real outputs, saw {nonempty}");
    assert!(sweep.fired > 0);
    assert_eq!(
        (sweep.violated, sweep.completed_under_fired),
        (0, 0),
        "{sweep:?}"
    );
}
