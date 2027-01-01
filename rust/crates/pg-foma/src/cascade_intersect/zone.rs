//! Zone layers: the edge-only affix rules of one stratum (plan 2.4.2, 2.4.5).
//!
//! An allomorph is **edge-only** when its right-hand side is `inserts · Copy(0) … Copy(n-1) ·
//! inserts`. With the left-hand side's conditions dropped (M2) one application is `x -> p x' q`,
//! `x'` = `x` with any boundaries dropped. A zone layer reads its input as the identity with
//! boundary keep-or-drop and adds prefix blocks on the left and suffix blocks on the right:
//!
//! - **Ordered chain** (a Linear stratum): reading outward from the stem, rule positions are
//!   nondecreasing and each rule applies at most `max_apps` times (an unrolled counted repeat up
//!   to [`MAX_UNROLL`]; above that a plain loop, which is a superset). The prefix chain is read
//!   outermost first, so its positions descend; the suffix chain ascends. The positions are the
//!   stratum's rule list in declared order, then the slots of its templates (one optional pass,
//!   each slot once, any of its rules).
//! - **Unordered pool**: `Pre* · id · Suf*` over every edge allomorph of every rule of the stratum.
//!
//! Circumfix halves are not paired (a superset): each half is a prefix or suffix block with its
//! own tag. A null allomorph is a tagged epsilon self-loop arc (no state, plan 2.0). Start-state
//! epsilon moves are removed at build by copying arcs (no subset construction), so the start state
//! contains the identity and is final.

use std::collections::BTreeSet;

use pg_cascade::{
    BuildMeter, BuildRefused, BuildStop, Input, NfaBuilder, NfaLayer, Output, Tag, TokenSet,
};
use pg_grammar::model::{
    AffixAllomorphDef, MRuleId, OutputAction, PartRef, PatternNode, SegmentedText,
};

mod pass;

pub use pass::{build_pass_zone, stage_is_vacuous, PassModel, PassSlot, PassTemplate};
#[cfg(test)]
pub(crate) use pass::{PassFault, FAULT as PASS_FAULT};

pub const MAX_UNROLL: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteriorKind {
    Modify,
    InsertContext,
    /// Some part of the left-hand side is not copied (and the copies are otherwise in order).
    Truncation,
    /// A part copied more than once that is not an edge shape (see [`RedupEdges`]): Recipe T models it.
    Reduplication,
    /// Infix, reordering or no copy at all.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlloShape {
    Edge {
        pre: Vec<u32>,
        suf: Vec<u32>,
    },
    /// Reduplication around a whole faithful copy of the input: see [`RedupEdges`].
    Redup(RedupEdges),
    Interior(InteriorKind),
}

/// One piece of material a reduplicating allomorph writes outside its faithful copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    /// Inserted segments.
    Tok(Vec<u32>),
    /// A copy of a part of the input that is not the faithful one: any string of at most this
    /// many non-boundary units, boundaries anywhere; any string when `None` or above
    /// [`MAX_FREE_BOUND`]. The bound is the longest the part's pattern can match.
    Free(FreeBound),
    /// A [`Piece::Free`] copy resolved against its LHS part's natural-class / segment token sets.
    Constrained(CopySpec),
}

/// One segment position inside a bounded reduplication copy.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CopyStep {
    /// Whether a segment must be emitted at this position (`false` when optional or nullable).
    pub required: bool,
    /// Allowed non-boundary token ids (sorted, deduped); `None` allows any non-boundary unit.
    pub tokens: Option<Vec<u32>>,
}

/// Resolved token-set constraint for a reduplication free copy.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CopySpec {
    /// Bounded sequence of per-position token steps (`steps.len() <= MAX_FREE_BOUND`).
    Bounded(Vec<CopyStep>),
    /// Unbounded or widened copy: at least `min` segments drawn from `tokens` (`None` = any unit).
    Unbounded { min: u32, tokens: Option<Vec<u32>> },
}

/// What one [`PatternNode`] can emit as a non-boundary token inside a reduplication free copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyNodeTokens {
    /// Matches no non-boundary token (anchor or boundary literal).
    Empty,
    /// Matches one non-boundary token from `tokens` (sorted, deduped), or empty if `may_be_boundary`.
    Set {
        tokens: Vec<u32>,
        may_be_boundary: bool,
    },
    /// Matches any non-boundary unit.
    Any,
}

/// How many non-boundary units a free copy writes: at least `min`, at most `max` (any number when
/// `None` or above [`MAX_FREE_BOUND`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FreeBound {
    pub min: u32,
    pub max: Option<u32>,
}

/// A reduplicating allomorph read as an edge shape (plan 2.4.4, W10).
///
/// Its right-hand side holds the input parts `0 .. n-1` copied in order and adjacent (the
/// faithful copy: the whole input, as for an edge allomorph) with inserts and further copies
/// of parts around that run. Each further copy is HC's copy of a part of the input, so it is a
/// string within the part's length bound over its allowed token sets (or the unit alphabet when
/// unresolved): a superset, and a regular one, of every copy HC can write. `pre` is written before
/// the input and `suf` after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RedupEdges {
    pub pre: Vec<Piece>,
    pub suf: Vec<Piece>,
}

/// The most tokens a bounded free copy writes before it widens to any length.
pub const MAX_FREE_BOUND: u32 = 6;

/// The most shape nodes a pattern matches (an upper bound on its non-boundary tokens); `None` if unbounded.
fn pattern_max_len(nodes: &[PatternNode]) -> Option<u32> {
    let mut total = 0u32;
    for n in nodes {
        let one = match n {
            PatternNode::Context(_) | PatternNode::CharDef(_) => 1,
            PatternNode::Segments { shape, .. } => shape.shape.interior().count() as u32,
            PatternNode::Anchor(_) => 0,
            PatternNode::Quantifier { max, children, .. } => {
                (*max)?.saturating_mul(pattern_max_len(children)?)
            }
        };
        total = total.saturating_add(one);
    }
    Some(total)
}

