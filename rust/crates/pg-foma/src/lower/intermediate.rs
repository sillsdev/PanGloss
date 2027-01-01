//! Per-cascade feature-bundle closure; private tokens retain material until final spelling.

use std::collections::{HashMap, HashSet};

use super::block::{self, BlockPlan};
use super::Slot;
use crate::meter::{AdmissionRefusal, Meter};
use crate::replace::{BundleClosureEvidence, PhonologyLoweringError, SegAlphabet};
use foma::{options::FomaOptions, types::Fsm};
use pg_grammar::{
    chardef::{CharDefId, CharDefKind, CharDefTable},
    featsys::{FlatIndex, TYPE_SEGMENT_BITS},
    model::{
        Grammar, MorphRuleDef, NaturalClassKind, OutputAction, Pattern, PatternNode, RewriteMode,
        RewriteRuleDef, TableId,
    },
};

/// Resource containment, not a representability or production-readiness verdict.
const MAX_BUNDLES: usize = 65536;
const MAX_RETAINED_CHARGE: usize = 100 * 1024 * 1024;
const MAX_DOMAIN_PRODUCT: usize = 1024;

pub(crate) struct IntermediateBundles {
    pub(super) table: TableId,
    pub(super) rows: Vec<(CharDefId, Vec<u64>)>,
    interned: HashMap<Vec<u64>, CharDefId>,
    empty_pinned: HashSet<CharDefId>,
    // Forward edges to derived rows that still contain a zero lane, for transitive empty propagation.
    zero_edges: HashMap<CharDefId, HashSet<CharDefId>>,
    next_id: u32,
    charge: usize,
    /// How each block rule's relation is built, by rule id.
    pub(crate) blocks: HashMap<String, BlockPlan>,
    pub(crate) evidence: BundleClosureEvidence,
    /// Times a plan pass added rows and the joint fixpoint reopened.
    pub(super) reopens: usize,
}

/// One RHS node's effect on a row: authored pins, then any-value alpha lanes.
struct RhsUpdate {
    pins: Vec<(usize, u64)>,
    alpha_lanes: Vec<usize>,
    fresh: Vec<u64>,
    source: UpdateSource,
    may_be_empty: bool,
}

/// Which base rows an output node rewrites: those compatible with the focus node it rewrites, or none for a created segment, whose `fresh` row is its whole output.
/// The rows stay a superset of what synthesis reaches; `docs/design/joint-closure-focus.md` has the proof and `a_rule_rewrites_only_rows_of_its_focus_class` pins it.
enum UpdateSource {
    /// The node rewrites the segment focus node `k` matched: only rows compatible with that node (its lanes here) are bases.
    Focus(Vec<u64>),
    /// The node is built from nothing: the `fresh` row is the whole output and no base row feeds it.
    Created,
    /// The focus has no node-by-node correspondence to the output (a quantified or multi-segment focus, or a grammar without features, where rows match by spelling), so every row is a base.
    Unrestricted,
}

/// A focus row's token and one token it becomes; `None` is a deletion.
pub(super) type RowImage = (CharDefId, Option<CharDefId>);

/// A `Modify`: its pin lanes, copied alpha lanes, and whether it can produce an empty realization.
struct ModifyAction {
    pins: Vec<(usize, u64)>,
    alpha: Vec<usize>,
    may_be_empty: bool,
}

impl RhsUpdate {
    /// Whether a row is a base this update rewrites.
    fn takes(&self, base: &[u64]) -> bool {
        match &self.source {
            UpdateSource::Focus(focus) => compatible(base, &focus[..base.len().min(focus.len())]),
            UpdateSource::Created => false,
            UpdateSource::Unrestricted => true,
        }
    }

    /// Whether the node's `fresh` row is one of its outputs: a created node's whole output, never a feature change's.
    fn creates(&self) -> bool {
        !matches!(self.source, UpdateSource::Focus(_))
    }

    fn apply(&self, base: &[u64], type_lane: usize) -> Vec<u64> {
        modified_row(base, &self.pins, &self.alpha_lanes, type_lane)
    }
}

/// `base` with pins written over it and alpha lanes left unconstrained (`0`).
pub(super) fn modified_row(
    base: &[u64],
    pins: &[(usize, u64)],
    alpha: &[usize],
    type_lane: usize,
) -> Vec<u64> {
    let mut row = base.to_vec();
    for &(lane, bits) in pins {
        if lane < row.len() {
            row[lane] = bits;
        }
    }
    for &lane in alpha {
        row[lane] = 0;
    }
    row[type_lane] = TYPE_SEGMENT_BITS;
    row
}

/// Plan passes the joint fixpoint reopens for before it stops building exact plans.
const MAX_REOPENS: usize = 16;

impl IntermediateBundles {
    fn empty(table: TableId, next_id: u32) -> Self {
        Self {
            table,
            rows: Vec::new(),
            interned: HashMap::new(),
            empty_pinned: HashSet::new(),
            zero_edges: HashMap::new(),
            next_id,
            charge: 0,
            blocks: HashMap::new(),
            evidence: BundleClosureEvidence::default(),
            reopens: 0,
        }
    }

    pub(crate) fn build(
        g: &Grammar,
        table_id: TableId,
        rules: &[&RewriteRuleDef],
    ) -> Result<Self, PhonologyLoweringError> {
        let table = &g.char_tables[table_id.0 as usize];
        let first_rule = rules.first().map_or("", |rule| rule.xml_id.as_str());
        if table.len() > 0x1900 {
            return Err(Self::unavailable(first_rule));
        }
        let mut result = Self::empty(table_id, table.len() as u32);
        for (id, definition) in table.iter() {
            if definition.kind() == CharDefKind::Segment {
                let lanes = definition.feature_lanes().to_vec();
                let has_zero = lanes.contains(&0);
                let entry = *result.interned.entry(lanes.clone()).or_insert(id);
                result.push(id, lanes, first_rule)?;
                if has_zero {
                    result.mark_empty(id);
                    result.mark_empty(entry);
                }
            }
        }
        result.evidence.attested_rows = result.rows.len();
        let type_lane = g.phon_features.type_flat().0 as usize;
        result.seed_morphology(g, table_id, first_rule)?;
        for rule in rules {
            if block::is_block_rule(g, rule) || block::is_pair_rule(g, rule) {
                let plan = block::close_rule(&mut result, g, table_id, rule, false)?;
                let exact = matches!(plan, BlockPlan::Exact { .. });
                result.blocks.insert(rule.xml_id.clone(), plan);
                if exact {
                    continue;
                }
            }
            let updates = Self::rhs_updates(g, table, rule)?;
            // Expansion and epenthesis create a node instead of updating a target.
            for update in &updates {
                result.evidence.transfer_visits += 1;
                let row = update.apply(&update.fresh, type_lane);
                result.intern_marked(row, &rule.xml_id, update.may_be_empty)?;
            }
            // Rows this rule appends are visited too, covering repeated site/subrule applications.
            let mut next = 0;
            while next < result.rows.len() {
                let (base_id, base) = result.rows[next].clone();
                next += 1;
                for update in &updates {
                    result.evidence.transfer_visits += 1;
                    let row = update.apply(&base, type_lane);
                    result.intern_derived(base_id, row, &rule.xml_id, update.may_be_empty)?;
                }
            }
            result.evidence.widened_alpha_outputs += updates
                .iter()
                .map(|update| update.alpha_lanes.len())
                .sum::<usize>();
        }
        result.evidence.private_rows = result.rows.len() - result.evidence.attested_rows;
        Ok(result)
    }

