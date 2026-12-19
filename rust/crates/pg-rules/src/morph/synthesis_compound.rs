use super::analysis_syntactic::{
    compound_gate, observed_syn_unifiable, record_syn_gate, synth_syn_fs,
};
use super::lanes::{ctx_cd_set, ctx_lanes};
use super::synthesis_affix::{final_template_prohibits, ordinary_invocation};
use super::synthesis_kernel::{walk as walk_allomorphs, Mode, Outcome, Step, Walk};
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
use crate::trace::{FailureReason, TraceHandle, TraceMode, TraceSink};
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
    if !observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, &nh.syn_fs) {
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
    if !compound_gate(mstats, &rule.head_prod_restrictions_mpr, &word.mpr) {
        record_mrule_none_residual(mstats, word.shape.len() as u64);
        return Vec::new();
    }

    // A compounding rule has no `MorphemeId` and this uncached entry point has no `MRuleId` in scope, so the table is resolved by the rule's own xml id.
    let table = crate::cache::owning_table_for_compounding_rule(g, rule).unwrap_or(TableId(0));
    let mut walk = CompoundWalk::new(g, word, &nh, rule, table, new_syn, mstats, None);
    walk.finish()
}

/// The cache and trace a cached call carries; the uncached call has none.
struct CachedParts<'a> {
    cache: &'a crate::cache::RuleCache,
    trace: &'a dyn TraceSink,
    parent: TraceHandle,
    mrid: MRuleId,
    mode: TraceMode<'a>,
}

/// Both compound callers: the uncached one has no `cached`.
struct CompoundWalk<'a> {
    g: &'a Grammar,
    word: &'a Word,
    nh: &'a Word,
    rule: &'a CompoundingRuleDef,
    table: TableId,
    new_syn: FeatureStruct,
    head_segs: Vec<Segment>,
    head_node_of: Vec<usize>,
    nh_segs: Vec<Segment>,
    nh_node_of: Vec<usize>,
    mstats: Option<MRuleStatsCtx<'a>>,
    cached: Option<CachedParts<'a>>,
    reached: u32,
    /// The last subrule whose member pattern failed, which names the rule's stop when no subrule matches.
    last_pattern_failure: Option<(usize, FailureReason)>,
}

impl<'a> CompoundWalk<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        g: &'a Grammar,
        word: &'a Word,
        nh: &'a Word,
        rule: &'a CompoundingRuleDef,
        table: TableId,
        new_syn: FeatureStruct,
        mstats: Option<MRuleStatsCtx<'a>>,
        cached: Option<CachedParts<'a>>,
    ) -> Self {
        let (head_segs, head_node_of) = segs_of(g, table, &word.shape, true);
        let (nh_segs, nh_node_of) = segs_of(g, table, &nh.shape, true);
        Self {
            g,
            word,
            nh,
            rule,
            table,
            new_syn,
            head_segs,
            head_node_of,
            nh_segs,
            nh_node_of,
            mstats,
            cached,
            reached: 0,
            last_pattern_failure: None,
        }
    }

    fn segs_len(&self) -> u64 {
        (self.head_segs.len() + self.nh_segs.len()) as u64
    }

    fn finish(&mut self) -> Vec<Word> {
        let output = match walk_allomorphs(self, Mode::Compound) {
            Outcome::Stopped | Outcome::Skipped => return Vec::new(),
            Outcome::Ran(output) => output,
        };
        if let (true, Some((i, reason)), Some(c)) = (
            output.is_empty(),
            self.last_pattern_failure,
            self.cached.as_ref(),
        ) {
            if let Some(recorder) = c.mode.recorder() {
                record_compound_pattern(
                    recorder, self.word, self.nh, c.mrid, i, self.table, reason, true,
                );
            }
        }
        record_mrule_invocation_end(
            self.mstats,
            self.reached,
            output.len() as u64,
            self.segs_len(),
        );
        output
    }

    fn subrule(
        &self,
        sr: &CompoundingSubruleDef,
        head: (&Fst, &[String]),
        non_head: (&Fst, &[String]),
    ) -> Result<Word, FailureReason> {
        synth_compound_subrule(
            self.g,
            self.table,
            self.word,
            self.nh,
            self.rule,
            sr,
            (&self.head_segs, &self.head_node_of),
            (&self.nh_segs, &self.nh_node_of),
            &self.new_syn,
            head,
            non_head,
        )
    }

    fn reach(&mut self, i: usize, matched: bool) {
        record_mrule_reach(
            self.mstats,
            i as u32,
            self.segs_len(),
            u64::from(matched),
            &mut self.reached,
        );
    }
}

