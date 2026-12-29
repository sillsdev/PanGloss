use super::analysis_affix::AnalysisLhs;
use super::lanes::{
    cd_lanes, cd_set_of, ctx_cd_set, ctx_lanes, ctx_pins, feat_width, fit, fit_cow, fit_into,
    full_mask, group_name_into,
};
use crate::bridge::{BridgeError, PatternBridge, StrRepMatcher};
use crate::trace::TraceHandle;
use crate::word::morph_layout::{MorphGroup, MorphLayout};
use crate::word::{MorphRecord, MorphStatus, Word};
use pg_fst::{CompileInput, CompileNode, Direction, Fst, FstResult, Segment};
use pg_grammar_model::chardef::CharDefId;
use pg_grammar_model::model::{Grammar, Pattern, PatternNode, SimpleContext, TableId};
use pg_shape::{CdSet, NodeKind, Shape, ShapeBuilder, NO_CHAR_DEF};
use rustc_hash::FxHashSet as HashSet;

/// Build the FST segment sequence for a shape under the matcher filter, plus a `seg-pos → shape
/// node index` map. Synthesis includes boundaries as optional segments; analysis is `Segment`-only.
///
/// A `Segment`-kind node carrying its own Optional flag must also be passed through as optional,
/// not just boundaries. Phonological analysis marks re-inserted deleted material and unapplied
/// epenthesis Optional precisely so a later morphological analysis LHS can explore both "present"
/// and "skipped"; passing such a node as mandatory silently discards that signal and makes any
/// affix rule sitting above such a phonological rule unable to skip it.
pub(crate) fn segs_of(
    g: &Grammar,
    table: TableId,
    shape: &Shape,
    include_boundaries: bool,
) -> (Vec<Segment>, Vec<usize>) {
    // The `StrRep` identity lane: an `Unrestricted` node or a too-wide table omits it, and absent means all-ones (matches any identity), matching a C# node with no `StrRep`.
    let id_width = crate::bridge::id_lane_width(g, table);
    let id_bits = |i: usize| -> Option<u64> {
        match shape.node_cd_set(i) {
            pg_shape::EffectiveCdSet::Singleton(cd) => Some(1u64 << cd),
            pg_shape::EffectiveCdSet::Members(b) => b.as_u64(),
            pg_shape::EffectiveCdSet::Unrestricted => None,
        }
    };
    // A table too wide for the id lane carries identity in the chunked `StrRep` lanes instead, featured or not, so a literal or class constraint still discriminates segments.
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::identity(g, &g.char_tables[table.0 as usize]));
    // The lane row's final length, so the identity lanes appended below never regrow the vector.
    let row_capacity = match (id_width, wide_strrep) {
        (Some(w), _) => w + 1,
        (None, Some(strrep)) => strrep.lane_count(),
        (None, None) => 0,
    }
    .max(shape.feat_width() as usize);
    let row = |i: usize| -> Vec<u64> {
        let mut lanes = Vec::with_capacity(row_capacity);
        lanes.extend_from_slice(shape.node_lanes(i));
        lanes
    };
    let with_id = |i: usize, mut lanes: Vec<u64>| -> Vec<u64> {
        if let Some(w) = id_width {
            // Only reached on ≤64-def tables, so a `Singleton` shift can never overflow.
            if let Some(bits) = id_bits(i) {
                crate::bridge::push_id_lane(&mut lanes, w, bits);
            }
        } else if let Some(strrep) = wide_strrep {
            match shape.node_cd_set(i) {
                pg_shape::EffectiveCdSet::Singleton(cd) => {
                    strrep.input(&mut lanes, cd, &pg_shape::CdSet::Unrestricted);
                }
                pg_shape::EffectiveCdSet::Members(bits) => strrep.input(
                    &mut lanes,
                    pg_shape::NO_CHAR_DEF,
                    &pg_shape::CdSet::Members(bits.clone()),
                ),
                pg_shape::EffectiveCdSet::Unrestricted => strrep.input(
                    &mut lanes,
                    pg_shape::NO_CHAR_DEF,
                    &pg_shape::CdSet::Unrestricted,
                ),
            }
        }
        lanes
    };
    let mut segs = Vec::with_capacity(shape.len());
    let mut node_of = Vec::with_capacity(shape.len());
    for i in 0..shape.len() {
        match shape.kind(i) {
            NodeKind::Segment => {
                let mut lanes = with_id(i, row(i));
                // A pinned copy's spellings also go in the lane after the identity lane, which only a featured grammar's inserted segment constrains (`pin_lane`).
                if let (Some(w), true, pg_shape::EffectiveCdSet::Members(b)) =
                    (id_width, shape.flags(i).is_pinned(), shape.node_cd_set(i))
                {
                    if let Some(bits) = b.as_u64() {
                        lanes.resize(w + 1, crate::bridge::UNCONSTRAINED);
                        lanes.push(bits);
                    }
                }
                // A star repeats in analysis matching too, so an affix can take any number of copies from one star; the stem keeps the star (`absorb_stars`).
                segs.push(if shape.flags(i).is_optional() {
                    Segment::optional(lanes)
                        .with_iterative(!include_boundaries && shape.flags(i).is_iterative())
                } else {
                    Segment::new(lanes)
                });
                node_of.push(i);
            }
            NodeKind::Boundary if include_boundaries => {
                segs.push(Segment::optional(with_id(i, row(i))));
                node_of.push(i);
            }
            _ => {}
        }
    }
    (segs, node_of)
}

