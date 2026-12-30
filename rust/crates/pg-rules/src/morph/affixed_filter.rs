//! The lexicon filter of the bounded pass in `super::affixed_non_head`: at which splits, and by which rules, an affixed non-head is worth looking for.

use pg_featstruct::{flat_unifiable, FeatureStruct};
use pg_fst::Segment;
use pg_grammar_model::model::{
    AffixProcessRuleDef, CompoundingRuleDef, Grammar, LexEntryDef, MRuleId, MorphRuleDef,
    MprGroupOutput, MprSet, StratumId, TableId,
};

use super::analysis_syntactic::{ana_syn_fs, compound_gate};
use crate::grammar_facts::GrammarFacts;
use crate::word::Word;

/// A set of small indices: affixes while walking, allowed rules in the answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct IndexSet(Vec<u64>);

impl IndexSet {
    pub(super) fn heap_bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<u64>() + 16
    }

    fn insert(&mut self, i: usize) {
        if self.0.len() <= i / 64 {
            self.0.resize(i / 64 + 1, 0);
        }
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub(super) fn contains(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 != 0)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    fn union(&mut self, other: &IndexSet) {
        if self.0.len() < other.0.len() {
            self.0.resize(other.0.len(), 0);
        }
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }
}

/// The inserted segments of the plain affixes on one side of the stem, as a trie over their constraint rows in left-to-right order.
#[derive(Debug)]
struct AffixTrie(Vec<AffixNode>);

#[derive(Debug, Default)]
struct AffixNode {
    edges: Vec<(Vec<u64>, usize)>,
    /// The affixes whose material ends here.
    accepts: Vec<usize>,
}

impl AffixTrie {
    fn new() -> Self {
        AffixTrie(vec![AffixNode::default()])
    }

    fn add(&mut self, material: &[Vec<u64>], affix: usize) {
        let mut at = 0;
        for lanes in material {
            at = match self.0[at].edges.iter().find(|(l, _)| l == lanes) {
                Some(&(_, target)) => target,
                None => {
                    let target = self.0.len();
                    self.0.push(AffixNode::default());
                    self.0[at].edges.push((lanes.clone(), target));
                    target
                }
            };
        }
        self.0[at].accepts.push(affix);
    }

    fn is_empty(&self) -> bool {
        self.0[0].edges.is_empty()
    }

    /// Every (affix, end) such that the affix's material can take the segments from `from` to `end`: an optional segment may be passed over anywhere, and a deletion star taken any number of times. `None` when the work budget ran out.
    fn matches(&self, segs: &[Segment], from: usize) -> Option<Vec<(usize, usize)>> {
        let mut out = Vec::new();
        let mut states = vec![(0usize, from)];
        let mut next = 0;
        while next < states.len() {
            let (node, at) = states[next];
            next += 1;
            out.extend(self.0[node].accepts.iter().map(|&affix| (affix, at)));
            let Some(seg) = segs.get(at) else {
                continue;
            };
            let mut reach = |state: (usize, usize)| {
                if !states.contains(&state) {
                    states.push(state);
                }
            };
            if seg.optional {
                reach((node, at + 1));
            }
            for (lanes, target) in &self.0[node].edges {
                if !pg_fst::work::consume() {
                    return None;
                }
                if flat_unifiable(&seg.lanes, lanes) {
                    reach((*target, at + 1));
                    if is_star(seg) {
                        reach((*target, at));
                    }
                }
            }
        }
        Some(out)
    }
}

fn is_star(seg: &Segment) -> bool {
    seg.optional && seg.iterative
}

/// `at` moved back over the deletion stars before it, but not before `floor`: a stem that meets an affix at a star keeps the star too.
fn before_stars(segs: &[Segment], at: usize, floor: usize) -> usize {
    let mut at = at;
    while at > floor && is_star(&segs[at - 1]) {
        at -= 1;
    }
    at
}

/// The material sides of one plain affix allomorph, and the allowed rule it belongs to.
#[derive(Debug)]
struct Affix {
    rule: usize,
    before: bool,
    after: bool,
}

