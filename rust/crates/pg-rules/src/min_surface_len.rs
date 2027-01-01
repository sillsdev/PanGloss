//! Sound, fail-closed lower bound on final surface length for a root shape or parse candidate.

use pg_grammar_model::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::model::{
    Grammar, MRuleId, MorphRuleDef, NatClassId, NaturalClassKind, OutputAction, PartRef, Pattern,
    PatternNode, PhonRuleDef, SimpleContext,
};
use pg_shape::{CdBits, EffectiveCdSet, NodeKind, Shape, NO_CHAR_DEF};
use unicode_normalization::UnicodeNormalization;

use crate::word::Word;

/// Precomputed static lower-bound tables built once at `RuleCache::build`.
pub struct MinSurfaceLen {
    enabled: bool,
    cd_count: usize,
    all_segments: CdBits,
    nonempty: Vec<bool>,
    reach: Vec<CdBits>,
    del_anywhere: Vec<bool>,
    del_rules: Vec<DelRule>,
    inserted_cds: CdBits,
    inserted_any: bool,
    mrule_bounds: Vec<MRuleLenBound>,
    comp_min_inserted: u32,
    comp_max_deleted: Option<u32>,
    root_min_len: Vec<u32>,
    stratum_min_root_len: Vec<u32>,
    stratum_allows_early_drop: Vec<bool>,
    nonempty_reps: Vec<Vec<u8>>,
}

/// One conditional deletion witness: a segment in `target` may vanish when adjacent to `left` and `right`.
#[derive(Clone)]
struct DelRule {
    target: CdBits,
    left: CdBits,
    left_any: bool,
    right: CdBits,
    right_any: bool,
}

#[derive(Clone, Copy)]
struct MRuleLenBound {
    min_inserted: u32,
    max_deleted: Option<u32>,
}

/// Conservative neighbor summary for one edge of a pattern or environment.
#[derive(Clone)]
struct EdgeMask {
    cds: CdBits,
    any: bool,
}

impl EdgeMask {
    fn any() -> Self {
        Self {
            cds: CdBits::empty(),
            any: true,
        }
    }

    fn empty() -> Self {
        Self {
            cds: CdBits::empty(),
            any: false,
        }
    }

    fn matches(&self, pool: &CdBits, pool_any: bool) -> bool {
        self.any || pool_any || bits_overlap(&self.cds, pool)
    }
}

/// Flattened single-position constraint extracted from a fixed-length rule side.
struct FlatNode {
    cds: CdBits,
    lanes: Option<Vec<(usize, u64)>>,
}

type SubEdge = (CdBits, CdBits, Option<Vec<(usize, u64)>>);

fn bits_overlap(a: &CdBits, b: &CdBits) -> bool {
    a.overlaps(b)
}

fn bits_add_all_if(dst: &mut CdBits, src: &CdBits) -> bool {
    dst.add_changed(src)
}

fn disabled(g: &Grammar) -> MinSurfaceLen {
    MinSurfaceLen {
        enabled: false,
        cd_count: 0,
        all_segments: CdBits::empty(),
        nonempty: Vec::new(),
        reach: Vec::new(),
        del_anywhere: Vec::new(),
        del_rules: Vec::new(),
        inserted_cds: CdBits::empty(),
        inserted_any: true,
        mrule_bounds: vec![
            MRuleLenBound {
                min_inserted: 0,
                max_deleted: None,
            };
            g.mrules.len()
        ],
        comp_min_inserted: 0,
        comp_max_deleted: None,
        root_min_len: vec![0; g.allomorph_owners.len()],
        stratum_min_root_len: vec![0; g.strata.len()],
        stratum_allows_early_drop: vec![false; g.strata.len()],
        nonempty_reps: Vec::new(),
    }
}

