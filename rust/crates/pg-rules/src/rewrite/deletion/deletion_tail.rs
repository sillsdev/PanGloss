//! What can stand to the right of a segment that only suffixes hold, computed once per grammar, so undoing a deletion puts such a segment back only where the rest of the word can follow it.
use super::deletion_condition::unproved_rules;
use super::deletion_shapes::unsound_rules;
use super::deletion_star::preimages;
use super::suffix_order::{non_head_exits, Bits, NonHeadExit, SuffixOrder};
use crate::cache::{owning_table_for_prule, PruleCacheEntry};
use crate::grammar_facts::GrammarFacts;
use crate::rewrite::mut_shape::{node_full_lanes, segment_class_members, MutNode};
use crate::rewrite::prule_cache::SubruleCache;
use pg_grammar_model::chardef::{CharDefId, CharDefKind, CharDefTable};
use pg_grammar_model::model::{
    AffixAllomorphDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, OutputAction,
    PRuleId, PartRef, Pattern, PatternNode, PhonRuleDef, RewriteRuleDef, RewriteSubruleDef,
    SegmentedText, TableId,
};
use pg_shape::{CdBits, NodeKind};
use rustc_hash::FxHashMap as HashMap;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

/// Suffixes as a trie, spelled from their ends.
#[derive(Default, Clone, Debug)]
struct Trie {
    nodes: Vec<TrieNode>,
}

#[derive(Default, Clone, Debug)]
struct TrieNode {
    next: Vec<(u32, u32)>,
    /// The suffix uses spelled here, and those spelled here or further on.
    ends: Bits,
    below: Bits,
}

impl Trie {
    fn node(&mut self, uses: usize) -> u32 {
        self.nodes.push(TrieNode {
            next: Vec::new(),
            ends: Bits::of(uses),
            below: Bits::of(uses),
        });
        self.nodes.len() as u32 - 1
    }

    fn of(suffixes: &[(Vec<u32>, usize)], uses: usize) -> Trie {
        let mut trie = Trie::default();
        trie.node(uses);
        for (spelling, u) in suffixes {
            let mut at = 0;
            trie.nodes[at].below.insert(*u);
            for &id in spelling.iter().rev() {
                at = match trie.nodes[at].next.iter().find(|(x, _)| *x == id) {
                    Some((_, to)) => *to as usize,
                    None => {
                        let to = trie.node(uses);
                        trie.nodes[at].next.push((id, to));
                        to as usize
                    }
                };
                trie.nodes[at].below.insert(*u);
            }
            trie.nodes[at].ends.insert(*u);
        }
        trie
    }
}

/// The most memory one grammar's tail tests may hold together.
const MAX_BYTES: usize = 1 << 20;
/// The most memory a tail test may hold before states that behave alike are merged.
const MAX_BUILD_BYTES: usize = 1 << 25;
/// The most states one tail test may be built from; the build stops there, so its work is bounded by count, not by time.
const MAX_STATES: usize = 1 << 13;
/// Looking at this many arcs counts as one step of work.
const ARCS_PER_STEP: usize = 32;
/// An environment that can repeat a node more often than this is not read further.
const MAX_COPIES: usize = 8;
/// An arc that reads no segment.
const NOTHING: u32 = 0;
/// An arc that reads no segment because a segment this deletion takes stood here and is gone.
const DROPPED: u32 = 1;

/// Why a deletion is undone everywhere. `MadeByRule` and each condition after it switch the filter off for the whole grammar.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TailOff {
    /// An affix, root, compound or earlier rule does something the test does not follow.
    NotFollowed,
    /// The rule takes several segments at once, or undoes several subrules together.
    Several,
    /// A root or prefix holds every segment the rule can take, or a rule inserts it.
    HeldElsewhere,
    /// The test would take more states or memory than it may.
    TooLarge,
    /// Another rule turns a segment into one the deletion takes, or into one deleted in every environment.
    MadeByRule,
    /// A rule reads its environment across a run that can hold segments the rule itself changes.
    ChangesItsOwnRun,
    /// A simultaneous rule's two sites can each undo what the other needs.
    SitesBreakEachOther,
    /// The same, where at least one of the two sites deletes.
    DeletingSitesBreak,
    /// A rule that changes the number of segments can do so at one site where that undoes what another needed.
    ResizingBreaks,
    /// A rule is too large or too unusual to check for the three shapes above.
    ShapeNotChecked,
    /// The grammar has phonological features.
    Features,
    /// A rule makes two segments trade places.
    Metathesis,
    /// A rule is none of the kinds for which the filter is known to lose nothing.
    ShapeNotProved,
}

impl TailOff {
    pub fn reason(self) -> &'static str {
        match self {
            TailOff::NotFollowed => {
                "an affix, root, compound or earlier rule does something the test does not follow"
            }
            TailOff::Several => {
                "the rule takes several segments at once, or undoes several subrules together"
            }
            TailOff::HeldElsewhere => {
                "a root or prefix can hold the deleted segment, or a rule inserts it"
            }
            TailOff::TooLarge => "the test would be larger than its limit",
            TailOff::MadeByRule => "a rule turns another segment into a deleted one",
            TailOff::ChangesItsOwnRun => {
                "a rule looks across a repeated part that can hold segments it changes"
            }
            TailOff::SitesBreakEachOther => {
                "a rule that changes every place at once can undo what it needs at another of its places"
            }
            TailOff::DeletingSitesBreak => {
                "a rule that changes every place at once deletes a segment it needs at another of its places"
            }
            TailOff::ResizingBreaks => {
                "a rule that inserts segments or changes how many there are can undo what it needed at another place"
            }
            TailOff::ShapeNotChecked => {
                "a rule is too large or unusual to check for places that undo each other"
            }
            TailOff::Features => "the grammar has phonological features",
            TailOff::Metathesis => "a rule makes two segments trade places",
            TailOff::ShapeNotProved => {
                "a rule changes several segments, or inserts segments, in a way that is not known to be safe"
            }
        }
    }
}

/// What the deletion-tail filter does for one grammar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeletionTailReport {
    /// Rules whose deletion is undone only where the segment can have stood.
    pub limited: Vec<String>,
    /// Rules with a deletion that is undone everywhere, and why.
    pub everywhere: Vec<(String, TailOff)>,
    /// The rule and condition that switched the filter off for the whole grammar.
    pub off: Option<(String, TailOff)>,
    /// Whether that rule is the only one in the way.
    pub off_by_one_rule: bool,
}

