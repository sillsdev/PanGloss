//! The refusal function: every construct outside W5's feature set is refused by name.
//!
//! A refusal text always starts `not modelled: <construct>` so a caller (and the fuzz gate) can
//! check that the named construct is the one found. Nothing is admitted on a guess: a construct
//! this module cannot classify is refused as `unclassified`.

use pg_cascade::BuildRefused;
use pg_grammar::model::{Grammar, MorphRuleDef, PatternNode, PhonRuleDef};

use super::compound::classify_subrule;
use super::zone::{classify, AlloShape, InteriorKind};

/// Constructs the refusal function names. The first eight are the plan's refused constructs.
pub mod construct {
    pub const FAMILIES: &str = "families with a blockable rule";
    pub const SUPPLIED_ROOTS: &str = "supplied roots";
    pub const CHARACTER_TABLES: &str = "several character tables";
    pub const STEM_EDITING_COMPOUNDING: &str = "stem-editing compounding";
    pub const METATHESIS_MIDDLE_NODE: &str = "metathesis with a middle node";
    pub const OVERLAPPING_FOCUS: &str = "overlapping simultaneous multi-token focus";
    pub const CLASS_MODIFY: &str = "class Modify without feature lanes";
    pub const UNBOUNDED_TRUNCATION: &str = "unbounded truncation";
    pub const REORDERED_UNBOUNDED: &str = "reordered unbounded parts";
    pub const ROOT_CLASS_NODE: &str = "root natural-class node";
    pub const BEFORE_COMPOUNDING: &str = "before-compounding compound-rule option";
    // Outside W5's feature set, not refused for good: later work items build these.
    pub const PHONOLOGY: &str = "phonology rules";
    pub const INTERIOR: &str = "interior affix allomorph";
    pub const PATTERN_ROOT: &str = "pattern root allomorph";
    pub const LAYERS: &str = "layer count";
    pub const PHONOLOGY_SHAPE: &str = "phonology rule shape";
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub construct: &'static str,
    pub detail: String,
}

impl Refusal {
    pub(super) fn new(construct: &'static str, detail: impl Into<String>) -> Self {
        Refusal {
            construct,
            detail: detail.into(),
        }
    }