impl MinSurfaceLen {
    /// Build the sound lower-bound model from `g`; disables itself when multiple char tables exist.
    pub fn build(g: &Grammar) -> Self {
        if g.strata.is_empty() || g.char_tables.len() != 1 {
            return disabled(g);
        }
        let table = &g.char_tables[0];
        let cd_count = table.len();
        if cd_count == 0 {
            return disabled(g);
        }
        let lane_list: Vec<Vec<u64>> = (0..cd_count)
            .map(|i| table.get(CharDefId(i as u32)).literal_constraint_lanes())
            .collect();
        let is_seg: Vec<bool> = (0..cd_count)
            .map(|i| table.get(CharDefId(i as u32)).kind() == CharDefKind::Segment)
            .collect();
        let nonempty: Vec<bool> = (0..cd_count)
            .map(|i| {
                let cd = table.get(CharDefId(i as u32));
                cd.kind() == CharDefKind::Segment
                    && !cd.representations_nfd().is_empty()
                    && cd.representations_nfd().iter().all(|s| !s.is_empty())
            })
            .collect();
        let all_segments = CdBits::from_ids((0..cd_count).filter(|&i| is_seg[i]).map(|i| i as u32));
        let mut del_anywhere = vec![false; cd_count];
        for i in 0..cd_count {
            if !nonempty[i] {
                del_anywhere[i] = true;
            }
        }
        let mut reach: Vec<CdBits> = (0..cd_count)
            .map(|i| {
                let mut b = CdBits::empty();
                b.insert(i as u32);
                b
            })
            .collect();
        let mut del_rules: Vec<DelRule> = Vec::new();
        let mut inserted_cds = CdBits::empty();
        let mut inserted_any = false;
        let has_metathesis = g
            .prules
            .iter()
            .any(|pr| matches!(pr, PhonRuleDef::Metathesis(_)));

        // Collect all phonological rule substitutions, deletions, and insertions.
        let mut sub_edges: Vec<SubEdge> = Vec::new();
        for pr in &g.prules {
            let PhonRuleDef::Rewrite(rule) = pr else {
                continue;
            };
            let lhs_flat = flatten_fixed_pattern(g, table, &lane_list, &rule.lhs);
            let (lhs_min, lhs_max) = pattern_len_bounds(&rule.lhs);
            let lhs_all_cds = pattern_all_cds(g, table, &lane_list, &rule.lhs);
            for sr in &rule.subrules {
                let rhs_flat = flatten_fixed_pattern(g, table, &lane_list, &sr.rhs);
                let (rhs_min, rhs_max) = pattern_len_bounds(&sr.rhs);
                if rhs_max.is_none_or(|rm| rm > lhs_min) {
                    record_pattern_cds(
                        g,
                        table,
                        &lane_list,
                        &sr.rhs,
                        &mut inserted_cds,
                        &mut inserted_any,
                    );
                }
                if let (Some(lf), Some(rf)) = (&lhs_flat, &rhs_flat) {
                    let l_len = lf.len();
                    let r_len = rf.len();
                    if l_len == r_len {
                        for k in 0..l_len {
                            if contains_non_segment(&lf[k].cds, &is_seg) {
                                inserted_cds.add(&rf[k].cds);
                            }
                            sub_edges.push((
                                lf[k].cds.clone(),
                                rf[k].cds.clone(),
                                rf[k].lanes.clone(),
                            ));
                        }
                        continue;
                    }
                    if r_len < l_len && l_len > 0 {
                        let left_edge = env_edge(g, table, &lane_list, sr.left_env.as_ref(), true);
                        let right_edge =
                            env_edge(g, table, &lane_list, sr.right_env.as_ref(), false);
                        // Surviving slots receive every possible RHS segment; remaining slots may drop.
                        let mut union_rhs = CdBits::empty();
                        for rnode in rf {
                            union_rhs.add(&rnode.cds);
                        }
                        let lhs_has_non_seg = lf
                            .iter()
                            .any(|lnode| contains_non_segment(&lnode.cds, &is_seg));
                        let map_end = if lhs_has_non_seg { l_len } else { r_len };
                        for lnode in &lf[..map_end] {
                            sub_edges.push((lnode.cds.clone(), union_rhs.clone(), None));
                        }
                        if lhs_has_non_seg {
                            inserted_cds.add(&union_rhs);
                        }
                        for k in r_len..l_len {
                            let left = if has_metathesis
                                || (k > 0 && contains_non_segment(&lf[k - 1].cds, &is_seg))
                            {
                                EdgeMask::any()
                            } else if k == 0 {
                                left_edge.clone()
                            } else {
                                EdgeMask {
                                    cds: lf[k - 1].cds.clone(),
                                    any: false,
                                }
                            };
                            let right = if has_metathesis
                                || (k + 1 < l_len && contains_non_segment(&lf[k + 1].cds, &is_seg))
                            {
                                EdgeMask::any()
                            } else if k + 1 == l_len {
                                right_edge.clone()
                            } else {
                                EdgeMask {
                                    cds: lf[k + 1].cds.clone(),
                                    any: false,
                                }
                            };
                            if left.any && right.any {
                                mark_bits_true(&lf[k].cds, &mut del_anywhere);
                            } else {
                                del_rules.push(DelRule {
                                    target: lf[k].cds.clone(),
                                    left: left.cds,
                                    left_any: left.any,
                                    right: right.cds,
                                    right_any: right.any,
                                });
                            }
                        }
                        continue;
                    }
                    // Expansion (`r_len > l_len`): any LHS position can become any RHS position.
                    let mut union_rhs = CdBits::empty();
                    for rnode in rf {
                        union_rhs.add(&rnode.cds);
                    }
                    for lnode in lf {
                        sub_edges.push((lnode.cds.clone(), union_rhs.clone(), None));
                    }
                } else {
                    // Variable/unbounded pattern: fail-closed for shortening and new adjacency.
                    if lhs_max.is_none_or(|lm| rhs_min < lm) {
                        mark_bits_true(&lhs_all_cds.cds, &mut del_anywhere);
                        if lhs_all_cds.any {
                            del_anywhere.fill(true);
                        }
                    }
                    record_pattern_cds(
                        g,
                        table,
                        &lane_list,
                        &sr.rhs,
                        &mut inserted_cds,
                        &mut inserted_any,
                    );
                    let rhs_all_cds = pattern_all_cds(g, table, &lane_list, &sr.rhs);
                    if rhs_all_cds.any {
                        inserted_any = true;
                    }
                    let src = if lhs_all_cds.any {
                        all_segments.clone()
                    } else {
                        lhs_all_cds.cds.clone()
                    };
                    let dst = if rhs_all_cds.any {
                        all_segments.clone()
                    } else {
                        rhs_all_cds.cds
                    };
                    sub_edges.push((src, dst, None));
                }
            }
        }

        // Also account for infix insertions inside morphological rules (which can land between root segments).
        for mr in &g.mrules {
            collect_infix_insertions(
                g,
                table,
                &lane_list,
                mr,
                &mut inserted_cds,
                &mut inserted_any,
            );
        }

        // Monotone fixed-point closure for `reach`.
        let mut changed = true;
        while changed {
            changed = false;
            for src_reach in reach.iter_mut().take(cd_count) {
                let cur = src_reach.clone();
                for (lhs_cds, rhs_cds, rhs_lanes) in &sub_edges {
                    if !bits_overlap(&cur, lhs_cds) {
                        continue;
                    }
                    match rhs_lanes {
                        None => {
                            changed |= bits_add_all_if(src_reach, rhs_cds);
                        }
                        Some(lanes) => {
                            let mut add = CdBits::empty();
                            for c_id in bits_iter(&cur, cd_count) {
                                if !lhs_cds.contains(c_id) {
                                    continue;
                                }
                                for d_id in bits_iter(rhs_cds, cd_count) {
                                    if agrees_outside_lanes(
                                        &lane_list[c_id as usize],
                                        &lane_list[d_id as usize],
                                        lanes,
                                    ) {
                                        add.insert(d_id);
                                    }
                                }
                            }
                            changed |= bits_add_all_if(src_reach, &add);
                        }
                    }
                }
            }
        }

        // Close `inserted_cds` under `reach` for chained conditional deletions.
        let inserted_seed = inserted_cds.clone();
        for id in bits_iter(&inserted_seed, cd_count) {
            inserted_cds.add(&reach[id as usize]);
        }

        // Propagate `del_anywhere` backward through `reach`.
        for src in 0..cd_count {
            if !del_anywhere[src]
                && bits_iter(&reach[src], cd_count).any(|d| del_anywhere[d as usize])
            {
                del_anywhere[src] = true;
            }
        }

        // Deduplicate non-empty NFD representations across all char defs in the table.
        let mut reps: Vec<Vec<u8>> = Vec::new();
        for (_, cd) in table.iter() {
            for r in cd.representations_nfd() {
                if !r.is_empty() {
                    reps.push(r.as_bytes().to_vec());
                }
            }
        }
        reps.sort();
        reps.dedup();

        let mut model = Self {
            enabled: true,
            cd_count,
            all_segments,
            nonempty,
            reach,
            del_anywhere,
            del_rules,
            inserted_cds,
            inserted_any,
            mrule_bounds: Vec::new(),
            comp_min_inserted: 0,
            comp_max_deleted: Some(0),
            root_min_len: vec![0; g.allomorph_owners.len()],
            stratum_min_root_len: vec![u32::MAX; g.strata.len()],
            stratum_allows_early_drop: vec![false; g.strata.len()],
            nonempty_reps: reps,
        };

        // Compute per-morph-rule length bounds once phonological closure is ready.
        let mut comp_min_ins = u32::MAX;
        let mut comp_max_del: Option<u32> = Some(0);
        let mut has_comp = false;
        let mut mrule_bounds = Vec::with_capacity(g.mrules.len());
        for mr in &g.mrules {
            let b = model.compute_mrule_bound(mr);
            if matches!(mr, MorphRuleDef::Compounding(_)) {
                has_comp = true;
                comp_min_ins = comp_min_ins.min(b.min_inserted);
                comp_max_del = match (comp_max_del, b.max_deleted) {
                    (Some(a), Some(c)) => Some(a.max(c)),
                    _ => None,
                };
            }
            mrule_bounds.push(b);
        }
        model.mrule_bounds = mrule_bounds;
        if has_comp {
            model.comp_min_inserted = comp_min_ins;
            model.comp_max_deleted = comp_max_del;
        }

        // Precompute root allomorph minimum surface lengths (0 for families).
        let max_root_id = g
            .entries
            .iter()
            .flat_map(|e| e.allomorphs.iter().map(|a| a.id.0 as usize))
            .max()
            .map_or(0, |m| m + 1);
        let root_cap = g.allomorph_owners.len().max(max_root_id);
        model.root_min_len = vec![0; root_cap];
        for entry in &g.entries {
            if entry.family.is_some() {
                continue;
            }
            for def in &entry.allomorphs {
                let len = model.min_shape_len(&def.shape.shape, true, true);
                if let Some(slot) = model.root_min_len.get_mut(def.id.0 as usize) {
                    *slot = len;
                }
            }
        }

        // Per-stratum minimum root length and early compound drop eligibility.
        for entry in &g.entries {
            let Some(morpheme) = g.morphemes.get(entry.morpheme.0 as usize) else {
                continue;
            };
            let st = morpheme.stratum.0 as usize;
            if st >= model.stratum_min_root_len.len() {
                continue;
            }
            if entry.family.is_some() {
                model.stratum_min_root_len[st] = 0;
                continue;
            }
            for allo in &entry.allomorphs {
                let len = model
                    .root_min_len
                    .get(allo.id.0 as usize)
                    .copied()
                    .unwrap_or(0);
                model.stratum_min_root_len[st] = model.stratum_min_root_len[st].min(len);
            }
        }
        let mut running_min = u32::MAX;
        for v in &mut model.stratum_min_root_len {
            running_min = running_min.min(*v);
            *v = if running_min == u32::MAX {
                0
            } else {
                running_min
            };
        }
        let all_mrules_non_deleting = model.mrule_bounds.iter().all(|b| b.max_deleted == Some(0));
        if all_mrules_non_deleting {
            model.stratum_allows_early_drop.fill(true);
        }

        // Also disallow pruning on tables with no non-empty representations (shouldn't happen for real grammars).
        if model.nonempty_reps.is_empty() {
            return disabled(g);
        }
        model
    }

