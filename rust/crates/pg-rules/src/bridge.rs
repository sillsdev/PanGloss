//! Compiles grammar patterns to FST constraints with literal identities and deferred alpha-variable agreement.

use pg_fst::{CompileInput, CompileNode, Fst};
use pg_grammar_model::chardef::{CharDefId, CharDefTable};
use pg_grammar_model::featsys::FlatIndex;
use pg_grammar_model::model::{
    AnchorSide, Grammar, NatClassId, NaturalClass, NaturalClassKind, Pattern, PatternNode,
    SimpleContext, TableId,
};

/// An unconstrained lane (all symbols allowed), matching `pg_fst::lanes::UNCONSTRAINED` and
/// `flat_unifiable`'s treatment of an absent/short lane.
pub const UNCONSTRAINED: u64 = u64::MAX;

/// One alpha-variable occurrence pinned to a pattern node (from `SimpleContext.vars`): variable
/// `var` governs feature `feature`, with `plus` = agree polarity (C# `SymbolicFeatureValue.Agree`).
/// The agreement check that consumes these lives in `pg_rules::rewrite` (the frozen FST cannot bind
/// variables; the check reads actual node lanes after a candidate span is found).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VarOccur {
    /// `FlatIndex.0` of the governed phonological feature.
    pub feature: usize,
    /// `VarId.0` of the rule-scoped alpha variable.
    pub var: u16,
    /// `polarity="plus"` (agree) → true; `minus` (disagree) → false.
    pub plus: bool,
}

/// Variables on top-level constraints, aligned with rewrite targets and replacements.
/// Environment repetition variables are retained in the compiled agreement tree.
pub fn pattern_var_occurrences(pattern: &Pattern) -> Vec<Vec<VarOccur>> {
    pattern
        .nodes
        .iter()
        .filter(|n| !matches!(n, PatternNode::Anchor(_)))
        .map(|n| match n {
            PatternNode::Context(sc) => context_vars(sc),
            _ => Vec::new(),
        })
        .collect()
}

fn context_vars(sc: &pg_grammar_model::model::SimpleContext) -> Vec<VarOccur> {
    sc.vars
        .iter()
        .map(|av| VarOccur {
            feature: av.feature.0 as usize,
            var: av.var.0,
            plus: av.plus,
        })
        .collect()
}

#[derive(Clone, Debug)]
pub(crate) enum AgreementNode {
    Constraint {
        lanes: Vec<u64>,
        vars: Vec<VarOccur>,
    },
    /// One segment satisfying any of these rows: a class split over identity chunks, matched as the one constraint it is.
    AnyOf {
        rows: Vec<Vec<u64>>,
        vars: Vec<VarOccur>,
    },
    Group(Vec<AgreementNode>),
    Alternation(Vec<AgreementNode>),
    Repeat {
        min: u32,
        max: Option<u32>,
        children: Vec<AgreementNode>,
    },
}

impl AgreementNode {
    fn compile_node(&self) -> CompileNode {
        match self {
            Self::Constraint { lanes, .. } => CompileNode::Constraint(lanes.clone()),
            Self::Group(children) => CompileNode::UnnamedGroup {
                children: children.iter().map(Self::compile_node).collect(),
            },
            Self::AnyOf { rows, .. } => CompileNode::AnyOf(rows.clone()),
            Self::Alternation(branches) => CompileNode::Alternation(
                branches
                    .iter()
                    .map(|node| vec![node.compile_node()])
                    .collect(),
            ),
            Self::Repeat { min, max, children } => CompileNode::Quantifier {
                min: *min,
                max: *max,
                children: children.iter().map(Self::compile_node).collect(),
            },
        }
    }

    /// The rows and variables of a node that consumes one segment.
    pub(crate) fn segment_test(&self) -> Option<(&[Vec<u64>], &[VarOccur])> {
        match self {
            Self::Constraint { lanes, vars } => Some((std::slice::from_ref(lanes), vars)),
            Self::AnyOf { rows, vars } => Some((rows, vars)),
            Self::Group(_) | Self::Alternation(_) | Self::Repeat { .. } => None,
        }
    }

    pub(crate) fn has_vars(&self) -> bool {
        match self {
            Self::Constraint { vars, .. } | Self::AnyOf { vars, .. } => !vars.is_empty(),
            Self::Group(children) => children.iter().any(Self::has_vars),
            Self::Alternation(branches) => branches.iter().any(Self::has_vars),
            Self::Repeat { children, .. } => children.iter().any(Self::has_vars),
        }
    }

