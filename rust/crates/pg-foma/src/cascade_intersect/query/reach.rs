//! Reachability marks (`Direct(target) ∪ EnteringRules(target)`) for `template`, `slot`, and `category` queries.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use pg_featstruct::{
    is_unifiable, priority_union, unify, FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue,
    FsId, SymbolBits,
};
use pg_grammar::chardef::{CharDefId, CharDefKind};
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, MprGroup, MprGroupOutput, MprSet,
    PhonRuleDef, StemNameId, SynFeatureKind, TemplateId,
};

use super::super::head_class::{mention, project, CLOSURE_CAP};
use super::super::zone::{classify, AlloShape};

/// Indices in `g.templates` whose `source_guid` equals `id`.
pub(super) fn template_matches(g: &Grammar, id: &str) -> Vec<usize> {
    g.templates
        .iter()
        .enumerate()
        .filter(|(_, t)| t.source_guid.as_deref() == Some(id))
        .map(|(i, _)| i)
        .collect()
}

/// Distinct template indices hosting a slot with `source_guid == id`, and the matched slot count.
pub(super) fn slot_matches(g: &Grammar, id: &str) -> (Vec<usize>, usize) {
    let mut templates = Vec::new();
    let mut matched = 0usize;
    for (ti, t) in g.templates.iter().enumerate() {
        let count = t
            .slots
            .iter()
            .filter(|s| s.source_guid.as_deref() == Some(id))
            .count();
        if count > 0 {
            templates.push(ti);
            matched += count;
        }
    }
    (templates, matched)
}

/// The POS bitmask (including all descendant sub-POSes) and matched symbol count for `id`.
pub(super) fn pos_bits(g: &Grammar, id: &str) -> Option<(SymbolBits, usize)> {
    let pos_info = g.syn_features.pos_info();
    let mut matched = 0usize;
    let mut bits = BTreeSet::new();
    for info in pos_info {
        if info.guid.as_deref() == Some(id) || info.id == id {
            matched += 1;
            bits.insert(info.bit);
        }
    }
    if matched > 0 {
        loop {
            let before = bits.len();
            for info in pos_info {
                if info.parent_bit.is_some_and(|pb| bits.contains(&pb)) {
                    bits.insert(info.bit);
                }
            }
            if bits.len() == before {
                break;
            }
        }
        return Some((bits_from_indices(&bits), matched));
    }

    // Fallback if symbols were appended directly to `syn_features.features[pos]` without `pos_info`.
    let pos_feat = g.syn_features.features.get(g.syn_features.pos.0 as usize)?;
    if let SynFeatureKind::Symbolic { symbols, .. } = &pos_feat.kind {
        for (idx, (sym_id, _)) in symbols.iter().enumerate() {
            if sym_id == id {
                matched += 1;
                bits.insert(idx as u32);
            }
        }
    }
    (matched > 0).then(|| (bits_from_indices(&bits), matched))
}

pub(super) fn pos_matches(g: &Grammar, id: &str) -> usize {
    pos_bits(g, id).map_or(0, |(_, matched)| matched)
}

fn bits_from_indices(indices: &BTreeSet<u32>) -> SymbolBits {
    let mut mask = 0u64;
    for &b in indices {
        if b < 64 {
            mask |= 1u64 << b;
        }
    }
    SymbolBits(mask)
}

/// Resolves a list of template indices to `(entries, rules)` via `Direct(t) ∪ EnteringRules(t)`.
pub(super) fn resolve_templates(g: &Grammar, template_indices: &[usize]) -> (Vec<u32>, Vec<u32>) {
    resolve_templates_capped(g, template_indices, CLOSURE_CAP)
}

pub(super) fn resolve_templates_capped(
    g: &Grammar,
    template_indices: &[usize],
    cap: usize,
) -> (Vec<u32>, Vec<u32>) {
    let mut entries = BTreeSet::new();
    let mut rules = BTreeSet::new();
    for &ti in template_indices {
        let Some(max_si) = g
            .strata
            .iter()
            .enumerate()
            .filter(|(_, s)| s.templates.contains(&TemplateId(ti as u32)))
            .map(|(si, _)| si)
            .max()
        else {
            continue;
        };
        let target = g.fs_interner.get(g.templates[ti].required_syn_fs);
        let (e, r, _) = reach_target_capped(g, max_si, target, cap);
        entries.extend(e);
        rules.extend(r);
    }
    (entries.into_iter().collect(), rules.into_iter().collect())
}