impl DeletionTailReport {
    fn switch_off(&mut self, refused: Vec<(String, TailOff)>) {
        self.limited.clear();
        self.everywhere.clear();
        self.off_by_one_rule = refused.iter().all(|(name, _)| *name == refused[0].0);
        self.off = refused.into_iter().next();
    }

    /// Whether any deletion is undone in fewer places.
    pub fn acts(&self) -> bool {
        !self.limited.is_empty()
    }

    /// One sentence saying whether the filter acts and what stopped it; `None` for a grammar with no deletion rule, and where more than one rule or the features are in the way.
    pub fn message(&self) -> Option<String> {
        let listed = |rules: &[(String, TailOff)]| {
            rules
                .iter()
                .map(|(rule, why)| format!("rule {rule:?}: {}", why.reason()))
                .collect::<Vec<_>>()
                .join("; ")
        };
        if let Some(off) = &self.off {
            return self.off_by_one_rule.then(|| {
                format!(
                    "The deletion filter is off for this grammar ({}).",
                    listed(std::slice::from_ref(off))
                )
            });
        }
        let rest = match self.everywhere.is_empty() {
            true => String::new(),
            false => format!(" Undone everywhere: {}.", listed(&self.everywhere)),
        };
        if self.acts() {
            let rules: Vec<String> = self.limited.iter().map(|r| format!("{r:?}")).collect();
            return Some(format!(
                "The deletion filter acts on rule {}.{rest}",
                rules.join(", ")
            ));
        }
        (!rest.is_empty()).then(|| format!("The deletion filter does not act.{rest}"))
    }
}

/// Gives every one-segment deletion that can be tested its tail test, or none of them where the condition for the whole grammar fails, and says which.
pub(crate) fn install(
    g: &Grammar,
    prules: &mut [PruleCacheEntry],
    grammar_facts: &GrammarFacts,
) -> DeletionTailReport {
    let mut report = DeletionTailReport::default();
    let run: Vec<usize> = (0..g.prules.len())
        .filter(|&i| {
            matches!(&g.prules[i], PhonRuleDef::Rewrite(r) if !r.lhs.nodes.is_empty()
                && r.subrules.iter().any(|sr| sr.rhs.nodes.is_empty()))
                && g.strata
                    .iter()
                    .any(|s| s.prules.iter().any(|p| p.0 as usize == i))
        })
        .collect();
    let Some(first) = run.first() else {
        return report;
    };
    if !g.phon_features.is_empty() {
        let name = match &g.prules[*first] {
            PhonRuleDef::Rewrite(r) => r.name.clone(),
            PhonRuleDef::Metathesis(r) => r.name.clone(),
        };
        let name = name.unwrap_or_else(|| format!("rule {first}"));
        report.off = Some((name, TailOff::Features));
        return report;
    }
    let mut refused = unproved_rules(g);
    refused.extend(unsound_rules(g));
    if !refused.is_empty() {
        report.switch_off(refused);
        return report;
    }
    let facts = TailFacts::of(g, grammar_facts);
    for i in run {
        let PhonRuleDef::Rewrite(rule) = &g.prules[i] else {
            continue;
        };
        let name = rule.name.clone().unwrap_or_else(|| format!("rule {i}"));
        let PruleCacheEntry::Rewrite(cache) = &mut prules[i] else {
            continue;
        };
        let single = |s: &SubruleCache| s.star.is_some_and(|b| !b.group);
        let test = if !cache.joint.is_empty() || !cache.subrules.iter().any(single) {
            Err(TailOff::Several)
        } else {
            let table = owning_table_for_prule(g, PRuleId(i as u32)).unwrap_or(TableId(0));
            facts.as_ref().map_err(|why| *why).and_then(|facts| {
                DeletionTail::of(facts, g, &g.char_tables[table.0 as usize], rule)
            })
        };
        match test {
            Err(why) => report.everywhere.push((name.clone(), why)),
            Ok(tail) => match tail.refusal() {
                Some(why) => {
                    refused.push((name.clone(), why));
                }
                None => {
                    report.limited.push(name.clone());
                    let tail = Arc::new(tail);
                    for s in cache.subrules.iter_mut().filter(|s| single(s)) {
                        s.tail = Some(tail.clone());
                    }
                }
            },
        }
    }
    // One rule's test relies on what another restores, so one refusal is the grammar's.
    if !refused.is_empty() {
        report.switch_off(refused);
        for p in prules {
            if let PruleCacheEntry::Rewrite(r) = p {
                r.subrules.iter_mut().for_each(|s| s.tail = None);
            }
        }
    }
    report
}

/// What the grammar's morphology puts at the right of a segment.
pub(crate) struct TailFacts {
    /// Segments a root, a prefix or the inner side of a circumfix holds: what follows them is not limited.
    free: CdBits,
    /// What each suffix allomorph adds, with the use of its rule (`SuffixOrder::uses`).
    suffixes: Vec<(Vec<u32>, usize)>,
    order: SuffixOrder,
    /// A compound's second member stands to the right of its head.
    head_after_root: bool,
    /// Non-head exits for head-final compounds that allow affixation.
    non_head_exits: Vec<NonHeadExit>,
    /// Bytes the tail tests built so far hold.
    held: std::cell::Cell<usize>,
}

impl TailFacts {
    pub(crate) fn of(g: &Grammar, grammar_facts: &GrammarFacts) -> Result<TailFacts, TailOff> {
        if !grammar_facts.same_stratum_table() {
            return Err(TailOff::NotFollowed);
        }
        let mut free = CdBits::empty();
        for a in g.entries.iter().flat_map(|e| &e.allomorphs) {
            if a.is_pattern {
                return Err(TailOff::NotFollowed);
            }
            segments_of(&a.shape)
                .ok_or(TailOff::NotFollowed)?
                .into_iter()
                .for_each(|cd| free.insert(cd));
        }
        let mut added: Vec<Vec<Vec<u32>>> = vec![Vec::new(); g.mrules.len()];
        let mut bare = vec![false; g.mrules.len()];
        let mut head_after_root = false;
        for (i, r) in g.mrules.iter().enumerate() {
            let allomorphs = match r {
                MorphRuleDef::AffixProcess(d) => &d.allomorphs,
                MorphRuleDef::Realizational(d) => &d.allomorphs,
                MorphRuleDef::Compounding(d) => {
                    for sr in &d.subrules {
                        head_after_root |= second_member_last(sr).ok_or(TailOff::NotFollowed)?;
                    }
                    bare[i] = true;
                    continue;
                }
            };
            let afs = grammar_facts.rule_affixes(MRuleId(i as u32));
            for (a, af) in allomorphs.iter().zip(afs) {
                if !af.is_ordered {
                    return Err(TailOff::NotFollowed);
                }
                let (before, after) = edges(a).ok_or(TailOff::NotFollowed)?;
                before.into_iter().for_each(|cd| free.insert(cd));
                if after.is_empty() {
                    bare[i] = true;
                } else {
                    added[i].push(after);
                }
            }
        }
        let order = SuffixOrder::of(
            g,
            |r| (!added[r.0 as usize].is_empty(), bare[r.0 as usize]),
            head_after_root,
        )
        .ok_or(TailOff::TooLarge)?;
        let non_head_exits = if head_after_root {
            Vec::new()
        } else {
            non_head_exits(g, &order)
        };
        let mut suffixes: Vec<(Vec<u32>, usize)> = Vec::new();
        for (u, one) in order.uses.iter().enumerate() {
            suffixes.extend(added[one.rule.0 as usize].iter().map(|s| (s.clone(), u)));
        }
        suffixes.sort();
        suffixes.dedup();
        Ok(TailFacts {
            free,
            suffixes,
            order,
            head_after_root,
            non_head_exits,
            held: std::cell::Cell::new(0),
        })
    }
}

