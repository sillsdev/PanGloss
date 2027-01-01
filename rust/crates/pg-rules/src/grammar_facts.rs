//! Immutable whole-grammar rule summary built once inside [`crate::cache::RuleCache::build`].
//!
//! Computes shared per-allomorph, per-rule, per-stratum, MPR, and mutable syntactic-path facts
//! right after `RuleCache`'s allomorph matchers are compiled, so downstream gates read precomputed
//! facts instead of re-walking `Grammar` or recompiling analysis LHS patterns.

use pg_featstruct::{FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue};
use pg_grammar_model::chardef::{CharDefId, CharDefKind};
use pg_grammar_model::model::{
    AffixAllomorphDef, AllomorphId, AnchorSide, EnvironmentDef, Grammar, MRuleId, MorphRuleDef,
    MprGroupOutput, MprSet, NaturalClassKind, OutputAction, PartRef, Pattern, PatternNode,
    PhonRuleDef, StemNameId, StratumId, TableId,
};
use pg_shape::{NodeKind, Shape};
use rustc_hash::FxHashMap;

use crate::cache::{owning_table_for_morpheme, AllomorphCache};
use crate::morph::analysis_affix::InsertedMaterial;
use crate::morph::merge_captures::copies_whole_input;

/// Syntactic feature paths that some rule or family swap can add, narrow, overwrite, or remove.
#[derive(Default)]
pub(crate) struct MutableSynPaths {
    whole: bool,
    children: Vec<(FeatId, MutableSynPaths)>,
}

impl MutableSynPaths {
    fn build(g: &Grammar) -> Self {
        let mut mutable = Self::default();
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
        mutable
    }

    fn child_mut(&mut self, feat: FeatId) -> &mut Self {
        match self.children.binary_search_by_key(&feat, |(f, _)| *f) {
            Ok(i) => &mut self.children[i].1,
            Err(i) => {
                self.children.insert(i, (feat, Self::default()));
                &mut self.children[i].1
            }
        }
    }

    fn child(&self, feat: FeatId) -> Option<&Self> {
        self.children
            .binary_search_by_key(&feat, |(f, _)| *f)
            .ok()
            .map(|i| &self.children[i].1)
    }

    pub(crate) fn mark_whole(&mut self, feat: FeatId) {
        self.child_mut(feat).whole = true;
    }