/// Provenance of an output node, used for morph attribution and span remapping.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum Origin {
    /// Copied from the head/input word's interior node `idx` (0-based interior index).
    Head(usize),
    /// Copied from the non-head word's interior node `idx`.
    NonHead(usize),
    /// New affix material (InsertSegments/InsertContext/ModifyFromInput on an affix rule).
    Affix,
    /// Inserted linker material carrying no morpheme (e.g. a compounding "+" boundary).
    Insert,
}

#[derive(Clone, Debug)]
pub(super) struct OutNode<'a> {
    pub(super) kind: NodeKind,
    pub(super) char_def: u32,
    /// Width-`W` lane row: borrowed from the source shape when it already has that width, so a copied node costs no allocation.
    pub(super) lanes: std::borrow::Cow<'a, [u64]>,
    pub(super) optional: bool,
    /// A Kleene star (`NodeFlags::ITERATIVE`): the deleted copies at a place, which a later match may consume any number of times.
    pub(super) iterative: bool,
    /// `NodeFlags::PINNED`, carried with the node.
    pub(super) pinned: bool,
    pub(super) origin: Origin,
    /// Char-def-set identity, consulted only when `char_def == NO_CHAR_DEF`; a real `char_def` leaves this `Unrestricted` and unread.
    pub(super) cd_set: CdSet,
    pub(super) generated_full: Vec<u32>,
    pub(super) unresolved_variables: Vec<u32>,
}

/// The flags a frozen optional node carries: a star keeps `ITERATIVE`.
fn star_flags(n: &OutNode<'_>) -> pg_shape::NodeFlags {
    let star = if n.iterative {
        pg_shape::NodeFlags::ITERATIVE
    } else {
        0
    };
    let pin = if n.pinned {
        pg_shape::NodeFlags::PINNED
    } else {
        0
    };
    pg_shape::NodeFlags(pg_shape::NodeFlags::OPTIONAL | star | pin)
}

/// Freezes interior `OutNode`s into a bracketed `Shape`; optional segments use a delete-then-reinsert workaround since `ShapeBuilder` has no set-flags-in-place.
pub(super) fn freeze_out(g: &Grammar, nodes: &[OutNode<'_>]) -> Shape {
    let w = feat_width(g) as u32;
    let mut b = ShapeBuilder::with_features_capacity(w, nodes.len());
    // One row buffer for every node: a row is copied into the shape, never kept.
    let mut lanes = Vec::with_capacity(w as usize);
    for (i, n) in nodes.iter().enumerate() {
        fit_into(g, &n.lanes, &mut lanes);
        match n.kind {
            // Class insertions carry their real cd_set; a concrete segment's own char_def is already the identity, so `n.cd_set` goes unread there.
            NodeKind::Segment if n.char_def == NO_CHAR_DEF => {
                b.push_segment_with_lanes_and_set(&lanes, n.cd_set.clone())
            }
            NodeKind::Segment => b.push_segment_with_lanes(n.char_def, &lanes),
            NodeKind::Boundary => b.push_boundary_with_lanes(n.char_def, &lanes),
            _ => {}
        }
        b.set_generated_full(i + 1, &n.generated_full);
        b.set_unresolved_variables(i + 1, &n.unresolved_variables);
    }
    let mut shape = b.finish();
    let optional_positions: Vec<usize> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| (n.optional || n.iterative) && n.kind == NodeKind::Segment)
        .map(|(i, _)| i + 1) // +1 for the left anchor
        .collect();
    if !optional_positions.is_empty() {
        let mut m = ShapeBuilder::from_shape(&shape);
        for idx in optional_positions {
            let n = &nodes[idx - 1];
            fit_into(g, &n.lanes, &mut lanes);
            m.delete(idx);
            if n.char_def == NO_CHAR_DEF {
                m.insert_with_set(idx, star_flags(n), &lanes, n.cd_set.clone());
            } else {
                m.insert(idx, NodeKind::Segment, n.char_def, star_flags(n), &lanes);
            }
            m.set_generated_full(idx, &n.generated_full);
            m.set_unresolved_variables(idx, &n.unresolved_variables);
        }
        shape = m.freeze();
    }
    shape
}

// Part-group matching (synthesis + compounding head/non-head).

/// Compile a list of LHS `parts` into one FST whose parts are wrapped in named capture groups
/// (`{prefix}{i}`), returning the FST and the group names in order. `pub(crate)` so
/// `crate::cache::RuleCache::build` can call it once per allomorph/subrule instead of recompiling.
pub(crate) fn compile_parts(
    g: &Grammar,
    table: TableId,
    parts: &[Pattern],
    prefix: &str,
    deterministic: bool,
) -> Result<(Fst, Vec<String>), BridgeError> {
    // Morphological-LHS FSTs carry the `StrRep` identity lane, matching what `segs_of` emits.
    let bridge = PatternBridge::new(g)
        .with_table(table)
        .deterministic(deterministic)
        .id_lane(true)
        // Safe on a featured grammar: the identity lanes follow the feature lanes and a node whose identity is unknown inputs all-ones there, so they only ever remove a wrong match.
        .identity_lanes(crate::bridge::id_lane_width(g, table).is_none());
    let mut nodes = Vec::new();
    let mut names = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let compiled = bridge.compile_pattern(part)?;
        let name = format!("{prefix}{i}");
        nodes.push(CompileNode::Group {
            name: name.clone(),
            children: compiled.input.nodes,
        });
        names.push(name);
    }
    let fst = CompileInput::new(nodes)
        .deterministic(deterministic)
        .compile_with_direction(Direction::LeftToRight);
    Ok((fst, names))
}