/// The segments of a spelling; `None` when a node names no one segment.
fn segments_of(text: &SegmentedText) -> Option<Vec<u32>> {
    text.shape
        .interior()
        .filter(|(_, kind, _, _)| *kind == NodeKind::Segment)
        .map(|(_, _, cd, _)| (cd != pg_shape::NO_CHAR_DEF).then_some(cd))
        .collect()
}

/// What an allomorph adds before and after its base; `None` when it does more than add at the edges of an unchanged base.
fn edges(a: &AffixAllomorphDef) -> Option<(Vec<u32>, Vec<u32>)> {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    let mut copied = 0usize;
    for action in &a.rhs {
        match action {
            OutputAction::Copy(PartRef::Input(i)) if *i as usize == copied && after.is_empty() => {
                copied += 1;
            }
            OutputAction::InsertSegments { shape, .. } => {
                let to = if copied == 0 { &mut before } else { &mut after };
                to.extend(segments_of(shape)?);
            }
            _ => return None,
        }
    }
    (copied == a.lhs.len()).then_some((before, after))
}

/// Whether a compound puts any of its second member after its head; `None` when it does more than put the two unchanged members side by side.
fn second_member_last(sr: &CompoundingSubruleDef) -> Option<bool> {
    let (mut heads, mut others, mut last) = (0usize, 0usize, false);
    for action in &sr.rhs {
        match action {
            OutputAction::Copy(PartRef::Head(i)) if *i as usize == heads => heads += 1,
            OutputAction::Copy(PartRef::NonHead(i)) if *i as usize == others => {
                others += 1;
                last |= heads > 0;
            }
            OutputAction::InsertSegments { shape, .. } if segments_of(shape)?.is_empty() => {}
            _ => return None,
        }
    }
    (heads == sr.head_lhs.len() && others == sr.non_head_lhs.len()).then_some(last)
}

/// The tail test of one deletion subrule: which of the segments it can have deleted fit at a gap.
///
/// An automaton that reads the word from its end leftwards against whole suffixes, with what the rules before the deletion can have done to them. A segment that only suffixes hold is a trigger. Most rules that change a tail read one to their right, so such a rule counts only where the suffixes just read complete its right environment. Left environments are ignored, and wherever it is not certain the change is allowed.
#[derive(Clone, Debug)]
pub(crate) struct DeletionTail {
    /// Spellings the restored segment can have (see [`DeletionTail::of`]) whose place is not limited.
    free: CdBits,
    /// The spellings whose place is limited.
    limited: CdBits,
    /// What a root outside the grammar must not hold for this test to be right.
    triggers: CdBits,
    states: Vec<State>,
    arcs: Vec<Step>,
    /// The char def sets the arcs read; the first is empty and stands for reading nothing.
    sets: Vec<CdBits>,
    /// States injected at every gap for a root following a suffix.
    anywhere: Vec<u32>,
    /// Whether another rule turns a segment into one this deletion, or one with no environment, takes.
    made: bool,
    /// Whether a rule up to this deletion looks across a run of segments it changes.
    own_run: bool,
}

#[derive(Clone, Debug)]
struct State {
    /// Where this state's arcs end; they start where the previous state's end.
    arcs_end: u32,
    /// The limited spellings that can stand to the left (index into the sets).
    fits: u32,
}

#[derive(Copy, Clone, Debug)]
struct Step {
    /// Index of the set of char defs read, or `NOTHING` or `DROPPED`, whose sets are empty.
    reads: u32,
    to: u32,
}

/// One node of a rule's right environment, or of its target.
struct Item {
    ids: CdBits,
    optional: bool,
    repeats: bool,
}

/// One subrule of a rule that runs before the deletion.
struct Sub {
    rule: usize,
    /// The trigger it reads and what lies between, nearest the trigger first and the target's nodes last; `None` when it reads no trigger.
    right: Option<(CdBits, Vec<Item>)>,
    /// How many of those items are the target's.
    target: usize,
    inserted: CdBits,
}

/// What the subrules that can apply at a place do to a segment there.
struct Changes {
    /// Per spelling: the char defs it can read as once the rules have run.
    becomes: Vec<CdBits>,
    /// Spellings some rule can have deleted, so a tail may lack them.
    lost: CdBits,
    /// Char defs some rule can have inserted, so a tail may hold them with no spelling behind.
    gained: CdBits,
}

/// What is known right of a place: how far each subrule's right environment is read.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
struct Known {
    right: Vec<(u16, u16)>,
}

/// What one subrule can remove and insert.
#[derive(Default)]
struct Effect<'n> {
    removed: Vec<&'n PatternNode>,
    inserted: CdBits,
}

fn meets(a: &CdBits, b: &CdBits) -> bool {
    a.intersect(b).count() > 0
}

/// Feature values per feature; a segment meets it when it shares a value on every feature.
type Lanes = Vec<u64>;

/// The segments of the table, and the closures over rules run in order.
struct Spellings<'a> {
    g: &'a Grammar,
    table: &'a CharDefTable,
    segments: Vec<(u32, &'a [u64])>,
}

impl<'a> Spellings<'a> {
    fn add_meeting(&self, bx: &[u64], into: &mut CdBits) {
        for (id, l) in &self.segments {
            if bx
                .iter()
                .enumerate()
                .all(|(f, x)| l.get(f).is_none_or(|y| x & y != 0))
            {
                into.insert(*id);
            }
        }
    }

