//! Shape-based look-ahead deciding whether analysis can still unapply a synthesis-partial rule in a stratum or any synthesis-earlier stratum.

use pg_featstruct::flat_unifiable;
use pg_fst::Segment;
use pg_grammar_model::chardef::CharDefKind;
use pg_grammar_model::model::{
    Grammar, MRuleId, MorphRuleDef, OutputAction, PartRef, Pattern, PatternNode, StratumId, TableId,
};
use pg_shape::{CdSet, EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};
use rustc_hash::FxHashSet;

use crate::bridge::{id_lane_width, push_id_lane, StrRepMatcher};
use crate::cache::owning_table_for_morpheme;
use crate::grammar_facts::min_segments;
use crate::morph::lanes::{cd_lanes, ctx_cd_set, ctx_lanes, to_fst};
use crate::morph::transfer::segs_of;

/// Per-stratum look-ahead table for synthesis-partial rules, built once from a grammar.
#[derive(Default)]
pub struct PartialRuleLookAhead {
    strata: Vec<StratumLookAhead>,
}

enum StratumLookAhead {
    /// Neither this stratum nor any synthesis-earlier stratum has a synthesis-partial rule.
    NonePossible,
    /// This stratum has synthesis-partial rule(s), no synthesis-earlier stratum does, and all rules are bounded.
    Material(StratumMaterial),
    /// A synthesis-earlier stratum has a synthesis-partial rule, or a rule/allomorph cannot be bounded.
    AlwaysPossible,
}

struct StratumMaterial {
    table: TableId,
    contiguous: bool,
    allomorphs: Vec<PartialAllomorph>,
}

struct PartialAllomorph {
    runs: Vec<Vec<Vec<u64>>>,
    rebuildable: Vec<Vec<bool>>,
}

struct TransformRef<'a> {
    table: TableId,
    parts: &'a [Pattern],
    rhs: &'a [OutputAction],
    is_compound: bool,
}

impl PartialRuleLookAhead {
    /// Build look-ahead state for every stratum in synthesis order.
    pub fn build(g: &Grammar) -> Self {
        let mut strata = Vec::with_capacity(g.strata.len());
        let mut partial_in_earlier = false;
        for (si, sd) in g.strata.iter().enumerate() {
            let sid = StratumId(si as u8);
            let rules = stratum_rules(g, sid);
            let partials: Vec<MRuleId> = rules
                .iter()
                .copied()
                .filter(|&id| is_synthesis_partial(g, id))
                .collect();
            let entry = if !partial_in_earlier && !partials.is_empty() {
                match inspect_stratum(g, sd.table, &rules, &partials) {
                    Some(mat) => StratumLookAhead::Material(mat),
                    None => StratumLookAhead::AlwaysPossible,
                }
            } else if !partial_in_earlier {
                StratumLookAhead::NonePossible
            } else {
                StratumLookAhead::AlwaysPossible
            };
            partial_in_earlier |= !partials.is_empty();
            strata.push(entry);
        }
        PartialRuleLookAhead { strata }
    }

    /// True if any stratum can use this look-ahead to rule out a partial rule from shape or stratum alone.
    pub fn is_active(&self) -> bool {
        self.strata
            .iter()
            .any(|s| !matches!(s, StratumLookAhead::AlwaysPossible))
    }

    /// False when neither this stratum nor any synthesis-earlier stratum can unapply a synthesis-partial rule to `shape` or anything analysis derives from it within this stratum.
    pub fn may_unapply(&self, g: &Grammar, stratum: StratumId, shape: &Shape) -> bool {
        match self.strata.get(stratum.0 as usize) {
            Some(StratumLookAhead::NonePossible) => false,
            Some(StratumLookAhead::AlwaysPossible) | None => true,
            Some(StratumLookAhead::Material(mat)) => mat.may_unapply(g, shape),
        }
    }
}

impl StratumMaterial {
    fn may_unapply(&self, g: &Grammar, shape: &Shape) -> bool {
        // Non-segment interior nodes (boundaries/anchors) leave the look-ahead conservative.
        if has_non_segment_interior(shape) {
            return true;
        }
        let (segs, _) = segs_of(g, self.table, shape, false);
        for allo in &self.allomorphs {
            if allo_possible(self.contiguous, allo, &segs) {
                return true;
            }
        }
        false
    }
}

fn has_non_segment_interior(shape: &Shape) -> bool {
    shape
        .interior()
        .any(|(_, kind, _, _)| kind != NodeKind::Segment)
}

