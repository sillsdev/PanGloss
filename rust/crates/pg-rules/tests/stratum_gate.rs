//! Per-stratum analysis orchestration and affix-template battery, plus structural coverage over the real Sena grammar.

#[path = "common/mod.rs"]
mod common;
#[path = "common/stratum_helpers.rs"]
mod stratum_helpers;

use common::load_alpha_grammar;
use pg_featstruct::{FeatureStructBuilder, FeatureValue, SymbolBits};
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::model::{
    AffixAllomorphDef, AffixProcessRuleDef, AffixTemplateDef, AllomorphId, AllomorphOwner,
    CompoundingRuleDef, CompoundingSubruleDef, Dir, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder,
    MorphemeId, MprId, MprSet, OutputAction, PRuleId, PartRef, Pattern, PatternNode, PhonRuleDef,
    ReduplicationHint, RewriteMode, RewriteRuleDef, RewriteSubruleDef, SegmentedText,
    SimpleContext, SlotDef, StratumDef, StratumId, TableId, TemplateId, TemplateSlotZone, VarTable,
};
use pg_rules::cache::RuleCache;
use pg_rules::stratum::phonological_stratum::{
    synthesize_phonological_stratum_traced, PhonologyCascadeOutcome,
};
use pg_rules::stratum::synthesis_slots::synthesize_template;
use pg_rules::stratum::{
    analyze_last_stratum, synthesize_stratum_traced_with_policy, AnalyzerConfig,
    FinalTemplateAnalysisPolicy, FinalTemplateSynthesisPolicy, WordBudget,
};
use pg_rules::trace::{NoopSink, TraceHandle, TraceSink, TreeTraceSink};
use pg_rules::{MorphRecord, Word};
use pg_shape::{NodeKind, Shape, ShapeBuilder};
use std::time::Duration;
use stratum_helpers::{analysis_of, analysis_with, AnalysisOpts};

// ---- shape / word builders (mirrors morph_gate.rs) -----------------------------------------

fn shape_with_lanes(g: &Grammar, text: &str) -> Shape {
    let t = &g.char_tables[0];
    let seg = pg_grammar_model::segment::segment(t, text).expect("segments");
    let w = g.phon_features.len() as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, seg.len());
    for (_, kind, cd, _) in seg.interior() {
        let mut lanes = vec![u64::MAX; w as usize];
        for (i, &l) in t.get(CharDefId(cd)).feature_lanes().iter().enumerate() {
            lanes[i] = l;
        }
        match kind {
            NodeKind::Segment => b.push_segment_with_lanes(cd, &lanes),
            NodeKind::Boundary => b.push_boundary_with_lanes(cd, &lanes),
            _ => {}
        }
    }
    b.finish()
}

fn char_defs(shape: &Shape) -> Vec<u32> {
    shape.interior().map(|(_, _, cd, _)| cd).collect()
}

fn cd(g: &Grammar, xml_id: &str) -> u32 {
    common::char_def(g, xml_id).0
}

fn ctx(nc: &str, g: &Grammar) -> SimpleContext {
    common::ctx(common::nat_class(g, nc))
}

/// `X+` (one-or-more) over a natural class — the stem-copy part.
fn one_or_more(nc: &str, g: &Grammar) -> Pattern {
    Pattern {
        nodes: vec![PatternNode::Quantifier {
            min: 1,
            max: None,
            children: vec![PatternNode::Context(ctx(nc, g))],
        }],
    }
}

fn insert_segments(g: &Grammar, text: &str) -> OutputAction {
    let shape = pg_grammar_model::segment::segment(&g.char_tables[0], text).expect("segments");
    OutputAction::InsertSegments {
        table: TableId(0),
        shape: SegmentedText {
            text: text.to_string(),
            shape,
        },
    }
}

fn allomorph(id: u32, lhs: Vec<Pattern>, rhs: Vec<OutputAction>) -> AffixAllomorphDef {
    AffixAllomorphDef {
        env_guids: Vec::new(),
        xml_key: String::new(),
        id: AllomorphId(id),
        environments: vec![],
        co_occurrence: vec![],
        required_syn_fs: pg_featstruct::FsId(0),
        vars: VarTable::default(),
        required_mpr: MprSet::EMPTY,
        excluded_mpr: MprSet::EMPTY,
        out_mpr: MprSet::EMPTY,
        redup_hint: ReduplicationHint::Suffix,
        lhs,
        rhs,
        properties: vec![],
    }
}

/// A single-allomorph suffix rule: `CopyFromInput(0) + InsertSegments(seg)`.
fn suffix_rule(g: &Grammar, morpheme: u32, seg: &str) -> MorphRuleDef {
    MorphRuleDef::AffixProcess(AffixProcessRuleDef {
        morpheme: MorphemeId(morpheme),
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
        allomorphs: vec![allomorph(
            morpheme,
            vec![one_or_more("nc_any", g)],
            vec![
                OutputAction::Copy(PartRef::Input(0)),
                insert_segments(g, seg),
            ],
        )],
    })
}

/// A suffix rule that also registers its allomorph in `g.allomorph_owners`, required for the cached `synthesize_stratum_traced_with_policy` path (unlike `suffix_rule`, used only by the uncached entry points).
fn push_cache_suffix_rule(g: &mut Grammar, morpheme: u32, seg: &str) -> MRuleId {
    let mrule_id = MRuleId(g.mrules.len() as u32);
    let allo_id = AllomorphId(g.allomorph_owners.len() as u32);
    g.allomorph_owners.push(AllomorphOwner::Affix(mrule_id, 0));
    let rule = suffix_rule_with_allomorph(g, morpheme, seg, allo_id);
    g.mrules.push(rule);
    mrule_id
}

fn suffix_rule_with_allomorph(
    g: &Grammar,
    morpheme: u32,
    seg: &str,
    allo_id: AllomorphId,
) -> MorphRuleDef {
    MorphRuleDef::AffixProcess(AffixProcessRuleDef {
        morpheme: MorphemeId(morpheme),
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
        allomorphs: vec![allomorph(
            allo_id.0,
            vec![one_or_more("nc_any", g)],
            vec![
                OutputAction::Copy(PartRef::Input(0)),
                insert_segments(g, seg),
            ],
        )],
    })
}

fn push_mrule(g: &mut Grammar, rule: MorphRuleDef) -> MRuleId {
    let id = MRuleId(g.mrules.len() as u32);
    g.mrules.push(rule);
    id
}

/// Register a fresh stratum with the given morphological rules / templates / order.
fn push_stratum(
    g: &mut Grammar,
    order: MorphRuleOrder,
    mrules: Vec<MRuleId>,
    templates: Vec<TemplateId>,
) -> StratumId {
    let id = StratumId(g.strata.len() as u8);
    g.strata.push(StratumDef {
        name: None,
        table: TableId(0),
        mrule_order: order,
        prules: vec![],
        mrules,
        templates,
        entries: vec![],
    });
    id
}

/// The set of interior char-def sequences of an analysis candidate set (order-insensitive compare).
fn candidate_shapes(words: &[Word]) -> Vec<Vec<u32>> {
    let mut v: Vec<Vec<u32>> = words.iter().map(|w| char_defs(&w.shape)).collect();
    v.sort();
    v.dedup();
    v
}

fn word(g: &Grammar, text: &str, stratum: StratumId) -> Word {
    Word::new(shape_with_lanes(g, text), stratum)
}

fn phonological_rewrite(
    from: u32,
    to: u32,
    required_pos: Option<SymbolBits>,
    required_mpr: &MprSet,
) -> RewriteRuleDef {
    RewriteRuleDef {
        xml_id: format!("stratum-gate-{from}-{to}"),
        name: None,
        mode: RewriteMode::Iterative,
        dir: Dir::LeftToRight,
        vars: VarTable::default(),
        lhs: Pattern {
            nodes: vec![PatternNode::CharDef(pg_grammar_model::chardef::CharDefId(
                from,
            ))],
        },
        subrules: vec![RewriteSubruleDef {
            required_pos,
            required_mpr: required_mpr.clone(),
            excluded_mpr: MprSet::EMPTY,
            rhs: Pattern {
                nodes: vec![PatternNode::CharDef(pg_grammar_model::chardef::CharDefId(
                    to,
                ))],
            },
            left_env: None,
            right_env: None,
            self_opaquing: false,
        }],
    }
}