/// The fewest non-boundary tokens a pattern always matches (literals count 0: they may be boundaries).
fn pattern_min_len(nodes: &[PatternNode]) -> u32 {
    let mut total = 0u32;
    for n in nodes {
        let one = match n {
            PatternNode::Context(_) => 1,
            PatternNode::CharDef(_) | PatternNode::Segments { .. } | PatternNode::Anchor(_) => 0,
            PatternNode::Quantifier { min, children, .. } => {
                min.saturating_mul(pattern_min_len(children))
            }
        };
        total = total.saturating_add(one);
    }
    total
}

enum RedupItem {
    Tok(Vec<u32>),
    Part(usize),
}

fn redup_items(a: &AffixAllomorphDef) -> Option<(Vec<RedupItem>, Vec<RedupItem>)> {
    let n = a.lhs.len();
    // `items[i]` is the part a copy refers to (`Some`) or an insert (`None`), parallel to `raw`.
    let mut items: Vec<Option<u16>> = Vec::new();
    let mut raw: Vec<RedupItem> = Vec::new();
    for action in &a.rhs {
        match action {
            OutputAction::InsertSegments { shape, .. } => {
                let t = insert_tokens(shape);
                if !t.is_empty() {
                    items.push(None);
                    raw.push(RedupItem::Tok(t));
                }
            }
            OutputAction::Copy(PartRef::Input(k)) if usize::from(*k) < n => {
                items.push(Some(*k));
                raw.push(RedupItem::Part(usize::from(*k)));
            }
            _ => return None,
        }
    }
    if n == 0 {
        return None;
    }
    let start = (0..=items.len().checked_sub(n)?)
        .find(|&s| (0..n).all(|j| items[s + j] == Some(j as u16)))?;
    let mut pre = raw;
    let tail = pre.split_off(start);
    let suf: Vec<RedupItem> = tail.into_iter().skip(n).collect();
    if pre
        .iter()
        .chain(&suf)
        .all(|p| matches!(p, RedupItem::Tok(_)))
    {
        // No further copy: an edge shape (or an infix), not reduplication.
        return None;
    }
    Some((pre, suf))
}

/// `Some` when parts `0 .. n-1` appear as one adjacent run on the right and some further copy exists.
fn redup_shape(a: &AffixAllomorphDef) -> Option<RedupEdges> {
    let (pre, suf) = redup_items(a)?;
    let map = |items: Vec<RedupItem>| -> Vec<Piece> {
        items
            .into_iter()
            .map(|item| match item {
                RedupItem::Tok(t) => Piece::Tok(t),
                RedupItem::Part(k) => {
                    let nodes = &a.lhs[k].nodes;
                    Piece::Free(FreeBound {
                        min: pattern_min_len(nodes),
                        max: pattern_max_len(nodes),
                    })
                }
            })
            .collect()
    };
    Some(RedupEdges {
        pre: map(pre),
        suf: map(suf),
    })
}

fn expand_copy_steps(
    nodes: &[PatternNode],
    required: bool,
    resolve: &impl Fn(&PatternNode) -> CopyNodeTokens,
    out: &mut Vec<CopyStep>,
) -> bool {
    for n in nodes {
        match n {
            PatternNode::Anchor(_) => {}
            PatternNode::Context(_) | PatternNode::CharDef(_) => match resolve(n) {
                CopyNodeTokens::Empty => {}
                CopyNodeTokens::Set {
                    tokens,
                    may_be_boundary,
                } => {
                    if tokens.is_empty() && may_be_boundary {
                        continue;
                    }
                    if out.len() >= MAX_FREE_BOUND as usize {
                        return false;
                    }
                    out.push(CopyStep {
                        required: required && !may_be_boundary,
                        tokens: Some(tokens),
                    });
                }
                CopyNodeTokens::Any => {
                    if out.len() >= MAX_FREE_BOUND as usize {
                        return false;
                    }
                    out.push(CopyStep {
                        required,
                        tokens: None,
                    });
                }
            },
            PatternNode::Segments { shape, .. } => {
                for (_, _, cd, _) in shape.shape.interior() {
                    let node = PatternNode::CharDef(pg_grammar::chardef::CharDefId(cd));
                    if !expand_copy_steps(&[node], required, resolve, out) {
                        return false;
                    }
                }
            }
            PatternNode::Quantifier { min, max, children } => {
                if children.is_empty() {
                    continue;
                }
                let Some(max) = *max else {
                    return false;
                };
                let max = max.max(*min);
                for rep in 0..max {
                    let before = out.len();
                    let rep_req = required && rep < *min;
                    if !expand_copy_steps(children, rep_req, resolve, out) {
                        return false;
                    }
                    if out.len() == before {
                        break;
                    }
                }
            }
        }
    }
    true
}

fn union_copy_tokens(
    nodes: &[PatternNode],
    resolve: &impl Fn(&PatternNode) -> CopyNodeTokens,
    acc: &mut Option<BTreeSet<u32>>,
) {
    for n in nodes {
        if acc.is_none() {
            return;
        }
        match n {
            PatternNode::Anchor(_) => {}
            PatternNode::Context(_) | PatternNode::CharDef(_) => match resolve(n) {
                CopyNodeTokens::Empty => {}
                CopyNodeTokens::Set { tokens, .. } => {
                    if let Some(set) = acc.as_mut() {
                        set.extend(tokens);
                    }
                }
                CopyNodeTokens::Any => {
                    *acc = None;
                }
            },
            PatternNode::Segments { shape, .. } => {
                for (_, _, cd, _) in shape.shape.interior() {
                    let node = PatternNode::CharDef(pg_grammar::chardef::CharDefId(cd));
                    union_copy_tokens(&[node], resolve, acc);
                }
            }
            PatternNode::Quantifier { children, .. } => {
                union_copy_tokens(children, resolve, acc);
            }
        }
    }
}

fn resolved_min_len(
    nodes: &[PatternNode],
    resolve: &impl Fn(&PatternNode) -> CopyNodeTokens,
) -> u32 {
    let mut total = 0u32;
    for n in nodes {
        let one = match n {
            PatternNode::Context(_) => match resolve(n) {
                CopyNodeTokens::Empty => 0,
                CopyNodeTokens::Set {
                    may_be_boundary: true,
                    ..
                } => 0,
                CopyNodeTokens::Set {
                    may_be_boundary: false,
                    ..
                }
                | CopyNodeTokens::Any => 1,
            },
            PatternNode::CharDef(_) | PatternNode::Segments { .. } | PatternNode::Anchor(_) => 0,
            PatternNode::Quantifier { min, children, .. } => {
                min.saturating_mul(resolved_min_len(children, resolve))
            }
        };
        total = total.saturating_add(one);
    }
    total
}

