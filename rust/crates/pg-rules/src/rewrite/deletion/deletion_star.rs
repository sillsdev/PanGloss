//! How many star nodes a one-segment deletion needs at one place, and whether undoing it feeds itself (`docs/divergences/141-deletion-star.md`).
use crate::bridge::pattern_var_occurrences;
use crate::morph::lanes::{cd_lanes, ctx_lanes};
use crate::rewrite::gating::star_deletion;
use crate::rewrite::mut_shape::{explicit_full_of, full_mask, node_full_lanes};
use pg_grammar_model::chardef::CharDefTable;
use pg_grammar_model::model::{
    AffixAllomorphDef, Grammar, MRuleId, MorphRuleDef, NaturalClassKind, OutputAction, PartRef,
    Pattern, PatternNode, PhonRuleDef, RewriteRuleDef, RewriteSubruleDef, TableId,
};
use pg_shape::NodeKind;

/// "No upper bound": a claim by an unbounded quantifier. It is capped by the input's length when the star is placed.
const UNBOUNDED: usize = usize::MAX;

/// What one deletion subrule needs of its star, computed once per grammar. Phonological rules and the lexicon consume a star any number of times; a morphological rule repeats it only where its pattern reads it twice in a row (`star_repeats`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct StarBound {
    /// A restored copy can be part of the rule's own environment, so undoing the rule can create a new site that a second pass finds (`aitiki` read from `atki` when `i` deletes before a consonant and `i`).
    pub(crate) feeds_itself: bool,
    /// A deletion of two or more segments: with `run`, undone as one star over the group's segments (`group_star_node`); without `run`, a provably non-self-feeding single-copy deletion (`multi_once`) undone as one plain optional copy of the sequence per place.
    pub(crate) group: bool,
    /// One application can delete adjacent copies (`run_capable`), so the restored node repeats; otherwise a place holds at most one copy and the node is a plain optional one.
    pub(crate) run: bool,
    /// The spellings (bits over the rule's table) a segment can enter the rule's stratum with and still be its target when it runs (`StarFacts::preimage_ids`); a restored copy carries them as its pinned spelling set, so only such a segment of an affix or root takes it. `None`: no restriction.
    pub(crate) ids: Option<u64>,
}

/// An environment with at least one node.
fn nonempty(p: &Option<Pattern>) -> Option<&Pattern> {
    p.as_ref().filter(|p| !p.nodes.is_empty())
}

/// One morphological rule's claim on a place: the segments an allomorph inserts (or an input part it modifies) that could become the target.
struct Claim {
    inserted: Vec<(Vec<u64>, u32)>,
    modified: usize,
}