    pub(crate) fn has_repeated_vars(&self) -> bool {
        match self {
            Self::Repeat { children, .. } => children.iter().any(Self::has_vars),
            Self::Group(children) => children.iter().any(Self::has_repeated_vars),
            _ => false,
        }
    }
}

/// The bit every contained-value lane keeps set so an unpinned arc (all ones) still matches.
pub(crate) const CONTAIN_RESERVED: u64 = 1 << 63;

/// One feature's distinct pinned value sets in an allomorph environment: arc `j` is the single bit `1 << j` and a segment's lane becomes the bits of the sets it lies inside, so lane overlap is subset containment.
pub(crate) type ContainmentTable = (usize, Vec<u64>);

/// Whether a feature whose full value mask is `full` and which an environment pins with `pin_count` distinct sets can use the one-bit-per-pin encoding: arcs take bits `0..pin_count` and bit 63 is `CONTAIN_RESERVED`, so it needs fewer than 63 pins and a mask that leaves bit 63 free.
///
/// A feature that fails this keeps plain overlap matching, the pre-#634 behaviour, and pg-rules has no diagnostic channel to say so (load diagnostics are built in pg-cli), so the limit is stated here and pinned by `containment_encoding_limits_are_stated_by_a_test`. It needs 63 distinct pinned value sets of one feature in one allomorph environment, or a 64-value feature, and no FieldWorks project comes near either.
pub(crate) fn containment_encodable(full: u64, pin_count: usize) -> bool {
    pin_count < 63 && full & CONTAIN_RESERVED == 0
}

fn collect_lane_pins(lanes: &[u64], pins: &mut [Vec<u64>]) {
    for (f, &lane) in lanes.iter().enumerate().take(pins.len()) {
        if lane != UNCONSTRAINED && !pins[f].contains(&lane) {
            pins[f].push(lane);
        }
    }
}

fn rewrite_lane_pins(lanes: &mut [u64], tables: &[ContainmentTable]) {
    for (f, sets) in tables {
        if let Some(lane) = lanes.get_mut(*f).filter(|l| **l != UNCONSTRAINED) {
            let j = sets.iter().position(|s| s == lane).expect("collected pin");
            *lane = 1 << j;
        }
    }
}

fn collect_pins(nodes: &[AgreementNode], pins: &mut [Vec<u64>]) {
    for node in nodes {
        match node {
            AgreementNode::Constraint { lanes, .. } => collect_lane_pins(lanes, pins),
            AgreementNode::AnyOf { rows, .. } => {
                for lanes in rows {
                    collect_lane_pins(lanes, pins);
                }
            }
            AgreementNode::Group(children) | AgreementNode::Repeat { children, .. } => {
                collect_pins(children, pins)
            }
            AgreementNode::Alternation(branches) => collect_pins(branches, pins),
        }
    }
}

fn rewrite_pins(nodes: &mut [AgreementNode], tables: &[ContainmentTable]) {
    for node in nodes {
        match node {
            AgreementNode::Constraint { lanes, .. } => rewrite_lane_pins(lanes, tables),
            AgreementNode::AnyOf { rows, .. } => {
                for lanes in rows {
                    rewrite_lane_pins(lanes, tables);
                }
            }
            AgreementNode::Group(children) | AgreementNode::Repeat { children, .. } => {
                rewrite_pins(children, tables)
            }
            AgreementNode::Alternation(branches) => rewrite_pins(branches, tables),
        }
    }
}

impl CompiledPattern {
    /// Rewrite this allomorph environment's arcs so a segment passes a pinned feature only when its whole value set lies inside the pin, as hc.dll's `IsSupersetOf` requires; returns the per-feature set tables `EnvFst` applies to each segment. A feature with more than 62 distinct pins keeps overlap matching.
    pub(crate) fn encode_containment(&mut self, grammar: &Grammar) -> Vec<ContainmentTable> {
        let phon = &grammar.phon_features;
        let mut pins = vec![Vec::new(); phon.len()];
        collect_pins(&self.agreement_nodes, &mut pins);
        let tables: Vec<ContainmentTable> = pins
            .into_iter()
            .enumerate()
            .filter(|(f, sets)| {
                !sets.is_empty()
                    && containment_encodable(phon.mask(FlatIndex(*f as u32)), sets.len())
            })
            .collect();
        if tables.is_empty() {
            return tables;
        }
        let mut nodes = self.agreement_nodes.clone();
        rewrite_pins(&mut nodes, &tables);
        self.input.nodes = nodes.iter().map(AgreementNode::compile_node).collect();
        tables
    }
}