/// Resolves a POS bitmask (self + descendants) to `(entries, rules, phons)`.
pub(super) fn resolve_category(
    g: &Grammar,
    pos_bits: SymbolBits,
) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    resolve_category_capped(g, pos_bits, CLOSURE_CAP)
}

pub(super) fn resolve_category_capped(
    g: &Grammar,
    pos_bits: SymbolBits,
    cap: usize,
) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let mut b = FeatureStructBuilder::new();
    b.add(g.syn_features.pos, FeatureValue::Symbolic(pos_bits));
    let target = b.build();

    let (entries, mut rules, _) = if g.strata.is_empty() {
        (BTreeSet::new(), BTreeSet::new(), false)
    } else {
        reach_target_capped(g, g.strata.len() - 1, &target, cap)
    };

    // Mark rules whose own requirement only admits this category (catches `StemWithoutCategory` and category deletion without widening to ancestors).
    for (ri, r) in g.mrules.iter().enumerate() {
        let hit = match r {
            MorphRuleDef::AffixProcess(a) => {
                pos_subset_of(g, g.fs_interner.get(a.required_syn_fs), pos_bits)
                    || a.allomorphs
                        .iter()
                        .any(|x| pos_subset_of(g, g.fs_interner.get(x.required_syn_fs), pos_bits))
                    || a.required_stem_name.is_some_and(|sn| {
                        g.stem_names[sn.0 as usize]
                            .regions
                            .iter()
                            .any(|&reg| pos_subset_of(g, g.fs_interner.get(reg), pos_bits))
                    })
            }
            MorphRuleDef::Realizational(a) => {
                pos_subset_of(g, g.fs_interner.get(a.required_syn_fs), pos_bits)
                    || a.allomorphs
                        .iter()
                        .any(|x| pos_subset_of(g, g.fs_interner.get(x.required_syn_fs), pos_bits))
            }
            MorphRuleDef::Compounding(c) => {
                pos_subset_of(g, g.fs_interner.get(c.head_required_syn_fs), pos_bits)
                    || pos_subset_of(g, g.fs_interner.get(c.non_head_required_syn_fs), pos_bits)
            }
        };
        if hit {
            rules.insert(ri as u32);
        }
    }

    let mut phons = BTreeSet::new();
    for (pi, pr) in g.prules.iter().enumerate() {
        if let PhonRuleDef::Rewrite(rw) = pr {
            if rw.subrules.iter().any(|s| {
                s.required_pos
                    .is_some_and(|bits| bits.0 != 0 && (bits.0 & !pos_bits.0) == 0)
            }) {
                phons.insert(pi as u32);
            }
        }
    }

    (
        entries.into_iter().collect(),
        rules.into_iter().collect(),
        phons.into_iter().collect(),
    )
}

fn pos_subset_of(g: &Grammar, fs: &FeatureStruct, pos_bits: SymbolBits) -> bool {
    match fs.get(g.syn_features.pos) {
        Some(FeatureValue::Symbolic(bits)) => bits.0 != 0 && (bits.0 & !pos_bits.0) == 0,
        _ => false,
    }
}

fn rule_syn_fs(r: &MorphRuleDef) -> (FsId, FsId) {
    match r {
        MorphRuleDef::AffixProcess(a) => (a.required_syn_fs, a.out_syn_fs),
        MorphRuleDef::Realizational(a) => (a.required_syn_fs, a.real_fs),
        MorphRuleDef::Compounding(c) => (c.head_required_syn_fs, c.out_syn_fs),
    }
}

fn eligible_through_stratum(g: &Grammar, max_si: usize) -> (Vec<bool>, BTreeSet<u32>) {
    let mut eligible_entry = vec![false; g.entries.len()];
    for (ei, e) in g.entries.iter().enumerate() {
        if (g.morphemes[e.morpheme.0 as usize].stratum.0 as usize) <= max_si {
            eligible_entry[ei] = true;
        }
    }
    for sd in &g.strata[..=max_si] {
        for &eid in &sd.entries {
            if let Some(slot) = eligible_entry.get_mut(eid.0 as usize) {
                *slot = true;
            }
        }
    }

    let mut eligible_rules = BTreeSet::new();
    for sd in &g.strata[..=max_si] {
        for &rid in &sd.mrules {
            eligible_rules.insert(rid.0);
        }
        for &tid in &sd.templates {
            for slot in &g.templates[tid.0 as usize].slots {
                for &rid in &slot.rules {
                    eligible_rules.insert(rid.0);
                }
            }
        }
    }
    (eligible_entry, eligible_rules)
}