    /// Rows closed under every rule, `Modify` and `InsertContext` to one joint fixpoint, then each pair rule's `Exact` plan (`Widened` over the tuple cap) over the closed rows. A pass that adds no row ends the loop and every pass that does not adds at least one row; plan building is not metered, so after `MAX_REOPENS` passes every plan is `Widened` and the loop ends once the rows close.
    pub(crate) fn build_joint(
        g: &Grammar,
        table_id: TableId,
        rules: &[&RewriteRuleDef],
    ) -> Result<Self, PhonologyLoweringError> {
        let table = &g.char_tables[table_id.0 as usize];
        let first_rule = rules.first().map_or("", |rule| rule.xml_id.as_str());
        if table.len() > 0x1900 {
            return Err(Self::unavailable(first_rule));
        }
        let mut result = Self::empty(table_id, table.len() as u32);
        for (id, definition) in table.iter() {
            if definition.kind() == CharDefKind::Segment {
                let lanes = definition.feature_lanes().to_vec();
                let has_zero = lanes.contains(&0);
                let entry = *result.interned.entry(lanes.clone()).or_insert(id);
                result.push(id, lanes, first_rule)?;
                if has_zero {
                    result.mark_empty(id);
                    result.mark_empty(entry);
                }
            }
        }
        result.evidence.attested_rows = result.rows.len();
        let type_lane = g.phon_features.type_flat().0 as usize;
        let width = g.phon_features.len();
        // (rule, update) for every rewrite rule; `ModifyAction` for every `Modify`.
        let mut updates: Vec<(&str, RhsUpdate)> = Vec::new();
        for rule in rules {
            for update in Self::rhs_updates(g, table, rule)? {
                updates.push((rule.xml_id.as_str(), update));
            }
        }
        // A block rule's relation is the any-value widening: its rows come from the updates above, not from running synthesis on each focus tuple.
        for rule in rules {
            if block::is_block_rule(g, rule) {
                result
                    .blocks
                    .insert(rule.xml_id.clone(), BlockPlan::Widened);
            }
        }
        let (modifies, inserts) = Self::morphology_actions(g, table_id, width, type_lane);
        for (rule, update) in updates.iter().filter(|(_, update)| update.creates()) {
            result.evidence.transfer_visits += 1;
            let row = update.apply(&update.fresh, type_lane);
            result.intern_marked(row, rule, update.may_be_empty)?;
        }
        for (row, empty_pin) in inserts {
            result.intern_marked(row, first_rule, empty_pin)?;
        }
        let mut next = 0;
        loop {
            while next < result.rows.len() {
                let (base_id, base) = result.rows[next].clone();
                next += 1;
                for (rule, update) in updates.iter().filter(|(_, update)| update.takes(&base)) {
                    result.evidence.transfer_visits += 1;
                    let row = update.apply(&base, type_lane);
                    result.intern_derived(base_id, row, rule, update.may_be_empty)?;
                }
                for action in &modifies {
                    let row = modified_row(&base, &action.pins, &action.alpha, type_lane);
                    result.intern_derived(base_id, row, first_rule, action.may_be_empty)?;
                }
            }
            // Plans are built over the closed rows; a row a plan adds reopens the fixpoint and every plan is rebuilt.
            let closed = result.rows.len();
            for rule in rules {
                if block::is_pair_rule(g, rule) {
                    let plan = if result.reopens >= MAX_REOPENS {
                        BlockPlan::Widened
                    } else {
                        block::close_rule(&mut result, g, table_id, rule, true)?
                    };
                    result.blocks.insert(rule.xml_id.clone(), plan);
                }
            }
            if result.rows.len() == closed {
                break;
            }
            result.reopens += 1;
        }
        result.evidence.widened_alpha_outputs += updates
            .iter()
            .map(|(_, update)| update.alpha_lanes.len())
            .sum::<usize>();
        result.evidence.private_rows = result.rows.len() - result.evidence.attested_rows;
        Ok(result)
    }

    /// Every `Modify` (pins, alpha lanes) and `InsertContext` row (as a full row and empty-pin flag) the grammar's affix and compounding rules can write.
    fn morphology_actions(
        g: &Grammar,
        table_id: TableId,
        width: usize,
        type_lane: usize,
    ) -> (Vec<ModifyAction>, Vec<(Vec<u64>, bool)>) {
        let (mut modifies, mut inserts) = (Vec::new(), Vec::new());
        let affix_actions = g
            .mrules
            .iter()
            .filter_map(|rule| rule.affix_allomorphs())
            .flatten()
            .flat_map(|allomorph| &allomorph.rhs);
        let compound_actions = g
            .mrules
            .iter()
            .filter_map(|rule| match rule {
                MorphRuleDef::Compounding(rule) => Some(&rule.subrules),
                _ => None,
            })
            .flatten()
            .flat_map(|subrule| &subrule.rhs);
        let table = &g.char_tables[table_id.0 as usize];
        for action in affix_actions.chain(compound_actions) {
            let context = match action {
                OutputAction::Modify(_, context) | OutputAction::InsertContext(context) => context,
                _ => continue,
            };
            let pins: Vec<_> = pg_rules::morph::lanes::ctx_pins(g, table_id, context)
                .into_iter()
                .filter(|(lane, _)| *lane < width)
                .collect();
            let alpha: Vec<usize> = context
                .vars
                .iter()
                .map(|var| var.feature.0 as usize)
                .collect();
            let may_be_empty = context_may_be_empty(g, table, context, &pins, width, type_lane);
            if matches!(action, OutputAction::Modify(..)) {
                modifies.push(ModifyAction {
                    pins,
                    alpha,
                    may_be_empty,
                });
            } else {
                let mut row = vec![0; width];
                for (lane, bits) in pins {
                    row[lane] = bits;
                }
                row[type_lane] = TYPE_SEGMENT_BITS;
                inserts.push((row, may_be_empty));
            }
        }
        (modifies, inserts)
    }