/// A construct in an authored pattern that the frozen pg-fst FSA path cannot express (flag, don't
/// hack — the frozen contract stays intact and the caller falls back to the managed engine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeError {
    /// A natural-class id out of range (loader invariant violation).
    BadNatClass(NatClassId),
    /// A char-def id out of range in the resolution table.
    BadCharDef(CharDefId),
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::BadNatClass(id) => write!(f, "natural-class id {} out of range", id.0),
            BridgeError::BadCharDef(id) => write!(f, "char-def id {} out of range", id.0),
        }
    }
}

impl std::error::Error for BridgeError {}

/// A compiled authored pattern: the FST node sequence plus the anchor flags lifted out of any
/// `PatternNode::Anchor` nodes (which pg-fst expresses as traversal flags, not nodes).
#[derive(Clone, Debug)]
pub struct CompiledPattern {
    pub(crate) agreement_nodes: Vec<AgreementNode>,
    pub input: CompileInput,
    pub anchor_start: bool,
    pub anchor_end: bool,
    /// Count of top-level segment-matching nodes (excludes anchors; a quantifier counts as one).
    /// Rule drivers use this to reason about target/RHS child counts.
    pub top_level_len: usize,
    /// `true` if any `<SimpleContext>` in this pattern carried alpha variables: the compiled FST is
    /// then a sound over-approximation (variable-governed lanes lowered to `UNCONSTRAINED`) and the
    /// found span must be agreement-checked before use (see module docs — the frozen-contract gap).
    pub uses_alpha_vars: bool,
    /// Per-segment-matching-node alpha-variable occurrences (see `pattern_var_occurrences`); the
    /// `pg_rules::rewrite` agreement check binds/verifies these against actual node lanes.
    pub node_vars: Vec<Vec<VarOccur>>,
}

impl CompiledPattern {
    /// Compile to a frozen forward FST (traversal direction defaults to `LeftToRight`). The rule
    /// drivers pass an explicit direction via `pg_fst::CompileInput::compile_with_direction`.
    pub fn compile(&self) -> Fst {
        self.input.compile()
    }
}

/// A grammar-scoped pattern compiler. `table` is the char-def table that `PatternNode::CharDef`
/// and `SegmentNaturalClass` ids resolve against (phonological rules default to `TableId(0)`, the
/// only table in every reference grammar).
pub struct PatternBridge<'g> {
    grammar: &'g Grammar,
    table: TableId,
    deterministic: bool,
    // Allomorph identity inputs: docs/research/pg-rules-p10-identity-lane-design-notes.md.
    id_lane: bool,
    strrep: Option<StrRepMatcher>,
    listed_exact: bool,
    /// Classes the pattern defines itself, numbered after the grammar's own: a `NatClassId` at or past `grammar.natural_classes.len()` indexes here. Query patterns such as `[+voice]` have no class in the grammar.
    extra_classes: &'g [NaturalClass],
}

/// Exact literal membership for featureless segments, with 63 character ids per FST lane.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StrRepMatcher {
    width: usize,
    count: usize,
}

impl StrRepMatcher {
    /// The matcher a featureless grammar uses wherever it matches segments: feature lanes cannot tell its segments apart, so identity lanes carry everything. `None` for a featured grammar.
    pub(crate) fn new(grammar: &Grammar, table: &CharDefTable) -> Option<Self> {
        grammar
            .phon_features
            .is_empty()
            .then(|| Self::identity(grammar, table))
    }

    /// Identity lanes laid after the feature lanes, for any grammar. A featured grammar matches features first and uses these only to separate segments whose feature bundles coincide (a featureless letter unifies with every authored segment), so a literal in an environment still names one segment at any char-def count.
    pub(crate) fn identity(grammar: &Grammar, table: &CharDefTable) -> Self {
        Self {
            width: pg_grammar_model::membership::width(&grammar.phon_features),
            count: table.len(),
        }
    }

