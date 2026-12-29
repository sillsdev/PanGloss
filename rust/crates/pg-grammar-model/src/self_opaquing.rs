//! The one `RewriteSubruleDef::self_opaquing` computation, called by both `pg_grammar::load` and `pg_grammar::compile`.

use pg_shape::{NodeKind, NO_CHAR_DEF};

use crate::chardef::{CharDef, CharDefId, CharDefKind, CharDefTable};
use crate::featsys::{FlatIndex, PhonFeatureSystem};
use crate::model::{
    NaturalClass, NaturalClassKind, Pattern, PatternNode, RewriteMode, SimpleContext, TableId,
    VarId,
};

/// Which segments carry their spelling as the feature C# calls `StrRep` (`CharacterDefinitionTable.Add` adds it to a segment built without a feature struct), which differs by loader.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum SpellingFeature {
    /// C# `XmlLanguageLoader`: every segment of a grammar that declares no phonological feature, and none otherwise.
    NoFeaturesDeclared,
    /// FieldWorks `HCLoader`: each segment whose phoneme has no feature values, whatever the grammar declares.
    FeaturelessSegments,
}

/// What the precheck reads besides the rule's own patterns.
#[derive(Copy, Clone)]
pub struct Inventory<'a> {
    pub phon: &'a PhonFeatureSystem,
    /// Every character definition table; a `<Segments>` node names its own.
    pub tables: &'a [CharDefTable],
    /// The table the rule's literal segments and segment classes belong to.
    pub table: TableId,
    pub natural_classes: &'a [NaturalClass],
    pub spelling: SpellingFeature,
}

/// C# `AnalysisRewriteRule`'s self-opaquing precheck. See `RewriteSubruleDef::self_opaquing`'s doc for the per-kind dispatch this implements.
pub fn compute_self_opaquing(
    inventory: Inventory,
    mode: RewriteMode,
    lhs: &Pattern,
    rhs: &Pattern,
    left_env: Option<&Pattern>,
    right_env: Option<&Pattern>,
) -> bool {
    if mode != RewriteMode::Simultaneous {
        return false;
    }
    // C# tests the equal count first (AnalysisRewriteRule.cs:47, before 78), so an empty lhs and rhs is a feature rule with no constraint, not an epenthesis.
    if lhs.nodes.len() != rhs.nodes.len() {
        // Epenthesis: unconditional whenever Simultaneous, no unifiability precheck. Narrow/Expansion: irrelevant field, this kind's analysis is always unconditionally Simultaneous+Deletion regardless of rule.mode.
        return lhs.nodes.is_empty();
    }
    // Feature: self-opaquing iff some RHS segment constraint is not unifiable with every segment constraint of either environment.
    rhs.nodes
        .iter()
        .filter_map(|node| inventory.constraint(node))
        .any(|output| {
            [left_env, right_env]
                .into_iter()
                .flatten()
                .any(|env| !inventory.all_unifiable(&output, &env.nodes))
        })
}

/// The feature struct of one segment-typed constraint, as far as `IsUnifiable` can tell two of them apart. Pinned by `self_opaquing/tests.rs`.
struct Constraint<'a> {
    /// Phonological features with a fixed value.
    values: Vec<(usize, u64)>,
    /// Phonological features bound to an alpha variable, as `(feature, variable, agrees)`.
    alphas: Vec<(usize, VarId, bool)>,
    /// The `StrRep` values; `None` where the struct has no `StrRep`.
    spellings: Option<Vec<&'a str>>,
}

impl Constraint<'_> {
    /// C# `FeatureStruct.IsUnifiable` without bindings: only a feature both sides have can conflict. A variable unifies with any fixed value, and with a variable only of the same name and polarity (`SimpleFeatureValue.IsUnifiableImpl`).
    fn unifiable(&self, other: &Constraint) -> bool {
        let values = self.values.iter().all(|&(f, bits)| {
            other
                .values
                .iter()
                .all(|&(g, others)| f != g || bits & others != 0)
        });
        let alphas = self.alphas.iter().all(|&(f, var, plus)| {
            other
                .alphas
                .iter()
                .all(|&(g, v, p)| f != g || (var, plus) == (v, p))
        });
        let spellings = match (&self.spellings, &other.spellings) {
            (Some(mine), Some(theirs)) => mine.iter().any(|s| theirs.contains(s)),
            _ => true,
        };
        values && alphas && spellings
    }
}