    fn lanes_of(&self, node: &PatternNode) -> Lanes {
        let mut b = node_full_lanes(self.g, self.table, node);
        b.truncate(self.g.phon_features.len());
        b
    }

    /// The segments a rule node can stand for.
    fn members(&self, node: &PatternNode) -> CdBits {
        let mut ids = CdBits::empty();
        if !self.g.phon_features.is_empty() {
            self.add_meeting(&self.lanes_of(node), &mut ids);
            return ids;
        }
        // Without features a rule matches and writes spellings.
        match node {
            PatternNode::CharDef(cd) => ids.insert(cd.0),
            _ => match segment_class_members(self.g, node) {
                Some(listed) => listed.iter().for_each(|cd| ids.insert(cd.0)),
                None => self.segments.iter().for_each(|(id, _)| ids.insert(*id)),
            },
        }
        ids
    }

    /// Every spelling that `rules`, run in order with their environments ignored, can turn into a segment `node` stands for.
    fn origins(&self, node: &PatternNode, rules: &[&RewriteRuleDef]) -> Option<CdBits> {
        if self.g.phon_features.is_empty() {
            let mut ids = self.members(node);
            for r in rules.iter().rev() {
                self.add_sources(r, &mut ids)?;
            }
            return Some(ids);
        }
        let mut boxes = vec![self.lanes_of(node)];
        for r in rules.iter().rev() {
            preimages(self.g, self.table, r, &mut boxes)?;
        }
        let mut ids = CdBits::empty();
        boxes.iter().for_each(|b| self.add_meeting(b, &mut ids));
        Some(ids)
    }

    /// Segments a rule deletes where neither side has to read a segment.
    fn deleted_freely(&self, g: &Grammar) -> CdBits {
        let mut ids = CdBits::empty();
        let free = |p: &Option<Pattern>| {
            p.iter().flat_map(|p| &p.nodes).all(|n| {
                matches!(self.plain(n), Some(None))
                    || matches!(
                        n,
                        PatternNode::Quantifier { min: 0, .. } | PatternNode::Anchor(_)
                    )
            })
        };
        let segments = |p: &Pattern| {
            p.nodes
                .iter()
                .filter(|n| !matches!(self.plain(n), Some(None)))
                .count()
        };
        for p in &g.prules {
            let PhonRuleDef::Rewrite(r) = p else { continue };
            if r.subrules.iter().any(|s| {
                segments(&s.rhs) < segments(&r.lhs) && free(&s.left_env) && free(&s.right_env)
            }) {
                for n in &r.lhs.nodes {
                    if !matches!(self.plain(n), Some(None)) {
                        ids.add(&self.members(n));
                    }
                }
            }
        }
        ids
    }

    /// Whether `r` has an environment with a part that can repeat and can hold what `r` rewrites.
    fn looks_across_what_it_changes(&self, r: &RewriteRuleDef) -> bool {
        let mut targets = CdBits::empty();
        for n in &r.lhs.nodes {
            targets.add(&self.members(n));
        }
        r.subrules
            .iter()
            .flat_map(|s| s.left_env.iter().chain(&s.right_env))
            .flat_map(|p| &p.nodes)
            .any(|n| match n {
                PatternNode::Quantifier { max, children, .. } if *max != Some(1) => {
                    children.iter().any(|c| meets(&self.members(c), &targets))
                }
                _ => false,
            })
    }

    /// Without features: adds every spelling rewrite `r` can turn into one of `ids`, however often it applies.
    fn add_sources(&self, r: &RewriteRuleDef, ids: &mut CdBits) -> Option<()> {
        let from = r
            .lhs
            .nodes
            .iter()
            .map(|n| self.plain(n))
            .collect::<Option<Vec<_>>>()?;
        loop {
            let before = ids.count();
            for sr in &r.subrules {
                let paired = sr.rhs.nodes.len() == from.len();
                for (j, o) in sr.rhs.nodes.iter().enumerate() {
                    let Some(o) = self.plain(o)? else { continue };
                    if self.members(o).intersect(ids).count() == 0 {
                        continue;
                    }
                    for (_, n) in from.iter().enumerate().filter(|(i, _)| !paired || *i == j) {
                        if let Some(n) = n {
                            self.each(&self.members(n), |x| ids.insert(x));
                        }
                    }
                }
            }
            if ids.count() == before {
                return Some(());
            }
        }
    }