fn push_prule(g: &mut Grammar, rule: RewriteRuleDef) -> PRuleId {
    let id = PRuleId(g.prules.len() as u32);
    g.prules.push(PhonRuleDef::Rewrite(rule));
    id
}

fn ordered_phonology_fixture(with_second_rule: bool, reverse_order: bool) -> (Grammar, StratumId) {
    let xml = common::ALPHA_XML.replace(
        "</PartsOfSpeech>",
        "<PartOfSpeech id=\"posN\"><Name>N</Name></PartOfSpeech></PartsOfSpeech>",
    );
    let mut g = pg_grammar::load(&xml).expect("alpha grammar with two POS values loads");
    let mut required = MprSet::EMPTY;
    required.insert(MprId(0));
    let (p, b, g_seg) = (cd(&g, "char_p"), cd(&g, "char_b"), cd(&g, "char_g"));
    let p_to_b = push_prule(
        &mut g,
        phonological_rewrite(p, b, Some(SymbolBits::single(0)), &required),
    );
    let b_to_g = push_prule(&mut g, phonological_rewrite(b, g_seg, None, &MprSet::EMPTY));
    let stratum = push_stratum(&mut g, MorphRuleOrder::Linear, vec![], vec![]);
    g.strata[stratum.0 as usize].prules = if with_second_rule {
        if reverse_order {
            vec![b_to_g, p_to_b]
        } else {
            vec![p_to_b, b_to_g]
        }
    } else {
        vec![p_to_b]
    };
    (g, stratum)
}

fn word_with_context(
    g: &Grammar,
    text: &str,
    stratum: StratumId,
    has_required_mpr: bool,
    pos_index: u32,
) -> Word {
    let mut w = word(g, text, stratum);
    if has_required_mpr {
        w.mpr.insert(MprId(0));
    }
    let mut syn_fs = FeatureStructBuilder::new();
    syn_fs.add(
        g.syn_features.pos,
        FeatureValue::Symbolic(SymbolBits::single(pos_index)),
    );
    w.syn_fs = syn_fs.build();
    w
}

/// Rewrite output nodes carry feature lanes but no char-def id, so surfaces compare by lanes.
fn lane_surface(shape: &Shape) -> Vec<Vec<u64>> {
    shape
        .interior()
        .map(|(i, _, _, _)| shape.node_lanes(i).to_vec())
        .collect()
}

fn expected_surface(g: &Grammar, text: &str) -> Vec<Vec<Vec<u64>>> {
    vec![lane_surface(&shape_with_lanes(g, text))]
}

