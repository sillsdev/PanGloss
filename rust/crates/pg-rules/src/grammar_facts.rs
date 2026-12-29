//! Immutable whole-grammar rule summary built once inside [`crate::cache::RuleCache::build`].
//!
//! Computes shared per-allomorph, per-rule, per-stratum, MPR, and mutable syntactic-path facts
//! right after `RuleCache`'s allomorph matchers are compiled, so downstream gates read precomputed
//! facts instead of re-walking `Grammar` or recompiling analysis LHS patterns.

use pg_featstruct::{FeatId, FeatureStruct, FeatureStructBuilder, FeatureValue};
use pg_grammar_model::chardef::{CharDefId, CharDefKind};
use pg_grammar_model::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, MprGroupOutput, MprSet, NaturalClassKind,
    OutputAction, PartRef, Pattern, PatternNode, PhonRuleDef, TableId,
};
use pg_shape::NodeKind;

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
            overwrite_reachable,
            trusted_overwrite_groups,
        }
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
}
