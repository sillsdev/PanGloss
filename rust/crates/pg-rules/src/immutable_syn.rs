//! Immutable syntactic feature paths and projected `AffixAllomorphDef::required_syn_fs` gates.
//!
//! A syntactic feature path is immutable when no morphological rule's `required_syn_fs`,
//! `out_syn_fs`, `real_fs`, or `head_required_syn_fs` touches it, and no stem family's entries
//! disagree on it. Because synthesis cannot add, narrow, overwrite, or remove such a path, the
//! final validity check `subsumes(allo.required_syn_fs, &word.syn_fs)` can succeed only if the
//! root's own `syn_fs` is subsumed by the immutable projection of `allo.required_syn_fs`.

use pg_featstruct::{FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue};
use pg_grammar_model::chardef::CharDefKind;
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, Grammar, MRuleId, MorphRuleDef, NaturalClassKind, OutputAction,
    Pattern, PatternNode, PhonRuleDef, TableId,
};

/// Syntactic feature paths that some rule or family swap can add, narrow, overwrite, or remove.
#[derive(Default)]
struct MutablePaths {
    whole: bool,
    children: Vec<(FeatId, MutablePaths)>,
}

impl MutablePaths {
    fn child_mut(&mut self, feat: FeatId) -> &mut MutablePaths {
        match self.children.binary_search_by_key(&feat, |(f, _)| *f) {
            Ok(i) => &mut self.children[i].1,
            Err(i) => {
                self.children.insert(i, (feat, MutablePaths::default()));
                &mut self.children[i].1
            }
        }
    }

    fn child(&self, feat: FeatId) -> Option<&MutablePaths> {
        self.children
            .binary_search_by_key(&feat, |(f, _)| *f)
            .ok()
            .map(|i| &self.children[i].1)
    }

    fn mark_fs(&mut self, fs: &FeatureStruct) {
        if self.whole || fs.is_empty() {
            return;
        }
        for (feat, val) in fs.entries() {
            self.child_mut(*feat).mark_value(val);
        }
    }

    fn mark_value(&mut self, val: &FeatureValue) {
        if self.whole {
            return;
        }
        match val {
            FeatureValue::Symbolic(_) => self.whole = true,
            FeatureValue::Complex(sub) => self.mark_fs(sub),
        }
    }

    /// Marks every path where `a` and `b` differ, including paths present on only one side.
    fn mark_fs_diff(&mut self, a: &FeatureStruct, b: &FeatureStruct) {
        if self.whole || a == b {
            return;
        }
        let ae = a.entries();
        let be = b.entries();
        let (mut i, mut j) = (0usize, 0usize);
        while i < ae.len() || j < be.len() {
            match (ae.get(i), be.get(j)) {
                (Some((fa, va)), Some((fb, vb))) => match fa.cmp(fb) {
                    std::cmp::Ordering::Less => {
                        self.child_mut(*fa).mark_value(va);
                        i += 1;
                    }
                    std::cmp::Ordering::Greater => {
                        self.child_mut(*fb).mark_value(vb);
                        j += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        if va != vb {
                            match (va, vb) {
                                (FeatureValue::Complex(ca), FeatureValue::Complex(cb)) => {
                                    self.child_mut(*fa).mark_fs_diff(ca, cb);
                                }
                                _ => self.child_mut(*fa).whole = true,
                            }
                        }
                        i += 1;
                        j += 1;
                    }
                },
                (Some((fa, va)), None) => {
                    self.child_mut(*fa).mark_value(va);
                    i += 1;
                }
                (None, Some((fb, vb))) => {
                    self.child_mut(*fb).mark_value(vb);
                    j += 1;
                }
                (None, None) => break,
            }
        }
    }

    /// Returns the sub-structure of `fs` whose leaf paths are all untouched in `self`.
    fn project_immutable(&self, fs: &FeatureStruct) -> FeatureStruct {
        if self.whole || fs.is_empty() {
            return FeatureStruct::EMPTY;
        }
        if self.children.is_empty() {
            return fs.clone();
        }
        let mut builder = FeatureStructBuilder::with_capacity(fs.len());
        for (feat, val) in fs.entries() {
            match self.child(*feat) {
                None => {
                    builder.add(*feat, val.clone());
                }
                Some(child) if child.whole => {}
                Some(child) => match val {
                    FeatureValue::Complex(sub) => {
                        let kept = child.project_immutable(sub);
                        if !kept.is_empty() {
                            builder.add(*feat, FeatureValue::Complex(kept));
                        }
                    }
                    // A recorded complex child against a symbolic query is a kind mismatch; drop conservatively.
                    FeatureValue::Symbolic(_) => {}
                },
            }
        }
        builder.build()
    }
}