fn ordinary_phonology_shapes(g: &Grammar, stratum: StratumId, input: Word) -> Vec<Vec<Vec<u64>>> {
    let cache = RuleCache::build(g);
    let budget = WordBudget::new(10_000);
    let words = synthesize_stratum_traced_with_policy(
        g,
        stratum,
        input,
        &cache,
        &budget,
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(!budget.capped() && !budget.timed_out());
    let mut v: Vec<_> = words.iter().map(|w| lane_surface(&w.shape)).collect();
    v.sort();
    v.dedup();
    v
}

#[test]
fn ordinary_stratum_phonology_differential_pins_order_gate_removal_and_unchanged_control() {
    let (g, stratum) = ordered_phonology_fixture(true, false);
    assert_eq!(
        ordinary_phonology_shapes(&g, stratum, word_with_context(&g, "p", stratum, true, 0),),
        expected_surface(&g, "g"),
        "p→b followed by b→g must feed the second ordered rule"
    );
    assert_eq!(
        ordinary_phonology_shapes(&g, stratum, word_with_context(&g, "p", stratum, false, 0),),
        expected_surface(&g, "p"),
        "the first rewrite's required MPR gate must remain effective"
    );
    assert_eq!(
        ordinary_phonology_shapes(&g, stratum, word_with_context(&g, "p", stratum, true, 1),),
        expected_surface(&g, "p"),
        "the first rewrite's required POS gate must remain effective"
    );
    let (removed, removed_stratum) = ordered_phonology_fixture(false, false);
    assert_eq!(
        ordinary_phonology_shapes(
            &removed,
            removed_stratum,
            word_with_context(&removed, "p", removed_stratum, true, 0),
        ),
        expected_surface(&removed, "b"),
        "removing b→g must stop the ordered feeding at b"
    );
    let (reversed, reversed_stratum) = ordered_phonology_fixture(true, true);
    assert_eq!(
        ordinary_phonology_shapes(
            &reversed,
            reversed_stratum,
            word_with_context(&reversed, "p", reversed_stratum, true, 0),
        ),
        expected_surface(&reversed, "b"),
        "reversing the fold must change the fed result"
    );
    assert_eq!(
        ordinary_phonology_shapes(&g, stratum, word_with_context(&g, "a", stratum, true, 0),),
        expected_surface(&g, "a"),
        "a shape matching neither rule must remain unchanged"
    );
}

fn direct_phonology(
    g: &Grammar,
    stratum: StratumId,
    input: Word,
    budget: &WordBudget,
) -> PhonologyCascadeOutcome {
    let cache = RuleCache::build(g);
    synthesize_phonological_stratum_traced(
        g,
        stratum,
        input,
        &cache,
        budget,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    )
}

fn direct_surface(g: &Grammar, stratum: StratumId, input: Word) -> Vec<Vec<u64>> {
    let out = direct_phonology(g, stratum, input, &WordBudget::new(usize::MAX));
    assert!(!out.capped && !out.timed_out);
    lane_surface(&out.output.expect("a finished fold has output").shape)
}

#[test]
fn direct_phonology_keeps_pos_mpr_gates_and_declared_rule_order() {
    let (g, s) = ordered_phonology_fixture(true, false);
    let fed = |text| expected_surface(&g, text).remove(0);
    assert_eq!(
        direct_surface(&g, s, word_with_context(&g, "p", s, true, 0)),
        fed("g")
    );
    assert_eq!(
        direct_surface(&g, s, word_with_context(&g, "p", s, false, 0)),
        fed("p")
    );
    assert_eq!(
        direct_surface(&g, s, word_with_context(&g, "p", s, true, 1)),
        fed("p")
    );
    let (r, rs) = ordered_phonology_fixture(true, true);
    let reversed = direct_surface(&r, rs, word_with_context(&r, "p", rs, true, 0));
    assert_eq!(
        reversed,
        expected_surface(&r, "b").remove(0),
        "sd.prules order, not rule id order"
    );
}

#[test]
fn direct_phonology_ignores_morphology_of_the_stratum() {
    let (mut g, s) = ordered_phonology_fixture(true, false);
    let suffix = push_cache_suffix_rule(&mut g, 200, "n");
    g.strata[s.0 as usize].mrules = vec![suffix];
    let surface = direct_surface(&g, s, word_with_context(&g, "p", s, true, 0));
    assert_eq!(
        surface,
        expected_surface(&g, "g").remove(0),
        "no suffix, no admission pruning"
    );
}

#[test]
fn direct_phonology_reports_incomplete_without_partial_output() {
    let (g, s) = ordered_phonology_fixture(true, false);
    let input = || word_with_context(&g, "p", s, true, 0);
    let full = direct_surface(&g, s, input());
    let zero_work = direct_phonology(&g, s, input(), &WordBudget::new(0));
    assert!(zero_work.output.is_none() && zero_work.capped && !zero_work.timed_out);
    let expired = WordBudget::new(usize::MAX).with_timeout(Some(Duration::ZERO));
    let timed = direct_phonology(&g, s, input(), &expired);
    assert!(timed.output.is_none() && timed.timed_out);
    let mut stopped_midway = 0;
    for work_cap in 0..200 {
        let out = direct_phonology(&g, s, input(), &WordBudget::new(work_cap));
        match out.output {
            Some(w) => assert_eq!(lane_surface(&w.shape), full, "work cap {work_cap}"),
            None => {
                assert!(out.capped, "work cap {work_cap}");
                stopped_midway += 1;
            }
        }
    }
    assert!(
        stopped_midway > 1,
        "a cap above zero must still stop some fold before it finishes"
    );
}

// (a) LINEAR stratum, two ordered suffix rules.

#[test]
fn linear_stratum_unapplies_suffixes_in_reversed_order() {
    // AnalysisStratumRule reverses [A,B] to [B,A]: unapply B ("k") then A ("p") to reach the root "a".
    let mut g = load_alpha_grammar();
    let (ra, rb) = (suffix_rule(&g, 200, "p"), suffix_rule(&g, 300, "k"));
    let a = push_mrule(&mut g, ra);
    let b = push_mrule(&mut g, rb);
    let s = push_stratum(&mut g, MorphRuleOrder::Linear, vec![a, b], vec![]);

    let input = word(&g, "apk", s);
    let out = analysis_of(
        &g,
        s,
        input,
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out.capped, "tiny linear stratum must not hit the cap");

    let got = candidate_shapes(&out.words);
    let want = {
        let mut v = vec![
            vec![cd(&g, "char_a"), cd(&g, "char_p"), cd(&g, "char_k")],
            vec![cd(&g, "char_a"), cd(&g, "char_p")],
            vec![cd(&g, "char_a")],
        ];
        v.sort();
        v
    };
    assert_eq!(got, want, "linear candidate shapes = {{apk, ap, a}}");
}

// (b) UNORDERED stratum: combination reaches a root permutation-over-reversed cannot.

#[test]
fn unordered_combination_reaches_root_linear_permutation_misses() {
    // Non-commuting case: surface "akp" requires unapplying A ("p") before B ("k"); CombinationRuleCascade (UNORDERED) can reorder to reach root "a", PermutationRuleCascade (LINEAR, over reversed [B,A]) cannot.
    let build = |order: MorphRuleOrder| -> (Grammar, StratumId) {
        let mut g = load_alpha_grammar();
        let (ra, rb) = (suffix_rule(&g, 200, "p"), suffix_rule(&g, 300, "k"));
        let a = push_mrule(&mut g, ra);
        let b = push_mrule(&mut g, rb);
        let s = push_stratum(&mut g, order, vec![a, b], vec![]);
        (g, s)
    };

    // UNORDERED: reaches the root "a".
    let (gu, su) = build(MorphRuleOrder::Unordered);
    let out_u = analysis_of(
        &gu,
        su,
        word(&gu, "akp", su),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out_u.capped);
    let unordered = candidate_shapes(&out_u.words);
    let root = vec![cd(&gu, "char_a")];
    assert!(
        unordered.contains(&root),
        "combination reaches root [a]; got {unordered:?}"
    );
    // Full unordered set: { akp (seed), ak, a }.
    assert_eq!(unordered, {
        let mut v = vec![
            vec![cd(&gu, "char_a"), cd(&gu, "char_k"), cd(&gu, "char_p")],
            vec![cd(&gu, "char_a"), cd(&gu, "char_k")],
            vec![cd(&gu, "char_a")],
        ];
        v.sort();
        v
    });

    // LINEAR: same rules, but permutation-over-reversed cannot reach the root.
    let (gl, sl) = build(MorphRuleOrder::Linear);
    let out_l = analysis_of(
        &gl,
        sl,
        word(&gl, "akp", sl),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out_l.capped);
    let linear = candidate_shapes(&out_l.words);
    assert!(
        !linear.contains(&vec![cd(&gl, "char_a")]),
        "permutation over reversed [B,A] must NOT reach root [a]; got {linear:?}"
    );
    // Full linear set: { akp (seed), ak }.
    assert_eq!(linear, {
        let mut v = vec![
            vec![cd(&gl, "char_a"), cd(&gl, "char_k"), cd(&gl, "char_p")],
            vec![cd(&gl, "char_a"), cd(&gl, "char_k")],
        ];
        v.sort();
        v
    });
}

// (c) Affix template with an optional slot → both slot-filled and slot-skipped analyses.

/// A stratum with two suffix slots whose optionality is explicit.
fn template_stratum_with_optionality(
    slot0_optional: bool,
    slot1_optional: bool,
) -> (Grammar, StratumId) {
    let mut g = load_alpha_grammar();
    let (ra, rb) = (suffix_rule(&g, 200, "p"), suffix_rule(&g, 300, "k"));
    let a = push_mrule(&mut g, ra); // slot 0
    let b = push_mrule(&mut g, rb); // slot 1
    let tid = TemplateId(g.templates.len() as u32);
    g.templates.push(AffixTemplateDef {
        source_guid: None,
        name: None,
        is_final: true,
        required_syn_fs: pg_featstruct::FsId(0),
        slots: vec![
            SlotDef {
                source_guid: None,
                name: None,
                optional: slot0_optional,
                zone: TemplateSlotZone::LegacyUnspecified,
                rules: vec![a],
            },
            SlotDef {
                source_guid: None,
                name: None,
                optional: slot1_optional,
                zone: TemplateSlotZone::LegacyUnspecified,
                rules: vec![b],
            },
        ],
    });
    let s = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![], vec![tid]);
    (g, s)
}

fn template_stratum(slot0_optional: bool) -> (Grammar, StratumId) {
    template_stratum_with_optionality(slot0_optional, false)
}