/// Computes `Direct(target) ∪ EnteringRules(target)` up through stratum `max_si`.
pub(super) fn reach_target_capped(
    g: &Grammar,
    max_si: usize,
    target: &FeatureStruct,
    cap: usize,
) -> (BTreeSet<u32>, BTreeSet<u32>, bool) {
    let (eligible_entry, eligible_rules) = eligible_through_stratum(g, max_si);

    let mut gates = BTreeSet::new();
    mention(target, &mut gates);
    for &ri in &eligible_rules {
        let (req_id, _) = rule_syn_fs(&g.mrules[ri as usize]);
        mention(g.fs_interner.get(req_id), &mut gates);
    }

    let proj = |id| project(g.fs_interner.get(id), &gates);
    let mut steps: Vec<(u32, FeatureStruct, FeatureStruct)> = Vec::new();
    for &ri in &eligible_rules {
        let (req_id, out_id) = rule_syn_fs(&g.mrules[ri as usize]);
        let req = proj(req_id);
        let out = proj(out_id);
        if !req.is_empty() || !out.is_empty() {
            steps.push((ri, req, out));
        }
    }

    let mut direct = BTreeSet::new();
    let mut seen: HashSet<FeatureStruct> = HashSet::new();
    let mut todo: Vec<FeatureStruct> = Vec::new();
    for (ei, e) in g.entries.iter().enumerate() {
        if !eligible_entry[ei] {
            continue;
        }
        let fs = g.fs_interner.get(e.syn_fs);
        if is_unifiable(target, fs) {
            direct.insert(ei as u32);
        }
        let start = project(fs, &gates);
        if seen.insert(start.clone()) {
            todo.push(start);
        }
    }

    let mut entering = BTreeSet::new();
    if seen.len() > cap {
        fallback_entering(target, &steps, &mut entering);
        return (direct, entering, true);
    }

    while let Some(f) = todo.pop() {
        let f_in_target = is_unifiable(target, &f);
        for (ri, req, out) in &steps {
            if !is_unifiable(req, &f) {
                continue;
            }
            let Some(u) = unify(req, &f) else {
                continue;
            };
            let next = priority_union(&u, out);
            if !f_in_target && is_unifiable(target, &next) {
                entering.insert(*ri);
            }
            if !seen.contains(&next) {
                if seen.len() >= cap {
                    fallback_entering(target, &steps, &mut entering);
                    return (direct, entering, true);
                }
                seen.insert(next.clone());
                todo.push(next);
            }
        }
    }

    (direct, entering, false)
}

/// Sound fallback when the closure hits `cap`: mark every rule whose `out` writes a unifiable value on a path of `target`.
fn fallback_entering(
    target: &FeatureStruct,
    steps: &[(u32, FeatureStruct, FeatureStruct)],
    entering: &mut BTreeSet<u32>,
) {
    for (ri, _, out) in steps {
        if overwrites_any_target_path(target, out) && is_unifiable(target, out) {
            entering.insert(*ri);
        }
    }
}

fn overwrites_any_target_path(target: &FeatureStruct, out: &FeatureStruct) -> bool {
    for (f, tv) in target.entries() {
        let Some(ov) = out.get(*f) else {
            continue;
        };
        match (tv, ov) {
            (FeatureValue::Complex(tc), FeatureValue::Complex(oc)) => {
                if overwrites_any_target_path(tc, oc) {
                    return true;
                }
            }
            _ => return true,
        }
    }
    false
}

/// Whether `r` is an `AffixProcess` or `Realizational` rule whose allomorphs only emit empty/boundary tokens (so `Zone` + `Repr` let `r` match `eps -> eps` on every word).
pub(super) fn is_null_rule(g: &Grammar, r: &MorphRuleDef) -> bool {
    let Some(allos) = r.affix_allomorphs() else {
        return false;
    };
    let all_boundary = |tokens: &[u32]| match g.char_tables.first() {
        Some(table) => tokens
            .iter()
            .all(|&cd| table.get(CharDefId(cd)).kind() == CharDefKind::Boundary),
        None => tokens.is_empty(),
    };
    allos.iter().all(|a| {
        matches!(
            classify(a),
            AlloShape::Edge { pre, suf } if all_boundary(&pre) && all_boundary(&suf)
        )
    })
}

