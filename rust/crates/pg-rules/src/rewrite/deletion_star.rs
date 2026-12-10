//! How many star nodes a one-segment deletion needs at one place, and whether undoing it feeds itself (`docs/divergences/141-deletion-star.md`).
use super::analysis_narrowing::same_star;
use super::gating::star_deletion;
use super::mut_shape::{full_mask, new_seg_node, node_full_lanes, MutShape};
use crate::bridge::pattern_var_occurrences;
use crate::morph::lanes::{cd_lanes, ctx_lanes};
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, OutputAction, PRuleId, PartRef, Pattern,
    PatternNode, PhonRuleDef, RewriteRuleDef, RewriteSubruleDef, TableId,
};
use pg_shape::{NodeKind, Shape};

/// "No upper bound": a claim by an unbounded quantifier. It is capped by the input's length when the star is placed.
const UNBOUNDED: usize = usize::MAX;

/// What one deletion subrule needs of its star, computed once per grammar. Phonological rules and the lexicon consume a star any number of times but a morphological rule matches a star node once, so a place holds one star node for each stem that can meet there, and each morphological rule un-applied on a word brings the copies it can take (`StarFacts::top_up`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct StarBound {
    /// Star nodes per place when the deletion is undone: one for each stem that can meet there.
    pub(crate) copies: usize,
    /// A restored copy can be part of the rule's own environment, so undoing the rule can create a new site that a second pass finds (`aitiki` read from `atki` when `i` deletes before a consonant and `i`).
    pub(crate) feeds_itself: bool,
}

/// One morphological rule's claim on a place: the segments an allomorph inserts (or an input part it modifies) that could become the target.
struct Claim {
    inserted: Vec<(Vec<u64>, u32)>,
    modified: usize,
}

/// Grammar-wide facts the bound reads: every morphological rule's claims, the lanes some phonological rule rewrites, and the stems a word may hold.
pub(crate) struct StarFacts {
    claims: Vec<Claim>,
    /// The claim of each morphological rule, by rule index.
    by_rule: Vec<Option<usize>>,
    /// For each feature, the values some phonological rule writes into it (every value when the rule copies it by a variable).
    reach: Vec<u64>,
    /// The spellings (char defs) some phonological rule writes.
    written: Vec<u32>,
    stems: usize,
    /// Each root allomorph's segments (lanes, spelling): a stem holds as many copies of the deleted segment as it has in a row.
    roots: Vec<RootSegments>,
}

impl StarFacts {
    /// `None` when the grammar has no one-segment deletion, so nothing reads the facts.
    pub(crate) fn of(g: &Grammar) -> Option<StarFacts> {
        let has_star = g.prules.iter().any(|p| match p {
            PhonRuleDef::Rewrite(r) => r.subrules.iter().any(|sr| star_deletion(r, sr, true)),
            _ => false,
        });
        has_star.then(|| StarFacts::build(g))
    }