impl Walk for CompoundWalk<'_> {
    fn len(&self) -> usize {
        self.rule.subrules.len()
    }
    fn observed(&self) -> bool {
        // Never asked: this mode runs with no recorded allomorph, so the exit cannot fire. A mode that gains one must answer for its observers here.
        false
    }
    fn prepare(&mut self) {
        // The member segments are built with the walk: compounding has no recorded-allomorph exit to precede them.
    }
    fn step(&mut self, i: usize, _applied: &[u16]) -> Step {
        let (g, word, rule) = (self.g, self.word, self.rule);
        let sr = &rule.subrules[i];
        let Some(c) = &self.cached else {
            if mpr_gate_reason(
                g,
                &sr.required_mpr,
                &sr.excluded_mpr,
                &word.mpr,
                self.mstats,
            )
            .is_some()
            {
                return Step::Skip;
            }
            // Recompiled per call for the same standalone-fixture reason as `synth_affix`.
            let Ok((head_fst, head_names)) = compile_parts(g, self.table, &sr.head_lhs, "h", true)
            else {
                return Step::Skip;
            };
            let Ok((nh_fst, nh_names)) = compile_parts(g, self.table, &sr.non_head_lhs, "n", true)
            else {
                return Step::Skip;
            };
            let matched = self.subrule(sr, (&head_fst, &head_names), (&nh_fst, &nh_names));
            self.reach(i, matched.is_ok());
            return matched.map_or(Step::Miss, Step::Hit);
        };
        let (mode, trace, parent, mrid, cache) = (c.mode, c.trace, c.parent, c.mrid, c.cache);
        if let Some(reason) = mpr_gate_reason_traced(
            g,
            &sr.required_mpr,
            &sr.excluded_mpr,
            word,
            self.mstats,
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
                    &word.mpr,
                );
            }
            return Step::Skip;
        }
        let src = &cache.compound(mrid).subrules[i];
        let (Some((head_fst, head_names)), Some((nh_fst, nh_names))) =
            (src.synth_head.as_ref(), src.synth_non_head.as_ref())
        else {
            return Step::Skip;
        };
        let sr_time = self.mstats.map(|m| m.time_allomorph(i));
        let matched = self.subrule(sr, (head_fst, head_names), (nh_fst, nh_names));
        drop(sr_time);
        self.reach(i, matched.is_ok());
        match matched {
            Ok(w) => Step::Hit(w),
            Err(reason) => {
                if mode.is_tree() {
                    trace.morphological_rule_not_applied(parent, mrid, i as i32, word, reason);
                } else if let Some(recorder) = mode.recorder() {
                    self.last_pattern_failure = Some((i, reason));
                    if recorder.wants_compound_stops() {
                        record_compound_pattern(
                            recorder, word, self.nh, mrid, i, self.table, reason, false,
                        );
                    }
                }
                Step::Miss
            }
        }
    }
    fn hit(&mut self, i: usize, word: &mut Word, _keep: bool) {
        if let Some(c) = self.cached.as_ref().filter(|c| c.mode.is_tree()) {
            word.trace = Some(
                c.trace
                    .morphological_rule_applied(c.parent, c.mrid, i as i32, word),
            );
        }
    }
    fn breaks_after(&self, _i: usize) -> bool {
        // C# breaks after the first matching subrule.
        true
    }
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
    if !observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, &nh.syn_fs) {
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
                    actual: &nh.syn_fs,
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
                    actual: &word.syn_fs,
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
    if !compound_gate(mstats, &rule.head_prod_restrictions_mpr, &word.mpr) {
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
                &word.mpr,
            );
        } else if let Some(recorder) = mode.recorder() {
            crate::observations::record_or_cut(
                recorder,
                word,
                Decision::CompoundHeadProductivity {
                    rule: mrid,
                    required: &rule.head_prod_restrictions_mpr,
                    actual: &word.mpr,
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

    let table = crate::cache::owning_table_for_mrule(g, mrid).unwrap_or(TableId(0));
    let cached = CachedParts {
        cache,
        trace,
        parent,
        mrid,
        mode,
    };
    CompoundWalk::new(g, word, &nh, rule, table, new_syn, mstats, Some(cached)).finish()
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
pub(super) fn synth_compound_subrule(
    g: &Grammar,
    table: TableId,
    word: &Word,
    nh: &Word,
    rule: &CompoundingRuleDef,
    sr: &CompoundingSubruleDef,
    (head_segs, head_node_of): (&[Segment], &[usize]),
    (nh_segs, nh_node_of): (&[Segment], &[usize]),
    new_syn: &FeatureStruct,
    (head_fst, head_names): (&Fst, &[String]),
    (nh_fst, nh_names): (&Fst, &[String]),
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
    w.syn_fs = new_syn.clone();
    // The member's features are what its root's stem name answers to: its own (entry plus its affixes) with what the rule states for it. They stay on the member as history, so the final validity check reads them (divergence 142, #939). The gate above already proved they unify.
    if let Some(slot) = usize::try_from(word.non_head_app_index)
        .ok()
        .and_then(|i| w.non_heads_mut().get_mut(i))
    {
        if let Some(member_fs) = unify(g.fs_interner.get(rule.non_head_required_syn_fs), &nh.syn_fs)
        {
            slot.syn_fs = member_fs;
            // The final word's record for this member's root carries `member_application`; stamping the consumed member's own root with it lets the validity check tell two members of one allomorph apart.
            if member_application != NO_APPLICATION {
                for r in slot.morphs.iter_mut().filter(|r| r.application == 0) {
                    r.application = member_application;
                }
            }
        }
    }
    w.mpr = g.mpr_add_output(
        &g.mpr_add_output(&word.mpr, &sr.out_mpr),
        &rule.output_prod_restrictions_mpr,
    );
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