    pub fn text(&self) -> String {
        format!("not modelled: {}: {}", self.construct, self.detail)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

#[derive(Debug)]
pub enum BuildError {
    Refused(Refusal),
    /// `Refused { ConstructionBudget }` naming the layer or step.
    Budget(BuildRefused),
    /// The accounting check failed: part of the grammar has no layer and no named refusal.
    Accounting(String),
}

impl From<Refusal> for BuildError {
    fn from(r: Refusal) -> Self {
        BuildError::Refused(r)
    }
}

impl From<BuildRefused> for BuildError {
    fn from(r: BuildRefused) -> Self {
        BuildError::Budget(r)
    }
}

impl BuildError {
    /// Why the request, not the grammar, stopped the build; `None` for every other error.
    pub fn interrupted(&self) -> Option<pg_cascade::InterruptReason> {
        match self {
            BuildError::Budget(b) => match b.dim {
                pg_cascade::BuildStop::Cancelled => Some(pg_cascade::InterruptReason::Cancelled),
                pg_cascade::BuildStop::Deadline => Some(pg_cascade::InterruptReason::Deadline),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn text(&self) -> String {
        match self {
            BuildError::Refused(r) => r.text(),
            BuildError::Budget(b) if b.dim.is_interrupt() => {
                format!(
                    "the request stopped the build ({:?}) while building {}",
                    b.dim, b.what
                )
            }
            BuildError::Budget(b) => {
                format!("construction budget: {:?} while building {}", b.dim, b.what)
            }
            BuildError::Accounting(s) => format!("accounting check failed: {s}"),
        }
    }
}

/// The maximum number of layers of one grammar (plan 3.5 `K_layers`).
pub const MAX_LAYERS: usize = 256;

fn rule_label(rule: &MorphRuleDef, index: usize) -> String {
    rule.authored_name()
        .map_or_else(|| format!("mrule {index}"), str::to_string)
}

pub(super) fn unbounded(nodes: &[PatternNode]) -> bool {
    nodes.iter().any(|n| match n {
        PatternNode::Quantifier { max, children, .. } => max.is_none() || unbounded(children),
        _ => false,
    })
}

/// Every construct in `g` outside this backend's feature set, each named; empty when admitted.
pub fn check_all(g: &Grammar, supplied_roots: bool) -> Vec<Refusal> {
    let mut out = Vec::new();
    if supplied_roots {
        out.push(Refusal::new(
            construct::SUPPLIED_ROOTS,
            "the reference morpher has a supplied-root overlay",
        ));
    }
    if g.char_tables.len() != 1 {
        out.push(Refusal::new(
            construct::CHARACTER_TABLES,
            format!("the grammar has {} character tables", g.char_tables.len()),
        ));
        return out;
    }
    if !g.families.is_empty() {
        out.push(Refusal::new(
            construct::FAMILIES,
            "any grammar with families is refused: blocking replaces the word by another family member",
        ));
    }
    for (i, rule) in g.mrules.iter().enumerate() {
        if let MorphRuleDef::Compounding(c) = rule {
            // The cascade's non-heads are bare lexical entries, so a rule that lets its non-head carry affixes (#905) would be answered "no" for words HC parses.
            for (set, option) in [
                (c.inflect_before_compounding, "inflectBeforeCompounding"),
                (c.derive_before_compounding, "deriveBeforeCompounding"),
            ] {
                if set {
                    out.push(Refusal::new(
                        construct::BEFORE_COMPOUNDING,
                        format!(
                            "compounding rule {} sets {option}; its non-head may carry affixes, which this backend does not model",
                            rule_label(rule, i)
                        ),
                    ));
                }
            }
            for (k, sub) in c.subrules.iter().enumerate() {
                if let Err(why) = classify_subrule(sub) {
                    out.push(Refusal::new(
                        construct::STEM_EDITING_COMPOUNDING,
                        format!(
                            "compounding rule {}, subrule {k} edits stem material: {why}",
                            rule_label(rule, i)
                        ),
                    ));
                }
            }
        }
    }
    for pr in &g.prules {
        out.push(match pr {
            PhonRuleDef::Metathesis(m) => {
                let (lo, hi) = (
                    m.left_switch.min(m.right_switch),
                    m.left_switch.max(m.right_switch),
                );
                if hi > lo + 1 {
                    Refusal::new(
                        construct::METATHESIS_MIDDLE_NODE,
                        format!("rule {} has nodes between its switches", m.xml_id),
                    )
                } else {
                    Refusal::new(
                        construct::PHONOLOGY,
                        format!("metathesis rule {}", m.xml_id),
                    )
                }
            }
            PhonRuleDef::Rewrite(r) => match super::phon::rewrite_refusal(g, r) {
                Some(refusal) => refusal,
                None => continue,
            },
        });
    }
    let featureless = g.char_tables[0]
        .iter()
        .all(|(_, cd)| !cd.has_authored_features());
    for (i, rule) in g.mrules.iter().enumerate() {
        let Some(allomorphs) = rule.affix_allomorphs() else {
            continue;
        };
        for (k, a) in allomorphs.iter().enumerate() {
            let AlloShape::Interior(kind) = classify(a) else {
                continue;
            };
            let at = format!("{}, allomorph {k}", rule_label(rule, i));
            if matches!(kind, InteriorKind::Modify | InteriorKind::InsertContext) && featureless {
                out.push(Refusal::new(construct::CLASS_MODIFY, at));
                continue;
            }
            // Recipe T models every other interior shape unless an unbounded part cannot be copied in order.
            if let Some(r) = super::recipe::recipe_refusal(a) {
                out.push(Refusal::new(r.construct, format!("{at}: {}", r.detail)));
            }
        }
    }
    for entry in &g.entries {
        let table = &g.char_tables[0];
        let class_node = entry.allomorphs.iter().any(|a| {
            pg_grammar::segment::segment(table, &a.shape.text).is_err()
                || a.shape.shape.interior().any(|(_, _, cd, _)| cd == u32::MAX)
        });
        if class_node {
            out.push(Refusal::new(
                construct::ROOT_CLASS_NODE,
                format!("entry {}", entry.authored_id),
            ));
        }
        if entry.allomorphs.iter().any(|a| a.is_pattern) {
            out.push(Refusal::new(
                construct::PATTERN_ROOT,
                format!("entry {}", entry.authored_id),
            ));
        }
    }
    if g.strata.len() + 2 > MAX_LAYERS {
        out.push(Refusal::new(
            construct::LAYERS,
            format!("grammar needs {} layers", g.strata.len() + 2),
        ));
    }
    out
}

/// The first refusal of [`check_all`].
pub fn check(g: &Grammar, supplied_roots: bool) -> Result<(), Refusal> {
    check_all(g, supplied_roots)
        .into_iter()
        .next()
        .map_or(Ok(()), Err)
}