/// Grammar-wide facts the bound reads: every morphological rule's claims and whether one modifies input segments.
pub(crate) struct StarFacts {
    claims: Vec<Claim>,
    /// Some morphological rule rewrites an input segment (`ModifyFromInput`) or inserts a natural class, so a segment can enter phonology with a value no spelling says.
    modifies: bool,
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
        let mut claims = Vec::new();
        for (idx, mr) in g.mrules.iter().enumerate() {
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
        }
        let modifies = g.mrules.iter().any(|mr| {
            let any = |rhs: &[OutputAction]| {
                rhs.iter().any(|a| {
                    matches!(
                        a,
                        OutputAction::Modify(..) | OutputAction::InsertContext(..)
                    )
                })
            };
            match mr {
                MorphRuleDef::AffixProcess(def) => def.allomorphs.iter().any(|a| any(&a.rhs)),
                MorphRuleDef::Realizational(def) => def.allomorphs.iter().any(|a| any(&a.rhs)),
                MorphRuleDef::Compounding(def) => def.subrules.iter().any(|sr| any(&sr.rhs)),
            }
        });
        StarFacts { claims, modifies }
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
        FEED_TARGET_IDS.with(|t| *t.borrow_mut() = pattern_ids(g, table, &rule.lhs.nodes[0]));
        let feeds = feeds_itself(g, table, sr, &lanes);
        FEED_TARGET_IDS.with(|t| *t.borrow_mut() = None);
        StarBound {
            feeds_itself: feeds,
            group: false,
            run: run_capable(g, table, rule, sr) && !self.bled_run(g, table, rule),
            ids: self.preimage_ids(g, table, rule),
        }
    }

    /// The spellings a segment can carry into the stratum of deletion `rule` and still match its target when it runs: the target's feature box, grown backwards through every rewrite before it in the stratum by the segments that rewrite can turn into a box already held, environments ignored. An affix or root segment that takes a copy the deletion restored entered that stratum and was deleted there, so its spelling is one of these. `None` on a featureless grammar, a table over 64 spellings, a grammar that rewrites stem segments morphologically, or a rule node the closure does not read.
    fn preimage_ids(
        &self,
        g: &Grammar,
        table: &CharDefTable,
        rule: &RewriteRuleDef,
    ) -> Option<u64> {
        if self.modifies
            || g.phon_features.is_empty()
            || rule.lhs.nodes.len() != 1
            || table.len() > 64
        {
            return None;
        }
        let id = g
            .prules
            .iter()
            .position(|p| matches!(p, PhonRuleDef::Rewrite(r) if std::ptr::eq(r, rule)))?;
        let feats = g.phon_features.len();
        let target = node_full_lanes(g, table, &rule.lhs.nodes[0]);
        let mut ids = 0u64;
        let mut held = false;
        for st in &g.strata {
            let Some(i) = st.prules.iter().position(|p| p.0 as usize == id) else {
                continue;
            };
            held = true;
            if !std::ptr::eq(&g.char_tables[st.table.0 as usize], table) {
                return None;
            }
            let mut boxes = vec![target[..feats].to_vec()];
            for p in st.prules[..i].iter().rev() {
                if let PhonRuleDef::Rewrite(r) = &g.prules[p.0 as usize] {
                    preimages(g, table, r, &mut boxes)?;
                }
            }
            for (cd_id, cd) in table.iter() {
                if cd.kind() != pg_grammar_model::chardef::CharDefKind::Segment {
                    continue;
                }
                let l = cd.feature_lanes();
                if boxes.iter().any(|b| {
                    b.iter()
                        .enumerate()
                        .all(|(f, x)| l.get(f).is_none_or(|y| x & y != 0))
                }) {
                    ids |= 1u64 << cd_id.0;
                }
            }
        }
        held.then_some(ids)
    }

    /// Whether the rule just before deletion `rule` in every stratum that holds it leaves no two adjacent targets the deletion could take in one run, so a place holds at most one copy. The bleeder rewrites, unconditionally and in one step, every target that has a target beside it agreeing on the bleeder's variables into a segment that is no target; the deletion's run needs exactly such a pair (`bleeds`).
    fn bled_run(&self, g: &Grammar, table: &CharDefTable, rule: &RewriteRuleDef) -> bool {
        if rule.subrules.len() != 1 || rule.lhs.nodes.len() != 1 {
            return false;
        }
        let Some(id) = g
            .prules
            .iter()
            .position(|p| matches!(p, PhonRuleDef::Rewrite(r) if std::ptr::eq(r, rule)))
        else {
            return false;
        };
        let mut held = false;
        for st in &g.strata {
            let Some(i) = st.prules.iter().position(|p| p.0 as usize == id) else {
                continue;
            };
            held = true;
            let Some(prev) = i.checked_sub(1).map(|j| st.prules[j]) else {
                return false;
            };
            let PhonRuleDef::Rewrite(b) = &g.prules[prev.0 as usize] else {
                return false;
            };
            if !std::ptr::eq(&g.char_tables[st.table.0 as usize], table)
                || !self.bleeds(g, table, b, rule, &rule.subrules[0])
            {
                return false;
            }
        }
        held
    }

    /// Whether rewrite `b`, run just before deletion `d`, leaves no pair of adjacent segments that both match `d`'s target and agree on every feature `b` makes its target and environment agree on.
    fn bleeds(
        &self,
        g: &Grammar,
        table: &CharDefTable,
        b: &RewriteRuleDef,
        d: &RewriteRuleDef,
        dsr: &RewriteSubruleDef,
    ) -> bool {
        let t = &d.lhs.nodes[0];
        if !matches!(t, PatternNode::Context(_) | PatternNode::CharDef(_)) {
            return false;
        }
        if b.subrules.len() != 1 || b.lhs.nodes.len() != 1 {
            return false;
        }
        let bs = &b.subrules[0];
        if bs.required_pos.is_some()
            || !bs.required_mpr.is_empty()
            || !bs.excluded_mpr.is_empty()
            || bs.rhs.nodes.len() != 1
        {
            return false;
        }
        let env = match (nonempty(&bs.left_env), nonempty(&bs.right_env)) {
            (Some(e), None) | (None, Some(e)) if e.nodes.len() == 1 => &e.nodes[0],
            _ => return false,
        };
        let (PatternNode::Context(bl), PatternNode::Context(be)) = (&b.lhs.nodes[0], env) else {
            return false;
        };
        let exact = |sc: &pg_grammar_model::model::SimpleContext| match &g.natural_classes
            [sc.nat_class.0 as usize]
            .kind
        {
            NaturalClassKind::Feature(pairs) => pairs
                .iter()
                .all(|(f, _)| sc.vars.iter().all(|v| v.feature != *f)),
            NaturalClassKind::Segments(_) | NaturalClassKind::SharedFeatures { .. } => false,
        };
        if !exact(bl) || !exact(be) {
            return false;
        }
        let tl = node_full_lanes(g, table, t);
        let within = |n: &PatternNode| {
            node_full_lanes(g, table, n)
                .iter()
                .zip(&tl)
                .all(|(c, t)| t & !c == 0)
        };
        // Every target is a target of `b` and can stand as its environment.
        if !within(&b.lhs.nodes[0]) || !within(env) {
            return false;
        }
        // `b`'s output is never a target.
        if !node_full_lanes(g, table, &bs.rhs.nodes[0])
            .iter()
            .zip(&tl)
            .any(|(o, t)| o & t == 0)
        {
            return false;
        }
        // `b`'s environment agrees with its target only on features, by the same variable, both `plus`.
        let mut agree_b = Vec::new();
        for v in &be.vars {
            if !v.plus
                || !bl
                    .vars
                    .iter()
                    .any(|l| l.var == v.var && l.feature == v.feature && l.plus)
            {
                return false;
            }
            agree_b.push(v.feature);
        }
        // Two copies `d` deletes in one run agree on a feature when its target and the environment node next to it share a `plus` variable on it.
        let PatternNode::Context(dt) = t else {
            return agree_b.is_empty();
        };
        let next = |p: &Option<Pattern>, last: bool| -> Vec<pg_grammar_model::model::AlphaVar> {
            let Some(p) = nonempty(p) else {
                return Vec::new();
            };
            let n = if last {
                p.nodes.last()
            } else {
                p.nodes.first()
            };
            match n {
                Some(PatternNode::Context(c)) => c.vars.clone(),
                _ => Vec::new(),
            }
        };
        let mut env_vars = next(&dsr.left_env, true);
        env_vars.extend(next(&dsr.right_env, false));
        let agree_d = |f: pg_grammar_model::featsys::FlatIndex| {
            dt.vars.iter().any(|tv| {
                tv.plus
                    && tv.feature == f
                    && env_vars
                        .iter()
                        .any(|ev| ev.plus && ev.var == tv.var && ev.feature == f)
            })
        };
        if !agree_b.iter().all(|f| agree_d(*f)) {
            return false;
        }
        // Agreement is equality only where every segment that can be a target has one value: no target-matching char def or inserted class leaves an agreed feature open.
        let meets = |l: &[u64]| l.iter().zip(&tl).all(|(a, b)| a & b != 0);
        let one = |l: &[u64], f: usize| l.get(f).is_some_and(|x| x.count_ones() == 1);
        for f in &agree_b {
            let f = f.0 as usize;
            if table
                .iter()
                .filter(|(_, cd)| cd.kind() == pg_grammar_model::chardef::CharDefKind::Segment)
                .any(|(_, cd)| meets(&cd.matching_lanes()) && !one(cd.feature_lanes(), f))
            {
                return false;
            }
            if self.claims.iter().any(|c| {
                c.inserted
                    .iter()
                    .any(|(l, cd)| *cd == pg_shape::NO_CHAR_DEF && meets(l) && !one(l, f))
            }) {
                return false;
            }
        }
        true
    }
}

