//! The recorded-allomorph skip in `synth_affix_cached` (#1271): same answer with it off and on, and fewer FST runs when it fires.

use super::synthesis_affix::recorded_skip_probe as probe;
use super::*;
use crate::cache::RuleCache;
use crate::trail::Trail;
use pg_grammar_model::model::{
    AffixAllomorphDef, AffixProcessRuleDef, AllomorphId, AllomorphOwner, MorphemeId, MprSet,
    NatClassId, OutputAction, PartRef, Pattern, PatternNode, ReduplicationHint, SegmentedText,
    SimpleContext, StratumId, TableId, VarTable,
};
use pg_shape::ShapeBuilder;

const XML: &str = r#"<HermitCrabInput><Language><Name>RecordedSkip</Name>
  <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
  <CharacterDefinitionTable id="t1"><Name>Main</Name>
    <SegmentDefinitions>
      <SegmentDefinition id="ca"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="ct"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
      <SegmentDefinition id="cn"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
    </SegmentDefinitions>
  </CharacterDefinitionTable>
  <NaturalClasses><SegmentNaturalClass id="ncAll"><Name>All</Name><Segment segment="ca" /><Segment segment="ct" /><Segment segment="cn" /></SegmentNaturalClass></NaturalClasses>
</Language></HermitCrabInput>"#;

pub(super) fn load_alpha_grammar() -> Grammar {
    pg_grammar::load(XML).expect("fixture loads")
}

fn any_class(g: &Grammar) -> SimpleContext {
    let i = g
        .natural_classes
        .iter()
        .position(|nc| nc.xml_id == "ncAll")
        .expect("class");
    SimpleContext {
        nat_class: NatClassId(i as u32),
        vars: vec![],
    }
}

pub(super) fn segs(g: &Grammar, text: &str) -> Word {
    let t = &g.char_tables[0];
    let seg = pg_grammar_model::segment::segment(t, text).expect("segments");
    let w = g.phon_features.len() as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, seg.len());
    for (_, kind, cd, _) in seg.interior() {
        let mut lanes = vec![u64::MAX; w as usize];
        for (i, &l) in t
            .get(pg_grammar_model::chardef::CharDefId(cd))
            .feature_lanes()
            .iter()
            .enumerate()
        {
            lanes[i] = l;
        }
        match kind {
            pg_shape::NodeKind::Segment => b.push_segment_with_lanes(cd, &lanes),
            pg_shape::NodeKind::Boundary => b.push_boundary_with_lanes(cd, &lanes),
            _ => {}
        }
    }
    let mut word = Word::new(b.finish(), StratumId(0));
    word.morphs
        .push(MorphRecord::new(AllomorphId(100), MorphemeId(100), 0));
    word
}

/// A suffix allomorph `-<seg>` over `nc_any+`, optionally requiring MPR bit 0.
pub(super) fn suffix_allomorph(
    g: &Grammar,
    id: u32,
    seg: &str,
    requires_mpr: bool,
) -> AffixAllomorphDef {
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], seg).expect("segments");
    AffixAllomorphDef {
        env_guids: Vec::new(),
        xml_key: String::new(),
        id: AllomorphId(id),
        environments: vec![],
        co_occurrence: vec![],
        required_syn_fs: pg_featstruct::FsId(0),
        vars: VarTable::default(),
        required_mpr: if requires_mpr {
            MprSet::from_bits(1)
        } else {
            MprSet::EMPTY
        },
        excluded_mpr: MprSet::EMPTY,
        out_mpr: MprSet::EMPTY,
        redup_hint: ReduplicationHint::Suffix,
        lhs: vec![Pattern {
            nodes: vec![PatternNode::Quantifier {
                min: 1,
                max: None,
                children: vec![PatternNode::Context(any_class(g))],
            }],
        }],
        rhs: vec![
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::InsertSegments {
                table: TableId(0),
                shape: SegmentedText {
                    text: seg.to_string(),
                    shape,
                },
            },
        ],
        properties: vec![],
    }
}

pub(super) fn rule(allomorphs: Vec<AffixAllomorphDef>) -> MorphRuleDef {
    MorphRuleDef::AffixProcess(AffixProcessRuleDef {
        morpheme: MorphemeId(200),
        name: None,
        blockable: false,
        partial_reason: None,
        max_apps: 1,
        required_syn_fs: pg_featstruct::FsId(0),
        out_syn_fs: pg_featstruct::FsId(0),
        obligatory_features: vec![],
        required_stem_name: None,
        is_template_rule: false,
        is_clitic_rule: None,
        allomorphs,
    })
}

type Answer = Vec<(Vec<u32>, Vec<AllomorphId>)>;
/// An answer with `(skipped calls, FST runs)`.
type Run = (Answer, (u64, u64));