impl<'a> Inventory<'a> {
    /// `IsUnifiable(rhsConstraint, environment)`: every segment constraint at any depth of `nodes` must be unifiable with `output`.
    fn all_unifiable(&self, output: &Constraint, nodes: &[PatternNode]) -> bool {
        nodes.iter().all(|node| match node {
            PatternNode::Quantifier { children, .. } => self.all_unifiable(output, children),
            PatternNode::Segments { table, shape } => shape
                .shape
                .interior()
                .filter(|&(_, kind, cd, _)| kind == NodeKind::Segment && cd != NO_CHAR_DEF)
                .all(|(_, _, cd, _)| output.unifiable(&self.segment(*table, CharDefId(cd)))),
            _ => self
                .constraint(node)
                .is_none_or(|context| output.unifiable(&context)),
        })
    }

    /// The segment constraint one literal or class node stands for. `None` for a boundary or anchor, which C# skips by type, and for a group.
    fn constraint(&self, node: &PatternNode) -> Option<Constraint<'a>> {
        match node {
            PatternNode::CharDef(cd) => (self.definition(self.table, *cd).kind()
                == CharDefKind::Segment)
                .then(|| self.segment(self.table, *cd)),
            PatternNode::Context(context) => self.class(context),
            _ => None,
        }
    }

    fn definition(&self, table: TableId, cd: CharDefId) -> &'a CharDef {
        self.tables[table.0 as usize].get(cd)
    }

    /// The spellings a segment definition carries as `StrRep`, if it carries the feature.
    fn spellings(&self, definition: &'a CharDef) -> Option<&'a [String]> {
        let carries = match self.spelling {
            SpellingFeature::NoFeaturesDeclared => self.phon.is_empty(),
            SpellingFeature::FeaturelessSegments => !definition.has_authored_features(),
        };
        carries.then(|| definition.representations_nfd())
    }

    fn segment(&self, table: TableId, cd: CharDefId) -> Constraint<'a> {
        let definition = self.definition(table, cd);
        Constraint {
            values: self.pinned(definition.feature_lanes().iter().copied()),
            alphas: Vec::new(),
            spellings: self
                .spellings(definition)
                .map(|reps| reps.iter().map(String::as_str).collect()),
        }
    }

    /// The lanes that say something: a full mask unifies with anything.
    fn pinned(&self, lanes: impl Iterator<Item = u64>) -> Vec<(usize, u64)> {
        lanes
            .take(self.phon.len())
            .enumerate()
            .filter(|&(f, bits)| bits != self.phon.mask(FlatIndex(f as u32)))
            .collect()
    }

    /// A class's struct with the context's alpha variables replacing its values (C# `SimpleContext`). A segment class is the union of its members, which keeps a feature only where every member has it (`SegmentNaturalClass`); an empty one has no type and constrains nothing.
    fn class(&self, context: &SimpleContext) -> Option<Constraint<'a>> {
        let (values, spellings) = match &self.natural_classes[context.nat_class.0 as usize].kind {
            NaturalClassKind::Feature(pairs) | NaturalClassKind::SharedFeatures { pairs, .. } => (
                pairs
                    .iter()
                    .map(|(f, bits)| (f.0 as usize, bits.0))
                    .collect(),
                None,
            ),
            NaturalClassKind::Segments(segments) => {
                if segments.is_empty() {
                    return None;
                }
                let members = || segments.iter().map(|&cd| self.definition(self.table, cd));
                let union = (0..self.phon.len())
                    .map(|f| members().fold(0, |acc, cd| acc | cd.feature_lanes()[f]));
                let spellings = members()
                    .map(|cd| self.spellings(cd))
                    .collect::<Option<Vec<_>>>()
                    .map(|reps| reps.into_iter().flatten().map(String::as_str).collect());
                (self.pinned(union), spellings)
            }
        };
        let mut constraint = Constraint {
            values,
            alphas: Vec::new(),
            spellings,
        };
        for alpha in &context.vars {
            let f = alpha.feature.0 as usize;
            constraint.values.retain(|&(g, _)| g != f);
            constraint.alphas.retain(|&(g, _, _)| g != f);
            constraint.alphas.push((f, alpha.var, alpha.plus));
        }
        Some(constraint)
    }
}

#[cfg(test)]
mod tests;