/// Grows `boxes` (feature lanes only) by every segment rewrite `r` can turn into a segment of one of them, to a fixpoint, so a rule that applies more than once is covered. A feature the output sets is any value matching the input; one it copies by a variable the input node binds the same way keeps its value; one it copies from elsewhere is any value. `None` when `r` holds a node the closure does not read or the boxes pass a cap.
pub(in crate::rewrite) fn preimages(
    g: &Grammar,
    table: &CharDefTable,
    r: &RewriteRuleDef,
    boxes: &mut Vec<Vec<u64>>,
) -> Option<()> {
    const MAX_BOXES: usize = 256;
    let feats = g.phon_features.len();
    // `Some(None)`: a boundary, which no segment becomes.
    let lanes = |n: &PatternNode| -> Option<Option<Vec<u64>>> {
        match n {
            PatternNode::CharDef(cd)
                if table.get(*cd).kind() != pg_grammar_model::chardef::CharDefKind::Segment =>
            {
                Some(None)
            }
            PatternNode::CharDef(_) | PatternNode::Context(_) => {
                Some(Some(node_full_lanes(g, table, n)[..feats].to_vec()))
            }
            _ => None,
        }
    };
    let vars = |n: &PatternNode| -> Vec<pg_grammar_model::model::AlphaVar> {
        match n {
            PatternNode::Context(sc) => sc.vars.clone(),
            _ => Vec::new(),
        }
    };
    let lhs = r.lhs.nodes.iter().map(lanes).collect::<Option<Vec<_>>>()?;
    let mut outs = Vec::new();
    for sr in &r.subrules {
        if sr.rhs.nodes.is_empty() || lhs.is_empty() {
            continue;
        }
        for (j, o) in sr.rhs.nodes.iter().enumerate() {
            let Some(ol) = lanes(o)? else {
                continue;
            };
            let full = match o {
                PatternNode::CharDef(cd) => explicit_full_of(table, cd.0),
                _ => Vec::new(),
            };
            // A `plus` variable the output copies from an environment or other input node takes that node's value, so it lies in the lanes of every such node's class (`None`: not bound that way, any value).
            let copied: Vec<(pg_grammar_model::model::AlphaVar, Option<u64>)> = vars(o)
                .into_iter()
                .map(|v| {
                    let src = v.plus.then(|| bound_lanes(g, table, r, sr, &v)).flatten();
                    (v, src)
                })
                .collect();
            let paired: Vec<usize> = if lhs.len() == sr.rhs.nodes.len() {
                vec![j]
            } else {
                (0..lhs.len()).collect()
            };
            for i in paired {
                if let Some(l) = &lhs[i] {
                    outs.push((
                        l.clone(),
                        vars(&r.lhs.nodes[i]),
                        ol.clone(),
                        copied.clone(),
                        full.clone(),
                    ));
                }
            }
        }
    }
    let mut start = 0;
    while start < boxes.len() {
        let end = boxes.len();
        for b in start..end {
            let bx = boxes[b].clone();
            for (l, lvars, ol, ovars, full) in &outs {
                let mut p = Vec::with_capacity(feats);
                for f in 0..feats {
                    let v = match ovars.iter().find(|(v, _)| v.feature.0 as usize == f) {
                        Some((v, _)) if lvars.contains(v) => l[f] & bx[f],
                        Some((_, Some(src))) if src & bx[f] == 0 => 0,
                        Some(_) => l[f],
                        None if ol[f] != full_mask(g, f) || full.contains(&(f as u32)) => {
                            if ol[f] & bx[f] != 0 {
                                l[f]
                            } else {
                                0
                            }
                        }
                        None => l[f] & bx[f],
                    };
                    if v == 0 {
                        break;
                    }
                    p.push(v);
                }
                if p.len() == feats
                    && !boxes
                        .iter()
                        .any(|q| q.iter().zip(&p).all(|(q, p)| p & !q == 0))
                {
                    boxes.push(p);
                    if boxes.len() > MAX_BOXES {
                        return None;
                    }
                }
            }
        }
        start = end;
    }
    Some(())
}

