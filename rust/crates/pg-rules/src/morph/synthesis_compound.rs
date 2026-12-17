use super::analysis_syntactic::{
    compound_gate, observed_syn_unifiable, record_syn_gate, synth_syn_fs,
};
use super::lanes::{ctx_cd_set, ctx_lanes};
use super::synthesis_affix::{final_template_prohibits, ordinary_invocation};
use super::transfer::{
    attribute_morphs, compile_parts, copy_part, freeze_out, insert_segments, part_ranges, segs_of,
    Origin, OutNode, PartSource,
};
use super::{
    capture_mpr_failure, mpr_gate_reason, mpr_gate_reason_traced, record_mrule_invocation_end,
    record_mrule_none_residual, record_mrule_reach,
};
use crate::observations::{CompoundMember, Decision, MprGateOwner, Recorder};
use crate::stats::MRuleStatsCtx;
use crate::stratum::{FinalTemplateSynthesisPolicy, RuleInvocationRole};
use crate::trace::{FailureReason, TraceHandle, TraceSink};
use crate::word::{MorphRecord, Word, NO_APPLICATION};
use pg_featstruct::{unify, FeatureStruct};
use pg_fst::{Fst, Segment, Transduce};
use pg_grammar_model::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, OutputAction, PartRef, TableId,
};
use pg_shape::{NodeKind, NO_CHAR_DEF};

pub(super) fn synth_compound<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mstats: Option<MRuleStatsCtx>,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(nh) = word.current_non_head().cloned() else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    // Gating.
    if !observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, nh.syn_fs()) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.head_required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if final_template_prohibits(ordinary_invocation(role), word, false, policy) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !compound_gate(mstats, &rule.head_prod_restrictions_mpr, word.mpr()) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    // A compounding rule has no `MorphemeId` and this uncached entry point has no `MRuleId` in scope, so the table is resolved by the rule's own xml id.
    let table = crate::cache::owning_table_for_compounding_rule(g, rule).unwrap_or(TableId(0));
    let (head_segs, head_node_of) = segs_of(g, table, &word.shape, true);
    let (nh_segs, nh_node_of) = segs_of(g, table, &nh.shape, true);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if mpr_gate_reason(g, &sr.required_mpr, &sr.excluded_mpr, word.mpr(), mstats).is_some() {
            continue;
        }
        // Recompiled per call for the same standalone-fixture reason as `synth_affix`.
        let Ok((head_fst, head_names)) = compile_parts(g, table, &sr.head_lhs, "h", true) else {
            continue;
        };
        let Ok((nh_fst, nh_names)) = compile_parts(g, table, &sr.non_head_lhs, "n", true) else {
            continue;
        };
        let matched = synth_compound_subrule(
            g,
            table,
            word,
            &nh,
            rule,
            sr,
            &head_segs,
            &head_node_of,
            &nh_segs,
            &nh_node_of,
            &new_syn,
            &head_fst,
            &head_names,
            &nh_fst,
            &nh_names,
        );
        record_mrule_reach(
            mstats,
            i as u32,
            (head_segs.len() + nh_segs.len()) as u64,
            u64::from(matched.is_ok()),
            &mut reached,
        );
        if let Ok(w) = matched {
            output.push(w);
            break; // C# breaks after the first matching subrule
        }
    }
    record_mrule_invocation_end(
        mstats,
        reached,
        output.len() as u64,
        (head_segs.len() + nh_segs.len()) as u64,
    );
    output
}