    /// True when the static lower-bound analysis is active for this grammar.
    #[inline]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Maximum number of non-empty surface segments that can spell `word`, or `usize::MAX` if unknown.
    pub fn surface_max_segs(&self, word: &str) -> usize {
        if !self.enabled {
            return usize::MAX;
        }
        let nfd: String = word.nfd().collect();
        let bytes = nfd.as_bytes();
        let n = bytes.len();
        if n == 0 {
            return 0;
        }
        let mut dp = vec![-1i32; n + 1];
        dp[0] = 0;
        for i in 0..n {
            if dp[i] < 0 {
                continue;
            }
            let next = dp[i] + 1;
            let tail = &bytes[i..];
            for rep in &self.nonempty_reps {
                if tail.starts_with(rep) {
                    let j = i + rep.len();
                    if next > dp[j] {
                        dp[j] = next;
                    }
                }
            }
        }
        if dp[n] < 0 {
            usize::MAX
        } else {
            dp[n] as usize
        }
    }

    /// Minimum surface length of a root word (0 for guessed, supplied, family, or missing roots).
    fn min_root_of(&self, w: &Word) -> u32 {
        let Some(root_id) = w.root_allomorph else {
            return 0;
        };
        if root_id == pg_grammar_model::model::AllomorphId::GUESSED || w.root_runtime_id().is_some()
        {
            return 0;
        }
        self.root_min_len
            .get(root_id.0 as usize)
            .copied()
            .unwrap_or(0)
    }