    /// Rows an affix `Modify` or `InsertContext` can create before any phonology runs, closed under repeated modification.
    fn seed_morphology(
        &mut self,
        g: &Grammar,
        table_id: TableId,
        rule: &str,
    ) -> Result<(), PhonologyLoweringError> {
        let type_lane = g.phon_features.type_flat().0 as usize;
        let width = g.phon_features.len();
        let (modifies, inserts) = Self::morphology_actions(g, table_id, width, type_lane);
        for (row, empty_pin) in inserts {
            self.intern_marked(row, rule, empty_pin)?;
        }
        let mut next = 0;
        while next < self.rows.len() && !modifies.is_empty() {
            let (base_id, base) = self.rows[next].clone();
            next += 1;
            for action in &modifies {
                let row = modified_row(&base, &action.pins, &action.alpha, type_lane);
                self.intern_derived(base_id, row, rule, action.may_be_empty)?;
            }
        }
        self.evidence.morphology_rows = self.rows.len() - self.evidence.attested_rows;
        Ok(())
    }

    /// `(row, image)` for every closure row under `context`'s `Modify`; `Err(row)` names a row whose image the closure lacks.
    pub(crate) fn modify_images(
        &self,
        g: &Grammar,
        context: &pg_grammar::model::SimpleContext,
    ) -> Result<Vec<(CharDefId, CharDefId)>, CharDefId> {
        let width = g.phon_features.len();
        let type_lane = g.phon_features.type_flat().0 as usize;
        let pins: Vec<_> = pg_rules::morph::lanes::ctx_pins(g, self.table, context)
            .into_iter()
            .filter(|(lane, _)| *lane < width)
            .collect();
        let alpha: Vec<usize> = context
            .vars
            .iter()
            .map(|var| var.feature.0 as usize)
            .collect();
        self.rows
            .iter()
            .map(|(id, base)| {
                self.interned
                    .get(&modified_row(base, &pins, &alpha, type_lane))
                    .map(|image| (*id, *image))
                    .ok_or(*id)
            })
            .collect()
    }

    /// The closure row an `InsertContext` writes.
    pub(crate) fn insert_row(
        &self,
        g: &Grammar,
        context: &pg_grammar::model::SimpleContext,
    ) -> Option<CharDefId> {
        let width = g.phon_features.len();
        let type_lane = g.phon_features.type_flat().0 as usize;
        let mut row = vec![0; width];
        for (lane, bits) in pg_rules::morph::lanes::ctx_pins(g, self.table, context) {
            if lane < width {
                row[lane] = bits;
            }
        }
        row[type_lane] = TYPE_SEGMENT_BITS;
        self.interned.get(&row).copied()
    }

    /// The token id of an already-interned row.
    pub(super) fn interned_id(&self, row: &[u64]) -> Option<CharDefId> {
        self.interned.get(row).copied()
    }

    /// The row's token id, retaining it as a new private row when no row has its lanes.
    pub(super) fn intern(
        &mut self,
        row: Vec<u64>,
        rule: &str,
    ) -> Result<CharDefId, PhonologyLoweringError> {
        if let Some(id) = self.interned.get(&row) {
            return Ok(*id);
        }
        let id = CharDefId(self.next_id);
        self.push(id, row.clone(), rule)?;
        self.interned.insert(row, id);
        self.next_id += 1;
        Ok(id)
    }

    fn mark_empty(&mut self, id: CharDefId) {
        let mut stack = vec![id];
        while let Some(cur) = stack.pop() {
            if !self.empty_pinned.insert(cur) {
                continue;
            }
            if let Some(children) = self.zero_edges.get(&cur) {
                stack.extend(children.iter().copied());
            }
        }
    }

    pub(super) fn intern_marked(
        &mut self,
        row: Vec<u64>,
        rule: &str,
        empty_pin: bool,
    ) -> Result<CharDefId, PhonologyLoweringError> {
        let id = self.intern(row, rule)?;
        if empty_pin {
            self.mark_empty(id);
        }
        Ok(id)
    }

    fn intern_derived(
        &mut self,
        base_id: CharDefId,
        row: Vec<u64>,
        rule: &str,
        direct_empty: bool,
    ) -> Result<CharDefId, PhonologyLoweringError> {
        self.intern_derived_from(&[base_id], row, rule, direct_empty)
    }

    pub(super) fn intern_derived_from(
        &mut self,
        bases: &[CharDefId],
        row: Vec<u64>,
        rule: &str,
        direct_empty: bool,
    ) -> Result<CharDefId, PhonologyLoweringError> {
        let has_zero = row.contains(&0);
        let base_empty = bases.iter().any(|id| self.empty_pinned.contains(id));
        let id = self.intern_marked(row, rule, direct_empty || (base_empty && has_zero))?;
        if has_zero {
            for &base_id in bases {
                if id != base_id {
                    self.zero_edges.entry(base_id).or_default().insert(id);
                }
            }
        }
        Ok(id)
    }

    fn rhs_updates(
        g: &Grammar,
        table: &CharDefTable,
        rule: &RewriteRuleDef,
    ) -> Result<Vec<RhsUpdate>, PhonologyLoweringError> {
        let mut updates = Vec::new();
        let focus_is_positional = !g.phon_features.is_empty()
            && rule
                .lhs
                .nodes
                .iter()
                .all(|node| matches!(node, PatternNode::CharDef(_) | PatternNode::Context(_)));
        let overlapping_simultaneous = rule.mode == RewriteMode::Simultaneous
            && rule.lhs.nodes.len() >= 2
            && block::focus_may_self_overlap(g, rule);
        for subrule in &rule.subrules {
            let rewrites_focus = rule.lhs.nodes.len() == subrule.rhs.nodes.len();
            let negated_binder = subrule_has_negated_var(rule, subrule);
            for (position, node) in subrule.rhs.nodes.iter().enumerate() {
                let alpha_lanes = match node {
                    PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary => {
                        continue
                    }
                    PatternNode::CharDef(_) => Vec::new(),
                    PatternNode::Context(context) => context
                        .vars
                        .iter()
                        .map(|var| var.feature.0 as usize)
                        .collect(),
                    _ => {
                        return Err(PhonologyLoweringError::UnsupportedRewrite(
                            rule.xml_id.clone(),
                        ))
                    }
                };
                let source = if rule.lhs.nodes.is_empty() || !rewrites_focus {
                    UpdateSource::Created
                } else if overlapping_simultaneous {
                    UpdateSource::Unrestricted
                } else if focus_is_positional {
                    UpdateSource::Focus(focus_lanes(g, table, &rule.lhs.nodes[position]))
                } else {
                    UpdateSource::Unrestricted
                };
                let pins = pg_rules::rewrite::mut_shape::node_pins(g, table, node);
                let width = g.phon_features.len();
                let type_lane = g.phon_features.type_flat().0 as usize;
                let may_be_empty = negated_binder
                    || match node {
                        PatternNode::Context(context) => {
                            context_may_be_empty(g, table, context, &pins, width, type_lane)
                        }
                        _ => has_empty_pin(&pins, width, type_lane),
                    };
                updates.push(RhsUpdate {
                    pins,
                    alpha_lanes,
                    fresh: pg_rules::rewrite::mut_shape::node_full_lanes(g, table, node)[..width]
                        .to_vec(),
                    source,
                    may_be_empty,
                });
            }
        }
        Ok(updates)
    }

