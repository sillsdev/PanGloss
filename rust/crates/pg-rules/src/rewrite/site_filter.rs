//! Skips a rewrite rule on a shape where no subrule has a place to apply: a left context, a target and a right context that fit side by side.
//!
//! Why no reading is lost. A rule that changes a shape changes it first at a site of the shape as given, so a shape with no site is returned unchanged by every subrule. The one exception is the joint deletion pass, whose restored copies are each other's context, so a rule with joint pairs is never skipped in analysis. The test here accepts every site the matchers accept: it walks the same compiled pattern nodes over the same segment lanes, asks only whether the lanes unify (no matcher accepts a segment that does not), lets any optional segment or boundary be skipped and any star be read again, and ignores variables, defaults, repeat maxima, direction, application mode and the iterative loop's cursor, each of which only narrows what a matcher accepts. Where it cannot say that much (a shape of more than 63 nodes, a synthesis target that is not a row of single segments) it answers that the rule may apply. Metathesis rules never ask.
//!
//! The filter charges what the matcher charges for the same work: one step per call and one each time it tests a node against a constraint, which it does at most once per pair in a call, so a word near the work cap can stop or finish differently with it. A traced or observed parse must see every rule and still spend what an ordinary parse spends, so where the filter would skip it runs the rule with the word's work suspended.

use super::env::EnvFst;
use crate::bridge::{AgreementNode, StrRepMatcher};
use pg_grammar_model::model::{Grammar, PRuleId, TableId};
use pg_shape::{CdSet, EffectiveCdSet, NodeKind, Shape};
use smallvec::{smallvec, SmallVec};
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicU64, Ordering};

/// Test switch; every named engine configuration keeps `On`. The checking mode exists only in builds with debug assertions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiteFilterMode {
    On,
    Off,
    /// Runs every rule the filter would skip and panics if it changed the shape.
    #[cfg(debug_assertions)]
    Check,
}

#[cfg(debug_assertions)]
static CHECKED_SKIPS: AtomicU64 = AtomicU64::new(0);

/// The skips `Check` has confirmed in this process.
#[cfg(debug_assertions)]
pub fn checked_skips() -> u64 {
    CHECKED_SKIPS.load(Ordering::Relaxed)
}

/// A compiled pattern node, its constraint named by number.
enum Node {
    Test(usize),
    Row(Vec<Node>),
    Either(Vec<Node>),
    Repeat(u32, Vec<Node>),
}

/// The pattern nodes of one rule, each distinct constraint numbered once.
#[derive(Default)]
struct Constraints(Vec<Vec<u64>>);

impl Constraints {
    fn test(&mut self, lanes: &Vec<u64>) -> Node {
        let known = self.0.iter().position(|known| known == lanes);
        Node::Test(known.unwrap_or_else(|| {
            self.0.push(lanes.clone());
            self.0.len() - 1
        }))
    }

    fn number(&mut self, nodes: &[AgreementNode]) -> Vec<Node> {
        nodes
            .iter()
            .map(|node| match node {
                AgreementNode::Constraint { lanes, .. } => self.test(lanes),
                AgreementNode::AnyOf { rows, .. } => {
                    Node::Either(rows.iter().map(|lanes| self.test(lanes)).collect())
                }
                AgreementNode::Group(children) => Node::Row(self.number(children)),
                AgreementNode::Alternation(branches) => Node::Either(self.number(branches)),
                AgreementNode::Repeat { min, children, .. } => {
                    Node::Repeat(*min, self.number(children))
                }
            })
            .collect()
    }
}

struct Context {
    nodes: Vec<Node>,
    /// The context reaches the word edge on its far side.
    at_edge: bool,
}

struct Site {
    left: Context,
    target: Vec<Node>,
    right: Context,
}

/// The sites of one rule in one direction of application, one per subrule.
pub(crate) struct SiteFilter {
    constraints: Constraints,
    sites: Vec<Site>,
}