    /// The lane count of a fully constrained identity row: the feature lanes then one lane per 63 character ids.
    pub(crate) fn lane_count(self) -> usize {
        self.width + self.count.div_ceil(63)
    }

    /// The chunk index and member bits for each chunk that holds a member of `members`.
    pub(crate) fn chunks_of(self, members: impl Iterator<Item = u32>) -> Vec<(usize, u64)> {
        let mut chunks: Vec<(usize, u64)> = Vec::new();
        for cd in members {
            assert!(
                (cd as usize) < self.count,
                "StrRep constraint is outside its table"
            );
            let chunk = cd as usize / 63;
            match chunks.iter_mut().find(|(c, _)| *c == chunk) {
                Some((_, bits)) => *bits |= 1 << (cd % 63),
                None => chunks.push((chunk, 1 << (cd % 63))),
            }
        }
        chunks
    }

    /// Constrain to any of the members whose bits sit in `chunk`; a chunk is the unit of exact membership, so one class needs one alternative per chunk it touches.
    pub(crate) fn constrain_chunk(self, lanes: &mut Vec<u64>, chunk: usize, bits: u64) {
        lanes.resize(self.width + self.count.div_ceil(63), UNCONSTRAINED);
        lanes[self.width + chunk] = bits;
    }

    pub(crate) fn constrain(self, lanes: &mut Vec<u64>, cd: u32) {
        assert!(
            (cd as usize) < self.count,
            "StrRep constraint is outside its table"
        );
        lanes.resize(self.width + self.count.div_ceil(63), UNCONSTRAINED);
        lanes[self.width + cd as usize / 63] = 1 << (cd % 63);
    }

    pub(crate) fn input(self, lanes: &mut impl LaneVec, cd: u32, set: &pg_shape::CdSet) {
        let chunks = self.count.div_ceil(63);
        if cd == pg_shape::NO_CHAR_DEF && matches!(set, pg_shape::CdSet::Unrestricted) {
            lanes.resize_lanes(self.width + chunks, UNCONSTRAINED);
            return;
        }
        // A producer may have trimmed trailing unconstrained feature lanes; restore them as unconstrained before the identity chunks, or the gap would read as a feature constraint.
        if lanes.lanes_len() < self.width {
            lanes.resize_lanes(self.width, UNCONSTRAINED);
        }
        // The high bit keeps an unrelated chunk nonempty without matching any literal constraint.
        lanes.resize_lanes(self.width + chunks, 1 << 63);
        if cd != pg_shape::NO_CHAR_DEF {
            assert!(
                (cd as usize) < self.count,
                "StrRep input is outside its table"
            );
            lanes.or_lane(self.width + cd as usize / 63, 1 << (cd % 63));
        } else if let pg_shape::CdSet::Members(bits) = set {
            for id in 0..self.count as u32 {
                if bits.contains(id) {
                    lanes.or_lane(self.width + id as usize / 63, 1 << (id % 63));
                }
            }
        }
    }
}

/// Shared lane buffer interface so `push_id_lane` and `StrRepMatcher::input` write into either `Vec<u64>` or inline `SegmentLanes`.
pub(crate) trait LaneVec {
    fn lanes_len(&self) -> usize;
    fn push_lane(&mut self, value: u64);
    fn resize_lanes(&mut self, new_len: usize, value: u64);
    fn or_lane(&mut self, index: usize, value: u64);
}

impl LaneVec for Vec<u64> {
    #[inline]
    fn lanes_len(&self) -> usize {
        self.len()
    }
    #[inline]
    fn push_lane(&mut self, value: u64) {
        self.push(value);
    }
    #[inline]
    fn resize_lanes(&mut self, new_len: usize, value: u64) {
        self.resize(new_len, value);
    }
    #[inline]
    fn or_lane(&mut self, index: usize, value: u64) {
        self[index] |= value;
    }
}

impl LaneVec for pg_fst::SegmentLanes {
    #[inline]
    fn lanes_len(&self) -> usize {
        self.len()
    }
    #[inline]
    fn push_lane(&mut self, value: u64) {
        self.push(value);
    }
    #[inline]
    fn resize_lanes(&mut self, new_len: usize, value: u64) {
        self.resize(new_len, value);
    }
    #[inline]
    fn or_lane(&mut self, index: usize, value: u64) {
        self[index] |= value;
    }
}