/// Install `-n` allomorphs (`true` = needs MPR bit 0) as `mrules[0]`, then run the cached synthesis with the skip off and on.
fn off_and_on(
    g: &mut Grammar,
    stem: &mut Word,
    gated: &[bool],
    recorded: Option<u32>,
) -> (Run, Run) {
    let allomorphs: Vec<_> = gated
        .iter()
        .enumerate()
        .map(|(i, &req)| suffix_allomorph(g, i as u32, "n", req))
        .collect();
    let owners = (0..gated.len()).map(|i| AllomorphOwner::Affix(MRuleId(0), i as u16));
    g.allomorph_owners.extend(owners);
    g.mrules.push(rule(allomorphs));
    let g = &*g;
    let r = &g.mrules[0];
    stem.trail =
        Trail::from_slots([(Some(MRuleId(0)), Some(AllomorphId(recorded.unwrap_or(999))))]);
    stem.mrule_app_index = 0;
    let cache = RuleCache::build(g);
    let run = |enabled: bool| {
        probe::set_enabled(enabled);
        probe::take();
        let out = synthesize_cached(g, MRuleId(0), stem, r, &cache);
        let counts = probe::take();
        probe::set_enabled(true);
        let answer: Answer = out
            .iter()
            .map(|w| {
                (
                    w.shape.interior().map(|(_, _, cd, _)| cd).collect(),
                    w.morphs.iter().map(|m| m.allomorph).collect(),
                )
            })
            .collect();
        (answer, counts)
    };
    let off = run(false);
    let on = run(true);
    (off, on)
}

/// Allomorph 1 has the same `-n` shape as the gated recorded allomorph 2 and would regenerate the word, but it is not the recorded one, so nothing comes out either way.
#[test]
fn gated_out_recorded_allomorph_with_a_same_shape_alternative_outputs_nothing_and_skips_the_fst_runs(
) {
    let mut g = load_alpha_grammar();
    let mut stem = segs(&g, "ata");
    let (off, on) = off_and_on(&mut g, &mut stem, &[false, false, true], Some(2));
    assert_eq!(off.0, on.0, "answer identical with the skip off and on");
    assert!(
        on.0.is_empty(),
        "the gated recorded allomorph yields nothing"
    );
    assert_eq!(off.1 .0, 0);
    assert!(
        off.1 .1 >= 1,
        "off: the earlier allomorphs' FST runs happen for nothing"
    );
    assert_eq!(on.1, (1, 0), "on: one call skipped, no FST run");
}

/// Control: the recorded allomorph passes its gate, so the skip does not fire and the output matches.
#[test]
fn recorded_allomorph_that_passes_its_gate_still_synthesises() {
    let mut g = load_alpha_grammar();
    let mut stem = segs(&g, "ata");
    stem.mpr = MprSet::from_bits(1);
    let (off, on) = off_and_on(&mut g, &mut stem, &[false, false, true], Some(2));
    assert_eq!(off.0, on.0);
    assert_eq!(on.1 .0, 0, "no skip when the recorded gate passes");
    assert_eq!(off.1, on.1, "same FST runs");
}

/// A recorded allomorph the rule does not have outputs nothing, and the skip fires.
#[test]
fn recorded_allomorph_absent_from_the_rule_is_skipped() {
    let mut g = load_alpha_grammar();
    let mut stem = segs(&g, "ata");
    let (off, on) = off_and_on(&mut g, &mut stem, &[false, false], None);
    assert_eq!(off.0, on.0);
    assert!(on.0.is_empty());
    assert_eq!(on.1, (1, 0));
    assert!(off.1 .1 > 0, "off: FST runs happen for nothing");
}

/// Work spent by one cached synthesis with the skip on, and whether `collect_partials` observes it.
fn work_spent(g: &Grammar, stem: &Word, r: &MorphRuleDef, observed: bool) -> usize {
    let cache = RuleCache::build(g);
    let mut word = stem.clone();
    word.set_collect_partials(observed);
    let budget = pg_fst::work::WorkBudget::new(usize::MAX);
    let _scope = budget.enter();
    let _ = synthesize_cached(g, MRuleId(0), &word, r, &cache);
    budget.used()
}

/// An observer must not change the work a parse spends: the skipped runs charge nothing observed or not.
#[test]
fn observed_and_unobserved_skips_spend_the_same_work() {
    let mut g = load_alpha_grammar();
    let mut stem = segs(&g, "ata");
    let _ = off_and_on(&mut g, &mut stem, &[false, false, true], Some(2));
    let r = &g.mrules[0];
    let off = work_spent(&g, &stem, r, false);
    let on = work_spent(&g, &stem, r, true);
    assert_eq!(off, on, "partials collection changes the work spent");
    assert_eq!(off, 0, "the gated-out recorded allomorph spends no work");
}