    /// True only when `alt` (head + non-heads + trail) cannot possibly synthesize to <= `surface_cap` segments.
    pub fn exceeds_candidate(&self, alt: &Word, surface_cap: usize) -> bool {
        if !self.enabled || surface_cap == usize::MAX {
            return false;
        }
        let mut min_total = self.min_root_of(alt) as usize;
        let mut max_del = 0usize;
        for nh in alt.non_heads() {
            min_total = min_total.saturating_add(self.min_root_of(nh) as usize);
            if !self.add_trail_bounds(nh, &mut min_total, &mut max_del) {
                return false;
            }
        }
        if !self.add_trail_bounds(alt, &mut min_total, &mut max_del) {
            return false;
        }
        if max_del > 0 && !self.del_rules.is_empty() {
            return false;
        }
        min_total > surface_cap.saturating_add(max_del)
    }

    /// True only when adding bare `candidate_nh` to `word`'s non-heads already exceeds `surface_cap`.
    pub fn exceeds_compound_split(
        &self,
        word: &Word,
        candidate_nh: &Word,
        surface_cap: usize,
        has_extra_roots: bool,
    ) -> bool {
        if !self.enabled || surface_cap == usize::MAX || has_extra_roots {
            return false;
        }
        let st = word.stratum.0 as usize;
        if !self
            .stratum_allows_early_drop
            .get(st)
            .copied()
            .unwrap_or(false)
        {
            return false;
        }
        if !candidate_nh.trail.is_empty() {
            return false;
        }
        let mut min_total = self.min_root_of(candidate_nh) as usize;
        for nh in word.non_heads() {
            if !nh.trail.is_empty() {
                return false;
            }
            min_total = min_total.saturating_add(self.min_root_of(nh) as usize);
        }
        let min_head = self.stratum_min_root_len.get(st).copied().unwrap_or(0) as usize;
        min_total.saturating_add(min_head) > surface_cap
    }

    fn add_trail_bounds(&self, w: &Word, min_total: &mut usize, max_del: &mut usize) -> bool {
        for (entry, _) in w.trail.slots_rev() {
            let (ins, del) = match entry {
                Some(MRuleId(id)) => {
                    let b = self.mrule_bounds[id as usize];
                    (b.min_inserted, b.max_deleted)
                }
                None => (self.comp_min_inserted, self.comp_max_deleted),
            };
            let Some(del) = del else {
                return false;
            };
            *min_total = min_total.saturating_add(ins as usize);
            *max_del = max_del.saturating_add(del as usize);
        }
        true
    }