/// Per-part captured `(start, end)` seg-position ranges (`None` = not captured / zero segments).
pub(super) fn part_ranges(
    fst: &Fst,
    names: &[String],
    result: &FstResult,
) -> Vec<Option<(usize, usize)>> {
    names
        .iter()
        .map(|name| {
            fst.get_offsets(name, &result.registers)
                .map(|(a, b)| (a as usize, b as usize))
        })
        .collect()
}

// Morph attribution.

#[derive(Clone)]
struct PendingMorphGroup {
    pub(super) record: MorphRecord,
    pub(super) children: Vec<MorphRecord>,
    pub(super) range: (u32, u32),
    pub(super) slot: usize,
    pub(super) claims_singleton: bool,
}

fn add_pending_group(
    groups: &mut Vec<PendingMorphGroup>,
    record: MorphRecord,
    range: (u32, u32),
    children: Vec<MorphRecord>,
    claims_singleton: bool,
) -> usize {
    let id = groups.len();
    groups.push(PendingMorphGroup {
        record,
        children,
        range,
        slot: id,
        claims_singleton,
    });
    id
}

fn morph_runs(positions: &[u32]) -> Vec<(u32, u32)> {
    let mut runs = Vec::new();
    let mut start = 0;
    for index in 0..positions.len() {
        if index + 1 == positions.len() || positions[index + 1] != positions[index] + 1 {
            runs.push((positions[start], (index - start + 1) as u32));
            start = index + 1;
        }
    }
    runs
}

fn copied_group_positions(
    out: &[OutNode<'_>],
    layout: &MorphLayout,
    group_index: usize,
    head_source: bool,
) -> Vec<u32> {
    out.iter()
        .enumerate()
        .filter_map(|(position, node)| {
            let source = match (head_source, node.origin) {
                (true, Origin::Head(source)) | (false, Origin::NonHead(source)) => source,
                _ => return None,
            };
            (layout.node_owners.get(source).copied().flatten() == Some(group_index))
                .then_some(position as u32)
        })
        .collect()
}

fn transfer_children(
    source: &Word,
    group: &MorphGroup,
    host_order: u32,
    occurrence_offset: u16,
    application_offset: u8,
) -> Vec<MorphRecord> {
    source.morphs[group.children.clone()]
        .iter()
        .cloned()
        .map(|mut child| {
            child.order = host_order;
            child.observation_occurrence = child
                .observation_occurrence
                .saturating_add(occurrence_offset);
            child.application = child.application.saturating_add(application_offset);
            child.status = MorphStatus::SubsumedChild;
            child
        })
        .collect()
}

struct SourceMorphs<'a> {
    pub(super) word: &'a Word,
    pub(super) layout: &'a MorphLayout,
    pub(super) head_source: bool,
    pub(super) first_fallback: bool,
    pub(super) transfer_descendants: bool,
    pub(super) remark_zero_width: bool,
    pub(super) occurrence_offset: u16,
    pub(super) application_offset: u8,
}