/// `RuleCache`-aware sibling of `synth_compound`: gate order differs harmlessly from C#'s (independent boolean gates), and only `HeadProdRestrictMprFeatures` routes through `compounding_rule_not_applied`, matching C#'s own one-site split.
#[allow(clippy::too_many_arguments)]
pub(super) fn synth_compound_cached<const COLLECT_STATS: bool>(
    g: &Grammar,
    word: &Word,
    rule: &CompoundingRuleDef,
    mrid: MRuleId,
    cache: &crate::cache::RuleCache,
    mstats: Option<MRuleStatsCtx>,
    trace: &dyn TraceSink,
    parent: TraceHandle,
    policy: FinalTemplateSynthesisPolicy,
    role: RuleInvocationRole,
) -> Vec<Word> {
    let mode = trace.mode();
    let mstats = if COLLECT_STATS { mstats } else { None };
    let Some(nh) = word.current_non_head().cloned() else {
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if !observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, nh.syn_fs()) {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::NonHeadRequiredSyntacticFeatureStruct,
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundSyntactic {
                    rule: mrid,
                    member: CompoundMember::NonHead,
                    required: g.fs_interner.get(rule.non_head_required_syn_fs),
                    actual: nh.syn_fs(),
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    let new_syn = synth_syn_fs(g, rule.head_required_syn_fs, rule.out_syn_fs, word);
    record_syn_gate(g, mstats, rule.head_required_syn_fs, new_syn.is_some());
    let Some(new_syn) = new_syn else {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::HeadRequiredSyntacticFeatureStruct,
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundSyntactic {
                    rule: mrid,
                    member: CompoundMember::Head,
                    required: g.fs_interner.get(rule.head_required_syn_fs),
                    actual: word.syn_fs(),
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    };
    if final_template_prohibits(ordinary_invocation(role), word, false, policy) {
        if mode.is_tree() {
            trace.morphological_rule_not_applied(
                parent,
                mrid,
                -1,
                word,
                FailureReason::NonPartialRuleProhibitedAfterFinalTemplate,
            );
        } else if let Some(recorder) = mode.recorder() {
            recorder.record_at(
                word,
                Decision::FinalTemplatePolicy {
                    rule: mrid,
                    after_final: true,
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }
    if !compound_gate(mstats, &rule.head_prod_restrictions_mpr, word.mpr()) {
        if mode.is_tree() {
            let event = trace.compounding_rule_not_applied(
                parent,
                mrid,
                word,
                FailureReason::HeadProdRestrictMprFeatures,
            );
            capture_mpr_failure(
                trace,
                event,
                crate::trace::TraceObject::MorphRule(mrid),
                &rule.head_prod_restrictions_mpr,
                &pg_grammar_model::model::MprSet::EMPTY,
                word.mpr(),
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundHeadProductivity {
                    rule: mrid,
                    required: &rule.head_prod_restrictions_mpr,
                    actual: word.mpr(),
                },
            );
        }
        if word.collect_partials() {
            crate::partials::record(
                crate::partials::FailureKind::AffixGate,
                crate::partials::RejectingObject::Rule(mrid),
            );
        }
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    let cc = cache.compound(mrid);
    let table = crate::cache::owning_table_for_mrule(g, mrid).unwrap_or(TableId(0));
    let (head_segs, head_node_of) = segs_of(g, table, &word.shape, true);
    let (nh_segs, nh_node_of) = segs_of(g, table, &nh.shape, true);
    let mut output = Vec::new();
    let mut reached: u32 = 0;
    // The last subrule whose member pattern failed, which names the rule's stop when no subrule matches.
    let mut last_pattern_failure: Option<(usize, FailureReason)> = None;
    for (i, sr) in rule.subrules.iter().enumerate() {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &sr.required_mpr,
            &sr.excluded_mpr,
            word,
            mstats,
            mode,
            MprGateOwner::CompoundSubrule {
                rule: mrid,
                subrule: i,
            },
        ) {
            if word.collect_partials() {
                crate::partials::record(
                    crate::partials::FailureKind::AffixGate,
                    crate::partials::RejectingObject::Rule(mrid),
                );
            }
            if mode.is_tree() {
                let event =
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                capture_mpr_failure(
                    trace,
                    event,
                    crate::trace::TraceObject::MorphRule(mrid),
                    &sr.required_mpr,
                    &sr.excluded_mpr,
                    word.mpr(),
                );
            }
            continue;
        }
        let src = &cc.subrules[i];
        let (Some((head_fst, head_names)), Some((nh_fst, nh_names))) =
            (src.synth_head.as_ref(), src.synth_non_head.as_ref())
        else {
            continue;
        };
        let _sr_time = mstats.map(|m| m.time_allomorph(i));
        let matched = synth_compound_subrule(
            g,
            table,
            word,
            &nh,
            rule,
            sr,
            &head_segs,
            &head_node_of,
            &nh_segs,
            &nh_node_of,
            &new_syn,
            head_fst,
            head_names,
            nh_fst,
            nh_names,
        );
        drop(_sr_time);
        record_mrule_reach(
            mstats,
            i as u32,
            (head_segs.len() + nh_segs.len()) as u64,
            u64::from(matched.is_ok()),
            &mut reached,
        );
        match matched {
            Ok(mut w) => {
                if mode.is_tree() {
                    w.trace = Some(trace.morphological_rule_applied(parent, mrid, i as i32, &w));
                }
                output.push(w);
                break;
            }
            Err(reason) => {
                if mode.is_tree() {
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                } else if let Some(recorder) = mode.recorder() {
                    last_pattern_failure = Some((i, reason));
                    if recorder.wants_compound_stops() {
                        record_compound_pattern(recorder, word, &nh, mrid, i, table, reason, false);
                    }
                }
            }
        }
    }
    if let (true, Some((i, reason)), Some(recorder)) =
        (output.is_empty(), last_pattern_failure, mode.recorder())
    {
        record_compound_pattern(recorder, word, &nh, mrid, i, table, reason, true);
    }
    record_mrule_invocation_end(
        mstats,
        reached,
        output.len() as u64,
        (head_segs.len() + nh_segs.len()) as u64,
    );
    output
}

/// Name a compounding subrule's failed member pattern to a recorder: an observe for the subrule, or the rule's reject once every subrule has failed.
#[allow(clippy::too_many_arguments)]
fn record_compound_pattern(
    recorder: &dyn Recorder,
    head: &Word,
    non_head: &Word,
    rule: MRuleId,
    subrule: usize,
    table: TableId,
    reason: FailureReason,
    reject: bool,
) {
    let (member, shape) = if reason == FailureReason::HeadPattern {
        (CompoundMember::Head, &head.shape)
    } else {
        (CompoundMember::NonHead, &non_head.shape)
    };
    crate::observations::record_or_cut(
        recorder,
        head,
        Decision::CompoundPattern {
            rule,
            subrule,
            table,
            member,
            shape,
            reject,
        },
    );
}

/// Returns which side's pattern failed rather than a bare `None`; the head is tried first, so `NonHeadPattern` is only reported once the head has matched.
#[allow(clippy::too_many_arguments)]
fn synth_compound_subrule(
    g: &Grammar,
    table: TableId,
    word: &Word,
    nh: &Word,
    rule: &CompoundingRuleDef,
    sr: &CompoundingSubruleDef,
    head_segs: &[Segment],
    head_node_of: &[usize],
    nh_segs: &[Segment],
    nh_node_of: &[usize],
    new_syn: &FeatureStruct,
    head_fst: &Fst,
    head_names: &[String],
    nh_fst: &Fst,
    nh_names: &[String],
) -> Result<Word, FailureReason> {
    let head_res = Transduce::new(head_fst, head_segs)
        .anchored(true, true)
        .first_match()
        .ok_or(FailureReason::HeadPattern)?;
    let nh_res = Transduce::new(nh_fst, nh_segs)
        .anchored(true, true)
        .first_match()
        .ok_or(FailureReason::NonHeadPattern)?;
    let head_ranges = part_ranges(head_fst, head_names, &head_res);
    let nh_ranges = part_ranges(nh_fst, nh_names, &nh_res);

    let mut out: Vec<OutNode<'_>> = Vec::new();
    for action in &sr.rhs {
        match action {
            OutputAction::Copy(PartRef::Head(i)) => {
                let src = PartSource {
                    node_of: head_node_of,
                    shape: &word.shape,
                    range: head_ranges[*i as usize],
                    head: true,
                    deleted_gaps: word.extras.deleted_gaps(),
                };
                copy_part(g, table, &mut out, &src, None, None);
            }
            OutputAction::Copy(PartRef::NonHead(i)) => {
                let src = PartSource {
                    node_of: nh_node_of,
                    shape: &nh.shape,
                    range: nh_ranges[*i as usize],
                    head: false,
                    deleted_gaps: nh.extras.deleted_gaps(),
                };
                copy_part(g, table, &mut out, &src, None, None);
            }
            OutputAction::InsertSegments { shape, .. } => {
                insert_segments(g, table, &mut out, &shape.shape, Origin::Insert);
            }
            OutputAction::InsertContext(ctx) => out.push(OutNode {
                kind: NodeKind::Segment,
                char_def: NO_CHAR_DEF,
                lanes: ctx_lanes(g, table, ctx).into(),
                optional: false,
                iterative: false,
                pinned: false,
                origin: Origin::Insert,
                cd_set: ctx_cd_set(g, table, ctx),
                unresolved_variables: Vec::new(),
                generated_full: Vec::new(),
            }),
            // Modify / Input refs are not used by the reference compounding rules.
            _ => {}
        }
    }

    let morphs = attribute_morphs(&out, word, Some(nh), None);
    let member_application = MorphRecord::next_application(&word.morphs);
    let mut w = word.clone();
    w.shape = freeze_out(g, &out);
    w.set_syn_fs(new_syn.clone());
    // The member's features are what its root's stem name answers to: its own (entry plus its affixes) with what the rule states for it. They stay on the member as history, so the final validity check reads them (divergence 142, #939). The gate above already proved they unify.
    if let Some(slot) = usize::try_from(word.non_head_app_index)
        .ok()
        .and_then(|i| w.non_heads_mut().get_mut(i))
    {
        if let Some(member_fs) = unify(
            g.fs_interner.get(rule.non_head_required_syn_fs),
            nh.syn_fs(),
        ) {
            slot.set_syn_fs(member_fs);
            // The final word's record for this member's root carries `member_application`; stamping the consumed member's own root with it lets the validity check tell two members of one allomorph apart.
            if member_application != NO_APPLICATION {
                for r in slot.morphs.iter_mut().filter(|r| r.application == 0) {
                    r.application = member_application;
                }
            }
        }
    }
    w.set_mpr(g.mpr_add_output(
        &g.mpr_add_output(word.mpr(), &sr.out_mpr),
        &rule.output_prod_restrictions_mpr,
    ));
    // A copied head node that was bare stays outside every morph; C# folds non-head nodes into one root morph, so a non-head carries no bare node.
    let bare: Vec<u32> = out
        .iter()
        .enumerate()
        .filter(|(_, node)| match node.origin {
            Origin::Head(old) => word.extras.bare_nodes().contains(&(old as u32)),
            _ => false,
        })
        .map(|(index, _)| index as u32)
        .collect();
    w.extras.clear_shape_marks();
    w.extras.set_shape_marks(Vec::new(), bare);
    w.morphs = morphs;
    w.obligatory.extend_from_slice(&rule.obligatory_features);
    // The consumed non-head stays in `w.non_heads()` as history (matching C#) since `WordKey` needs it to distinguish surface-homophone compounds; `current_non_head` is index-based, not `last()` — do not "simplify" it back, since generation seeds can push several non-heads at once.
    w.flags.is_last_applied_rule_final = None;
    Ok(w)
}

// Compounding — analysis.