/// The allowed rules of one stratum, compiled for the filter; rules are named by their place in the allowed list.
/// Why withholding the other rules loses nothing: docs/research/affixed-non-head-lexicon-filter.md.
#[derive(Debug)]
pub(crate) struct AffixTable {
    pub(super) table: TableId,
    affixes: Vec<Affix>,
    before: AffixTrie,
    after: AffixTrie,
    /// Affixes that insert nothing.
    null: Vec<usize>,
    /// Rules with an opaque allomorph.
    opaque: Vec<usize>,
}

/// Where a root can end that starts at a given segment: element `e` holds the asked states a root of the slice up to segment `e` fits.
pub(super) type RootsFrom<'a> = dyn FnMut(usize, u64) -> Option<Vec<u64>> + 'a;

impl AffixTable {
    pub(super) fn build<'r>(
        g: &Grammar,
        facts: &GrammarFacts,
        stratum: StratumId,
        rules: impl Iterator<Item = &'r MRuleId>,
    ) -> AffixTable {
        let mut out = AffixTable {
            table: g.strata[stratum.0 as usize].table,
            affixes: Vec::new(),
            before: AffixTrie::new(),
            after: AffixTrie::new(),
            null: Vec::new(),
            opaque: Vec::new(),
        };
        for (rule, id) in rules.enumerate() {
            if !matches!(g.mrules[id.0 as usize], MorphRuleDef::AffixProcess(_)) {
                out.opaque.push(rule);
                continue;
            }
            for af in facts.rule_affixes(*id) {
                // An allomorph whose pattern does not compile has no matcher either, so it never unapplies.
                let Some(material) = af.inserted_material.as_ref() else {
                    continue;
                };
                if af.table != out.table || material.infix || !af.copies_whole_input {
                    if out.opaque.last() != Some(&rule) {
                        out.opaque.push(rule);
                    }
                    continue;
                }
                let affix = out.affixes.len();
                let (before, after) = material.sequence.split_at(material.pre);
                if before.is_empty() && after.is_empty() {
                    out.null.push(affix);
                }
                if !before.is_empty() {
                    out.before.add(before, affix);
                }
                if !after.is_empty() {
                    out.after.add(after, affix);
                }
                out.affixes.push(Affix {
                    rule,
                    before: !before.is_empty(),
                    after: !after.is_empty(),
                });
            }
        }
        out
    }

    /// For each end `e` of a slice of `segs` from its left edge, the allowed rules that can come off first there in a chain of at most `depth` that begins in state `from` and leaves a root its state takes. `None` when the work budget ran out or `roots` has no answer.
    pub(super) fn outermost(
        &self,
        segs: &[Segment],
        (chains, from): (&Chains, usize),
        depth: usize,
        roots: &mut RootsFrom<'_>,
    ) -> Option<Vec<IndexSet>> {
        let n = segs.len() + 1;
        let mut out = vec![IndexSet::default(); n];
        if !chains.leads_on(from, depth) {
            return Some(out);
        }
        // The left edges a prefix chain can leave, and the prefixes between them.
        let mut starts = vec![(0usize, 0usize)];
        let mut prefixes: Vec<(usize, usize, usize)> = Vec::new();
        let mut next = 0;
        while next < starts.len() && !self.before.is_empty() {
            let (start, taken) = starts[next];
            if taken < depth {
                for (affix, end) in self.before.matches(segs, start)? {
                    let at = before_stars(segs, end, start);
                    let to = starts.iter().position(|(s, _)| *s == at);
                    prefixes.push((next, affix, to.unwrap_or(starts.len())));
                    if to.is_none() {
                        starts.push((at, taken + 1));
                    }
                }
            }
            next += 1;
        }
        // Per slice (by left edge, then end) the states it can be in and still reach a root, grown one application a round.
        let wanted = chains.within(from, depth);
        let mut fresh = Vec::with_capacity(starts.len() * n);
        for &(start, _) in &starts {
            fresh.extend(roots(start, wanted)?.into_iter().map(|mask| mask & wanted));
        }
        let mut reach = fresh.clone();
        let mut after: Vec<Option<Vec<(usize, usize)>>> = vec![None; n];
        for round in 1..=depth {
            let mut grown = vec![0u64; fresh.len()];
            let mut gives = |rule: usize, below: u64, left: usize, end: usize| {
                let states = chains.above(rule, below);
                grown[left * n + end] |= states;
                if left == 0 && states >> from & 1 != 0 {
                    out[end].insert(rule);
                }
                pg_fst::work::consume()
            };
            if round == 1 {
                // Below an opaque rule the stem is unknown, so any slice may hold a root, at the price of that one rule.
                for &rule in &self.opaque {
                    for (left, &(start, _)) in starts.iter().enumerate() {
                        for end in start..n {
                            if !gives(rule, chains.live[depth - 1], left, end) {
                                return None;
                            }
                        }
                    }
                }
            }
            for (cell, &below) in fresh.iter().enumerate().filter(|(_, below)| **below != 0) {
                let (left, end) = (cell / n, cell % n);
                for &affix in &self.null {
                    if !gives(self.affixes[affix].rule, below, left, end) {
                        return None;
                    }
                }
                let suffixed: &[(usize, usize)] = if self.after.is_empty() {
                    &[]
                } else {
                    let at = before_stars(segs, end, starts[left].0);
                    if after[at].is_none() {
                        after[at] = Some(self.after.matches(segs, at)?);
                    }
                    after[at].as_deref().expect("just matched")
                };
                for &(affix, end) in suffixed.iter().filter(|(a, _)| !self.affixes[*a].before) {
                    if !gives(self.affixes[affix].rule, below, left, end) {
                        return None;
                    }
                }
                for &(outer, affix, _) in prefixes.iter().filter(|(.., inner)| *inner == left) {
                    let rule = self.affixes[affix].rule;
                    if !self.affixes[affix].after {
                        if !gives(rule, below, outer, end) {
                            return None;
                        }
                        continue;
                    }
                    for &(_, end) in suffixed.iter().filter(|(a, _)| *a == affix) {
                        if !gives(rule, below, outer, end) {
                            return None;
                        }
                    }
                }
            }
            for (new, old) in grown.iter_mut().zip(&mut reach) {
                *new &= wanted & !*old;
                *old |= *new;
            }
            fresh = grown;
        }
        // A copy that ends before a run of stars keeps them, so what can end after the run can end before it.
        for e in (0..segs.len()).rev() {
            if is_star(&segs[e]) {
                let (head, tail) = out.split_at_mut(e + 1);
                head[e].union(&tail[0]);
            }
        }
        Some(out)
    }
}