    fn build(g: &Grammar) -> StarFacts {
        let width = pg_grammar_model::membership::width(&g.phon_features);
        let mut reach = vec![0u64; width];
        let mut written: Vec<u32> = Vec::new();
        for (pidx, prule) in g.prules.iter().enumerate() {
            let pid = PRuleId(pidx as u32);
            let PhonRuleDef::Rewrite(rule) = prule else {
                continue;
            };
            let table = &g.char_tables[crate::cache::owning_table_for_prule(g, pid)
                .unwrap_or(TableId(0))
                .0 as usize];
            for sr in &rule.subrules {
                for (i, node) in sr.rhs.nodes.iter().enumerate() {
                    spelled_ids(node, &mut written);
                    // A feature the output pins to what the input already required (a cell tag) moves nothing.
                    let input = rule.lhs.nodes.get(i).map(|n| node_full_lanes(g, table, n));
                    for (f, lane) in node_full_lanes(g, table, node).iter().enumerate() {
                        let kept = input.as_ref().is_some_and(|l| l[f] == *lane);
                        if *lane != full_mask(g, f) && !kept {
                            reach[f] |= *lane;
                        }
                    }
                }
                for occurrences in pattern_var_occurrences(&sr.rhs) {
                    for occ in occurrences {
                        if occ.feature < width {
                            reach[occ.feature] = full_mask(g, occ.feature);
                        }
                    }
                }
            }
        }
        let mut claims = Vec::new();
        let mut by_rule = Vec::new();
        let mut compounds = false;
        for (idx, mr) in g.mrules.iter().enumerate() {
            by_rule.push(None);
            let before = claims.len();
            match mr {
                MorphRuleDef::AffixProcess(def) => {
                    let table = crate::cache::owning_table_for_morpheme(g, def.morpheme)
                        .unwrap_or(TableId(0));
                    claims.push(affix_claim(g, table, &def.allomorphs));
                }
                MorphRuleDef::Realizational(def) => {
                    let table = crate::cache::owning_table_for_morpheme(g, def.morpheme)
                        .unwrap_or(TableId(0));
                    claims.push(affix_claim(g, table, &def.allomorphs));
                }
                MorphRuleDef::Compounding(def) => {
                    compounds = true;
                    let table = crate::cache::owning_table_for_mrule(g, MRuleId(idx as u32))
                        .unwrap_or(TableId(0));
                    let mut best = Claim::none();
                    for sr in &def.subrules {
                        let c = claim_of(g, table, &sr.rhs, &|r| match r {
                            PartRef::Head(i) => sr.head_lhs.get(i as usize),
                            PartRef::NonHead(i) => sr.non_head_lhs.get(i as usize),
                            PartRef::Input(_) => None,
                        });
                        best.merge_max(c);
                    }
                    claims.push(best);
                }
            }
            if claims.len() > before {
                by_rule[idx] = Some(claims.len() - 1);
            }
        }
        let mut roots = Vec::new();
        for entry in &g.entries {
            let table =
                crate::cache::owning_table_for_morpheme(g, entry.morpheme).unwrap_or(TableId(0));
            for allo in &entry.allomorphs {
                roots.push((
                    table,
                    allo.shape
                        .shape
                        .interior()
                        .filter(|(_, kind, _, _)| *kind == NodeKind::Segment)
                        .map(|(_, _, cd, _)| (cd_lanes(g, table, cd), cd))
                        .collect(),
                ));
            }
        }
        StarFacts {
            claims,
            roots,
            by_rule,
            reach,
            written,
            stems: if compounds {
                g.max_stem_count.max(1) as usize
            } else {
                1
            },
        }
    }

    /// The star one deletion subrule needs.
    pub(crate) fn bound(
        &self,
        g: &Grammar,
        table: &CharDefTable,
        rule: &RewriteRuleDef,
        sr: &RewriteSubruleDef,
    ) -> StarBound {
        let lanes = node_full_lanes(g, table, &rule.lhs.nodes[0]);
        let spelled = new_seg_node(g, table, &rule.lhs.nodes[0], true).char_def;
        let identity = (spelled != pg_shape::NO_CHAR_DEF).then_some(spelled);
        let run = self
            .roots
            .iter()
            .map(|(root_table, root)| {
                // A spelling is a position in its own table: it says nothing about another table's.
                let same = Some(root_table.0 as usize)
                    == g.char_tables.iter().position(|t| std::ptr::eq(t, table));
                let mut best = 0;
                let mut cur = 0;
                for (l, cd) in root {
                    let cd = if same { *cd } else { pg_shape::NO_CHAR_DEF };
                    cur = if self.could_become(g, l, cd, &lanes, identity) {
                        cur + 1
                    } else {
                        0
                    };
                    best = best.max(cur);
                }
                best
            })
            .max()
            .unwrap_or(0)
            .max(1);
        StarBound {
            copies: self.stems.saturating_mul(run),
            feeds_itself: feeds_itself(g, table, sr, &lanes),
        }
    }

    /// The star nodes one un-application of morphological rule `rule` can take from a place holding a star of `lanes` (spelled `identity`): what it hands over whole, plus the longest run it can add at an edge pair or inside itself. `spelled` caps a claim with no bound.
    fn demand(
        &self,
        g: &Grammar,
        rule: usize,
        lanes: &[u64],
        identity: Option<u32>,
        spelled: usize,
    ) -> usize {
        let Some(claim) = self.by_rule.get(rule).copied().flatten() else {
            return 0;
        };
        let p = self.pieces(g, &self.claims[claim], lanes, identity);
        p.full
            .saturating_add(p.inside.max(p.lead.saturating_add(p.trail)))
            .min(spelled.max(1))
    }