    pub(crate) fn mark_fs(&mut self, fs: &FeatureStruct) {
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
    pub(crate) fn mark_fs_diff(&mut self, a: &FeatureStruct, b: &FeatureStruct) {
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
    pub(crate) fn project_immutable(&self, fs: &FeatureStruct) -> FeatureStruct {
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

/// Whole-grammar MPR output and overwrite-group summary shared by `pair_gate` and `lookup_replay`.
pub struct MprFacts {
    checks_mpr: bool,
    realizational_out: MprSet,
    compounding_out: MprSet,
    compounding_writes_syn: bool,
    overwrite_reachable: bool,
    trusted_overwrite_groups: Vec<usize>,
}

impl MprFacts {
    /// Summarizes rule MPR outputs, gates, and disjoint overwrite groups from `g`.
    pub fn build(g: &Grammar) -> Self {
        let mut checks_mpr = false;
        let mut affix_out = MprSet::EMPTY;
        let mut realizational_out = MprSet::EMPTY;
        let mut compounding_out = MprSet::EMPTY;
        let mut compounding_writes_syn = false;
        for rule in &g.mrules {
            match rule {
                MorphRuleDef::AffixProcess(rule) => {
                    checks_mpr |= rule.required_stem_name.is_some();
                    for allo in &rule.allomorphs {
                        checks_mpr |=
                            !allo.required_mpr.is_empty() || !allo.excluded_mpr.is_empty();
                        affix_out = affix_out.union(&allo.out_mpr);
                    }
                }
                MorphRuleDef::Realizational(rule) => {
                    for allo in &rule.allomorphs {
                        realizational_out = realizational_out.union(&allo.out_mpr);
                    }
                }
                MorphRuleDef::Compounding(rule) => {
                    compounding_writes_syn |=
                        !g.fs_interner.get(rule.head_required_syn_fs).is_empty()
                            || !g.fs_interner.get(rule.out_syn_fs).is_empty();
                    compounding_out = compounding_out.union(&rule.output_prod_restrictions_mpr);
                    for sub in &rule.subrules {
                        compounding_out = compounding_out.union(&sub.out_mpr);
                    }
                }
            }
        }
        let elsewhere_out = realizational_out.union(&compounding_out);
        let all_out = affix_out.union(&elsewhere_out);
        let overwrite_reachable = g.mpr_groups.iter().any(|group| {
            group.output == MprGroupOutput::Overwrite && group.members.overlaps(&all_out)
        });
        // A group whose members no other group shares and no realizational or compounding rule writes.
        let trusted_overwrite_groups = (0..g.mpr_groups.len())
            .filter(|&i| {
                let members = &g.mpr_groups[i].members;
                g.mpr_groups[i].output == MprGroupOutput::Overwrite
                    && !members.overlaps(&elsewhere_out)
                    && g.mpr_groups
                        .iter()
                        .enumerate()
                        .all(|(j, other)| i == j || !other.members.overlaps(members))
            })
            .collect();
        Self {
            checks_mpr,
            realizational_out,
            compounding_out,
            compounding_writes_syn,
            overwrite_reachable,
            trusted_overwrite_groups,
        }
    }

    /// True when any compounding rule reads or writes head syntactic features.
    #[inline]
    pub fn compounding_writes_syn(&self) -> bool {
        self.compounding_writes_syn
    }

    /// True when any affix rule has a stem-name or MPR gate.
    #[inline]
    pub fn checks_mpr(&self) -> bool {
        self.checks_mpr
    }

    /// Union of `out_mpr` across all realizational rules.
    #[inline]
    pub fn realizational_out(&self) -> &MprSet {
        &self.realizational_out
    }

    /// Union of `output_prod_restrictions_mpr` and subrule `out_mpr` across all compounding rules.
    #[inline]
    pub fn compounding_out(&self) -> &MprSet {
        &self.compounding_out
    }

    /// True when some rule output overlaps an overwrite MPR group.
    #[inline]
    pub fn overwrite_reachable(&self) -> bool {
        self.overwrite_reachable
    }

    /// Indices into `g.mpr_groups` of disjoint overwrite groups untouched by realizational or compounding rules.
    #[inline]
    pub fn trusted_overwrite_groups(&self) -> &[usize] {
        &self.trusted_overwrite_groups
    }
}

/// Precomputed load-time summary for one affix-process or realizational allomorph.
pub struct AffixAllomorphFacts {
    pub(crate) table: TableId,
    pub(crate) inserted_material: Option<InsertedMaterial>,
    pub(crate) copies_whole_input: bool,
    pub(crate) is_pure: bool,
    pub(crate) is_ordered: bool,
    min_segments: u64,
    requires_right_seg: bool,
}

impl AffixAllomorphFacts {
    /// Minimum total number of segments required across all LHS parts.
    #[inline]
    pub fn min_segments(&self) -> u64 {
        self.min_segments
    }

    /// True when this affix allomorph requires at least one segment to its right and no rule can insert or move one there.
    #[inline]
    pub fn requires_right_seg(&self) -> bool {
        self.requires_right_seg
    }
}

/// Per-stratum summary shared by compounding and required-root gates.
struct StratumFacts {
    plain_below: Option<TableId>,
    family_below: bool,
    rules: Vec<MRuleId>,
}

/// Immutable whole-grammar summary built once right after `RuleCache`'s allomorphs are compiled.
pub struct GrammarFacts {
    affixes: Vec<AffixAllomorphFacts>,
    rule_affix_ranges: Vec<(usize, usize)>,
    rule_requires_right_seg: Vec<bool>,
    strata: Vec<StratumFacts>,
    same_stratum_table: bool,
    mpr: MprFacts,
    mutable_syn_paths: MutableSynPaths,
    has_exclude_anywhere_cooccurrence: bool,
    exclude_anywhere: Option<crate::exclude_anywhere::ExcludeAnywhereIndex>,
    equiv_root_canonical: Vec<Option<AllomorphId>>,
    equiv_root_members: FxHashMap<AllomorphId, Vec<AllomorphId>>,
}

impl GrammarFacts {
    /// Build all facts once, reading `inserted_material` from the already-compiled `allomorphs`.
    pub(crate) fn build(g: &Grammar, allomorphs: &[AllomorphCache]) -> Self {
        let mpr = MprFacts::build(g);
        let mutable_syn_paths = MutableSynPaths::build(g);
        let exclude_anywhere = crate::exclude_anywhere::ExcludeAnywhereIndex::build(g);
        let has_exclude_anywhere_cooccurrence = exclude_anywhere.is_some();
        let no_right_insertion = no_right_insertion_after_morph(g);

        let mut affixes = Vec::new();
        let mut rule_affix_ranges = Vec::with_capacity(g.mrules.len());
        let mut rule_requires_right_seg = Vec::with_capacity(g.mrules.len());
        for rule in &g.mrules {
            let start = affixes.len();
            let (is_affix_process, morpheme, allos) = match rule {
                MorphRuleDef::AffixProcess(def) => (true, def.morpheme, def.allomorphs.as_slice()),
                MorphRuleDef::Realizational(def) => {
                    (false, def.morpheme, def.allomorphs.as_slice())
                }
                MorphRuleDef::Compounding(_) => {
                    rule_affix_ranges.push((start, start));
                    rule_requires_right_seg.push(false);
                    continue;
                }
            };
            let table = owning_table_for_morpheme(g, morpheme).unwrap_or(TableId(0));
            // `validity.rs:82` resolves allomorph environments against `TableId(0)`; check both tables when they differ so multi-table grammars never disagree.
            let env_requires_seg = |p: &Pattern| {
                pattern_seg_bounds(g, table, p).0 >= 1
                    && (table == TableId(0) || pattern_seg_bounds(g, TableId(0), p).0 >= 1)
            };
            let mut all_require_right = is_affix_process && no_right_insertion && !allos.is_empty();
            for allo in allos {
                let inserted_material = allomorphs
                    .get(allo.id.0 as usize)
                    .and_then(|c| c.ana_lhs.as_deref())
                    .map(|(_, lhs)| lhs.inserted_material());
                let requires_right_seg = is_affix_process
                    && no_right_insertion
                    && !allo.environments.is_empty()
                    && rhs_ends_with_segment_insert(&allo.rhs)
                    && allo
                        .environments
                        .iter()
                        .all(|env| env.require && env.right.as_ref().is_some_and(env_requires_seg));
                all_require_right &= requires_right_seg;
                let min_segs = allo
                    .lhs
                    .iter()
                    .map(|part| min_segments(g, table, part))
                    .fold(0u64, u64::saturating_add);
                affixes.push(AffixAllomorphFacts {
                    table,
                    inserted_material,
                    copies_whole_input: copies_whole_input(g, table, &allo.lhs, &allo.rhs),
                    is_pure: is_pure_allomorph(g, table, allo),
                    is_ordered: is_ordered_allomorph(allo),
                    min_segments: min_segs,
                    requires_right_seg,
                });
            }
            rule_affix_ranges.push((start, affixes.len()));
            rule_requires_right_seg.push(all_require_right);
        }

        let mut strata = Vec::with_capacity(g.strata.len());
        let mut any_phonology_before = false;
        let mut first_table: Option<TableId> = None;
        let mut same_table_so_far = true;
        let mut family_below = false;
        for sd in &g.strata {
            match first_table {
                None => first_table = Some(sd.table),
                Some(t) => same_table_so_far &= t == sd.table,
            }
            let plain_below = (!any_phonology_before && same_table_so_far).then_some(sd.table);
            family_below |= sd
                .entries
                .iter()
                .any(|e| g.entries[e.0 as usize].family.is_some());
            let mut rules = Vec::with_capacity(sd.mrules.len());
            rules.extend(sd.mrules.iter().copied());
            for tid in &sd.templates {
                for slot in &g.templates[tid.0 as usize].slots {
                    rules.extend(slot.rules.iter().copied());
                }
            }
            strata.push(StratumFacts {
                plain_below,
                family_below,
                rules,
            });
            any_phonology_before |= !sd.prules.is_empty();
        }

        let (equiv_root_canonical, equiv_root_members) = build_equiv_roots(g);

        Self {
            affixes,
            rule_affix_ranges,
            rule_requires_right_seg,
            strata,
            same_stratum_table: same_table_so_far,
            mpr,
            mutable_syn_paths,
            has_exclude_anywhere_cooccurrence,
            exclude_anywhere,
            equiv_root_canonical,
            equiv_root_members,
        }
    }

    /// Per-allomorph summaries for morphological rule `mrid` (empty for compounding rules).
    #[inline]
    pub fn rule_affixes(&self, mrid: MRuleId) -> &[AffixAllomorphFacts] {
        let Some(&(start, end)) = self.rule_affix_ranges.get(mrid.0 as usize) else {
            return &[];
        };
        &self.affixes[start..end]
    }

    /// True when every allomorph of affix-process rule `mrid` requires a right segment and no rule can insert or move one there.
    #[inline]
    pub fn rule_requires_right_seg(&self, mrid: MRuleId) -> bool {
        self.rule_requires_right_seg
            .get(mrid.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// Whole-grammar MPR output and overwrite-group summary.
    #[inline]
    pub fn mpr(&self) -> &MprFacts {
        &self.mpr
    }

    /// True when the grammar contains any `Exclude + Anywhere` morpheme or allomorph co-occurrence rule.
    #[inline]
    pub fn has_exclude_anywhere_cooccurrence(&self) -> bool {
        self.has_exclude_anywhere_cooccurrence
    }

    /// Precomputed index for `Exclude + Anywhere` co-occurrence pruning, or `None` when none exist.
    #[inline]
    pub fn exclude_anywhere(&self) -> Option<&crate::exclude_anywhere::ExcludeAnywhereIndex> {
        self.exclude_anywhere.as_ref()
    }

    /// Canonical root allomorph when `id` is a non-canonical member of a strictly equivalent root group.
    #[inline]
    pub fn equiv_root_canonical(&self, id: AllomorphId) -> Option<AllomorphId> {
        self.equiv_root_canonical
            .get(id.0 as usize)
            .copied()
            .flatten()
    }

    /// Non-canonical root allomorphs functionally equivalent to canonical root `canon`.
    #[inline]
    pub fn equiv_root_members(&self, canon: AllomorphId) -> &[AllomorphId] {
        self.equiv_root_members
            .get(&canon)
            .map_or(&[], Vec::as_slice)
    }

    /// Syntactic feature paths modified by rules or stem-family swaps.
    #[inline]
    pub(crate) fn mutable_syn_paths(&self) -> &MutableSynPaths {
        &self.mutable_syn_paths
    }

    /// Whether all strata in the grammar share one character table.
    #[inline]
    pub(crate) fn same_stratum_table(&self) -> bool {
        self.same_stratum_table
    }

    /// The shared table of `stratum` and all earlier strata when no earlier stratum has phonology.
    #[inline]
    pub(crate) fn plain_below(
        &self,
        stratum: pg_grammar_model::model::StratumId,
    ) -> Option<TableId> {
        self.strata.get(stratum.0 as usize)?.plain_below
    }

    /// Whether `stratum` or an earlier stratum holds a root entry belonging to a stem family.
    #[inline]
    pub(crate) fn family_below(&self, stratum: pg_grammar_model::model::StratumId) -> bool {
        self.strata
            .get(stratum.0 as usize)
            .is_some_and(|s| s.family_below)
    }

    /// All morphological rule IDs reachable in `stratum` (its own rules and its templates' slot rules).
    #[inline]
    pub(crate) fn stratum_rules(&self, stratum: pg_grammar_model::model::StratumId) -> &[MRuleId] {
        self.strata
            .get(stratum.0 as usize)
            .map_or(&[], |s| &s.rules)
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
                        matches!(shape.shape.kind(i), NodeKind::Segment | NodeKind::Boundary)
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
        Some(OutputAction::InsertSegments { shape, .. }) => shape
            .shape
            .interior()
            .any(|(_, kind, _, _)| kind == NodeKind::Segment),
        Some(OutputAction::InsertContext(_)) => true,
        _ => false,
    }
}

/// `generate_shape` writes parts in left-hand order, so copying them in another order, or one twice, can reorder or repeat nodes.
pub(crate) fn is_ordered_allomorph(allo: &AffixAllomorphDef) -> bool {
    let mut previous = None;
    for action in &allo.rhs {
        if let OutputAction::Copy(PartRef::Input(i)) = action {
            if previous.is_some_and(|p| *i <= p) {
                return false;
            }
            previous = Some(*i);
        }
    }
    true
}

/// Every right-hand action copies an input part or inserts material, and every left-hand part holding a segment is copied and captures at least one.
pub(crate) fn is_pure_allomorph(g: &Grammar, table: TableId, allo: &AffixAllomorphDef) -> bool {
    let mut copied: Vec<u16> = Vec::new();
    for action in &allo.rhs {
        match action {
            OutputAction::Copy(PartRef::Input(i)) => copied.push(*i),
            OutputAction::InsertSegments { .. } | OutputAction::InsertContext(_) => {}
            _ => return false,
        }
    }
    allo.lhs.iter().enumerate().all(|(i, part)| {
        !has_segment(g, table, &part.nodes)
            || restored_segments(g, table, &part.nodes) == 0
            || (copied.contains(&(i as u16)) && min_segments(g, table, part) > 0)
    })
}

fn is_segment_chardef(g: &Grammar, table: TableId, cd: CharDefId) -> bool {
    g.char_tables
        .get(table.0 as usize)
        .is_some_and(|t| (cd.0 as usize) < t.len() && t.get(cd).kind() == CharDefKind::Segment)
}

fn has_segment(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> bool {
    nodes.iter().any(|n| match n {
        PatternNode::Context(_) => true,
        PatternNode::CharDef(cd) => is_segment_chardef(g, table, *cd),
        PatternNode::Quantifier { children, .. } => has_segment(g, table, children),
        PatternNode::Segments { shape, .. } => shape
            .shape
            .interior()
            .any(|(_, kind, _, _)| kind == NodeKind::Segment),
        PatternNode::Anchor(_) => false,
    })
}

/// The segment nodes `untruncate` writes for a part that was not captured; an unbounded quantifier, a segment string and an anchor write none.
pub(crate) fn restored_segments(g: &Grammar, table: TableId, nodes: &[PatternNode]) -> u64 {
    nodes
        .iter()
        .map(|n| match n {
            PatternNode::Context(_) => 1,
            PatternNode::CharDef(cd) => u64::from(is_segment_chardef(g, table, *cd)),
            PatternNode::Quantifier {
                max: Some(max),
                children,
                ..
            } => u64::from(*max).saturating_mul(restored_segments(g, table, children)),
            PatternNode::Quantifier { max: None, .. }
            | PatternNode::Segments { .. }
            | PatternNode::Anchor(_) => 0,
        })
        .fold(0, u64::saturating_add)
}

/// Minimum and optional maximum number of `CharDefKind::Segment` nodes matched by `pat`.
pub(crate) fn pattern_seg_bounds(g: &Grammar, table: TableId, pat: &Pattern) -> (u64, Option<u64>) {
    nodes_seg_bounds(g, table, &pat.nodes)
}

/// The fewest segments a successful match of `part` must consume; empty or boundary-containing segment classes contribute 0.
pub(crate) fn min_segments(g: &Grammar, table: TableId, part: &Pattern) -> u64 {
    nodes_seg_bounds(g, table, &part.nodes).0
}

/// Minimum and optional maximum number of `CharDefKind::Segment` nodes matched by `nodes`.
pub(crate) fn nodes_seg_bounds(
    g: &Grammar,
    table: TableId,
    nodes: &[PatternNode],
) -> (u64, Option<u64>) {
    let mut min_total = 0u64;
    let mut max_total = Some(0u64);
    for node in nodes {
        let (lo, hi) = match node {
            PatternNode::Context(ctx) => {
                // `SegmentNaturalClass` can list `CharDefKind::Boundary` (`membership.rs:31`); drop its lower bound to 0 when it does or is empty.
                let seg_only =
                    g.natural_classes
                        .get(ctx.nat_class.0 as usize)
                        .is_some_and(|nc| match &nc.kind {
                            NaturalClassKind::Feature(_)
                            | NaturalClassKind::SharedFeatures { .. } => true,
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
                    (1u64, Some(1u64))
                } else {
                    (0u64, Some(1u64))
                }
            }
            PatternNode::CharDef(id) => {
                if is_segment_chardef(g, table, *id) {
                    (1, Some(1))
                } else {
                    (0, Some(0))
                }
            }
            PatternNode::Anchor(_) => (0, Some(0)),
            PatternNode::Segments { shape, .. } => {
                let n = shape
                    .shape
                    .interior()
                    .filter(|(_, kind, _, _)| *kind == NodeKind::Segment)
                    .count() as u64;
                (n, Some(n))
            }
            PatternNode::Quantifier { min, max, children } => {
                let (c_lo, c_hi) = nodes_seg_bounds(g, table, children);
                let lo = u64::from(*min).saturating_mul(c_lo);
                let hi = match (max, c_hi) {
                    (Some(m), Some(ch)) => u64::from(*m).checked_mul(ch),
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

#[derive(PartialEq, Eq, Hash)]
struct EquivRootKey<'a> {
    stratum: StratumId,
    shape: &'a Shape,
    text: &'a str,
    is_bound: bool,
    is_root_morph: bool,
    is_partial: bool,
    syn_fs: pg_featstruct::FsId,
    mpr: &'a MprSet,
    stem_name: Option<StemNameId>,
    canonical_envs: Vec<Vec<u8>>,
    allo_properties: Vec<(&'a str, &'a str)>,
    morpheme_properties: Vec<(&'a str, &'a str)>,
}

fn build_equiv_roots(
    g: &Grammar,
) -> (
    Vec<Option<AllomorphId>>,
    FxHashMap<AllomorphId, Vec<AllomorphId>>,
) {
    let mut co_occ_morphemes = vec![false; g.morphemes.len()];
    let mut co_occ_allomorphs = vec![false; g.allomorph_owners.len()];

    for (mi, morpheme) in g.morphemes.iter().enumerate() {
        for rule in &morpheme.co_occurrence {
            co_occ_morphemes[mi] = true;
            for &other in &rule.others {
                if let Some(slot) = co_occ_morphemes.get_mut(other.0 as usize) {
                    *slot = true;
                }
            }
        }
    }
    let mark_allo_rules =
        |co_occ: &mut [bool],
         id: AllomorphId,
         rules: &[pg_grammar_model::model::AllomorphCoOccurrenceRuleDef]| {
            for rule in rules {
                if let Some(slot) = co_occ.get_mut(id.0 as usize) {
                    *slot = true;
                }
                for &other in &rule.others {
                    if let Some(slot) = co_occ.get_mut(other.0 as usize) {
                        *slot = true;
                    }
                }
            }
        };
    for entry in &g.entries {
        for allo in &entry.allomorphs {
            mark_allo_rules(&mut co_occ_allomorphs, allo.id, &allo.co_occurrence);
        }
    }
    for mrule in &g.mrules {
        if let Some(allos) = mrule.affix_allomorphs() {
            for allo in allos {
                mark_allo_rules(&mut co_occ_allomorphs, allo.id, &allo.co_occurrence);
            }
        }
    }

    let mut canonical = vec![None; g.allomorph_owners.len()];
    let mut members: FxHashMap<AllomorphId, Vec<AllomorphId>> = FxHashMap::default();
    let mut first_by_key: FxHashMap<EquivRootKey<'_>, AllomorphId> = FxHashMap::default();

    for entry in &g.entries {
        // Skip family entries, disjunctive multi-allomorph entries, patterns, and any co-occurrence participant.
        if entry.family.is_some() || entry.allomorphs.len() != 1 {
            continue;
        }
        let allo = &entry.allomorphs[0];
        if allo.is_pattern || (allo.id.0 as usize) >= canonical.len() {
            continue;
        }
        if co_occ_morphemes
            .get(entry.morpheme.0 as usize)
            .copied()
            .unwrap_or(false)
            || co_occ_allomorphs[allo.id.0 as usize]
        {
            continue;
        }
        let Some(morpheme) = g.morphemes.get(entry.morpheme.0 as usize) else {
            continue;
        };
        let key = EquivRootKey {
            stratum: morpheme.stratum,
            shape: &allo.shape.shape,
            text: allo.shape.text.as_str(),
            is_bound: allo.is_bound,
            is_root_morph: entry.is_root_morph(),
            is_partial: entry.is_partial(),
            syn_fs: entry.syn_fs,
            mpr: &entry.mpr,
            stem_name: allo.stem_name,
            canonical_envs: canonical_envs(&allo.environments),
            allo_properties: sorted_props(&allo.properties),
            morpheme_properties: sorted_props(&morpheme.properties),
        };
        match first_by_key.get(&key).copied() {
            None => {
                first_by_key.insert(key, allo.id);
            }
            Some(canon) if canon != allo.id => {
                canonical[allo.id.0 as usize] = Some(canon);
                members.entry(canon).or_default().push(allo.id);
            }
            Some(_) => {}
        }
    }

    (canonical, members)
}

fn sorted_props(props: &[(String, String)]) -> Vec<(&str, &str)> {
    if props.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<(&str, &str)> = props
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    out.sort_unstable();
    out
}

fn canonical_envs(envs: &[EnvironmentDef]) -> Vec<Vec<u8>> {
    if envs.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<Vec<u8>> = envs.iter().map(encode_env).collect();
    out.sort();
    out.dedup();
    out
}

fn encode_env(env: &EnvironmentDef) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(u8::from(env.require));
    encode_opt_pattern(&env.left, &mut out);
    encode_opt_pattern(&env.right, &mut out);
    out
}

fn encode_opt_pattern(pat: &Option<Pattern>, out: &mut Vec<u8>) {
    match pat {
        None => out.push(0),
        Some(p) => {
            out.push(1);
            out.extend_from_slice(&(p.nodes.len() as u32).to_le_bytes());
            for node in &p.nodes {
                encode_pattern_node(node, out);
            }
        }
    }
}

fn encode_pattern_node(node: &PatternNode, out: &mut Vec<u8>) {
    match node {
        PatternNode::Context(ctx) => {
            out.push(0);
            out.extend_from_slice(&ctx.nat_class.0.to_le_bytes());
            out.extend_from_slice(&(ctx.vars.len() as u32).to_le_bytes());
            for var in &ctx.vars {
                out.extend_from_slice(&var.feature.0.to_le_bytes());
                out.extend_from_slice(&var.var.0.to_le_bytes());
                out.push(u8::from(var.plus));
            }
        }
        PatternNode::CharDef(cd) => {
            out.push(1);
            out.extend_from_slice(&cd.0.to_le_bytes());
        }
        PatternNode::Quantifier { min, max, children } => {
            out.push(2);
            out.extend_from_slice(&min.to_le_bytes());
            match max {
                None => out.push(0),
                Some(m) => {
                    out.push(1);
                    out.extend_from_slice(&m.to_le_bytes());
                }
            }
            out.extend_from_slice(&(children.len() as u32).to_le_bytes());
            for child in children {
                encode_pattern_node(child, out);
            }
        }
        PatternNode::Segments { table, shape } => {
            out.push(3);
            out.extend_from_slice(&table.0.to_le_bytes());
            out.extend_from_slice(&(shape.text.len() as u32).to_le_bytes());
            out.extend_from_slice(shape.text.as_bytes());
            out.extend_from_slice(&(shape.shape.len() as u32).to_le_bytes());
            for i in 0..shape.shape.len() {
                out.push(shape.shape.kind(i) as u8);
                out.extend_from_slice(&shape.shape.char_def(i).to_le_bytes());
                out.push(shape.shape.flags(i).0);
                let lanes = shape.shape.node_lanes(i);
                out.extend_from_slice(&(lanes.len() as u32).to_le_bytes());
                for &lane in lanes {
                    out.extend_from_slice(&lane.to_le_bytes());
                }
            }
        }
        PatternNode::Anchor(side) => {
            out.push(4);
            out.push(match side {
                AnchorSide::Left => 0,
                AnchorSide::Right => 1,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::common;
    use pg_featstruct::SymbolBits;
    use pg_grammar_model::model::{
        AllomorphId, NatClassId, NaturalClass, ReduplicationHint, SimpleContext, VarTable,
    };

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

    fn ctx_pat(nat_class: NatClassId) -> Pattern {
        Pattern {
            nodes: vec![PatternNode::Context(SimpleContext {
                nat_class,
                vars: Vec::new(),
            })],
        }
    }

    #[test]
    fn project_immutable_keeps_untouched_sibling_inside_complex_feature() {
        let mut mutable = MutableSynPaths::default();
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
        let mut mutable = MutableSynPaths::default();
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

    #[test]
    fn min_segments_is_zero_for_empty_or_boundary_segment_classes() {
        let mut g = common::load_probe_grammar();
        let table = TableId(0);
        let t_id = (0..g.char_tables[0].len())
            .map(|i| CharDefId(i as u32))
            .find(|&id| g.char_tables[0].get(id).kind() == CharDefKind::Segment)
            .expect("probe grammar has a segment");
        let bnd_id = (0..g.char_tables[0].len())
            .map(|i| CharDefId(i as u32))
            .find(|&id| g.char_tables[0].get(id).kind() == CharDefKind::Boundary)
            .expect("probe grammar has a boundary");

        let feat_nc = common::nat_class(&g, "nc_vowel");
        let seg_nc = common::nat_class(&g, "nc_t");
        assert_eq!(min_segments(&g, table, &ctx_pat(feat_nc)), 1);
        assert_eq!(min_segments(&g, table, &ctx_pat(seg_nc)), 1);

        let empty_nc = NatClassId(g.natural_classes.len() as u32);
        g.natural_classes.push(NaturalClass {
            xml_id: "nc_empty".into(),
            name: Some("empty".into()),
            full_name: None,
            kind: NaturalClassKind::Segments(Vec::new()),
        });
        let bnd_nc = NatClassId(g.natural_classes.len() as u32);
        g.natural_classes.push(NaturalClass {
            xml_id: "nc_bnd".into(),
            name: Some("bnd".into()),
            full_name: None,
            kind: NaturalClassKind::Segments(vec![t_id, bnd_id]),
        });

        assert_eq!(min_segments(&g, table, &ctx_pat(empty_nc)), 0);
        assert_eq!(min_segments(&g, table, &ctx_pat(bnd_nc)), 0);

        let quantified_bnd = Pattern {
            nodes: vec![PatternNode::Quantifier {
                min: 1,
                max: Some(2),
                children: vec![PatternNode::Context(SimpleContext {
                    nat_class: bnd_nc,
                    vars: Vec::new(),
                })],
            }],
        };
        assert_eq!(min_segments(&g, table, &quantified_bnd), 0);

        let allo = AffixAllomorphDef {
            id: AllomorphId(0),
            xml_key: String::new(),
            environments: Vec::new(),
            env_guids: Vec::new(),
            co_occurrence: Vec::new(),
            required_syn_fs: pg_featstruct::FsId(0),
            vars: VarTable::default(),
            required_mpr: MprSet::EMPTY,
            excluded_mpr: MprSet::EMPTY,
            out_mpr: MprSet::EMPTY,
            redup_hint: ReduplicationHint::Implicit,
            lhs: vec![quantified_bnd],
            rhs: vec![OutputAction::Copy(PartRef::Input(0))],
            properties: Vec::new(),
        };
        assert!(!is_pure_allomorph(&g, table, &allo));
    }

    fn push_test_root(
        g: &mut Grammar,
        id: &str,
        text: &str,
        stratum: StratumId,
        syn_fs: pg_featstruct::FsId,
    ) -> (
        pg_grammar_model::model::LexEntryId,
        AllomorphId,
        pg_grammar_model::model::MorphemeId,
    ) {
        use pg_grammar_model::model::{
            AllomorphOwner, LexEntryDef, MorphemeId, MorphemeInfo, RootAllomorphDef, SegmentedText,
        };
        let table_id = g.strata[stratum.0 as usize].table;
        let table = &g.char_tables[table_id.0 as usize];
        let shape = crate::shape_feat::segment_with_features(g, table, text)
            .expect("test root text segments");
        let mor_id = MorphemeId(g.morphemes.len() as u32);
        g.morphemes.push(MorphemeInfo {
            xml_key: format!("m_{id}"),
            source_msa_guid: None,
            source_msa_class: None,
            source_infl_type_guid: None,
            owner: None,
            morph_id: Some(id.to_owned()),
            gloss: Some(format!("gloss_{id}")),
            stratum,
            properties: Vec::new(),
            co_occurrence: Vec::new(),
        });
        let le_id = pg_grammar_model::model::LexEntryId(g.entries.len() as u32);
        let allo_id = AllomorphId(g.allomorph_owners.len() as u32);
        g.allomorph_owners.push(AllomorphOwner::Root(le_id, 0));
        g.entries.push(LexEntryDef {
            authored_id: format!("le_{id}"),
            source_guid: None,
            morpheme: mor_id,
            syn_fs,
            mpr: MprSet::EMPTY,
            partial_reason: None,
            allomorphs: vec![RootAllomorphDef {
                id: allo_id,
                xml_key: format!("a_{id}"),
                shape: SegmentedText {
                    text: text.to_owned(),
                    shape,
                },
                is_bound: false,
                environments: Vec::new(),
                co_occurrence: Vec::new(),
                properties: Vec::new(),
                stem_name: None,
                is_pattern: false,
            }],
            family: None,
            lexeme_morph_type: None,
        });
        g.strata[stratum.0 as usize].entries.push(le_id);
        (le_id, allo_id, mor_id)
    }

    fn equiv_test_grammar() -> Grammar {
        use pg_grammar_model::model::{MorphRuleOrder, StratumDef};
        let mut g = common::load_probe_grammar();
        while g.strata.len() < 2 {
            let idx = g.strata.len();
            g.strata.push(StratumDef {
                name: Some(format!("S{idx}")),
                table: TableId(0),
                mrule_order: MorphRuleOrder::Unordered,
                prules: Vec::new(),
                mrules: Vec::new(),
                templates: Vec::new(),
                entries: Vec::new(),
            });
        }
        g
    }

    #[test]
    fn equiv_roots_merge_identical_roots_and_canonicalize_envs_and_props() {
        let mut g = equiv_test_grammar();
        let s0 = StratumId(0);
        let fs0 = pg_featstruct::FsId(0);
        let (_, a1, _) = push_test_root(&mut g, "eq1", "t", s0, fs0);
        let (_, a2, _) = push_test_root(&mut g, "eq2", "t", s0, fs0);
        let (_, a3, _) = push_test_root(&mut g, "eq3", "t", s0, fs0);

        let nc = common::nat_class(&g, "nc_vowel");
        let env_a = EnvironmentDef {
            require: true,
            left: None,
            right: Some(ctx_pat(nc)),
            source: Some(pg_grammar_model::model::EnvironmentSource {
                id: Some("e1".into()),
                guid: None,
                text: Some("_ V".into()),
            }),
        };
        let env_b = EnvironmentDef {
            require: false,
            left: Some(ctx_pat(nc)),
            right: None,
            source: Some(pg_grammar_model::model::EnvironmentSource {
                id: Some("e2".into()),
                guid: None,
                text: Some("V _".into()),
            }),
        };
        let env_a_dup = EnvironmentDef {
            source: None,
            ..env_a.clone()
        };
        for (le_idx, envs, props) in [
            (
                g.entries.len() - 3,
                vec![env_a.clone(), env_b.clone()],
                vec![("k1".into(), "v1".into()), ("k2".into(), "v2".into())],
            ),
            (
                g.entries.len() - 2,
                vec![env_b.clone(), env_a_dup.clone(), env_a.clone()],
                vec![("k2".into(), "v2".into()), ("k1".into(), "v1".into())],
            ),
            (
                g.entries.len() - 1,
                vec![env_a_dup, env_b],
                vec![("k1".into(), "v1".into()), ("k2".into(), "v2".into())],
            ),
        ] {
            g.entries[le_idx].allomorphs[0].environments = envs;
            g.entries[le_idx].allomorphs[0].properties = props;
        }

        let (canonical, members) = build_equiv_roots(&g);
        assert_eq!(canonical[a1.0 as usize], None);
        assert_eq!(canonical[a2.0 as usize], Some(a1));
        assert_eq!(canonical[a3.0 as usize], Some(a1));
        assert_eq!(members.get(&a1).map(Vec::as_slice), Some(&[a2, a3][..]));
    }

    #[test]
    fn equiv_roots_never_merge_on_functional_difference_or_exclusion() {
        use pg_grammar_model::model::{
            AllomorphCoOccurrenceRuleDef, AllomorphOwner, CoOccurrenceAdjacency, FamilyDef,
            FamilyId, MorphemeCoOccurrenceRuleDef, PartialMorphemeReason, RootAllomorphDef,
            SegmentedText, StemNameDef, StemNameId,
        };
        let mut g = equiv_test_grammar();
        let s0 = StratumId(0);
        let s1 = StratumId(1);
        let fs0 = pg_featstruct::FsId(0);
        let fs_alt = g.fs_interner.intern(fs(&[(0, sym(0b01))]));
        let stem_name = StemNameId(g.stem_names.len() as u32);
        g.stem_names.push(StemNameDef {
            xml_id: "sn_test".into(),
            name: None,
            regions: vec![fs0],
        });
        let nc = common::nat_class(&g, "nc_vowel");
        let env_req = EnvironmentDef::new(true, None, Some(ctx_pat(nc)));
        let env_exc = EnvironmentDef::new(false, None, Some(ctx_pat(nc)));

        // Base canonical root.
        let (_, base, _) = push_test_root(&mut g, "base", "t", s0, fs0);

        // 1. Different stratum.
        let (_, diff_stratum, _) = push_test_root(&mut g, "diff_stratum", "t", s1, fs0);
        // 2. Different text/shape.
        let (_, diff_shape, _) = push_test_root(&mut g, "diff_shape", "a", s0, fs0);
        // 3. Different is_bound.
        let (le_bound, diff_bound, _) = push_test_root(&mut g, "diff_bound", "t", s0, fs0);
        g.entries[le_bound.0 as usize].allomorphs[0].is_bound = true;
        // 4. Different syn_fs.
        let (_, diff_fs, _) = push_test_root(&mut g, "diff_fs", "t", s0, fs_alt);
        // 5. Different mpr.
        let (le_mpr, diff_mpr, _) = push_test_root(&mut g, "diff_mpr", "t", s0, fs0);
        g.entries[le_mpr.0 as usize].mpr = MprSet::from_bits(1);
        // 6. Different stem_name.
        let (le_sn, diff_sn, _) = push_test_root(&mut g, "diff_sn", "t", s0, fs0);
        g.entries[le_sn.0 as usize].allomorphs[0].stem_name = Some(stem_name);
        // 7. Different environments.
        let (le_env1, diff_env1, _) = push_test_root(&mut g, "diff_env1", "t", s0, fs0);
        g.entries[le_env1.0 as usize].allomorphs[0].environments = vec![env_req];
        let (le_env2, diff_env2, _) = push_test_root(&mut g, "diff_env2", "t", s0, fs0);
        g.entries[le_env2.0 as usize].allomorphs[0].environments = vec![env_exc];
        // 8. Different allomorph properties.
        let (le_aprop, diff_aprop, _) = push_test_root(&mut g, "diff_aprop", "t", s0, fs0);
        g.entries[le_aprop.0 as usize].allomorphs[0].properties = vec![("p".into(), "1".into())];
        // 9. Different morpheme properties.
        let (_, diff_mprop, m_prop) = push_test_root(&mut g, "diff_mprop", "t", s0, fs0);
        g.morphemes[m_prop.0 as usize].properties = vec![("mp".into(), "1".into())];
        // 10. Different partial flag.
        let (le_part, diff_part, _) = push_test_root(&mut g, "diff_part", "t", s0, fs0);
        g.entries[le_part.0 as usize].partial_reason =
            Some(PartialMorphemeReason::StemWithoutCategory);
        // 11. Pattern allomorph.
        let (le_pat, pat_allo, _) = push_test_root(&mut g, "pat", "t", s0, fs0);
        g.entries[le_pat.0 as usize].allomorphs[0].is_pattern = true;
        // 12. Family member.
        let (le_fam, fam_allo, _) = push_test_root(&mut g, "fam", "t", s0, fs0);
        let fid = FamilyId(g.families.len() as u32);
        g.families.push(FamilyDef {
            name: None,
            entries: vec![le_fam],
        });
        g.entries[le_fam.0 as usize].family = Some(fid);
        // 13. Disjunctive multi-allomorph entry.
        let (le_multi, multi_a0, _) = push_test_root(&mut g, "multi", "t", s0, fs0);
        let multi_a1 = AllomorphId(g.allomorph_owners.len() as u32);
        g.allomorph_owners.push(AllomorphOwner::Root(le_multi, 1));
        let extra_shape = g.entries[le_multi.0 as usize].allomorphs[0]
            .shape
            .shape
            .clone();
        g.entries[le_multi.0 as usize]
            .allomorphs
            .push(RootAllomorphDef {
                id: multi_a1,
                xml_key: "multi_a1".into(),
                shape: SegmentedText {
                    text: "t".into(),
                    shape: extra_shape,
                },
                is_bound: false,
                environments: Vec::new(),
                co_occurrence: Vec::new(),
                properties: Vec::new(),
                stem_name: None,
                is_pattern: false,
            });
        // 14. Morpheme co-occurrence: primary and other (require + non-Anywhere adjacency).
        let (_, mco_prim, m_prim) = push_test_root(&mut g, "mco_prim", "t", s0, fs0);
        let (_, mco_other, m_other) = push_test_root(&mut g, "mco_other", "t", s0, fs0);
        g.morphemes[m_prim.0 as usize]
            .co_occurrence
            .push(MorphemeCoOccurrenceRuleDef {
                require: true,
                others: vec![m_other],
                adjacency: CoOccurrenceAdjacency::AdjacentToLeft,
                source_guid: None,
            });
        // 15. Allomorph co-occurrence: primary and other (referenced by another root and an affix).
        let (le_aco_prim, aco_prim, _) = push_test_root(&mut g, "aco_prim", "t", s0, fs0);
        let (_, aco_other, _) = push_test_root(&mut g, "aco_other", "t", s0, fs0);
        let (_, aco_affix_other, _) = push_test_root(&mut g, "aco_affix_other", "t", s0, fs0);
        g.entries[le_aco_prim.0 as usize].allomorphs[0]
            .co_occurrence
            .push(AllomorphCoOccurrenceRuleDef {
                require: false,
                others: vec![aco_other],
                adjacency: CoOccurrenceAdjacency::Anywhere,
                source_guid: None,
            });
        let affix_allo_id = AllomorphId(g.allomorph_owners.len() as u32);
        let affix_mrule_id = MRuleId(g.mrules.len() as u32);
        g.allomorph_owners
            .push(AllomorphOwner::Affix(affix_mrule_id, 0));
        let affix_mor_id = pg_grammar_model::model::MorphemeId(g.morphemes.len() as u32);
        g.morphemes.push(pg_grammar_model::model::MorphemeInfo {
            xml_key: "m_affix".into(),
            source_msa_guid: None,
            source_msa_class: None,
            source_infl_type_guid: None,
            owner: None,
            morph_id: Some("affix-".into()),
            gloss: None,
            stratum: s0,
            properties: Vec::new(),
            co_occurrence: Vec::new(),
        });
        g.mrules.push(MorphRuleDef::AffixProcess(
            pg_grammar_model::model::AffixProcessRuleDef {
                morpheme: affix_mor_id,
                name: Some("affix".into()),
                blockable: false,
                partial_reason: None,
                max_apps: 1,
                required_syn_fs: fs0,
                out_syn_fs: fs0,
                obligatory_features: Vec::new(),
                required_stem_name: None,
                allomorphs: vec![AffixAllomorphDef {
                    id: affix_allo_id,
                    xml_key: "a_affix".into(),
                    environments: Vec::new(),
                    env_guids: Vec::new(),
                    co_occurrence: vec![AllomorphCoOccurrenceRuleDef {
                        require: true,
                        others: vec![aco_affix_other],
                        adjacency: CoOccurrenceAdjacency::SomewhereToRight,
                        source_guid: None,
                    }],
                    required_syn_fs: fs0,
                    vars: VarTable::default(),
                    required_mpr: MprSet::EMPTY,
                    excluded_mpr: MprSet::EMPTY,
                    out_mpr: MprSet::EMPTY,
                    redup_hint: ReduplicationHint::Implicit,
                    lhs: Vec::new(),
                    rhs: Vec::new(),
                    properties: Vec::new(),
                }],
                is_template_rule: false,
                is_clitic_rule: None,
            },
        ));

        let (canonical, members) = build_equiv_roots(&g);
        for unmerged in [
            base,
            diff_stratum,
            diff_shape,
            diff_bound,
            diff_fs,
            diff_mpr,
            diff_sn,
            diff_env1,
            diff_env2,
            diff_aprop,
            diff_mprop,
            diff_part,
            pat_allo,
            fam_allo,
            multi_a0,
            multi_a1,
            mco_prim,
            mco_other,
            aco_prim,
            aco_other,
            aco_affix_other,
        ] {
            assert_eq!(
                canonical[unmerged.0 as usize], None,
                "allomorph {unmerged:?} must not merge"
            );
        }
        assert!(
            !members.contains_key(&base),
            "base root must have no merged equivalents"
        );
    }
}