/// The bit of `RootEnds::ends` that answers for a bare root the rule keeps; the bits below it are `Chains` states.
pub(crate) const BARE: u32 = 63;

/// What a non-head stem still needs from the compounding rule's `non_head_prod_restrictions_mpr` after undoing zero or more rules.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MprNeed {
    /// The restriction is empty or already satisfied by an undone rule's output features.
    Satisfied,
    /// At least one feature in this non-empty set must survive to the finished member.
    Need(MprSet),
}

impl MprNeed {
    pub(super) fn for_restrictions(restrictions: &MprSet) -> Self {
        if restrictions.is_empty() {
            Self::Satisfied
        } else {
            Self::Need(restrictions.clone())
        }
    }
}

/// Step `need` backward across `def`; `None` when every allomorph overwrites every remaining needed feature and blocking cannot bypass it.
pub(super) fn step_mpr_back(
    g: &Grammar,
    need: &MprNeed,
    def: &AffixProcessRuleDef,
    allow_overwrite_kill: bool,
) -> Option<MprNeed> {
    let MprNeed::Need(required) = need else {
        return Some(MprNeed::Satisfied);
    };
    let rule_out = def
        .allomorphs
        .iter()
        .fold(MprSet::EMPTY, |acc, a| acc.union(&a.out_mpr));
    if required.overlaps(&rule_out) {
        return Some(MprNeed::Satisfied);
    }
    if !allow_overwrite_kill || def.allomorphs.is_empty() {
        return Some(MprNeed::Need(required.clone()));
    }
    let mut remaining = required.clone();
    for group in &g.mpr_groups {
        if group.output == MprGroupOutput::Overwrite
            && def
                .allomorphs
                .iter()
                .all(|a| a.out_mpr.overlaps(&group.members))
        {
            remaining = remaining.difference(&group.members);
        }
    }
    (!remaining.is_empty()).then_some(MprNeed::Need(remaining))
}

/// Whether `entry`'s stem family has any same-stratum member carrying a feature in `need`.
fn entry_family_may_have_mpr(g: &Grammar, entry: &LexEntryDef, need: &MprSet) -> bool {
    let Some(fid) = entry.family else {
        return false;
    };
    let stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
    g.families[fid.0 as usize].entries.iter().any(|&other| {
        let sibling = &g.entries[other.0 as usize];
        g.morphemes[sibling.morpheme.0 as usize].stratum == stratum && need.overlaps(&sibling.mpr)
    })
}