impl SiteFilter {
    pub(crate) fn new<'a>(
        subrules: impl Iterator<Item = (&'a Option<EnvFst>, Vec<AgreementNode>, &'a Option<EnvFst>)>,
    ) -> Self {
        let mut constraints = Constraints::default();
        let mut sites = Vec::new();
        for (left, target, right) in subrules {
            let mut context = |env: &Option<EnvFst>, left: bool| Context {
                nodes: constraints.number(env.as_ref().map_or(&[], |e| e.pattern())),
                at_edge: env
                    .as_ref()
                    .is_some_and(|e| if left { e.anchor_start } else { e.anchor_end }),
            };
            let (left, right) = (context(left, true), context(right, false));
            sites.push(Site {
                left,
                target: constraints.number(&target),
                right,
            });
        }
        SiteFilter { constraints, sites }
    }
}

/// A shape as the filter reads it. A set of nodes or gaps is a bit set: gap `i` lies before node `i`, and gap `len` after the last node.
struct Form<'a> {
    shape: &'a Shape,
    identity: StrRepMatcher,
    constraints: &'a [Vec<u64>],
    /// Nodes a constraint can read: segments, and in synthesis boundaries, which analysis does not see.
    readable: u64,
    /// Nodes a match may step over.
    optional: u64,
    star: u64,
    /// Per constraint, the nodes already tested and the nodes that passed.
    tested: SmallVec<[(u64, u64); 8]>,
    /// The nodes whose matcher input is in `inputs`, at the range in `ranges`.
    converted: u64,
    ranges: [(u32, u32); 64],
    inputs: SmallVec<[u64; 64]>,
    scratch: Vec<u64>,
    /// Set once the work budget stops so the filter halts and lets the rule see the stop.
    stopped: bool,
}

impl Form<'_> {
    /// Adds the gaps reached from `gaps` by stepping over optional nodes: the addition carries each through its run of them.
    fn skip(&self, gaps: u64) -> u64 {
        gaps | (self.optional.wrapping_add(gaps & self.optional) ^ self.optional)
    }

    fn convert(&mut self, i: usize) {
        self.scratch.clear();
        self.scratch.extend_from_slice(self.shape.node_lanes(i));
        let set = match self.shape.node_cd_set(i) {
            EffectiveCdSet::Members(bits) => CdSet::Members(bits.clone()),
            EffectiveCdSet::Singleton(_) | EffectiveCdSet::Unrestricted => CdSet::Unrestricted,
        };
        self.identity
            .input(&mut self.scratch, self.shape.char_def(i), &set);
        let start = self.inputs.len() as u32;
        self.inputs.extend_from_slice(&self.scratch);
        self.ranges[i] = (start, self.inputs.len() as u32);
        self.converted |= 1 << i;
    }

    /// Those of `nodes` that unify with constraint `c`; each pair is tested, and charged, once.
    fn passing(&mut self, c: usize, nodes: u64) -> u64 {
        let nodes = nodes & self.readable;
        let mut todo = nodes & !self.tested[c].0;
        self.tested[c].0 |= todo;
        while todo != 0 {
            let i = todo.trailing_zeros() as usize;
            todo &= todo - 1;
            if !pg_fst::work::consume() {
                self.stopped = true;
                return nodes;
            }
            if self.converted >> i & 1 == 0 {
                self.convert(i);
            }
            let (start, end) = self.ranges[i];
            let input = &self.inputs[start as usize..end as usize];
            let passed = pg_featstruct::flat_unifiable(input, &self.constraints[c]);
            self.tested[c].1 |= u64::from(passed) << i;
        }
        self.tested[c].1 & nodes
    }

    /// The gaps at which a match of `nodes` that starts at a gap of `from` can end.
    fn run(&mut self, nodes: &[Node], from: u64) -> u64 {
        nodes.iter().fold(from, |at, node| self.node(node, at))
    }

    fn node(&mut self, node: &Node, from: u64) -> u64 {
        if self.stopped || from == 0 {
            return 0;
        }
        match node {
            Node::Test(c) => {
                let todo = self.skip(from) & !(1 << self.shape.len());
                let matched = self.passing(*c, todo);
                matched << 1 | matched & self.star
            }
            Node::Row(children) => self.run(children, from),
            // An alternation without branches is read as empty, the looser reading.
            Node::Either(branches) if branches.is_empty() => from,
            Node::Either(branches) => branches
                .iter()
                .fold(0, |ends, branch| ends | self.node(branch, from)),
            Node::Repeat(min, children) => {
                let mut at = (0..(*min).min(64)).fold(from, |at, _| self.run(children, at));
                loop {
                    let next = at | self.run(children, at);
                    if self.stopped || next == at {
                        return at;
                    }
                    at = next;
                }
            }
        }
    }

    fn may_hold(&mut self, site: &Site) -> bool {
        let len = self.shape.len();
        let left = if site.left.at_edge {
            1
        } else {
            u64::MAX >> (63 - len)
        };
        let left = self.run(&site.left.nodes, left);
        let target = self.run(&site.target, left);
        let right = self.run(&site.right.nodes, target);
        if self.stopped {
            return true;
        }
        if site.right.at_edge {
            self.skip(right) >> len & 1 == 1
        } else {
            right != 0
        }
    }
}