/// Precomputed immutable projections of affix allomorph `required_syn_fs` constraints.
#[derive(Default)]
pub struct ImmutableSyn {
    /// Indexed by `MRuleId.0`: generalized immutable constraint common to every allomorph of an affix-process rule.
    rule_req: Vec<FeatureStruct>,
    /// Indexed by `AllomorphId.0`: immutable constraint on each affix-process allomorph (empty for roots and realizational allomorphs).
    allo_req: Vec<FeatureStruct>,
    /// Indexed by `MRuleId.0`: true when every allomorph of an affix-process rule inserts a suffix segment and requires at least one segment to its right, and no rule in the grammar can insert or move segments to its right.
    rule_requires_right_seg: Vec<bool>,
    /// True when at least one affix-process allomorph carries a non-empty immutable constraint.
    has_any_allo_req: bool,
}

impl ImmutableSyn {
    pub fn build(g: &Grammar) -> Self {
        let mut mutable = MutablePaths::default();
        for rule in &g.mrules {
            match rule {
                MorphRuleDef::AffixProcess(def) => {
                    mutable.mark_fs(g.fs_interner.get(def.required_syn_fs));
                    mutable.mark_fs(g.fs_interner.get(def.out_syn_fs));
                }
                MorphRuleDef::Realizational(def) => {
                    mutable.mark_fs(g.fs_interner.get(def.required_syn_fs));
                    mutable.mark_fs(g.fs_interner.get(def.real_fs));
                }
                MorphRuleDef::Compounding(def) => {
                    mutable.mark_fs(g.fs_interner.get(def.head_required_syn_fs));
                    mutable.mark_fs(g.fs_interner.get(def.out_syn_fs));
                }
            }
        }
        // A family swap replaces the root's whole `syn_fs`; any path where relatives disagree is mutable.
        for family in &g.families {
            if let Some((&first, rest)) = family.entries.split_first() {
                let first_fs = g.fs_interner.get(g.entries[first.0 as usize].syn_fs);
                for &rel in rest {
                    let rel_fs = g.fs_interner.get(g.entries[rel.0 as usize].syn_fs);
                    mutable.mark_fs_diff(first_fs, rel_fs);
                }
            }
        }

        let mut allo_req = vec![FeatureStruct::EMPTY; g.allomorph_owners.len()];
        let mut has_any_allo_req = false;
        for (idx, owner) in g.allomorph_owners.iter().enumerate() {
            if let AllomorphOwner::Affix(mr, allo_idx) = *owner {
                if let Some(MorphRuleDef::AffixProcess(def)) = g.mrules.get(mr.0 as usize) {
                    let req = g
                        .fs_interner
                        .get(def.allomorphs[allo_idx as usize].required_syn_fs);
                    let projected = mutable.project_immutable(req);
                    if !projected.is_empty() {
                        has_any_allo_req = true;
                        allo_req[idx] = projected;
                    }
                }
            }
        }

        let mask_of = |f: FeatId| {
            g.syn_features
                .features
                .get(f.0 as usize)
                .map_or(u64::MAX, |_| g.syn_features.mask(f))
        };
        let rule_req = g
            .mrules
            .iter()
            .map(|rule| {
                let MorphRuleDef::AffixProcess(def) = rule else {
                    return FeatureStruct::EMPTY;
                };
                let Some((first, rest)) = def.allomorphs.split_first() else {
                    return FeatureStruct::EMPTY;
                };
                let mut acc = allo_req
                    .get(first.id.0 as usize)
                    .cloned()
                    .unwrap_or(FeatureStruct::EMPTY);
                for allo in rest {
                    if acc.is_empty() {
                        break;
                    }
                    let next = allo_req
                        .get(allo.id.0 as usize)
                        .map_or(&FeatureStruct::EMPTY, |fs| fs);
                    if next.is_empty() {
                        return FeatureStruct::EMPTY;
                    }
                    acc = pg_featstruct::union(&acc, next, &mask_of);
                }
                acc
            })
            .collect();

        let no_right_insertion = no_right_insertion_after_morph(g);
        let rule_requires_right_seg = g
            .mrules
            .iter()
            .map(|rule| {
                if !no_right_insertion {
                    return false;
                }
                let MorphRuleDef::AffixProcess(def) = rule else {
                    return false;
                };
                if def.allomorphs.is_empty() {
                    return false;
                }
                let table =
                    crate::cache::owning_table_for_morpheme(g, def.morpheme).unwrap_or(TableId(0));
                // `validity.rs:82` resolves allomorph environments against `TableId(0)`; check both tables when they differ so multi-table grammars never disagree.
                let env_requires_seg = |p: &Pattern| {
                    pattern_seg_bounds(g, table, p).0 >= 1
                        && (table == TableId(0) || pattern_seg_bounds(g, TableId(0), p).0 >= 1)
                };
                def.allomorphs.iter().all(|allo| {
                    !allo.environments.is_empty()
                        && rhs_ends_with_segment_insert(&allo.rhs)
                        && allo.environments.iter().all(|env| {
                            env.require && env.right.as_ref().is_some_and(env_requires_seg)
                        })
                })
            })
            .collect();

        Self {
            rule_req,
            allo_req,
            rule_requires_right_seg,
            has_any_allo_req,
        }
    }