/// The syntactic and MPR-restriction side of the chains one compounding rule allows in one stratum, numbered once per grammar.
#[derive(Debug)]
pub(crate) struct Chains {
    /// The stem's features, remaining non-head MPR requirement, and whether a blockable rule was undone when families exist below.
    states: Vec<(FeatureStruct, MprNeed, bool)>,
    /// With more states than fit a mask there is one that stands for all, and it takes every root.
    coarse: bool,
    rules: usize,
    /// By state, then rule: the state undoing the rule leaves; `None` when the rule cannot have made such a stem.
    next: Vec<Option<u8>>,
    /// By rule, then state: the states the rule leads from into that one.
    before: Vec<u64>,
    /// By the number of unapplications left: the states from which some root of the grammar is in reach.
    live: Vec<u64>,
}

type BuiltStates = (Vec<(FeatureStruct, MprNeed, bool)>, Vec<Option<u8>>);

fn build_states(
    g: &Grammar,
    stratum: StratumId,
    compound: &CompoundingRuleDef,
    rules: &[MRuleId],
    family_below: bool,
    allow_overwrite_kill: bool,
) -> Option<BuiltStates> {
    let whole = g.fs_interner.get(compound.non_head_required_syn_fs).clone();
    let initial_need = MprNeed::for_restrictions(&compound.non_head_prod_restrictions_mpr);
    let mut states = vec![(whole, initial_need, false)];
    let mut next: Vec<Option<u8>> = Vec::new();
    let mut at = 0;
    while at < states.len() {
        let (syn, need, may_block) = states[at].clone();
        let mut stem = Word::new(pg_shape::Shape::default(), stratum);
        stem.syn_fs = syn;
        for id in rules {
            let MorphRuleDef::AffixProcess(def) = &g.mrules[id.0 as usize] else {
                next.push(None);
                continue;
            };
            let left =
                ana_syn_fs(g, def.required_syn_fs, def.out_syn_fs, &stem, None).and_then(|syn| {
                    let next_need = step_mpr_back(g, &need, def, allow_overwrite_kill)?;
                    let next_block = match next_need {
                        MprNeed::Satisfied => false,
                        MprNeed::Need(_) => may_block || (family_below && def.blockable),
                    };
                    Some((syn, next_need, next_block))
                });
            next.push(left.map(|left| {
                let to = states.iter().position(|s| *s == left);
                to.unwrap_or_else(|| {
                    states.push(left);
                    states.len() - 1
                }) as u8
            }));
            if states.len() > BARE as usize {
                return None;
            }
        }
        at += 1;
    }
    Some((states, next))
}

impl Chains {
    pub(super) fn build(
        g: &Grammar,
        family_below: bool,
        stratum: StratumId,
        compound: &CompoundingRuleDef,
        rules: &[MRuleId],
        longest: usize,
    ) -> Chains {
        // When families exist below, a blockable rule can swap to a sibling and bypass any outer Overwrite.
        let built = if family_below {
            build_states(g, stratum, compound, rules, true, false)
        } else {
            build_states(g, stratum, compound, rules, false, true)
                .or_else(|| build_states(g, stratum, compound, rules, false, false))
        };
        let (states, next, coarse) = match built {
            Some((states, next)) => (states, next, false),
            None => {
                let whole = g.fs_interner.get(compound.non_head_required_syn_fs).clone();
                let initial_need =
                    MprNeed::for_restrictions(&compound.non_head_prod_restrictions_mpr);
                (
                    vec![(whole, initial_need, false)],
                    vec![Some(0); rules.len()],
                    true,
                )
            }
        };
        let mut out = Chains {
            before: vec![0; rules.len() * states.len()],
            coarse,
            rules: rules.len(),
            live: Vec::new(),
            next,
            states,
        };
        for from in 0..out.states.len() {
            for rule in 0..out.rules {
                if let Some(to) = out.after(from, rule) {
                    out.before[rule * out.states.len() + to] |= 1 << from;
                }
            }
        }
        let rooted = (0..out.states.len())
            .filter(|&s| g.entries.iter().any(|e| out.takes(g, compound, s, e)))
            .fold(0, |mask, s| mask | 1 << s);
        out.live.push(rooted);
        for d in 0..longest {
            let below = out.live[d];
            out.live
                .push((0..out.rules).fold(below, |mask, rule| mask | out.above(rule, below)));
        }
        out
    }