/// The allomorph identity lane's index for `table`, or `None` when the table cannot be represented
/// exactly in one `u64` (> 64 char-defs — Amharic's 422-def table): identity discrimination is
/// then disabled wholesale (constraints and inputs both omit the lane), preserving the feature-only
/// over-approximation rather than silently truncating membership. The lane follows the shared
/// matching lanes (`membership::width`), so it cannot collide with phonological or eligibility lanes.
pub(crate) fn id_lane_width(grammar: &Grammar, table: TableId) -> Option<usize> {
    (grammar.char_tables[table.0 as usize].len() <= 64)
        .then(|| pg_grammar_model::membership::width(&grammar.phon_features))
}

/// Pad `lanes` with `UNCONSTRAINED` up to the identity-lane index `w`, then push the membership
/// bitset `bits` there. (`lanes` may be shorter than `w` if a producer trimmed trailing
/// unconstrained feature lanes; padding preserves that meaning.)
pub(crate) fn push_id_lane(lanes: &mut impl LaneVec, w: usize, bits: u64) {
    debug_assert!(
        lanes.lanes_len() <= w,
        "feature lanes wider than the id-lane index"
    );
    while lanes.lanes_len() < w {
        lanes.push_lane(UNCONSTRAINED);
    }
    lanes.push_lane(bits);
}

impl<'g> PatternBridge<'g> {
    /// A bridge resolving against table `TableId(0)`, compiling deterministic FSTs.
    pub fn new(grammar: &'g Grammar) -> Self {
        PatternBridge {
            grammar,
            table: TableId(0),
            deterministic: true,
            id_lane: false,
            strrep: None,
            listed_exact: false,
            extra_classes: &[],
        }
    }

    /// Match a listed class of featured sounds by its list, for a query that asks for exact membership.
    pub(crate) fn listed_exact(mut self, on: bool) -> Self {
        self.listed_exact = on;
        self
    }

