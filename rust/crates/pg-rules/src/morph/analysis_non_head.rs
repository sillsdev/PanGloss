use super::affixed_filter::IndexSet;
use super::affixed_non_head::{self, rule_takes_affixed_non_head, FirstMemberEnds};
use super::analysis_affix::AnalysisLhs;
use super::analysis_syntactic::{compound_gate, observed_syn_unifiable};
use super::lanes::{cd_set_of, fit_cow, group_name};
use super::transfer::{absorb_stars, claimed_nodes, freeze_out, is_star, Origin, OutNode};
use crate::stats::{MRuleStatsCtx, ObjectKind, OverlayPhase};
use crate::stratum::NonHeadRootFilter;
use crate::word::{MorphRecord, Word};
use pg_fst::{Fst, FstResult, Segment};
use pg_grammar_model::model::{
    AllomorphId, CompoundingRuleDef, CompoundingSubruleDef, Grammar, LexEntryDef, MorphemeId,
    OutputAction, PartRef, RootAllomorphDef, StratumId, TableId,
};
use pg_shape::Shape;

/// A single non-head part, copied first and nowhere else, that cannot capture nothing: every match's non-head is then a verbatim left-edge copy of input segments.
pub(super) fn non_head_is_left_edge_copy(
    sr: &CompoundingSubruleDef,
    lhs: &AnalysisLhs,
    g: &Grammar,
    table: TableId,
) -> bool {
    sr.non_head_lhs.len() == 1
        && matches!(
            sr.rhs.first(),
            Some(OutputAction::Copy(PartRef::NonHead(0)))
        )
        && sr.rhs.iter().skip(1).all(|a| {
            !matches!(
                a,
                OutputAction::Copy(PartRef::NonHead(_))
                    | OutputAction::Modify(PartRef::NonHead(_), _)
            )
        })
        && lhs.captured.get("n0") == Some(&1)
        && !lhs.modify.contains_key("n0")
        && lhs.merged.is_empty()
        && crate::grammar_facts::min_segments(g, table, &sr.non_head_lhs[0]) >= 1
}

/// The input span `[start, end)` of this split's first member when it is a verbatim copy of input segments after only optional ones, within `len` prefix ends; computed once per split for the skip check and the walk. It is the span `generate_shape` copies, deletion stars beside the capture included.
pub(super) fn first_member_span(
    lhs: &AnalysisLhs,
    fst: &Fst,
    result: &FstResult,
    segs: &[Segment],
    shape: &Shape,
    node_of: &[usize],
    len: usize,
) -> Option<(usize, usize)> {
    let (start, end) = fst.get_offsets(&group_name("n0", 0), &result.registers)?;
    let claimed = claimed_nodes(lhs, fst, result, node_of.len());
    let (start, end) = absorb_stars(shape, node_of, &claimed, start, end);
    let (start, end) = (start as usize, end as usize);
    (start <= end && end < len && segs.get(..start)?.iter().all(|s| s.optional))
        .then_some((start, end))
}

/// Active root strata for one compounding rule application; keeps a single stratum inline to avoid heap allocation when `k == 0` or no earlier stratum applies.
#[derive(Clone, Debug)]
pub(super) enum ActiveStrata {
    One([StratumId; 1]),
    Many(Vec<StratumId>),
}

impl ActiveStrata {
    pub(super) fn one(s: StratumId) -> Self {
        Self::One([s])
    }

    pub(super) fn as_slice(&self) -> &[StratumId] {
        match self {
            Self::One(one) => one.as_slice(),
            Self::Many(many) => many.as_slice(),
        }
    }
}

/// Active root strata a compounding rule in `k` searches for non-heads, in `0..=k` order (`[k]` when `k == 0` or no earlier stratum holds grammar or extra roots on the same character table).
pub(super) fn active_non_head_strata(
    g: &Grammar,
    k: StratumId,
    filter: NonHeadRootFilter<'_>,
) -> ActiveStrata {
    if k.0 == 0 {
        return ActiveStrata::one(k);
    }
    // Shapes are encoded with stratum `k`'s table, so earlier strata on a different table are skipped.
    let target_table = g.strata[k.0 as usize].table;
    let mut extra = Vec::new();
    for s in (0..k.0).map(StratumId) {
        if g.strata[s.0 as usize].table == target_table
            && (!g.strata[s.0 as usize].entries.is_empty() || filter.has_extra_roots_in(s))
        {
            extra.push(s);
        }
    }
    if extra.is_empty() {
        ActiveStrata::one(k)
    } else {
        extra.push(k);
        ActiveStrata::Many(extra)
    }
}