fn may_apply(
    g: &Grammar,
    table: TableId,
    filter: &SiteFilter,
    shape: &Shape,
    boundaries: bool,
) -> bool {
    if shape.len() > 63 || !pg_fst::work::consume() {
        return true;
    }
    let (mut readable, mut optional, mut star) = (0u64, 0u64, 0u64);
    for i in 0..shape.len() {
        let flags = shape.flags(i);
        let (read, skippable, repeats) = match shape.kind(i) {
            NodeKind::Segment => (
                true,
                flags.is_optional(),
                flags.is_optional() && flags.is_iterative(),
            ),
            kind => (boundaries && kind == NodeKind::Boundary, true, false),
        };
        readable |= u64::from(read) << i;
        optional |= u64::from(skippable) << i;
        star |= u64::from(repeats) << i;
    }
    let mut form = Form {
        shape,
        identity: StrRepMatcher::identity(g, &g.char_tables[table.0 as usize]),
        constraints: &filter.constraints.0,
        readable,
        optional,
        star,
        tested: smallvec![(0, 0); filter.constraints.0.len()],
        converted: 0,
        ranges: [(0, 0); 64],
        inputs: SmallVec::new(),
        scratch: Vec::new(),
        stopped: false,
    };
    filter.sites.iter().any(|site| form.may_hold(site))
}

/// What the caller does with one application of a rule.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Run,
    Skip,
    /// Run it and hand the outcome to [`confirm`].
    #[cfg(debug_assertions)]
    Confirm,
}

pub(crate) fn verdict(
    mode: SiteFilterMode,
    g: &Grammar,
    table: TableId,
    filter: Option<&SiteFilter>,
    shape: &Shape,
    boundaries: bool,
) -> Verdict {
    let Some(filter) = filter.filter(|_| mode != SiteFilterMode::Off) else {
        return Verdict::Run;
    };
    if may_apply(g, table, filter, shape, boundaries) {
        return Verdict::Run;
    }
    #[cfg(debug_assertions)]
    if mode == SiteFilterMode::Check {
        return Verdict::Confirm;
    }
    Verdict::Skip
}

/// For a traced or observed application: held while the rule runs, it keeps a rule an ordinary parse skips free of charge.
pub(crate) fn suspend_if_skipped(verdict: Verdict) -> Option<pg_fst::work::SuspendedWork> {
    let budget = pg_fst::work::active_budget().filter(|_| verdict == Verdict::Skip)?;
    Some(budget.suspend())
}

/// Under the checking mode, panics when a rule the filter would have skipped changed the shape.
pub(crate) fn confirm(verdict: Verdict, changed: bool, rule: PRuleId, shape: &Shape) {
    #[cfg(debug_assertions)]
    if verdict == Verdict::Confirm {
        assert!(
            !changed,
            "the site filter would have skipped phonological rule {} on a shape it changes: {shape:?}",
            rule.0
        );
        CHECKED_SKIPS.fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(not(debug_assertions))]
    let _ = (verdict, changed, rule, shape);
}