/// Narrowed `(entries, rules)` replacing `Tag::rule(ri)` for a null-only rule, or `None` when `Direct` covers all entries.
pub(super) fn resolve_null_rule(g: &Grammar, ri: u32) -> Option<(BTreeSet<u32>, BTreeSet<u32>)> {
    resolve_null_rule_capped(g, ri, CLOSURE_CAP)
}

pub(super) fn resolve_null_rule_capped(
    g: &Grammar,
    ri: u32,
    cap: usize,
) -> Option<(BTreeSet<u32>, BTreeSet<u32>)> {
    let mut entries = BTreeSet::new();
    let mut rules = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![ri];
    visited.insert(ri);

    while let Some(cur) = stack.pop() {
        let (direct, entering, _) = reach_rule_capped(g, cur, cap);
        if direct.len() >= g.entries.len() {
            return None;
        }
        entries.extend(direct);
        if entries.len() >= g.entries.len() {
            return None;
        }
        for r_enter in entering {
            if is_null_rule(g, &g.mrules[r_enter as usize]) {
                // Any cycle back into `visited` must have entered `visited` from a root or non-null rule first.
                if visited.insert(r_enter) {
                    stack.push(r_enter);
                }
            } else {
                rules.insert(r_enter);
            }
        }
    }

    Some((entries, rules))
}

fn max_rule_stratum(g: &Grammar, ri: u32) -> Option<usize> {
    let rid = MRuleId(ri);
    g.strata
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            s.mrules.contains(&rid)
                || s.templates.iter().any(|&tid| {
                    g.templates[tid.0 as usize]
                        .slots
                        .iter()
                        .any(|slot| slot.rules.contains(&rid))
                })
        })
        .map(|(si, _)| si)
        .max()
}

fn rule_target_spec(r: &MorphRuleDef) -> Option<(FsId, Option<StemNameId>, &[AffixAllomorphDef])> {
    match r {
        MorphRuleDef::AffixProcess(a) => {
            Some((a.required_syn_fs, a.required_stem_name, &a.allomorphs))
        }
        MorphRuleDef::Realizational(a) => Some((a.required_syn_fs, None, &a.allomorphs)),
        MorphRuleDef::Compounding(_) => None,
    }
}

#[derive(Clone, PartialEq, Eq)]
struct MprStep {
    head_prod: MprSet,
    req: MprSet,
    excl: MprSet,
    out1: MprSet,
    out2: MprSet,
}

