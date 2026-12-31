//! Finds the rewrite rules whose sites can break each other, which undoing a deletion only where it can have been would lose readings of.
//!
//! Each shape is two sites of one rule in some string of the table's sounds, and one site's change makes the other's environment stop matching. How much it takes depends on how analysis undoes the rule:
//!
//! - A simultaneous rule that keeps the number of sounds, or deletes one sound, is undone until nothing changes, so only sites that wait for each other are lost: each target inside the other's environment, and each broken by some site ([`TailOff::SitesBreakEachOther`], or [`TailOff::DeletingSitesBreak`] where one deletes). Every longer ring of waiting sites holds such a pair.
//! - Any other rule that changes the number of sounds is undone in one pass, so one broken environment is enough ([`TailOff::ResizingBreaks`]). In an iterative rule only a later site can break an earlier one.
//! - An insertion is undone one subrule after another. Sites of one subrule are lost if they wait for each other, sites of two if the subrule undone first waits for the second ([`TailOff::ResizingBreaks`]). One iterative subrule is undone in exactly the reverse order, and loses nothing.
//!
//! The answer may name a rule that never does this, and is meant never to miss one; that is argued above and tested, not proved. Part-of-speech and inflection-class restrictions are ignored, and so is the order of subrules except for insertions; boundaries in environments are skipped; anything too large or too unusual to check is named [`TailOff::ShapeNotChecked`].
//!
//! Each site is a small automaton over sounds (what stands left, the target, what stands right), and the two are run together over one string, so repeats of any length are followed exactly.

use super::deletion_tail::TailOff;
use crate::cache::owning_table_for_prule;
use crate::rewrite::mut_shape::{node_full_lanes, node_pins, segment_class_members};
use pg_grammar_model::chardef::{CharDefKind, CharDefTable};
use pg_grammar_model::model::{
    AnchorSide, Dir, Grammar, MorphRuleDef, OutputAction, PRuleId, Pattern, PatternNode,
    PhonRuleDef, RewriteMode, RewriteRuleDef, SimpleContext, TableId, VarId,
};
use pg_shape::{NodeKind, NO_CHAR_DEF};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::cmp::Ordering;

/// The most sounds a table and the sounds its rules make may come to.
const MAX_SOUNDS: usize = 1024;
/// The most states one site may take.
const MAX_STATES: usize = 1 << 10;
/// The most ways one rule's variables may be bound.
const MAX_BINDINGS: usize = 1 << 12;
/// The most copies a bounded repeat is written out as.
const MAX_COPIES: u32 = 32;
/// The most automaton arcs one rule's search may look at.
const MAX_WORK: usize = 1 << 25;

/// A limit was reached, so the rule cannot be cleared.
struct Unchecked;

/// A set of sounds, by index.
#[derive(Clone, PartialEq, Eq)]
struct Set(Vec<u64>);

impl Set {
    fn empty(n: usize) -> Set {
        Set(vec![0; n.div_ceil(64)])
    }

    fn all(n: usize) -> Set {
        let mut set = Set::empty(n);
        (0..n).for_each(|i| set.insert(i));
        set
    }

    fn insert(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    fn contains(&self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }

    fn within(&self, other: &Set) -> bool {
        self.0.iter().zip(&other.0).all(|(a, b)| a & !b == 0)
    }

    fn meet(&self, other: &Set) -> impl Iterator<Item = usize> {
        let words: Vec<u64> = self.0.iter().zip(&other.0).map(|(a, b)| a & b).collect();
        words.into_iter().enumerate().flat_map(|(w, mut bits)| {
            std::iter::from_fn(move || {
                (bits != 0).then(|| {
                    let i = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    w * 64 + i
                })
            })
        })
    }
}

/// One sound a string can hold at a rule: a phoneme, or what a rule makes of one.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Sound {
    lanes: Vec<u64>,
    /// The phoneme it is, where it is one.
    cd: Option<u32>,
}

/// The sounds of one table, closed under every change the grammar makes.
struct Sounds<'g> {
    g: &'g Grammar,
    table: &'g CharDefTable,
    list: Vec<Sound>,
    seen: HashSet<Sound>,
    by_lanes: HashMap<Vec<u64>, u32>,
}

/// The value each variable of one rule is bound to.
type Binding = Vec<(VarId, u64)>;