/// True for affix-process rules that synthesis marks `word.is_partial = true` on (slot rules included in this port, clitics excluded).
fn is_synthesis_partial(g: &Grammar, id: MRuleId) -> bool {
    matches!(
        &g.mrules[id.0 as usize],
        MorphRuleDef::AffixProcess(def) if def.is_partial() && !g.affix_rule_is_clitic(def)
    )
}

fn stratum_rules(g: &Grammar, sid: StratumId) -> Vec<MRuleId> {
    let sd = &g.strata[sid.0 as usize];
    let mut seen = FxHashSet::default();
    let mut out = Vec::new();
    for &id in sd.mrules.iter().chain(sd.templates.iter().flat_map(|tid| {
        g.templates[tid.0 as usize]
            .slots
            .iter()
            .flat_map(|slot| slot.rules.iter())
    })) {
        if seen.insert(id) {
            out.push(id);
        }
    }
    out
}

fn inspect_stratum(
    g: &Grammar,
    sd_table: TableId,
    rules: &[MRuleId],
    partials: &[MRuleId],
) -> Option<StratumMaterial> {
    let mut rebuilt = Vec::new();
    let mut rebuilt_any = false;
    let mut not_contiguous = 0usize;
    for &id in rules {
        let transforms = rule_transforms(g, sd_table, id)?;
        for t in transforms {
            let contiguous = inspect_transform(g, sd_table, &t, &mut rebuilt, &mut rebuilt_any)?;
            if !contiguous {
                not_contiguous += 1;
            }
        }
    }

    let mut allomorphs = Vec::new();
    let mut any_rebuildable = false;
    for &id in partials {
        let MorphRuleDef::AffixProcess(def) = &g.mrules[id.0 as usize] else {
            continue;
        };
        for allo in &def.allomorphs {
            let runs = collect_inserted_runs(g, sd_table, &allo.rhs)?;
            // An allomorph that inserts no segment can be unapplied to any shape.
            if runs.is_empty() {
                return None;
            }
            let rebuildable: Vec<Vec<bool>> = runs
                .iter()
                .map(|run| {
                    run.iter()
                        .map(|seg| {
                            let is_rebuilt =
                                rebuilt_any || rebuilt.iter().any(|c| flat_unifiable(c, seg));
                            any_rebuildable |= is_rebuilt;
                            is_rebuilt
                        })
                        .collect()
                })
                .collect();
            allomorphs.push(PartialAllomorph { runs, rebuildable });
        }
    }
    if allomorphs.is_empty() {
        return None;
    }
    Some(StratumMaterial {
        table: sd_table,
        contiguous: not_contiguous == 0 && !any_rebuildable,
        allomorphs,
    })
}

fn rule_transforms<'a>(
    g: &'a Grammar,
    sd_table: TableId,
    id: MRuleId,
) -> Option<Vec<TransformRef<'a>>> {
    match &g.mrules[id.0 as usize] {
        MorphRuleDef::AffixProcess(def) => {
            let table = owning_table_for_morpheme(g, def.morpheme)?;
            if table != sd_table {
                return None;
            }
            Some(
                def.allomorphs
                    .iter()
                    .map(|a| TransformRef {
                        table,
                        parts: &a.lhs,
                        rhs: &a.rhs,
                        is_compound: false,
                    })
                    .collect(),
            )
        }
        MorphRuleDef::Realizational(def) => {
            let table = owning_table_for_morpheme(g, def.morpheme)?;
            if table != sd_table {
                return None;
            }
            Some(
                def.allomorphs
                    .iter()
                    .map(|a| TransformRef {
                        table,
                        parts: &a.lhs,
                        rhs: &a.rhs,
                        is_compound: false,
                    })
                    .collect(),
            )
        }
        MorphRuleDef::Compounding(def) => Some(
            def.subrules
                .iter()
                .map(|sr| TransformRef {
                    table: sd_table,
                    parts: &sr.head_lhs,
                    rhs: &sr.rhs,
                    is_compound: true,
                })
                .collect(),
        ),
    }
}