/// Elementwise OR of `eligible_prefix_ends` across `active_strata`; `None` if any stratum gives no answer or mismatches length.
fn eligible_prefix_ends_in(
    filter: NonHeadRootFilter<'_>,
    active_strata: &[StratumId],
    required: pg_featstruct::FsId,
    prod: &pg_grammar_model::model::MprSet,
    probe: &Shape,
) -> Option<Vec<bool>> {
    let (&first, rest) = active_strata.split_first()?;
    let mut ends = filter.eligible_prefix_ends(first, required, prod, probe)?;
    for &s in rest {
        let more = filter.eligible_prefix_ends(s, required, prod, probe)?;
        if more.len() != ends.len() {
            return None;
        }
        for (a, b) in ends.iter_mut().zip(more) {
            *a |= b;
        }
    }
    Some(ends)
}

/// Prefix-length eligibility vector, keeping all-false skips allocation-free.
pub(super) enum PrefixEnds {
    SkipAll(usize),
    Bits(Vec<bool>),
}

impl PrefixEnds {
    pub(super) fn none_eligible(&self) -> bool {
        match self {
            Self::SkipAll(_) => true,
            Self::Bits(bits) => !bits.iter().any(|&eligible| eligible),
        }
    }

    pub(super) fn as_bools(&self) -> std::borrow::Cow<'_, [bool]> {
        match self {
            Self::SkipAll(len) => std::borrow::Cow::Owned(vec![false; *len]),
            Self::Bits(bits) => std::borrow::Cow::Borrowed(bits.as_slice()),
        }
    }

    pub(super) fn from_bools(bits: Vec<bool>) -> Self {
        if bits.iter().any(|&eligible| eligible) {
            Self::Bits(bits)
        } else {
            Self::SkipAll(bits.len())
        }
    }

    pub(super) fn from_mask(masks: &[u64], bit: u64) -> Self {
        if masks.iter().any(|&m| m & bit != 0) {
            Self::Bits(masks.iter().map(|&m| m & bit != 0).collect())
        } else {
            Self::SkipAll(masks.len())
        }
    }
}

/// Whether any subrule copies a single non-head part first.
pub(super) fn rule_has_left_edge_non_head(rule: &CompoundingRuleDef) -> bool {
    rule.subrules.iter().any(|sr| {
        sr.non_head_lhs.len() == 1
            && matches!(
                sr.rhs.first(),
                Some(OutputAction::Copy(PartRef::NonHead(0)))
            )
    })
}

/// Elementwise OR of `eligible_prefix_ends_batch` across `active_strata`; `None` if any stratum gives no answer or mismatches length.
fn eligible_prefix_ends_batch_in(
    filter: NonHeadRootFilter<'_>,
    active_strata: &[StratumId],
    specs: &[(pg_featstruct::FsId, &pg_grammar_model::model::MprSet)],
    probe: &Shape,
) -> Option<Vec<u64>> {
    let (&first, rest) = active_strata.split_first()?;
    let mut ends = filter.eligible_prefix_ends_batch(first, specs, probe)?;
    for &s in rest {
        let more = filter.eligible_prefix_ends_batch(s, specs, probe)?;
        if more.len() != ends.len() {
            return None;
        }
        for (a, b) in ends.iter_mut().zip(more) {
            *a |= b;
        }
    }
    Some(ends)
}

/// One shape's shared bare non-head prefix walk across a stratum's admitted bare left-edge compounding rules.
pub(crate) struct BarePrefixBatch {
    table: TableId,
    stratum: StratumId,
    active_strata: ActiveStrata,
    probe: Shape,
    specs: Vec<(pg_featstruct::FsId, pg_grammar_model::model::MprSet)>,
    chunks: Vec<Option<Vec<u64>>>,
}