impl<'g> Sounds<'g> {
    fn of(g: &'g Grammar, table_id: TableId) -> Result<Sounds<'g>, Unchecked> {
        let table = &g.char_tables[table_id.0 as usize];
        let mut sounds = Sounds {
            g,
            table,
            list: Vec::new(),
            seen: HashSet::default(),
            by_lanes: HashMap::default(),
        };
        for (cd, def) in table.iter() {
            if def.kind() == CharDefKind::Segment {
                let lanes = sounds.fit(def.matching_lanes());
                sounds.by_lanes.entry(lanes.clone()).or_insert(cd.0);
                sounds.add(Sound {
                    lanes,
                    cd: Some(cd.0),
                })?;
            }
        }
        sounds.close(table_id)?;
        Ok(sounds)
    }

    fn fit(&self, mut lanes: Vec<u64>) -> Vec<u64> {
        let w = pg_grammar_model::membership::width(&self.g.phon_features);
        lanes.resize(w, u64::MAX);
        lanes
    }

    fn add(&mut self, sound: Sound) -> Result<(), Unchecked> {
        if !self.seen.contains(&sound) {
            if self.list.len() == MAX_SOUNDS {
                return Err(Unchecked);
            }
            self.seen.insert(sound.clone());
            self.list.push(sound);
        }
        Ok(())
    }

    /// A made sound, named as the phoneme it equals where there is one.
    fn made(&self, lanes: Vec<u64>, cd: Option<u32>) -> Sound {
        let cd = cd.or_else(|| {
            (!self.g.phon_features.is_empty())
                .then(|| self.by_lanes.get(&lanes).copied())
                .flatten()
        });
        Sound { lanes, cd }
    }

    fn pin(&self, lanes: &mut [u64], vars: &[pg_grammar_model::model::AlphaVar], b: &Binding) {
        for v in vars {
            let Some(&(_, value)) = b.iter().find(|(var, _)| *var == v.var) else {
                continue;
            };
            let f = v.feature.0 as usize;
            let all = pg_grammar_model::membership::mask(&self.g.phon_features, f);
            lanes[f] = if v.plus { value } else { all & !value };
        }
    }

    /// The sound `from` after a feature change to `node`.
    fn changed(&self, from: &Sound, node: &PatternNode, b: &Binding) -> Sound {
        let mut lanes = from.lanes.clone();
        for (f, bits) in node_pins(self.g, self.table, node) {
            if f < self.g.phon_features.len() {
                lanes[f] = bits;
            }
        }
        if let PatternNode::Context(sc) = node {
            self.pin(&mut lanes, &sc.vars, b);
        }
        let cd = match node {
            PatternNode::CharDef(cd) => Some(cd.0),
            _ => (lanes == from.lanes).then_some(from.cd).flatten(),
        };
        self.made(lanes, cd)
    }

    /// The sound a rule writes from `node` alone.
    fn written(&self, node: &PatternNode, b: &Binding) -> Sound {
        let mut lanes = self.fit(node_full_lanes(self.g, self.table, node));
        if let PatternNode::Context(sc) = node {
            self.pin(&mut lanes, &sc.vars, b);
        }
        let cd = match node {
            PatternNode::CharDef(cd) => Some(cd.0),
            _ => None,
        };
        self.made(lanes, cd)
    }

    /// The sounds `node` can match (`may`) and those it matches for certain (`must`).
    fn matching(&self, node: &PatternNode, b: &Binding) -> (Set, Set) {
        let n = self.list.len();
        let featureless = self.g.phon_features.is_empty();
        let mut lanes = self.fit(node_full_lanes(self.g, self.table, node));
        if let PatternNode::Context(sc) = node {
            self.pin(&mut lanes, &sc.vars, b);
        }
        let literal = match node {
            PatternNode::CharDef(cd) => Some(cd.0),
            _ => None,
        };
        let members = featureless
            .then(|| segment_class_members(self.g, node))
            .flatten();
        let (mut may, mut must) = (Set::empty(n), Set::empty(n));
        for (i, sound) in self.list.iter().enumerate() {
            if !lanes.iter().zip(&sound.lanes).all(|(a, b)| a & b != 0) {
                continue;
            }
            let named = |cd: u32| sound.cd == Some(cd);
            // Where features cannot tell segments apart, the spelling does.
            let by_name = match (literal, members) {
                (Some(cd), _) => Some(named(cd)),
                (None, Some(members)) => Some(members.iter().any(|m| named(m.0))),
                (None, None) => None,
            };
            if featureless && by_name == Some(false) && sound.cd.is_some() {
                continue;
            }
            may.insert(i);
            let certain = match literal {
                None => by_name != Some(false),
                Some(cd) => {
                    named(cd)
                        || (!featureless
                            && sound.cd.is_none_or(|own| {
                                self.table
                                    .get(pg_grammar_model::chardef::CharDefId(own))
                                    .has_authored_features()
                            })
                            && sound.lanes
                                != self.fit(
                                    self.table
                                        .get(pg_grammar_model::chardef::CharDefId(cd))
                                        .matching_lanes(),
                                ))
                }
            };
            if certain {
                must.insert(i);
            }
        }
        (may, must)
    }

    fn index(&self, sound: &Sound) -> usize {
        self.list
            .iter()
            .position(|s| s == sound)
            .unwrap_or_else(|| unreachable!("the sounds are closed under every change"))
    }

    /// Adds what every rule and affix makes of the sounds until nothing is new.
    fn close(&mut self, table_id: TableId) -> Result<(), Unchecked> {
        let g = self.g;
        let rules: Vec<(&RewriteRuleDef, Vec<Binding>)> = g
            .prules
            .iter()
            .enumerate()
            .filter_map(|(i, p)| match p {
                PhonRuleDef::Rewrite(r)
                    if owning_table_for_prule(g, PRuleId(i as u32)) == Some(table_id) =>
                {
                    Some(bindings(g, r).map(|b| (r, b)))
                }
                _ => None,
            })
            .collect::<Result<_, _>>()?;
        let (mut changes, mut inserts) = (Vec::new(), Vec::new());
        for rule in &g.mrules {
            let actions: Vec<&OutputAction> = match rule {
                MorphRuleDef::AffixProcess(d) => d.allomorphs.iter().flat_map(|a| &a.rhs).collect(),
                MorphRuleDef::Realizational(d) => {
                    d.allomorphs.iter().flat_map(|a| &a.rhs).collect()
                }
                MorphRuleDef::Compounding(d) => d.subrules.iter().flat_map(|s| &s.rhs).collect(),
            };
            for action in actions {
                match action {
                    OutputAction::Modify(_, sc) => changes.push(context_node(sc)),
                    OutputAction::InsertContext(sc) => inserts.push(context_node(sc)),
                    OutputAction::Copy(_) | OutputAction::InsertSegments { .. } => {}
                }
            }
        }
        let none = Binding::new();
        for node in &inserts {
            let sound = self.written(node, &none);
            self.add(sound)?;
        }
        let mut work = 0usize;
        loop {
            let before = self.list.len();
            let mut made = Vec::new();
            for (rule, all) in &rules {
                for b in all {
                    for sr in &rule.subrules {
                        work += self.list.len();
                        if work > MAX_WORK {
                            return Err(Unchecked);
                        }
                        let (lhs, rhs) = (&rule.lhs.nodes, &sr.rhs.nodes);
                        if lhs.len() == rhs.len() {
                            for (from, to) in lhs.iter().zip(rhs) {
                                let may = self.matching(from, b).0;
                                made.extend(
                                    self.list
                                        .iter()
                                        .enumerate()
                                        .filter(|(i, _)| may.contains(*i))
                                        .map(|(_, s)| self.changed(s, to, b)),
                                );
                            }
                        } else {
                            made.extend(
                                rhs.iter()
                                    .filter(|n| one_sound(self.table, n))
                                    .map(|n| self.written(n, b)),
                            );
                        }
                    }
                }
            }
            for node in &changes {
                made.extend(self.list.iter().map(|s| self.changed(s, node, &none)));
            }
            for sound in made {
                self.add(sound)?;
            }
            if self.list.len() == before {
                return Ok(());
            }
        }
    }
}

fn context_node(sc: &SimpleContext) -> PatternNode {
    PatternNode::Context(sc.clone())
}

/// Every way of binding the variables a rule reads or writes.
fn bindings(g: &Grammar, rule: &RewriteRuleDef) -> Result<Vec<Binding>, Unchecked> {
    fn vars(pattern: &[PatternNode], out: &mut Vec<(VarId, usize)>) {
        for node in pattern {
            match node {
                PatternNode::Context(sc) => {
                    for v in &sc.vars {
                        if !out.iter().any(|(id, _)| *id == v.var) {
                            out.push((v.var, v.feature.0 as usize));
                        }
                    }
                }
                PatternNode::Quantifier { children, .. } => vars(children, out),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    vars(&rule.lhs.nodes, &mut found);
    for sr in &rule.subrules {
        for pattern in [Some(&sr.rhs), sr.left_env.as_ref(), sr.right_env.as_ref()] {
            vars(pattern.map_or(&[][..], |p| &p.nodes), &mut found);
        }
    }
    let mut all = vec![Binding::new()];
    for (var, f) in found {
        let mut values = pg_grammar_model::membership::mask(&g.phon_features, f);
        let mut next = Vec::new();
        while values != 0 {
            let value = values & values.wrapping_neg();
            values &= values - 1;
            for b in &all {
                let mut b = b.clone();
                b.push((var, value));
                next.push(b);
            }
            if next.len() > MAX_BINDINGS {
                return Err(Unchecked);
            }
        }
        all = next;
    }
    Ok(all)
}

/// Whether `node` stands for exactly one sound.
fn one_sound(table: &CharDefTable, node: &PatternNode) -> bool {
    match node {
        PatternNode::Context(_) => true,
        PatternNode::CharDef(cd) => table.get(*cd).kind() == CharDefKind::Segment,
        _ => false,
    }
}

/// How many sounds a pattern holds, and whether it is nothing but single sounds.
fn count(table: &CharDefTable, pattern: &Pattern) -> (usize, bool) {
    let n = pattern.nodes.iter().filter(|n| one_sound(table, n)).count();
    (n, n == pattern.nodes.len())
}

/// A constraint an environment or a target puts on one sound.
struct Constraint {
    may: Set,
    must: Set,
    /// It reads a variable, so nothing is certain to match it.
    variable: bool,
}

impl Constraint {
    fn surely(&self, sound: usize) -> bool {
        !self.variable && self.must.contains(sound)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Region {
    /// Before the environment.
    Before,
    Left,
    Target,
    Right,
    /// After the environment.
    After,
}

impl Region {
    /// Whether the site needs the sound read here.
    fn in_environment(self) -> bool {
        matches!(self, Region::Left | Region::Right)
    }
}

#[derive(Clone, Copy)]
struct Arc {
    region: Region,
    /// Index into `Site::constraints`; `usize::MAX` reads any sound.
    constraint: usize,
    /// Where the constraint stands in the target, or in a right environment that is a plain row.
    place: usize,
    next: usize,
}

/// One site of one subrule under one binding, as an automaton read left to right over a whole string.
struct Site {
    arcs: Vec<Vec<Arc>>,
    start: Vec<usize>,
    accepts: Vec<bool>,
    constraints: Vec<Constraint>,
    /// The right environment's constraints in order, where it is nothing but single sounds.
    row: Option<Vec<usize>>,
    /// How many sounds the target holds.
    inputs: usize,
    /// What the target becomes, one entry per sound of the output.
    out: Vec<PatternNode>,
    binding: Binding,
    left_anchor: bool,
    right_anchor: bool,
    /// What the arcs into each state read; `None` for the start of an anchored site.
    entered: Vec<Option<Region>>,
}

/// The automaton being built.
#[derive(Default)]
struct Builder {
    arcs: Vec<Vec<Arc>>,
    empty: Vec<Vec<usize>>,
    constraints: Vec<Constraint>,
}

impl Builder {
    fn state(&mut self) -> usize {
        self.arcs.push(Vec::new());
        self.empty.push(Vec::new());
        self.arcs.len() - 1
    }

    fn arc(&mut self, from: usize, region: Region, constraint: usize, place: usize) -> usize {
        let next = self.state();
        self.arcs[from].push(Arc {
            region,
            constraint,
            place,
            next,
        });
        next
    }

    /// Appends `nodes` after `from` and gives the state they end in; `reversed` reads them last first.
    fn sequence(
        &mut self,
        sounds: &Sounds,
        b: &Binding,
        nodes: &[PatternNode],
        reversed: bool,
        region: Region,
        from: usize,
    ) -> Result<usize, Unchecked> {
        let mut at = from;
        let ordered: Vec<&PatternNode> = if reversed {
            nodes.iter().rev().collect()
        } else {
            nodes.iter().collect()
        };
        for node in ordered {
            at = match node {
                PatternNode::Context(_) => self.sound(sounds, b, node, region, at),
                PatternNode::CharDef(cd) => match sounds.table.get(*cd).kind() {
                    CharDefKind::Segment => self.sound(sounds, b, node, region, at),
                    CharDefKind::Boundary => at,
                },
                PatternNode::Segments { shape, .. } => {
                    let mut inner: Vec<PatternNode> = Vec::new();
                    for (_, kind, cd, _) in shape.shape.interior() {
                        if kind == NodeKind::Segment {
                            if cd == NO_CHAR_DEF {
                                return Err(Unchecked);
                            }
                            inner.push(PatternNode::CharDef(pg_grammar_model::chardef::CharDefId(
                                cd,
                            )));
                        }
                    }
                    self.sequence(sounds, b, &inner, reversed, region, at)?
                }
                PatternNode::Quantifier { min, max, children } => {
                    if *min > MAX_COPIES || max.is_some_and(|m| m > MAX_COPIES) {
                        return Err(Unchecked);
                    }
                    for _ in 0..*min {
                        at = self.sequence(sounds, b, children, reversed, region, at)?;
                    }
                    match max {
                        None => {
                            let again = self.state();
                            self.empty[at].push(again);
                            let end =
                                self.sequence(sounds, b, children, reversed, region, again)?;
                            self.empty[end].push(again);
                            again
                        }
                        Some(max) => {
                            let done = self.state();
                            self.empty[at].push(done);
                            for _ in *min..*max {
                                at = self.sequence(sounds, b, children, reversed, region, at)?;
                                self.empty[at].push(done);
                            }
                            done
                        }
                    }
                }
                PatternNode::Anchor(_) => return Err(Unchecked),
            };
            if self.arcs.len() > MAX_STATES {
                return Err(Unchecked);
            }
        }
        Ok(at)
    }

    fn sound(
        &mut self,
        sounds: &Sounds,
        b: &Binding,
        node: &PatternNode,
        region: Region,
        from: usize,
    ) -> usize {
        let (may, must) = sounds.matching(node, b);
        let variable = matches!(node, PatternNode::Context(sc) if !sc.vars.is_empty());
        self.constraints.push(Constraint {
            may,
            must,
            variable,
        });
        self.arc(from, region, self.constraints.len() - 1, usize::MAX)
    }

    /// Removes the arcs that read nothing.
    fn close(self, start: usize, ends: &[usize]) -> (Vec<Vec<Arc>>, Vec<usize>, Vec<bool>) {
        let reach = |s: usize| {
            let mut seen = vec![s];
            let mut i = 0;
            while i < seen.len() {
                for &n in &self.empty[seen[i]] {
                    if !seen.contains(&n) {
                        seen.push(n);
                    }
                }
                i += 1;
            }
            seen
        };
        let (mut arcs, mut accepts) = (Vec::new(), Vec::new());
        for s in 0..self.arcs.len() {
            let closure = reach(s);
            arcs.push(
                closure
                    .iter()
                    .flat_map(|&c| self.arcs[c].iter().copied())
                    .collect(),
            );
            accepts.push(closure.iter().any(|c| ends.contains(c)));
        }
        (arcs, vec![start], accepts)
    }
}

/// The side of an environment without its anchor, and whether it had one.
fn anchored(pattern: Option<&Pattern>, side: AnchorSide) -> (Vec<PatternNode>, bool) {
    let mut nodes = pattern.map_or_else(Vec::new, |p| p.nodes.clone());
    let had = nodes.len();
    nodes.retain(|n| !matches!(n, PatternNode::Anchor(a) if *a == side));
    let anchored = nodes.len() != had;
    (nodes, anchored)
}

impl Site {
    /// `None` when a sound of the target matches nothing under this binding. An insertion's target is one arc that reads no sound. `mirrored` reads the rule right to left.
    fn of(
        sounds: &Sounds,
        rule: &RewriteRuleDef,
        subrule: usize,
        b: &Binding,
        mirrored: bool,
    ) -> Result<Option<Site>, Unchecked> {
        let sr = &rule.subrules[subrule];
        let (mut left, mut left_anchor) = anchored(sr.left_env.as_ref(), AnchorSide::Left);
        let (mut right, mut right_anchor) = anchored(sr.right_env.as_ref(), AnchorSide::Right);
        let mut out = sr.rhs.nodes.clone();
        if mirrored {
            std::mem::swap(&mut left, &mut right);
            std::mem::swap(&mut left_anchor, &mut right_anchor);
            out.reverse();
        }
        let mut target: Vec<&PatternNode> = rule.lhs.nodes.iter().collect();
        if mirrored {
            target.reverse();
        }
        let matches_nothing = |n: &&PatternNode| sounds.matching(n, b).0 .0.iter().all(|w| *w == 0);
        if target.iter().any(matches_nothing) {
            return Ok(None);
        }
        let mut built = Builder::default();
        let start = built.state();
        if !left_anchor {
            built.arcs[start].push(Arc {
                region: Region::Before,
                constraint: usize::MAX,
                place: usize::MAX,
                next: start,
            });
        }
        let begin = built.state();
        built.empty[start].push(begin);
        let before = built.sequence(sounds, b, &left, mirrored, Region::Left, begin)?;
        let mut after = before;
        for node in &target {
            after = built.sound(sounds, b, node, Region::Target, after);
        }
        if target.is_empty() {
            after = built.arc(before, Region::Target, usize::MAX, 0);
        }
        let first_right = built.constraints.len();
        let end = built.sequence(sounds, b, &right, mirrored, Region::Right, after)?;
        let plain = right.iter().all(|n| {
            matches!(n, PatternNode::Context(_))
                || matches!(n, PatternNode::CharDef(cd)
                    if sounds.table.get(*cd).kind() == CharDefKind::Segment)
        });
        let row: Option<Vec<usize>> =
            plain.then(|| (first_right..built.constraints.len()).collect());
        if let Some(row) = &row {
            for arcs in &mut built.arcs {
                for arc in arcs {
                    if let Some(place) = row.iter().position(|c| *c == arc.constraint) {
                        arc.place = place;
                    }
                }
            }
        }
        let mut ends = vec![end];
        if !right_anchor {
            let after_end = built.state();
            built.arcs[after_end].push(Arc {
                region: Region::After,
                constraint: usize::MAX,
                place: usize::MAX,
                next: after_end,
            });
            built.empty[end].push(after_end);
            ends.push(after_end);
        }
        let mut entered = vec![None; built.arcs.len()];
        let first_target = first_right - target.len();
        for arcs in &mut built.arcs {
            for arc in arcs {
                entered[arc.next] = Some(arc.region);
                if arc.region == Region::Target && !target.is_empty() {
                    arc.place = arc.constraint - first_target;
                }
            }
        }
        let constraints = std::mem::take(&mut built.constraints);
        let (arcs, start, accepts) = built.close(start, &ends);
        Ok(Some(Site {
            arcs,
            start,
            accepts,
            constraints,
            row,
            inputs: target.len(),
            out,
            binding: b.clone(),
            left_anchor,
            right_anchor,
            entered,
        }))
    }

    fn may<'a>(&'a self, arc: &Arc, all: &'a Set) -> &'a Set {
        match self.constraints.get(arc.constraint) {
            Some(c) => &c.may,
            None => all,
        }
    }

    /// What the target sound `from` at `place` becomes, where the rule keeps the number of sounds.
    fn becomes(&self, sounds: &Sounds, from: usize, place: usize) -> Option<usize> {
        (self.out.len() == self.inputs)
            .then(|| sounds.changed(&sounds.list[from], &self.out[place], &self.binding))
            .map(|made| sounds.index(&made))
    }

    /// The sounds written for the whole target, where their number is not the target's.
    fn writes(&self, sounds: &Sounds) -> Vec<usize> {
        self.out
            .iter()
            .map(|node| sounds.index(&sounds.written(node, &self.binding)))
            .collect()
    }

    /// The states reached from `from` by reading `sounds` outside the target.
    fn read(&self, from: usize, sounds: &[usize], all: &Set) -> Vec<usize> {
        let mut states = vec![from];
        for &o in sounds {
            let mut next = Vec::new();
            for &s in &states {
                for f in &self.arcs[s] {
                    if f.region != Region::Target
                        && self.may(f, all).contains(o)
                        && !next.contains(&f.next)
                    {
                        next.push(f.next);
                    }
                }
            }
            states = next;
        }
        states
    }

    fn writes_variable(&self) -> bool {
        self.out
            .iter()
            .any(|n| matches!(n, PatternNode::Context(sc) if !sc.vars.is_empty()))
    }
}

/// Where the two automata of a search stand: each one's state, how far the two targets are read, and what has been seen, as the bits below.
type At = (usize, usize, u8, u8);

/// The first site's target lies inside the second's environment.
const FIRST_IN_SECOND: u8 = 1;
/// The second site's target lies inside the first's environment.
const SECOND_IN_FIRST: u8 = 2;
/// The second site's change can break the first's environment.
const BREAKS_FIRST: u8 = 4;
/// The first site's change can break the second's environment.
const BREAKS_SECOND: u8 = 8;
/// The first site must read a sound of its right environment next.
const OWES_RIGHT: u8 = 16;

struct Search<'a, 'g> {
    sounds: &'a Sounds<'g>,
    all: Set,
    work: &'a mut usize,
}

impl Search<'_, '_> {
    fn spend(&mut self, n: usize) -> Result<(), Unchecked> {
        *self.work += n;
        if *self.work > MAX_WORK {
            return Err(Unchecked);
        }
        Ok(())
    }

    /// Every set of bits some string ends with, `last` being the phase in which both targets are read.
    fn run(
        &mut self,
        a: &Site,
        b: &Site,
        last: u8,
        mut step: impl FnMut(&mut Self, At, &mut Vec<At>) -> Result<(), Unchecked>,
    ) -> Result<Vec<u8>, Unchecked> {
        let mut seen: HashSet<At> = HashSet::default();
        let mut found = Vec::new();
        let mut todo: Vec<At> = Vec::new();
        for &p in &a.start {
            for &q in &b.start {
                todo.push((p, q, 0, 0));
            }
        }
        while let Some(at) = todo.pop() {
            if !seen.insert(at) {
                continue;
            }
            let (p, q, phase, bits) = at;
            if phase == last
                && bits & OWES_RIGHT == 0
                && a.accepts[p]
                && b.accepts[q]
                && !found.contains(&bits)
            {
                found.push(bits);
            }
            self.spend(a.arcs[p].len() * b.arcs[q].len() + 1)?;
            step(self, at, &mut todo)?;
        }
        Ok(found)
    }

    /// Two sites of a simultaneous rule, `a`'s target before `b`'s.
    fn side_by_side(&mut self, a: &Site, b: &Site) -> Result<Vec<u8>, Unchecked> {
        let variable = a.writes_variable() || b.writes_variable();
        let all = self.all.clone();
        self.run(a, b, 2, |search, (p, q, phase, bits), todo| {
            for e in &a.arcs[p] {
                for f in &b.arcs[q] {
                    let (may_a, may_b) = (a.may(e, &all), b.may(f, &all));
                    // The site that changes here, the one that reads the sound, and what that shows.
                    let (next, changing, at, read, on, inside, breaks) = match (e.region, f.region)
                    {
                        // Two targets that overlap are not two sites of one string.
                        (Region::Target, Region::Target) => continue,
                        (Region::Target, _) => {
                            let begins = e.place == 0;
                            if begins != (phase == 0) || phase == 2 {
                                continue;
                            }
                            (1, a, e, b, f, FIRST_IN_SECOND, BREAKS_SECOND)
                        }
                        (_, Region::Target) => {
                            let begins = f.place == 0;
                            if phase == 0 || begins != (phase == 1) {
                                continue;
                            }
                            (2, b, f, a, e, SECOND_IN_FIRST, BREAKS_FIRST)
                        }
                        _ => {
                            if may_a.meet(may_b).next().is_some() {
                                todo.push((e.next, f.next, phase, bits));
                            }
                            continue;
                        }
                    };
                    let needed = on.region.in_environment();
                    for sound in may_a.meet(may_b) {
                        search.spend(search.sounds.list.len())?;
                        let mut bits = bits;
                        if needed {
                            bits |= inside;
                            // Another number of sounds shifts the rest of the environment, which is not followed.
                            let holds = !variable
                                && changing
                                    .becomes(search.sounds, sound, at.place)
                                    .is_some_and(|o| read.constraints[on.constraint].surely(o));
                            if !holds {
                                bits |= breaks;
                            }
                        }
                        todo.push((e.next, f.next, next, bits));
                    }
                }
            }
            Ok(())
        })
    }

    /// Whether a later site of an iterative rule can break an earlier one: `b` is matched on the string after `a`'s change, its target beginning inside `a`'s right environment.
    fn one_after_another(&mut self, a: &Site, b: &Site) -> Result<bool, Unchecked> {
        let variable = b.writes_variable();
        let all = self.all.clone();
        let written = (a.out.len() != a.inputs).then(|| a.writes(self.sounds));
        let shifted = (b.out.len() != b.inputs).then(|| b.writes(self.sounds));
        let found = self.run(a, b, 2, |search, (p, q, phase, bits), todo| {
            for e in &a.arcs[p] {
                if e.region == Region::Target {
                    if (e.place == 0) != (phase == 0) || phase == 2 {
                        continue;
                    }
                    for sound in a.may(e, &all).meet(&all) {
                        search.spend(b.arcs[q].len() + search.sounds.list.len())?;
                        let made: Vec<usize> = match &written {
                            None => a
                                .becomes(search.sounds, sound, e.place)
                                .into_iter()
                                .collect(),
                            // What the whole target becomes is read at its last sound.
                            Some(out) if e.place + 1 == a.inputs => out.clone(),
                            Some(_) => Vec::new(),
                        };
                        let states = b.read(q, &made, &all);
                        todo.extend(states.into_iter().map(|s| (e.next, s, 1, bits)));
                    }
                    continue;
                }
                for f in &b.arcs[q] {
                    let (may_a, may_b) = (a.may(e, &all), b.may(f, &all));
                    if f.region != Region::Target {
                        if may_a.meet(may_b).next().is_some() {
                            todo.push((e.next, f.next, phase, bits));
                        }
                        continue;
                    }
                    let begins = f.place == 0;
                    if phase == 0 || begins != (phase == 1) || (begins && e.region != Region::Right)
                    {
                        continue;
                    }
                    for sound in may_a.meet(may_b) {
                        search.spend(search.sounds.list.len())?;
                        let holds = e.region != Region::Right
                            || !variable
                                && match (&shifted, b.becomes(search.sounds, sound, f.place)) {
                                    (_, Some(o)) => a.constraints[e.constraint].surely(o),
                                    (Some(out), None) => b.inputs == 1 && stays(a, e, out),
                                    (None, None) => false,
                                };
                        let broken = if holds { 0 } else { BREAKS_FIRST };
                        todo.push((e.next, f.next, 2, bits | broken));
                    }
                }
            }
            Ok(())
        })?;
        Ok(found.iter().any(|bits| bits & BREAKS_FIRST != 0))
    }

    /// Two insertions, `a`'s before `b`'s: which of them stands strictly inside the other's environment, and so separates what it needs side by side. In an iterative rule `b` is matched on the string `a`'s insertion left.
    fn two_insertions(
        &mut self,
        a: &Site,
        b: &Site,
        iterative: bool,
    ) -> Result<Vec<u8>, Unchecked> {
        /// `a`'s sound is in and nothing is read after it; then something is; then `b`'s is in too.
        const IN: u8 = 1;
        const MOVED: u8 = 2;
        const BOTH: u8 = 3;
        let all = self.all.clone();
        let written = if iterative {
            a.writes(self.sounds)
        } else {
            Vec::new()
        };
        self.run(a, b, BOTH, |_, (p, q, phase, bits), todo| {
            for e in &a.arcs[p] {
                if e.region == Region::Target {
                    if phase != 0 {
                        continue;
                    }
                    let inside = b.entered[q] == Some(Region::Left)
                        || (b.left_anchor && b.entered[q].is_none());
                    let bits = if inside { FIRST_IN_SECOND } else { 0 };
                    let next = if iterative { MOVED } else { IN };
                    let states = b.read(q, &written, &all);
                    todo.extend(states.into_iter().map(|s| (e.next, s, next, bits)));
                    continue;
                }
                if bits & OWES_RIGHT != 0 && e.region != Region::Right {
                    continue;
                }
                for f in &b.arcs[q] {
                    if f.region != Region::Target
                        && a.may(e, &all).meet(b.may(f, &all)).next().is_some()
                    {
                        let next = if phase == IN { MOVED } else { phase };
                        todo.push((e.next, f.next, next, bits & !OWES_RIGHT));
                    }
                }
            }
            if phase == MOVED {
                for f in b.arcs[q].iter().filter(|f| f.region == Region::Target) {
                    if a.right_anchor {
                        todo.push((p, f.next, BOTH, bits | SECOND_IN_FIRST));
                    } else {
                        todo.push((p, f.next, BOTH, bits));
                        todo.push((p, f.next, BOTH, bits | SECOND_IN_FIRST | OWES_RIGHT));
                    }
                }
            }
            Ok(())
        })
    }
}

/// Whether `a`'s right environment, read at `arc`, surely still matches once that sound is replaced by `out`, which is followed only for two sounds.
fn stays(a: &Site, arc: &Arc, out: &[usize]) -> bool {
    let ([one, two], Some(row)) = (out, &a.row) else {
        return false;
    };
    if a.right_anchor || !a.constraints[arc.constraint].surely(*one) {
        return false;
    }
    // The second sound shifts the rest of the environment along by one.
    let rest = &row[arc.place..];
    rest.get(1).is_none_or(|c| a.constraints[*c].surely(*two))
        && rest.windows(2).skip(1).all(|w| {
            let (earlier, later) = (&a.constraints[w[0]], &a.constraints[w[1]]);
            !earlier.variable && !later.variable && earlier.may.within(&later.must)
        })
}

/// Whether two of a rule's insertions can be lost, `sites` being each subrule's.
fn insertions_break(
    search: &mut Search,
    sites: &[Vec<Site>],
    simultaneous: bool,
) -> Result<bool, Unchecked> {
    const BOTH: u8 = FIRST_IN_SECOND | SECOND_IN_FIRST;
    for (i, of_first) in sites.iter().enumerate() {
        for (j, of_second) in sites.iter().enumerate() {
            // Subrules are undone in order, so the one that comes first must not wait for the other.
            let lost = match i.cmp(&j) {
                Ordering::Equal => BOTH,
                Ordering::Less => SECOND_IN_FIRST,
                Ordering::Greater => FIRST_IN_SECOND,
            };
            if !simultaneous && i >= j {
                continue;
            }
            for a in of_first {
                for b in of_second {
                    let found = search.two_insertions(a, b, !simultaneous)?;
                    if found.iter().any(|bits| bits & lost == lost) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

/// Which shape, if any, two sites of a simultaneous rule can show; `resizes` says it of a subrule's output length.
fn simultaneous_break(
    search: &mut Search,
    sites: &[Vec<Site>],
    resizes: impl Fn(usize) -> bool,
) -> Result<Option<TailOff>, Unchecked> {
    const TOUCH: u8 = FIRST_IN_SECOND | SECOND_IN_FIRST;
    const BREAK: u8 = BREAKS_FIRST | BREAKS_SECOND;
    let flat: Vec<&Site> = sites.iter().flatten().collect();
    let mut breakable = vec![false; flat.len()];
    // Pairs that touch each other and leave each other's environment standing.
    let mut touching = Vec::new();
    let mut deleting = false;
    for (i, a) in flat.iter().enumerate() {
        for (j, b) in flat.iter().enumerate() {
            let resizing = resizes(a.out.len()) || resizes(b.out.len());
            let deletes = a.out.is_empty() || b.out.is_empty();
            if deletes && deleting && !resizing {
                continue;
            }
            for bits in search.side_by_side(a, b)? {
                breakable[i] |= bits & BREAKS_FIRST != 0;
                breakable[j] |= bits & BREAKS_SECOND != 0;
                if resizing && bits & BREAK != 0 {
                    return Ok(Some(TailOff::ResizingBreaks));
                }
                if bits & TOUCH != TOUCH {
                    continue;
                }
                match (bits & BREAK != 0, deletes) {
                    (true, false) => return Ok(Some(TailOff::SitesBreakEachOther)),
                    (true, true) => deleting = true,
                    (false, _) => touching.push((i, j)),
                }
            }
        }
    }
    // Two such sites can each wait for a third and so be part of a longer ring.
    if touching.iter().any(|&(i, j)| breakable[i] && breakable[j]) {
        return Ok(Some(TailOff::SitesBreakEachOther));
    }
    Ok(deleting.then_some(TailOff::DeletingSitesBreak))
}

/// Which shape, if any, `rule` can show.
fn judge(sounds: &Sounds, rule: &RewriteRuleDef) -> Result<Option<TailOff>, Unchecked> {
    let table = sounds.table;
    let (inputs, plain_input) = count(table, &rule.lhs);
    let repeats = |p: &Pattern| {
        p.nodes.iter().any(|n| {
            matches!(
                n,
                PatternNode::Quantifier { .. } | PatternNode::Segments { .. }
            )
        })
    };
    let simultaneous = rule.mode == RewriteMode::Simultaneous;
    let lengths: Vec<(usize, bool)> = rule.subrules.iter().map(|s| count(table, &s.rhs)).collect();
    // The deletion of one sound is undone until nothing changes, like a change that keeps the number of sounds.
    let resizes = |outputs: usize| outputs != inputs && (inputs, outputs) != (1, 0);
    let inserts = rule.lhs.nodes.is_empty();
    let candidate = match (simultaneous, inserts) {
        (true, _) => true,
        (false, true) => rule.subrules.len() > 1,
        (false, false) => lengths.iter().any(|(n, _)| resizes(*n)),
    };
    if !plain_input || lengths.iter().any(|(_, plain)| !plain) {
        // A rule that only takes boundaries away changes no sound.
        let silent = inputs == 0 && !repeats(&rule.lhs) && lengths.iter().all(|(n, _)| *n == 0);
        let unclear = candidate && !silent;
        let long = repeats(&rule.lhs) || rule.subrules.iter().any(|s| repeats(&s.rhs));
        return Ok((unclear || long).then_some(TailOff::ShapeNotChecked));
    }
    if !candidate {
        return Ok(None);
    }
    let all = bindings(sounds.g, rule)?;
    if all.len().saturating_mul(rule.subrules.len()) > MAX_BINDINGS {
        return Err(Unchecked);
    }
    let mirrored = !simultaneous && rule.dir == Dir::RightToLeft;
    let mut sites: Vec<Vec<Site>> = Vec::new();
    let mut states = 0usize;
    for subrule in 0..rule.subrules.len() {
        let mut of_subrule = Vec::new();
        for b in &all {
            if let Some(site) = Site::of(sounds, rule, subrule, b, mirrored)? {
                states += site.arcs.len() * sounds.list.len();
                if states > MAX_WORK {
                    return Err(Unchecked);
                }
                of_subrule.push(site);
            }
        }
        sites.push(of_subrule);
    }
    let mut work = 0;
    let mut search = Search {
        sounds,
        all: Set::all(sounds.list.len()),
        work: &mut work,
    };
    if inserts {
        let lost = insertions_break(&mut search, &sites, simultaneous)?;
        return Ok(lost.then_some(TailOff::ResizingBreaks));
    }
    if simultaneous {
        return simultaneous_break(&mut search, &sites, resizes);
    }
    for a in sites.iter().flatten() {
        for b in sites.iter().flatten() {
            if (resizes(a.out.len()) || resizes(b.out.len())) && search.one_after_another(a, b)? {
                return Ok(Some(TailOff::ResizingBreaks));
            }
        }
    }
    Ok(None)
}

/// Every rewrite rule of every stratum that can show one of the shapes, or cannot be checked, in grammar order.
pub fn unsound_rules(g: &Grammar) -> Vec<(String, TailOff)> {
    let mut tables: HashMap<u16, Option<Sounds>> = HashMap::default();
    let mut found = Vec::new();
    for (i, rule) in g.prules.iter().enumerate() {
        let PhonRuleDef::Rewrite(rule) = rule else {
            continue;
        };
        let Some(table) = owning_table_for_prule(g, PRuleId(i as u32)) else {
            continue;
        };
        let sounds = tables
            .entry(table.0)
            .or_insert_with(|| Sounds::of(g, table).ok());
        let verdict = match sounds {
            Some(sounds) => judge(sounds, rule),
            None => Err(Unchecked),
        };
        let why = match verdict {
            Ok(None) => continue,
            Ok(Some(why)) => why,
            Err(Unchecked) => TailOff::ShapeNotChecked,
        };
        let name = rule.name.clone().unwrap_or_else(|| format!("rule {i}"));
        found.push((name, why));
    }
    found
}