fn append_source_groups(
    out: &[OutNode<'_>],
    source: SourceMorphs<'_>,
    new_host: Option<usize>,
    pending: &mut Vec<PendingMorphGroup>,
    output_owners: &mut [Option<usize>],
) {
    let mut marked_allomorphs: HashSet<pg_grammar_model::model::AllomorphId> = HashSet::default();
    // C# re-marks only when some head morph kept a node (`existingMorphNodes.Count > 0`).
    let some_group_kept_a_node = source.remark_zero_width
        && (0..source.layout.groups.len()).any(|index| {
            !copied_group_positions(out, source.layout, index, source.head_source).is_empty()
        });
    for (group_index, group) in source.layout.groups.iter().enumerate() {
        marked_allomorphs.extend(
            source.word.morphs[group.children.clone()]
                .iter()
                .map(|child| child.allomorph),
        );
        let input = &source.word.morphs[group.host];
        let mut positions =
            copied_group_positions(out, source.layout, group_index, source.head_source);
        let mut remarked = false;
        // Re-mark displaced morphs over their old range: childless `Real` on heads (Machine #500, PanGloss#1242), plus `Floating`/`SubsumedFirst` and child-bearing hosts on non-heads (#1675).
        let can_remark = if source.head_source {
            input.status == MorphStatus::Real && group.children.is_empty()
        } else {
            matches!(
                input.status,
                MorphStatus::Real | MorphStatus::Floating | MorphStatus::SubsumedFirst
            )
        };
        if positions.is_empty() && some_group_kept_a_node && can_remark {
            let range = source.layout.groups[group_index].range;
            positions = out
                .iter()
                .enumerate()
                .filter_map(|(position, node)| match (source.head_source, node.origin) {
                    (true, Origin::Head(old)) | (false, Origin::NonHead(old))
                        if (range.0..=range.1).contains(&(old as u32)) =>
                    {
                        Some(position as u32)
                    }
                    _ => None,
                })
                .collect();
            remarked = !positions.is_empty();
        }
        let runs = morph_runs(&positions);
        if !runs.is_empty() {
            let mut primary = 0;
            for index in 1..runs.len() {
                if runs[index].1 > runs[primary].1 {
                    primary = index;
                }
            }
            for (run_index, &(start, len)) in runs.iter().enumerate() {
                let mut record = input.clone();
                record.order = start;
                record.observation_occurrence = record
                    .observation_occurrence
                    .saturating_add(source.occurrence_offset);
                record.application = record.application.saturating_add(source.application_offset);
                // Keep a displaced non-Real non-head morph floating so it does not claim node ownership later.
                record.status =
                    if remarked && !source.head_source && input.status != MorphStatus::Real {
                        MorphStatus::Floating
                    } else {
                        MorphStatus::Real
                    };
                let children = if run_index == primary && source.transfer_descendants {
                    transfer_children(
                        source.word,
                        group,
                        start,
                        source.occurrence_offset,
                        source.application_offset,
                    )
                } else {
                    Vec::new()
                };
                let id =
                    add_pending_group(pending, record, (start, start + len - 1), children, false);
                if source.head_source || !remarked {
                    for position in start..start + len {
                        output_owners[position as usize] = Some(id);
                    }
                }
            }
        } else if source.head_source && !marked_allomorphs.contains(&input.allomorph) {
            if let Some(host) = new_host {
                let host_order = pending[host].range.0;
                let mut children = if source.transfer_descendants {
                    transfer_children(
                        source.word,
                        group,
                        host_order,
                        source.occurrence_offset,
                        source.application_offset,
                    )
                } else {
                    Vec::new()
                };
                let mut record = input.clone();
                record.order = host_order;
                record.observation_occurrence = record
                    .observation_occurrence
                    .saturating_add(source.occurrence_offset);
                record.application = record.application.saturating_add(source.application_offset);
                record.status = MorphStatus::SubsumedChild;
                children.push(record);
                pending[host].children.extend(children);
            } else if source.first_fallback && !out.is_empty() {
                let mut record = input.clone();
                record.order = 0;
                record.observation_occurrence = record
                    .observation_occurrence
                    .saturating_add(source.occurrence_offset);
                record.application = record.application.saturating_add(source.application_offset);
                record.status = MorphStatus::SubsumedFirst;
                let id = add_pending_group(pending, record, (0, 0), Vec::new(), true);
                output_owners[0] = Some(id);
            }
        }
        marked_allomorphs.insert(input.allomorph);
    }
}

/// Replays MarkMorph claims and transfers groups, then serializes range/slot order in postorder.
pub(super) fn attribute_morphs(
    out: &[OutNode<'_>],
    head: &Word,
    non_head: Option<&Word>,
    affix: Option<(
        pg_grammar_model::model::AllomorphId,
        pg_grammar_model::model::MorphemeId,
        &[u16],
    )>,
) -> Vec<MorphRecord> {
    let head_layout = MorphLayout::decode(&head.morphs, head.shape.len(), &head.extras);
    let non_head_layout =
        non_head.map(|word| MorphLayout::decode(&word.morphs, word.shape.len(), &word.extras));
    let mut pending = Vec::new();
    let mut output_owners = vec![None; out.len()];

    let next_occurrence = if head.trace.is_some_and(TraceHandle::is_observation) {
        head.morphs
            .iter()
            .map(|record| record.observation_occurrence)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    } else {
        0
    };
    let next_application = MorphRecord::next_application(&head.morphs);
    let affix_positions: Vec<u32> = out
        .iter()
        .enumerate()
        .filter_map(|(position, node)| (node.origin == Origin::Affix).then_some(position as u32))
        .collect();
    let affix_runs = morph_runs(&affix_positions);
    let mut affix_primary = None;
    if let Some((allomorph, morpheme, passed)) = affix {
        let mut primary = 0;
        for index in 1..affix_runs.len() {
            if affix_runs[index].1 > affix_runs[primary].1 {
                primary = index;
            }
        }
        for (run_index, &(start, len)) in affix_runs.iter().enumerate() {
            let id = add_pending_group(
                &mut pending,
                MorphRecord {
                    allomorph,
                    morpheme,
                    order: start,
                    observation_occurrence: next_occurrence,
                    application: next_application,
                    passed_over: Some(passed.into()),
                    status: MorphStatus::Real,
                    runtime_root: None,
                },
                (start, start + len - 1),
                Vec::new(),
                false,
            );
            if run_index == primary {
                affix_primary = Some(id);
            }
            for position in start..start + len {
                output_owners[position as usize] = Some(id);
            }
        }
    }

    append_source_groups(
        out,
        SourceMorphs {
            word: head,
            layout: &head_layout,
            head_source: true,
            first_fallback: affix.is_some() && affix_primary.is_none(),
            transfer_descendants: affix.is_some(),
            remark_zero_width: non_head.is_some(),
            occurrence_offset: 0,
            application_offset: 0,
        },
        affix_primary,
        &mut pending,
        &mut output_owners,
    );
    if let (Some(non_head), Some(layout)) = (non_head, non_head_layout.as_ref()) {
        append_source_groups(
            out,
            SourceMorphs {
                word: non_head,
                layout,
                head_source: false,
                first_fallback: false,
                transfer_descendants: true,
                remark_zero_width: true,
                occurrence_offset: next_occurrence,
                application_offset: next_application,
            },
            None,
            &mut pending,
            &mut output_owners,
        );
    }

    // C# ApplyRhs adds the no-new-morph last-node mark after input morph transfers (#500).
    if let Some((allomorph, morpheme, passed)) = affix {
        if affix_runs.is_empty() && !out.is_empty() {
            let order = (out.len() - 1) as u32;
            let id = add_pending_group(
                &mut pending,
                MorphRecord {
                    allomorph,
                    morpheme,
                    order,
                    observation_occurrence: next_occurrence,
                    application: next_application,
                    passed_over: Some(passed.into()),
                    status: MorphStatus::Floating,
                    runtime_root: None,
                },
                (order, order),
                Vec::new(),
                true,
            );
            output_owners[order as usize] = Some(id);
        }
    }

    for (index, group) in pending.iter_mut().enumerate() {
        if group.claims_singleton {
            group.record.status = if output_owners
                .get(group.range.0 as usize)
                .is_some_and(|owner| *owner == Some(index))
            {
                MorphStatus::SubsumedFirst
            } else {
                MorphStatus::Floating
            };
        }
    }
    pending.sort_by(|left, right| {
        left.range
            .0
            .cmp(&right.range.0)
            .then_with(|| right.range.1.cmp(&left.range.1))
            .then_with(|| left.slot.cmp(&right.slot))
    });

    let mut records = Vec::new();
    for group in pending {
        records.extend(group.children);
        records.push(group.record);
    }
    records
}

// RHS execution (synthesis) — shared by affix and compounding.

/// Resolve a `PartRef` to the matched source (segments + node map + captured range + origin tag).
pub(super) struct PartSource<'a> {
    pub(super) node_of: &'a [usize],
    pub(super) shape: &'a Shape,
    pub(super) range: Option<(usize, usize)>,
    pub(super) head: bool, // true = Origin::Head, false = Origin::NonHead
    /// The source word's `Extras::deleted_gaps`.
    pub(super) deleted_gaps: &'a [u32],
}

/// Copies `src`'s captured nodes into `out`, tagging origin; `force_origin` overrides the default Copy/Modify-based choice, which is how `classify_redup` marks a repeated copy as new rather than existing.
pub(super) fn copy_part(
    g: &Grammar,
    table: TableId,
    out: &mut Vec<OutNode<'_>>,
    src: &PartSource,
    modify: Option<&SimpleContext>,
    force_origin: Option<bool>,
) {
    let Some((s, e)) = src.range else { return };
    let pins = modify.map(|c| ctx_pins(g, table, c)).unwrap_or_default();
    // C# `GetSkippedOptionalNodes`: a run of Optional nodes immediately left of the capture, reaching back to the left anchor, folds into the copy — hence the two-pronged boundary-or-optional predicate.
    let mut positions: Vec<usize> = Vec::with_capacity(e.saturating_sub(s));
    if s < e {
        let first_node = src.node_of[s];
        let skippable =
            |i: usize| src.shape.kind(i) == NodeKind::Boundary || src.shape.flags(i).is_optional();
        // C# CopyFromInput.cs:28-48 and MorphologicalOutputAction.cs:45-58 walk over a deleted node only if it was Optional, so a deleted node left of the capture stops the fold.
        let blocked = src
            .deleted_gaps
            .iter()
            .any(|&gap| (gap as usize) < first_node);
        let mut i = first_node;
        while i > 0 && skippable(i - 1) {
            i -= 1;
        }
        // The walk must stop AT the left anchor for the fold to apply; stopping at any non-optional interior node folds nothing.
        if i == 1 && !blocked {
            positions.extend(1..first_node);
        }
    }
    positions.extend(src.node_of[s..e].iter().copied());
    out.reserve(positions.len());
    for &p in &positions {
        let mut lanes: std::borrow::Cow<'_, [u64]> = fit(g, src.shape.node_lanes(p)).into();
        let kind = src.shape.kind(p);
        let mut char_def = src.shape.char_def(p);
        let mut cd_set = cd_set_of(src.shape, p);
        if kind == NodeKind::Segment {
            for &(f, bits) in &pins {
                lanes.to_mut()[f] = bits; // priority-union: the ctx value wins
            }
            if let Some(ctx) = modify {
                // A modified node must not keep the source's literal char_def, or a modified "p" would still render/match only as "p"; clearing to `NO_CHAR_DEF` plus `ctx_cd_set` cannot under-restrict.
                char_def = NO_CHAR_DEF;
                cd_set = ctx_cd_set(g, table, ctx);
            }
        }
        let interior = p - 1; // anchor at index 0
        let existing_origin = if src.head {
            Origin::Head(interior)
        } else {
            Origin::NonHead(interior)
        };
        let origin = match force_origin {
            Some(true) => existing_origin,
            Some(false) => Origin::Affix,
            None if modify.is_some() => {
                // ModifyFromInput material is "new" (affix) for an affix rule but stays with its source morph for compounding, since compounding callers always pass modify=None.
                Origin::Affix
            }
            None => existing_origin,
        };
        out.push(OutNode {
            kind,
            char_def,
            lanes,
            optional: src.shape.flags(p).is_optional(),
            iterative: src.shape.flags(p).is_iterative(),
            pinned: src.shape.flags(p).is_pinned(),
            origin,
            cd_set,
            unresolved_variables: src
                .shape
                .unresolved_variable_features(p)
                .filter(|f| !pins.iter().any(|(pinned, _)| *pinned == *f as usize))
                .collect(),
            generated_full: src
                .shape
                .generated_full_features(p)
                .filter(|f| !pins.iter().any(|(pinned, _)| *pinned == *f as usize))
                .collect(),
        });
    }
}

/// Appends an `InsertSegments` shape's interior nodes to `out`; these always carry a concrete `char_def`, so `cd_set` stays `Unrestricted` and unread.
pub(super) fn insert_segments(
    g: &Grammar,
    table: TableId,
    out: &mut Vec<OutNode<'_>>,
    seg_shape: &Shape,
    origin: Origin,
) {
    out.reserve(seg_shape.len().saturating_sub(2)); // interior: all but the two anchors
    for (idx, kind, char_def, _flags) in seg_shape.interior() {
        let _ = idx;
        out.push(OutNode {
            kind,
            char_def,
            lanes: cd_lanes(g, table, char_def).into(),
            optional: false,
            iterative: false,
            pinned: false,
            origin,
            cd_set: CdSet::Unrestricted,
            unresolved_variables: Vec::new(),
            generated_full: Vec::new(),
        });
    }
}

// Syntactic-FS gating.

/// Strips boundary char-defs from a pattern (C# `DeepCloneExceptBoundaries`); a quantifier whose children all vanish is dropped too.
pub(super) fn strip_boundaries(g: &Grammar, table: TableId, part: &Pattern) -> Pattern {
    fn is_boundary(g: &Grammar, table: TableId, cd: CharDefId) -> bool {
        let t = &g.char_tables[table.0 as usize];
        (cd.0 as usize) < t.len()
            && t.get(cd).kind() == pg_grammar_model::chardef::CharDefKind::Boundary
    }
    fn strip(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> Vec<PatternNode> {
        let mut out = Vec::new();
        for n in nodes {
            match n {
                PatternNode::CharDef(cd) if is_boundary(g, table, *cd) => {}
                PatternNode::Quantifier { min, max, children } => {
                    let kids = strip(g, table, children);
                    if !kids.is_empty() {
                        out.push(PatternNode::Quantifier {
                            min: *min,
                            max: *max,
                            children: kids,
                        });
                    }
                }
                other => out.push(other.clone()),
            }
        }
        out
    }
    Pattern {
        nodes: strip(g, table, &part.nodes),
    }
}

fn pin_lanes(lanes: &mut [u64], pins: &[(usize, u64)]) {
    for &(f, bits) in pins {
        if f < lanes.len() {
            lanes[f] = bits;
        }
    }
}

/// Applies ctx pins recursively to every `Constraint` node, so the analysis-side `ModifyFromInput` matches the modified surface.
pub(super) fn apply_ctx_to_nodes(nodes: &mut [CompileNode], pins: &[(usize, u64)]) {
    for n in nodes {
        match n {
            CompileNode::Constraint(lanes) => pin_lanes(lanes, pins),
            CompileNode::AnyOf(rows) => {
                for lanes in rows {
                    pin_lanes(lanes, pins);
                }
            }
            CompileNode::Group { children, .. } | CompileNode::UnnamedGroup { children } => {
                apply_ctx_to_nodes(children, pins)
            }
            CompileNode::Quantifier { children, .. } => apply_ctx_to_nodes(children, pins),
            CompileNode::Alternation(alts) => {
                for alt in alts {
                    apply_ctx_to_nodes(alt, pins);
                }
            }
        }
    }
}

/// `GenerateShape`: re-emits captured original LHS parts as output nodes, dropping inserted material; modify parts get their changed features underspecified.
#[allow(clippy::too_many_arguments)]
pub(super) fn generate_shape<'a, N: AsRef<str>>(
    g: &Grammar,
    table: TableId,
    lhs_parts: &[(N, &Pattern)],
    lhs: &AnalysisLhs,
    fst: &Fst,
    result: &FstResult,
    segs: &[Segment],
    node_of: &[usize],
    shape: &'a Shape,
) -> Vec<OutNode<'a>> {
    let mut out = Vec::new();
    let mut group = String::new();
    let claimed = claimed_nodes(lhs, fst, result, node_of.len());
    let mixed = mixed_stars(shape, node_of);
    // A part that read a star again is that star, unless different segments were restored: then an empty reread stays empty, while a span that only holds skipped unmatchable stars or cannot match `group` without the matching star before it recovers that star.
    let read = |group: &str| {
        if !mixed {
            return lhs.read_span(fst, group, result);
        }
        let span = fst.get_offsets(group, &result.registers);
        if let Some((s, e)) = span {
            let (su, eu) = (s.max(0) as usize, e.max(0) as usize);
            if su > 0
                && su < eu
                && eu <= node_of.len()
                && lhs.consuming.contains(group)
                && is_star(shape, node_of[su - 1])
                && lhs.group_meets(group, &segs[su - 1].lanes)
            {
                if node_of[su..eu].iter().enumerate().all(|(k, &p)| {
                    is_star(shape, p) && !lhs.group_meets(group, &segs[su + k].lanes)
                }) {
                    return Some((s - 1, s));
                }
                if !lhs.group_matches_span(group, &segs[su..eu], false)
                    && lhs.group_matches_span(group, &segs[su - 1..eu], true)
                {
                    return Some((s - 1, e));
                }
            }
        }
        span
    };
    for (name, part) in lhs_parts {
        let name = name.as_ref();
        if lhs
            .merged
            .values()
            .any(|r| r.parts[1..].iter().any(|p| p == name))
        {
            continue; // emitted with the first part of its run
        }
        if let Some(run) = lhs.merged.get(name) {
            let span = read(&run.group).or_else(|| {
                let parts = run
                    .parts
                    .iter()
                    .filter_map(|n| lhs_parts.iter().find(|(m, _)| m.as_ref() == n.as_str()))
                    .map(|(_, part)| *part);
                untruncate_or_reread(g, table, &mut out, parts, || {
                    lhs.read_span(fst, &run.group, result)
                })
            });
            if let Some((s, e)) = span {
                let (s, e) = absorb_stars(shape, node_of, &claimed, s, e);
                for &p in &node_of[s as usize..e as usize] {
                    if star_already_out(&out, shape, p) {
                        continue;
                    }
                    out.push(OutNode {
                        kind: shape.kind(p),
                        char_def: shape.char_def(p),
                        lanes: fit_cow(g, shape.node_lanes(p)),
                        optional: shape.flags(p).is_optional(),
                        iterative: shape.flags(p).is_iterative(),
                        pinned: shape.flags(p).is_pinned(),
                        origin: Origin::Head(p - 1),
                        cd_set: cd_set_of(shape, p),
                        unresolved_variables: shape.unresolved_variable_features(p).collect(),
                        generated_full: shape.generated_full_features(p).collect(),
                    });
                }
            }
            continue;
        }
        let Some(&count) = lhs.captured.get(name) else {
            // Not captured: untruncate the part, materializing its segment constraints as optional beyond a quantifier's min.
            untruncate(g, table, &mut out, part);
            continue;
        };
        // ModifyFromInput: the underspecify set = the features the ctx pinned.
        let modify_pins: Option<Vec<usize>> = lhs.modify.get(name).map(|(_, ctx)| {
            ctx_pins(g, table, ctx)
                .into_iter()
                .map(|(f, _)| f)
                .collect()
        });
        let span = (0..count)
            .find_map(|idx| read(group_name_into(&mut group, name, idx)))
            .or_else(|| {
                untruncate_or_reread(g, table, &mut out, std::iter::once(*part), || {
                    (0..count).find_map(|idx| {
                        lhs.read_span(fst, group_name_into(&mut group, name, idx), result)
                    })
                })
            });
        if let Some((s, e)) = span {
            let (s, e) = absorb_stars(shape, node_of, &claimed, s, e);
            for &p in &node_of[s as usize..e as usize] {
                // A modified part emits its own copy of a star a copied part kept, since the underlying copies there may be either.
                if modify_pins.is_none() && star_already_out(&out, shape, p) {
                    continue;
                }
                let mut lanes = fit_cow(g, shape.node_lanes(p));
                let mut char_def = shape.char_def(p);
                if shape.kind(p) == NodeKind::Segment {
                    if let Some(feats) = &modify_pins {
                        for &f in feats {
                            lanes.to_mut()[f] = full_mask(g, f); // underspecify (undo the change)
                        }
                        // The analysis-side counterpart of `copy_part`'s modify handling: clearing char_def makes lookup fall back to lane unification, since a pre-modification lexical root can't be found while this node still claims to be the post-modification one. Divergence 128 (partial-feature grammars): in a featureless grammar this recovers every root the lanes admit, where hc.dll keeps the node's own StrRep united with the class's.
                        char_def = NO_CHAR_DEF;
                    }
                }
                out.push(OutNode {
                    kind: shape.kind(p),
                    char_def,
                    lanes,
                    optional: shape.flags(p).is_optional(),
                    iterative: shape.flags(p).is_iterative(),
                    pinned: shape.flags(p).is_pinned(),
                    origin: Origin::Head(p - 1),
                    cd_set: cd_set_of(shape, p),
                    unresolved_variables: shape
                        .unresolved_variable_features(p)
                        .filter(|f| {
                            !modify_pins
                                .as_ref()
                                .is_some_and(|pins| pins.contains(&(*f as usize)))
                        })
                        .collect(),
                    generated_full: shape
                        .generated_full_features(p)
                        .filter(|f| {
                            !modify_pins
                                .as_ref()
                                .is_some_and(|pins| pins.contains(&(*f as usize)))
                        })
                        .collect(),
                });
            }
        }
    }
    out
}