    /// `shape` with every run of star nodes grown by what un-applying `rule` can take from it, or `None` when it holds no star or the rule takes nothing. A morphological rule matches a star node once, so each un-application brings its own copies: a place holds one star per stem plus those of the rules actually peeled off it, never a share for every rule in the grammar.
    pub(crate) fn top_up(
        &self,
        g: &Grammar,
        table: &CharDefTable,
        rule: MRuleId,
        shape: &Shape,
    ) -> Option<Shape> {
        if !(0..shape.len()).any(|n| shape.flags(n).is_iterative()) {
            return None;
        }
        let mut ms = MutShape::for_rewrite(g, table, shape);
        let spelled = ms
            .nodes
            .iter()
            .filter(|n| !n.deleted && n.kind == NodeKind::Segment && !n.optional)
            .count();
        let mut changed = false;
        let mut i = ms.nodes.len();
        while i > 0 {
            i -= 1;
            let star = &ms.nodes[i];
            if !(star.optional && star.iterative && star.kind == NodeKind::Segment && !star.deleted)
            {
                continue;
            }
            // Grow once per run, at its last node.
            if ms
                .nodes
                .get(i + 1)
                .is_some_and(|next| same_star(next, star))
            {
                continue;
            }
            let identity = (star.char_def != pg_shape::NO_CHAR_DEF).then_some(star.char_def);
            let need = self.demand(g, rule.0 as usize, &star.lanes, identity, spelled);
            if need > 0 {
                let copy = star.clone();
                ms.nodes
                    .splice(i + 1..i + 1, std::iter::repeat_n(copy, need));
                changed = true;
            }
        }
        changed.then(|| ms.to_shape())
    }

    /// What one rule can put at a place: segments it hands over whole (`full`: a rule whose every inserted segment can become the target, plus its modified parts), and the runs of such segments at its edges and inside it, which join a neighbour's run only at the place's two sides.
    fn pieces(&self, g: &Grammar, claim: &Claim, lanes: &[u64], identity: Option<u32>) -> Pieces {
        let compat: Vec<bool> = claim
            .inserted
            .iter()
            .map(|(l, cd)| self.could_become(g, l, *cd, lanes, identity))
            .collect();
        let n = compat.iter().filter(|c| **c).count();
        let mut pieces = Pieces::default();
        if !compat.is_empty() && n == compat.len() {
            pieces.full = n;
        } else if n > 0 {
            pieces.lead = compat.iter().take_while(|c| **c).count();
            pieces.trail = compat.iter().rev().take_while(|c| **c).count();
            let mut run = 0;
            for c in &compat {
                run = if *c { run + 1 } else { 0 };
                pieces.inside = pieces.inside.max(run);
            }
        }
        pieces.full = pieces.full.saturating_add(claim.modified);
        pieces
    }

    /// Whether a segment with `lanes` (spelled `cd`) can end up as the target after the grammar's phonological rules.
    fn could_become(
        &self,
        g: &Grammar,
        lanes: &[u64],
        cd: u32,
        target: &[u64],
        identity: Option<u32>,
    ) -> bool {
        let features = lanes
            .iter()
            .zip(target)
            .enumerate()
            .all(|(f, (a, b))| a & b != 0 || self.reach.get(f).is_some_and(|r| r & b != 0));
        // A featured grammar matches by features (a char def's match is feature unifiability, not identity); a featureless one by spelling, which only a rule with a spelled output changes.
        features
            && (!g.phon_features.is_empty()
                || identity.is_none_or(|t| {
                    cd == pg_shape::NO_CHAR_DEF || cd == t || self.written.contains(&t)
                }))
    }
}

/// The char defs a rule output node spells.
fn spelled_ids(node: &PatternNode, out: &mut Vec<u32>) {
    match node {
        PatternNode::CharDef(c) => out.push(c.0),
        PatternNode::Segments { shape, .. } => {
            out.extend(shape.shape.interior().map(|(_, _, cd, _)| cd));
        }
        PatternNode::Quantifier { children, .. } => {
            for child in children {
                spelled_ids(child, out);
            }
        }
        PatternNode::Context(_) | PatternNode::Anchor(_) => {}
    }
}

/// A root allomorph's table and its segments' (lanes, spelling).
type RootSegments = (TableId, Vec<(Vec<u64>, u32)>);

/// One rule's share of a place, see [`StarFacts::pieces`].
#[derive(Default)]
struct Pieces {
    full: usize,
    lead: usize,
    trail: usize,
    inside: usize,
}

impl Claim {
    fn none() -> Claim {
        Claim {
            inserted: Vec::new(),
            modified: 0,
        }
    }

    fn merge_max(&mut self, other: Claim) {
        if other.inserted.len().saturating_add(other.modified)
            > self.inserted.len().saturating_add(self.modified)
        {
            self.inserted = other.inserted;
            self.modified = other.modified;
        }
    }
}

fn affix_claim(g: &Grammar, table: TableId, allomorphs: &[AffixAllomorphDef]) -> Claim {
    let mut best = Claim::none();
    for allo in allomorphs {
        let c = claim_of(g, table, &allo.rhs, &|r| match r {
            PartRef::Input(i) => allo.lhs.get(i as usize),
            _ => None,
        });
        best.merge_max(c);
    }
    best
}

