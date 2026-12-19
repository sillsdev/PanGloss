use super::lanes::{ctx_cd_set, ctx_lanes};
use super::transfer::{
    attribute_morphs, copy_part, freeze_out, insert_segments, part_ranges, Origin, OutNode,
    PartSource,
};
use crate::word::{MorphStatus, Word};
use pg_featstruct::FeatureStruct;
use pg_fst::{Fst, FstResult, Segment, Transduce};
use pg_grammar_model::model::{
    AffixAllomorphDef, Grammar, MorphemeId, OutputAction, PartRef, ReduplicationHint, TableId,
};
use pg_shape::{NodeKind, NO_CHAR_DEF};
use rustc_hash::FxHashMap as HashMap;

/// The `PartRef::Input` index an RHS action references (copy/modify only); equivalent to C#'s grouping by part name since `Input(i)` corresponds to `lhs[i].Name`.
fn redup_part_ref(action: &OutputAction) -> Option<u16> {
    match action {
        OutputAction::Copy(PartRef::Input(i)) | OutputAction::Modify(PartRef::Input(i), _) => {
            Some(*i)
        }
        _ => None,
    }
}

/// RHS indices of each `Input` part copied or modified two or more times.
pub(super) fn repeated_part_action_groups(rhs: &[OutputAction]) -> HashMap<u16, Vec<usize>> {
    let mut groups: HashMap<u16, Vec<usize>> = HashMap::default();
    for (i, action) in rhs.iter().enumerate() {
        if let Some(part) = redup_part_ref(action) {
            groups.entry(part).or_default().push(i);
        }
    }
    groups.retain(|_, actions| actions.len() > 1);
    groups
}

pub(super) fn has_repeated_part_action_group(rhs: &[OutputAction]) -> bool {
    rhs.iter().enumerate().any(|(i, action)| {
        let Some(part) = redup_part_ref(action) else {
            return false;
        };
        rhs[..i]
            .iter()
            .any(|previous| redup_part_ref(previous) == Some(part))
    })
}

/// Whether an `Implicit` reduplication gives the engine no way to tell which copy is the base: no single whole-input echo run.
fn redup_copy_is_ambiguous(lhs_len: u16, rhs: &[OutputAction], hint: ReduplicationHint) -> bool {
    if hint != ReduplicationHint::Implicit || !has_repeated_part_action_group(rhs) {
        return false;
    }
    let width = lhs_len as usize;
    let echoes = rhs
        .windows(width.max(1))
        .filter(|window| {
            window
                .iter()
                .enumerate()
                .all(|(part, action)| redup_part_ref(action) == Some(part as u16))
        })
        .count();
    echoes != 1
}

/// For every RHS index inside a reduplication group (an `Input` part referenced 2+ times), reports whether that occurrence is the existing echo or new affix material; indices outside any group are absent, keeping default attribution.
pub(super) fn classify_redup(
    lhs_len: u16,
    rhs: &[OutputAction],
    hint: ReduplicationHint,
) -> HashMap<usize, bool> {
    let groups = repeated_part_action_groups(rhs);
    let mut redup_parts: Vec<&Vec<usize>> = groups.values().collect();
    if redup_parts.is_empty() {
        return HashMap::default();
    }
    // Deterministic order below only for readability; each group is classified independently, so order cannot change the result.
    redup_parts.sort_by_key(|v| v[0]);

    // `start`: the RHS index where a `lhs_len`-long run echoes every LHS part once in order (the non-reduplicating whole-input repeat); widened to `i64` so C#'s subtractions cannot underflow.
    let mut start: Option<i64> = None;
    match hint {
        ReduplicationHint::Prefix => {
            let mut prefix_part_index: i64 = lhs_len as i64 - 1;
            for i in (0..rhs.len()).rev() {
                let pr = redup_part_ref(&rhs[i]).map(i64::from);
                if pr == Some(prefix_part_index) || pr == Some(lhs_len as i64 - 1) {
                    if pr == Some(0) {
                        start = Some(i as i64);
                        break;
                    }
                    if pr != Some(prefix_part_index) {
                        prefix_part_index = lhs_len as i64 - 1;
                    }
                    prefix_part_index -= 1;
                } else {
                    prefix_part_index = lhs_len as i64 - 1;
                }
            }
        }
        ReduplicationHint::Suffix | ReduplicationHint::Implicit => {
            // Suffix and Implicit share one branch in C# too.
            let mut suffix_part_index: i64 = 0;
            for (i, action) in rhs.iter().enumerate() {
                let pr = redup_part_ref(action).map(i64::from);
                if pr == Some(suffix_part_index) || pr == Some(0) {
                    if pr == Some(lhs_len as i64 - 1) {
                        start = Some(i as i64 - (lhs_len as i64 - 1));
                        break;
                    }
                    if pr != Some(suffix_part_index) {
                        suffix_part_index = 0;
                    }
                    suffix_part_index += 1;
                } else {
                    suffix_part_index = 0;
                }
            }
        }
    }

    // Classify each occurrence of each redup group.
    let mut existing: HashMap<usize, bool> = HashMap::default();
    for part_actions in &redup_parts {
        for (j, &rhs_idx) in part_actions.iter().enumerate() {
            let is_existing = match start {
                None => {
                    j == if hint == ReduplicationHint::Prefix {
                        part_actions.len() - 1
                    } else {
                        0
                    }
                }
                Some(s) => {
                    let idx = rhs_idx as i64;
                    idx >= s && idx < s + lhs_len as i64
                }
            };
            existing.insert(rhs_idx, is_existing);
        }
    }
    existing
}