/// The values feature `v.feature` can take where `plus` variable `v` is bound in subrule `sr` of rule `r`: the intersection of the class lanes of every environment or input node that binds it with `plus` polarity. `None` when no node binds it, or one binds it with `minus` polarity, so the copied value is unconstrained.
fn bound_lanes(
    g: &Grammar,
    table: &CharDefTable,
    r: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    v: &pg_grammar_model::model::AlphaVar,
) -> Option<u64> {
    fn walk(
        g: &Grammar,
        table: &CharDefTable,
        nodes: &[PatternNode],
        v: &pg_grammar_model::model::AlphaVar,
        acc: &mut Option<u64>,
        open: &mut bool,
    ) {
        for n in nodes {
            match n {
                PatternNode::Context(sc) => {
                    for w in sc
                        .vars
                        .iter()
                        .filter(|w| w.var == v.var && w.feature == v.feature)
                    {
                        if !w.plus {
                            *open = true;
                        }
                        let f = node_full_lanes(g, table, n)[w.feature.0 as usize];
                        *acc = Some(acc.map_or(f, |a| a & f));
                    }
                }
                // A binding inside a quantifier may be skipped (min 0) or read more than once, so it does not fix the value.
                PatternNode::Quantifier { children, .. } => {
                    let mut inner = None;
                    walk(g, table, children, v, &mut inner, open);
                    if inner.is_some() {
                        *open = true;
                    }
                }
                _ => {}
            }
        }
    }
    let mut acc = None;
    let mut open = false;
    for p in [&sr.left_env, &sr.right_env].into_iter().flatten() {
        walk(g, table, &p.nodes, v, &mut acc, &mut open);
    }
    walk(g, table, &r.lhs.nodes, v, &mut acc, &mut open);
    if open {
        None
    } else {
        acc
    }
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
    // The identity lane too, so a featureless phoneme set does not make every rule feed itself.
    fn any(
        g: &Grammar,
        table: &CharDefTable,
        nodes: &[PatternNode],
        target: &[u64],
        target_ids: &Option<Vec<u32>>,
    ) -> bool {
        nodes.iter().any(|n| match n {
            PatternNode::Context(_) | PatternNode::CharDef(_) => {
                node_full_lanes(g, table, n)
                    .iter()
                    .zip(target)
                    .all(|(a, b)| a & b != 0)
                    && ids_meet(target_ids, &pattern_ids(g, table, n))
            }
            PatternNode::Quantifier { children, .. } => any(g, table, children, target, target_ids),
            PatternNode::Segments { .. } => true,
            PatternNode::Anchor(_) => false,
        })
    }
    [&sr.left_env, &sr.right_env]
        .into_iter()
        .flatten()
        .any(|p| {
            any(
                g,
                table,
                &p.nodes,
                target,
                &FEED_TARGET_IDS.with(|t| t.borrow().clone()),
            )
        })
}

