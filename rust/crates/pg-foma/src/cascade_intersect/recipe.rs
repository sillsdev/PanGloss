//! Recipe T, generalized: one application of one affix allomorph as a one-way transducer (plan 2.4.1).
//!
//! The left-hand side `P_0 .. P_{n-1}` is read left to right with boundaries skippable
//! everywhere. One occurrence of each part in the right-hand side's `Copy` and `Modify` actions is
//! *faithful*, chosen increasing in part and in position with every unbounded part among them: its
//! part is copied token by token (a `Modify` writes the token's image). Every other part is read
//! and discarded (bounded by the choice), and every other occurrence is a free copy: any string of
//! the part's token language, or exactly the tokens already read when the part is bounded and the
//! stored strings stay under [`EXACT_CAP`]. `InsertSegments` and `InsertContext` emit their tokens.
//! Every boundary token read is copied or dropped, independently. Conditions on the allomorph
//! (environments, alpha variables, anchors) are dropped (M2): the machine only ever accepts more.

use std::cell::RefCell;
use std::collections::BTreeSet;

use pg_grammar::chardef::{CharDefId, CharDefKind};
use pg_grammar::model::{
    AffixAllomorphDef, Grammar, NaturalClassKind, OutputAction, PartRef, PatternNode,
    SimpleContext, TableId,
};

use super::refusal::{construct, unbounded, Refusal};
use crate::cascade_parts::CascadeParts;

/// Unrolled repeat bound; a larger authored maximum becomes a loop (a superset).
const MAX_UNROLL: u32 = 8;

/// The most buffer contents (product of the stored parts' string counts) an exact copy multiplies a span by; larger copies are free.
pub const EXACT_CAP: usize = 256;

