//! Per-stratum rule reachability from a post-phonology word shape and grammar root inventory.
//!
//! Computes the set of morphological rules in a stratum that can never fire on a given word:
//! an affix rule whose every compiled allomorph requires at least one segment absent from the
//! shape (and unrestorable by any live impure rule in the stratum), plus any affix or compounding
//! rule whose required syntactic features or compounding MPR features no reachable root or live
//! rule in the stratum or earlier strata can supply.

use pg_featstruct::{flat_unifiable, FeatureStruct, FeatureValue, FsId};
use pg_grammar_model::chardef::CharDefKind;
use pg_grammar_model::model::{
    AffixAllomorphDef, CompoundingRuleDef, CompoundingSubruleDef, Grammar, LexEntryId, MRuleId,
    MorphRuleDef, MprSet, NaturalClassKind, OutputAction, PartRef, PatternNode, StratumId, TableId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use super::affixed_non_head::{allowed_rule_ids, rule_takes_affixed_non_head};
use super::lanes::{cd_lanes, ctx_lanes, to_fst};
use super::transfer::segs_of;
use crate::bridge::{id_lane_width, push_id_lane, StrRepMatcher};
use crate::cache::{owning_table_for_morpheme, AllomorphCache, OwningTables};
use crate::grammar_facts::{is_pure_allomorph, min_segments, restored_segments};

/// Compact per-word set of dead rule IDs; empty when every rule stays live.
#[derive(Clone, Debug, Default)]
pub(crate) struct DeadRules {
    bits: SmallVec<[u64; 2]>,
}

impl DeadRules {
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.bits.is_empty()
    }

    #[inline]
    pub(crate) fn is_dead(&self, id: MRuleId) -> bool {
        let i = id.0 as usize;
        let word = i / 64;
        self.bits
            .get(word)
            .is_some_and(|w| w & (1u64 << (i % 64)) != 0)
    }

    fn mark_dead(&mut self, id: MRuleId, words: usize) {
        if self.bits.is_empty() {
            self.bits.resize(words, 0);
        }
        let i = id.0 as usize;
        self.bits[i / 64] |= 1u64 << (i % 64);
    }
}

/// Whole-grammar static reachability index, built once inside `RuleCache::build`.
#[derive(Default)]
pub(crate) struct RuleReachability {
    strata: Vec<StratumReachability>,
}

impl RuleReachability {
    pub(crate) fn build(g: &Grammar, allomorphs: &[AllomorphCache], tables: &OwningTables) -> Self {
        let strata = (0..g.strata.len())
            .map(|s| StratumReachability::build(g, StratumId(s as u8), allomorphs, tables))
            .collect();
        Self { strata }
    }

    /// Returns the rules of `stratum` that cannot fire on `shape` (after stratum phonology ran).
    pub(crate) fn dead_rules(
        &self,
        g: &Grammar,
        stratum: StratumId,
        shape: &pg_shape::Shape,
        allow_syn_mpr: bool,
    ) -> DeadRules {
        let Some(sr) = self.strata.get(stratum.0 as usize) else {
            return DeadRules::empty();
        };
        sr.dead_rules(g, shape, allow_syn_mpr)
    }
}

enum SegReq {
    /// Always considered segment-reachable (null affix, non-affix, or cross-table rule).
    Always,
    /// Dead unless some allomorph has every listed constraint ID satisfied.
    Allomorphs(SmallVec<[SmallVec<[u32; 4]>; 2]>),
}

enum Supply {
    /// Rule cannot introduce or alter segments when unapplied in analysis.
    None,
    /// Rule can restore only the listed interned constraints.
    Finite(Vec<u32>),
    /// Rule can introduce or modify arbitrary segments.
    Unbounded,
}

struct RuleEntry {
    mrid: MRuleId,
    seg_req: SegReq,
    supply: Supply,
    syn_ok_by_root: bool,
    syn_enablers: SmallVec<[usize; 2]>,
    mpr_ok_by_root: bool,
    mpr_enablers: SmallVec<[usize; 2]>,
    nh_syn_ok_by_root: bool,
    nh_syn_enablers: SmallVec<[usize; 2]>,
    nh_mpr_ok_by_root: bool,
    nh_mpr_enablers: SmallVec<[usize; 2]>,
}

struct StratumReachability {
    table: TableId,
    mrule_words: usize,
    constraints: Vec<Vec<u64>>,
    rules: Vec<RuleEntry>,
    all_always_seg: bool,
    all_ok_by_root: bool,
}

