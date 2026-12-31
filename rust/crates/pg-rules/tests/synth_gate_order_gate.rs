//! Pins `SynthesisAffixProcessRule.Apply`'s gate order: the syn-FS unify runs last, not first. See
//! docs/research/pg-rules-synth-gate-order-design-notes.md.

#[path = "common/mod.rs"]
mod common;
#[path = "common/stratum_helpers.rs"]
mod stratum_helpers;

use common::load_alpha_grammar;
use pg_featstruct::{FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue, FsId, SymbolBits};
use pg_grammar_model::model::{
    AffixAllomorphDef, AffixProcessRuleDef, AffixTemplateDef, AllomorphId, AllomorphOwner,
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, MorphRuleOrder,
    MorphemeId, MprSet, OutputAction, PartRef, Pattern, PatternNode, ReduplicationHint,
    SimpleContext, SlotDef, StratumDef, StratumId, TableId, TemplateId, TemplateSlotZone, VarTable,
};
use pg_rules::cache::RuleCache;
use pg_rules::stratum::synthesis_slots::synthesize_template;
use pg_rules::stratum::{
    synthesize_stratum_traced_with_policy, FinalTemplateSynthesisPolicy, WordBudget,
};
use pg_rules::trace::{
    FailureReason, NoopSink, TraceHandle, TraceSink, TraceSource, TraceType, TreeTraceSink,
};
use pg_rules::Word;
use pg_shape::{NodeKind, Shape, ShapeBuilder};
use stratum_helpers::synthesis_of;

// ---- shared harness (mirrors `template_partial_gate.rs`) ----------------------------------------

fn shape_with_lanes(g: &Grammar, text: &str) -> Shape {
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
            NodeKind::Segment => b.push_segment_with_lanes(cd, &lanes),
            NodeKind::Boundary => b.push_boundary_with_lanes(cd, &lanes),
            _ => {}
        }
    }
    b.finish()
}

fn word(g: &Grammar, text: &str, stratum: StratumId) -> Word {
    Word::new(shape_with_lanes(g, text), stratum)
}

fn ctx(nc: &str, g: &Grammar) -> SimpleContext {
    pg_grammar_model::model::SimpleContext {
        nat_class: common::nat_class(g, nc),
        vars: vec![],
    }
}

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
        shape: pg_grammar_model::model::SegmentedText {
            text: text.to_string(),
            shape,
        },
    }
}

/// A one-feature `FeatureStruct`: `FeatId(0) = Symbolic(bits)`, bypassing the loader's syntactic feature system entirely since the unify itself never reads `g.syn_features`.
fn one_feature_fs(bits: u64) -> FeatureStruct {
    let mut b = FeatureStructBuilder::new();
    b.add(FeatId(0), FeatureValue::Symbolic(SymbolBits(bits)));
    b.build()
}

/// Pushes a single-allomorph, non-template, non-partial `AffixProcess` suffix rule with a caller-supplied `required_syn_fs`, registered in `g.allomorph_owners` so `RuleCache` can resolve it.
fn push_suffix_rule_with_syn_fs(
    g: &mut Grammar,
    morpheme: u32,
    seg: &str,
    required_syn_fs: FsId,
) -> MRuleId {
    let mrule_id = MRuleId(g.mrules.len() as u32);
    let allo_id = AllomorphId(g.allomorph_owners.len() as u32);
    g.allomorph_owners.push(AllomorphOwner::Affix(mrule_id, 0));
    let rule = MorphRuleDef::AffixProcess(AffixProcessRuleDef {
        morpheme: MorphemeId(morpheme),
        name: None,
        blockable: false,
        partial_reason: None,
        max_apps: 1,
        required_syn_fs,
        out_syn_fs: FsId(0),
        obligatory_features: vec![],
        required_stem_name: None,
        is_template_rule: false,
        is_clitic_rule: None,
        allomorphs: vec![AffixAllomorphDef {
            env_guids: Vec::new(),
            xml_key: String::new(),
            id: allo_id,
            environments: vec![],
            co_occurrence: vec![],
            required_syn_fs: FsId(0),
            vars: VarTable::default(),
            required_mpr: MprSet::EMPTY,
            excluded_mpr: MprSet::EMPTY,
            out_mpr: MprSet::EMPTY,
            redup_hint: ReduplicationHint::Suffix,
            lhs: vec![one_or_more("nc_any", g)],
            rhs: vec![
                OutputAction::Copy(PartRef::Input(0)),
                insert_segments(g, seg),
            ],
            properties: vec![],
        }],
    });
    g.mrules.push(rule);
    mrule_id
}