    /// Each row `rule`'s one-token focus accepts, paired with every row a subrule can make of it; `None` as output is a deletion. `None` overall when an image is not a closure row.
    pub(super) fn focus_images(
        &self,
        g: &Grammar,
        rule: &RewriteRuleDef,
    ) -> Result<Option<Vec<RowImage>>, PhonologyLoweringError> {
        let table = &g.char_tables[self.table.0 as usize];
        let type_lane = g.phon_features.type_flat().0 as usize;
        let updates = Self::rhs_updates(g, table, rule)?;
        let outputs = || {
            rule.subrules
                .iter()
                .map(|subrule| subrule.rhs.nodes.first())
        };
        let deletes = outputs().any(|node| node.is_none());
        let writes_boundary = outputs().any(|node| {
            matches!(node, Some(PatternNode::CharDef(id)) if table.get(*id).kind() == CharDefKind::Boundary)
        });
        let [focus] = rule.lhs.nodes.as_slice() else {
            return Ok(None);
        };
        let mut pairs = Vec::new();
        for row in self.member_rows(g, table, focus, self.rows.len()) {
            let (from, base) = &self.rows[row];
            if deletes {
                pairs.push((*from, None));
            }
            if writes_boundary {
                pairs.extend(self.boundary_ids(g).into_iter().map(|to| (*from, Some(to))));
            }
            for update in &updates {
                let image = update.apply(base, type_lane);
                if self.interned_id(&image).is_none() {
                    return Ok(None);
                }
                pairs.extend(
                    self.rows_matching_outside(&image, &update.alpha_lanes)
                        .map(|to| (*from, Some(to))),
                );
            }
        }
        Ok(Some(pairs))
    }