    /// The sounds `kind` matches by identity; a featured list has them only under `listed_exact`.
    fn members_by_identity<'k>(&self, kind: &'k NaturalClassKind) -> Option<&'k [CharDefId]> {
        match kind {
            NaturalClassKind::Segments(members) => Some(members),
            NaturalClassKind::SharedFeatures { listed, .. } if self.listed_exact => Some(listed),
            NaturalClassKind::SharedFeatures { .. } | NaturalClassKind::Feature(_) => None,
        }
    }

    /// Resolve class ids past the grammar's own against `classes`.
    pub(crate) fn with_extra_classes(mut self, classes: &'g [NaturalClass]) -> Self {
        self.extra_classes = classes;
        self
    }

    fn class(&self, id: NatClassId) -> Option<&'g NaturalClass> {
        let at = id.0 as usize;
        let own = self.grammar.natural_classes.len();
        match at.checked_sub(own) {
            None => self.grammar.natural_classes.get(at),
            Some(extra) => self.extra_classes.get(extra),
        }
    }

    /// Resolve char-defs/segment classes against a specific table.
    pub fn with_table(mut self, table: TableId) -> Self {
        self.table = table;
        self
    }

    /// Opt in to the allomorph `StrRep` identity lane (see the field doc). Callers must feed the
    /// resulting FSTs inputs built with the same lane (`crate::morph::transfer::segs_of`).
    pub fn id_lane(mut self, on: bool) -> Self {
        self.id_lane = on;
        self
    }

    /// Carry identity in the chunked `StrRep` lanes when `on`, for a featureless grammar only.
    pub(crate) fn strrep(mut self, on: bool) -> Self {
        self.strrep = on
            .then(|| {
                StrRepMatcher::new(
                    self.grammar,
                    &self.grammar.char_tables[self.table.0 as usize],
                )
            })
            .flatten();
        self
    }

    /// Like `strrep`, but a featured grammar carries the identity lanes after its feature lanes too.
    pub(crate) fn identity_lanes(mut self, on: bool) -> Self {
        let table = &self.grammar.char_tables[self.table.0 as usize];
        self.strrep = on.then(|| StrRepMatcher::identity(self.grammar, table));
        self
    }

    /// Select `Determinize()` (true) vs `EpsilonRemoval()` (false) — analysis is nondeterministic
    /// (`MatcherSettings.Nondeterministic = true` ⇒ `deterministic = false`).
    pub fn deterministic(mut self, det: bool) -> Self {
        self.deterministic = det;
        self
    }

    /// An allomorph environment lane at its feature's full mask is a feature the literal or class lacks, which pins nothing; hc.dll's subsumption iterates only the constraint's own features, so it must not reject a segment that also lacks the feature.
    fn unpin_absent_lanes(&self, lanes: &mut [u64]) {
        if !self.id_lane {
            return;
        }
        let phon = &self.grammar.phon_features;
        for (f, lane) in lanes.iter_mut().enumerate().take(phon.len()) {
            if *lane == phon.mask(FlatIndex(f as u32)) {
                *lane = UNCONSTRAINED;
            }
        }
    }

    fn feature_width(&self) -> usize {
        pg_grammar_model::membership::width(&self.grammar.phon_features)
    }

    // Feature-lane unions overapproximate member correlation; identity constraints preserve exact membership.
    fn nat_class_lanes(&self, id: NatClassId) -> Result<Vec<u64>, BridgeError> {
        let nc = self.class(id).ok_or(BridgeError::BadNatClass(id))?;
        let w = self.feature_width();
        if let Some(segs) = self.members_by_identity(&nc.kind) {
            // A SegmentNaturalClass matches any listed segment, so the constraint is the lane-wise union of their feature bundles, starting from all-zero (no segment).
            let table = &self.grammar.char_tables[self.table.0 as usize];
            let mut lanes = vec![0u64; w];
            for cd in segs {
                let member = table.get(*cd).matching_lanes();
                for (i, &l) in member.iter().enumerate() {
                    lanes[i] |= l;
                }
            }
            lanes[w - 1] &= pg_grammar_model::membership::class_bits(
                nc,
                self.grammar.phon_features.type_flat(),
            );
            self.unpin_absent_lanes(&mut lanes);
            // Member-set bits preserve identity where feature unions lose correlation.
            if self.id_lane {
                if let Some(idw) = id_lane_width(self.grammar, self.table) {
                    let bits = segs.iter().fold(0u64, |acc, cd| acc | (1u64 << cd.0));
                    push_id_lane(&mut lanes, idw, bits);
                }
            }
            return Ok(lanes);
        }
        match &nc.kind {
            NaturalClassKind::SharedFeatures { pairs, .. } => {
                let mut lanes = vec![UNCONSTRAINED; w];
                lanes[w - 1] = pg_grammar_model::membership::class_bits(
                    nc,
                    self.grammar.phon_features.type_flat(),
                );
                for (flat, bits) in pairs {
                    lanes[flat.0 as usize] = bits.0;
                }
                self.unpin_absent_lanes(&mut lanes);
                Ok(lanes)
            }
            NaturalClassKind::Feature(pairs) => {
                let mut lanes = vec![UNCONSTRAINED; w];
                lanes[w - 1] = pg_grammar_model::membership::class_bits(
                    nc,
                    self.grammar.phon_features.type_flat(),
                );
                for (flat, bits) in pairs {
                    lanes[flat.0 as usize] = bits.0;
                }
                // C#'s `NaturalClass` ctor stamps every `FeatureNaturalClass` FS with `Type=Segment`, so this pin keeps a bare natural-class node from spuriously matching a `Boundary` node; `Segments`-kind needs no equivalent pin (its members already carry a genuine `Type`).
                // See `docs/research/pg-rules-p10-identity-lane-design-notes.md` for the confirmed-real repro and the separate bug it was originally conflated with.
                lanes[self.grammar.phon_features.type_flat().0 as usize] =
                    pg_grammar_model::featsys::TYPE_SEGMENT_BITS;
                Ok(lanes)
            }
            NaturalClassKind::Segments(_) => unreachable!("a list matches by identity above"),
        }
    }

    /// Resolve a `<SimpleContext>` to lanes; alpha-variable-governed lanes are lowered to `UNCONSTRAINED` since the frozen FSA path cannot bind variables. Returns the lanes and whether any variable was lowered.
    fn simple_context_lanes(&self, sc: &SimpleContext) -> Result<(Vec<u64>, bool), BridgeError> {
        let mut lanes = self.nat_class_lanes(sc.nat_class)?;
        for av in &sc.vars {
            let f = av.feature.0 as usize;
            if f < lanes.len() {
                // The variable governs this feature's value at match time; the FST can't bind it, so defer agreement to the rule driver.
                lanes[f] = UNCONSTRAINED;
            }
        }
        Ok((lanes, !sc.vars.is_empty()))
    }

    fn char_def_lanes(&self, cd: CharDefId) -> Result<Vec<u64>, BridgeError> {
        let table = &self.grammar.char_tables[self.table.0 as usize];
        if cd.0 as usize >= table.len() {
            return Err(BridgeError::BadCharDef(cd));
        }
        let mut lanes = table.get(cd).literal_constraint_lanes();
        self.unpin_absent_lanes(&mut lanes);
        // Literal membership is narrower than feature unifiability.
        if self.id_lane {
            if let Some(idw) = id_lane_width(self.grammar, self.table) {
                push_id_lane(&mut lanes, idw, 1u64 << cd.0);
            }
        }
        if let Some(strrep) = self.strrep {
            strrep.constrain(&mut lanes, cd.0);
        }
        Ok(lanes)
    }

    /// Compile a node sequence, resolving anchors into the running flags (`anchor` closure).
    fn compile_nodes(
        &self,
        nodes: &[PatternNode],
        out: &mut Vec<AgreementNode>,
        anchor_start: &mut bool,
        anchor_end: &mut bool,
        uses_vars: &mut bool,
    ) -> Result<(), BridgeError> {
        for node in nodes {
            match node {
                PatternNode::Context(sc) => {
                    let (lanes, had_vars) = self.simple_context_lanes(sc)?;
                    *uses_vars |= had_vars;
                    let class = self
                        .class(sc.nat_class)
                        .ok_or(BridgeError::BadNatClass(sc.nat_class))?;
                    if let (Some(strrep), Some(members)) =
                        (self.strrep, self.members_by_identity(&class.kind))
                    {
                        // One row per chunk the members touch: within a chunk the member bits union exactly.
                        let mut rows: Vec<Vec<u64>> = strrep
                            .chunks_of(members.iter().map(|cd| cd.0))
                            .into_iter()
                            .map(|(chunk, bits)| {
                                let mut member = lanes.clone();
                                strrep.constrain_chunk(&mut member, chunk, bits);
                                member
                            })
                            .collect();
                        let vars = context_vars(sc);
                        out.push(match rows.len() {
                            0 => AgreementNode::Alternation(Vec::new()),
                            1 => AgreementNode::Alternation(vec![AgreementNode::Constraint {
                                lanes: rows.remove(0),
                                vars,
                            }]),
                            _ => AgreementNode::AnyOf { rows, vars },
                        });
                    } else {
                        out.push(AgreementNode::Constraint {
                            lanes,
                            vars: context_vars(sc),
                        });
                    }
                }
                PatternNode::CharDef(cd) => {
                    out.push(AgreementNode::Constraint {
                        lanes: self.char_def_lanes(*cd)?,
                        vars: Vec::new(),
                    });
                }
                PatternNode::Quantifier { min, max, children } => {
                    let mut child_nodes = Vec::new();
                    // A quantifier body can't itself contain a template anchor in HC's grammar, so the recursion's own anchor flags are throwaway and stay false for real data.
                    let (mut cs, mut ce) = (false, false);
                    self.compile_nodes(children, &mut child_nodes, &mut cs, &mut ce, uses_vars)?;
                    out.push(AgreementNode::Repeat {
                        min: *min,
                        max: *max,
                        children: child_nodes,
                    });
                }
                PatternNode::Segments { table, shape } => {
                    let seg_table = &self.grammar.char_tables[table.0 as usize];
                    let mut children = Vec::new();
                    for (i, _kind, char_def, _flags) in shape.shape.interior() {
                        let _ = i;
                        let mut lanes = seg_table
                            .get(CharDefId(char_def))
                            .literal_constraint_lanes();
                        self.unpin_absent_lanes(&mut lanes);
                        // Membership bits use the owning table's character-definition ids.
                        if self.id_lane && *table == self.table {
                            if let Some(idw) = id_lane_width(self.grammar, *table) {
                                push_id_lane(&mut lanes, idw, 1u64 << char_def);
                            }
                        }
                        if let Some(strrep) = self.strrep.filter(|_| *table == self.table) {
                            strrep.constrain(&mut lanes, char_def);
                        }
                        children.push(AgreementNode::Constraint {
                            lanes,
                            vars: Vec::new(),
                        });
                    }
                    out.push(AgreementNode::Group(children));
                }
                PatternNode::Anchor(AnchorSide::Left) => *anchor_start = true,
                PatternNode::Anchor(AnchorSide::Right) => *anchor_end = true,
            }
        }
        Ok(())
    }

    /// Compile one authored `Pattern` into a `CompiledPattern`.
    pub fn compile_pattern(&self, pattern: &Pattern) -> Result<CompiledPattern, BridgeError> {
        let mut nodes = Vec::new();
        let mut anchor_start = false;
        let mut anchor_end = false;
        let mut uses_alpha_vars = false;
        self.compile_nodes(
            &pattern.nodes,
            &mut nodes,
            &mut anchor_start,
            &mut anchor_end,
            &mut uses_alpha_vars,
        )?;
        let top_level_len = nodes.len();
        let node_vars = pattern_var_occurrences(pattern);
        let input = CompileInput::new(nodes.iter().map(AgreementNode::compile_node).collect())
            .deterministic(self.deterministic);
        Ok(CompiledPattern {
            agreement_nodes: nodes,
            input,
            anchor_start,
            anchor_end,
            top_level_len,
            uses_alpha_vars,
            node_vars,
        })
    }
}