impl StratumReachability {
    fn build(
        g: &Grammar,
        stratum: StratumId,
        allomorphs: &[AllomorphCache],
        tables: &OwningTables,
    ) -> Self {
        let sd = &g.strata[stratum.0 as usize];
        let table = sd.table;
        let mrule_words = g.mrules.len().div_ceil(64);

        let mut seen = FxHashSet::default();
        let mut rule_ids: Vec<MRuleId> = Vec::new();
        for &id in &sd.mrules {
            if seen.insert(id) {
                rule_ids.push(id);
            }
        }
        for &tid in &sd.templates {
            for slot in &g.templates[tid.0 as usize].slots {
                for &id in &slot.rules {
                    if seen.insert(id) {
                        rule_ids.push(id);
                    }
                }
            }
        }

        let mut index_of: FxHashMap<MRuleId, usize> =
            FxHashMap::with_capacity_and_hasher(rule_ids.len(), Default::default());
        for (i, &id) in rule_ids.iter().enumerate() {
            index_of.insert(id, i);
        }

        let (root_fs_ids, root_mpr) = collect_roots_below(g, stratum);
        let earlier_rules = collect_earlier_rules(g, stratum);

        let mut head_syn_cache: FxHashMap<FsId, (bool, SmallVec<[usize; 2]>)> =
            FxHashMap::default();
        let mut root_syn_cache: FxHashMap<FsId, bool> = FxHashMap::default();

        let mut constraints: Vec<Vec<u64>> = Vec::new();
        let mut constraint_ids: FxHashMap<Vec<u64>, u32> = FxHashMap::default();
        let mut intern = |lanes: Vec<u64>| -> u32 {
            if let Some(&id) = constraint_ids.get(&lanes) {
                id
            } else {
                let id = constraints.len() as u32;
                constraint_ids.insert(lanes.clone(), id);
                constraints.push(lanes);
                id
            }
        };

        let mut rules = Vec::with_capacity(rule_ids.len());
        let mut all_always_seg = true;
        let mut all_ok_by_root = true;

        for &mrid in &rule_ids {
            let def = &g.mrules[mrid.0 as usize];
            let (seg_req, supply) =
                build_seg_and_supply(g, mrid, table, def, allomorphs, tables, &mut intern);
            if !matches!(seg_req, SegReq::Always) {
                all_always_seg = false;
            }

            let (head_req_fs, head_req_mpr, nh_req_fs, nh_req_mpr, nh_allowed) = match def {
                MorphRuleDef::AffixProcess(r) => (Some(r.required_syn_fs), None, None, None, None),
                MorphRuleDef::Realizational(r) => (Some(r.required_syn_fs), None, None, None, None),
                MorphRuleDef::Compounding(r) => {
                    let allowed =
                        rule_takes_affixed_non_head(r).then(|| allowed_rule_ids(g, r, stratum));
                    (
                        Some(r.head_required_syn_fs),
                        (!r.head_prod_restrictions_mpr.is_empty())
                            .then_some(&r.head_prod_restrictions_mpr),
                        Some(r.non_head_required_syn_fs),
                        (!r.non_head_prod_restrictions_mpr.is_empty())
                            .then_some(&r.non_head_prod_restrictions_mpr),
                        allowed,
                    )
                }
            };

            let (syn_ok_by_root, syn_enablers) = match head_req_fs {
                Some(fs_id) => head_syn_cache
                    .entry(fs_id)
                    .or_insert_with(|| {
                        syn_enablers_for(
                            g,
                            fs_id,
                            &root_fs_ids,
                            &earlier_rules,
                            &rule_ids,
                            &index_of,
                            None,
                        )
                    })
                    .clone(),
                None => (true, SmallVec::new()),
            };
            let (mpr_ok_by_root, mpr_enablers) = match head_req_mpr {
                Some(req_mpr) => mpr_enablers_for(
                    g,
                    req_mpr,
                    &root_mpr,
                    &earlier_rules,
                    &rule_ids,
                    &index_of,
                    None,
                ),
                None => (true, SmallVec::new()),
            };
            let (nh_syn_ok_by_root, nh_syn_enablers) = match nh_req_fs {
                Some(fs_id) => match nh_allowed.as_deref() {
                    // Bare non-head compounding checks roots directly with no affix rules applied.
                    None => (
                        *root_syn_cache
                            .entry(fs_id)
                            .or_insert_with(|| root_syn_satisfies(g, fs_id, &root_fs_ids)),
                        SmallVec::new(),
                    ),
                    Some(allowed) => syn_enablers_for(
                        g,
                        fs_id,
                        &root_fs_ids,
                        &[],
                        &rule_ids,
                        &index_of,
                        Some(allowed),
                    ),
                },
                None => (true, SmallVec::new()),
            };
            let (nh_mpr_ok_by_root, nh_mpr_enablers) = match nh_req_mpr {
                Some(req_mpr) => match nh_allowed.as_deref() {
                    None => (req_mpr.overlaps(&root_mpr), SmallVec::new()),
                    Some(allowed) => mpr_enablers_for(
                        g,
                        req_mpr,
                        &root_mpr,
                        &[],
                        &rule_ids,
                        &index_of,
                        Some(allowed),
                    ),
                },
                None => (true, SmallVec::new()),
            };

            if !syn_ok_by_root || !mpr_ok_by_root || !nh_syn_ok_by_root || !nh_mpr_ok_by_root {
                all_ok_by_root = false;
            }

            rules.push(RuleEntry {
                mrid,
                seg_req,
                supply,
                syn_ok_by_root,
                syn_enablers,
                mpr_ok_by_root,
                mpr_enablers,
                nh_syn_ok_by_root,
                nh_syn_enablers,
                nh_mpr_ok_by_root,
                nh_mpr_enablers,
            });
        }

        Self {
            table,
            mrule_words,
            constraints,
            rules,
            all_always_seg,
            all_ok_by_root,
        }
    }