    fn compute_mrule_bound(&self, mr: &MorphRuleDef) -> MRuleLenBound {
        match mr {
            MorphRuleDef::AffixProcess(r) => {
                if r.allomorphs.is_empty() {
                    return MRuleLenBound {
                        min_inserted: 0,
                        max_deleted: Some(0),
                    };
                }
                let mut min_ins = u32::MAX;
                let mut max_del: Option<u32> = Some(0);
                for allo in &r.allomorphs {
                    let (ins, del) = self.action_bounds(&allo.lhs, &[], &allo.rhs);
                    min_ins = min_ins.min(ins);
                    max_del = match (max_del, del) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        _ => None,
                    };
                }
                MRuleLenBound {
                    min_inserted: if min_ins == u32::MAX { 0 } else { min_ins },
                    max_deleted: max_del,
                }
            }
            MorphRuleDef::Realizational(r) => {
                if r.allomorphs.is_empty() {
                    return MRuleLenBound {
                        min_inserted: 0,
                        max_deleted: Some(0),
                    };
                }
                let mut min_ins = u32::MAX;
                let mut max_del: Option<u32> = Some(0);
                for allo in &r.allomorphs {
                    let (ins, del) = self.action_bounds(&allo.lhs, &[], &allo.rhs);
                    min_ins = min_ins.min(ins);
                    max_del = match (max_del, del) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        _ => None,
                    };
                }
                MRuleLenBound {
                    min_inserted: if min_ins == u32::MAX { 0 } else { min_ins },
                    max_deleted: max_del,
                }
            }
            MorphRuleDef::Compounding(r) => {
                if r.subrules.is_empty() {
                    return MRuleLenBound {
                        min_inserted: 0,
                        max_deleted: Some(0),
                    };
                }
                let mut min_ins = u32::MAX;
                let mut max_del: Option<u32> = Some(0);
                for sr in &r.subrules {
                    let (ins, del) = self.action_bounds(&sr.head_lhs, &sr.non_head_lhs, &sr.rhs);
                    min_ins = min_ins.min(ins);
                    max_del = match (max_del, del) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        _ => None,
                    };
                }
                MRuleLenBound {
                    min_inserted: if min_ins == u32::MAX { 0 } else { min_ins },
                    max_deleted: max_del,
                }
            }
        }
    }

    fn action_bounds(
        &self,
        primary_lhs: &[Pattern],
        non_head_lhs: &[Pattern],
        rhs: &[OutputAction],
    ) -> (u32, Option<u32>) {
        let mut copied_primary = vec![false; primary_lhs.len()];
        let mut copied_nh = vec![false; non_head_lhs.len()];
        let mut modified_primary = vec![false; primary_lhs.len()];
        let mut modified_nh = vec![false; non_head_lhs.len()];
        let mut min_ins = 0u32;
        for act in rhs {
            match act {
                OutputAction::Copy(PartRef::Input(i) | PartRef::Head(i)) => {
                    if let Some(slot) = copied_primary.get_mut(*i as usize) {
                        *slot = true;
                    }
                }
                OutputAction::Copy(PartRef::NonHead(i)) => {
                    if let Some(slot) = copied_nh.get_mut(*i as usize) {
                        *slot = true;
                    }
                }
                OutputAction::Modify(PartRef::Input(i) | PartRef::Head(i), _) => {
                    if let Some(slot) = modified_primary.get_mut(*i as usize) {
                        *slot = true;
                    }
                }
                OutputAction::Modify(PartRef::NonHead(i), _) => {
                    if let Some(slot) = modified_nh.get_mut(*i as usize) {
                        *slot = true;
                    }
                }
                OutputAction::InsertSegments { shape, .. } => {
                    min_ins = min_ins.saturating_add(self.min_shape_len(&shape.shape, true, true));
                }
                OutputAction::InsertContext(_) => {}
            }
        }
        let mut max_del = 0u32;
        for (i, pat) in primary_lhs.iter().enumerate() {
            if !copied_primary[i] || modified_primary[i] {
                let Some(max_len) = pattern_len_bounds(pat).1 else {
                    return (min_ins, None);
                };
                max_del = max_del.saturating_add(max_len);
            }
        }
        for (i, pat) in non_head_lhs.iter().enumerate() {
            if !copied_nh[i] || modified_nh[i] {
                let Some(max_len) = pattern_len_bounds(pat).1 else {
                    return (min_ins, None);
                };
                max_del = max_del.saturating_add(max_len);
            }
        }
        (min_ins, Some(max_del))
    }

    /// Lower bound on surviving segments of `shape`, assuming unknown outer boundaries when `unknown_left`/`unknown_right` are set.
    fn min_shape_len(&self, shape: &Shape, unknown_left: bool, unknown_right: bool) -> u32 {
        let mut segs: Vec<u32> = Vec::with_capacity(shape.len());
        let mut optional: Vec<bool> = Vec::with_capacity(shape.len());
        for (i, kind, cd, flags) in shape.interior() {
            if kind != NodeKind::Segment {
                continue;
            }
            if flags.is_optional() || cd == NO_CHAR_DEF || (cd as usize) >= self.cd_count {
                // Underspecified or optional nodes contribute 0 conservatively, while still acting as possible neighbors.
                let opt = match shape.node_cd_set(i) {
                    EffectiveCdSet::Singleton(s) if (s as usize) < self.cd_count => Some(s),
                    _ => None,
                };
                segs.push(opt.unwrap_or(u32::MAX));
                optional.push(true);
            } else {
                segs.push(cd);
                optional.push(!self.nonempty[cd as usize] || self.del_anywhere[cd as usize]);
            }
        }
        let n = segs.len();
        if n == 0 {
            return 0;
        }
        let mut dead = optional;
        let mut changed = true;
        while changed {
            changed = false;
            for i in 0..n {
                if dead[i] {
                    continue;
                }
                let cd = segs[i];
                if cd == u32::MAX {
                    dead[i] = true;
                    changed = true;
                    continue;
                }
                let cur_reach = &self.reach[cd as usize];
                let (left_pool, left_any) = self.neighbor_pool(&segs, &dead, i, true, unknown_left);
                let (right_pool, right_any) =
                    self.neighbor_pool(&segs, &dead, i, false, unknown_right);
                if self.del_rules.iter().any(|rule| {
                    bits_overlap(cur_reach, &rule.target)
                        && EdgeMask {
                            cds: rule.left.clone(),
                            any: rule.left_any,
                        }
                        .matches(&left_pool, left_any)
                        && EdgeMask {
                            cds: rule.right.clone(),
                            any: rule.right_any,
                        }
                        .matches(&right_pool, right_any)
                }) {
                    dead[i] = true;
                    changed = true;
                }
            }
        }
        dead.iter().filter(|&&d| !d).count() as u32
    }

    fn neighbor_pool(
        &self,
        segs: &[u32],
        dead: &[bool],
        idx: usize,
        left: bool,
        unknown_outer: bool,
    ) -> (CdBits, bool) {
        let mut pool = self.inserted_cds.clone();
        let mut any = self.inserted_any;
        if any {
            return (pool, true);
        }
        if left {
            let mut j = idx;
            loop {
                if j == 0 {
                    if unknown_outer {
                        any = true;
                    }
                    break;
                }
                j -= 1;
                if segs[j] == u32::MAX {
                    any = true;
                    break;
                }
                pool.add(&self.reach[segs[j] as usize]);
                if !dead[j] {
                    break;
                }
            }
        } else {
            let mut j = idx + 1;
            loop {
                if j >= segs.len() {
                    if unknown_outer {
                        any = true;
                    }
                    break;
                }
                if segs[j] == u32::MAX {
                    any = true;
                    break;
                }
                pool.add(&self.reach[segs[j] as usize]);
                if !dead[j] {
                    break;
                }
                j += 1;
            }
        }
        if any {
            pool.add(&self.all_segments);
        }
        (pool, any)
    }
}