    /// Rows equal to `image` on every lane outside `free`: synthesis writes some value on an alpha lane, which `image` leaves open.
    fn rows_matching_outside<'a>(
        &'a self,
        image: &'a [u64],
        free: &'a [usize],
    ) -> impl Iterator<Item = CharDefId> + 'a {
        self.rows.iter().filter_map(move |(id, row)| {
            let same = row
                .iter()
                .zip(image)
                .enumerate()
                .all(|(lane, (a, b))| a == b || free.contains(&lane));
            same.then_some(*id)
        })
    }

    fn row_charge(width: usize) -> usize {
        4 * (width * size_of::<u64>() + size_of::<(CharDefId, Vec<u64>)>())
    }

    fn unavailable(rule: &str) -> PhonologyLoweringError {
        PhonologyLoweringError::IntermediateBundleClosureUnavailable(rule.to_owned())
    }

    fn push(
        &mut self,
        id: CharDefId,
        row: Vec<u64>,
        rule: &str,
    ) -> Result<(), PhonologyLoweringError> {
        // Four times lane storage plus headers covers the closure and its transient work rows.
        let charge = Self::row_charge(row.len());
        if self.rows.len() >= MAX_BUNDLES
            || self.charge.saturating_add(charge) > MAX_RETAINED_CHARGE
            || id.0 >= 0x1900
        {
            return Err(Self::unavailable(rule));
        }
        self.charge += charge;
        self.rows.push((id, row));
        Ok(())
    }

    /// Shared pin extraction supplies authored unions; alpha lanes widen independently.
    pub(crate) fn slots(&self, g: &Grammar, pattern: &Pattern) -> Option<Vec<Slot>> {
        let table = &g.char_tables[self.table.0 as usize];
        let members = |node: &PatternNode, source: &CharDefTable| {
            self.member_rows(g, source, node, self.rows.len())
                .into_iter()
                .map(|row| self.rows[row].0)
                .collect()
        };
        let mut slots = Vec::new();
        for node in &pattern.nodes {
            match node {
                PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary => slots
                    .push(Slot::Union(
                        table
                            .iter()
                            .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
                            .map(|(id, _)| id)
                            .collect(),
                    )),
                PatternNode::CharDef(_) | PatternNode::Context(_) => {
                    slots.push(Slot::Union(members(node, table)))
                }
                PatternNode::Anchor(_) => slots.push(Slot::Anchor),
                PatternNode::Quantifier { min, max, children } => {
                    if max.is_some_and(|max| *min > max) || children.is_empty() {
                        return None;
                    }
                    slots.push(Slot::Repeat {
                        min: *min,
                        max: *max,
                        children: self.slots(
                            g,
                            &Pattern {
                                nodes: children.clone(),
                            },
                        )?,
                    });
                }
                PatternNode::Segments {
                    table: source,
                    shape,
                } => {
                    let source = &g.char_tables[source.0 as usize];
                    for (_, _, cd, _) in shape.shape.interior() {
                        let cd = CharDefId(cd);
                        slots.push(if source.get(cd).kind() == CharDefKind::Boundary {
                            Slot::Union(
                                table
                                    .iter()
                                    .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
                                    .map(|(id, _)| id)
                                    .collect(),
                            )
                        } else {
                            Slot::Union(members(&PatternNode::CharDef(cd), source))
                        });
                    }
                }
            }
        }
        Some(slots)
    }

    /// Positions among the first `limit` rows of those compatible with `node`, alpha lanes unconstrained.
    pub(super) fn member_rows(
        &self,
        g: &Grammar,
        source: &CharDefTable,
        node: &PatternNode,
        limit: usize,
    ) -> Vec<usize> {
        if let Some(rows) = self.spelled_rows(g, source, node, limit) {
            return rows;
        }
        let lanes = focus_lanes(g, source, node);
        (0..limit)
            .filter(|&row| compatible(&self.rows[row].1, &lanes[..self.rows[row].1.len()]))
            .collect()
    }

    /// Without features synthesis matches a segment by its spelling, so a literal or segment-list node stands for the rows sharing a spelling with it; `None` elsewhere.
    fn spelled_rows(
        &self,
        g: &Grammar,
        source: &CharDefTable,
        node: &PatternNode,
        limit: usize,
    ) -> Option<Vec<usize>> {
        if !g.phon_features.is_empty() {
            return None;
        }
        let members: &[CharDefId] = match node {
            PatternNode::CharDef(id) => std::slice::from_ref(id),
            PatternNode::Context(context) => {
                match &g.natural_classes[context.nat_class.0 as usize].kind {
                    NaturalClassKind::Segments(members) => members,
                    NaturalClassKind::Feature(_) | NaturalClassKind::SharedFeatures { .. } => {
                        return None
                    }
                }
            }
            _ => return None,
        };
        let spellings: HashSet<&str> = members
            .iter()
            .flat_map(|id| source.get(*id).representations_nfd())
            .map(String::as_str)
            .collect();
        let table = &g.char_tables[self.table.0 as usize];
        Some(
            (0..limit)
                .filter(|&row| {
                    let id = self.rows[row].0;
                    (id.0 as usize) < table.len()
                        && table
                            .get(id)
                            .representations_nfd()
                            .iter()
                            .any(|spelling| spellings.contains(spelling.as_str()))
                })
                .collect(),
        )
    }

    /// Every boundary char-def of the owning table.
    pub(crate) fn boundary_ids(&self, g: &Grammar) -> Vec<CharDefId> {
        g.char_tables[self.table.0 as usize]
            .iter()
            .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
            .map(|(id, _)| id)
            .collect()
    }

    /// The tokens a focus or replacement node stands for across the retained rows; `None` for any other node kind.
    pub(crate) fn node_members(&self, g: &Grammar, node: &PatternNode) -> Option<Vec<CharDefId>> {
        let table = &g.char_tables[self.table.0 as usize];
        match node {
            PatternNode::CharDef(id) if table.get(*id).kind() == CharDefKind::Boundary => {
                Some(self.boundary_ids(g))
            }
            PatternNode::CharDef(_) | PatternNode::Context(_) => Some(
                self.member_rows(g, table, node, self.rows.len())
                    .into_iter()
                    .map(|row| self.rows[row].0)
                    .collect(),
            ),
            _ => None,
        }
    }

    /// Focus tuples tried for a block rule, and whether it fell back to the any-value widening.
    pub(crate) fn block_effort(&self, rule: &str) -> (usize, bool) {
        match self.blocks.get(rule) {
            Some(BlockPlan::Exact { tuples, .. }) => (*tuples, false),
            Some(BlockPlan::Widened) => (0, true),
            None => (0, false),
        }
    }

    /// The attested segment ids, then the private ids.
    pub(crate) fn row_ids(&self) -> (Vec<CharDefId>, Vec<CharDefId>) {
        let attested = self.evidence.attested_rows;
        let ids = |rows: &[(CharDefId, Vec<u64>)]| rows.iter().map(|(id, _)| *id).collect();
        (ids(&self.rows[..attested]), ids(&self.rows[attested..]))
    }

    /// Attested segments a row may be spelled as.
    fn row_spellings(&self, g: &Grammar, row: &[u64], id: CharDefId) -> Vec<CharDefId> {
        let table = &g.char_tables[self.table.0 as usize];
        table
            .iter()
            .filter(|(output, definition)| {
                definition.kind() == CharDefKind::Segment
                    && (if g.phon_features.is_empty() {
                        id == *output
                    } else {
                        compatible(row, definition.feature_lanes())
                    })
            })
            .map(|(output, _)| output)
            .collect()
    }

    /// Every row.
    pub(crate) fn row_table(&self) -> &[(CharDefId, Vec<u64>)] {
        &self.rows
    }

    /// The rows after the attested ones, each with its spellings.
    pub(crate) fn private_rows(&self, g: &Grammar) -> Vec<crate::cascade_parts::PrivateRow> {
        let table = &g.char_tables[self.table.0 as usize];
        self.rows[self.evidence.attested_rows..]
            .iter()
            .map(|(id, row)| crate::cascade_parts::PrivateRow {
                id: *id,
                spellings: self.row_spellings(g, row, *id),
                may_be_empty: self.empty_pinned.contains(id) || row_may_be_empty(g, table, row),
            })
            .collect()
    }

    /// Rows that spell as nothing because no attested segment is compatible.
    pub(crate) fn unspelled_rows(&self, g: &Grammar) -> usize {
        self.rows
            .iter()
            .filter(|(id, row)| self.row_spellings(g, row, *id).is_empty())
            .count()
    }

    /// Spelling is postponed until all rules have seen the actual intermediate bundles.
    pub(crate) fn spelling(
        &self,
        meter: &Meter,
        opts: &FomaOptions,
        g: &Grammar,
    ) -> Result<Option<Fsm>, AdmissionRefusal> {
        let table = &g.char_tables[self.table.0 as usize];
        let alphabet = SegAlphabet::new(table);
        let mut pairs = Vec::new();
        for (id, row) in &self.rows {
            let spellings = self.row_spellings(g, row, *id);
            for output in &spellings {
                pairs.push(format!(
                    "{}:{}",
                    alphabet.token(*id),
                    alphabet.token(*output)
                ));
            }
            // A row no character matches spells as nothing, as in the final surface test.
            if spellings.is_empty() {
                pairs.push(format!("{}:0", alphabet.token(*id)));
            }
        }
        for (id, definition) in table.iter() {
            if definition.kind() == CharDefKind::Boundary {
                pairs.push(format!(
                    "[{} | {}:0]",
                    alphabet.token(id),
                    alphabet.token(id)
                ));
            }
        }
        if pairs.is_empty() {
            return meter.regex(opts, "[0 - 0]*");
        }
        meter.regex(opts, &format!("[{}]*", pairs.join(" | ")))
    }
}

/// The joint-fixpoint closure of one grammar's rewrite rules, for gates that compare the cascade's class membership and images with the synthesis code (plan section 2.0, KC-0b).
pub struct JointClosure {
    bundles: IntermediateBundles,
}

/// Row counts of a [`JointClosure`] against the token cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JointClosureReport {
    pub attested_rows: usize,
    pub private_rows: usize,
    pub total_rows: usize,
    /// Rows no attested segment can spell, so spelled as nothing.
    pub epsilon_rows: usize,
    /// The token-id cap: 0x1900 ids (6,400), and the row bound.
    pub token_cap: usize,
}