thread_local! {
    /// The identities of the target being asked about by `feeds_itself` (set by `bound`).
    static FEED_TARGET_IDS: std::cell::RefCell<Option<Vec<u32>>> = const { std::cell::RefCell::new(None) };
}

/// The spellings a pattern node admits (`None`: any, as far as identity goes).
fn pattern_ids(g: &Grammar, table: &CharDefTable, n: &PatternNode) -> Option<Vec<u32>> {
    match n {
        PatternNode::CharDef(cd) => Some(
            if table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment {
                vec![cd.0]
            } else {
                Vec::new()
            },
        ),
        PatternNode::Context(sc) => match &g.natural_classes[sc.nat_class.0 as usize].kind {
            NaturalClassKind::Segments(segs) => Some(segs.iter().map(|c| c.0).collect()),
            NaturalClassKind::Feature(_) | NaturalClassKind::SharedFeatures { .. } => None,
        },
        _ => None,
    }
}

fn ids_meet(a: &Option<Vec<u32>>, b: &Option<Vec<u32>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.iter().any(|x| b.contains(x)),
        _ => true,
    }
}

/// Whether a segment equal to `target` could satisfy the environment node `env` (a node that is not a plain class or segment always can).
pub(in crate::rewrite) fn env_meets_target(
    g: &Grammar,
    table: &CharDefTable,
    env: &PatternNode,
    target: Option<&PatternNode>,
) -> bool {
    let Some(t) = target else { return true };
    match env {
        PatternNode::Context(_) | PatternNode::CharDef(_) => {
            node_full_lanes(g, table, env)
                .iter()
                .zip(node_full_lanes(g, table, t))
                .all(|(a, b)| a & b != 0)
                && ids_meet(&pattern_ids(g, table, env), &pattern_ids(g, table, t))
        }
        _ => true,
    }
}