fn push_stratum(g: &mut Grammar, mrules: Vec<MRuleId>) -> StratumId {
    let id = StratumId(g.strata.len() as u8);
    g.strata.push(StratumDef {
        name: None,
        table: TableId(0),
        mrule_order: MorphRuleOrder::Linear,
        prules: vec![],
        mrules,
        templates: vec![],
        entries: vec![],
    });
    id
}

/// The shared fixture: a candidate both the syn-FS gate and the final-template-prohibition gate
/// reject; see docs/research/pg-rules-synth-gate-order-design-notes.md.
fn build_fixture() -> (Grammar, StratumId, MRuleId, Word, RuleCache) {
    let mut g = load_alpha_grammar();
    // Disjoint single-bit values on the same fabricated `FeatId(0)`: guaranteed non-unifiable.
    let req_fs = g.fs_interner.intern(one_feature_fs(0b01));
    let r = push_suffix_rule_with_syn_fs(&mut g, 200, "p", req_fs);
    let s = push_stratum(&mut g, vec![r]);
    let cache = RuleCache::build(&g);

    let mut input = word(&g, "a", s);
    input.syn_fs = one_feature_fs(0b10); // disjoint from `req_fs` => the syn-FS gate fails too.
    input.flags.is_last_applied_rule_final = Some(true); // => the final-template gate fails.
    input.flags.set_is_partial(false);
    input.trail = pg_rules::trail::Trail::from_slots([(Some(r), None)]);
    input.mrule_app_index = 0;

    (g, s, r, input, cache)
}

#[test]
fn both_gates_reject_first_reported_reason_is_the_template_prohibition() {
    let (g, s, r, input, cache) = build_fixture();
    let budget = WordBudget::new(1_000_000);
    let sink = TreeTraceSink::new();
    let root = sink.generate_words();

    synthesize_stratum_traced_with_policy(
        &g,
        s,
        input,
        &cache,
        &budget,
        FinalTemplateSynthesisPolicy::default(),
        None,
        None,
        &sink,
        root,
    );

    // Finds every rule-level gate node (`subrule_index == Some(-1)`); see docs/research/pg-rules-synth-gate-order-design-notes.md.
    let mut rule_level_reasons = Vec::new();
    fn walk(sink: &TreeTraceSink, h: TraceHandle, r: MRuleId, out: &mut Vec<FailureReason>) {
        let n = sink.node(h);
        if n.type_ == TraceType::MorphologicalRuleSynthesis
            && n.source == TraceSource::MorphRule(r)
            && n.subrule_index == Some(-1)
        {
            if let Some(reason) = n.failure_reason {
                out.push(reason);
            }
        }
        for &c in &n.children {
            walk(sink, c, r, out);
        }
    }
    walk(&sink, root, r, &mut rule_level_reasons);

    assert_eq!(
        rule_level_reasons,
        vec![FailureReason::NonPartialRuleProhibitedAfterFinalTemplate],
        "both the syn-FS gate and the final-template-prohibition gate reject this candidate; \
         C# (`SynthesisAffixProcessRule.cs:44-131`) checks the template prohibition BEFORE the \
         syn-FS unify (which is LAST), so that must be the (only) reason reported -- got \
         {rule_level_reasons:?}"
    );
}