/// Inspect one transform; returns `Some(contiguous)` if it only copies and inserts segments, else `None`.
fn inspect_transform(
    g: &Grammar,
    sd_table: TableId,
    t: &TransformRef<'_>,
    rebuilt: &mut Vec<Vec<u64>>,
    rebuilt_any: &mut bool,
) -> Option<bool> {
    let mut copies = Vec::new();
    let mut inserted_after_copy = false;
    let mut inserted_between = false;
    for action in t.rhs {
        match action {
            OutputAction::Copy(part_ref) => {
                let idx = match (t.is_compound, *part_ref) {
                    (false, PartRef::Input(i)) | (true, PartRef::Head(i)) => {
                        let idx = i as usize;
                        if idx >= t.parts.len() {
                            return None;
                        }
                        Some(idx)
                    }
                    (true, PartRef::NonHead(_)) => None,
                    _ => return None,
                };
                match idx {
                    None => {
                        // A non-head part separates head parts that follow it from those before it.
                        if !copies.is_empty() {
                            inserted_after_copy = true;
                        }
                    }
                    Some(index) => {
                        if inserted_after_copy {
                            inserted_between = true;
                        }
                        copies.push(index);
                    }
                }
            }
            OutputAction::InsertSegments { .. } => {
                if !copies.is_empty() {
                    inserted_after_copy = true;
                }
            }
            OutputAction::Modify(..) | OutputAction::InsertContext(_) => return None,
        }
    }
    for (i, part) in t.parts.iter().enumerate() {
        if !copies.contains(&i) || min_segments(g, t.table, part) == 0 {
            collect_rebuilt(g, sd_table, t.table, &part.nodes, rebuilt, rebuilt_any);
        }
    }
    let increasing = copies.windows(2).all(|w| w[1] > w[0]);
    let mut unique = copies.clone();
    unique.sort_unstable();
    unique.dedup();
    Some(unique.len() <= 1 || (increasing && !inserted_between))
}

/// Collect lane constraints of every segment node untruncation can emit for `nodes`.
fn collect_rebuilt(
    g: &Grammar,
    sd_table: TableId,
    table: TableId,
    nodes: &[PatternNode],
    rebuilt: &mut Vec<Vec<u64>>,
    rebuilt_any: &mut bool,
) {
    if *rebuilt_any {
        return;
    }
    if table != sd_table {
        *rebuilt_any = true;
        return;
    }
    let Some(char_table) = g.char_tables.get(table.0 as usize) else {
        *rebuilt_any = true;
        return;
    };
    let id_width = id_lane_width(g, table);
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::identity(g, char_table));
    for node in nodes {
        match node {
            PatternNode::Context(ctx) => {
                if !ctx.vars.is_empty() || (ctx.nat_class.0 as usize) >= g.natural_classes.len() {
                    *rebuilt_any = true;
                    return;
                }
                let mut lanes = to_fst(g, &ctx_lanes(g, table, ctx));
                let cd_set = ctx_cd_set(g, table, ctx);
                if let Some(w) = id_width {
                    if let CdSet::Members(bits) = &cd_set {
                        if let Some(mask) = bits.as_u64() {
                            push_id_lane(&mut lanes, w, mask);
                        }
                    }
                } else if let Some(strrep) = wide_strrep {
                    strrep.input(&mut lanes, NO_CHAR_DEF, &cd_set);
                }
                rebuilt.push(lanes);
            }
            PatternNode::CharDef(cd) => {
                if (cd.0 as usize) >= char_table.len() {
                    *rebuilt_any = true;
                    return;
                }
                if char_table.get(*cd).kind() == CharDefKind::Segment {
                    let mut lanes = to_fst(g, &cd_lanes(g, table, cd.0));
                    if let Some(w) = id_width {
                        push_id_lane(&mut lanes, w, 1u64 << cd.0);
                    } else if let Some(strrep) = wide_strrep {
                        strrep.input(&mut lanes, cd.0, &CdSet::Unrestricted);
                    }
                    rebuilt.push(lanes);
                }
            }
            PatternNode::Quantifier {
                max: Some(max),
                children,
                ..
            } if *max > 0 => {
                collect_rebuilt(g, sd_table, table, children, rebuilt, rebuilt_any);
            }
            PatternNode::Quantifier { .. }
            | PatternNode::Segments { .. }
            | PatternNode::Anchor(_) => {}
        }
    }
}