/// Whether every segment equal to `target` satisfies the environment node `env` (a plain class or segment whose lanes and spellings contain the target's), so a restored copy of the target is certainly the neighbour `env` asks for. Any other node is not certain.
pub(in crate::rewrite) fn env_holds_target(
    g: &Grammar,
    table: &CharDefTable,
    env: &PatternNode,
    target: &PatternNode,
) -> bool {
    matches!(env, PatternNode::Context(_) | PatternNode::CharDef(_))
        && node_full_lanes(g, table, env)
            .iter()
            .zip(node_full_lanes(g, table, target))
            .all(|(e, t)| t & !e == 0)
        && match (pattern_ids(g, table, env), pattern_ids(g, table, target)) {
            (None, _) => true,
            (Some(e), Some(t)) => t.iter().all(|x| e.contains(x)),
            (Some(_), None) => false,
        }
}

/// Whether one application of deletion subrule `sr` can delete two adjacent copies of its target (a run), so undoing it needs any number of copies at a place. Boundaries in the environment are transparent; anything unusual is taken as run-capable.
pub(crate) fn run_capable(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
) -> bool {
    let seg = |n: &&PatternNode| match n {
        PatternNode::CharDef(cd) => {
            table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
        }
        _ => true,
    };
    let meets =
        |env: &PatternNode, target: Option<&PatternNode>| env_meets_target(g, table, env, target);
    // A copy of the target can stand next to the target on this side: the environment's segments nearest the target, past boundaries, meet the target's segments pairwise (an empty side always can).
    let side_ok = |env: Option<&Pattern>, from_end: bool| -> bool {
        let Some(p) = env else { return true };
        let segs: Vec<&PatternNode> = if from_end {
            p.nodes.iter().rev().filter(seg).collect()
        } else {
            p.nodes.iter().filter(seg).collect()
        };
        let group: Vec<&PatternNode> = if from_end {
            rule.lhs.nodes.iter().rev().collect()
        } else {
            rule.lhs.nodes.iter().collect()
        };
        for (e, t) in segs.iter().zip(&group) {
            if !matches!(e, PatternNode::Context(_) | PatternNode::CharDef(_)) {
                return true;
            }
            if !meets(e, Some(t)) {
                return false;
            }
        }
        true
    };
    let right_ok = side_ok(sr.right_env.as_ref(), false);
    let left_ok = side_ok(sr.left_env.as_ref(), true);
    let simultaneous = matches!(
        rule.mode,
        pg_grammar_model::model::RewriteMode::Simultaneous
    );
    match (simultaneous, rule.dir) {
        (true, _) => right_ok && left_ok,
        (false, pg_grammar_model::model::Dir::LeftToRight) => right_ok,
        (false, pg_grammar_model::model::Dir::RightToLeft) => left_ok,
    }
}