    /// What subrule `sr` of `r` can take out of a word and put into it; one that keeps the number of segments only changes them.
    fn effect<'n>(&self, r: &'n RewriteRuleDef, sr: &'n RewriteSubruleDef) -> Option<Effect<'n>> {
        let read = |p: &'n pg_grammar_model::model::Pattern| {
            p.nodes
                .iter()
                .map(|n| self.plain(n))
                .collect::<Option<Vec<_>>>()
        };
        let (lhs, rhs) = (read(&r.lhs)?, read(&sr.rhs)?);
        let mut effect = Effect::default();
        let (ins, outs) = (lhs.iter().flatten().count(), rhs.iter().flatten().count());
        if outs < ins || lhs.len() != rhs.len() {
            effect.removed.extend(lhs.iter().flatten());
        }
        if outs > ins || lhs.len() != rhs.len() && !rhs.is_empty() {
            for n in rhs.iter().flatten() {
                let ids = self.members(n);
                // It puts in something no spelling names, which a later rule may turn into anything.
                if ids.count() == 0 {
                    return None;
                }
                effect.inserted.add(&ids);
            }
        }
        Some(effect)
    }

    /// Reads subrule `sr` of `r`; `before` are the rules up to `r`, itself included: a rule can read what it wrote.
    fn sub(
        &self,
        rule: usize,
        r: &RewriteRuleDef,
        sr: &RewriteSubruleDef,
        before: &[&RewriteRuleDef],
        free: &CdBits,
    ) -> Option<Sub> {
        // Without its boundaries; a boundary stands anywhere.
        let mut target = Vec::new();
        for n in r.lhs.nodes.iter().rev() {
            if let Some(n) = self.plain(n)? {
                target.push(self.origins(n, before)?);
            }
        }
        let mut items = Vec::new();
        let mut right = None;
        'env: for n in sr.right_env.iter().flat_map(|p| &p.nodes) {
            match n {
                PatternNode::Quantifier { min, max, children } => {
                    let [child] = &children[..] else { break };
                    let Some(child) = self.plain(child) else {
                        break;
                    };
                    let Some(child) = child else { continue };
                    let ids = self.origins(child, before)?;
                    let copies = max.unwrap_or((*min).max(1));
                    if copies as usize > MAX_COPIES {
                        break 'env;
                    }
                    for i in 0..copies {
                        items.push(Item {
                            ids: ids.clone(),
                            optional: i >= *min,
                            repeats: max.is_none(),
                        });
                    }
                }
                _ => match self.plain(n) {
                    None => break,
                    Some(None) => {}
                    Some(Some(n)) => {
                        let ids = self.origins(n, before)?;
                        if ids.count() > 0 && !meets(&ids, free) {
                            right = Some(ids);
                            break;
                        }
                        items.push(Item {
                            ids,
                            optional: false,
                            repeats: false,
                        });
                    }
                },
            }
        }
        items.reverse();
        let count = target.len();
        items.extend(target.into_iter().map(|ids| Item {
            ids,
            optional: false,
            repeats: false,
        }));
        Some(Sub {
            rule,
            right: right.map(|ids| (ids, items)),
            target: count,
            inserted: self.effect(r, sr)?.inserted,
        })
    }

    /// What the subrules of `rules` that `applies` names, counted over all of them, do together.
    fn changes(&self, rules: &[&RewriteRuleDef], applies: &[bool]) -> Option<Changes> {
        let mut applies = applies.iter();
        let rules: Vec<RewriteRuleDef> = rules
            .iter()
            .filter_map(|r| {
                let kept: Vec<_> = r
                    .subrules
                    .iter()
                    .filter(|_| applies.next().copied().unwrap_or(true))
                    .cloned()
                    .collect();
                (!kept.is_empty()).then(|| RewriteRuleDef {
                    subrules: kept,
                    ..(*r).clone()
                })
            })
            .collect();
        let rules: Vec<&RewriteRuleDef> = rules.iter().collect();
        let mut c = Changes {
            becomes: vec![CdBits::empty(); self.table.len()],
            lost: CdBits::empty(),
            gained: CdBits::empty(),
        };
        let mut inserted = CdBits::empty();
        for (i, r) in rules.iter().enumerate() {
            for sr in &r.subrules {
                let effect = self.effect(r, sr)?;
                for n in &effect.removed {
                    c.lost.add(&self.origins(n, &rules[..=i])?);
                }
                inserted.add(&effect.inserted);
            }
        }
        for (y, _) in &self.segments {
            let from = self.origins(&PatternNode::CharDef(CharDefId(*y)), &rules)?;
            self.each(&from, |x| c.becomes[x as usize].insert(*y));
            // A later rule can turn an inserted segment into another.
            if meets(&from, &inserted) {
                c.gained.insert(*y);
            }
        }
        Some(c)
    }

    fn each(&self, ids: &CdBits, mut f: impl FnMut(u32)) {
        for (id, _) in self.segments.iter().filter(|(id, _)| ids.contains(*id)) {
            f(*id);
        }
    }

    /// The node of a pattern when it is a plain segment or class: `Some(None)` for a boundary, `None` for anything else.
    fn plain<'n>(&self, node: &'n PatternNode) -> Option<Option<&'n PatternNode>> {
        match node {
            PatternNode::Context(_) => Some(Some(node)),
            PatternNode::CharDef(cd) => {
                Some((self.table.get(*cd).kind() == CharDefKind::Segment).then_some(node))
            }
            _ => None,
        }
    }
}