    fn dead_rules(&self, g: &Grammar, shape: &pg_shape::Shape, allow_syn_mpr: bool) -> DeadRules {
        if self.rules.is_empty() || (self.all_always_seg && (!allow_syn_mpr || self.all_ok_by_root))
        {
            return DeadRules::empty();
        }

        let n_c = self.constraints.len();
        let mut present = vec![false; n_c];
        if !self.all_always_seg && n_c > 0 {
            let (segs, _) = segs_of(g, self.table, shape, false);
            for (ci, constraint) in self.constraints.iter().enumerate() {
                if segs
                    .iter()
                    .any(|seg| flat_unifiable(&seg.lanes, constraint))
                {
                    present[ci] = true;
                }
            }
        }

        // Phase 1: monotone segment reachability (outer-to-inner restoration direction).
        let mut seg_live = vec![false; self.rules.len()];
        let mut propagated_supply = vec![false; n_c];
        let mut unbounded_supply = false;
        let mut changed = true;
        while changed {
            changed = false;
            for (idx, rule) in self.rules.iter().enumerate() {
                if seg_live[idx] {
                    continue;
                }
                let seg_ok = unbounded_supply
                    || match &rule.seg_req {
                        SegReq::Always => true,
                        SegReq::Allomorphs(allos) => allos
                            .iter()
                            .any(|req| req.iter().all(|&ci| present[ci as usize])),
                    };
                if !seg_ok {
                    continue;
                }
                seg_live[idx] = true;
                changed = true;
                match &rule.supply {
                    Supply::None => {}
                    Supply::Finite(supplied) => {
                        for &ci in supplied {
                            let ci = ci as usize;
                            // Track propagation separately: flat_unifiable is not transitive.
                            if !propagated_supply[ci] {
                                propagated_supply[ci] = true;
                                present[ci] = true;
                                for (other_i, other) in self.constraints.iter().enumerate() {
                                    if !present[other_i]
                                        && flat_unifiable(&self.constraints[ci], other)
                                    {
                                        present[other_i] = true;
                                    }
                                }
                            }
                        }
                    }
                    Supply::Unbounded => {
                        unbounded_supply = true;
                    }
                }
            }
        }

        // Phase 2: monotone syntactic and MPR reachability over segment-live rules.
        let mut live = if allow_syn_mpr {
            vec![false; self.rules.len()]
        } else {
            seg_live.clone()
        };
        if allow_syn_mpr {
            let mut syn_changed = true;
            while syn_changed {
                syn_changed = false;
                for (idx, rule) in self.rules.iter().enumerate() {
                    if !seg_live[idx] || live[idx] {
                        continue;
                    }
                    let syn_ok = rule.syn_ok_by_root || rule.syn_enablers.iter().any(|&e| live[e]);
                    if !syn_ok {
                        continue;
                    }
                    let mpr_ok = rule.mpr_ok_by_root || rule.mpr_enablers.iter().any(|&e| live[e]);
                    if !mpr_ok {
                        continue;
                    }
                    let nh_syn_ok =
                        rule.nh_syn_ok_by_root || rule.nh_syn_enablers.iter().any(|&e| live[e]);
                    if !nh_syn_ok {
                        continue;
                    }
                    let nh_mpr_ok =
                        rule.nh_mpr_ok_by_root || rule.nh_mpr_enablers.iter().any(|&e| live[e]);
                    if !nh_mpr_ok {
                        continue;
                    }
                    live[idx] = true;
                    syn_changed = true;
                }
            }
        }

        let mut dead = DeadRules::empty();
        for (idx, rule) in self.rules.iter().enumerate() {
            if !live[idx] {
                dead.mark_dead(rule.mrid, self.mrule_words);
            }
        }
        dead
    }
}

fn collect_roots_below(g: &Grammar, stratum: StratumId) -> (Vec<FsId>, MprSet) {
    let mut fs_seen = FxHashSet::default();
    let mut fs_ids = Vec::new();
    let mut mpr_union = MprSet::EMPTY;
    let mut families_seen = FxHashSet::default();
    let mut push_entry = |le: LexEntryId| {
        let entry = &g.entries[le.0 as usize];
        if fs_seen.insert(entry.syn_fs) {
            fs_ids.push(entry.syn_fs);
        }
        mpr_union = mpr_union.union(&entry.mpr);
    };
    for s in 0..=stratum.0 as usize {
        for &le in &g.strata[s].entries {
            push_entry(le);
            if let Some(fam) = g.entries[le.0 as usize].family {
                if families_seen.insert(fam) {
                    for &rel in &g.families[fam.0 as usize].entries {
                        push_entry(rel);
                    }
                }
            }
        }
    }
    (fs_ids, mpr_union)
}