/// An image table entry for a token the table does not map.
pub const NO_IMAGE: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum In {
    Eps,
    /// Any token of the sorted set.
    Set(Vec<u32>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Out {
    Eps,
    Same,
    Tok(u32),
    /// Write the image of the token read, from [`Machine::images`].
    Image(u32),
}

#[derive(Clone, Debug)]
pub struct RArc {
    pub from: usize,
    pub input: In,
    pub output: Out,
    pub to: usize,
}

/// An epsilon-free machine: arcs may still read nothing (they write a token), but no state-level
/// epsilon move remains, so the closure of the start state is the start state.
#[derive(Clone, Debug)]
pub struct Machine {
    pub start: usize,
    pub finals: Vec<bool>,
    pub arcs: Vec<RArc>,
    /// `images[k][t]` is the image of token `t` ([`NO_IMAGE`] when `t` has none).
    pub images: Vec<Vec<u32>>,
}

impl Machine {
    /// Whether some accepting path copies every token it reads and writes nothing else: an
    /// application that leaves no non-faithful arc and so no instance (plan S.4 e).
    pub fn wholly_faithful(&self) -> bool {
        let mut seen = vec![false; self.finals.len()];
        let mut stack = vec![self.start];
        seen[self.start] = true;
        while let Some(s) = stack.pop() {
            if self.finals[s] {
                return true;
            }
            for a in self.arcs.iter().filter(|a| a.from == s) {
                if matches!(a.input, In::Set(_)) && a.output == Out::Same && !seen[a.to] {
                    seen[a.to] = true;
                    stack.push(a.to);
                }
            }
        }
        false
    }
}

/// What the recipe needs from the grammar: the tokens a node stands for, and the boundaries.
pub struct RecipeCtx<'g> {
    pub g: &'g Grammar,
    pub boundaries: Vec<u32>,
    /// The joint closure of the phonology, whose rows include the ones beyond the table.
    pub closure: Option<&'g CascadeParts>,
    /// Member sets read from the closure that hold a row beyond the table.
    pub private_member_sets: std::cell::Cell<usize>,
    /// Closure rows an image or `InsertContext` writes that HC may spell as nothing although the row has a spelling.
    pub epsilon_rows: RefCell<BTreeSet<u32>>,
}

/// Whether two feature rows can describe one segment; a zero lane stands for any value.
fn compatible(left: &[u64], right: &[u64]) -> bool {
    left.iter()
        .zip(right)
        .all(|(a, b)| *a == 0 || *b == 0 || a & b != 0)
}

impl<'g> RecipeCtx<'g> {
    pub fn new(g: &'g Grammar, closure: Option<&'g CascadeParts>) -> Result<Self, Refusal> {
        let boundaries = g.char_tables[0]
            .iter()
            .filter(|(_, cd)| cd.kind() == CharDefKind::Boundary)
            .map(|(id, _)| id.0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(RecipeCtx {
            g,
            boundaries,
            closure,
            private_member_sets: std::cell::Cell::new(0),
            epsilon_rows: RefCell::new(BTreeSet::new()),
        })
    }

    /// Whether HC spells a node with the lanes of closure row `row` made by `context`: some segment of the class's char-def set unifies with it.
    fn hc_spells(&self, context: &SimpleContext, lanes: &[u64]) -> bool {
        let table = &self.g.char_tables[0];
        let members = pg_rules::morph::lanes::ctx_cd_members(self.g, TableId(0), context);
        table.iter().any(|(id, cd)| {
            cd.kind() == CharDefKind::Segment
                && members.as_ref().is_none_or(|m| m.contains(&id))
                && compatible(lanes, cd.feature_lanes())
        })
    }

    fn require_closure(&self, what: &str) -> Result<&'g CascadeParts, Refusal> {
        self.closure.ok_or_else(|| {
            Refusal::new(
                construct::CLASS_MODIFY,
                format!("{what} has no joint closure to read its rows from"),
            )
        })
    }

    /// `table[t]`: the closure row `Modify(_, context)` writes for row `t`, [`NO_IMAGE`] for a boundary or a token beyond the closure.
    fn modify_table(&self, context: &SimpleContext) -> Result<Vec<u32>, Refusal> {
        let closure = self.require_closure("a Modify action")?;
        let images = closure.modify_images(self.g, context).map_err(|row| {
            Refusal::new(
                construct::CLASS_MODIFY,
                format!("closure row {} has no Modify image", row.0),
            )
        })?;
        let lanes: std::collections::HashMap<u32, &Vec<u64>> =
            closure.rows().iter().map(|(id, l)| (id.0, l)).collect();
        let len = closure
            .rows()
            .iter()
            .map(|(id, _)| id.0 + 1)
            .max()
            .unwrap_or(0);
        let mut table = vec![NO_IMAGE; len as usize];
        for (row, image) in images {
            table[row.0 as usize] = image.0;
            if let Some(l) = lanes.get(&image.0) {
                if !self.hc_spells(context, l) {
                    self.epsilon_rows.borrow_mut().insert(image.0);
                }
            }
        }
        Ok(table)
    }

    /// The closure row an `InsertContext` of `context` writes.
    fn insert_row(&self, context: &SimpleContext) -> Result<u32, Refusal> {
        let closure = self.require_closure("an InsertContext action")?;
        let row = closure.insert_row(self.g, context).ok_or_else(|| {
            Refusal::new(
                construct::CLASS_MODIFY,
                "the closure has no row for an InsertContext",
            )
        })?;
        if let Some((_, lanes)) = closure.rows().iter().find(|(id, _)| *id == row) {
            if !self.hc_spells(context, lanes) {
                self.epsilon_rows.borrow_mut().insert(row.0);
            }
        }
        Ok(row.0)
    }

    fn is_boundary(&self, id: CharDefId) -> bool {
        self.g.char_tables[0].get(id).kind() == CharDefKind::Boundary
    }

    /// The closure rows (attested segments, private and Modify image rows) or, without phonology, the attested segments a `Context` or `CharDef` node matches; `None` for a boundary node.
    fn members(&self, node: &PatternNode) -> Option<Vec<u32>> {
        let v = self.members_raw(node)?;
        let table_len = self.g.char_tables[0].len();
        if self.closure.is_some() && v.iter().any(|id| *id as usize >= table_len) {
            self.private_member_sets
                .set(self.private_member_sets.get() + 1);
        }
        Some(v)
    }

    fn members_raw(&self, node: &PatternNode) -> Option<Vec<u32>> {
        let table = &self.g.char_tables[0];
        let segments = || {
            table
                .iter()
                .filter(|(_, cd)| cd.kind() == CharDefKind::Segment)
        };
        if let (Some(closure), PatternNode::CharDef(_) | PatternNode::Context(_)) =
            (self.closure, node)
        {
            if !matches!(node, PatternNode::CharDef(id) if self.is_boundary(*id)) {
                let mut v: Vec<u32> = closure
                    .node_members(self.g, node)?
                    .into_iter()
                    .map(|c| c.0)
                    .collect();
                v.sort_unstable();
                v.dedup();
                return Some(v);
            }
        }
        let mut v: Vec<u32> = match node {
            PatternNode::CharDef(id) if self.is_boundary(*id) => return None,
            PatternNode::CharDef(id) if self.g.phon_features.is_empty() => vec![id.0],
            PatternNode::Context(context) if self.g.phon_features.is_empty() => {
                match &self.g.natural_classes[context.nat_class.0 as usize].kind {
                    NaturalClassKind::Segments(members) => members.iter().map(|c| c.0).collect(),
                    NaturalClassKind::Feature(_) | NaturalClassKind::SharedFeatures { .. } => {
                        segments().map(|(id, _)| id.0).collect()
                    }
                }
            }
            PatternNode::CharDef(_) | PatternNode::Context(_) => {
                let mut lanes = pg_rules::rewrite::mut_shape::node_full_lanes(self.g, table, node);
                if let PatternNode::Context(context) = node {
                    for var in &context.vars {
                        lanes[var.feature.0 as usize] = self.g.phon_features.mask(var.feature);
                    }
                }
                segments()
                    .filter(|(_, cd)| compatible(cd.feature_lanes(), &lanes))
                    .map(|(id, _)| id.0)
                    .collect()
            }
            _ => return None,
        };
        v.sort_unstable();
        v.dedup();
        Some(v)
    }

    /// Resolves one pattern node to the non-boundary tokens in `units` a zone free copy may emit.
    pub(crate) fn copy_node_tokens(
        &self,
        node: &PatternNode,
        units: &[u32],
    ) -> super::zone::CopyNodeTokens {
        use super::zone::CopyNodeTokens;
        let table = &self.g.char_tables[0];
        match node {
            PatternNode::Anchor(_) => CopyNodeTokens::Empty,
            PatternNode::CharDef(id) if self.is_boundary(*id) => CopyNodeTokens::Empty,
            PatternNode::CharDef(_) | PatternNode::Context(_) => {
                let Some(mut members) = self.members_raw(node) else {
                    return CopyNodeTokens::Empty;
                };
                if self.closure.is_none() && self.g.phon_features.is_empty() {
                    let spellings: BTreeSet<&str> = members
                        .iter()
                        .filter(|&&id| (id as usize) < table.len())
                        .flat_map(|&id| table.get(CharDefId(id)).representations_nfd())
                        .map(String::as_str)
                        .collect();
                    for (id, cd) in table.iter() {
                        if cd.kind() == CharDefKind::Segment
                            && cd
                                .representations_nfd()
                                .iter()
                                .any(|s| spellings.contains(s.as_str()))
                        {
                            members.push(id.0);
                        }
                    }
                }
                let class_has_boundary = match node {
                    PatternNode::Context(c) => {
                        match &self.g.natural_classes[c.nat_class.0 as usize].kind {
                            NaturalClassKind::Segments(segs) => {
                                segs.iter().any(|id| self.is_boundary(*id))
                            }
                            NaturalClassKind::Feature(_) | NaturalClassKind::SharedFeatures { .. } => {
                                false
                            }
                        }
                    }
                    _ => false,
                };
                let may_be_boundary =
                    class_has_boundary || members.iter().any(|t| self.boundaries.contains(t));
                members.retain(|&t| {
                    !self.boundaries.contains(&t)
                        && ((t as usize) < units.len() && units[t as usize] == t
                            || units.contains(&t))
                });
                members.sort_unstable();
                members.dedup();
                if self.closure.is_some() && members.iter().any(|id| *id as usize >= table.len()) {
                    self.private_member_sets
                        .set(self.private_member_sets.get() + 1);
                }
                CopyNodeTokens::Set {
                    tokens: members,
                    may_be_boundary,
                }
            }
            _ => CopyNodeTokens::Any,
        }
    }
}

#[derive(Clone, Copy)]
enum Mode<'a> {
    Faithful,
    Discard,
    Emit,
    /// Read a class arc and write the machine's image table of this index.
    Image(u32),
    /// Write the image of each token of the set.
    EmitImage(&'a [u32]),
}

#[derive(Default)]
struct Sk {
    finals: Vec<bool>,
    arcs: Vec<RArc>,
    eps: Vec<(usize, usize)>,
    images: Vec<Vec<u32>>,
}

impl Sk {
    fn state(&mut self) -> usize {
        self.finals.push(false);
        self.finals.len() - 1
    }

    fn arc(&mut self, from: usize, input: In, output: Out, to: usize) {
        self.arcs.push(RArc {
            from,
            input,
            output,
            to,
        });
    }

    fn image(&mut self, table: &[u32]) -> u32 {
        if let Some(k) = self.images.iter().position(|t| t == table) {
            return k as u32;
        }
        self.images.push(table.to_vec());
        (self.images.len() - 1) as u32
    }

    /// One arc over `set` in `mode`.
    fn set_arc(&mut self, from: usize, to: usize, set: &[u32], mode: Mode) {
        if set.is_empty() {
            return;
        }
        match mode {
            Mode::Faithful => self.arc(from, In::Set(set.to_vec()), Out::Same, to),
            Mode::Discard => self.arc(from, In::Set(set.to_vec()), Out::Eps, to),
            Mode::Image(k) => self.arc(from, In::Set(set.to_vec()), Out::Image(k), to),
            Mode::Emit => {
                for &t in set {
                    self.arc(from, In::Eps, Out::Tok(t), to);
                }
            }
            Mode::EmitImage(table) => {
                for &t in set {
                    let image = table.get(t as usize).copied().unwrap_or(NO_IMAGE);
                    assert!(image != NO_IMAGE, "token {t} has no Modify image");
                    self.arc(from, In::Eps, Out::Tok(image), to);
                }
            }
        }
    }

    fn nodes(
        &mut self,
        ctx: &RecipeCtx,
        nodes: &[PatternNode],
        mut cur: usize,
        mode: Mode,
        touched: &mut Vec<usize>,
    ) -> usize {
        touched.push(cur);
        for node in nodes {
            cur = self.node(ctx, node, cur, mode, touched);
            touched.push(cur);
        }
        cur
    }

    fn node(
        &mut self,
        ctx: &RecipeCtx,
        node: &PatternNode,
        cur: usize,
        mode: Mode,
        touched: &mut Vec<usize>,
    ) -> usize {
        match node {
            PatternNode::Context(_) | PatternNode::CharDef(_) => match ctx.members(node) {
                Some(set) => {
                    let to = self.state();
                    self.set_arc(cur, to, &set, mode);
                    to
                }
                // A boundary node: boundaries are skippable anyway.
                None => cur,
            },
            PatternNode::Anchor(_) => cur,
            PatternNode::Segments { shape, .. } => {
                let mut at = cur;
                for (_, _, cd, _) in shape.shape.interior() {
                    let n = PatternNode::CharDef(CharDefId(cd));
                    at = self.node(ctx, &n, at, mode, touched);
                    touched.push(at);
                }
                at
            }
            PatternNode::Quantifier { min, max, children } => {
                if children.is_empty() {
                    return cur;
                }
                let single = match children.as_slice() {
                    [n @ (PatternNode::Context(_) | PatternNode::CharDef(_))] => ctx.members(n),
                    _ => None,
                };
                let min = (*min).min(MAX_UNROLL);
                let max = max.filter(|m| *m <= MAX_UNROLL);
                let mut at = cur;
                for _ in 0..min {
                    at = self.nodes(ctx, children, at, mode, touched);
                }
                match max {
                    None => {
                        match &single {
                            Some(set) => self.set_arc(at, at, set, mode),
                            None => {
                                let e = self.nodes(ctx, children, at, mode, touched);
                                self.eps.push((e, at));
                            }
                        }
                        at
                    }
                    Some(m) => {
                        let end = self.state();
                        touched.push(end);
                        for _ in min..m.max(min) {
                            self.eps.push((at, end));
                            at = self.nodes(ctx, children, at, mode, touched);
                        }
                        self.eps.push((at, end));
                        end
                    }
                }
            }
        }
    }

    /// Boundary keep-or-drop (or emission) loops on `states`.
    fn boundary_loops(&mut self, ctx: &RecipeCtx, states: &[usize], mode: Mode) {
        if ctx.boundaries.is_empty() {
            return;
        }
        let mut seen = BTreeSet::new();
        for &s in states {
            if !seen.insert(s) {
                continue;
            }
            match mode {
                Mode::Faithful | Mode::Image(_) => {
                    self.arc(s, In::Set(ctx.boundaries.clone()), Out::Same, s);
                    self.arc(s, In::Set(ctx.boundaries.clone()), Out::Eps, s);
                }
                Mode::Discard => self.arc(s, In::Set(ctx.boundaries.clone()), Out::Eps, s),
                Mode::Emit | Mode::EmitImage(_) => {
                    for &b in &ctx.boundaries {
                        self.arc(s, In::Eps, Out::Tok(b), s);
                    }
                }
            }
        }
    }

    fn part(&mut self, ctx: &RecipeCtx, nodes: &[PatternNode], from: usize, mode: Mode) -> usize {
        let mut touched = Vec::new();
        let end = self.nodes(ctx, nodes, from, mode, &mut touched);
        touched.push(end);
        self.boundary_loops(ctx, &touched, mode);
        end
    }

    /// Reads exactly the non-boundary tokens `w` in `mode`, boundaries skippable throughout.
    fn read_string(&mut self, ctx: &RecipeCtx, w: &[u32], from: usize, mode: Mode) -> usize {
        let mut touched = vec![from];
        let mut cur = from;
        for &t in w {
            let to = self.state();
            self.set_arc(cur, to, &[t], mode);
            cur = to;
            touched.push(cur);
        }
        self.boundary_loops(ctx, &touched, mode);
        cur
    }

    /// Writes exactly `w` (through `image` when given), boundaries free throughout.
    fn write_string(
        &mut self,
        ctx: &RecipeCtx,
        w: &[u32],
        from: usize,
        image: Option<&[u32]>,
    ) -> usize {
        let mode = image.map_or(Mode::Emit, Mode::EmitImage);
        let mut touched = vec![from];
        let mut cur = from;
        for &t in w {
            let to = self.state();
            self.set_arc(cur, to, &[t], mode);
            cur = to;
            touched.push(cur);
        }
        self.boundary_loops(ctx, &touched, mode);
        cur
    }

    fn insert(&mut self, from: usize, tokens: &[u32]) -> usize {
        let mut cur = from;
        for &t in tokens {
            let next = self.state();
            self.arc(cur, In::Eps, Out::Tok(t), next);
            cur = next;
        }
        cur
    }

    fn closure(&self, s: usize) -> Vec<usize> {
        let mut seen = vec![false; self.finals.len()];
        let mut stack = vec![s];
        seen[s] = true;
        let mut out = Vec::new();
        while let Some(x) = stack.pop() {
            out.push(x);
            for &(a, b) in &self.eps {
                if a == x && !seen[b] {
                    seen[b] = true;
                    stack.push(b);
                }
            }
        }
        out
    }

    /// Removes the state-level epsilon moves by copying arcs, and keeps the reachable states.
    fn finish(self, start: usize) -> Machine {
        let n = self.finals.len();
        let closures: Vec<Vec<usize>> = (0..n).map(|s| self.closure(s)).collect();
        let mut by_from: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (i, a) in self.arcs.iter().enumerate() {
            by_from[a.from].push(i);
        }
        let mut id: Vec<Option<usize>> = vec![None; n];
        let mut order = vec![start];
        id[start] = Some(0);
        let mut arcs = Vec::new();
        let mut k = 0;
        while k < order.len() {
            let s = order[k];
            let from = k;
            k += 1;
            for &c in &closures[s] {
                for &ai in &by_from[c] {
                    let a = &self.arcs[ai];
                    let to = match id[a.to] {
                        Some(x) => x,
                        None => {
                            id[a.to] = Some(order.len());
                            order.push(a.to);
                            order.len() - 1
                        }
                    };
                    arcs.push(RArc {
                        from,
                        input: a.input.clone(),
                        output: a.output,
                        to,
                    });
                }
            }
        }
        let finals = order
            .iter()
            .map(|&s| closures[s].iter().any(|&c| self.finals[c]))
            .collect();
        Machine {
            start: 0,
            finals,
            arcs,
            images: self.images,
        }
    }
}

fn insert_tokens(a: &pg_grammar::model::SegmentedText) -> Vec<u32> {
    a.shape.interior().map(|(_, _, cd, _)| cd).collect()
}

/// The `(position, part)` of every `Copy` and `Modify` in right-hand-side order.
fn part_references(a: &AffixAllomorphDef) -> Result<Vec<(usize, usize)>, Refusal> {
    let n = a.lhs.len();
    let mut refs = Vec::new();
    for (p, act) in a.rhs.iter().enumerate() {
        match act {
            OutputAction::Copy(PartRef::Input(k)) | OutputAction::Modify(PartRef::Input(k), _)
                if (*k as usize) < n =>
            {
                refs.push((p, *k as usize))
            }
            OutputAction::Copy(_) | OutputAction::Modify(..) => {
                return Err(Refusal::new(
                    construct::INTERIOR,
                    "a copy of a part the left-hand side does not have",
                ))
            }
            OutputAction::InsertContext(_) | OutputAction::InsertSegments { .. } => {}
        }
    }
    Ok(refs)
}

/// Per part reference in right-hand-side order, whether it is the part's faithful occurrence: increasing in part and position, every unbounded part among them; `Err` when an unbounded part cannot be.
fn faithful_choice(a: &AffixAllomorphDef) -> Result<Vec<bool>, Refusal> {
    let copies = part_references(a)?;
    let ub: Vec<bool> = a.lhs.iter().map(|p| unbounded(&p.nodes)).collect();
    choose_faithful(&ub, &copies)
}

/// [`faithful_choice`] over which parts are unbounded and the part each right-hand-side copy refers to.
fn choose_faithful(ub: &[bool], copies: &[(usize, usize)]) -> Result<Vec<bool>, Refusal> {
    let n = ub.len();
    for (part, &u) in ub.iter().enumerate() {
        if u && !copies.iter().any(|c| c.1 == part) {
            return Err(Refusal::new(
                construct::UNBOUNDED_TRUNCATION,
                format!("part {part} is unbounded and not copied"),
            ));
        }
    }
    // Feasible: the unchosen unbounded parts above `last` still embed in order from `from` on.
    let feasible = |from: usize, last: Option<usize>, done: &[bool]| -> bool {
        let mut pos = from;
        for (r, &u) in ub.iter().enumerate() {
            if !u || done[r] {
                continue;
            }
            if last.is_some_and(|l| r <= l) {
                return false;
            }
            match (pos..copies.len()).find(|&j| copies[j].1 == r) {
                Some(j) => pos = j + 1,
                None => return false,
            }
        }
        true
    };
    let mut done = vec![false; n];
    if !feasible(0, None, &done) {
        return Err(Refusal::new(
            construct::REORDERED_UNBOUNDED,
            "unbounded parts are reordered",
        ));
    }
    let mut chosen = vec![false; copies.len()];
    let mut last: Option<usize> = None;
    for i in 0..copies.len() {
        let part = copies[i].1;
        if done[part] || last.is_some_and(|l| part <= l) {
            continue;
        }
        done[part] = true;
        if feasible(i + 1, Some(part), &done) {
            chosen[i] = true;
            last = Some(part);
        } else {
            done[part] = false;
        }
    }
    Ok(chosen)
}

/// The refusal for an interior allomorph this recipe does not model, if any (needs no grammar
/// context beyond the allomorph).
pub fn recipe_refusal(a: &AffixAllomorphDef) -> Option<Refusal> {
    faithful_choice(a).err()
}

/// What an allomorph's right-hand side writes, with the tables a `Modify` needs.
enum Act {
    Ins(Vec<u32>),
    Copy {
        part: usize,
        image: Option<Vec<u32>>,
    },
}

fn actions(ctx: &RecipeCtx, a: &AffixAllomorphDef) -> Result<Vec<Act>, Refusal> {
    a.rhs
        .iter()
        .map(|act| {
            Ok(match act {
                OutputAction::InsertSegments { shape, .. } => Act::Ins(insert_tokens(shape)),
                OutputAction::InsertContext(c) => Act::Ins(vec![ctx.insert_row(c)?]),
                OutputAction::Copy(PartRef::Input(k)) => Act::Copy {
                    part: *k as usize,
                    image: None,
                },
                OutputAction::Modify(PartRef::Input(k), c) => Act::Copy {
                    part: *k as usize,
                    image: Some(ctx.modify_table(c)?),
                },
                _ => unreachable!("part_references refused it"),
            })
        })
        .collect()
}

/// Every non-boundary token string a pattern matches; `None` when unbounded or above [`EXACT_CAP`].
fn pattern_strings(ctx: &RecipeCtx, nodes: &[PatternNode]) -> Option<BTreeSet<Vec<u32>>> {
    let mut acc: BTreeSet<Vec<u32>> = BTreeSet::from([Vec::new()]);
    for node in nodes {
        acc = concat(&acc, &node_strings(ctx, node)?)?;
    }
    Some(acc)
}

fn concat(left: &BTreeSet<Vec<u32>>, right: &BTreeSet<Vec<u32>>) -> Option<BTreeSet<Vec<u32>>> {
    if left.len().saturating_mul(right.len()) > EXACT_CAP * EXACT_CAP {
        return None;
    }
    let out: BTreeSet<Vec<u32>> = left
        .iter()
        .flat_map(|l| {
            right.iter().map(move |r| {
                let mut s = l.clone();
                s.extend(r);
                s
            })
        })
        .collect();
    (out.len() <= EXACT_CAP).then_some(out)
}

fn node_strings(ctx: &RecipeCtx, node: &PatternNode) -> Option<BTreeSet<Vec<u32>>> {
    match node {
        PatternNode::Context(_) | PatternNode::CharDef(_) => Some(match ctx.members(node) {
            Some(set) => set.into_iter().map(|t| vec![t]).collect(),
            None => BTreeSet::from([Vec::new()]),
        }),
        PatternNode::Anchor(_) => Some(BTreeSet::from([Vec::new()])),
        PatternNode::Segments { shape, .. } => {
            let nodes: Vec<PatternNode> = shape
                .shape
                .interior()
                .map(|(_, _, cd, _)| PatternNode::CharDef(CharDefId(cd)))
                .collect();
            pattern_strings(ctx, &nodes)
        }
        PatternNode::Quantifier { min, max, children } => {
            let max = (*max)?;
            if max > MAX_UNROLL {
                return None;
            }
            let one = pattern_strings(ctx, children)?;
            let mut power: BTreeSet<Vec<u32>> = BTreeSet::from([Vec::new()]);
            let mut out = BTreeSet::new();
            for k in 0..=max {
                if k >= *min {
                    out.extend(power.iter().cloned());
                }
                power = concat(&power, &one)?;
            }
            Some(out)
        }
    }
}

/// One step of an allomorph's machine: read a part, or write an action.
#[derive(Clone, Copy)]
enum Step {
    /// Read part `i`; the faithful occurrence's action position when it is copied.
    Read(usize, Option<usize>),
    Emit(usize),
}

/// The buffered strings of the stored parts of one exact span, by part.
type Buffer<'b> = std::collections::BTreeMap<usize, &'b Vec<u32>>;

/// One allomorph's grammar context and right-hand side while its machine is built.
struct Env<'a, 'g> {
    ctx: &'a RecipeCtx<'g>,
    a: &'a AffixAllomorphDef,
    acts: &'a [Act],
}

impl Env<'_, '_> {
    fn run_step(&self, sk: &mut Sk, step: Step, at: usize, buffer: &Buffer, exact: bool) -> usize {
        let (ctx, a, acts) = (self.ctx, self.a, self.acts);
        match step {
            Step::Read(i, faithful) => {
                let mode = match faithful.map(|q| &acts[q]) {
                    Some(Act::Copy {
                        image: Some(table), ..
                    }) => Mode::Image(sk.image(table)),
                    Some(_) => Mode::Faithful,
                    None => Mode::Discard,
                };
                match buffer.get(&i) {
                    Some(w) => sk.read_string(ctx, w, at, mode),
                    None => sk.part(ctx, &a.lhs[i].nodes, at, mode),
                }
            }
            Step::Emit(p) => match &acts[p] {
                Act::Ins(tokens) => sk.insert(at, tokens),
                Act::Copy { part, image } => match buffer.get(part).filter(|_| exact) {
                    Some(w) => sk.write_string(ctx, w, at, image.as_deref()),
                    None => {
                        let mode = image.as_deref().map_or(Mode::Emit, Mode::EmitImage);
                        sk.part(ctx, &a.lhs[*part].nodes, at, mode)
                    }
                },
            },
        }
    }
}

/// Builds the machine of one allomorph.
pub fn recipe_t(ctx: &RecipeCtx, a: &AffixAllomorphDef) -> Result<Machine, Refusal> {
    let chosen = faithful_choice(a)?;
    let n = a.lhs.len();
    let acts = actions(ctx, a)?;
    // Action position of the faithful occurrence of each part.
    let mut faithful_at: Vec<Option<usize>> = vec![None; n];
    let mut ci = 0;
    for (p, act) in acts.iter().enumerate() {
        if let Act::Copy { part, .. } = act {
            if chosen[ci] {
                faithful_at[*part] = Some(p);
            }
            ci += 1;
        }
    }
    let mut steps: Vec<Step> = Vec::new();
    let mut next = 0;
    for (i, fa) in faithful_at.iter().enumerate() {
        match *fa {
            Some(q) => {
                steps.extend((next..q).map(Step::Emit));
                next = q + 1;
                steps.push(Step::Read(i, Some(q)));
            }
            None => steps.push(Step::Read(i, None)),
        }
    }
    steps.extend((next..acts.len()).map(Step::Emit));

    // Exact copies: a bounded part already read is written again from the stored tokens while the product of the stored parts' string counts stays under the cap.
    let mut occurrences = vec![0usize; n];
    for act in &acts {
        if let Act::Copy { part, .. } = act {
            occurrences[*part] += 1;
        }
    }
    let mut strings: Vec<Option<Vec<Vec<u32>>>> = vec![None; n];
    for (i, count) in occurrences.iter().enumerate() {
        if *count > 1 {
            strings[i] = pattern_strings(ctx, &a.lhs[i].nodes).map(|s| s.into_iter().collect());
        }
    }
    let mut stored: BTreeSet<usize> = BTreeSet::new();
    let mut product = 1usize;
    let mut exact = vec![false; steps.len()];
    let mut read = vec![false; n];
    for (si, step) in steps.iter().enumerate() {
        match *step {
            Step::Read(i, _) => read[i] = true,
            Step::Emit(p) => {
                let Act::Copy { part, .. } = &acts[p] else {
                    continue;
                };
                let Some(strs) = strings[*part].as_ref().filter(|_| read[*part]) else {
                    continue;
                };
                let widened = if stored.contains(part) {
                    product
                } else {
                    product.saturating_mul(strs.len())
                };
                if widened <= EXACT_CAP {
                    stored.insert(*part);
                    product = widened;
                    exact[si] = true;
                }
            }
        }
    }
    let span = if stored.is_empty() {
        None
    } else {
        let first = steps
            .iter()
            .position(|s| matches!(s, Step::Read(i, _) if stored.contains(i)))
            .expect("a stored part is read");
        let last = (0..steps.len())
            .rev()
            .find(|&i| exact[i])
            .expect("an exact copy");
        Some((first, last))
    };

    let env = Env {
        ctx,
        a,
        acts: &acts,
    };
    let mut sk = Sk::default();
    let start = sk.state();
    let mut cur = start;
    let none = Buffer::new();
    let mut si = 0;
    while si < steps.len() {
        match span {
            Some((first, last)) if si == first => {
                let exit = sk.state();
                let order: Vec<usize> = stored.iter().copied().collect();
                let mut pick = vec![0usize; order.len()];
                let empty = order
                    .iter()
                    .any(|&p| strings[p].as_ref().is_some_and(Vec::is_empty));
                if !empty {
                    'tuples: loop {
                        let buffer: Buffer = order
                            .iter()
                            .zip(&pick)
                            .map(|(&part, &k)| {
                                (
                                    part,
                                    &strings[part].as_ref().expect("stored parts have strings")[k],
                                )
                            })
                            .collect();
                        let mut at = cur;
                        for sj in first..=last {
                            at = env.run_step(&mut sk, steps[sj], at, &buffer, exact[sj]);
                        }
                        sk.eps.push((at, exit));
                        let mut d = order.len();
                        loop {
                            if d == 0 {
                                break 'tuples;
                            }
                            d -= 1;
                            pick[d] += 1;
                            let len = strings[order[d]].as_ref().map_or(0, Vec::len);
                            if pick[d] < len {
                                break;
                            }
                            pick[d] = 0;
                        }
                    }
                }
                cur = exit;
                si = last + 1;
            }
            _ => {
                cur = env.run_step(&mut sk, steps[si], cur, &none, false);
                si += 1;
            }
        }
    }
    sk.finals[cur] = true;
    Ok(sk.finish(start))
}

#[cfg(test)]
mod tests {
    use super::choose_faithful;

    /// `copies[i].1` is the part copy `i` refers to.
    fn copies(parts: &[usize]) -> Vec<(usize, usize)> {
        parts.iter().enumerate().map(|(p, &k)| (p, k)).collect()
    }

    #[test]
    fn an_unbounded_part_that_is_copied_before_a_later_one_takes_its_later_occurrence() {
        // `[X*][C] -> 1 i 0 i 1`: part 0 is unbounded, so the faithful occurrences are copy 1 (part 0) then copy 2 (part 1).
        let chosen = choose_faithful(&[true, false], &copies(&[1, 0, 1])).unwrap();
        assert_eq!(chosen, [false, true, true]);
    }

    #[test]
    fn a_bounded_part_takes_its_first_occurrence_when_no_unbounded_part_needs_it() {
        let chosen = choose_faithful(&[false, false], &copies(&[0, 1, 0])).unwrap();
        assert_eq!(chosen, [true, true, false]);
    }
}