impl JointClosure {
    /// Closes the grammar's segment rows under every rule in `rules`, every `Modify` and every `InsertContext`; `Err` when the row cap is exceeded.
    pub fn build(
        g: &Grammar,
        table: TableId,
        rules: &[&RewriteRuleDef],
    ) -> Result<Self, PhonologyLoweringError> {
        IntermediateBundles::build_joint(g, table, rules).map(|bundles| Self { bundles })
    }

    /// Every row with its token id, attested rows first.
    pub fn rows(&self) -> &[(CharDefId, Vec<u64>)] {
        &self.bundles.rows
    }

    pub fn attested_rows(&self) -> usize {
        self.bundles.evidence.attested_rows
    }

    /// Conservative heap byte estimate for cache retention caps.
    pub fn estimated_bytes(&self) -> usize {
        let rows = self
            .bundles
            .rows
            .capacity()
            .saturating_mul(std::mem::size_of::<(CharDefId, Vec<u64>)>())
            .saturating_add(
                self.bundles
                    .rows
                    .iter()
                    .map(|(_, v)| v.capacity().saturating_mul(std::mem::size_of::<u64>()))
                    .sum::<usize>(),
            );
        let interned = self
            .bundles
            .interned
            .capacity()
            .saturating_mul(std::mem::size_of::<(Vec<u64>, CharDefId)>().saturating_add(16));
        let blocks = self
            .bundles
            .blocks
            .capacity()
            .saturating_mul(std::mem::size_of::<(String, BlockPlan)>().saturating_add(32));
        self.bundles
            .charge
            .max(rows.saturating_add(interned).saturating_add(blocks))
    }

    /// The tokens a `CharDef` or `Context` node matches across the closure; `None` for any other node.
    pub fn node_members(&self, g: &Grammar, node: &PatternNode) -> Option<Vec<CharDefId>> {
        self.bundles.node_members(g, node)
    }

    /// Every boundary char-def of the owning table.
    pub fn boundary_ids(&self, g: &Grammar) -> Vec<CharDefId> {
        self.bundles.boundary_ids(g)
    }

    /// The rows after the attested ones, each with its spellings.
    pub(crate) fn private_rows(&self, g: &Grammar) -> Vec<crate::cascade_parts::PrivateRow> {
        self.bundles.private_rows(g)
    }

    /// Whether some row has these lanes, a zero lane in the row standing for any value in `lanes`.
    pub fn covers(&self, lanes: &[u64]) -> bool {
        self.bundles.rows.iter().any(|(_, row)| {
            row.len() == lanes.len() && row.iter().zip(lanes).all(|(r, l)| *r == 0 || r == l)
        })
    }

    pub fn report(&self, g: &Grammar) -> JointClosureReport {
        JointClosureReport {
            attested_rows: self.bundles.evidence.attested_rows,
            private_rows: self.bundles.rows.len() - self.bundles.evidence.attested_rows,
            total_rows: self.bundles.rows.len(),
            epsilon_rows: self.bundles.unspelled_rows(g),
            token_cap: 0x1900,
        }
    }
}

/// The lanes a focus or environment node matches a row on: its pins, with every alpha lane unconstrained.
fn focus_lanes(g: &Grammar, source: &CharDefTable, node: &PatternNode) -> Vec<u64> {
    let mut lanes = pg_rules::rewrite::mut_shape::node_full_lanes(g, source, node);
    if let PatternNode::Context(context) = node {
        for var in &context.vars {
            lanes[var.feature.0 as usize] = g.phon_features.mask(var.feature);
        }
    }
    lanes
}

// Zero-bit alpha intermediates are widened, since no concrete matching claim is made for them.
fn compatible(left: &[u64], right: &[u64]) -> bool {
    left.iter()
        .zip(right)
        .all(|(a, b)| *a == 0 || *b == 0 || a & b != 0)
}

fn has_empty_pin(pins: &[(usize, u64)], width: usize, type_lane: usize) -> bool {
    pins.iter()
        .any(|&(lane, bits)| bits == 0 && lane < width && lane != type_lane)
}

fn pattern_has_negated_var(nodes: &[PatternNode]) -> bool {
    nodes.iter().any(|node| match node {
        PatternNode::Context(context) => context.vars.iter().any(|var| !var.plus),
        PatternNode::Quantifier { children, .. } => pattern_has_negated_var(children),
        _ => false,
    })
}

pub(super) fn subrule_has_negated_var(
    rule: &RewriteRuleDef,
    subrule: &pg_grammar::model::RewriteSubruleDef,
) -> bool {
    pattern_has_negated_var(&rule.lhs.nodes)
        || pattern_has_negated_var(&subrule.rhs.nodes)
        || subrule
            .left_env
            .as_ref()
            .is_some_and(|env| pattern_has_negated_var(&env.nodes))
        || subrule
            .right_env
            .as_ref()
            .is_some_and(|env| pattern_has_negated_var(&env.nodes))
}

// Negated alpha on an absent/full feature negates to zero in synthesis, and non-Cartesian segment classes restrict `cd_set` beyond their lanes.
pub(super) fn context_may_be_empty(
    g: &Grammar,
    table: &CharDefTable,
    context: &pg_grammar::model::SimpleContext,
    pins: &[(usize, u64)],
    width: usize,
    type_lane: usize,
) -> bool {
    if has_empty_pin(pins, width, type_lane) || context.vars.iter().any(|var| !var.plus) {
        return true;
    }
    if let NaturalClassKind::Segments(segs) = &g.natural_classes[context.nat_class.0 as usize].kind
    {
        return table.iter().any(|(id, cd)| {
            cd.kind() == CharDefKind::Segment
                && !segs.contains(&id)
                && pins.iter().all(|&(lane, bits)| {
                    lane >= width
                        || lane == type_lane
                        || (cd.feature_lanes().get(lane).copied().unwrap_or(u64::MAX) & bits) != 0
                })
        });
    }
    false
}