    /// True when `mrid` cannot satisfy its required right environment with nothing stripped to its right.
    #[inline]
    pub fn rule_requires_right_seg(&self, mrid: MRuleId) -> bool {
        self.rule_requires_right_seg
            .get(mrid.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// True when at least one affix-process allomorph has a non-empty immutable `required_syn_fs`.
    #[inline]
    pub fn has_any_allo_req(&self) -> bool {
        self.has_any_allo_req
    }

    /// Generalized immutable `required_syn_fs` shared by every allomorph of `mrid`.
    #[inline]
    pub fn rule(&self, mrid: MRuleId) -> &FeatureStruct {
        self.rule_req
            .get(mrid.0 as usize)
            .unwrap_or(&FeatureStruct::EMPTY)
    }

    /// Immutable projection of `allo.required_syn_fs` for an affix-process allomorph.
    #[inline]
    pub fn allomorph(&self, id: AllomorphId) -> &FeatureStruct {
        self.allo_req
            .get(id.0 as usize)
            .unwrap_or(&FeatureStruct::EMPTY)
    }
}

/// Narrows `syn` with an immutable rule-level constraint, returning `None` on conflict.
#[inline]
pub(crate) fn narrow_syn_fs(syn: FeatureStruct, imm: &FeatureStruct) -> Option<FeatureStruct> {
    if imm.is_empty() {
        Some(syn)
    } else {
        pg_featstruct::unify(&syn, imm)
    }
}

/// True when no rule in the grammar can place or move a segment strictly to the right of an unapplied suffix during synthesis.
fn no_right_insertion_after_morph(g: &Grammar) -> bool {
    if g.mrules.iter().any(|r| {
        matches!(
            r,
            MorphRuleDef::Realizational(_) | MorphRuleDef::Compounding(_)
        )
    }) {
        return false;
    }
    for prule in &g.prules {
        let PhonRuleDef::Rewrite(def) = prule else {
            return false;
        };
        // Count both segments and boundaries so boundary-only epenthesis (`[] -> [bnd]`) disables right-edge pruning as well.
        let (lhs_min, _) = nodes_any_bounds(&def.lhs.nodes);
        if def.subrules.iter().any(|sub| {
            let (_, rhs_max) = nodes_any_bounds(&sub.rhs.nodes);
            !rhs_max.is_some_and(|hi| hi <= lhs_min)
        }) {
            return false;
        }
    }
    true
}

fn nodes_any_bounds(nodes: &[PatternNode]) -> (usize, Option<usize>) {
    let mut min_total = 0usize;
    let mut max_total = Some(0usize);
    for node in nodes {
        let (lo, hi) = match node {
            PatternNode::Context(_) | PatternNode::CharDef(_) => (1, Some(1)),
            PatternNode::Anchor(_) => (0, Some(0)),
            PatternNode::Segments { shape, .. } => {
                let n = (0..shape.shape.len())
                    .filter(|&i| {
                        matches!(
                            shape.shape.kind(i),
                            pg_shape::NodeKind::Segment | pg_shape::NodeKind::Boundary
                        )
                    })
                    .count();
                (n, Some(n))
            }
            PatternNode::Quantifier { min, max, children } => {
                let (c_lo, c_hi) = nodes_any_bounds(children);
                let lo = (*min as usize).saturating_mul(c_lo);
                let hi = match (max, c_hi) {
                    (Some(m), Some(ch)) => (*m as usize).checked_mul(ch),
                    (_, Some(0)) => Some(0),
                    _ => None,
                };
                (lo, hi)
            }
        };
        min_total = min_total.saturating_add(lo);
        max_total = match (max_total, hi) {
            (Some(a), Some(b)) => a.checked_add(b),
            _ => None,
        };
    }
    (min_total, max_total)
}

fn rhs_ends_with_segment_insert(rhs: &[OutputAction]) -> bool {
    match rhs.last() {
        Some(OutputAction::InsertSegments { shape, .. }) => {
            (0..shape.shape.len()).any(|i| shape.shape.kind(i) == pg_shape::NodeKind::Segment)
        }
        Some(OutputAction::InsertContext(_)) => true,
        _ => false,
    }
}

fn pattern_seg_bounds(g: &Grammar, table: TableId, pat: &Pattern) -> (usize, Option<usize>) {
    nodes_seg_bounds(g, table, &pat.nodes)
}

fn nodes_seg_bounds(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> (usize, Option<usize>) {
    let mut min_total = 0usize;
    let mut max_total = Some(0usize);
    for node in nodes {
        let (lo, hi) = match node {
            PatternNode::Context(ctx) => {
                // `SegmentNaturalClass` can list `CharDefKind::Boundary` (`membership.rs:31`); drop its lower bound to 0 when it does or is empty.
                let seg_only = g
                    .natural_classes
                    .get(ctx.nat_class.0 as usize)
                    .is_some_and(|nc| match &nc.kind {
                        NaturalClassKind::Feature(_) => true,
                        NaturalClassKind::Segments(ids) => {
                            !ids.is_empty()
                                && g.char_tables.get(table.0 as usize).is_some_and(|t| {
                                    ids.iter().all(|id| {
                                        (id.0 as usize) < t.len()
                                            && t.get(*id).kind() == CharDefKind::Segment
                                    })
                                })
                        }
                    });
                if seg_only {
                    (1, Some(1))
                } else {
                    (0, Some(1))
                }
            }
            PatternNode::CharDef(id) => {
                let is_seg = g.char_tables.get(table.0 as usize).is_some_and(|t| {
                    (id.0 as usize) < t.len() && t.get(*id).kind() == CharDefKind::Segment
                });
                if is_seg {
                    (1, Some(1))
                } else {
                    (0, Some(0))
                }
            }
            PatternNode::Anchor(_) => (0, Some(0)),
            PatternNode::Segments { shape, .. } => {
                let n = (0..shape.shape.len())
                    .filter(|&i| shape.shape.kind(i) == pg_shape::NodeKind::Segment)
                    .count();
                (n, Some(n))
            }
            PatternNode::Quantifier { min, max, children } => {
                let (c_lo, c_hi) = nodes_seg_bounds(g, table, children);
                let lo = (*min as usize).saturating_mul(c_lo);
                let hi = match (max, c_hi) {
                    (Some(m), Some(ch)) => (*m as usize).checked_mul(ch),
                    (_, Some(0)) => Some(0),
                    _ => None,
                };
                (lo, hi)
            }
        };
        min_total = min_total.saturating_add(lo);
        max_total = match (max_total, hi) {
            (Some(a), Some(b)) => a.checked_add(b),
            _ => None,
        };
    }
    (min_total, max_total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_featstruct::SymbolBits;

    fn sym(bits: u64) -> FeatureValue {
        let mut s = SymbolBits::EMPTY;
        for b in 0..64u32 {
            if bits & (1u64 << b) != 0 {
                s.set(b);
            }
        }
        FeatureValue::Symbolic(s)
    }

    fn fs(entries: &[(u16, FeatureValue)]) -> FeatureStruct {
        let mut b = FeatureStructBuilder::new();
        for (f, v) in entries {
            b.add(FeatId(*f), v.clone());
        }
        b.build()
    }

    #[test]
    fn project_immutable_keeps_untouched_sibling_inside_complex_feature() {
        let mut mutable = MutablePaths::default();
        let written = fs(&[(0, FeatureValue::Complex(fs(&[(1, sym(0b01))])))]);
        mutable.mark_fs(&written);

        let query = fs(&[(
            0,
            FeatureValue::Complex(fs(&[(1, sym(0b01)), (2, sym(0b10))])),
        )]);
        let projected = mutable.project_immutable(&query);
        assert_eq!(
            projected,
            fs(&[(0, FeatureValue::Complex(fs(&[(2, sym(0b10))])))])
        );
    }

    #[test]
    fn mark_fs_diff_drops_only_disagreeing_paths() {
        let mut mutable = MutablePaths::default();
        let a = fs(&[(
            0,
            FeatureValue::Complex(fs(&[(1, sym(0b01)), (2, sym(0b01))])),
        )]);
        let b = fs(&[(
            0,
            FeatureValue::Complex(fs(&[(1, sym(0b01)), (2, sym(0b10))])),
        )]);
        mutable.mark_fs_diff(&a, &b);

        let query = fs(&[(
            0,
            FeatureValue::Complex(fs(&[(1, sym(0b01)), (2, sym(0b01)), (3, sym(0b01))])),
        )]);
        assert_eq!(
            mutable.project_immutable(&query),
            fs(&[(
                0,
                FeatureValue::Complex(fs(&[(1, sym(0b01)), (3, sym(0b01))]))
            )])
        );
    }
}