/// Resolves a reduplicating allomorph's free copies against its LHS parts' allowed token sets.
pub fn resolve_redup(
    a: &AffixAllomorphDef,
    resolve: impl Fn(&PatternNode) -> CopyNodeTokens,
) -> Option<RedupEdges> {
    let (pre, suf) = redup_items(a)?;
    let map = |items: Vec<RedupItem>| -> Vec<Piece> {
        items
            .into_iter()
            .map(|item| match item {
                RedupItem::Tok(t) => Piece::Tok(t),
                RedupItem::Part(k) => {
                    let nodes = &a.lhs[k].nodes;
                    let mut steps = Vec::new();
                    let spec = if expand_copy_steps(nodes, true, &resolve, &mut steps) {
                        CopySpec::Bounded(steps)
                    } else {
                        let mut acc = Some(BTreeSet::new());
                        union_copy_tokens(nodes, &resolve, &mut acc);
                        CopySpec::Unbounded {
                            min: resolved_min_len(nodes, &resolve).min(MAX_FREE_BOUND),
                            tokens: acc.map(|s| s.into_iter().collect()),
                        }
                    };
                    Piece::Constrained(spec)
                }
            })
            .collect()
    };
    Some(RedupEdges {
        pre: map(pre),
        suf: map(suf),
    })
}

pub(super) fn insert_tokens(shape: &SegmentedText) -> Vec<u32> {
    shape.shape.interior().map(|(_, _, cd, _)| cd).collect()
}

/// The reduplication shape, or the interior kind it falls under when it has no such shape.
fn redup_or(a: &AffixAllomorphDef) -> AlloShape {
    if let Some(r) = redup_shape(a) {
        return AlloShape::Redup(r);
    }
    let mut seen = std::collections::HashSet::new();
    let repeated = a.rhs.iter().any(|x| match x {
        OutputAction::Copy(PartRef::Input(k)) => !seen.insert(*k),
        _ => false,
    });
    if !repeated {
        return AlloShape::Interior(InteriorKind::Other);
    }
    AlloShape::Interior(InteriorKind::Reduplication)
}

pub fn classify(a: &AffixAllomorphDef) -> AlloShape {
    if a.rhs.iter().any(|x| matches!(x, OutputAction::Modify(..))) {
        return AlloShape::Interior(InteriorKind::Modify);
    }
    if a.rhs
        .iter()
        .any(|x| matches!(x, OutputAction::InsertContext(_)))
    {
        return AlloShape::Interior(InteriorKind::InsertContext);
    }
    let n = a.lhs.len();
    let (mut pre, mut suf) = (Vec::new(), Vec::new());
    let mut copies: Vec<u16> = Vec::new();
    // 0 = leading inserts, 1 = copy run, 2 = trailing inserts
    let mut phase = 0;
    for action in &a.rhs {
        match action {
            OutputAction::InsertSegments { shape, .. } => {
                let t = insert_tokens(shape);
                match phase {
                    0 => pre.extend(t),
                    _ => {
                        phase = 2;
                        suf.extend(t);
                    }
                }
            }
            OutputAction::Copy(PartRef::Input(k)) => {
                if phase == 2 {
                    return redup_or(a);
                }
                phase = 1;
                copies.push(*k);
            }
            OutputAction::Copy(_) => return AlloShape::Interior(InteriorKind::Other),
            OutputAction::Modify(..) | OutputAction::InsertContext(_) => unreachable!(),
        }
    }
    let in_order = copies.windows(2).all(|w| w[0] < w[1]);
    if !in_order || copies.iter().any(|&k| k as usize >= n) {
        return redup_or(a);
    }
    if copies.len() == n && n > 0 {
        return AlloShape::Edge { pre, suf };
    }
    if !copies.is_empty() {
        return AlloShape::Interior(InteriorKind::Truncation);
    }
    AlloShape::Interior(InteriorKind::Other)
}

/// One way a rule can act at a position.
#[derive(Clone, Debug)]
pub struct Alt {
    pub rule: MRuleId,
    /// Reduplication: pieces written on each side instead of `pre` / `suf` (both empty), and the
    /// unit alphabet a free copy draws from.
    pub redup: Option<(RedupEdges, std::sync::Arc<[u32]>)>,
    /// The allomorph index, or the subrule index of a compounding rule.
    pub allomorph: usize,
    pub pre: Vec<u32>,
    pub suf: Vec<u32>,
    /// A compounding subrule's non-head block, next to the plain `pre` / `suf` inserts.
    pub nonhead: Option<NhBlock>,
}

/// Allowed affix choices for a compounding rule whose `inflectBeforeCompounding` or
/// `deriveBeforeCompounding` option is set, emitted as factored `P_{<=2} · T_nh · S_{<=2}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AffixedNh {
    pub pre_edges: Vec<(MRuleId, Vec<u32>)>,
    pub suf_edges: Vec<(MRuleId, Vec<u32>)>,
    pub pre_redups: Vec<(MRuleId, Vec<Piece>)>,
    pub suf_redups: Vec<(MRuleId, Vec<Piece>)>,
    pub null_rules: Vec<MRuleId>,
    pub units: std::sync::Arc<[u32]>,
}

/// A block `before · NH · after` written on one side of the stem; `NH` is one of `lexicon`, the
/// entries HermitCrab can take as this rule's non-head (`lex::non_head_sets`), optionally wrapped
/// by [`AffixedNh`] when the compounding rule enables a before-compounding option.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NhBlock {
    pub prefix: bool,
    pub before: Vec<u32>,
    pub after: Vec<u32>,
    pub lexicon: std::sync::Arc<NhLexicon>,
    pub affixed: Option<std::sync::Arc<AffixedNh>>,
}