#[test]
fn optional_template_slot_yields_both_filled_and_skipped() {
    // ApplySlots descends from the last slot: mandatory slot 1 drops "k", then optional slot 0 both drops "p" (filled) and falls through unchanged (skipped).
    let (g, s) = template_stratum(true);
    let out = analysis_of(
        &g,
        s,
        word(&g, "apk", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out.capped);
    let got = candidate_shapes(&out.words);
    let filled = vec![cd(&g, "char_a")]; // both slots unapplied
    let skipped = vec![cd(&g, "char_a"), cd(&g, "char_p")]; // slot 0 skipped
    assert!(
        got.contains(&filled),
        "slot-filled analysis [a] present; got {got:?}"
    );
    assert!(
        got.contains(&skipped),
        "slot-skipped analysis [a,p] present; got {got:?}"
    );
    assert_eq!(got, {
        let mut v = vec![
            vec![cd(&g, "char_a"), cd(&g, "char_p"), cd(&g, "char_k")],
            skipped.clone(),
            filled.clone(),
        ];
        v.sort();
        v
    });
}

#[test]
fn all_optional_final_template_does_not_duplicate_the_unapplied_seed() {
    let (g, s) = template_stratum_with_optionality(true, true);
    let out = analysis_of(
        &g,
        s,
        word(&g, "apk", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out.capped);
    // Four fill/skip choices converge to three singular shapes after ordinary dedup.
    assert_eq!(
        out.words.len(),
        3,
        "optional choices must not duplicate convergent shapes"
    );
    let mut shapes = out
        .words
        .iter()
        .map(|w| char_defs(&w.shape))
        .collect::<Vec<_>>();
    shapes.sort();
    shapes.dedup();
    assert_eq!(shapes.len(), 3, "each convergent shape has one candidate");
}

#[test]
fn mandatory_slot_suppresses_the_skipped_analysis() {
    // Same template with slot 0 made mandatory: the skip-fall-through is gone, so only the fully-unapplied "a" survives.
    let (g, s) = template_stratum(false);
    let out = analysis_of(
        &g,
        s,
        word(&g, "apk", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
    );
    assert!(!out.capped);
    let got = candidate_shapes(&out.words);
    assert!(
        !got.contains(&vec![cd(&g, "char_a"), cd(&g, "char_p")]),
        "mandatory slot 0 must suppress the slot-skipped [a,p] analysis; got {got:?}"
    );
    assert!(
        got.contains(&vec![cd(&g, "char_a")]),
        "the filled [a] analysis survives; got {got:?}"
    );
}

fn prefix_rule(g: &Grammar, morpheme: u32, seg: &str) -> MorphRuleDef {
    let mut rule = suffix_rule(g, morpheme, seg);
    if let MorphRuleDef::AffixProcess(def) = &mut rule {
        def.allomorphs[0].redup_hint = ReduplicationHint::Prefix;
        def.allomorphs[0].rhs.swap(0, 1);
    }
    rule
}

fn compounding_rule(g: &Grammar) -> MorphRuleDef {
    MorphRuleDef::Compounding(CompoundingRuleDef {
        xml_id: "compound".into(),
        source_guid: None,
        name: None,
        blockable: false,
        max_apps: 1,
        inflect_before_compounding: false,
        derive_before_compounding: false,
        require_affixed_non_head: false,
        head_required_syn_fs: pg_featstruct::FsId(0),
        non_head_required_syn_fs: pg_featstruct::FsId(0),
        out_syn_fs: pg_featstruct::FsId(0),
        head_prod_restrictions_mpr: MprSet::EMPTY,
        non_head_prod_restrictions_mpr: MprSet::EMPTY,
        output_prod_restrictions_mpr: MprSet::EMPTY,
        obligatory_features: vec![],
        subrules: vec![CompoundingSubruleDef {
            vars: VarTable::default(),
            required_mpr: MprSet::EMPTY,
            excluded_mpr: MprSet::EMPTY,
            out_mpr: MprSet::EMPTY,
            head_lhs: vec![one_or_more("nc_any", g)],
            non_head_lhs: vec![one_or_more("nc_any", g)],
            rhs: vec![
                OutputAction::Copy(PartRef::Head(0)),
                OutputAction::Copy(PartRef::NonHead(0)),
            ],
        }],
    })
}

#[test]
fn final_template_after_ordinary_rule_is_pruned_only_when_policy_enforced() {
    let mut g = load_alpha_grammar();
    let ordinary_rule = prefix_rule(&g, 200, "p");
    let ordinary = push_mrule(&mut g, ordinary_rule);
    let mut template_rule = suffix_rule(&g, 300, "k");
    if let MorphRuleDef::AffixProcess(def) = &mut template_rule {
        def.is_template_rule = true;
    }
    let template_rule = push_mrule(&mut g, template_rule);
    let tid = TemplateId(g.templates.len() as u32);
    g.templates.push(AffixTemplateDef {
        source_guid: None,
        name: None,
        is_final: true,
        required_syn_fs: pg_featstruct::FsId(0),
        slots: vec![SlotDef {
            source_guid: None,
            name: None,
            // This optional slot exercises the all-skipped final-template path.
            optional: true,
            zone: TemplateSlotZone::LegacyUnspecified,
            rules: vec![template_rule],
        }],
    });
    let s = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![ordinary], vec![tid]);
    let baseline = analysis_of(
        &g,
        s,
        word(&g, "pak", s),
        &AnalyzerConfig {
            merge_equivalent: false,
            ..AnalyzerConfig::default()
        },
        &WordBudget::new(usize::MAX),
    );
    let baseline_histories: Vec<Vec<MRuleId>> = baseline
        .words
        .iter()
        .map(|w| w.trail.rules().iter().flatten().copied().collect())
        .collect();
    assert!(
        baseline_histories.contains(&vec![ordinary, template_rule]),
        "histories: {baseline_histories:?}"
    );
    assert!(baseline_histories.contains(&vec![template_rule, ordinary]));

    let disabled_stats = pg_rules::stats::StatsCollector::new(&g);
    let disabled = analysis_with(
        &g,
        s,
        word(&g, "pak", s),
        &AnalyzerConfig {
            merge_equivalent: false,
            ..AnalyzerConfig::default()
        },
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy::default(),
            stats: Some(&disabled_stats),
            ..Default::default()
        },
    );
    assert_eq!(
        disabled
            .words
            .iter()
            .map(|w| w
                .trail
                .rules()
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        baseline_histories
    );
    let disabled_rows = disabled_stats.prune_rows();
    assert!(
        disabled_rows
            .iter()
            .all(|row| row.counters.template_batteries_skipped == 0
                && row.counters.final_templates_skipped == 0),
        "disabled policy must record exactly zero skips"
    );
    assert!(
        disabled_rows
            .iter()
            .any(|row| row.counters.template_entries > 0),
        "template entry is diagnostic traffic, not a prune effect"
    );
    let mut battery = pg_rules::stats::PruneCounters::default();
    for row in &disabled_rows {
        battery.accumulate(&row.counters);
    }
    for (name, value) in [
        ("template_batteries", battery.template_batteries),
        ("templates_admitted", battery.templates_admitted),
        ("slot_batches", battery.slot_batches),
        ("slot_rule_attempts", battery.slot_rule_attempts),
        ("transduce_runs", battery.transduce_runs),
        ("segs_of_builds", battery.segs_of_builds),
    ] {
        assert!(value > 0, "battery counter {name} never fired: {battery:?}");
    }

    let stats = pg_rules::stats::StatsCollector::new(&g);
    let enforced = analysis_with(
        &g,
        s,
        word(&g, "pak", s),
        &AnalyzerConfig {
            merge_equivalent: false,
            ..AnalyzerConfig::default()
        },
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: true,
                ..Default::default()
            },
            stats: Some(&stats),
            ..Default::default()
        },
    );
    let enforced_histories: Vec<Vec<MRuleId>> = enforced
        .words
        .iter()
        .map(|w| w.trail.rules().iter().flatten().copied().collect())
        .collect();

    let trace_sink = TreeTraceSink::new();
    let mut trace_input = word(&g, "pak", s);
    let trace_root = trace_sink.analyze_word(&trace_input);
    trace_input.trace = Some(trace_root);
    let traced = analysis_with(
        &g,
        s,
        trace_input,
        &AnalyzerConfig {
            merge_equivalent: false,
            ..AnalyzerConfig::default()
        },
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: true,
                ..Default::default()
            },
            trace: Some(&trace_sink),
            parent: Some(trace_root),
            ..Default::default()
        },
    );
    let traced_histories = traced
        .words
        .iter()
        .map(|w| {
            w.trail
                .rules()
                .iter()
                .flatten()
                .copied()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        traced_histories, enforced_histories,
        "traced and untraced enforcement must preserve complete rule histories"
    );
    assert!(!enforced_histories.contains(&vec![ordinary, template_rule]));
    assert!(enforced_histories.contains(&vec![template_rule, ordinary]));
    assert_eq!(
        enforced_histories
            .iter()
            .filter(|history| history.as_slice() == [ordinary])
            .count(),
        1,
        "the skipped final template must not duplicate the ordinary-only result"
    );
    let prune_rows = stats.prune_rows();
    assert!(
        prune_rows
            .iter()
            .any(|row| row.counters.template_batteries_skipped > 0),
        "the all-final battery must be skipped before template entry"
    );
}