impl DeletionTail {
    /// The test of `rule`'s one-segment deletion, or why there is none.
    pub(crate) fn of(
        facts: &TailFacts,
        g: &Grammar,
        table: &CharDefTable,
        rule: &RewriteRuleDef,
    ) -> Result<DeletionTail, TailOff> {
        let id = g
            .prules
            .iter()
            .position(|p| matches!(p, PhonRuleDef::Rewrite(r) if std::ptr::eq(r, rule)))
            .ok_or(TailOff::NotFollowed)?;
        let last = g
            .strata
            .iter()
            .rposition(|s| s.prules.iter().any(|p| p.0 as usize == id))
            .ok_or(TailOff::NotFollowed)?;
        let last_pos = g.strata[last]
            .prules
            .iter()
            .rposition(|p| p.0 as usize == id)
            .ok_or(TailOff::NotFollowed)?;
        if !std::ptr::eq(&g.char_tables[g.strata[last].table.0 as usize], table) {
            return Err(TailOff::NotFollowed);
        }
        let at = Spellings {
            g,
            table,
            segments: table
                .iter()
                .filter(|(_, cd)| cd.kind() == CharDefKind::Segment)
                .map(|(id, cd)| (id.0, cd.feature_lanes()))
                .collect(),
        };
        let bits = |b: &CdBits| -> Vec<u32> {
            at.segments
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| b.contains(*id))
                .collect()
        };
        // Every rule that can run before the deletion does, whatever its stratum, and where each stratum's rules start.
        let mut before: Vec<&RewriteRuleDef> = Vec::new();
        let mut entry = CdBits::empty();
        for (i, s) in g.strata[..=last].iter().enumerate() {
            let start = before.len();
            for (pos, p) in s.prules.iter().enumerate() {
                let PhonRuleDef::Rewrite(r) = &g.prules[p.0 as usize] else {
                    return Err(TailOff::NotFollowed);
                };
                if p.0 as usize == id {
                    // Without features a restored segment keeps the spelling it was deleted with, and the rules undone after it rewrite that; with them it is pinned to the spellings it can have entered the stratum with.
                    let run = if g.phon_features.is_empty() {
                        before.len()
                    } else {
                        start
                    };
                    let ids = at
                        .origins(&rule.lhs.nodes[0], &before[run..])
                        .ok_or(TailOff::NotFollowed)?;
                    bits(&ids).into_iter().for_each(|x| entry.insert(x));
                    if i == last && pos == last_pos {
                        break;
                    }
                }
                before.push(r);
            }
        }
        before.push(rule);
        let mut started_as = vec![CdBits::empty(); table.len()];
        // Cheap way out first: every spelling the deletion can take is one a root or prefix holds.
        for y in bits(&entry) {
            started_as[y as usize] = at
                .origins(&PatternNode::CharDef(CharDefId(y)), &before)
                .ok_or(TailOff::NotFollowed)?;
        }
        let limited: Vec<u32> = bits(&entry)
            .into_iter()
            .filter(|y| {
                bits(&started_as[*y as usize])
                    .iter()
                    .all(|x| !facts.free.contains(*x))
            })
            .collect();
        if limited.is_empty() {
            return Err(TailOff::HeldElsewhere);
        }
        let mut limits = CdBits::empty();
        limited.iter().for_each(|y| limits.insert(*y));
        let mut builder = Builder::new(&at, facts, &before).ok_or(TailOff::NotFollowed)?;
        for y in &limited {
            builder.triggers.add(&started_as[*y as usize]);
        }
        // A rule can insert the segment the deletion takes, anywhere.
        let everything = builder.everything().ok_or(TailOff::NotFollowed)?;
        if meets(&limits, &everything.gained) {
            return Err(TailOff::HeldElsewhere);
        }
        // Undoing everywhere can cover a segment such a rule made with the optional node another deletion left.
        let mut watched = limits.clone();
        watched.add(&at.deleted_freely(g));
        let made = everything.becomes.iter().enumerate().any(|(x, to)| {
            let mut other = CdBits::empty();
            for y in bits(to).into_iter().filter(|y| *y as usize != x) {
                other.insert(y);
            }
            meets(&watched, &other)
        });
        let own_run = before.iter().any(|r| at.looks_across_what_it_changes(r));
        let mut free = CdBits::empty();
        for y in bits(&entry) {
            if !limits.contains(y) {
                free.insert(y);
            }
        }
        let mut tail = DeletionTail {
            free,
            limited: limits,
            triggers: builder.triggers.clone(),
            states: Vec::new(),
            arcs: Vec::new(),
            sets: vec![CdBits::empty(), CdBits::empty()],
            anywhere: Vec::new(),
            made,
            own_run,
        };
        builder.build(&limited, &started_as, &mut tail)?;
        let held = facts.held.get() + tail.bytes();
        if held > MAX_BYTES {
            return Err(TailOff::TooLarge);
        }
        facts.held.set(held);
        Ok(tail)
    }

    /// Merges the states no word tells apart.
    fn merge_alike(&mut self) {
        let mut class: Vec<u32> = self.states.iter().map(|s| s.fits).collect();
        let mut count = 0;
        let mut first = Vec::new();
        loop {
            let mut found: HashMap<(u32, Vec<(u32, u32)>), u32> = HashMap::default();
            first.clear();
            let next: Vec<u32> = (0..self.states.len())
                .map(|t| {
                    let mut arcs: Vec<(u32, u32)> = self
                        .arcs_of(t)
                        .iter()
                        .map(|a| (a.reads, class[a.to as usize]))
                        // Reading nothing and staying put.
                        .filter(|a| *a != (NOTHING, class[t]))
                        .collect();
                    arcs.sort_unstable();
                    arcs.dedup();
                    let n = found.len() as u32;
                    *found.entry((class[t], arcs)).or_insert_with(|| {
                        first.push(t);
                        n
                    })
                })
                .collect();
            class = next;
            if first.len() == count {
                break;
            }
            count = first.len();
        }
        let (mut states, mut arcs) = (Vec::with_capacity(count), Vec::new());
        for (c, &t) in first.iter().enumerate() {
            let mut own: Vec<(u32, u32)> = self
                .arcs_of(t)
                .iter()
                .map(|a| (a.reads, class[a.to as usize]))
                .filter(|a| *a != (NOTHING, c as u32))
                .collect();
            own.sort_unstable();
            own.dedup();
            arcs.extend(own.into_iter().map(|(reads, to)| Step { reads, to }));
            states.push(State {
                arcs_end: arcs.len() as u32,
                fits: self.states[t].fits,
            });
        }
        for s in &mut self.anywhere {
            *s = class[*s as usize];
        }
        self.anywhere.sort_unstable();
        self.anywhere.dedup();
        // The first state stays first: it is the first of its class.
        self.states = states;
        self.arcs = arcs;
    }

    fn bytes(&self) -> usize {
        std::mem::size_of_val(&self.states[..])
            + std::mem::size_of_val(&self.arcs[..])
            + std::mem::size_of_val(&self.sets[..])
            + std::mem::size_of_val(&self.anywhere[..])
            + self.sets.iter().map(CdBits::heap_bytes).sum::<usize>()
    }

    /// The condition under which this test is not to be trusted, for the whole grammar.
    pub(crate) fn refusal(&self) -> Option<TailOff> {
        match (self.made, self.own_run) {
            (true, _) => Some(TailOff::MadeByRule),
            (false, true) => Some(TailOff::ChangesItsOwnRun),
            _ => None,
        }
    }

    /// Whether a root outside the grammar holds a segment this test takes to stand in suffixes only.
    pub(crate) fn limits_any(&self, held: &CdBits) -> bool {
        meets(&self.triggers, held)
    }

    fn arcs_of(&self, t: usize) -> &[Step] {
        let start = t.checked_sub(1).map_or(0, |p| self.states[p].arcs_end);
        &self.arcs[start as usize..self.states[t].arcs_end as usize]
    }

    /// The states one node further left; `meeting` says which sets that node meets, and `arcs` counts the arcs looked at.
    fn read(&self, from: &Bits, meeting: &[bool], arcs: &mut usize) -> Bits {
        let mut to = Bits::of(self.states.len());
        for t in from.iter() {
            let out = self.arcs_of(t);
            *arcs += out.len();
            for arc in out.iter().filter(|a| meeting[a.reads as usize]) {
                to.insert(arc.to as usize);
            }
        }
        to
    }

    /// Gives every state the arcs and spellings of the states it reaches by reading nothing, so each arc left reads a segment. A gap where several segments were dropped so gets the spellings of all of them, and the one star it is given (`star_set`) stands for them in any order and number.
    fn read_only(&mut self) {
        let mut index: HashMap<CdBits, u32> = HashMap::default();
        let mut sets = Vec::new();
        let mut set = |ids: CdBits| {
            *index.entry(ids).or_insert_with_key(|ids| {
                sets.push(ids.clone());
                sets.len() as u32 - 1
            })
        };
        set(CdBits::empty());
        let (mut states, mut arcs) = (Vec::with_capacity(self.states.len()), Vec::new());
        for t in 0..self.states.len() {
            let mut near = vec![t as u32];
            let mut fits = CdBits::empty();
            let mut reads: BTreeMap<u32, CdBits> = BTreeMap::new();
            let mut i = 0;
            while i < near.len() {
                let u = near[i] as usize;
                i += 1;
                fits.add(&self.sets[self.states[u].fits as usize]);
                for arc in self.arcs_of(u) {
                    if arc.reads > DROPPED {
                        reads
                            .entry(arc.to)
                            .or_insert_with(CdBits::empty)
                            .add(&self.sets[arc.reads as usize]);
                    } else if !near.contains(&arc.to) {
                        near.push(arc.to);
                    }
                }
            }
            for (to, ids) in reads {
                arcs.push(Step {
                    reads: set(ids),
                    to,
                });
            }
            states.push(State {
                arcs_end: arcs.len() as u32,
                fits: set(fits),
            });
        }
        self.states = states;
        self.arcs = arcs;
        self.sets = sets;
    }

    /// Per gap `i` (before node `i`), the spellings that can have stood there given everything to its right.
    pub(in crate::rewrite) fn fits(&self, table: &CharDefTable, nodes: &[MutNode]) -> Vec<CdBits> {
        let live: Vec<(usize, &MutNode, CdBits)> = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.kind == NodeKind::Segment && !n.deleted)
            .map(|(i, n)| {
                let reads = table.iter().filter(|(id, cd)| {
                    n.contains_strrep(id.0)
                        && (n.char_def == id.0
                            || n.lanes
                                .iter()
                                .zip(cd.feature_lanes())
                                .all(|(a, b)| a & b != 0))
                });
                (i, n, CdBits::from_ids(reads.map(|(id, _)| id.0)))
            })
            .collect();
        let end = live.len();
        let mut at = vec![self.free.clone(); end + 1];
        let mut now = Bits::of(self.states.len());
        now.insert(0);
        let mut meeting = vec![false; self.sets.len()];
        for j in (0..=end).rev() {
            for &state in &self.anywhere {
                now.insert(state as usize);
            }
            let node = j.checked_sub(1).map(|i| &live[i]);
            if let Some((_, _, reads)) = node {
                for (m, set) in meeting.iter_mut().zip(&self.sets) {
                    *m = meets(reads, set);
                }
            }
            let mut arcs = 0;
            let mut next = self.read(&now, &meeting, &mut arcs);
            if node.is_some_and(|(_, n, _)| n.iterative) {
                while now.add(&next) {
                    next = self.read(&now, &meeting, &mut arcs);
                }
            }
            if !(0..=arcs / ARCS_PER_STEP).all(|_| pg_fst::work::consume()) {
                // Out of budget: the caller stops anyway.
                at.iter_mut().for_each(|ids| ids.add(&self.limited));
                break;
            }
            for t in now.iter() {
                at[j].add(&self.sets[self.states[t].fits as usize]);
            }
            if node.is_some_and(|(_, n, _)| n.optional) {
                next.add(&now);
            }
            now = next;
        }
        let mut j = 0;
        (0..=nodes.len())
            .map(|i| {
                while j < end && live[j].0 < i {
                    j += 1;
                }
                at[j].clone()
            })
            .collect()
    }
}