// Monotonicity of lane-wise AND lets single-bit fillings certify every non-empty realization.
pub(super) fn row_may_be_empty(g: &Grammar, table: &CharDefTable, row: &[u64]) -> bool {
    if g.phon_features.is_empty() {
        return row.contains(&0);
    }
    let width = g.phon_features.len();
    let type_lane = g.phon_features.type_flat().0 as usize;
    if row.len() != width || type_lane >= width || row[type_lane] & TYPE_SEGMENT_BITS == 0 {
        return true;
    }
    let mut zero_lanes = Vec::new();
    let mut product: usize = 1;
    for (lane, &bits) in row.iter().enumerate() {
        if bits != 0 {
            continue;
        }
        let count = g.phon_features.symbol_count(FlatIndex(lane as u32));
        // A one-symbol feature becomes empty when a negated alpha variable flips it.
        if !(2..=64).contains(&count) {
            return true;
        }
        match product.checked_mul(count) {
            Some(next) if next <= MAX_DOMAIN_PRODUCT => product = next,
            _ => return true,
        }
        zero_lanes.push((lane, count));
    }
    if zero_lanes.is_empty() {
        return false;
    }
    // Restricting to defined segments stays conservative because distinct featureless segments do not match each other.
    let candidates: Vec<&[u64]> = table
        .iter()
        .filter_map(|(_, cd)| {
            (cd.is_defined()
                && cd.representations_nfd().iter().any(|rep| !rep.is_empty())
                && cd.feature_lanes().len() == width
                && row
                    .iter()
                    .zip(cd.feature_lanes())
                    .all(|(&r, &c)| r == 0 || (r & c) != 0))
            .then_some(cd.feature_lanes())
        })
        .collect();
    if candidates.is_empty() {
        return true;
    }
    let mut choice = vec![0usize; zero_lanes.len()];
    loop {
        let covered = candidates.iter().any(|cand| {
            zero_lanes
                .iter()
                .zip(&choice)
                .all(|(&(lane, _), &sym)| cand[lane] & (1u64 << sym) != 0)
        });
        if !covered {
            return true;
        }
        let mut carried = true;
        for (pos, &(_, count)) in zero_lanes.iter().enumerate().rev() {
            choice[pos] += 1;
            if choice[pos] < count {
                carried = false;
                break;
            }
            choice[pos] = 0;
        }
        if carried {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closure_retains_unattested_features_and_uses_private_tokens() {
        let g = pg_conformance_fixtures::require_fixture(
            "edge-cases",
            "unattested-intermediate-bundle",
        )
        .load_grammar();
        let rules: Vec<_> = g
            .prules
            .iter()
            .map(|rule| match rule {
                pg_grammar::model::PhonRuleDef::Rewrite(rule) => rule,
                _ => panic!("rewrite"),
            })
            .collect();
        let closure = IntermediateBundles::build(&g, TableId(0), &rules).unwrap();
        let table = &g.char_tables[0];
        let mut wanted = table
            .get(table.lookup_nfd("a").unwrap())
            .feature_lanes()
            .to_vec();
        let pins =
            pg_rules::rewrite::mut_shape::node_pins(&g, table, &rules[0].subrules[0].rhs.nodes[0]);
        for (lane, value) in pins {
            if lane < wanted.len() {
                wanted[lane] = value;
            }
        }
        let id = closure
            .rows
            .iter()
            .find(|(_, row)| *row == wanted)
            .expect("retained intermediate")
            .0;
        assert!(id.0 >= table.len() as u32);
        assert!(!table.iter().any(|(_, cd)| cd.feature_lanes() == wanted));
        let next_target = closure.slots(&g, &rules[1].lhs).unwrap();
        assert!(matches!(&next_target[0], Slot::Union(members) if members.contains(&id)));
        let spelling = closure
            .spelling(&Meter::default(), &FomaOptions::default(), &g)
            .unwrap()
            .unwrap();
        let input = SegAlphabet::new(table).token(id).to_string();
        let spelled: Vec<String> = foma::apply::apply_init(&spelling).down(&input).collect();
        assert_eq!(
            spelled,
            vec![String::new()],
            "a row no character matches spells as nothing"
        );
    }

    #[test]
    fn fixed_closure_limits_refuse_before_accepting_another_bundle() {
        let mut closure = IntermediateBundles::empty(TableId(0), 0);
        closure.rows = vec![(CharDefId(0), vec![0]); MAX_BUNDLES];
        assert_eq!(
            closure.push(CharDefId(0), vec![42], "bound"),
            Err(PhonologyLoweringError::IntermediateBundleClosureUnavailable("bound".into()))
        );
        assert_eq!(closure.rows.len(), MAX_BUNDLES);
        closure.rows.clear();
        assert_eq!(
            closure.push(CharDefId(0x1900), vec![42], "tokens"),
            Err(PhonologyLoweringError::IntermediateBundleClosureUnavailable("tokens".into()))
        );
        assert!(closure.rows.is_empty());
        let mut bytes = IntermediateBundles::empty(TableId(0), 0);
        bytes.charge = MAX_RETAINED_CHARGE - IntermediateBundles::row_charge(1);
        bytes.push(CharDefId(0), vec![1], "bytes").unwrap();
        assert_eq!(bytes.charge, MAX_RETAINED_CHARGE);
        assert_eq!(
            bytes.push(CharDefId(1), vec![1], "bytes"),
            Err(PhonologyLoweringError::IntermediateBundleClosureUnavailable("bytes".into()))
        );
        assert_eq!(bytes.rows.len(), 1);
        assert_eq!(bytes.charge, MAX_RETAINED_CHARGE);
    }

    fn grid_grammar(segments: &str, features: &str, classes: &str, prules: &str) -> Grammar {
        let xml = format!(
            r#"<HermitCrabInput><Language><Name>Grid</Name>
          <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
          <PhonologicalFeatureSystem>{features}</PhonologicalFeatureSystem>
          <CharacterDefinitionTable id="t1"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
          <NaturalClasses>{classes}</NaturalClasses>
          <PhonologicalRuleDefinitions>{prules}</PhonologicalRuleDefinitions>
          <Strata><Stratum characterDefinitionTable="t1"><Name>Main</Name></Stratum></Strata>
        </Language></HermitCrabInput>"#
        );
        pg_grammar::load(&xml).expect("grid grammar loads")
    }

    fn binary_features(names: &[&str]) -> String {
        names
            .iter()
            .map(|f| {
                format!(
                    r#"<SymbolicFeature id="{f}"><Name>{f}</Name><Symbols><Symbol id="{f}P">+</Symbol><Symbol id="{f}M">-</Symbol></Symbols></SymbolicFeature>"#
                )
            })
            .collect()
    }

    fn seg_xml(glyph: &str, values: &[(&str, &str)]) -> String {
        let fv: String = values
            .iter()
            .map(|(f, s)| format!(r#"<FeatureValue feature="{f}" symbolValues="{s}"/>"#))
            .collect();
        let rep = if glyph.is_empty() {
            String::new()
        } else {
            format!("<Representations><Representation>{glyph}</Representation></Representations>")
        };
        format!(r#"<SegmentDefinition id="c{glyph}">{rep}{fv}</SegmentDefinition>"#)
    }

    fn vowel_2x2(include_ur: bool) -> String {
        let mut s = String::new();
        s.push_str(&seg_xml("a", &[("fBack", "fBackP"), ("fRound", "fRoundM")]));
        s.push_str(&seg_xml("e", &[("fBack", "fBackM"), ("fRound", "fRoundM")]));
        s.push_str(&seg_xml("y", &[("fBack", "fBackM"), ("fRound", "fRoundP")]));
        if include_ur {
            s.push_str(&seg_xml("u", &[("fBack", "fBackP"), ("fRound", "fRoundP")]));
        }
        s
    }

    #[test]
    fn row_may_be_empty_checks_bounded_domain_coverage() {
        let feats = binary_features(&["fBack", "fRound"]);
        let complete = grid_grammar(&vowel_2x2(true), &feats, "", "");
        let incomplete = grid_grammar(&vowel_2x2(false), &feats, "", "");
        let row = vec![0, 0, TYPE_SEGMENT_BITS];
        assert!(!row_may_be_empty(&complete, &complete.char_tables[0], &row));
        assert!(row_may_be_empty(
            &incomplete,
            &incomplete.char_tables[0],
            &row
        ));
    }

    #[test]
    fn row_may_be_empty_is_conservative_for_empty_rep_featureless_unary_and_large_domains() {
        let feats = binary_features(&["fBack", "fRound"]);
        // Replace one vowel's written form with nothing: that valuation spells as empty.
        let mut empty_rep_segs = vowel_2x2(false);
        empty_rep_segs.push_str(&seg_xml("", &[("fBack", "fBackP"), ("fRound", "fRoundP")]));
        let empty_rep = grid_grammar(&empty_rep_segs, &feats, "", "");
        let row = vec![0, 0, TYPE_SEGMENT_BITS];
        assert!(row_may_be_empty(
            &empty_rep,
            &empty_rep.char_tables[0],
            &row
        ));

        // Featureless segments are excluded from coverage because distinct ones do not match.
        let mut featureless_segs = vowel_2x2(false);
        featureless_segs.push_str(&seg_xml("u", &[]));
        let featureless = grid_grammar(&featureless_segs, &feats, "", "");
        assert!(row_may_be_empty(
            &featureless,
            &featureless.char_tables[0],
            &row
        ));

        // A one-symbol feature can negate to an empty mask, so zero there may be empty.
        let unary_feats = r#"<SymbolicFeature id="fOne"><Name>fOne</Name><Symbols><Symbol id="s1">1</Symbol></Symbols></SymbolicFeature>"#;
        let unary_seg = seg_xml("a", &[("fOne", "s1")]);
        let unary = grid_grammar(&unary_seg, unary_feats, "", "");
        assert!(row_may_be_empty(
            &unary,
            &unary.char_tables[0],
            &[0, TYPE_SEGMENT_BITS]
        ));

        // Eleven binary features give 2^11 = 2048 > MAX_DOMAIN_PRODUCT valuations.
        let many_names = [
            "f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10",
        ];
        let many_feats = binary_features(&many_names);
        let many = grid_grammar(&seg_xml("a", &[("f0", "f0P")]), &many_feats, "", "");
        let mut wide_row = vec![0u64; many.phon_features.len()];
        wide_row[many.phon_features.type_flat().0 as usize] = TYPE_SEGMENT_BITS;
        assert!(row_may_be_empty(&many, &many.char_tables[0], &wide_row));
    }

    #[test]
    fn empty_pinned_row_stays_may_be_empty_even_on_complete_grid() {
        let feats = binary_features(&["fBack", "fRound"]);
        let classes =
            r#"<SegmentNaturalClass id="ncEmpty"><Name>empty</Name></SegmentNaturalClass>"#;
        let prules = r#"<PhonologicalRule id="pE" multipleApplicationOrder="simultaneous"><Name>pE</Name>
          <PhoneticInput><PhoneticSequence><SimpleContext naturalClass="ncEmpty"/></PhoneticSequence></PhoneticInput>
          <PhonologicalSubrules><PhonologicalSubrule>
            <PhoneticOutput><PhoneticSequence><SimpleContext naturalClass="ncEmpty"/></PhoneticSequence></PhoneticOutput>
          </PhonologicalSubrule></PhonologicalSubrules>
        </PhonologicalRule>"#;
        let g = grid_grammar(&vowel_2x2(true), &feats, classes, prules);
        let rules: Vec<_> = g
            .prules
            .iter()
            .map(|r| match r {
                pg_grammar::model::PhonRuleDef::Rewrite(r) => r,
                _ => panic!("rewrite"),
            })
            .collect();
        let closure = IntermediateBundles::build(&g, TableId(0), &rules).expect("builds");
        let empty_row = closure
            .private_rows(&g)
            .into_iter()
            .find(|row| !closure.empty_pinned.is_empty() && closure.empty_pinned.contains(&row.id))
            .expect("empty-pinned private row");
        assert!(empty_row.may_be_empty);
        let forms =
            crate::cascade_intersect::build::private_row_forms(&g.char_tables[0], &empty_row);
        assert!(forms.contains(&Vec::new()));
    }

    #[test]
    fn attested_zero_lane_and_late_transitive_empty_propagation_stay_may_be_empty() {
        // Test attested zero lane via empty symbolValues (accepted by pg-grammar loader).
        let feats = binary_features(&["fBack", "fRound"]);
        let mut segs = vowel_2x2(true);
        segs.push_str(
            r#"<SegmentDefinition id="cZ"><Representations><Representation>z</Representation></Representations><FeatureValue feature="fBack" symbolValues=" "/></SegmentDefinition>"#,
        );
        let g = grid_grammar(&segs, &feats, "", "");
        let closure = IntermediateBundles::build(&g, TableId(0), &[]).expect("builds");
        let z_id = g.char_tables[0].lookup_nfd("z").expect("z segment");
        assert!(closure.empty_pinned.contains(&z_id));

        // Direct check of late transitive propagation: A derives B before E marks A empty.
        let g2 = grid_grammar(&vowel_2x2(true), &feats, "", "");
        let mut c = IntermediateBundles::empty(TableId(0), 10);
        let a_id = c
            .intern_marked(vec![0, 0, TYPE_SEGMENT_BITS], "r1", false)
            .unwrap();
        let b_id = c
            .intern_derived(a_id, vec![0, 1, TYPE_SEGMENT_BITS], "r1", false)
            .unwrap();
        let e_id = c
            .intern_marked(vec![0, 0, TYPE_SEGMENT_BITS], "r2", true)
            .unwrap();
        assert_eq!(e_id, a_id);
        assert!(c.empty_pinned.contains(&a_id));
        assert!(c.empty_pinned.contains(&b_id));
        assert!(c.private_rows(&g2).iter().all(|row| row.may_be_empty));
    }
}