impl BarePrefixBatch {
    /// Walks all admitted bare left-edge compounding rules in `stratum` whose head gate admits `word` once per 64-spec chunk.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build(
        g: &Grammar,
        stratum: StratumId,
        table: TableId,
        word: &Word,
        node_of: &[usize],
        filter: NonHeadRootFilter<'_>,
        admitted_mrules: Option<&[bool]>,
    ) -> Option<Self> {
        let mut specs: Vec<(pg_featstruct::FsId, pg_grammar_model::model::MprSet)> = Vec::new();
        for &mrid in &g.strata[stratum.0 as usize].mrules {
            if admitted_mrules.is_some_and(|a| !a[mrid.0 as usize]) {
                continue;
            }
            let pg_grammar_model::model::MorphRuleDef::Compounding(r) = &g.mrules[mrid.0 as usize]
            else {
                continue;
            };
            if r.subrules.is_empty()
                || rule_takes_affixed_non_head(r)
                || r.require_affixed_non_head
                || !rule_has_left_edge_non_head(r)
                || word.trail.count_of(mrid) >= u32::from(r.max_apps)
                || crate::cache::owning_table_for_mrule(g, mrid) != Some(table)
                || !crate::morph::ana_syn_gate(g, r.head_required_syn_fs, r.out_syn_fs, word, None)
            {
                continue;
            }
            if !specs.iter().any(|(req, prod)| {
                *req == r.non_head_required_syn_fs && *prod == r.non_head_prod_restrictions_mpr
            }) {
                specs.push((
                    r.non_head_required_syn_fs,
                    r.non_head_prod_restrictions_mpr.clone(),
                ));
            }
        }
        if specs.is_empty() {
            return None;
        }
        let active_strata = active_non_head_strata(g, stratum, filter);
        let probe = build_probe(g, word, node_of);
        let mut chunks = Vec::with_capacity(specs.len().div_ceil(64));
        for chunk in specs.chunks(64) {
            let refs: Vec<(pg_featstruct::FsId, &pg_grammar_model::model::MprSet)> =
                chunk.iter().map(|(req, prod)| (*req, prod)).collect();
            let ans =
                eligible_prefix_ends_batch_in(filter, active_strata.as_slice(), &refs, &probe).map(
                    |mut masks| {
                        reach_over_stars_mask(&mut masks, &word.shape, node_of);
                        masks
                    },
                );
            if ans.is_none() && pg_fst::work::stopped() {
                return None;
            }
            chunks.push(ans);
        }
        Some(Self {
            table,
            stratum,
            active_strata,
            probe,
            specs,
            chunks,
        })
    }

    pub(super) fn matches(&self, table: TableId, stratum: StratumId) -> bool {
        self.table == table && self.stratum == stratum
    }

    pub(super) fn ends_for(
        &self,
        required: pg_featstruct::FsId,
        prod: &pg_grammar_model::model::MprSet,
    ) -> Option<PrefixEnds> {
        let idx = self
            .specs
            .iter()
            .position(|(req, p)| *req == required && p == prod)?;
        let masks = self.chunks.get(idx / 64)?.as_deref()?;
        Some(PrefixEnds::from_mask(masks, 1u64 << (idx % 64)))
    }

    pub(super) fn active_strata(&self) -> &ActiveStrata {
        &self.active_strata
    }

    pub(super) fn probe(&self) -> &Shape {
        &self.probe
    }
}

/// Freezes the input word's segments as the non-head search sees any prefix of them.
fn build_probe(g: &Grammar, word: &Word, node_of: &[usize]) -> Shape {
    let nodes: Vec<OutNode<'_>> = node_of
        .iter()
        .map(|&p| OutNode {
            kind: word.shape.kind(p),
            char_def: word.shape.char_def(p),
            lanes: fit_cow(g, word.shape.node_lanes(p)),
            optional: word.shape.flags(p).is_optional(),
            iterative: word.shape.flags(p).is_iterative(),
            pinned: word.shape.flags(p).is_pinned(),
            origin: Origin::Head(p - 1),
            cd_set: cd_set_of(&word.shape, p),
            unresolved_variables: Vec::new(),
            generated_full: Vec::new(),
        })
        .collect();
    freeze_out(g, &nodes)
}

/// What the left-anchored walk of one compounding rule application's input knows about its first members; discarded with the application.
pub(super) struct NonHeadPrefix<'f> {
    /// Element `k`: some root the rule would keep can match a verbatim copy of the first `k` segments (after optional ones skipped).
    pub(super) ends: PrefixEnds,
    /// Without the rule's non-head productivity restriction: the ends a recorded parse names its dropped splits from. `None` when the restriction is empty or the parse is not recorded.
    pub(super) report_ends: Option<Vec<bool>>,
    pub(super) active_strata: ActiveStrata,
    pub(super) filter: NonHeadRootFilter<'f>,
    pub(super) first_members: std::cell::RefCell<FirstMembers<'f>>,
    /// The input's segments as the non-head search sees any prefix of them; omitted on allocation-free skip-all walks.
    pub(super) probe: Option<Shape>,
    /// For a rule that takes an affixed non-head: by prefix length, the rules that can be outermost in one that ends there; `ends` covers these ends too.
    pub(super) affixed: Option<std::rc::Rc<FirstMemberEnds>>,
}