#[test]
fn reorder_does_not_change_the_surviving_word_set() {
    // Same fixture through the untraced entry point: confirms the reorder is trace-only.
    let (g, s, _r, input, cache) = build_fixture();
    let out = synthesis_of(&g, s, input, 10_000, &cache);
    assert!(
        out.is_empty(),
        "the rule must still be rejected (by whichever gate fires first) after the reorder; got \
         {} surviving word(s)",
        out.len()
    );
}

#[test]
fn syn_fs_gate_still_applies_when_every_gate_actually_passes() {
    // The positive-path half: the syn-FS gate, now last, must still succeed when it actually unifies.
    let mut g = load_alpha_grammar();
    let req_fs = g.fs_interner.intern(one_feature_fs(0b01));
    let r = push_suffix_rule_with_syn_fs(&mut g, 201, "p", req_fs);
    let s = push_stratum(&mut g, vec![r]);
    let cache = RuleCache::build(&g);

    let mut input = word(&g, "a", s);
    input.syn_fs = one_feature_fs(0b01); // unifies with `req_fs` (same bit).
    input.trail = pg_rules::trail::Trail::from_slots([(Some(r), None)]);
    input.mrule_app_index = 0;

    let out = synthesis_of(&g, s, input, 10_000, &cache);
    assert_eq!(
        out.len(),
        1,
        "the rule must still apply when every gate (including the now-last syn-FS one) passes"
    );
    let chars: Vec<u32> = out[0].shape.interior().map(|(_, _, cd, _)| cd).collect();
    let expected: Vec<u32> = shape_with_lanes(&g, "ap")
        .interior()
        .map(|(_, _, cd, _)| cd)
        .collect();
    assert_eq!(
        chars, expected,
        "the suffix must still be produced correctly"
    );
}

#[test]
fn synthesis_override_bypasses_partial_word_rescue_at_final_gate() {
    let (g, s, _r, mut input, cache) = build_fixture();
    input.syn_fs = one_feature_fs(0b01);
    input.flags.set_is_partial(true);
    let baseline = synthesis_of(&g, s, input.clone(), 10_000, &cache);
    assert_eq!(
        baseline.len(),
        1,
        "partial-word rescue allows the final gate"
    );
    let out = synthesize_stratum_traced_with_policy(
        &g,
        s,
        input,
        &cache,
        &WordBudget::new(1_000_000),
        FinalTemplateSynthesisPolicy {
            always_enforce: true,
        },
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        out.is_empty(),
        "override must enforce the final-template prohibition"
    );

    let (mut g, s, r, mut input, cache) = build_fixture();
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[r.0 as usize] {
        def.partial_reason =
            Some(pg_grammar_model::model::PartialMorphemeReason::UnclassifiedAffix);
    }
    input.syn_fs = one_feature_fs(0b01);
    input.flags.set_is_partial(false);
    let baseline = synthesis_of(&g, s, input.clone(), 10_000, &cache);
    assert_eq!(
        baseline.len(),
        1,
        "partial-rule rescue allows the final gate"
    );
    let out = synthesize_stratum_traced_with_policy(
        &g,
        s,
        input,
        &cache,
        &WordBudget::new(1_000_000),
        FinalTemplateSynthesisPolicy {
            always_enforce: true,
        },
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        out.is_empty(),
        "override must bypass the partial-rule rescue"
    );
}