fn collect_inserted_runs(
    g: &Grammar,
    sd_table: TableId,
    rhs: &[OutputAction],
) -> Option<Vec<Vec<Vec<u64>>>> {
    let char_table = g.char_tables.get(sd_table.0 as usize)?;
    let id_width = id_lane_width(g, sd_table);
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::identity(g, char_table));
    let mut runs = Vec::new();
    for action in rhs {
        let OutputAction::InsertSegments { table, shape } = action else {
            continue;
        };
        if *table != sd_table {
            return None;
        }
        let mut run = Vec::new();
        for (idx, kind, _, _) in shape.shape.interior() {
            if kind != NodeKind::Segment {
                continue;
            }
            let flags = shape.shape.flags(idx);
            if flags.is_optional() || flags.is_iterative() {
                return None;
            }
            let mut lanes = shape.shape.node_lanes(idx).to_vec();
            if let Some(w) = id_width {
                let bits = match shape.shape.node_cd_set(idx) {
                    EffectiveCdSet::Singleton(cd) => Some(1u64 << cd),
                    EffectiveCdSet::Members(b) => b.as_u64(),
                    EffectiveCdSet::Unrestricted => None,
                };
                if let Some(bits) = bits {
                    push_id_lane(&mut lanes, w, bits);
                }
            } else if let Some(strrep) = wide_strrep {
                match shape.shape.node_cd_set(idx) {
                    EffectiveCdSet::Singleton(cd) => {
                        strrep.input(&mut lanes, cd, &CdSet::Unrestricted);
                    }
                    EffectiveCdSet::Members(bits) => {
                        strrep.input(&mut lanes, NO_CHAR_DEF, &CdSet::Members(bits.clone()));
                    }
                    EffectiveCdSet::Unrestricted => {
                        strrep.input(&mut lanes, NO_CHAR_DEF, &CdSet::Unrestricted);
                    }
                }
            }
            run.push(lanes);
        }
        if !run.is_empty() {
            runs.push(run);
        }
    }
    Some(runs)
}

fn allo_possible(contiguous: bool, allo: &PartialAllomorph, segs: &[Segment]) -> bool {
    for (run, rebuilt) in allo.runs.iter().zip(&allo.rebuildable) {
        if contiguous {
            if !run_occurs(segs, run) {
                return false;
            }
        } else {
            for (seg_req, &is_rebuilt) in run.iter().zip(rebuilt) {
                if !is_rebuilt && !segs.iter().any(|s| flat_unifiable(&s.lanes, seg_req)) {
                    return false;
                }
            }
        }
    }
    true
}

/// True when `run` occurs contiguously in `segs`, skipping optional nodes after the run starts and allowing Kleene-star nodes to match repeated run elements.
fn run_occurs(segs: &[Segment], run: &[Vec<u64>]) -> bool {
    let rlen = run.len();
    if rlen == 0 {
        return true;
    }
    let mut dp = vec![false; rlen + 1];
    dp[0] = true;
    let mut next = vec![false; rlen + 1];
    for seg in segs {
        next.fill(false);
        next[0] = true;
        let star = seg.iterative && seg.optional;
        for r in 0..rlen {
            if dp[r] && flat_unifiable(&seg.lanes, &run[r]) {
                next[r + 1] = true;
            }
        }
        if star {
            for r in 0..rlen {
                if next[r] && flat_unifiable(&seg.lanes, &run[r]) {
                    next[r + 1] = true;
                }
            }
        }
        if seg.optional {
            for r in 1..=rlen {
                if dp[r] {
                    next[r] = true;
                }
            }
        }
        if next[rlen] {
            return true;
        }
        std::mem::swap(&mut dp, &mut next);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_shape::ShapeBuilder;

    fn seg_node(lanes: &[u64]) -> Segment {
        Segment {
            lanes: lanes.to_vec(),
            optional: false,
            iterative: false,
            explicit_full: Vec::new(),
        }
    }

    #[test]
    fn run_occurs_handles_optional_and_star_nodes() {
        let a = vec![0b001];
        let b = vec![0b010];
        let c = vec![0b100];
        let run = vec![a.clone(), c.clone()];

        // Non-optional mismatch between `a` and `c` blocks contiguous match.
        assert!(!run_occurs(
            &[seg_node(&a), seg_node(&b), seg_node(&c)],
            &run
        ));
        // Optional node between `a` and `c` may be skipped once the run has started.
        let opt_b = Segment {
            lanes: b,
            optional: true,
            iterative: false,
            explicit_full: Vec::new(),
        };
        assert!(run_occurs(&[seg_node(&a), opt_b, seg_node(&c)], &run));
        // Kleene star node matches repeated elements of a run.
        let star_a = Segment {
            lanes: a.clone(),
            optional: true,
            iterative: true,
            explicit_full: Vec::new(),
        };
        assert!(run_occurs(&[star_a, seg_node(&c)], &[a.clone(), a, c]));
    }

    #[test]
    fn non_segment_interior_node_keeps_lookahead_conservative() {
        let mut sb = ShapeBuilder::new();
        sb.push_boundary(0);
        let shape = sb.finish();
        assert!(has_non_segment_interior(&shape));

        let mut segs_only = ShapeBuilder::new();
        segs_only.push_segment(0);
        assert!(!has_non_segment_interior(&segs_only.finish()));
    }
}