type WalkSlot<'f> = Option<Option<Box<dyn crate::stratum::PrefixRoots + 'f>>>;

/// Lazy per-stratum first-member walks of one rule application.
pub(super) enum FirstMembers<'f> {
    One(StratumId, WalkSlot<'f>),
    Many(Vec<(StratumId, WalkSlot<'f>)>),
}

impl<'f> FirstMembers<'f> {
    fn new(active_strata: &[StratumId]) -> Self {
        match active_strata {
            &[s] => Self::One(s, None),
            many => Self::Many(many.iter().map(|&s| (s, None)).collect()),
        }
    }

    fn slot_mut(&mut self, stratum: StratumId) -> Option<&mut WalkSlot<'f>> {
        match self {
            Self::One(s, slot) => (*s == stratum).then_some(slot),
            Self::Many(slots) => slots
                .iter_mut()
                .find(|(s, _)| *s == stratum)
                .map(|(_, slot)| slot),
        }
    }
}

impl<'f> NonHeadPrefix<'f> {
    /// The same input answered without the productivity restriction, for the recorded replay.
    pub(super) fn report_view(&self) -> Option<NonHeadPrefix<'f>> {
        Some(NonHeadPrefix {
            ends: PrefixEnds::from_bools(self.report_ends.clone()?),
            report_ends: None,
            active_strata: self.active_strata.clone(),
            filter: self.filter,
            first_members: std::cell::RefCell::new(FirstMembers::new(
                self.active_strata.as_slice(),
            )),
            probe: self.probe.clone(),
            affixed: self.affixed.clone(),
        })
    }
}

impl NonHeadPrefix<'_> {
    /// The roots `stratum`'s search would return on this split's first member `nh_shape`, whose span `first_member_span` gave; `None` sends the split to the search.
    pub(super) fn roots_of_split_in(
        &self,
        start: usize,
        end: usize,
        stratum: StratumId,
        nh_shape: &Shape,
    ) -> Option<Vec<crate::word::ResolvedRoot>> {
        let mut first_members = self.first_members.borrow_mut();
        let slot = first_members.slot_mut(stratum)?;
        if slot.is_none() {
            let probe = self.probe.clone()?;
            *slot = Some(self.filter.prefix_roots(stratum, probe));
        }
        slot.as_mut()?.as_mut()?.roots_at(start, end, nh_shape)
    }
}