/// The star a deletion subrule re-inserts, or `None` when the pruning does not apply to it. `facts` is `None` only when the grammar has no one-segment deletion.
pub(in crate::rewrite) fn star_bound(
    facts: Option<&StarFacts>,
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
    prune: bool,
) -> Option<StarBound> {
    if prune && sr.rhs.nodes.is_empty() && rule.lhs.nodes.len() > 1 {
        if group_star(g, table, rule, sr) {
            return Some(StarBound {
                feeds_itself: true,
                group: true,
                run: true,
                ids: None,
            });
        }
        return multi_once(g, table, rule, sr).then_some(StarBound {
            feeds_itself: false,
            group: true,
            run: false,
            ids: None,
        });
    }
    if !star_deletion(rule, sr, prune) {
        return None;
    }
    Some(facts?.bound(g, table, rule, sr))
}

/// Whether a deletion of two or more segments is provably non-self-feeding and can delete at most one copy per place in one rule application (e.g. `AB -> ∅ / _ + C` with `C` disjoint from `A` and `B` in `Simultaneous` or `Iterative LtR`), so `DelReapps` need not repeat it.
fn multi_once(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
) -> bool {
    let is_plain_seg = |n: &PatternNode| match n {
        PatternNode::Context(_) => true,
        PatternNode::CharDef(cd) => {
            table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
        }
        _ => false,
    };
    if !rule.lhs.nodes.iter().all(is_plain_seg)
        || !pattern_var_occurrences(&rule.lhs).iter().all(Vec::is_empty)
        || !rule.subrules.iter().all(|s| s.rhs.nodes.is_empty())
    {
        return false;
    }
    // On featured grammars synthesis treats absent/underspecified feature lanes as permissive, so check both direct lane overlap and whether any table segment matches `n` (`flat_unifiable`) and `t` (`synthesis_constraint_matches`).
    let featured = !g.phon_features.is_empty();
    let meets_target = |n: &PatternNode, t: &PatternNode| {
        if featured {
            let env_lanes = node_full_lanes(g, table, n);
            let target_lanes = node_full_lanes(g, table, t);
            env_lanes.iter().zip(&target_lanes).all(|(a, b)| a & b != 0)
                || table.iter().any(|(_, def)| {
                    def.kind() == pg_grammar_model::chardef::CharDefKind::Segment && {
                        let seg = pg_fst::Segment::new(def.matching_lanes());
                        pg_featstruct::flat_unifiable(&seg.lanes, &env_lanes)
                            && crate::rewrite::agreement::synthesis_constraint_matches(
                                g,
                                &seg,
                                &target_lanes,
                            )
                    }
                })
        } else {
            env_meets_target(g, table, n, Some(t))
        }
    };
    // Returns whether this side blocks adjacent/overlapping matches (anchor or disjoint segment).
    let side_blocks = |env: &Option<Pattern>| -> Option<bool> {
        let Some(p) = env.as_ref() else {
            return Some(false);
        };
        if !pattern_var_occurrences(p).iter().all(Vec::is_empty) {
            return None;
        }
        let mut has_blocker = false;
        for n in &p.nodes {
            match n {
                // Reachable when an anchor sits on the non-application side (e.g. `# _ c` in LtR).
                PatternNode::Anchor(_) => has_blocker = true,
                PatternNode::CharDef(cd)
                    if table.get(*cd).kind() != pg_grammar_model::chardef::CharDefKind::Segment => {
                }
                PatternNode::Context(_) | PatternNode::CharDef(_) => {
                    if rule.lhs.nodes.iter().any(|t| meets_target(n, t)) {
                        return None;
                    }
                    has_blocker = true;
                }
                _ => return None,
            }
        }
        Some(has_blocker)
    };
    let simultaneous = matches!(
        rule.mode,
        pg_grammar_model::model::RewriteMode::Simultaneous
    );
    let cannot_run = |lb: bool, rb: bool| match (simultaneous, rule.dir) {
        (true, _) => lb || rb,
        (false, pg_grammar_model::model::Dir::LeftToRight) => rb,
        (false, pg_grammar_model::model::Dir::RightToLeft) => lb,
    };
    // Every subrule must be disjoint and blocked so no sibling can feed a second copy here.
    rule.subrules.iter().all(|s| {
        matches!(
            (side_blocks(&s.left_env), side_blocks(&s.right_env)),
            (Some(lb), Some(rb)) if cannot_run(lb, rb)
        )
    }) && !run_capable(g, table, rule, sr)
}