#[test]
fn stratum_outputs_carry_the_final_template_state_out() {
    let mut g = load_alpha_grammar();
    let ordinary_rule = suffix_rule(&g, 200, "p");
    let ordinary = push_mrule(&mut g, ordinary_rule);
    let s = push_stratum(&mut g, MorphRuleOrder::Linear, vec![ordinary], vec![]);
    let out = analysis_with(
        &g,
        s,
        word(&g, "ap", s),
        &AnalyzerConfig::default(),
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: false,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    // PORT-CORRESPONDENCE: `AnalysisStratumRule.Apply` no longer clears the state on its outputs; only a blocking stratum's entry does.
    for w in &out.words {
        let expected = if w.trail.rules().iter().flatten().any(|&id| id == ordinary) {
            pg_rules::word::FinalTemplateState::NonTemplate
        } else {
            pg_rules::word::FinalTemplateState::None
        };
        assert_eq!(w.flags.final_template_state, expected);
    }
    assert!(out.words.iter().any(|w| !w.trail.is_empty()));
}

#[test]
fn final_template_state_resets_only_on_entry_to_a_blocking_stratum() {
    let mut g = load_alpha_grammar();
    let mut final_rule = suffix_rule(&g, 300, "k");
    if let MorphRuleDef::AffixProcess(def) = &mut final_rule {
        def.is_template_rule = true;
    }
    let final_rule = push_mrule(&mut g, final_rule);
    let template = TemplateId(g.templates.len() as u32);
    g.templates.push(AffixTemplateDef {
        source_guid: None,
        name: None,
        is_final: true,
        required_syn_fs: pg_featstruct::FsId(0),
        slots: vec![SlotDef {
            source_guid: None,
            name: None,
            optional: false,
            zone: TemplateSlotZone::LegacyUnspecified,
            rules: vec![final_rule],
        }],
    });
    let inner = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![], vec![template]);

    let outer_rule = prefix_rule(&g, 200, "p");
    let outer_rule = push_mrule(&mut g, outer_rule);
    let outer = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![outer_rule], vec![]);
    let cfg = AnalyzerConfig {
        merge_equivalent: false,
        ..AnalyzerConfig::default()
    };
    let outer_result = analysis_with(
        &g,
        outer,
        word(&g, "pak", outer),
        &cfg,
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: false,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let mut after_outer = outer_result
        .words
        .into_iter()
        .find(|w| {
            char_defs(&w.shape) == vec![cd(&g, "char_a"), cd(&g, "char_k")]
                && w.trail.rules().iter().flatten().copied().eq([outer_rule])
        })
        .expect("outer ordinary rule must unapply before crossing the stratum boundary");
    assert_eq!(
        after_outer.flags.final_template_state,
        pg_rules::word::FinalTemplateState::NonTemplate
    );
    after_outer.stratum = inner;

    // `inner` has no phonology and is not last, so it does not block: the outer rule's state prunes its final template.
    assert!(!g.is_blocking_stratum(inner, |_| true));
    let non_blocking = analysis_with(
        &g,
        inner,
        after_outer.clone(),
        &cfg,
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(!non_blocking.words.iter().any(|w| w
        .trail
        .rules()
        .iter()
        .flatten()
        .any(|&id| id == final_rule)));

    // A phonological rule makes `inner` block, which clears the state on entry.
    let p = cd(&g, "char_p");
    let noop = push_prule(&mut g, phonological_rewrite(p, p, None, &MprSet::EMPTY));
    g.strata[inner.0 as usize].prules = vec![noop];
    assert!(g.is_blocking_stratum(inner, |_| true));
    let inner_result = analysis_with(
        &g,
        inner,
        after_outer,
        &cfg,
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: true,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    assert!(inner_result.words.iter().any(|w| {
        char_defs(&w.shape) == vec![cd(&g, "char_a")]
            && w.trail
                .rules()
                .iter()
                .flatten()
                .copied()
                .eq([outer_rule, final_rule])
    }));
}

#[test]
fn compounding_analysis_marks_non_template_before_final_template_selection() {
    let mut g = load_alpha_grammar();
    let compound = compounding_rule(&g);
    let compound = push_mrule(&mut g, compound);
    let mut final_rule = prefix_rule(&g, 300, "p");
    if let MorphRuleDef::AffixProcess(def) = &mut final_rule {
        def.is_template_rule = true;
    }
    let final_rule = push_mrule(&mut g, final_rule);
    let template = TemplateId(g.templates.len() as u32);
    g.templates.push(AffixTemplateDef {
        source_guid: None,
        name: None,
        is_final: true,
        required_syn_fs: pg_featstruct::FsId(0),
        slots: vec![SlotDef {
            source_guid: None,
            name: None,
            optional: false,
            zone: TemplateSlotZone::LegacyUnspecified,
            rules: vec![final_rule],
        }],
    });
    let s = push_stratum(
        &mut g,
        MorphRuleOrder::Unordered,
        vec![compound],
        vec![template],
    );
    let cfg = AnalyzerConfig {
        merge_equivalent: false,
        ..AnalyzerConfig::default()
    };
    let histories = |words: &[Word]| {
        words
            .iter()
            .map(|w| {
                w.trail
                    .rules()
                    .iter()
                    .flatten()
                    .copied()
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let off = analysis_with(
        &g,
        s,
        word(&g, "pak", s),
        &cfg,
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy::default(),
            ..Default::default()
        },
    );
    assert!(
        histories(&off.words).contains(&vec![compound, final_rule]),
        "the fixture must reach compound -> final-template when enforcement is disabled"
    );

    let stats = pg_rules::stats::StatsCollector::new(&g);
    let on = analysis_with(
        &g,
        s,
        word(&g, "pak", s),
        &cfg,
        &WordBudget::new(usize::MAX),
        AnalysisOpts {
            values: Some(&pg_rules::shared_values::SharedValues::default()),
            policy: FinalTemplateAnalysisPolicy {
                enforce: true,
                all_templates_final: true,
                ..Default::default()
            },
            stats: Some(&stats),
            ..Default::default()
        },
    );
    assert!(!histories(&on.words).contains(&vec![compound, final_rule]));
    assert!(histories(&on.words).contains(&vec![final_rule, compound]));
    assert!(stats
        .prune_rows()
        .iter()
        .any(|row| row.counters.template_batteries_skipped > 0));
}

// Synthesis template battery (forward direction) — SynthesisAffixTemplateRule.ApplySlots.

#[test]
fn synthesis_template_optional_slot_yields_filled_and_skipped() {
    // Forward synthesis ascends from slot 0: filling both slots gives "apk", skipping optional slot 0 gives "ak".
    let mut g = load_alpha_grammar();
    let (ra, rb) = (suffix_rule(&g, 200, "p"), suffix_rule(&g, 300, "k"));
    let a = push_mrule(&mut g, ra);
    let b = push_mrule(&mut g, rb);
    let tid = TemplateId(g.templates.len() as u32);
    g.templates.push(AffixTemplateDef {
        source_guid: None,
        name: None,
        is_final: true,
        required_syn_fs: pg_featstruct::FsId(0),
        slots: vec![
            SlotDef {
                source_guid: None,
                name: None,
                optional: true,
                zone: TemplateSlotZone::LegacyUnspecified,
                rules: vec![a],
            },
            SlotDef {
                source_guid: None,
                name: None,
                optional: false,
                zone: TemplateSlotZone::LegacyUnspecified,
                rules: vec![b],
            },
        ],
    });
    // Root word "a" carrying a root morph (so morph attribution has a source).
    let mut root = word(&g, "a", StratumId(0));
    root.morphs
        .push(MorphRecord::new(AllomorphId(100), MorphemeId(100), 0));

    let out = synthesize_template(&g, tid, &root, 10_000);
    let got = candidate_shapes(&out);
    assert_eq!(
        got,
        {
            let mut v = vec![
                vec![cd(&g, "char_a"), cd(&g, "char_p"), cd(&g, "char_k")],
                vec![cd(&g, "char_a"), cd(&g, "char_k")],
            ];
            v.sort();
            v
        },
        "synthesis template optional slot 0 yields both filled (apk) and skipped (ak)"
    );
}

// Part 2 — Sena structural coverage.

#[test]
#[ignore = "needs local gitignored corpus data (samples/data/sena-hc.xml); runner: rust/tools/pg.ps1 -Mode corpus-test -Package pg-rules"]
fn sena_analysis_stratum_terminates_on_short_words() {
    let Some(path) = pg_conformance_fixtures::corpus::path("sena-hc.xml") else {
        eprintln!("skipping Sena structural test: sena-hc.xml not found");
        return;
    };
    let xml = std::fs::read_to_string(&path).expect("read sena-hc.xml");
    let g = pg_grammar::load(&xml).expect("Sena grammar loads");

    // Pick the analysis stratum: the one carrying morphological rules / templates.
    let stratum = g
        .strata
        .iter()
        .position(|s| !s.mrules.is_empty() || !s.templates.is_empty())
        .map(|i| StratumId(i as u8))
        .expect("Sena has a stratum with morphological rules or templates");
    let sd = &g.strata[stratum.0 as usize];
    eprintln!(
        "Sena stratum {stratum:?}: order={:?}, {} mrules, {} templates",
        sd.mrule_order,
        sd.mrules.len(),
        sd.templates.len()
    );

    // Short words only: unmemoized analysis can exhaust the work cap even on these, in which case the candidate set is partial.
    let cfg = AnalyzerConfig {
        merge_equivalent: true,
        max_unapplications: 0,
        max_stem_count: 2,
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: false,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    for text in ["leka", "kuti", "wace", "anthu", "mbuto"] {
        if pg_grammar_model::segment::segment(&g.char_tables[0], text).is_err() {
            eprintln!("  {text}: not segmentable against table 0 — skipped");
            continue;
        }
        // Build with per-node lanes so feature matching is real.
        let input = word(&g, text, stratum);
        let out = analysis_of(&g, stratum, input, &cfg, &WordBudget::new(1_200_000));
        assert!(
            !out.words.is_empty(),
            "{text}: candidate set always contains at least the seed"
        );
        eprintln!(
            "  {text}: {} candidate(s){}",
            out.words.len(),
            if out.capped {
                " [CAP FIRED — partial]"
            } else {
                ""
            }
        );
    }
}

// MergeEquivalentAnalyses + Alternatives + expand_alternatives across a stratum boundary.

#[test]
fn merge_equivalent_analyses_keeps_distinct_rule_histories_as_siblings() {
    // Two different rules (idA, idB) with a phonologically identical suffix "n" unapply to the same shape "ag", but each leaves a distinct unapplied-rule-count multiset ({idA:1} vs {idB:1}); the state key (unlike the old shape-only key) tells them apart, so both survive as top-level candidates rather than one folding into the other's Alternatives.
    let mut g = load_alpha_grammar();
    let rule_a = suffix_rule(&g, 200, "n"); // morpheme 200
    let rule_b = suffix_rule(&g, 201, "n"); // morpheme 201, phonologically identical suffix
    let id_a = push_mrule(&mut g, rule_a);
    let id_b = push_mrule(&mut g, rule_b);
    let s0 = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![id_a, id_b], vec![]);

    let cfg = AnalyzerConfig {
        merge_equivalent: true,
        max_unapplications: 0,
        max_stem_count: 2,
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: false,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };

    let input0 = word(&g, "agn", s0);
    let out0 = analysis_of(&g, s0, input0, &cfg, &WordBudget::new(1_000_000));
    assert!(!out0.capped);
    let ag_shape = vec![cd(&g, "char_a"), cd(&g, "char_g")];
    let ag_candidates: Vec<&Word> = out0
        .words
        .iter()
        .filter(|w| char_defs(&w.shape) == ag_shape)
        .collect();
    assert_eq!(
        ag_candidates.len(),
        2,
        "idA and idB have distinct rule-unapplication multisets, so both stay top-level candidates \
         reaching shape [a,g]; got {ag_candidates:?}"
    );
    for w in &ag_candidates {
        assert!(
            w.alternatives.is_empty(),
            "a distinct-history candidate must not be folded, so it carries no alternatives; \
             trail={:?}",
            w.trail.rules()
        );
    }
    let mut seen_ids: Vec<MRuleId> = ag_candidates
        .iter()
        .map(|w| w.trail.rules()[0].expect("analysis always records a known rule"))
        .collect();
    seen_ids.sort_by_key(|id| id.0);
    let mut want_ids = vec![id_a, id_b];
    want_ids.sort_by_key(|id| id.0);
    assert_eq!(
        seen_ids, want_ids,
        "the two siblings together cover both idA and idB"
    );
}

#[test]
fn merge_equivalent_analyses_folds_same_rule_multiset_in_either_order_and_expand_recovers_both() {
    // An Unordered stratum's `combination` cascade explores both P-then-S and S-then-P (each a distinct WordKey, since trail order differs), but both reach shape "ag" with the identical rule multiset {P:1, S:1} -- an equal AnalysisStateKey -- so the merge folds the second into the first's Alternatives.
    let mut g = load_alpha_grammar();
    let rule_p = prefix_rule(&g, 200, "p"); // P: strips a leading "p"
    let rule_s = suffix_rule(&g, 300, "n"); // S: strips a trailing "n"
    let rule_z = suffix_rule(&g, 400, "g"); // a further (deeper) suffix, morpheme 400
    let id_p = push_mrule(&mut g, rule_p);
    let id_s = push_mrule(&mut g, rule_s);
    let id_z = push_mrule(&mut g, rule_z);
    let s0 = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![id_p, id_s], vec![]);
    let s1 = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![id_z], vec![]);

    let cfg = AnalyzerConfig {
        merge_equivalent: true,
        max_unapplications: 0,
        max_stem_count: 2,
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: false,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };

    // Stratum 0: "pagn" -- unapplying P then S ("agn" -> "ag") and S then P ("pag" -> "ag") both reach "ag".
    let input0 = word(&g, "pagn", s0);
    let out0 = analysis_of(&g, s0, input0, &cfg, &WordBudget::new(1_000_000));
    assert!(!out0.capped);
    let ag_shape = vec![cd(&g, "char_a"), cd(&g, "char_g")];
    let ag_candidates: Vec<&Word> = out0
        .words
        .iter()
        .filter(|w| char_defs(&w.shape) == ag_shape)
        .collect();
    assert_eq!(
        ag_candidates.len(),
        1,
        "P-then-S and S-then-P reach the same AnalysisStateKey (shape [a,g], multiset {{P:1,S:1}}) \
         and must fold into a single top-level candidate; got {ag_candidates:?}"
    );
    let canonical = ag_candidates[0].clone();
    assert_eq!(
        canonical.alternatives.len(),
        1,
        "the order-variant arrival must be folded into Alternatives, not dropped or left a sibling; \
         canonical.trail.rules()={:?}",
        canonical.trail.rules()
    );
    // The canonical and its lone alternative are the two rule orders, [P,S] and [S,P].
    let mut got_orders: Vec<Vec<MRuleId>> = vec![
        canonical
            .trail
            .rules()
            .iter()
            .map(|id| id.expect("analysis always records a known rule"))
            .collect(),
        canonical
            .alternatives
            .get(0)
            .expect("one alternative")
            .word(&canonical)
            .trail
            .rules()
            .iter()
            .map(|id| id.expect("analysis always records a known rule"))
            .collect(),
    ];
    got_orders.sort();
    let mut want_orders = vec![vec![id_p, id_s], vec![id_s, id_p]];
    want_orders.sort();
    assert_eq!(
        got_orders, want_orders,
        "canonical + alternative together cover both rule orders"
    );

    // Stratum 1: feed the single canonical word in; the alternative rides along without descending as its own candidate.
    let out1 = analysis_of(&g, s1, canonical, &cfg, &WordBudget::new(1_000_000));
    assert!(!out1.capped);
    let a_shape = vec![cd(&g, "char_a")];
    let final_word = out1
        .words
        .iter()
        .find(|w| char_defs(&w.shape) == a_shape)
        .expect("stratum 1 reaches shape [a]")
        .clone();

    // expand_alternatives must reconstruct both histories (each now also carrying idZ), matching what an unmerged engine would have produced.
    let expanded = final_word.expand_alternatives();
    let mut got: Vec<Vec<Option<MRuleId>>> =
        expanded.iter().map(|w| w.trail.rules().clone()).collect();
    got.sort();
    let mut want = vec![
        vec![Some(id_p), Some(id_s), Some(id_z)],
        vec![Some(id_s), Some(id_p), Some(id_z)],
    ];
    want.sort();
    assert_eq!(
        got, want,
        "expand_alternatives must recover both the [P,S,Z] and [S,P,Z] histories, matching the \
         signatures a non-merging engine would have produced"
    );
    for w in &expanded {
        assert_eq!(
            char_defs(&w.shape),
            a_shape,
            "every expanded alternative shares the final shape"
        );
    }
}

#[test]
fn cascade_diamond_never_holds_more_live_words_than_distinct_outputs_plus_depth() {
    // Two front-strip + two back-strip rules on "pkagn" give the root state C(4,2)=6 histories, pinning the live-frontier bound (`docs/research/live-frontier-memory-bound.md`); a fresh OS thread per libtest fn makes the real env var here an implicit, leak-free reset.
    std::env::set_var("HC_FRONTIER_STATS", "1");

    let mut g = load_alpha_grammar();
    let rule_p1 = prefix_rule(&g, 200, "p");
    let rule_p2 = prefix_rule(&g, 201, "k");
    let rule_s1 = suffix_rule(&g, 300, "n");
    let rule_s2 = suffix_rule(&g, 301, "g");
    let id_p1 = push_mrule(&mut g, rule_p1);
    let id_p2 = push_mrule(&mut g, rule_p2);
    let id_s1 = push_mrule(&mut g, rule_s1);
    let id_s2 = push_mrule(&mut g, rule_s2);
    let s0 = push_stratum(
        &mut g,
        MorphRuleOrder::Unordered,
        vec![id_p1, id_p2, id_s1, id_s2],
        vec![],
    );

    let cfg = AnalyzerConfig {
        merge_equivalent: true,
        max_unapplications: 0,
        max_stem_count: 2,
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: false,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    let input = word(&g, "pkagn", s0);
    let out = analysis_of(&g, s0, input, &cfg, &WordBudget::new(10_000_000));
    assert!(!out.capped);
    let root_shape = vec![cd(&g, "char_a")];
    assert!(
        out.words.iter().any(|w| char_defs(&w.shape) == root_shape),
        "the fully-stripped root [a] must be reached"
    );

    let snap = pg_rules::stratum::frontier_profile::snapshot();
    let distinct_outputs = out.words.len() as u64;
    let bound = distinct_outputs + snap.max_depth;
    assert!(
        snap.max_live_words <= bound,
        "live frontier peaked at {} words, exceeding distinct outputs ({distinct_outputs}) + \
         depth ({}) = {bound}; apply_mrules/apply_templates must stream into the stratum's own \
         dedup accumulator, not concatenate an owned Vec per recursive call",
        snap.max_live_words,
        snap.max_depth,
    );
}

#[test]
fn merge_generalizes_canonical_syntactic_fs_over_folded_alternative() {
    // The always-equal-FS case this public API can reach; the differing-FS branch is unit-tested in `stratum.rs`'s `generalize_syn_fs_tests` instead (see the assertion messages below for why).
    let mut g = load_alpha_grammar();
    let rule_p = prefix_rule(&g, 200, "p");
    let rule_s = suffix_rule(&g, 300, "n");
    let id_p = push_mrule(&mut g, rule_p);
    let id_s = push_mrule(&mut g, rule_s);
    let s0 = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![id_p, id_s], vec![]);

    let cfg = AnalyzerConfig {
        merge_equivalent: true,
        max_unapplications: 0,
        max_stem_count: 2,
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: false,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    let input = word(&g, "pagn", s0);
    let out = analysis_of(&g, s0, input, &cfg, &WordBudget::new(1_000_000));
    assert!(!out.capped);
    let ag_shape = vec![cd(&g, "char_a"), cd(&g, "char_g")];
    let canonical = out
        .words
        .iter()
        .find(|w| char_defs(&w.shape) == ag_shape)
        .expect("stratum reaches shape [a,g]");
    assert_eq!(
        canonical.alternatives.len(),
        1,
        "the two rule orders must have folded (see the dedicated fold test above)"
    );
    let mask3 = |_: pg_featstruct::FeatId| 0b111u64;
    assert_eq!(
        canonical.syn_fs,
        pg_featstruct::union(
            &canonical.syn_fs,
            canonical
                .alternatives
                .get(0)
                .expect("one alternative")
                .syn_fs(),
            &mask3
        ),
        "the merge's generalization call must be exactly `union(canonical, alternative)`, even in \
         this always-equal-FS case"
    );
    assert_eq!(
        canonical.syn_fs,
        pg_featstruct::FeatureStruct::EMPTY,
        "both P and S declare FsId(0) (empty) required/out syntactic FS, so the fold's \
         generalization is observably a no-op here: an equal AnalysisStateKey already forces equal \
         syn_fs by the key's own definition, so the genuinely-differing-FS case is unreachable from \
         this public API -- it is covered instead by `pg-rules/src/stratum.rs`'s \
         `generalize_syn_fs_tests::widens_the_canonical_to_the_union_when_the_alternative_differs`"
    );
}

// `--word-timeout-ms` must be enforced during synthesis, not just analysis: a budget with an already-expired deadline (not a wall-clock race) proves it, since analysis/synthesis timing both vary by machine.
#[test]
fn synth_stratum_traced_pre_expired_deadline_times_out_and_cuts_the_walk_short() {
    // Guided synthesis only reapplies what the word's own trail says is next, so this hand-sets a two-step trail and uses push_cache_suffix_rule (registers in g.allomorph_owners, required by the cached synth_affix_cached path).
    let mut g = load_alpha_grammar();
    let a = push_cache_suffix_rule(&mut g, 200, "p");
    let b = push_cache_suffix_rule(&mut g, 300, "k");
    let s = push_stratum(&mut g, MorphRuleOrder::Linear, vec![a, b], vec![]);

    let mut root = word(&g, "a", s);
    // The trail a real analysis of "apk" would produce: B unapplied first (index 0), then A (index 1); guided synthesis walks it back off the end, A then B.
    root.trail = pg_rules::trail::Trail::from_slots([(Some(b), None), (Some(a), None)]);
    root.mrule_app_index = 1;

    let cache = RuleCache::build(&g);

    // Baseline: no deadline armed; establishes that this trail genuinely drives synthesis and records the uninterrupted output count N.
    let full_budget = WordBudget::new(usize::MAX);
    let full = synthesize_stratum_traced_with_policy(
        &g,
        s,
        root.clone(),
        &cache,
        &full_budget,
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        !full_budget.timed_out(),
        "no --word-timeout-ms deadline was armed -- must never time out"
    );
    let n = full.len();
    eprintln!(
        "baseline (no deadline) synthesis produced {n} word(s), shapes={:?}",
        candidate_shapes(&full)
    );
    assert!(
        n >= 1,
        "the analysis root must genuinely drive synthesis to at least one output; got {n}"
    );
    let surface_shape = vec![cd(&g, "char_a"), cd(&g, "char_p"), cd(&g, "char_k")];
    assert!(
        candidate_shapes(&full).contains(&surface_shape),
        "the uninterrupted synthesis walk must reconstruct the original surface [a,p,k]; got {:?}",
        candidate_shapes(&full)
    );

    // Guard: an otherwise-identical call with an already-elapsed deadline; timed_out() == true proves synthesis itself consults the deadline.
    let expired_budget = WordBudget::new(usize::MAX).with_timeout(Some(Duration::ZERO));
    let capped = synthesize_stratum_traced_with_policy(
        &g,
        s,
        root,
        &cache,
        &expired_budget,
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        expired_budget.timed_out(),
        "a pre-expired --word-timeout-ms deadline must be caught by synthesis's own \
         `budget.deadline_expired()` checks (synth_apply_mrules/synth_apply_templates/\
         guided_template_apply/synth_slots_generic) -- pre-fix, `synthesize_stratum_traced_with_policy` took no \
         `&WordBudget` parameter at all and could not observe any deadline during synthesis"
    );
    assert!(
        !expired_budget.capped(),
        "the work cap (usize::MAX) must never fire -- this budget's `timed_out` must come from the \
         deadline, not the step count"
    );
    if n > 1 {
        assert!(
            capped.len() < n,
            "a pre-expired deadline must cut the synthesis walk short of its full uninterrupted \
             output ({n} word(s)); got {} word(s) -- the deadline doesn't appear to have shortened \
             the walk at all",
            capped.len()
        );
    }
}

#[test]
fn copy_agreement_pruning_is_on_by_default() {
    assert!(AnalyzerConfig::default().switches.prune_disagreeing_copies);
}

#[test]
fn synthesis_optional_stem_paths_share_the_per_word_allowance() {
    let mut g = load_alpha_grammar();
    let rid = push_cache_suffix_rule(&mut g, 200, "p");
    let stratum = push_stratum(&mut g, MorphRuleOrder::Linear, vec![rid], vec![]);
    let cache = RuleCache::build(&g);
    let char_a = cd(&g, "char_a");
    let lanes = g.char_tables[0].get(CharDefId(char_a)).feature_lanes();
    let mut builder = ShapeBuilder::with_features(g.phon_features.len() as u32);
    for _ in 0..18 {
        builder.push_segment_with_lanes(char_a, lanes);
        builder.set_last_flags(pg_shape::NodeFlags::OPTIONAL);
    }
    builder.push_segment_with_lanes(char_a, lanes);
    let mut stem = Word::new(builder.finish(), stratum);
    stem.morphological_rule_unapplied(false, Some(rid));

    let budget = WordBudget::without_reserve(64);
    let output = synthesize_stratum_traced_with_policy(
        &g,
        stratum,
        stem,
        &cache,
        &budget,
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        output.is_empty(),
        "an interrupted confirmation has no completed output"
    );
    assert!(
        budget.capped(),
        "ordinary synthesis must honor the shared cap"
    );
    assert_eq!(budget.work_steps(), 64);
    assert!(!budget.timed_out(), "the bound is deterministic");
}

// ---- root lookup as the last-analysed stratum creates each word ----------------------------

/// "pagn" under unordered P (prefix p) and S (suffix n): P-then-S and S-then-P both reach "ag", so that canonical holds one alternative.
fn two_orders_to_ag() -> (Grammar, StratumId, AnalyzerConfig) {
    let mut g = load_alpha_grammar();
    let rule_p = prefix_rule(&g, 200, "p");
    let rule_s = suffix_rule(&g, 300, "n");
    let id_p = push_mrule(&mut g, rule_p);
    let id_s = push_mrule(&mut g, rule_s);
    let s0 = push_stratum(&mut g, MorphRuleOrder::Unordered, vec![id_p, id_s], vec![]);
    let cfg = AnalyzerConfig {
        merge_equivalent: true,
        max_unapplications: 0,
        max_stem_count: 2,
        switches: pg_rules::stratum::AnalysisSwitches {
            prune_disagreeing_copies: false,
            ..Default::default()
        },
        ..AnalyzerConfig::default()
    };
    (g, s0, cfg)
}

fn analyze_last(
    g: &Grammar,
    s: StratumId,
    cfg: &AnalyzerConfig,
    budget: &WordBudget,
    gate: Option<&dyn Fn(&Word) -> bool>,
    from_words: usize,
) -> pg_rules::stratum::StratumAnalysis {
    analyze_last_stratum(
        g,
        s,
        word(g, "pagn", s),
        cfg,
        None,
        None,
        None,
        budget,
        &pg_rules::shared_values::SharedValues::default(),
        None,
        FinalTemplateAnalysisPolicy::default(),
        None,
        &NoopSink,
        TraceHandle::DUMMY,
        gate.map(|has_root| pg_rules::stratum::RootGate {
            has_root,
            from_words,
        }),
    )
    .into_analysis()
}

#[test]
fn a_word_with_no_root_keeps_its_place_and_drops_the_alternatives_folded_into_it() {
    let (g, s0, cfg) = two_orders_to_ag();
    let ag = vec![cd(&g, "char_a"), cd(&g, "char_g")];
    let plain_budget = WordBudget::new(1_000_000);
    let plain = analyze_last(&g, s0, &cfg, &plain_budget, None, 0);
    let alternatives = |out: &pg_rules::stratum::StratumAnalysis| -> Vec<usize> {
        out.words.iter().map(|w| w.alternatives.len()).collect()
    };
    let keys = |out: &pg_rules::stratum::StratumAnalysis| -> Vec<_> {
        out.words.iter().map(|w| w.dedup_key()).collect()
    };
    assert_eq!(alternatives(&plain).iter().sum::<usize>(), 1);

    let seen = std::cell::RefCell::new(Vec::new());
    let rooted = |w: &Word| {
        seen.borrow_mut().push(char_defs(&w.shape));
        true
    };
    let rooted_budget = WordBudget::new(1_000_000);
    let with_roots = analyze_last(&g, s0, &cfg, &rooted_budget, Some(&rooted), 0);
    assert_eq!(alternatives(&with_roots), alternatives(&plain));
    assert_eq!(
        *seen.borrow(),
        vec![ag.clone()],
        "the gate is asked once, of the one word something folds into"
    );

    let no_ag = |w: &Word| char_defs(&w.shape) != ag;
    let without_budget = WordBudget::new(1_000_000);
    let without = analyze_last(&g, s0, &cfg, &without_budget, Some(&no_ag), 0);
    assert_eq!(
        keys(&without),
        keys(&plain),
        "the same words in the same order"
    );
    assert_eq!(alternatives(&without).iter().sum::<usize>(), 0);
    assert_eq!(
        (rooted_budget.work_steps(), without_budget.work_steps()),
        (plain_budget.work_steps(), plain_budget.work_steps()),
        "the gate changes no work"
    );
}

#[test]
fn the_gate_changes_no_word_and_no_cap_at_any_work_cap_or_starting_size() {
    let (g, s0, cfg) = two_orders_to_ag();
    let free = WordBudget::new(usize::MAX);
    let outputs = analyze_last(&g, s0, &cfg, &free, None, 0).words.len();
    let analysis_work = free.work_steps();
    let (mut capped_runs, mut kept, mut dropped) = (0, 0, 0);
    for from_words in 0..outputs + 2 {
        for cap in 1..analysis_work + 2 {
            let asked = std::cell::RefCell::new(Vec::new());
            let rootless = |w: &Word| {
                asked.borrow_mut().push(w.dedup_key());
                false
            };
            let (plain_budget, gated_budget) = (WordBudget::new(cap), WordBudget::new(cap));
            let plain = analyze_last(&g, s0, &cfg, &plain_budget, None, 0);
            let gated = analyze_last(&g, s0, &cfg, &gated_budget, Some(&rootless), from_words);
            let at = format!("from {from_words} words, cap {cap}");
            assert_eq!(gated.capped, plain.capped, "{at}");
            assert_eq!(
                gated
                    .words
                    .iter()
                    .map(|w| w.dedup_key())
                    .collect::<Vec<_>>(),
                plain
                    .words
                    .iter()
                    .map(|w| w.dedup_key())
                    .collect::<Vec<_>>(),
                "{at}"
            );
            assert_eq!(gated_budget.work_steps(), plain_budget.work_steps(), "{at}");
            let mut once = asked.borrow().clone();
            once.dedup();
            assert_eq!(
                once.len(),
                asked.borrow().len(),
                "{at}: a word is asked about once"
            );
            let alternatives = |out: &pg_rules::stratum::StratumAnalysis| -> usize {
                out.words.iter().map(|w| w.alternatives.len()).sum()
            };
            assert!(alternatives(&gated) <= alternatives(&plain), "{at}");
            kept += alternatives(&gated);
            dropped += alternatives(&plain) - alternatives(&gated);
            capped_runs += usize::from(plain.capped);
        }
    }
    assert!(
        capped_runs > 0,
        "no cap below {analysis_work} capped the run"
    );
    assert!(
        kept > 0 && dropped > 0,
        "{kept} alternatives kept and {dropped} dropped: both sides of the starting size must be reached"
    );
}

#[test]
fn a_stratum_with_too_few_words_is_never_asked_and_keeps_every_alternative() {
    let (g, s0, cfg) = two_orders_to_ag();
    let asked = std::cell::Cell::new(0);
    let rootless = |_: &Word| {
        asked.set(asked.get() + 1);
        false
    };
    let out = analyze_last(
        &g,
        s0,
        &cfg,
        &WordBudget::new(1_000_000),
        Some(&rootless),
        100,
    );
    assert_eq!(asked.get(), 0);
    assert_eq!(
        out.words
            .iter()
            .map(|w| w.alternatives.len())
            .sum::<usize>(),
        1
    );
}