/// Which input prefix lengths can end a first member the rule would keep; `None` leaves every subrule on the per-split search.
#[allow(clippy::too_many_arguments)]
pub(super) fn non_head_prefix_walk<'f>(
    g: &Grammar,
    table: TableId,
    word: &Word,
    rule: &CompoundingRuleDef,
    node_of: &[usize],
    root_filter: Option<NonHeadRootFilter<'f>>,
    recorded: bool,
    counted: bool,
    affixed_ctx: Option<affixed_non_head::Ctx<'_>>,
    dispatch: Option<&super::dispatch_shape::DispatchShape<'_>>,
    admitted_mrules: Option<&[bool]>,
) -> Option<NonHeadPrefix<'f>> {
    let filter = root_filter?;
    if !rule_has_left_edge_non_head(rule) {
        return None;
    }
    let wants_report = recorded && !rule.non_head_prod_restrictions_mpr.is_empty();
    let compute_report =
        |active_slice: &[StratumId], probe: &Shape, affixed: Option<&FirstMemberEnds>| {
            if !wants_report {
                return None;
            }
            let _free = pg_fst::work::active_budget().map(|budget| {
                if counted {
                    budget.suspend_counted()
                } else {
                    budget.suspend()
                }
            });
            if rule.require_affixed_non_head {
                return affixed.map(|affixed| {
                    let mut ends = with_affixed(None, &affixed.outermost);
                    reach_over_stars(&mut ends, &word.shape, node_of);
                    ends
                });
            }
            eligible_prefix_ends_in(
                filter,
                active_slice,
                rule.non_head_required_syn_fs,
                &pg_grammar_model::model::MprSet::EMPTY,
                probe,
            )
            .map(|bare| match affixed {
                Some(affixed) => with_affixed(Some(&bare), &affixed.outermost),
                None => bare,
            })
            .map(|mut ends| {
                reach_over_stars(&mut ends, &word.shape, node_of);
                ends
            })
        };
    if rule.require_affixed_non_head && !rule_takes_affixed_non_head(rule) {
        return Some(NonHeadPrefix {
            ends: PrefixEnds::SkipAll(node_of.len() + 1),
            report_ends: None,
            first_members: std::cell::RefCell::new(FirstMembers::new(&[])),
            active_strata: ActiveStrata::Many(Vec::new()),
            filter,
            probe: None,
            affixed: None,
        });
    }
    if !rule_takes_affixed_non_head(rule) {
        if let Some(dispatch) = dispatch {
            if let Some(answer) = dispatch.bare_prefix_ends(
                g,
                word.stratum,
                table,
                word,
                node_of,
                filter,
                rule,
                admitted_mrules,
                compute_report,
            ) {
                return Some(NonHeadPrefix {
                    ends: answer.ends,
                    report_ends: answer.report_ends,
                    first_members: std::cell::RefCell::new(FirstMembers::new(
                        answer.active_strata.as_slice(),
                    )),
                    active_strata: answer.active_strata,
                    filter,
                    probe: answer.probe,
                    affixed: None,
                });
            }
        }
    }
    let active_strata = active_non_head_strata(g, word.stratum, filter);
    let active_slice = active_strata.as_slice();
    // The input's segments as the non-head search will see any prefix of them: the same copy `generate_shape` makes of each, frozen once.
    let probe = build_probe(g, word, node_of);
    let mut affixed = None;
    // A first member whose root fails the rule's productivity restriction is dropped after the search, so the walk drops it too.
    let ends = if rule_takes_affixed_non_head(rule) {
        let found = affixed_non_head::first_member_ends(
            g,
            rule,
            affixed_ctx,
            word.stratum,
            active_slice,
            &probe,
            filter,
        )?;
        let mut ends = with_affixed(found.bare.as_deref(), &found.outermost);
        reach_over_stars(&mut ends, &word.shape, node_of);
        affixed = Some(found);
        PrefixEnds::from_bools(ends)
    } else {
        let mut ends = eligible_prefix_ends_in(
            filter,
            active_slice,
            rule.non_head_required_syn_fs,
            &rule.non_head_prod_restrictions_mpr,
            &probe,
        )?;
        reach_over_stars(&mut ends, &word.shape, node_of);
        PrefixEnds::from_bools(ends)
    };
    // A recorded parse names those drops, with its work suspended so it spends what an unrecorded one does.
    let report_ends = compute_report(active_slice, &probe, affixed.as_deref());
    let keep_probe = !ends.none_eligible() || report_ends.is_some();
    Some(NonHeadPrefix {
        ends,
        report_ends,
        first_members: std::cell::RefCell::new(FirstMembers::new(active_slice)),
        active_strata,
        filter,
        probe: keep_probe.then_some(probe),
        affixed,
    })
}

/// A capture ending before a deletion star yields a first member that may reach to any end inside that run (`absorb_stars`), so it may end a member wherever one of those ends can.
fn reach_over_stars(ends: &mut [bool], shape: &Shape, node_of: &[usize]) {
    for k in (0..node_of.len()).rev() {
        if is_star(shape, node_of[k]) && ends.get(k + 1) == Some(&true) {
            ends[k] = true;
        }
    }
}

/// Bitmask counterpart of `reach_over_stars`.
fn reach_over_stars_mask(ends: &mut [u64], shape: &Shape, node_of: &[usize]) {
    for k in (0..node_of.len()).rev() {
        if is_star(shape, node_of[k]) {
            if let Some(&next) = ends.get(k + 1) {
                ends[k] |= next;
            }
        }
    }
}

/// The prefix lengths where a first member can end when it may be a bare root (`bare`; without it every length counts) or carry affixes.
fn with_affixed(bare: Option<&[bool]>, outermost: &[IndexSet]) -> Vec<bool> {
    match bare {
        Some(bare) => bare
            .iter()
            .zip(outermost)
            .map(|(root, rules)| *root || !rules.is_empty())
            .collect(),
        None => vec![true; outermost.len()],
    }
}