fn collect_earlier_rules(g: &Grammar, stratum: StratumId) -> Vec<MRuleId> {
    let mut seen = FxHashSet::default();
    let mut out = Vec::new();
    for s in 0..stratum.0 as usize {
        for &id in &g.strata[s].mrules {
            if seen.insert(id) {
                out.push(id);
            }
        }
        for &tid in &g.strata[s].templates {
            for slot in &g.templates[tid.0 as usize].slots {
                for &id in &slot.rules {
                    if seen.insert(id) {
                        out.push(id);
                    }
                }
            }
        }
    }
    out
}

fn root_syn_satisfies(g: &Grammar, req_id: FsId, root_fs_ids: &[FsId]) -> bool {
    let req = g.fs_interner.get(req_id);
    req.is_empty()
        || root_fs_ids
            .iter()
            .any(|&fs_id| pg_featstruct::is_unifiable(req, g.fs_interner.get(fs_id)))
}

fn syn_enablers_for(
    g: &Grammar,
    req_id: FsId,
    root_fs_ids: &[FsId],
    earlier_rules: &[MRuleId],
    stratum_rules: &[MRuleId],
    index_of: &FxHashMap<MRuleId, usize>,
    filter_allowed: Option<&[MRuleId]>,
) -> (bool, SmallVec<[usize; 2]>) {
    let req = g.fs_interner.get(req_id);
    if req.is_empty() || root_syn_satisfies(g, req_id, root_fs_ids) {
        return (true, SmallVec::new());
    }
    if earlier_rules
        .iter()
        .any(|&id| rule_can_enable_syn(g, &g.mrules[id.0 as usize], req))
    {
        return (true, SmallVec::new());
    }
    let allowed_set = filter_allowed
        .filter(|allowed| !stratum_rules.is_empty() && allowed.len() > 16)
        .map(|allowed| allowed.iter().copied().collect::<FxHashSet<_>>());
    let mut enablers = SmallVec::new();
    for &id in stratum_rules {
        if let Some(set) = &allowed_set {
            if !set.contains(&id) {
                continue;
            }
        } else if filter_allowed.is_some_and(|allowed| !allowed.contains(&id)) {
            continue;
        }
        if rule_can_enable_syn(g, &g.mrules[id.0 as usize], req) {
            enablers.push(index_of[&id]);
        }
    }
    (false, enablers)
}

fn mpr_enablers_for(
    g: &Grammar,
    req_mpr: &MprSet,
    root_mpr: &MprSet,
    earlier_rules: &[MRuleId],
    stratum_rules: &[MRuleId],
    index_of: &FxHashMap<MRuleId, usize>,
    filter_allowed: Option<&[MRuleId]>,
) -> (bool, SmallVec<[usize; 2]>) {
    if req_mpr.is_empty() || req_mpr.overlaps(root_mpr) {
        return (true, SmallVec::new());
    }
    if earlier_rules
        .iter()
        .any(|&id| rule_outputs_mpr(&g.mrules[id.0 as usize], req_mpr))
    {
        return (true, SmallVec::new());
    }
    let allowed_set = filter_allowed
        .filter(|allowed| !stratum_rules.is_empty() && allowed.len() > 16)
        .map(|allowed| allowed.iter().copied().collect::<FxHashSet<_>>());
    let mut enablers = SmallVec::new();
    for &id in stratum_rules {
        if let Some(set) = &allowed_set {
            if !set.contains(&id) {
                continue;
            }
        } else if filter_allowed.is_some_and(|allowed| !allowed.contains(&id)) {
            continue;
        }
        if rule_outputs_mpr(&g.mrules[id.0 as usize], req_mpr) {
            enablers.push(index_of[&id]);
        }
    }
    (false, enablers)
}

fn rule_can_enable_syn(g: &Grammar, def: &MorphRuleDef, req: &FeatureStruct) -> bool {
    let out_fs = match def {
        MorphRuleDef::AffixProcess(r) => g.fs_interner.get(r.out_syn_fs),
        MorphRuleDef::Realizational(r) => g.fs_interner.get(r.real_fs),
        MorphRuleDef::Compounding(r) => g.fs_interner.get(r.out_syn_fs),
    };
    !out_fs.is_empty() && shares_path(req, out_fs) && pg_featstruct::is_unifiable(req, out_fs)
}