struct RuleStep {
    ri: u32,
    req_syn: FeatureStruct,
    out_syn: FeatureStruct,
    mpr_steps: Vec<MprStep>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum PathMask {
    #[default]
    Empty,
    Leaf,
    Complex(BTreeMap<FeatId, PathMask>),
}

impl PathMask {
    fn insert_fs(&mut self, fs: &FeatureStruct) -> bool {
        if matches!(self, PathMask::Leaf) || fs.entries().is_empty() {
            return false;
        }
        if matches!(self, PathMask::Empty) {
            *self = PathMask::Complex(BTreeMap::new());
        }
        let PathMask::Complex(map) = self else {
            return false;
        };
        let mut changed = false;
        for (f, v) in fs.entries() {
            match v {
                FeatureValue::Symbolic(_) => {
                    let slot = map.entry(*f).or_insert(PathMask::Empty);
                    if !matches!(slot, PathMask::Leaf) {
                        *slot = PathMask::Leaf;
                        changed = true;
                    }
                }
                FeatureValue::Complex(inner) => {
                    let slot = map.entry(*f).or_insert(PathMask::Empty);
                    if slot.insert_fs(inner) {
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    fn overlaps_fs(&self, fs: &FeatureStruct) -> bool {
        match self {
            PathMask::Empty => false,
            PathMask::Leaf => !fs.entries().is_empty(),
            PathMask::Complex(map) => fs.entries().iter().any(|(f, v)| match (map.get(f), v) {
                (Some(sub), FeatureValue::Complex(inner)) => sub.overlaps_fs(inner),
                (Some(_), FeatureValue::Symbolic(_)) => true,
                (None, _) => false,
            }),
        }
    }

    fn project_fs(&self, fs: &FeatureStruct) -> FeatureStruct {
        match self {
            PathMask::Empty => FeatureStruct::EMPTY,
            PathMask::Leaf => fs.clone(),
            PathMask::Complex(map) => {
                let mut b = FeatureStructBuilder::new();
                for (f, v) in fs.entries() {
                    let Some(sub) = map.get(f) else {
                        continue;
                    };
                    match (sub, v) {
                        (PathMask::Leaf, _) | (PathMask::Complex(_), FeatureValue::Symbolic(_)) => {
                            b.add(*f, v.clone());
                        }
                        (PathMask::Complex(_), FeatureValue::Complex(inner)) => {
                            b.add(*f, FeatureValue::Complex(sub.project_fs(inner)));
                        }
                        (PathMask::Empty, _) => {}
                    }
                }
                b.build()
            }
        }
    }
}

fn close_mpr_groups(groups: &[MprGroup], gates: &mut MprSet) -> bool {
    let mut any_added = false;
    loop {
        let mut changed = false;
        for group in groups {
            if group.members.overlaps(gates) && !group.members.is_subset_of(gates) {
                *gates = gates.union(&group.members);
                changed = true;
                any_added = true;
            }
        }
        if !changed {
            break;
        }
    }
    any_added
}

fn collect_target_mpr_gates(g: &Grammar, target_allos: &[AffixAllomorphDef]) -> MprSet {
    let mut gates = MprSet::EMPTY;
    for a in target_allos {
        gates = gates.union(&a.required_mpr).union(&a.excluded_mpr);
    }
    close_mpr_groups(&g.mpr_groups, &mut gates);
    gates
}

fn rule_mpr_overlaps(r: &MorphRuleDef, gates: &MprSet) -> bool {
    if gates.is_empty() {
        return false;
    }
    match r {
        MorphRuleDef::AffixProcess(a) => {
            a.allomorphs.iter().any(|allo| allo.out_mpr.overlaps(gates))
        }
        MorphRuleDef::Realizational(_) => false,
        MorphRuleDef::Compounding(c) => {
            c.output_prod_restrictions_mpr.overlaps(gates)
                || c.subrules.iter().any(|sr| sr.out_mpr.overlaps(gates))
        }
    }
}

fn add_rule_mpr_gates(g: &Grammar, r: &MorphRuleDef, gates: &mut MprSet) -> bool {
    let before = gates.clone();
    match r {
        MorphRuleDef::AffixProcess(a) => {
            for allo in &a.allomorphs {
                *gates = gates.union(&allo.required_mpr).union(&allo.excluded_mpr);
            }
        }
        MorphRuleDef::Realizational(a) => {
            for allo in &a.allomorphs {
                *gates = gates.union(&allo.required_mpr).union(&allo.excluded_mpr);
            }
        }
        MorphRuleDef::Compounding(c) => {
            *gates = gates.union(&c.head_prod_restrictions_mpr);
            for sr in &c.subrules {
                *gates = gates.union(&sr.required_mpr).union(&sr.excluded_mpr);
            }
        }
    }
    close_mpr_groups(&g.mpr_groups, gates);
    *gates != before
}

fn build_rule_steps(
    g: &Grammar,
    active_rules: &BTreeSet<u32>,
    mask_syn: &PathMask,
    gates_mpr: &MprSet,
) -> Vec<RuleStep> {
    let mut steps = Vec::new();
    for &ri in active_rules {
        let r = &g.mrules[ri as usize];
        let (req_id, out_id) = rule_syn_fs(r);
        let req_syn = mask_syn.project_fs(g.fs_interner.get(req_id));
        let out_syn = mask_syn.project_fs(g.fs_interner.get(out_id));
        let mut mpr_steps: Vec<MprStep> = Vec::new();
        let mut push_mpr = |ms: MprStep| {
            if !mpr_steps.contains(&ms) {
                mpr_steps.push(ms);
            }
        };
        match r {
            MorphRuleDef::AffixProcess(a) => {
                for allo in &a.allomorphs {
                    push_mpr(MprStep {
                        head_prod: MprSet::EMPTY,
                        req: allo.required_mpr.clone(),
                        excl: allo.excluded_mpr.clone(),
                        out1: allo.out_mpr.intersection(gates_mpr),
                        out2: MprSet::EMPTY,
                    });
                }
            }
            MorphRuleDef::Realizational(a) => {
                // Realizational rules ignore `out_mpr` during synthesis (`synthesis_realizational.rs`).
                for allo in &a.allomorphs {
                    push_mpr(MprStep {
                        head_prod: MprSet::EMPTY,
                        req: allo.required_mpr.clone(),
                        excl: allo.excluded_mpr.clone(),
                        out1: MprSet::EMPTY,
                        out2: MprSet::EMPTY,
                    });
                }
            }
            MorphRuleDef::Compounding(c) => {
                let out2 = c.output_prod_restrictions_mpr.intersection(gates_mpr);
                for sr in &c.subrules {
                    push_mpr(MprStep {
                        head_prod: c.head_prod_restrictions_mpr.clone(),
                        req: sr.required_mpr.clone(),
                        excl: sr.excluded_mpr.clone(),
                        out1: sr.out_mpr.intersection(gates_mpr),
                        out2: out2.clone(),
                    });
                }
            }
        }
        if mpr_steps.is_empty() {
            continue;
        }
        if !req_syn.is_empty()
            || !out_syn.is_empty()
            || mpr_steps
                .iter()
                .any(|m| !m.out1.is_empty() || !m.out2.is_empty())
        {
            steps.push(RuleStep {
                ri,
                req_syn,
                out_syn,
                mpr_steps,
            });
        }
    }
    steps
}

/// Computes `Direct(r) ∪ EnteringRules(r)` for affix/realizational rule `ri` over `(syn, mpr)` up through `max_rule_stratum(ri)`.
pub(super) fn reach_rule_capped(
    g: &Grammar,
    ri: u32,
    cap: usize,
) -> (BTreeSet<u32>, BTreeSet<u32>, bool) {
    let Some((target_syn_id, required_stem_name, target_allos)) =
        rule_target_spec(&g.mrules[ri as usize])
    else {
        return (BTreeSet::new(), BTreeSet::new(), false);
    };
    let Some(max_si) = max_rule_stratum(g, ri) else {
        return (BTreeSet::new(), BTreeSet::new(), false);
    };
    if target_allos.is_empty() {
        return (BTreeSet::new(), BTreeSet::new(), false);
    }

    let (eligible_entry, eligible_rules) = eligible_through_stratum(g, max_si);
    let target_syn_full = g.fs_interner.get(target_syn_id);
    let mut mask_syn = PathMask::Empty;
    mask_syn.insert_fs(target_syn_full);
    let mut gates_mpr = collect_target_mpr_gates(g, target_allos);

    // Backward slice: only rules that can alter `mask_syn` or `gates_mpr` can enter target or unlock entering rules.
    let mut active_rules = BTreeSet::new();
    loop {
        let mut changed = false;
        for &cand in &eligible_rules {
            let r = &g.mrules[cand as usize];
            let (req_id, out_id) = rule_syn_fs(r);
            if !mask_syn.overlaps_fs(g.fs_interner.get(out_id)) && !rule_mpr_overlaps(r, &gates_mpr)
            {
                continue;
            }
            if active_rules.insert(cand) {
                changed = true;
            }
            if mask_syn.insert_fs(g.fs_interner.get(req_id)) {
                changed = true;
            }
            if add_rule_mpr_gates(g, r, &mut gates_mpr) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let target_syn = mask_syn.project_fs(target_syn_full);
    let mut target_mpr_gates: Vec<(MprSet, MprSet)> = Vec::new();
    for allo in target_allos {
        let pair = (allo.required_mpr.clone(), allo.excluded_mpr.clone());
        if !target_mpr_gates.contains(&pair) {
            target_mpr_gates.push(pair);
        }
    }
    let in_target = |syn: &FeatureStruct, mpr: &MprSet| {
        is_unifiable(&target_syn, syn)
            && target_mpr_gates
                .iter()
                .any(|(req, excl)| g.mpr_group_ok(req, excl, mpr))
    };

    let steps = build_rule_steps(g, &active_rules, &mask_syn, &gates_mpr);

    let mut direct = BTreeSet::new();
    let mut seen: HashSet<(FeatureStruct, MprSet)> = HashSet::new();
    let mut todo: Vec<(FeatureStruct, MprSet)> = Vec::new();
    for (ei, e) in g.entries.iter().enumerate() {
        if !eligible_entry[ei] {
            continue;
        }
        // `root_allomorph` is preserved across affixes and head-compounding (`families` is refused by `build_cascade`).
        if let Some(sn) = required_stem_name {
            if !e.allomorphs.iter().any(|a| a.stem_name == Some(sn)) {
                continue;
            }
        }
        let fs = g.fs_interner.get(e.syn_fs);
        if is_unifiable(target_syn_full, fs)
            && target_mpr_gates
                .iter()
                .any(|(req, excl)| g.mpr_group_ok(req, excl, &e.mpr))
        {
            direct.insert(ei as u32);
        }
        let start = (mask_syn.project_fs(fs), e.mpr.intersection(&gates_mpr));
        if seen.insert(start.clone()) {
            todo.push(start);
        }
    }

    let mut entering = BTreeSet::new();
    if seen.len() > cap {
        fallback_entering_rule(g, &target_syn, &target_mpr_gates, &steps, &mut entering);
        return (direct, entering, true);
    }

    while let Some((syn, mpr)) = todo.pop() {
        let f_in_target = in_target(&syn, &mpr);
        for step in &steps {
            if !is_unifiable(&step.req_syn, &syn) {
                continue;
            }
            let Some(u) = unify(&step.req_syn, &syn) else {
                continue;
            };
            let next_syn = priority_union(&u, &step.out_syn);
            for mstep in &step.mpr_steps {
                if !mstep.head_prod.compound_match(&mpr)
                    || !g.mpr_group_ok(&mstep.req, &mstep.excl, &mpr)
                {
                    continue;
                }
                let next_mpr = if mstep.out1.is_empty() && mstep.out2.is_empty() {
                    mpr.clone()
                } else {
                    let mid = g.mpr_add_output(&mpr, &mstep.out1);
                    g.mpr_add_output(&mid, &mstep.out2)
                };
                if !f_in_target && in_target(&next_syn, &next_mpr) {
                    entering.insert(step.ri);
                }
                let next_state = (next_syn.clone(), next_mpr);
                if !seen.contains(&next_state) {
                    if seen.len() >= cap {
                        fallback_entering_rule(
                            g,
                            &target_syn,
                            &target_mpr_gates,
                            &steps,
                            &mut entering,
                        );
                        return (direct, entering, true);
                    }
                    seen.insert(next_state.clone());
                    todo.push(next_state);
                }
            }
        }
    }

    (direct, entering, false)
}

fn overwrites_excluded(groups: &[MprGroup], out: &MprSet, excl: &MprSet) -> bool {
    if out.is_empty() || excl.is_empty() {
        return false;
    }
    groups.iter().any(|group| {
        group.output == MprGroupOutput::Overwrite
            && group.members.overlaps(out)
            && group.members.difference(out).overlaps(excl)
    })
}

/// Sound fallback when the rule closure hits `cap`: mark every rule that writes a unifiable target syn path, adds a target required MPR bit, or overwrites an excluded MPR bit.
fn fallback_entering_rule(
    g: &Grammar,
    target_syn: &FeatureStruct,
    target_mpr_gates: &[(MprSet, MprSet)],
    steps: &[RuleStep],
    entering: &mut BTreeSet<u32>,
) {
    if target_mpr_gates.is_empty() {
        return;
    }
    for step in steps {
        if !is_unifiable(target_syn, &step.out_syn) {
            continue;
        }
        if overwrites_any_target_path(target_syn, &step.out_syn) {
            entering.insert(step.ri);
            continue;
        }
        let mpr_enters = step.mpr_steps.iter().any(|mstep| {
            let eff_out = if mstep.out2.is_empty() {
                mstep.out1.clone()
            } else {
                g.mpr_add_output(&mstep.out1, &mstep.out2)
            };
            target_mpr_gates.iter().any(|(t_req, t_excl)| {
                g.mpr_group_ok(&MprSet::EMPTY, t_excl, &eff_out)
                    && (eff_out.overlaps(t_req)
                        || overwrites_excluded(&g.mpr_groups, &mstep.out1, t_excl)
                        || overwrites_excluded(&g.mpr_groups, &mstep.out2, t_excl))
            })
        });
        if mpr_enters {
            entering.insert(step.ri);
        }
    }
}