/// Whether a featured grammar's table has any segment with an underspecified (`full_mask`) feature lane.
pub(super) fn table_has_underspecified_segment(g: &Grammar, table: &CharDefTable) -> bool {
    !g.phon_features.is_empty()
        && table.iter().any(|(_, def)| {
            def.kind() == pg_grammar_model::chardef::CharDefKind::Segment
                && (0..g.phon_features.len()).any(|f| def.feature_lanes()[f] == full_mask(g, f))
        })
}

/// Whether a deletion of two or more segments is undone as a group star: it can delete a run of copies of its target in one application, its target names plain segments or classes, and it binds no variables.
fn group_star(
    g: &Grammar,
    table: &CharDefTable,
    rule: &RewriteRuleDef,
    sr: &RewriteSubruleDef,
) -> bool {
    rule.lhs.nodes.iter().all(|n| match n {
        PatternNode::Context(_) => true,
        PatternNode::CharDef(cd) => {
            table.get(*cd).kind() == pg_grammar_model::chardef::CharDefKind::Segment
        }
        _ => false,
    }) && pattern_var_occurrences(&rule.lhs).iter().all(Vec::is_empty)
        && run_capable(g, table, rule, sr)
}

/// One optional, iterative node that admits every segment of the group `nodes`, so it holds any number of copies of the group in any order (a superset of the group repeated; the re-generation check keeps only what the grammar generates).
pub(in crate::rewrite) fn group_star_node(
    table: &CharDefTable,
    nodes: &[crate::rewrite::mut_shape::MutNode],
) -> crate::rewrite::mut_shape::MutNode {
    let mut star = nodes[0].clone();
    let mut ids = Some(pg_shape::CdBits::empty());
    for n in nodes {
        for (a, b) in star.lanes.iter_mut().zip(&n.lanes) {
            *a |= *b;
        }
        let members: Option<Vec<u32>> = if n.char_def != pg_shape::NO_CHAR_DEF {
            Some(vec![n.char_def])
        } else if let pg_shape::CdSet::Members(m) = &n.cd_set {
            Some(
                (0..table.len() as u32)
                    .filter(|&id| m.contains(id))
                    .collect(),
            )
        } else {
            None
        };
        match members {
            Some(v) => {
                if let Some(bits) = ids.as_mut() {
                    for id in v {
                        bits.insert(id);
                    }
                }
            }
            None => ids = None,
        }
    }
    let same = nodes.iter().all(|n| n.char_def == nodes[0].char_def);
    if !same {
        star.char_def = pg_shape::NO_CHAR_DEF;
        star.cd_set = ids.map_or(pg_shape::CdSet::Unrestricted, pg_shape::CdSet::Members);
    }
    star.explicit_full.clear();
    star.generated_full.clear();
    star.unresolved_variables.clear();
    star.optional = true;
    star.iterative = true;
    star
}