    /// The state that undoing `rule` in `state` leaves.
    pub(super) fn after(&self, state: usize, rule: usize) -> Option<usize> {
        self.next[state * self.rules + rule].map(usize::from)
    }

    /// The states from which undoing `rule` leads into one of `below`.
    fn above(&self, rule: usize, below: u64) -> u64 {
        (0..self.states.len())
            .filter(|to| below >> to & 1 != 0)
            .fold(0, |mask, to| {
                mask | self.before[rule * self.states.len() + to]
            })
    }

    /// The states within `depth` unapplications of `from`.
    pub(super) fn within(&self, from: usize, depth: usize) -> u64 {
        let mut seen = 1u64 << from;
        for _ in 0..depth {
            let reached = seen;
            for state in (0..self.states.len()).filter(|s| reached >> s & 1 != 0) {
                for rule in 0..self.rules {
                    seen |= self.after(state, rule).map_or(0, |to| 1 << to);
                }
            }
        }
        seen
    }

    pub(super) fn is_coarse(&self) -> bool {
        self.coarse
    }

    pub(super) fn syn_states_in(&self, mask: u64) -> Vec<FeatureStruct> {
        self.states
            .iter()
            .enumerate()
            .filter(|(i, _)| (mask >> i) & 1 != 0)
            .map(|(_, (syn, _, _))| syn.clone())
            .collect()
    }

    /// Whether 1 to `depth` unapplications from `state` can leave a stem that some root of the grammar fits.
    fn leads_on(&self, state: usize, depth: usize) -> bool {
        depth > 0
            && (0..self.rules)
                .filter_map(|rule| self.after(state, rule))
                .any(|to| self.live[depth - 1] >> to & 1 != 0)
    }

    pub(super) fn len(&self) -> usize {
        self.states.len()
    }

    /// Whether `entry` can be the stem left in `state`.
    pub(super) fn takes(
        &self,
        g: &Grammar,
        compound: &CompoundingRuleDef,
        state: usize,
        entry: &LexEntryDef,
    ) -> bool {
        let (syn, need, may_block) = &self.states[state];
        self.coarse || stem_takes_root_need(g, compound, (syn, need, *may_block), entry)
    }
}

/// Whether `entry` can be the stem left after a chain with remaining `need` and blocking flag `may_block`.
pub(super) fn stem_takes_root_need(
    g: &Grammar,
    compound: &CompoundingRuleDef,
    (syn, need, may_block): (&FeatureStruct, &MprNeed, bool),
    entry: &LexEntryDef,
) -> bool {
    let entry_syn = g.fs_interner.get(entry.syn_fs);
    if !pg_featstruct::is_unifiable(syn, entry_syn) {
        return false;
    }
    match need {
        MprNeed::Satisfied => true,
        MprNeed::Need(s) => {
            s.overlaps(&entry.mpr)
                || (may_block
                    && entry_family_may_have_mpr(
                        g,
                        entry,
                        &compound.non_head_prod_restrictions_mpr,
                    ))
        }
    }
}

/// Whether `entry` can be the stem that a chain of unapplications left: its features fit what the chain left of them, and, unless a derivational rule came off (it can change them), it has the productivity restrictions the compounding rule asks of its non-head.
pub(super) fn stem_takes_root(
    g: &Grammar,
    compound: &CompoundingRuleDef,
    (syn, derived): (&FeatureStruct, bool),
    entry: &LexEntryDef,
) -> bool {
    let restrictions = &compound.non_head_prod_restrictions_mpr;
    let entry_syn = g.fs_interner.get(entry.syn_fs);
    root_fits(restrictions, (syn, derived), entry_syn, &entry.mpr)
}

/// `stem_takes_root` for a root's features, whatever holds them.
pub(crate) fn root_fits(
    restrictions: &MprSet,
    (syn, derived): (&FeatureStruct, bool),
    root_syn: &FeatureStruct,
    root_mpr: &MprSet,
) -> bool {
    pg_featstruct::is_unifiable(syn, root_syn)
        && (derived || compound_gate(None, restrictions, root_mpr))
}