fn bits_iter(bits: &CdBits, limit: usize) -> impl Iterator<Item = u32> + '_ {
    (0..limit as u32).filter(move |&id| bits.contains(id))
}

fn mark_bits_true(bits: &CdBits, flags: &mut [bool]) {
    for (i, flag) in flags.iter_mut().enumerate() {
        if bits.contains(i as u32) {
            *flag = true;
        }
    }
}

fn contains_non_segment(bits: &CdBits, is_seg: &[bool]) -> bool {
    is_seg
        .iter()
        .enumerate()
        .any(|(i, &seg)| !seg && bits.contains(i as u32))
}

fn agrees_outside_lanes(src: &[u64], dst: &[u64], constrained: &[(usize, u64)]) -> bool {
    let n = src.len().max(dst.len());
    for lane in 0..n {
        if constrained.iter().any(|&(c, _)| c == lane) {
            continue;
        }
        let a = src.get(lane).copied().unwrap_or(0);
        let b = dst.get(lane).copied().unwrap_or(0);
        if a & b == 0 {
            return false;
        }
    }
    true
}

fn pattern_len_bounds(pat: &Pattern) -> (u32, Option<u32>) {
    nodes_len_bounds(&pat.nodes)
}

fn nodes_len_bounds(nodes: &[PatternNode]) -> (u32, Option<u32>) {
    let mut min_len = 0u32;
    let mut max_len = Some(0u32);
    for node in nodes {
        let (mn, mx) = match node {
            PatternNode::Anchor(_) => (0, Some(0)),
            PatternNode::Context(_) | PatternNode::CharDef(_) => (1, Some(1)),
            PatternNode::Segments { shape, .. } => {
                let mut smin = 0u32;
                let mut smax = 0u32;
                for (_, kind, _, flags) in shape.shape.interior() {
                    if kind == NodeKind::Segment {
                        smax = smax.saturating_add(1);
                        if !flags.is_optional() {
                            smin = smin.saturating_add(1);
                        }
                    }
                }
                (smin, Some(smax))
            }
            PatternNode::Quantifier { min, max, children } => {
                let (cmin, cmax) = nodes_len_bounds(children);
                let qmin = min.saturating_mul(cmin);
                let qmax = max.and_then(|m| cmax.map(|cm| m.saturating_mul(cm)));
                (qmin, qmax)
            }
        };
        min_len = min_len.saturating_add(mn);
        max_len = match (max_len, mx) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            _ => None,
        };
    }
    (min_len, max_len)
}

fn resolve_nat_class_cds(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    nc: NatClassId,
) -> (CdBits, Vec<(usize, u64)>) {
    let def = &g.natural_classes[nc.0 as usize];
    match &def.kind {
        NaturalClassKind::Segments(ids) => {
            let mut out = CdBits::empty();
            for &id in ids {
                if let Some(u) = table.unifiable_cds(id) {
                    out.add(u);
                } else {
                    out.insert(id.0);
                }
            }
            (out, Vec::new())
        }
        NaturalClassKind::Feature(pairs) | NaturalClassKind::SharedFeatures { pairs, .. } => {
            let lanes: Vec<(usize, u64)> =
                pairs.iter().map(|&(f, b)| (f.0 as usize, b.0)).collect();
            let mut out = CdBits::empty();
            for (cd_id, cd_lanes) in lane_list.iter().enumerate() {
                if table.get(CharDefId(cd_id as u32)).kind() != CharDefKind::Segment {
                    continue;
                }
                let ok = lanes
                    .iter()
                    .all(|&(lane, mask)| cd_lanes.get(lane).copied().unwrap_or(0) & mask != 0);
                if ok {
                    out.insert(cd_id as u32);
                }
            }
            (out, lanes)
        }
    }
}