/// C#'s root-allomorph gates and pin, past the search: builds a resolved non-head `Word` per surviving root allomorph so `attribute_morphs` and `synth_compound`'s non-head gate see real data; an empty result meaningfully discards the whole split. The gates, pin and resolved `Word` for each root found, in order.
pub(super) fn resolve_found_non_head_roots(
    g: &Grammar,
    rule: &CompoundingRuleDef,
    found: Vec<crate::word::ResolvedRoot>,
    stratum: StratumId,
    mstats: Option<MRuleStatsCtx>,
    mut prod_rejected: Option<&mut Vec<Word>>,
) -> Vec<Word> {
    let mut out = Vec::new();
    for resolved in found {
        if !pg_fst::work::consume() {
            return Vec::new();
        }
        let crate::word::ResolvedRoot::Grammar(allo_id, le_id) = resolved else {
            let crate::word::ResolvedRoot::Supplied(root) = resolved else {
                unreachable!()
            };
            let admitted = {
                if let Some(m) = mstats {
                    m.stats
                        .record_overlay_attempt(stratum, OverlayPhase::Gate, 0);
                }
                let _gate_time = mstats.map(|m| m.stats.time_overlay(stratum, OverlayPhase::Gate));
                observed_syn_unifiable(g, mstats, rule.non_head_required_syn_fs, &root.syn_fs)
                    && compound_gate(mstats, &rule.non_head_prod_restrictions_mpr, &root.mpr)
            };
            if !admitted {
                continue;
            }
            let _materialize_time =
                mstats.map(|m| m.stats.time_overlay(stratum, OverlayPhase::Materialize));
            let table = &g.char_tables[g.strata[root.stratum.0 as usize].table.0 as usize];
            let Ok(shape) =
                crate::shape_feat::segment_with_features(g, table, &root.lexical_spelling)
            else {
                continue;
            };
            if let Some(m) = mstats {
                m.stats.record_overlay_attempt(
                    stratum,
                    OverlayPhase::Materialize,
                    shape.len() as u64,
                );
            }
            let mut nh = Word::new(shape, root.stratum);
            nh.syn_fs = root.syn_fs.clone();
            nh.mpr = root.mpr.clone();
            nh.root_allomorph = Some(AllomorphId::GUESSED);
            nh.set_root_runtime_id(Some(root.realization_id.clone()));
            nh.morphs = vec![
                MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                    .with_runtime_root(crate::word::RuntimeRoot::Supplied(root)),
            ];
            out.push(nh);
            continue;
        };
        let entry = &g.entries[le_id.0 as usize];
        if !observed_syn_unifiable(
            g,
            mstats,
            rule.non_head_required_syn_fs,
            g.fs_interner.get(entry.syn_fs),
        ) {
            continue;
        }
        if !compound_gate(mstats, &rule.non_head_prod_restrictions_mpr, &entry.mpr) {
            // C# `AnalysisCompoundingRule` reports each such root allomorph (`NonHeadProdRestrictMprFeatures`); only a traced caller asks to see them.
            if let Some(rejected) = prod_rejected.as_deref_mut() {
                if let Some(allo) = entry.allomorphs.iter().find(|allo| allo.id == allo_id) {
                    rejected.push(lexicon_non_head_word(g, entry, allo_id, allo));
                }
            }
            continue;
        }
        let Some((allo_idx, allo)) = entry
            .allomorphs
            .iter()
            .enumerate()
            .find(|(_, allo)| allo.id == allo_id)
        else {
            continue;
        };
        if let Some(m) = mstats {
            m.stats
                .record_lex_entry_attempt(stratum, le_id, allo_idx as u32 + 1);
        }
        let _lex_time = mstats.map(|m| {
            m.stats.time_enter(
                ObjectKind::LexEntry,
                stratum,
                le_id.0,
                allo_idx as u32 + 1,
                crate::stats::Direction::Analysis,
            )
        });
        out.push(lexicon_non_head_word(g, entry, allo_id, allo));
    }
    out
}

/// The resolved non-head `Word` for one lexicon root allomorph.
pub(super) fn lexicon_non_head_word(
    g: &Grammar,
    entry: &LexEntryDef,
    allo_id: AllomorphId,
    allo: &RootAllomorphDef,
) -> Word {
    let root_stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
    let table = &g.char_tables[g.strata[root_stratum.0 as usize].table.0 as usize];
    let shape = crate::shape_feat::segment_with_features(g, table, &allo.shape.text)
        .unwrap_or_else(|_| allo.shape.shape.clone());
    let mut nh = Word::new(shape, root_stratum);
    nh.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
    nh.mpr = entry.mpr.clone();
    nh.flags.set_is_partial(entry.is_partial());
    nh.root_allomorph = Some(allo_id);
    nh.morphs = vec![MorphRecord::new(allo_id, entry.morpheme, 0)];
    nh
}
