//! What the rules of one dispatch set share about the shape they unapply: the edge index rows, the matcher segments and the one charged lookup step. Dropped with the set.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};

use pg_fst::Segment;
use pg_grammar_model::model::{
    AffixProcessRuleDef, CompoundingRuleDef, Grammar, MRuleId, StratumId, TableId,
};
use pg_shape::Shape;

use super::affixed_non_head::FirstMemberEnds;
use super::analysis_non_head::{ActiveStrata, BarePrefixBatch, PrefixEnds};
use super::edge_index::EdgeCandidates;
use super::transfer::segs_of;
use crate::cache::{owning_table_for_morpheme, RuleCache};
use crate::stratum::NonHeadRootFilter;
use crate::word::Word;

/// A shape's analysis matcher segments and the shape node of each, as [`segs_of`] builds them.
pub(crate) type ShapeSegments = (Vec<Segment>, Vec<usize>);

pub(crate) struct DispatchShape<'a> {
    rows: Option<EdgeCandidates<'a>>,
    charged: Cell<bool>,
    segments: OnceCell<(TableId, ShapeSegments)>,
    bare_prefix: RefCell<Option<BarePrefixBatch>>,
}

/// One rule's prefix-walk answer taken from the shared per-shape batch.
pub(super) struct BarePrefixAnswer {
    pub(super) active_strata: ActiveStrata,
    pub(super) probe: Option<Shape>,
    pub(super) ends: PrefixEnds,
    pub(super) report_ends: Option<Vec<bool>>,
}

impl<'a> DispatchShape<'a> {
    pub(crate) fn new(rows: Option<EdgeCandidates<'a>>) -> Self {
        Self {
            rows,
            charged: Cell::new(false),
            segments: OnceCell::new(),
            bare_prefix: RefCell::new(None),
        }
    }

    /// Returns this rule's bare non-head prefix ends from the shared per-shape batch walk, building it once.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bare_prefix_ends(
        &self,
        g: &Grammar,
        stratum: StratumId,
        table: TableId,
        word: &Word,
        node_of: &[usize],
        filter: NonHeadRootFilter<'_>,
        rule: &CompoundingRuleDef,
        admitted_mrules: Option<&[bool]>,
        compute_report: impl FnOnce(&[StratumId], &Shape, Option<&FirstMemberEnds>) -> Option<Vec<bool>>,
    ) -> Option<BarePrefixAnswer> {
        if pg_fst::work::suspended() {
            return None;
        }
        let mut slot = self.bare_prefix.borrow_mut();
        if slot.as_ref().is_none_or(|b| !b.matches(table, stratum)) {
            let built =
                BarePrefixBatch::build(g, stratum, table, word, node_of, filter, admitted_mrules)?;
            *slot = Some(built);
        }
        let batch = slot.as_ref()?;
        let ends = batch.ends_for(
            rule.non_head_required_syn_fs,
            &rule.non_head_prod_restrictions_mpr,
        )?;
        let report_ends = compute_report(batch.active_strata().as_slice(), batch.probe(), None);
        let probe = (!ends.none_eligible() || report_ends.is_some()).then(|| batch.probe().clone());
        Some(BarePrefixAnswer {
            active_strata: batch.active_strata().clone(),
            probe,
            ends,
            report_ends,
        })
    }

    /// Whether the edge index alone says no allomorph of `rule` can match.
    pub(crate) fn index_rejects(&self, rule: MRuleId) -> bool {
        self.rows.as_ref().is_some_and(|rows| rows.rejects(rule))
    }

    /// True once per set, for the step the set's refusals share.
    pub(crate) fn charge_needed(&self) -> bool {
        !self.charged.replace(true)
    }

    /// `shape`'s segments in `table`, and whether this call built them. Every call of one set must pass the same shape.
    pub(crate) fn segments(
        &self,
        g: &Grammar,
        table: TableId,
        shape: &Shape,
    ) -> (Cow<'_, ShapeSegments>, bool) {
        let mut built = false;
        let (kept_table, kept) = self.segments.get_or_init(|| {
            built = true;
            (table, segs_of(g, table, shape, false))
        });
        if *kept_table == table {
            (Cow::Borrowed(kept), built)
        } else {
            (Cow::Owned(segs_of(g, table, shape, false)), true)
        }
    }

    /// The first allomorph of `rule` that can match `shape` at its edges, or `None` when the whole rule cannot; and whether asking built the segments.
    pub(crate) fn first_fit(
        &self,
        g: &Grammar,
        cache: &RuleCache,
        rule: &AffixProcessRuleDef,
        shape: &Shape,
    ) -> (Option<usize>, bool) {
        let table = owning_table_for_morpheme(g, rule.morpheme).unwrap_or(TableId(0));
        let (segments, built) = self.segments(g, table, shape);
        let first = rule.allomorphs.iter().position(|allo| {
            cache
                .allomorph(allo.id)
                .ana_lhs
                .as_deref()
                .is_some_and(|(_, lhs)| !lhs.edge_rejects(&segments.0))
        });
        (first, built)
    }
}

/// What dispatch already learned about a rule it hands on to be attempted.
#[derive(Clone, Copy)]
pub(crate) struct Dispatched<'a> {
    pub(crate) shape: &'a DispatchShape<'a>,
    /// [`DispatchShape::first_fit`]'s answer.
    pub(crate) first_fit: usize,
}

impl Dispatched<'_> {
    /// Whether allomorph `index` cannot match at the edges; `test` runs only for one dispatch did not decide.
    pub(crate) fn edge_refused(
        dispatched: Option<Self>,
        index: usize,
        test: impl FnOnce() -> bool,
    ) -> bool {
        match dispatched.map(|d| d.first_fit) {
            Some(fit) if index < fit => true,
            Some(fit) if index == fit => false,
            _ => test(),
        }
    }
}