/// Compiles the suffixes and the rules before a deletion into a [`DeletionTail`].
struct Builder<'a, 'b> {
    at: &'b Spellings<'a>,
    facts: &'b TailFacts,
    before: &'b [&'b RewriteRuleDef],
    subs: Vec<Sub>,
    /// Per rule: the spellings it or a rule before it can have deleted.
    gone: Vec<CdBits>,
    triggers: CdBits,
    places: HashMap<Vec<bool>, Rc<Changes>>,
}

impl<'a, 'b> Builder<'a, 'b> {
    fn new(
        at: &'b Spellings<'a>,
        facts: &'b TailFacts,
        before: &'b [&'b RewriteRuleDef],
    ) -> Option<Self> {
        let (mut subs, mut gone, mut inserted) = (Vec::new(), Vec::new(), CdBits::empty());
        let mut so_far = CdBits::empty();
        for (i, r) in before.iter().enumerate() {
            for sr in &r.subrules {
                let sub = at.sub(i, r, sr, &before[..=i], &facts.free)?;
                inserted.add(&sub.inserted);
                subs.push(sub);
                for n in &at.effect(r, sr)?.removed {
                    so_far.add(&at.origins(n, &before[..=i])?);
                }
            }
            gone.push(so_far.clone());
        }
        let mut triggers = CdBits::empty();
        for s in &mut subs {
            // A trigger some rule can insert may stand anywhere.
            if s.right
                .as_ref()
                .is_some_and(|(ids, _)| meets(ids, &inserted))
            {
                s.right = None;
            }
            if let Some((ids, _)) = &s.right {
                triggers.add(ids);
            }
        }
        Some(Builder {
            at,
            facts,
            before,
            subs,
            gone,
            triggers,
            places: HashMap::default(),
        })
    }

    fn everything(&self) -> Option<Changes> {
        self.at.changes(self.before, &vec![true; self.subs.len()])
    }

    /// Whether subrule `s` can change the segment read next, or insert one before it, `p` items into its right environment.
    fn in_reach(&self, s: u16, p: u16) -> bool {
        let s = &self.subs[s as usize];
        let (_, items) = s.right.as_ref().expect("only subrules that read a trigger");
        p as usize >= items.len() - s.target
    }

    fn applies(&self, known: &Known) -> Vec<bool> {
        let mut a: Vec<bool> = self.subs.iter().map(|s| s.right.is_none()).collect();
        for &(s, p) in &known.right {
            a[s as usize] |= self.in_reach(s, p);
        }
        a
    }

    /// What `rule` or one before it can have inserted here.
    fn inserted_before(&self, rule: usize, applies: &[bool]) -> CdBits {
        let mut ids = CdBits::empty();
        for (s, _) in self
            .subs
            .iter()
            .zip(applies)
            .filter(|(s, a)| **a && s.rule <= rule)
        {
            ids.add(&s.inserted);
        }
        ids
    }

    /// Adds every item that can be skipped here: an optional one, or one an inserted segment can stand for.
    fn close(&self, known: &mut Known) {
        loop {
            let applies = self.applies(known);
            let mut more = Vec::new();
            for &(s, p) in &known.right {
                let sub = &self.subs[s as usize];
                let (_, items) = sub.right.as_ref().expect("reads a trigger");
                let Some(item) = items.get(p as usize) else {
                    continue;
                };
                let next = (s, p + 1);
                if (item.optional || meets(&item.ids, &self.inserted_before(sub.rule, &applies)))
                    && !known.right.contains(&next)
                    && !more.contains(&next)
                {
                    more.push(next);
                }
            }
            if more.is_empty() {
                break;
            }
            known.right.extend(more);
        }
        known.right.sort_unstable();
        known.right.dedup();
    }

    /// What is known left of a segment spelled `x`, which `gone` says is no longer in the word.
    fn step(&self, known: &Known, x: u32, gone: bool) -> Known {
        let mut to = Known::default();
        for &(s, p) in &known.right {
            let sub = &self.subs[s as usize];
            let (_, items) = sub.right.as_ref().expect("reads a trigger");
            if let Some(item) = items.get(p as usize).filter(|i| i.ids.contains(x)) {
                to.right.push((s, p + 1));
                if item.repeats {
                    to.right.push((s, p));
                }
            }
            // It may have gone before this rule ran.
            if gone && self.gone[sub.rule].contains(x) {
                to.right.push((s, p));
            }
        }
        for (s, sub) in self.subs.iter().enumerate() {
            if sub.right.as_ref().is_some_and(|(ids, _)| ids.contains(x)) {
                to.right.push((s as u16, 0));
            }
        }
        // Past its last item a subrule has nothing left to read.
        to.right.retain(|&(s, p)| {
            let sub = &self.subs[s as usize];
            sub.target == 0 || (p as usize) < sub.right.as_ref().map_or(0, |r| r.1.len())
        });
        self.close(&mut to);
        to
    }

    fn place(&mut self, applies: &[bool]) -> Option<Rc<Changes>> {
        if let Some(p) = self.places.get(applies) {
            return Some(p.clone());
        }
        let place = Rc::new(self.at.changes(self.before, applies)?);
        self.places.insert(applies.to_vec(), place.clone());
        Some(place)
    }

    fn build(
        &mut self,
        limited: &[u32],
        started_as: &[CdBits],
        out: &mut DeletionTail,
    ) -> Result<(), TailOff> {
        let order = &self.facts.order;
        let trie = Trie::of(&self.facts.suffixes, order.uses.len());
        let root = 0;
        let mut sets: HashMap<Vec<u32>, u32> = HashMap::default();
        sets.insert(Vec::new(), NOTHING);
        let segments: Vec<u32> = self.at.segments.iter().map(|(id, _)| *id).collect();
        let mut set = |ids: &CdBits, out: &mut DeletionTail| -> u32 {
            let key: Vec<u32> = segments
                .iter()
                .copied()
                .filter(|x| ids.contains(*x))
                .collect();
            *sets.entry(key).or_insert_with(|| {
                out.sets.push(ids.clone());
                out.sets.len() as u32 - 1
            })
        };
        // Which suffix uses the one being read can still be, and any non-head exit restricting `order.inside`.
        type Reading = (u32, Known, Bits, Option<u16>);
        let mut found: HashMap<Reading, u32> = HashMap::default();
        let mut todo: Vec<Reading> = Vec::new();
        let mut state = |t: u32,
                         known: Known,
                         uses: &Bits,
                         cap: Option<u16>,
                         todo: &mut Vec<Reading>|
         -> Result<u32, TailOff> {
            let uses = uses.meet(&trie.nodes[t as usize].below);
            let key = (t, known, uses, cap);
            if let Some(&existing) = found.get(&key) {
                return Ok(existing);
            }
            if found.len() >= MAX_STATES {
                return Err(TailOff::TooLarge);
            }
            let next = found.len() as u32;
            todo.push(key.clone());
            found.insert(key, next);
            Ok(next)
        };
        let every = trie.nodes[0].below.clone();
        state(root, Known::default(), &every, None, &mut todo)?;
        if self.facts.head_after_root || !self.facts.non_head_exits.is_empty() {
            // Anything can have been read.
            let mut all = Known::default();
            for (s, sub) in self.subs.iter().enumerate() {
                if let Some((_, items)) = &sub.right {
                    let s16 = u16::try_from(s).map_err(|_| TailOff::TooLarge)?;
                    let most = items.len() + usize::from(sub.target == 0);
                    for p in 0..most {
                        let p16 = u16::try_from(p).map_err(|_| TailOff::TooLarge)?;
                        all.right.push((s16, p16));
                    }
                }
            }
            if self.facts.head_after_root {
                out.anywhere
                    .push(state(root, all, &every, None, &mut todo)?);
            } else {
                for (k, exit) in self.facts.non_head_exits.iter().enumerate() {
                    let start = exit.outermost.meet(&every);
                    if start.is_empty() {
                        continue;
                    }
                    let cap = u16::try_from(k).map_err(|_| TailOff::TooLarge)?;
                    out.anywhere
                        .push(state(root, all.clone(), &start, Some(cap), &mut todo)?);
                }
            }
        }
        let mut i = 0;
        while i < todo.len() {
            let (t, known, uses, cap) = todo[i].clone();
            i += 1;
            let applies = self.applies(&known);
            let changes = self.place(&applies).ok_or(TailOff::NotFollowed)?;
            let node = &trie.nodes[t as usize];
            let mut arcs = Vec::new();
            let allow = cap.map(|k| &self.facts.non_head_exits[k as usize].allowed);
            // The next suffix inwards is one that can stand directly inside this one.
            let mut inner: Vec<Bits> = Vec::new();
            for u in node.ends.meet(&uses).iter() {
                let next = match allow {
                    Some(allowed) => order.inside[u].meet(allowed),
                    None => order.inside[u].clone(),
                };
                if !next.is_empty() && !inner.contains(&next) {
                    inner.push(next);
                }
            }
            for uses in inner {
                arcs.push((NOTHING, state(root, known.clone(), &uses, cap, &mut todo)?));
            }
            if changes.gained.count() > 0 {
                let mut to = known.clone();
                self.close(&mut to);
                arcs.push((
                    set(&changes.gained, out),
                    state(t, to, &uses, cap, &mut todo)?,
                ));
            }
            let mut fits = CdBits::empty();
            for &(x, child) in &node.next {
                if trie.nodes[child as usize].below.meet(&uses).is_empty() {
                    continue;
                }
                for y in limited {
                    if started_as[*y as usize].contains(x) {
                        fits.insert(*y);
                    }
                }
                let kept = self.step(&known, x, false);
                let becomes = &changes.becomes[x as usize];
                if becomes.count() > 0 {
                    arcs.push((
                        set(becomes, out),
                        state(child, kept, &uses, cap, &mut todo)?,
                    ));
                }
                if changes.lost.contains(x) {
                    let gone = self.step(&known, x, true);
                    let trigger = started_as.iter().any(|s| s.contains(x));
                    let reads = if trigger { DROPPED } else { NOTHING };
                    arcs.push((reads, state(child, gone, &uses, cap, &mut todo)?));
                }
            }
            out.arcs
                .extend(arcs.into_iter().map(|(reads, to)| Step { reads, to }));
            let fits = set(&fits, out);
            out.states.push(State {
                arcs_end: out.arcs.len() as u32,
                fits,
            });
            if out.bytes() > MAX_BUILD_BYTES {
                return Err(TailOff::TooLarge);
            }
        }
        out.merge_alike();
        out.read_only();
        out.merge_alike();
        if out.bytes() > MAX_BYTES {
            return Err(TailOff::TooLarge);
        }
        Ok(())
    }
}