/// The inserted segments and modified input nodes of one output sequence.
fn claim_of<'a>(
    g: &Grammar,
    table: TableId,
    rhs: &[OutputAction],
    part: &dyn Fn(PartRef) -> Option<&'a Pattern>,
) -> Claim {
    let mut claim = Claim::none();
    for action in rhs {
        match action {
            OutputAction::Copy(_) => {}
            OutputAction::Modify(r, _) => {
                claim.modified = claim
                    .modified
                    .saturating_add(part(*r).map_or(UNBOUNDED, |p| nodes_in(&p.nodes)));
            }
            OutputAction::InsertSegments { table: t, shape } => {
                for (_, kind, cd, _) in shape.shape.interior() {
                    if kind == NodeKind::Segment {
                        claim.inserted.push((cd_lanes(g, *t, cd), cd));
                    }
                }
            }
            OutputAction::InsertContext(ctx) => {
                claim
                    .inserted
                    .push((ctx_lanes(g, table, ctx), pg_shape::NO_CHAR_DEF));
            }
        }
    }
    claim
}

/// The most segments a pattern can match; [`UNBOUNDED`] under an unbounded quantifier.
fn nodes_in(nodes: &[PatternNode]) -> usize {
    nodes.iter().fold(0usize, |n, node| {
        n.saturating_add(match node {
            PatternNode::Context(_) | PatternNode::CharDef(_) => 1,
            PatternNode::Segments { shape, .. } => shape
                .shape
                .interior()
                .filter(|(_, kind, _, _)| *kind == NodeKind::Segment)
                .count(),
            PatternNode::Anchor(_) => 0,
            PatternNode::Quantifier { max, children, .. } => match max {
                Some(m) => (*m as usize).saturating_mul(nodes_in(children)),
                None => UNBOUNDED,
            },
        })
    })
}

/// Whether a segment equal to the target could satisfy one of the subrule's environment nodes.
fn feeds_itself(g: &Grammar, table: &CharDefTable, sr: &RewriteSubruleDef, target: &[u64]) -> bool {
    fn any(g: &Grammar, table: &CharDefTable, nodes: &[PatternNode], target: &[u64]) -> bool {
        nodes.iter().any(|n| match n {
            PatternNode::Context(_) | PatternNode::CharDef(_) => node_full_lanes(g, table, n)
                .iter()
                .zip(target)
                .all(|(a, b)| a & b != 0),
            PatternNode::Quantifier { children, .. } => any(g, table, children, target),
            PatternNode::Segments { .. } => true,
            PatternNode::Anchor(_) => false,
        })
    }
    [&sr.left_env, &sr.right_env]
        .into_iter()
        .flatten()
        .any(|p| any(g, table, &p.nodes, target))
}

/// The star a deletion subrule re-inserts, or `None` when it is not a one-segment deletion under the pruning. `facts` is `None` only when the grammar has no such deletion.
pub(super) fn star_bound(
    facts: Option<&StarFacts>,
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    prune: bool,
) -> Option<StarBound> {
    if !star_deletion(rule, sr, prune) {
        return None;
    }
    Some(facts?.bound(g, table, rule, sr))
}

/// `out`, an outcome of un-applying a morphological rule on a topped-up copy of `orig`, with every run of stars cut back to the longest run of the same star in `orig`. A star minus the copies a rule took is still a star, so what the rule did not take is not carried forward: the next rule brings its own copies (`StarFacts::top_up`). `None` when no run was longer.
pub(crate) fn trim_runs(
    g: &Grammar,
    table: &CharDefTable,
    orig: &Shape,
    out: &Shape,
) -> Option<Shape> {
    let reference = MutShape::for_rewrite(g, table, orig);
    let mut ms = MutShape::for_rewrite(g, table, out);
    let mut changed = false;
    let mut i = 0;
    while i < ms.nodes.len() {
        let star = &ms.nodes[i];
        if !(star.optional && star.iterative && star.kind == NodeKind::Segment && !star.deleted) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < ms.nodes.len() && same_star(&ms.nodes[end], &ms.nodes[i]) {
            end += 1;
        }
        let star = &ms.nodes[i];
        let cap = longest_run(&reference.nodes, star);
        if cap > 0 && end - i > cap {
            ms.nodes.drain(i + cap..end);
            changed = true;
            end = i + cap;
        }
        i = end;
    }
    changed.then(|| ms.to_shape())
}

/// The longest run of stars equal to `star` in `nodes`; 0 when there is none.
fn longest_run(nodes: &[super::mut_shape::MutNode], star: &super::mut_shape::MutNode) -> usize {
    let (mut best, mut run) = (0, 0);
    for n in nodes {
        run = if same_star(n, star) { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}