/// Whether the shape holds deletion stars that spell different segments, as two deletion rules leave them.
pub(super) fn mixed_stars(shape: &Shape, node_of: &[usize]) -> bool {
    let mut stars = node_of.iter().filter(|&&p| is_star(shape, p));
    let Some(&first) = stars.next() else {
        return false;
    };
    stars.any(|&p| {
        shape.char_def(p) != shape.char_def(first) || shape.node_lanes(p) != shape.node_lanes(first)
    })
}

/// For parts with no captured span: untruncates them. Only when that adds no node, returns the deletion star they read again at the end of the input (`read_span`), so the star is copied instead.
fn untruncate_or_reread<'p>(
    g: &Grammar,
    table: TableId,
    out: &mut Vec<OutNode<'_>>,
    parts: impl Iterator<Item = &'p Pattern>,
    reread: impl FnOnce() -> Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    let before = out.len();
    for part in parts {
        untruncate(g, table, out, part);
    }
    if out.len() == before {
        reread()
    } else {
        None
    }
}

/// A restored deletion that any number of copies may stand for.
pub(super) fn is_star(shape: &Shape, node: usize) -> bool {
    shape.flags(node).is_iterative() && shape.flags(node).is_optional()
}

/// A copied part keeps every deletion star next to its span: a star minus the copies an affix or a neighbouring part took is still a star, so the stem may hold copies too (generation truth: any split of the copies between the morphemes that meet there). A star a reduplicant's second copy read (`claimed_nodes`) is that copy's, and taking it too would give back the input shape.
pub(super) fn absorb_stars(
    shape: &Shape,
    node_of: &[usize],
    claimed: &[bool],
    mut s: i32,
    mut e: i32,
) -> (i32, i32) {
    let star = |i: usize| !claimed.get(i).copied().unwrap_or(false) && is_star(shape, node_of[i]);
    while s > 0 && star(s as usize - 1) {
        s -= 1;
    }
    while (e as usize) < node_of.len() && star(e as usize) {
        e += 1;
    }
    (s, e)
}