/// Planted faults for affixed non-head mutation tests; each must turn a test red.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(test)]
pub(crate) enum AffixedFault {
    /// Enforce `p + s <= 2` instead of independent `p <= 2` and `s <= 2` (breaks 2-circumfix).
    SumCapTwo,
    /// Cap `P` and `S` depth to 1 instead of 2.
    DepthOne,
    /// Filter `non_head_sets` using bare `non_head_required_syn_fs` instead of backward closure.
    BareSynFsFilter,
    /// Omit `Tag::rule(affix_id)` on `P`/`S` and null self-loop arcs.
    DropAffixTag,
    /// Omit `Tag::nonhead(ei)` in `query::narrow_null_rules`.
    NarrowNullNoNonHead,
    /// Omit the `affixed` pointer from `TrieCache` keys.
    TrieCacheAlias,
    /// Admit only `own == stratum` instead of `own <= stratum`.
    OwnStratumEq,
}

#[cfg(test)]
thread_local! {
    pub(crate) static AFFIXED_FAULT: std::cell::Cell<Option<AffixedFault>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn affixed_fault(f: AffixedFault) -> bool {
    AFFIXED_FAULT.with(|c| c.get()) == Some(f)
}

#[cfg(not(test))]
#[allow(dead_code)]
pub(crate) fn affixed_fault(_: ()) -> bool {
    false
}

/// Every `(entry, token string)` of the lexicon's allomorphs: what a non-head can be.
pub type NhLexicon = Vec<(u32, Vec<u32>)>;

/// The most states one zone's skeleton may hold before it is built.
const SKELETON_STATE_LIMIT: usize = 8_000_000;

/// Fixed nominal byte weights (platform-independent across 32-bit/WASM and 64-bit).
const VEC_HEADER_BYTES: u64 = 24;
const INDEX_BYTES: u64 = 8;
const STATE_ID_BYTES: u64 = 8;
const NH_STATE_BYTES: u64 = 72;
const NH_ARC_BYTES: u64 = 64;
const CLOSURE_NODE_BYTES: u64 = 8;
const CLOSURE_SCRATCH_BYTES: u64 = 24;

/// A rule (or a template slot) in a chain: applied `copies` times at most; `looping` replaces
/// the unrolled copies by a plain loop.
#[derive(Clone, Debug)]
pub struct Position {
    pub copies: u32,
    pub looping: bool,
    pub alts: Vec<Alt>,
}

impl Position {
    pub fn new(max_apps: u32, alts: Vec<Alt>) -> Self {
        Position {
            copies: max_apps.clamp(1, MAX_UNROLL),
            looping: max_apps > MAX_UNROLL,
            alts,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoneKind {
    Ordered,
    Pool,
}

pub struct ZoneBuilt {
    pub layer: NfaLayer,
    /// `(rule, allomorph index)` of every alternative placed in this zone.
    pub placed: BTreeSet<(MRuleId, usize)>,
}

struct SArc {
    from: usize,
    input: Input,
    output: Output,
    to: usize,
    tags: Vec<Tag>,
}

#[derive(Default)]
struct Skel {
    /// Copies already built, by `(exit, spec)`: any source may enter the one chain.
    copies: std::collections::HashMap<(usize, CopySpec), usize>,
    finals: Vec<bool>,
    arcs: Vec<SArc>,
    eps: Vec<(usize, usize)>,
}

impl Skel {
    fn state(&mut self, is_final: bool) -> usize {
        self.finals.push(is_final);
        self.finals.len() - 1
    }

    fn arc(&mut self, from: usize, input: Input, output: Output, to: usize, tags: &[Tag]) {
        self.arcs.push(SArc {
            from,
            input,
            output,
            to,
            tags: tags.to_vec(),
        });
    }

    /// Emits `tokens` from `from` to `to`, the tag on the first arc.
    fn path(&mut self, from: usize, to: usize, tokens: &[u32], tag: Tag) {
        let mut cur = from;
        for (k, &t) in tokens.iter().enumerate() {
            let last = k + 1 == tokens.len();
            let next = if last { to } else { self.state(false) };
            let tags: &[Tag] = if k == 0 { &[tag] } else { &[] };
            self.arc(cur, Input::Eps, Output::Tok(t), next, tags);
            cur = next;
        }
    }

    /// Writes `pieces` (never empty) from `from` to `to`; `tag` is on a first epsilon arc.
    fn block(
        &mut self,
        from: usize,
        to: usize,
        pieces: &[Piece],
        tag: Tag,
        units: &[u32],
        boundaries: &[u32],
    ) {
        let mut cur = self.state(false);
        self.arc(from, Input::Eps, Output::Eps, cur, &[tag]);
        for (i, p) in pieces.iter().enumerate() {
            let next = if i + 1 == pieces.len() {
                to
            } else {
                self.state(false)
            };
            match p {
                Piece::Tok(t) => self.path_untagged(cur, next, t),
                Piece::Free(bound) => self.free_copy(cur, next, *bound, units, boundaries),
                Piece::Constrained(spec) => {
                    self.constrained_copy(cur, next, spec, units, boundaries)
                }
            }
            cur = next;
        }
    }

    /// A free copy from `from` to `to` (see [`Piece::Free`]): `min` to `max` units, boundaries anywhere.
    fn free_copy(
        &mut self,
        from: usize,
        to: usize,
        bound: FreeBound,
        units: &[u32],
        boundaries: &[u32],
    ) {
        // A bound beyond the cap widens to unbounded; a minimum beyond it is lowered (a superset).
        let max = bound.max.filter(|&b| b <= MAX_FREE_BOUND);
        let min = bound.min.min(max.unwrap_or(MAX_FREE_BOUND));
        let spec = match max {
            Some(m) => CopySpec::Bounded(
                (0..m)
                    .map(|step| CopyStep {
                        required: step < min,
                        tokens: None,
                    })
                    .collect(),
            ),
            None => CopySpec::Unbounded { min, tokens: None },
        };
        self.constrained_copy(from, to, &spec, units, boundaries);
    }

    /// A copy from `from` to `to` constrained by `spec` (boundaries may appear anywhere).
    fn constrained_copy(
        &mut self,
        from: usize,
        to: usize,
        spec: &CopySpec,
        units: &[u32],
        boundaries: &[u32],
    ) {
        let key = (to, spec.clone());
        if let Some(&g0) = self.copies.get(&key) {
            self.eps.push((from, g0));
            return;
        }
        let g0 = self.state(false);
        self.copies.insert(key, g0);
        self.eps.push((from, g0));
        let mut cur = g0;
        match spec {
            CopySpec::Bounded(steps) => {
                for step in steps {
                    for &t in boundaries {
                        self.arc(cur, Input::Eps, Output::Tok(t), cur, &[]);
                    }
                    let next = self.state(false);
                    if !step.required {
                        self.eps.push((cur, next));
                    }
                    let emit = step.tokens.as_deref().unwrap_or(units);
                    for &t in emit {
                        if !boundaries.contains(&t) {
                            self.arc(cur, Input::Eps, Output::Tok(t), next, &[]);
                        }
                    }
                    cur = next;
                }
                for &t in boundaries {
                    self.arc(cur, Input::Eps, Output::Tok(t), cur, &[]);
                }
                self.eps.push((cur, to));
            }
            CopySpec::Unbounded { min, tokens } => {
                let min = (*min).min(MAX_FREE_BOUND);
                let emit = tokens.as_deref().unwrap_or(units);
                for step in 0..=min {
                    for &t in boundaries {
                        self.arc(cur, Input::Eps, Output::Tok(t), cur, &[]);
                    }
                    if step == min {
                        for &t in emit {
                            if !boundaries.contains(&t) {
                                self.arc(cur, Input::Eps, Output::Tok(t), cur, &[]);
                            }
                        }
                        self.eps.push((cur, to));
                    } else {
                        let next = self.state(false);
                        for &t in emit {
                            if !boundaries.contains(&t) {
                                self.arc(cur, Input::Eps, Output::Tok(t), next, &[]);
                            }
                        }
                        cur = next;
                    }
                }
            }
        }
    }

    /// Emits `tokens` from `from` to `to`, no tag.
    fn path_untagged(&mut self, from: usize, to: usize, tokens: &[u32]) {
        let mut cur = from;
        for (k, &t) in tokens.iter().enumerate() {
            let next = if k + 1 == tokens.len() {
                to
            } else {
                self.state(false)
            };
            self.arc(cur, Input::Eps, Output::Tok(t), next, &[]);
            cur = next;
        }
    }

    /// Epsilon closure of `s`, charging retained `out` and transient `seen`/`stack` plus traversed edges.
    fn closure(
        &self,
        s: usize,
        eps_from: &[Vec<usize>],
        meter: &mut BuildMeter,
        what: &str,
    ) -> Result<Vec<usize>, BuildRefused> {
        if eps_from[s].is_empty() {
            meter.charge_bytes(CLOSURE_NODE_BYTES, what)?;
            return Ok(vec![s]);
        }
        let node_total = CLOSURE_NODE_BYTES + CLOSURE_SCRATCH_BYTES;
        meter.charge_bytes(node_total, what)?;
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![s];
        seen.insert(s);
        let mut out = Vec::new();
        while let Some(x) = stack.pop() {
            out.push(x);
            for &b in &eps_from[x] {
                meter.charge_steps(1, what)?;
                if !seen.contains(&b) {
                    meter.charge_bytes(node_total, what)?;
                    seen.insert(b);
                    stack.push(b);
                }
            }
        }
        Ok(out)
    }

    /// Emits `tokens` from `from` to `to`, tagging the first arc and duplicating boundary tokens with same-tagged `Eps/Eps` skip edges.
    fn path_opt_skip(
        &mut self,
        from: usize,
        to: usize,
        tokens: &[u32],
        tag: Option<Tag>,
        boundaries: &[u32],
    ) {
        let mut cur = from;
        for (k, &t) in tokens.iter().enumerate() {
            let last = k + 1 == tokens.len();
            let next = if last { to } else { self.state(false) };
            let tag_buf = [tag.unwrap_or(Tag(0))];
            let tags: &[Tag] = if k == 0 && tag.is_some() {
                &tag_buf
            } else {
                &[]
            };
            self.arc(cur, Input::Eps, Output::Tok(t), next, tags);
            if boundaries.contains(&t) {
                self.arc(cur, Input::Eps, Output::Eps, next, tags);
            }
            cur = next;
        }
    }

    /// Writes `pieces` (never empty) from `from` to `to`, duplicating boundary tokens with `Eps/Eps` skip edges.
    fn block_opt_skip(
        &mut self,
        from: usize,
        to: usize,
        pieces: &[Piece],
        tag: Option<Tag>,
        units: &[u32],
        boundaries: &[u32],
    ) {
        let mut cur = self.state(false);
        let tag_buf = [tag.unwrap_or(Tag(0))];
        let tags: &[Tag] = if tag.is_some() { &tag_buf } else { &[] };
        self.arc(from, Input::Eps, Output::Eps, cur, tags);
        for (i, p) in pieces.iter().enumerate() {
            let next = if i + 1 == pieces.len() {
                to
            } else {
                self.state(false)
            };
            match p {
                Piece::Tok(t) => self.path_opt_skip(cur, next, t, None, boundaries),
                Piece::Free(bound) => self.free_copy(cur, next, *bound, units, boundaries),
                Piece::Constrained(spec) => {
                    self.constrained_copy(cur, next, spec, units, boundaries)
                }
            }
            cur = next;
        }
    }

    /// A lexicon trie copy ending at `exit` (entries end in a `nonhead` arc); its root.
    fn trie(&mut self, lexicon: &NhLexicon, exit: usize) -> usize {
        self.trie_opt_skip(lexicon, exit, &[])
    }

    /// A lexicon trie copy with optional parallel `Eps/Eps` skip edges on boundary tokens.
    fn trie_opt_skip(&mut self, lexicon: &NhLexicon, exit: usize, boundaries: &[u32]) -> usize {
        let root = self.state(false);
        let mut children: std::collections::HashMap<(usize, u32), usize> = Default::default();
        let mut ends = std::collections::HashSet::new();
        for (entry, tokens) in lexicon {
            let mut at = root;
            for &t in tokens {
                at = match children.get(&(at, t)) {
                    Some(&n) => n,
                    None => {
                        let n = self.state(false);
                        self.arc(at, Input::Eps, Output::Tok(t), n, &[]);
                        if boundaries.contains(&t) {
                            self.arc(at, Input::Eps, Output::Eps, n, &[]);
                        }
                        children.insert((at, t), n);
                        n
                    }
                };
            }
            if ends.insert((at, *entry)) {
                self.arc(at, Input::Eps, Output::Eps, exit, &[Tag::nonhead(*entry)]);
            }
        }
        root
    }
}

/// Trie copies already placed in a zone, by `(after, to, candidate set, affixed set)`; the root of each.
type TrieCache = std::collections::HashMap<(Vec<u32>, usize, usize, usize), usize>;

fn affixed_extra_states(aff: Option<&AffixedNh>) -> usize {
    let Some(aff) = aff else {
        return 0;
    };
    let edge_len =
        |edges: &[(MRuleId, Vec<u32>)]| -> usize { edges.iter().map(|(_, t)| t.len()).sum() };
    let redup_len = |redups: &[(MRuleId, Vec<Piece>)]| -> usize {
        redups
            .iter()
            .flat_map(|(_, ps)| ps)
            .map(|p| match p {
                Piece::Tok(t) => t.len().saturating_add(1),
                Piece::Free(b) => usize::try_from(
                    b.max
                        .filter(|&m| m <= MAX_FREE_BOUND)
                        .unwrap_or(MAX_FREE_BOUND),
                )
                .unwrap_or(MAX_FREE_BOUND as usize)
                .saturating_add(2),
                Piece::Constrained(CopySpec::Bounded(steps)) => steps.len().saturating_add(2),
                Piece::Constrained(CopySpec::Unbounded { min, .. }) => {
                    usize::try_from((*min).min(MAX_FREE_BOUND))
                        .unwrap_or(MAX_FREE_BOUND as usize)
                        .saturating_add(2)
                }
            })
            .sum::<usize>()
            .saturating_add(redups.len())
    };
    let pre =
        if !aff.pre_edges.is_empty() || !aff.pre_redups.is_empty() {
            3usize.saturating_add(2usize.saturating_mul(
                edge_len(&aff.pre_edges).saturating_add(redup_len(&aff.pre_redups)),
            ))
        } else {
            0
        };
    let suf =
        if !aff.suf_edges.is_empty() || !aff.suf_redups.is_empty() {
            3usize.saturating_add(2usize.saturating_mul(
                edge_len(&aff.suf_edges).saturating_add(redup_len(&aff.suf_redups)),
            ))
        } else {
            0
        };
    pre.saturating_add(suf)
}

fn emit_affix_step(
    sk: &mut Skel,
    from: usize,
    to: usize,
    edges: &[(MRuleId, Vec<u32>)],
    redups: &[(MRuleId, Vec<Piece>)],
    units: &[u32],
    boundaries: &[u32],
) {
    #[cfg(test)]
    let drop_tag = affixed_fault(AffixedFault::DropAffixTag);
    #[cfg(not(test))]
    let drop_tag = false;
    for (id, tokens) in edges {
        let tag = (!drop_tag).then_some(Tag::rule(id.0));
        sk.path_opt_skip(from, to, tokens, tag, boundaries);
    }
    for (id, pieces) in redups {
        let tag = (!drop_tag).then_some(Tag::rule(id.0));
        sk.block_opt_skip(from, to, pieces, tag, units, boundaries);
    }
}

fn emit_null_loops(sk: &mut Skel, exit: usize, null_rules: &[MRuleId]) {
    #[cfg(test)]
    let drop_tag = affixed_fault(AffixedFault::DropAffixTag);
    #[cfg(not(test))]
    let drop_tag = false;
    for id in null_rules {
        let tag_buf = [Tag::rule(id.0)];
        let tags: &[Tag] = if drop_tag { &[] } else { &tag_buf };
        sk.arc(exit, Input::Eps, Output::Eps, exit, tags);
    }
}

fn build_affixed_nh_block(
    sk: &mut Skel,
    lexicon: &NhLexicon,
    aff: &AffixedNh,
    after_entry: usize,
    boundaries: &[u32],
) -> usize {
    let has_pre = !aff.pre_edges.is_empty() || !aff.pre_redups.is_empty();
    let has_suf = !aff.suf_edges.is_empty() || !aff.suf_redups.is_empty();
    #[cfg(test)]
    let depth = if affixed_fault(AffixedFault::DepthOne) {
        1usize
    } else {
        2usize
    };
    #[cfg(not(test))]
    let depth = 2usize;
    #[cfg(test)]
    let sum_cap = affixed_fault(AffixedFault::SumCapTwo);
    #[cfg(not(test))]
    let sum_cap = false;

    if sum_cap && has_pre && has_suf {
        // Faulty `p + s <= depth` construction: separate trie copy per prefix count `p`.
        let entry = sk.state(false);
        for p_count in 0..=depth {
            let s_budget = depth - p_count;
            let mut p_cur = entry;
            for _ in 0..p_count {
                let p_next = sk.state(false);
                emit_affix_step(
                    sk,
                    p_cur,
                    p_next,
                    &aff.pre_edges,
                    &aff.pre_redups,
                    &aff.units,
                    boundaries,
                );
                p_cur = p_next;
            }
            let exit = sk.state(false);
            let trie_root = sk.trie_opt_skip(lexicon, exit, boundaries);
            emit_null_loops(sk, exit, &aff.null_rules);
            sk.eps.push((p_cur, trie_root));
            let s_states: Vec<usize> = (0..=s_budget).map(|_| sk.state(false)).collect();
            sk.eps.push((exit, s_states[0]));
            for w in s_states.windows(2) {
                emit_affix_step(
                    sk,
                    w[0],
                    w[1],
                    &aff.suf_edges,
                    &aff.suf_redups,
                    &aff.units,
                    boundaries,
                );
            }
            for &s in &s_states {
                sk.eps.push((s, after_entry));
            }
        }
        return entry;
    }

    let exit = sk.state(false);
    let trie_root = sk.trie_opt_skip(lexicon, exit, boundaries);
    emit_null_loops(sk, exit, &aff.null_rules);

    if has_suf {
        let s_states: Vec<usize> = (0..=depth).map(|_| sk.state(false)).collect();
        sk.eps.push((exit, s_states[0]));
        for w in s_states.windows(2) {
            emit_affix_step(
                sk,
                w[0],
                w[1],
                &aff.suf_edges,
                &aff.suf_redups,
                &aff.units,
                boundaries,
            );
        }
        for &s in &s_states {
            sk.eps.push((s, after_entry));
        }
    } else {
        sk.eps.push((exit, after_entry));
    }

    if has_pre {
        let p_states: Vec<usize> = (0..=depth).map(|_| sk.state(false)).collect();
        for w in p_states.windows(2) {
            emit_affix_step(
                sk,
                w[0],
                w[1],
                &aff.pre_edges,
                &aff.pre_redups,
                &aff.units,
                boundaries,
            );
        }
        for &p in &p_states {
            sk.eps.push((p, trie_root));
        }
        p_states[0]
    } else {
        trie_root
    }
}

/// A non-head block from `from` to `to`: tagged entering arc, `before`, optional `P_{<=2}`, trie, optional `S_{<=2}`, `after`.
#[allow(clippy::too_many_arguments)]
fn nh_block(
    sk: &mut Skel,
    from: usize,
    to: usize,
    nh: &NhBlock,
    tag: Tag,
    boundaries: &[u32],
    cache: &mut TrieCache,
    meter: &mut BuildMeter,
) -> Result<(), BuildRefused> {
    let lexicon: &NhLexicon = &nh.lexicon;
    let trie_states: usize = lexicon.iter().map(|(_, t)| t.len()).sum::<usize>() + 2;
    let extra = affixed_extra_states(nh.affixed.as_deref())
        .saturating_add(nh.before.len())
        .saturating_add(nh.after.len());
    if sk
        .finals
        .len()
        .saturating_add(trie_states.saturating_add(extra))
        > SKELETON_STATE_LIMIT
    {
        return Err(BuildRefused {
            dim: BuildStop::SkeletonStates,
            what: "compounding non-head trie copies".to_string(),
        });
    }
    #[cfg(test)]
    let affixed_key = if affixed_fault(AffixedFault::TrieCacheAlias) {
        0
    } else {
        nh.affixed
            .as_ref()
            .map_or(0, |a| std::sync::Arc::as_ptr(a) as usize)
    };
    #[cfg(not(test))]
    let affixed_key = nh
        .affixed
        .as_ref()
        .map_or(0, |a| std::sync::Arc::as_ptr(a) as usize);
    let key = (
        nh.after.clone(),
        to,
        std::sync::Arc::as_ptr(&nh.lexicon) as usize,
        affixed_key,
    );
    let root = match cache.get(&key) {
        Some(&r) => {
            if !nh.before.is_empty() {
                meter.charge_bytes(
                    (nh.before.len() as u64).saturating_mul(NH_STATE_BYTES),
                    "compounding non-head trie copies",
                )?;
            }
            r
        }
        None => {
            // Charge skeleton states plus per-entry non-head tag arcs and `ends` set entries before copying.
            let est_states = trie_states.saturating_add(extra) as u64;
            let est_nh_arcs = lexicon.len() as u64;
            let nh_bytes = est_states
                .saturating_mul(NH_STATE_BYTES)
                .saturating_add(est_nh_arcs.saturating_mul(NH_ARC_BYTES));
            meter.charge_bytes(nh_bytes, "compounding non-head trie copies")?;
            let r = match &nh.affixed {
                Some(aff) => {
                    let after_entry = if nh.after.is_empty() {
                        to
                    } else {
                        let a0 = sk.state(false);
                        sk.path_untagged(a0, to, &nh.after);
                        a0
                    };
                    build_affixed_nh_block(sk, lexicon, aff, after_entry, boundaries)
                }
                None => {
                    let exit = sk.state(false);
                    if nh.after.is_empty() {
                        sk.eps.push((exit, to));
                    } else {
                        sk.path_untagged(exit, to, &nh.after);
                    }
                    sk.trie(lexicon, exit)
                }
            };
            cache.insert(key, r);
            r
        }
    };
    if nh.before.is_empty() {
        sk.arc(from, Input::Eps, Output::Eps, root, &[tag]);
    } else {
        let m = sk.state(false);
        sk.arc(from, Input::Eps, Output::Eps, m, &[tag]);
        sk.path_untagged(m, root, &nh.before);
    }
    Ok(())
}

fn is_null(a: &Alt) -> bool {
    a.nonhead.is_none() && a.redup.is_none() && a.pre.is_empty() && a.suf.is_empty()
}

pub fn build_zone(
    name: &str,
    universe: u32,
    boundaries: &[u32],
    kind: ZoneKind,
    positions: &[Position],
    meter: &mut BuildMeter,
) -> Result<ZoneBuilt, BuildRefused> {
    let mut b = NfaBuilder::new(name, universe, meter);
    let all = b.add_set(TokenSet::full(universe))?;
    let bset = if boundaries.is_empty() {
        None
    } else {
        Some(b.add_set(TokenSet::from_tokens(universe, boundaries))?)
    };
    let mut sk = Skel::default();
    let mut placed = BTreeSet::new();
    let mut cache = TrieCache::new();
    let start = sk.state(false);
    let ident = sk.state(true);
    sk.arc(ident, Input::Class(all), Output::Same, ident, &[]);
    if let Some(bs) = bset {
        sk.arc(ident, Input::Class(bs), Output::Eps, ident, &[]);
    }
    for p in positions {
        for a in &p.alts {
            placed.insert((a.rule, a.allomorph));
        }
    }
    match kind {
        ZoneKind::Pool => {
            let suffix = sk.state(true);
            sk.eps.push((start, ident));
            sk.eps.push((ident, suffix));
            for p in positions {
                for a in &p.alts {
                    let tag = Tag::rule(a.rule.0);
                    if is_null(a) {
                        sk.arc(start, Input::Eps, Output::Eps, start, &[tag]);
                    }
                    if !a.pre.is_empty() {
                        sk.path(start, start, &a.pre, tag);
                    }
                    if !a.suf.is_empty() {
                        sk.path(suffix, suffix, &a.suf, tag);
                    }
                    if let Some((r, units)) = &a.redup {
                        if !r.pre.is_empty() {
                            sk.block(start, start, &r.pre, tag, units, boundaries);
                        }
                        if !r.suf.is_empty() {
                            sk.block(suffix, suffix, &r.suf, tag, units, boundaries);
                        }
                    }
                    if let Some(nh) = &a.nonhead {
                        let side = if nh.prefix { start } else { suffix };
                        nh_block(
                            &mut sk,
                            side,
                            side,
                            nh,
                            tag,
                            boundaries,
                            &mut cache,
                            b.meter_mut(),
                        )?;
                    }
                }
            }
        }
        ZoneKind::Ordered => {
            let mut cur = start;
            for p in positions.iter().rev() {
                let reps = if p.looping { 1 } else { p.copies };
                for _ in 0..reps {
                    let next = sk.state(false);
                    sk.eps.push((cur, next));
                    for a in &p.alts {
                        let tag = Tag::rule(a.rule.0);
                        if is_null(a) {
                            sk.arc(cur, Input::Eps, Output::Eps, cur, &[tag]);
                        } else if !a.pre.is_empty() {
                            let to = if p.looping { cur } else { next };
                            sk.path(cur, to, &a.pre, tag);
                        }
                        if let Some((rd, units)) =
                            a.redup.as_ref().filter(|(d, _)| !d.pre.is_empty())
                        {
                            let to = if p.looping { cur } else { next };
                            sk.block(cur, to, &rd.pre, tag, units, boundaries);
                        }
                        if let Some(nh) = a.nonhead.as_ref().filter(|n| n.prefix) {
                            let to = if p.looping { cur } else { next };
                            nh_block(
                                &mut sk,
                                cur,
                                to,
                                nh,
                                tag,
                                boundaries,
                                &mut cache,
                                b.meter_mut(),
                            )?;
                        }
                    }
                    cur = next;
                }
            }
            sk.eps.push((cur, ident));
            let mut r = sk.state(true);
            sk.eps.push((ident, r));
            for p in positions {
                let reps = if p.looping { 1 } else { p.copies };
                for _ in 0..reps {
                    let next = sk.state(true);
                    sk.eps.push((r, next));
                    for a in &p.alts {
                        if !a.suf.is_empty() {
                            let to = if p.looping { r } else { next };
                            sk.path(r, to, &a.suf, Tag::rule(a.rule.0));
                        }
                        if let Some((rd, units)) =
                            a.redup.as_ref().filter(|(d, _)| !d.suf.is_empty())
                        {
                            let to = if p.looping { r } else { next };
                            let tag = Tag::rule(a.rule.0);
                            sk.block(r, to, &rd.suf, tag, units, boundaries);
                        }
                        if let Some(nh) = a.nonhead.as_ref().filter(|n| !n.prefix) {
                            let to = if p.looping { r } else { next };
                            let tag = Tag::rule(a.rule.0);
                            nh_block(
                                &mut sk,
                                r,
                                to,
                                nh,
                                tag,
                                boundaries,
                                &mut cache,
                                b.meter_mut(),
                            )?;
                        }
                    }
                    r = next;
                }
            }
        }
    }
    emit(sk, start, &mut b)?;
    Ok(ZoneBuilt {
        layer: b.finish(),
        placed,
    })
}

/// Epsilon-removes the skeleton by copying closure arcs (no subset construction).
fn emit(sk: Skel, start: usize, b: &mut NfaBuilder) -> Result<(), BuildRefused> {
    let n = sk.finals.len() as u64;
    let meter = b.meter_mut();
    // Charge by_from, eps_from, closures, and ids before allocating them.
    meter.charge_bytes(
        n.saturating_mul(VEC_HEADER_BYTES)
            .saturating_add((sk.arcs.len() as u64).saturating_mul(INDEX_BYTES)),
        "zone emit by_from",
    )?;
    let mut by_from: Vec<Vec<usize>> = vec![Vec::new(); sk.finals.len()];
    for (i, a) in sk.arcs.iter().enumerate() {
        by_from[a.from].push(i);
    }
    meter.charge_bytes(
        n.saturating_mul(VEC_HEADER_BYTES)
            .saturating_add((sk.eps.len() as u64).saturating_mul(INDEX_BYTES)),
        "zone emit eps_from",
    )?;
    let mut eps_from: Vec<Vec<usize>> = vec![Vec::new(); sk.finals.len()];
    for &(a, c) in &sk.eps {
        eps_from[a].push(c);
    }
    meter.charge_bytes(n.saturating_mul(VEC_HEADER_BYTES), "zone emit closures")?;
    let mut closures: Vec<Vec<usize>> = Vec::with_capacity(sk.finals.len());
    for s in 0..sk.finals.len() {
        closures.push(sk.closure(s, &eps_from, meter, "zone emit closures")?);
    }
    meter.charge_bytes(n.saturating_mul(STATE_ID_BYTES), "zone emit ids")?;
    let mut ids: Vec<Option<u32>> = vec![None; sk.finals.len()];
    let mut queue = Vec::new();
    let intern = |s: usize,
                  ids: &mut Vec<Option<u32>>,
                  b: &mut NfaBuilder,
                  queue: &mut Vec<usize>|
     -> Result<u32, BuildRefused> {
        if let Some(id) = ids[s] {
            return Ok(id);
        }
        let fin = closures[s].iter().any(|&c| sk.finals[c]);
        let id = b.add_state(fin)?;
        ids[s] = Some(id);
        queue.push(s);
        Ok(id)
    };
    let start_id = intern(start, &mut ids, b, &mut queue)?;
    b.set_start(start_id);
    while let Some(s) = queue.pop() {
        let from = ids[s].expect("queued states have ids");
        for &c in &closures[s] {
            for &ai in &by_from[c] {
                let a = &sk.arcs[ai];
                let to = intern(a.to, &mut ids, b, &mut queue)?;
                b.add_arc(from, a.input, a.output, to, &a.tags, 0, 0)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod meter_tests;