/// The part of one affix-type synthesis step that is the same for every allomorph of a rule and every caller: the word, its segments and the rule's constants. The realizational caller passes `obligatory: &[]`, `partial: None` (leave flags as cloned, not "non-partial"), `apply_out_mpr: false`.
pub(super) struct AllomorphSite<'a> {
    pub g: &'a Grammar,
    pub table: TableId,
    pub word: &'a Word,
    pub morpheme: MorphemeId,
    pub obligatory: &'a [pg_featstruct::FeatId],
    pub partial: Option<bool>,
    pub apply_out_mpr: bool,
    pub segs: &'a [Segment],
    pub node_of: &'a [usize],
    pub new_syn: &'a FeatureStruct,
}

/// The LHS half: the first anchored match of the allomorph's pattern, which reads only the FST and the word's segments (no lane field).
pub(super) fn match_allomorph(fst: &Fst, segs: &[Segment]) -> Option<FstResult> {
    Transduce::new(fst, segs).anchored(true, true).first_match()
}

impl AllomorphSite<'_> {
    /// Match, then build: one allomorph's whole synthesis.
    pub(super) fn synth(
        &self,
        allo: &AffixAllomorphDef,
        fst: &Fst,
        names: &[String],
        passed: &[u16],
    ) -> Option<Word> {
        let result = match_allomorph(fst, self.segs)?;
        Some(self.build(allo, fst, names, &result, passed))
    }

    /// The RHS half: the output word for a match, which reads the word, the allomorph and the allomorphs already applied.
    pub(super) fn build(
        &self,
        allo: &AffixAllomorphDef,
        fst: &Fst,
        names: &[String],
        result: &FstResult,
        passed: &[u16],
    ) -> Word {
        let Self {
            g,
            table,
            word,
            morpheme,
            obligatory,
            partial,
            apply_out_mpr,
            segs: _,
            node_of,
            new_syn,
        } = *self;
        let ranges = part_ranges(fst, names, result);

        // Empty unless the RHS actually repeats an `Input` part, so a non-reduplicating allomorph pays only for an empty map.
        let redup = classify_redup(allo.lhs.len() as u16, &allo.rhs, allo.redup_hint);

        let mut out: Vec<OutNode<'_>> = Vec::new();
        for (rhs_idx, action) in allo.rhs.iter().enumerate() {
            match action {
                OutputAction::Copy(PartRef::Input(i)) => {
                    let src = PartSource {
                        node_of,
                        shape: &word.shape,
                        range: ranges[*i as usize],
                        head: true,
                        deleted_gaps: word.extras.deleted_gaps(),
                    };
                    copy_part(g, table, &mut out, &src, None, redup.get(&rhs_idx).copied());
                }
                OutputAction::Modify(PartRef::Input(i), ctx) => {
                    let src = PartSource {
                        node_of,
                        shape: &word.shape,
                        range: ranges[*i as usize],
                        head: true,
                        deleted_gaps: word.extras.deleted_gaps(),
                    };
                    copy_part(
                        g,
                        table,
                        &mut out,
                        &src,
                        Some(ctx),
                        redup.get(&rhs_idx).copied(),
                    );
                }
                OutputAction::InsertSegments { shape, .. } => {
                    insert_segments(g, table, &mut out, &shape.shape, Origin::Affix);
                }
                OutputAction::InsertContext(ctx) => {
                    out.push(OutNode {
                        kind: NodeKind::Segment,
                        char_def: NO_CHAR_DEF,
                        lanes: ctx_lanes(g, table, ctx).into(),
                        optional: false,
                        iterative: false,
                        pinned: false,
                        origin: Origin::Affix,
                        cd_set: ctx_cd_set(g, table, ctx),
                        unresolved_variables: Vec::new(),
                        generated_full: Vec::new(),
                    });
                }
                // Cross-list part refs never appear on an affix rule (loader invariant).
                OutputAction::Copy(_) | OutputAction::Modify(_, _) => {}
            }
        }

        let morphs = attribute_morphs(&out, word, None, Some((allo.id, morpheme, passed)));
        let mut w = word.clone();
        w.shape = freeze_out(g, &out);
        w.syn_fs = new_syn.clone();
        if apply_out_mpr {
            w.mpr = g.mpr_add_output(&word.mpr, &allo.out_mpr);
        }
        // A copied node that was bare stays outside every morph, as C# keeps its annotation off every morph's range.
        let bare: Vec<u32> = out
            .iter()
            .enumerate()
            .filter(|(_, node)| {
                matches!(node.origin, Origin::Head(old) if word.extras.bare_nodes().contains(&(old as u32)))
            })
            .map(|(index, _)| index as u32)
            .collect();
        w.extras.clear_shape_marks();
        w.extras.set_shape_marks(Vec::new(), bare);
        if w.track_spans() {
            let origins: Vec<Option<u32>> = out
                .iter()
                .map(|node| match node.origin {
                    Origin::Head(old) => Some(old as u32),
                    _ => None,
                })
                .collect();
            w.extras.span_marks_mut().follow(&origins);
            if redup_copy_is_ambiguous(allo.lhs.len() as u16, &allo.rhs, allo.redup_hint) {
                let latest = morphs
                    .iter()
                    .filter(|r| r.allomorph == allo.id)
                    .map(|r| r.observation_occurrence)
                    .max();
                if let Some(occurrence) = latest {
                    let marks = w.extras.span_marks_mut();
                    if !marks.ambiguous_copy.contains(&(allo.id, occurrence)) {
                        marks.ambiguous_copy.push((allo.id, occurrence));
                    }
                }
            }
            // A singleton claim is a position, not a span, so the morph is remembered by identity.
            for record in morphs
                .iter()
                .filter(|r| r.status == MorphStatus::SubsumedFirst)
            {
                let key = (record.allomorph, record.observation_occurrence);
                let marks = w.extras.span_marks_mut();
                if !marks.positional.contains(&key) {
                    marks.positional.push(key);
                }
            }
        }
        w.morphs = morphs;
        w.obligatory.extend_from_slice(obligatory);
        if let Some(is_partial_rule) = partial {
            if !is_partial_rule {
                w.flags.is_last_applied_rule_final = None;
            } else {
                w.flags.set_is_partial(true);
            }
        }
        w
    }
}

// Affix process — analysis.

#[cfg(test)]
mod copy_prune_tests {
    use super::has_repeated_part_action_group;
    use pg_grammar_model::model::{OutputAction, PartRef, SimpleContext};

    #[test]
    fn repeated_part_scan_only_finds_duplicate_input_references() {
        assert!(!has_repeated_part_action_group(&[]));
        assert!(!has_repeated_part_action_group(&[
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::Copy(PartRef::Input(1)),
            OutputAction::Copy(PartRef::Head(0)),
            OutputAction::Copy(PartRef::Head(0)),
        ]));
        assert!(has_repeated_part_action_group(&[
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::Copy(PartRef::Input(0)),
        ]));
        let context = SimpleContext {
            nat_class: pg_grammar_model::model::NatClassId(0),
            vars: Vec::new(),
        };
        assert!(has_repeated_part_action_group(&[
            OutputAction::Copy(PartRef::Input(0)),
            OutputAction::Modify(PartRef::Input(0), context),
        ]));
    }
}