fn resolve_chardef_cds(table: &CharDefTable, id: CharDefId) -> CdBits {
    if let Some(u) = table.unifiable_cds(id) {
        u.clone()
    } else {
        let mut b = CdBits::empty();
        b.insert(id.0);
        b
    }
}

fn resolve_context(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    sc: &SimpleContext,
) -> FlatNode {
    let (cds, mut lanes) = resolve_nat_class_cds(g, table, lane_list, sc.nat_class);
    // Alpha vars can constrain extra lanes at runtime, so treat their lanes as overwritten (conservative).
    for av in &sc.vars {
        let lane = av.feature.0 as usize;
        if !lanes.iter().any(|&(l, _)| l == lane) {
            lanes.push((lane, u64::MAX));
        }
    }
    FlatNode {
        cds,
        lanes: if matches!(
            g.natural_classes[sc.nat_class.0 as usize].kind,
            NaturalClassKind::Segments(_)
        ) && sc.vars.is_empty()
        {
            None
        } else {
            Some(lanes)
        },
    }
}

fn flatten_fixed_pattern(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    pat: &Pattern,
) -> Option<Vec<FlatNode>> {
    let mut out = Vec::new();
    flatten_fixed_nodes(g, table, lane_list, &pat.nodes, &mut out).then_some(out)
}

fn flatten_fixed_nodes(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    nodes: &[PatternNode],
    out: &mut Vec<FlatNode>,
) -> bool {
    for node in nodes {
        match node {
            PatternNode::Anchor(_) => {}
            PatternNode::Context(sc) => out.push(resolve_context(g, table, lane_list, sc)),
            PatternNode::CharDef(id) => out.push(FlatNode {
                cds: resolve_chardef_cds(table, *id),
                lanes: None,
            }),
            PatternNode::Segments { shape, .. } => {
                for (i, kind, cd, flags) in shape.shape.interior() {
                    if kind != NodeKind::Segment {
                        continue;
                    }
                    if flags.is_optional() {
                        return false;
                    }
                    let cds = if cd != NO_CHAR_DEF && (cd as usize) < table.len() {
                        resolve_chardef_cds(table, CharDefId(cd))
                    } else if let EffectiveCdSet::Members(b) = shape.shape.node_cd_set(i) {
                        b.clone()
                    } else {
                        return false;
                    };
                    out.push(FlatNode { cds, lanes: None });
                }
            }
            PatternNode::Quantifier { min, max, children } => {
                let Some(max) = max else {
                    return false;
                };
                if min != max {
                    return false;
                }
                for _ in 0..*min {
                    if !flatten_fixed_nodes(g, table, lane_list, children, out) {
                        return false;
                    }
                }
            }
        }
    }
    true
}

fn pattern_all_cds(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    pat: &Pattern,
) -> EdgeMask {
    let mut out = CdBits::empty();
    let mut any = false;
    record_nodes_cds(g, table, lane_list, &pat.nodes, &mut out, &mut any);
    EdgeMask { cds: out, any }
}

fn record_pattern_cds(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    pat: &Pattern,
    out: &mut CdBits,
    any: &mut bool,
) {
    record_nodes_cds(g, table, lane_list, &pat.nodes, out, any);
}

fn record_nodes_cds(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    nodes: &[PatternNode],
    out: &mut CdBits,
    any: &mut bool,
) {
    for node in nodes {
        match node {
            PatternNode::Anchor(_) => {}
            PatternNode::Context(sc) => {
                let (cds, _) = resolve_nat_class_cds(g, table, lane_list, sc.nat_class);
                out.add(&cds);
            }
            PatternNode::CharDef(id) => out.add(&resolve_chardef_cds(table, *id)),
            PatternNode::Segments { shape, .. } => {
                for (i, kind, cd, _) in shape.shape.interior() {
                    if kind != NodeKind::Segment {
                        continue;
                    }
                    if cd != NO_CHAR_DEF && (cd as usize) < table.len() {
                        out.add(&resolve_chardef_cds(table, CharDefId(cd)));
                    } else if let EffectiveCdSet::Members(b) = shape.shape.node_cd_set(i) {
                        out.add(b);
                    } else {
                        *any = true;
                    }
                }
            }
            PatternNode::Quantifier { children, .. } => {
                record_nodes_cds(g, table, lane_list, children, out, any);
            }
        }
    }
}

/// Computes the set of segments that may sit immediately adjacent to the focus in `env`.
fn env_edge(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    env: Option<&Pattern>,
    from_right: bool,
) -> EdgeMask {
    let Some(env) = env else {
        return EdgeMask::any();
    };
    let mut mask = EdgeMask::empty();
    let must_reach_outer =
        collect_edge_nodes(g, table, lane_list, &env.nodes, from_right, &mut mask);
    if must_reach_outer {
        mask.any = true;
    }
    mask
}