#[test]
fn synthesis_override_bypasses_partial_word_rescue_for_compounding() {
    let mut g = load_alpha_grammar();
    let rule = MorphRuleDef::Compounding(CompoundingRuleDef {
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
            head_lhs: vec![one_or_more("nc_any", &g)],
            non_head_lhs: vec![one_or_more("nc_any", &g)],
            rhs: vec![
                OutputAction::Copy(PartRef::Head(0)),
                OutputAction::Copy(PartRef::NonHead(0)),
            ],
        }],
    });
    let rid = MRuleId(g.mrules.len() as u32);
    g.mrules.push(rule);
    let s = push_stratum(&mut g, vec![rid]);
    let cache = RuleCache::build(&g);
    let mut input = word(&g, "a", s);
    input.non_head_unapplied(word(&g, "a", s));
    input.flags.is_last_applied_rule_final = Some(true);
    input.flags.set_is_partial(true);
    input.trail = pg_rules::trail::Trail::from_slots([(Some(rid), None)]);
    input.mrule_app_index = 0;

    let baseline = synthesis_of(&g, s, input.clone(), 10_000, &cache);
    assert_eq!(baseline.len(), 1, "partial-word rescue allows compounding");
    let enforced = synthesize_stratum_traced_with_policy(
        &g,
        s,
        input,
        &cache,
        &WordBudget::new(1_000_000),
        FinalTemplateSynthesisPolicy {
            always_enforce: true,
        },
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        enforced.is_empty(),
        "override must bypass compounding's partial-word rescue"
    );
}

#[test]
fn ordinary_synthesis_uses_the_call_site_role_for_a_shared_affix_id() {
    let mut g = load_alpha_grammar();
    let r = push_suffix_rule_with_syn_fs(&mut g, 200, "p", pg_featstruct::FsId(0));
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[r.0 as usize] {
        def.is_template_rule = true;
    }
    let s = push_stratum(&mut g, vec![r]);
    let cache = RuleCache::build(&g);
    let mut input = word(&g, "a", s);
    input.flags.is_last_applied_rule_final = Some(true);
    input.trail = pg_rules::trail::Trail::from_slots([(Some(r), None)]);
    input.mrule_app_index = 0;

    let out = synthesize_stratum_traced_with_policy(
        &g,
        s,
        input,
        &cache,
        &WordBudget::new(1_000_000),
        FinalTemplateSynthesisPolicy {
            always_enforce: true,
        },
        None,
        None,
        &NoopSink,
        TraceHandle::DUMMY,
    );
    assert!(
        out.is_empty(),
        "ordinary invocation must remain prohibited after a final template"
    );
}

#[test]
fn compounding_in_a_template_slot_bypasses_the_ordinary_synthesis_gate() {
    let mut g = load_alpha_grammar();
    let r = MRuleId(g.mrules.len() as u32);
    g.mrules.push(MorphRuleDef::Compounding(CompoundingRuleDef {
        xml_id: "template-compound".into(),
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
            head_lhs: vec![one_or_more("nc_any", &g)],
            non_head_lhs: vec![one_or_more("nc_any", &g)],
            rhs: vec![
                OutputAction::Copy(PartRef::Head(0)),
                OutputAction::Copy(PartRef::NonHead(0)),
            ],
        }],
    }));
    let tid = TemplateId(g.templates.len() as u32);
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
            rules: vec![r],
        }],
    });
    let mut input = word(&g, "a", StratumId(0));
    input.non_head_unapplied(word(&g, "a", StratumId(0)));
    input.flags.is_last_applied_rule_final = Some(true);

    let out = synthesize_template(&g, tid, &input, 100);
    assert_eq!(
        out.len(),
        1,
        "a template-slot compounding invocation is not an ordinary-after-final rule"
    );
}

#[test]
fn direct_template_affix_synthesis_preserves_legacy_metadata_role() {
    let mut g = load_alpha_grammar();
    let r = push_suffix_rule_with_syn_fs(&mut g, 200, "p", pg_featstruct::FsId(0));
    if let MorphRuleDef::AffixProcess(def) = &mut g.mrules[r.0 as usize] {
        def.is_template_rule = true;
    }
    let mut input = word(&g, "a", StratumId(0));
    input.flags.is_last_applied_rule_final = Some(true);

    let out = pg_rules::morph::synthesize(&g, &input, &g.mrules[r.0 as usize]);
    assert_eq!(
        out.len(),
        1,
        "the context-free compatibility API must retain template metadata semantics"
    );
}