/// True when `out` writes at least one path that `req` constrains.
fn shares_path(req: &FeatureStruct, out: &FeatureStruct) -> bool {
    for (feat, rval) in req.entries() {
        let Some(oval) = out.get(*feat) else {
            continue;
        };
        match (rval, oval) {
            (FeatureValue::Complex(rsub), FeatureValue::Complex(osub)) => {
                if osub.is_empty() || shares_path(rsub, osub) {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}

fn rule_outputs_mpr(def: &MorphRuleDef, req_mpr: &MprSet) -> bool {
    match def {
        MorphRuleDef::AffixProcess(r) => r.allomorphs.iter().any(|a| req_mpr.overlaps(&a.out_mpr)),
        MorphRuleDef::Realizational(r) => r.allomorphs.iter().any(|a| req_mpr.overlaps(&a.out_mpr)),
        MorphRuleDef::Compounding(r) => {
            req_mpr.overlaps(&r.output_prod_restrictions_mpr)
                || r.subrules.iter().any(|sr| req_mpr.overlaps(&sr.out_mpr))
        }
    }
}

fn build_seg_and_supply(
    g: &Grammar,
    mrid: MRuleId,
    stratum_table: TableId,
    def: &MorphRuleDef,
    allomorphs: &[AllomorphCache],
    tables: &OwningTables,
    intern: &mut impl FnMut(Vec<u64>) -> u32,
) -> (SegReq, Supply) {
    match def {
        MorphRuleDef::AffixProcess(rule) => {
            let table = owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
            if table != stratum_table {
                return (SegReq::Always, Supply::Unbounded);
            }
            let mut req_allos: SmallVec<[SmallVec<[u32; 4]>; 2]> = SmallVec::new();
            let mut always_seg = rule.allomorphs.is_empty();
            let mut supply_ids: Vec<u32> = Vec::new();
            let mut unbounded = false;
            for allo in &rule.allomorphs {
                if let Some((_, lhs)) = allomorphs
                    .get(allo.id.0 as usize)
                    .and_then(|c| c.ana_lhs.as_deref())
                {
                    if !always_seg {
                        let mat = lhs.inserted_material();
                        if mat.sequence.is_empty() {
                            always_seg = true;
                        } else {
                            let req: SmallVec<[u32; 4]> =
                                mat.sequence.into_iter().map(&mut *intern).collect();
                            req_allos.push(req);
                        }
                    }
                    if !unbounded && !is_pure_allomorph(g, table, allo) {
                        match restored_supply(g, table, allo, intern) {
                            Some(ids) => supply_ids.extend(ids),
                            None => unbounded = true,
                        }
                    }
                }
            }
            let seg_req = if always_seg {
                SegReq::Always
            } else {
                SegReq::Allomorphs(req_allos)
            };
            let supply = if unbounded {
                Supply::Unbounded
            } else if supply_ids.is_empty() {
                Supply::None
            } else {
                supply_ids.sort_unstable();
                supply_ids.dedup();
                Supply::Finite(supply_ids)
            };
            (seg_req, supply)
        }
        MorphRuleDef::Realizational(rule) => {
            let table = owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
            let pure = table == stratum_table
                && rule
                    .allomorphs
                    .iter()
                    .all(|allo| is_pure_allomorph(g, table, allo));
            let supply = if pure {
                Supply::None
            } else {
                Supply::Unbounded
            };
            (SegReq::Always, supply)
        }
        MorphRuleDef::Compounding(rule) => {
            let table = tables.mrule(mrid).unwrap_or(TableId(0));
            let pure = table == stratum_table && compound_is_pure(g, table, rule);
            let supply = if pure {
                Supply::None
            } else {
                Supply::Unbounded
            };
            (SegReq::Always, supply)
        }
    }
}

fn compound_is_pure(g: &Grammar, table: TableId, rule: &CompoundingRuleDef) -> bool {
    let check_non_head = rule_takes_affixed_non_head(rule);
    rule.subrules
        .iter()
        .all(|sr| compound_subrule_pure(g, table, sr, check_non_head))
}

fn compound_subrule_pure(
    g: &Grammar,
    table: TableId,
    sr: &CompoundingSubruleDef,
    check_non_head: bool,
) -> bool {
    let mut copied_heads: Vec<u16> = Vec::new();
    let mut copied_non_heads: Vec<u16> = Vec::new();
    for action in &sr.rhs {
        match action {
            OutputAction::Copy(PartRef::Head(i)) => copied_heads.push(*i),
            OutputAction::Modify(PartRef::Head(_), _) => return false,
            OutputAction::Copy(PartRef::NonHead(i)) if check_non_head => copied_non_heads.push(*i),
            OutputAction::Modify(PartRef::NonHead(_), _) if check_non_head => return false,
            _ => {}
        }
    }
    let heads_pure = sr.head_lhs.iter().enumerate().all(|(i, part)| {
        restored_segments(g, table, &part.nodes) == 0
            || (copied_heads.contains(&(i as u16)) && min_segments(g, table, part) > 0)
    });
    if !heads_pure {
        return false;
    }
    !check_non_head
        || sr.non_head_lhs.iter().enumerate().all(|(i, part)| {
            restored_segments(g, table, &part.nodes) == 0
                || (copied_non_heads.contains(&(i as u16)) && min_segments(g, table, part) > 0)
        })
}

/// Collects restored segment constraints for an impure allomorph, or `None` when unbounded.
fn restored_supply(
    g: &Grammar,
    table: TableId,
    allo: &AffixAllomorphDef,
    intern: &mut impl FnMut(Vec<u64>) -> u32,
) -> Option<Vec<u32>> {
    let mut copied: Vec<u16> = Vec::new();
    for action in &allo.rhs {
        match action {
            OutputAction::Copy(PartRef::Input(i)) => copied.push(*i),
            OutputAction::InsertSegments { .. } | OutputAction::InsertContext(_) => {}
            _ => return None,
        }
    }
    let id_width = id_lane_width(g, table);
    let wide_strrep = id_width
        .is_none()
        .then(|| StrRepMatcher::new(g, &g.char_tables[table.0 as usize]))
        .flatten();
    let mut out = Vec::new();
    for (i, part) in allo.lhs.iter().enumerate() {
        if restored_segments(g, table, &part.nodes) == 0 {
            continue;
        }
        if copied.contains(&(i as u16)) && min_segments(g, table, part) > 0 {
            continue;
        }
        if !collect_pattern_supply(
            g,
            table,
            id_width,
            wide_strrep,
            &part.nodes,
            intern,
            &mut out,
        ) {
            return None;
        }
    }
    Some(out)
}

fn collect_pattern_supply(
    g: &Grammar,
    table: TableId,
    id_width: Option<usize>,
    wide_strrep: Option<StrRepMatcher>,
    nodes: &[PatternNode],
    intern: &mut impl FnMut(Vec<u64>) -> u32,
    out: &mut Vec<u32>,
) -> bool {
    for node in nodes {
        match node {
            PatternNode::Context(ctx) => {
                let mut lanes = to_fst(g, &ctx_lanes(g, table, ctx));
                if let Some(w) = id_width {
                    if let NaturalClassKind::Segments(segs) =
                        &g.natural_classes[ctx.nat_class.0 as usize].kind
                    {
                        let bits = segs.iter().fold(0u64, |acc, cd| acc | (1u64 << cd.0));
                        push_id_lane(&mut lanes, w, bits);
                    }
                } else if wide_strrep.is_some() {
                    return false;
                }
                out.push(intern(lanes));
            }
            PatternNode::CharDef(cd) => {
                let t = &g.char_tables[table.0 as usize];
                if (cd.0 as usize) < t.len() && t.get(*cd).kind() == CharDefKind::Segment {
                    let mut lanes = to_fst(g, &cd_lanes(g, table, cd.0));
                    if let Some(w) = id_width {
                        push_id_lane(&mut lanes, w, 1u64 << cd.0);
                    } else if let Some(strrep) = wide_strrep {
                        strrep.constrain(&mut lanes, cd.0);
                    }
                    out.push(intern(lanes));
                }
            }
            PatternNode::Quantifier {
                max: Some(_),
                children,
                ..
            } => {
                if !collect_pattern_supply(g, table, id_width, wide_strrep, children, intern, out) {
                    return false;
                }
            }
            PatternNode::Quantifier { max: None, .. }
            | PatternNode::Segments { .. }
            | PatternNode::Anchor(_) => {}
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_featstruct::{FeatureStructBuilder, FeatureValue, SymbolBits};
    use pg_grammar_model::model::{
        AffixProcessRuleDef, AffixTemplateDef, AllomorphId, AllomorphOwner, LexEntryDef,
        MorphemeId, MorphemeInfo, MprId, PartRef, Pattern, ReduplicationHint, RootAllomorphDef,
        SegmentedText, SlotDef, TemplateId, TemplateSlotZone, VarTable,
    };

    const REACH_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ReachabilityTest</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech>
      <PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="t0">
      <Name>T0</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="c_a"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c_b"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c_c"><Representations><Representation>c</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="c_d"><Representations><Representation>d</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <Strata>
      <Stratum characterDefinitionTable="t0" morphologicalRuleOrder="unordered">
        <Name>S0</Name>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;

    #[test]
    fn reachability_dedups_many_constraints_and_matches_unfiltered_reference() {
        let mut g = pg_grammar::load(REACH_XML).expect("fixture grammar loads");
        let pos_feat = g.syn_features.pos;
        let mut n_builder = FeatureStructBuilder::new();
        n_builder.add(pos_feat, FeatureValue::Symbolic(SymbolBits(1)));
        let n_fs = g.fs_interner.intern(n_builder.build());
        let mut v_builder = FeatureStructBuilder::new();
        v_builder.add(pos_feat, FeatureValue::Symbolic(SymbolBits(2)));
        let v_fs = g.fs_interner.intern(v_builder.build());

        let seg_shape = |txt: &str| {
            let s = pg_grammar_model::segment::segment(&g.char_tables[0], txt).unwrap();
            SegmentedText {
                text: txt.into(),
                shape: s,
            }
        };
        let mk_morph = |key: &str| MorphemeInfo {
            xml_key: key.into(),
            source_msa_guid: None,
            source_msa_class: None,
            source_infl_type_guid: None,
            owner: None,
            morph_id: None,
            gloss: None,
            stratum: StratumId(0),
            properties: Vec::new(),
            co_occurrence: Vec::new(),
        };

        // Root with POS=N only (so POS=V affix rules are syntactically unreachable).
        let root_m = MorphemeId(0);
        g.morphemes.push(mk_morph("r0"));
        g.entries.push(LexEntryDef {
            authored_id: "r0".into(),
            source_guid: None,
            morpheme: root_m,
            family: None,
            syn_fs: n_fs,
            mpr: MprSet::EMPTY,
            partial_reason: None,
            lexeme_morph_type: None,
            allomorphs: vec![RootAllomorphDef {
                id: AllomorphId(0),
                xml_key: "r0_a".into(),
                shape: seg_shape("a"),
                is_bound: false,
                environments: Vec::new(),
                co_occurrence: Vec::new(),
                properties: Vec::new(),
                stem_name: None,
                is_pattern: false,
            }],
        });
        g.strata[0].entries.push(LexEntryId(0));
        g.allomorph_owners
            .push(AllomorphOwner::Root(LexEntryId(0), 0));

        let mut target_mpr = MprSet::EMPTY;
        target_mpr.insert(MprId(0));

        // 24 affix rules with heavy constraint duplication (cycling across a, b, c, d) and shared required_syn_fs.
        let segs = ["a", "b", "c", "d"];
        for i in 0..24u32 {
            let m = MorphemeId(i + 1);
            g.morphemes.push(mk_morph(&format!("aff_{i}")));
            let seg = segs[(i as usize) % segs.len()];
            let req_fs = if i < 20 { n_fs } else { v_fs };
            let out_mpr = if i == 2 || i == 18 {
                target_mpr.clone()
            } else {
                MprSet::EMPTY
            };
            let aid = AllomorphId(i + 1);
            let rule = AffixProcessRuleDef {
                morpheme: m,
                name: Some(format!("aff_{i}")),
                blockable: false,
                partial_reason: None,
                max_apps: 1,
                required_syn_fs: req_fs,
                out_syn_fs: n_fs,
                obligatory_features: Vec::new(),
                required_stem_name: None,
                is_template_rule: true,
                is_clitic_rule: None,
                allomorphs: vec![AffixAllomorphDef {
                    id: aid,
                    xml_key: format!("aff_{i}_0"),
                    environments: Vec::new(),
                    env_guids: Vec::new(),
                    co_occurrence: Vec::new(),
                    required_syn_fs: pg_featstruct::FsId(0),
                    vars: VarTable::default(),
                    required_mpr: MprSet::EMPTY,
                    excluded_mpr: MprSet::EMPTY,
                    out_mpr,
                    redup_hint: ReduplicationHint::Implicit,
                    lhs: vec![Pattern {
                        nodes: vec![PatternNode::Quantifier {
                            min: 0,
                            max: None,
                            children: Vec::new(),
                        }],
                    }],
                    rhs: vec![
                        OutputAction::Copy(PartRef::Input(0)),
                        OutputAction::InsertSegments {
                            table: TableId(0),
                            shape: seg_shape(seg),
                        },
                    ],
                    properties: Vec::new(),
                }],
            };
            g.mrules.push(MorphRuleDef::AffixProcess(rule));
            let mrid = MRuleId(i);
            g.strata[0].mrules.push(mrid);
            g.allomorph_owners.push(AllomorphOwner::Affix(mrid, 0));
        }

        // Non-final template holding all 24 affix rules so `allowed_rule_ids` genuinely exceeds 16.
        g.templates.push(AffixTemplateDef {
            source_guid: None,
            name: Some("tmpl_non_final".into()),
            is_final: false,
            required_syn_fs: pg_featstruct::FsId(0),
            slots: vec![SlotDef {
                source_guid: None,
                name: Some("slot0".into()),
                optional: true,
                zone: TemplateSlotZone::Suffix,
                rules: (0..24u32).map(MRuleId).collect(),
            }],
        });
        g.strata[0].templates.push(TemplateId(0));

        // cmp0 uses > 16 allowed rules; cmp1..3 are bare non-heads exercising root_syn_cache.
        let mk_compound =
            |xml_id: &str, inflect_before: bool, nh_fs: FsId, nh_mpr: MprSet| CompoundingRuleDef {
                xml_id: xml_id.into(),
                source_guid: None,
                name: Some(xml_id.into()),
                blockable: false,
                max_apps: 1,
                inflect_before_compounding: inflect_before,
                derive_before_compounding: false,
                require_affixed_non_head: false,
                head_required_syn_fs: n_fs,
                non_head_required_syn_fs: nh_fs,
                out_syn_fs: n_fs,
                head_prod_restrictions_mpr: MprSet::EMPTY,
                non_head_prod_restrictions_mpr: nh_mpr,
                output_prod_restrictions_mpr: MprSet::EMPTY,
                obligatory_features: Vec::new(),
                subrules: Vec::new(),
            };
        let cmp0 = mk_compound("cmp0", true, v_fs, target_mpr.clone());
        let cmp0_allowed = allowed_rule_ids(&g, &cmp0, StratumId(0));
        assert!(
            cmp0_allowed.len() > 16,
            "expected > 16 allowed rules, got {}",
            cmp0_allowed.len()
        );
        for (idx, def) in [
            cmp0,
            mk_compound("cmp1", false, v_fs, MprSet::EMPTY),
            mk_compound("cmp2", false, n_fs, MprSet::EMPTY),
            mk_compound("cmp3", false, v_fs, MprSet::EMPTY),
        ]
        .into_iter()
        .enumerate()
        {
            g.mrules.push(MorphRuleDef::Compounding(def));
            g.strata[0].mrules.push(MRuleId(24 + idx as u32));
        }

        let cache = crate::cache::RuleCache::build(&g);
        let tables = OwningTables::build(&g);
        let reach = RuleReachability::build(&g, cache.allomorphs(), &tables);
        let sr = &reach.strata[0];

        // Deduplicated constraints table has no duplicates (4 distinct segments at most).
        let mut seen = FxHashSet::default();
        for c in &sr.constraints {
            assert!(seen.insert(c), "duplicate constraint lane found");
        }
        assert_eq!(sr.constraints.len(), 4);

        // Verify cmp0's real `RuleReachability::build` result used > 16 allowed rules for both syn and mpr.
        let cmp0_entry = &sr.rules[24];
        assert!(!cmp0_entry.nh_syn_ok_by_root);
        assert!(cmp0_entry.nh_syn_enablers.is_empty());
        assert!(!cmp0_entry.nh_mpr_ok_by_root);
        assert_eq!(cmp0_entry.nh_mpr_enablers.as_slice(), &[2, 18]);
        // Verify bare non-head root_syn_cache entries (miss, hit, cached miss).
        assert!(!sr.rules[25].nh_syn_ok_by_root);
        assert!(sr.rules[26].nh_syn_ok_by_root);
        assert!(!sr.rules[27].nh_syn_ok_by_root);

        // Verify dead_rules for shape "ab" with allow_syn_mpr false vs true.
        let shape_ab = pg_grammar_model::segment::segment(&g.char_tables[0], "ab").unwrap();
        let dead_seg = reach.dead_rules(&g, StratumId(0), &shape_ab, false);
        for i in 0..24u32 {
            let expects_dead = (i as usize) % 4 >= 2; // 'c' and 'd' absent from "ab"
            assert_eq!(dead_seg.is_dead(MRuleId(i)), expects_dead, "seg rule {i}");
        }
        let dead_syn = reach.dead_rules(&g, StratumId(0), &shape_ab, true);
        for i in 0..24u32 {
            let expects_dead = (i as usize) % 4 >= 2 || i >= 20; // rules 20..24 require unreachable POS=V
            assert_eq!(dead_syn.is_dead(MRuleId(i)), expects_dead, "syn rule {i}");
        }

        // Verify order parity for > 16 allowed rules and empty-stratum handling.
        let rule_ids: Vec<MRuleId> = (0..28u32).map(MRuleId).collect();
        let index_of: FxHashMap<MRuleId, usize> = rule_ids
            .iter()
            .enumerate()
            .map(|(i, &id)| (id, i))
            .collect();
        let allowed_20: Vec<MRuleId> = (0..20u32).rev().map(MRuleId).collect();
        let (ok, enablers) =
            syn_enablers_for(&g, n_fs, &[], &[], &rule_ids, &index_of, Some(&allowed_20));
        assert!(!ok);
        let expected: SmallVec<[usize; 2]> = rule_ids
            .iter()
            .filter(|id| allowed_20.contains(id))
            .map(|id| index_of[id])
            .collect();
        assert_eq!(enablers, expected);

        let (mpr_ok, mpr_enablers) = mpr_enablers_for(
            &g,
            &target_mpr,
            &MprSet::EMPTY,
            &[],
            &rule_ids,
            &index_of,
            Some(&allowed_20),
        );
        assert!(!mpr_ok);
        assert_eq!(mpr_enablers.as_slice(), &[2, 18]);

        assert_eq!(
            syn_enablers_for(&g, n_fs, &[], &[], &[], &index_of, Some(&allowed_20)),
            (false, SmallVec::new())
        );
        assert_eq!(
            mpr_enablers_for(
                &g,
                &target_mpr,
                &MprSet::EMPTY,
                &[],
                &[],
                &index_of,
                Some(&allowed_20)
            ),
            (false, SmallVec::new())
        );
    }
}