#[cfg(test)]
mod split_class_tests {
    use super::*;

    /// `ncSplit` has a member on each side of the 63rd character definition; `ncNear` has both below it.
    fn grammar() -> Grammar {
        let segment = |id: String, rep: char| {
            format!(
                r#"<SegmentDefinition id="{id}"><Representations><Representation>{rep}</Representation></Representations></SegmentDefinition>"#
            )
        };
        let segments: String = (0..64)
            .map(|n| {
                let rep = char::from_u32(0x4E00 + n).expect("a CJK ideograph");
                segment(format!("c{n}"), rep)
            })
            .collect();
        let xml = format!(
            r#"<HermitCrabInput><Language><Name>Split</Name>
<PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
<CharacterDefinitionTable id="tbl"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions></CharacterDefinitionTable>
<NaturalClasses>
<SegmentNaturalClass id="ncSplit"><Name>Split</Name><Segment segment="c0" /><Segment segment="c63" /></SegmentNaturalClass>
<SegmentNaturalClass id="ncNear"><Name>Near</Name><Segment segment="c0" /><Segment segment="c1" /></SegmentNaturalClass>
</NaturalClasses>
<Strata><Stratum characterDefinitionTable="tbl"><Name>Main</Name></Stratum></Strata>
</Language></HermitCrabInput>"#
        );
        pg_grammar::load(&xml).expect("split-class grammar loads")
    }