/// The segment positions a copy part's later occurrence (a reduplicant's second copy) matched: `generate_shape` emits only the first, so a star such an occurrence read is accounted for and no other part may take it too.
pub(super) fn claimed_nodes(
    lhs: &AnalysisLhs,
    fst: &Fst,
    result: &FstResult,
    len: usize,
) -> Vec<bool> {
    if lhs.captured.values().all(|&count| count < 2) {
        return Vec::new();
    }
    let mut claimed = vec![false; len];
    let mut group = String::new();
    for (name, &count) in &lhs.captured {
        let mut emitted = false;
        for idx in 0..count {
            let Some((s, e)) =
                fst.get_offsets(group_name_into(&mut group, name, idx), &result.registers)
            else {
                continue;
            };
            if emitted {
                for c in &mut claimed[s.max(0) as usize..(e.max(0) as usize).min(len)] {
                    *c = true;
                }
            }
            emitted = true;
        }
    }
    claimed
}

/// Whether the star at shape node `p` is already in the output (parts that meet at a run of stars each absorb the whole run, and the run goes out once), or `out` already ends with the same Kleene star (collapsing `n* n*` to `n*` so fallback captures cannot inflate length and evict a valid shape in `push_remove_duplicates`).
fn star_already_out(out: &[OutNode<'_>], shape: &Shape, p: usize) -> bool {
    // A modified part's copy (its spelling cleared) does not stand for the star's unmodified copies.
    if !is_star(shape, p) {
        return false;
    }
    if out.iter().any(|n| {
        n.iterative
            && n.char_def == shape.char_def(p)
            && matches!(n.origin, Origin::Head(q) if q + 1 == p)
    }) {
        return true;
    }
    let Some(last) = out.last() else {
        return false;
    };
    let char_def = shape.char_def(p);
    shape.kind(p) == NodeKind::Segment
        && last.kind == NodeKind::Segment
        && last.iterative
        && last.optional
        && last.pinned == shape.flags(p).is_pinned()
        && last.char_def == char_def
        && last.lanes.as_ref() == shape.node_lanes(p)
        && (char_def != NO_CHAR_DEF || last.cd_set == cd_set_of(shape, p))
        && last
            .unresolved_variables
            .iter()
            .copied()
            .eq(shape.unresolved_variable_features(p))
        && last
            .generated_full
            .iter()
            .copied()
            .eq(shape.generated_full_features(p))
}

/// Materializes a part's constraints as output nodes (C# `Untruncate`); an **unbounded** quantifier emits NOTHING (infinity is encoded as -1), never a fabricated `max(min, 1)` phantom wildcard.
fn untruncate(g: &Grammar, table: TableId, out: &mut Vec<OutNode<'_>>, part: &Pattern) {
    fn emit(
        g: &Grammar,
        table: TableId,
        out: &mut Vec<OutNode<'_>>,
        nodes: &[PatternNode],
        optional: bool,
    ) {
        for n in nodes {
            if !pg_fst::work::consume() {
                return;
            }
            match n {
                PatternNode::Context(sc) => out.push(OutNode {
                    kind: NodeKind::Segment,
                    char_def: NO_CHAR_DEF,
                    lanes: ctx_lanes(g, table, sc).into(),
                    optional,
                    iterative: false,
                    pinned: false,
                    origin: Origin::Affix,
                    cd_set: ctx_cd_set(g, table, sc),
                    unresolved_variables: Vec::new(),
                    generated_full: Vec::new(),
                }),
                PatternNode::CharDef(cd) => {
                    let t = &g.char_tables[table.0 as usize];
                    if (cd.0 as usize) < t.len()
                        && t.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
                    {
                        out.push(OutNode {
                            kind: NodeKind::Segment,
                            char_def: cd.0,
                            lanes: cd_lanes(g, table, cd.0).into(),
                            optional,
                            iterative: false,
                            pinned: false,
                            origin: Origin::Affix,
                            cd_set: CdSet::Unrestricted,
                            unresolved_variables: Vec::new(),
                            generated_full: Vec::new(),
                        });
                    }
                }
                PatternNode::Quantifier { min, max, children } => {
                    // An unbounded quantifier emits nothing — see this function's doc.
                    if let Some(max) = max {
                        for r in 0..*max {
                            if !pg_fst::work::consume() {
                                return;
                            }
                            emit(g, table, out, children, optional || r >= *min);
                        }
                    }
                }
                PatternNode::Segments { .. } | PatternNode::Anchor(_) => {}
            }
        }
    }
    emit(g, table, out, &part.nodes, false);
}