/// Walks nodes from the edge closest to the focus; returns true if the whole sequence may be empty.
fn collect_edge_nodes(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    nodes: &[PatternNode],
    from_right: bool,
    mask: &mut EdgeMask,
) -> bool {
    let iter: Box<dyn Iterator<Item = &PatternNode>> = if from_right {
        Box::new(nodes.iter().rev())
    } else {
        Box::new(nodes.iter())
    };
    for node in iter {
        match node {
            // An anchor allows the focus to sit at a word boundary, which matches unknown/outer context.
            PatternNode::Anchor(_) => return true,
            PatternNode::Context(sc) => {
                let (cds, _) = resolve_nat_class_cds(g, table, lane_list, sc.nat_class);
                mask.cds.add(&cds);
                return false;
            }
            PatternNode::CharDef(id) => {
                if table.get(*id).kind() != CharDefKind::Segment {
                    return true;
                }
                let cds = resolve_chardef_cds(table, *id);
                mask.cds.add(&cds);
                return false;
            }
            PatternNode::Segments { shape, .. } => {
                let indices: Vec<usize> = if from_right {
                    (0..shape.shape.len()).rev().collect()
                } else {
                    (0..shape.shape.len()).collect()
                };
                for i in indices {
                    if shape.shape.kind(i) != NodeKind::Segment {
                        continue;
                    }
                    let cd = shape.shape.char_def(i);
                    if cd != NO_CHAR_DEF && (cd as usize) < table.len() {
                        mask.cds.add(&resolve_chardef_cds(table, CharDefId(cd)));
                    } else if let EffectiveCdSet::Members(b) = shape.shape.node_cd_set(i) {
                        mask.cds.add(b);
                    } else {
                        mask.any = true;
                    }
                    if !shape.shape.flags(i).is_optional() {
                        return false;
                    }
                }
            }
            PatternNode::Quantifier { min, children, .. } => {
                let child_nullable =
                    collect_edge_nodes(g, table, lane_list, children, from_right, mask);
                if *min > 0 && !child_nullable {
                    return false;
                }
            }
        }
    }
    true
}

fn collect_infix_insertions(
    g: &Grammar,
    table: &CharDefTable,
    lane_list: &[Vec<u64>],
    mr: &MorphRuleDef,
    inserted_cds: &mut CdBits,
    inserted_any: &mut bool,
) {
    let scan_rhs = |rhs: &[OutputAction], inserted_cds: &mut CdBits, inserted_any: &mut bool| {
        for kind in [0u8, 1u8] {
            let matches_kind = |p: PartRef| {
                matches!(
                    (kind, p),
                    (0, PartRef::Input(_) | PartRef::Head(_)) | (1, PartRef::NonHead(_))
                )
            };
            let part_idx = |p: PartRef| match p {
                PartRef::Input(i) | PartRef::Head(i) | PartRef::NonHead(i) => i,
            };
            let first = rhs.iter().position(|a| match a {
                OutputAction::Copy(p) | OutputAction::Modify(p, _) => matches_kind(*p),
                _ => false,
            });
            let last = rhs.iter().rposition(|a| match a {
                OutputAction::Copy(p) | OutputAction::Modify(p, _) => matches_kind(*p),
                _ => false,
            });
            let (Some(lo), Some(hi)) = (first, last) else {
                continue;
            };
            let mut prev_idx: Option<u16> = None;
            for act in &rhs[lo..=hi] {
                match act {
                    OutputAction::Copy(p) | OutputAction::Modify(p, _) => {
                        if matches_kind(*p) {
                            let idx = part_idx(*p);
                            if prev_idx.is_some_and(|prev| idx <= prev) {
                                *inserted_any = true;
                            }
                            prev_idx = Some(idx);
                        } else {
                            *inserted_any = true;
                        }
                    }
                    OutputAction::InsertSegments { shape, .. } => {
                        for (i, k, cd, _) in shape.shape.interior() {
                            if k != NodeKind::Segment {
                                continue;
                            }
                            if cd != NO_CHAR_DEF && (cd as usize) < table.len() {
                                inserted_cds.add(&resolve_chardef_cds(table, CharDefId(cd)));
                            } else if let EffectiveCdSet::Members(b) = shape.shape.node_cd_set(i) {
                                inserted_cds.add(b);
                            } else {
                                *inserted_any = true;
                            }
                        }
                    }
                    OutputAction::InsertContext(sc) => {
                        let (cds, _) = resolve_nat_class_cds(g, table, lane_list, sc.nat_class);
                        inserted_cds.add(&cds);
                    }
                }
            }
        }
    };
    match mr {
        MorphRuleDef::AffixProcess(r) => {
            for allo in &r.allomorphs {
                scan_rhs(&allo.rhs, inserted_cds, inserted_any);
            }
        }
        MorphRuleDef::Realizational(r) => {
            for allo in &r.allomorphs {
                scan_rhs(&allo.rhs, inserted_cds, inserted_any);
            }
        }
        MorphRuleDef::Compounding(r) => {
            for sr in &r.subrules {
                scan_rhs(&sr.rhs, inserted_cds, inserted_any);
            }
        }
    }
}

#[cfg(test)]
mod tests;