    #[test]
    fn a_class_split_over_identity_chunks_is_one_nondeterministic_constraint() {
        let grammar = grammar();
        let bridge = PatternBridge::new(&grammar)
            .deterministic(false)
            .identity_lanes(true);
        let repeated = |class: u32| {
            let context = PatternNode::Context(SimpleContext {
                nat_class: NatClassId(class),
                vars: Vec::new(),
            });
            let pattern = Pattern {
                nodes: vec![PatternNode::Quantifier {
                    min: 2,
                    max: Some(3),
                    children: vec![context],
                }],
            };
            bridge.compile_pattern(&pattern).expect("pattern compiles")
        };
        let (split, near) = (repeated(0), repeated(1));

        let strrep = StrRepMatcher::identity(&grammar, &grammar.char_tables[0]);
        let seg = |cd: u32| {
            let mut lanes = Vec::new();
            strrep.input(&mut lanes, cd, &pg_shape::CdSet::Unrestricted);
            lanes
        };
        let fst = split.compile();
        assert_eq!(fst.arc_count(), near.compile().arc_count());
        let accepts = |cds: &[u32]| {
            pg_fst::Transduce::from_lanes(&fst, cds.iter().map(|&cd| seg(cd)).collect())
                .anchored(true, true)
                .accepts()
        };
        assert!(accepts(&[0, 63]), "matches first row then second row");
        assert!(accepts(&[63, 0]), "matches second row then first row");
        assert!(accepts(&[63, 63]), "matches second row repeatedly");
        assert!(!accepts(&[0, 1]), "rejects a segment outside the class");
        let AgreementNode::Repeat { children, .. } = &split.agreement_nodes[0] else {
            panic!("the quantifier stays a repeat");
        };
        assert!(
            matches!(&children[..], [AgreementNode::AnyOf { rows, .. }] if rows.len() == 2),
            "a class split across two identity chunks is one AnyOf node holding both rows"
        );
    }
}
