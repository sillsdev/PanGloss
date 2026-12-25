//! The reverse index of the reference kinds: the entries, rules and phonological rules a class, environment or feature reaches.

use std::collections::BTreeSet;

use pg_featstruct::{FeatId, FeatureStruct, FeatureValue, FsId};
use pg_grammar::model::{
    AffixAllomorphDef, EnvironmentDef, Grammar, MorphRuleDef, MprId, OutputAction, Pattern,
    PatternNode, PhonRuleDef, SimpleContext,
};
use pg_snapshot::InventoryKind;

/// What a reference reaches.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Referrers {
    /// Lexical entries (root and non-head arcs).
    pub entries: BTreeSet<u32>,
    /// Morphological rules (affix arcs, compounding arcs).
    pub rules: BTreeSet<u32>,
    /// Phonological rules; the marked screen follows them always.
    pub phons: BTreeSet<u32>,
    /// An affix template constrains the reference: a template with every slot optional can accept a bare stem that uses none of its rules, so no referrer set bounds the change.
    pub template: bool,
}

/// Source kinds whose rejection may have hidden a reference to a class, environment or feature: a changed object could make a dropped construct valid, which no mark in this grammar names.
const REFERENCE_CARRIERS: &[InventoryKind] = &[
    InventoryKind::Environment,
    InventoryKind::NaturalClass,
    InventoryKind::PhonologicalContext,
    InventoryKind::PhonologicalRule,
    InventoryKind::AffixProcess,
    InventoryKind::Allomorph,
    InventoryKind::CompoundRule,
    InventoryKind::FeatureDefinition,
    InventoryKind::FeatureValue,
    InventoryKind::FeatureStructure,
    InventoryKind::FeatureConstraint,
    InventoryKind::RuleFeature,
    InventoryKind::StemName,
    InventoryKind::Msa,
];

/// Whether a construct that may carry a reference to a class, environment or feature was dropped while this grammar was built.
pub(super) fn references_may_be_lost(g: &Grammar) -> bool {
    !g.skipped_class_members.is_empty()
        || !g.skipped_pattern_nodes.is_empty()
        || !g.skipped_allomorph_parts.is_empty()
        || g.skipped_prules.iter().any(|p| p.status != "disabled")
        || g.rejected_kinds
            .iter()
            .any(|k| REFERENCE_CARRIERS.contains(k))
}

fn pattern_hits(p: &Pattern, hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    nodes_hit(&p.nodes, hit)
}

fn nodes_hit(nodes: &[PatternNode], hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    nodes.iter().any(|n| match n {
        PatternNode::Context(sc) => hit(sc),
        PatternNode::Quantifier { children, .. } => nodes_hit(children, hit),
        PatternNode::CharDef(_) | PatternNode::Segments { .. } | PatternNode::Anchor(_) => false,
    })
}

fn opt_pattern_hits(p: &Option<Pattern>, hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    p.as_ref().is_some_and(|p| pattern_hits(p, hit))
}

fn action_hits(a: &OutputAction, hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    match a {
        OutputAction::Modify(_, sc) | OutputAction::InsertContext(sc) => hit(sc),
        OutputAction::Copy(_) | OutputAction::InsertSegments { .. } => false,
    }
}

fn environment_pattern_hits(e: &EnvironmentDef, hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    opt_pattern_hits(&e.left, hit) || opt_pattern_hits(&e.right, hit)
}

fn affix_allomorph_hits(a: &AffixAllomorphDef, hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    a.environments
        .iter()
        .any(|e| environment_pattern_hits(e, hit))
        || a.lhs.iter().any(|p| pattern_hits(p, hit))
        || a.rhs.iter().any(|r| action_hits(r, hit))
}

fn phon_rule_hits(r: &PhonRuleDef, hit: &dyn Fn(&SimpleContext) -> bool) -> bool {
    match r {
        PhonRuleDef::Rewrite(r) => {
            pattern_hits(&r.lhs, hit)
                || r.subrules.iter().any(|s| {
                    pattern_hits(&s.rhs, hit)
                        || opt_pattern_hits(&s.left_env, hit)
                        || opt_pattern_hits(&s.right_env, hit)
                })
        }
        PhonRuleDef::Metathesis(m) => pattern_hits(&m.pattern, hit),
    }
}

/// Whether two natural classes share a non-empty name, the key environment tokens resolve a class by.
pub(super) fn class_names_collide(g: &Grammar) -> bool {
    let mut seen = BTreeSet::new();
    g.class_names_collide
        || g.natural_classes
            .iter()
            .filter_map(|c| c.name.as_deref())
            .filter(|n| !n.is_empty())
            .any(|n| !seen.insert(n))
}

/// Everything that names a natural class in one of `classes` (indices into `natural_classes`): entry and affix allomorph environments, affix and compounding patterns and outputs, and phonological rules.
pub(super) fn class_referrers(g: &Grammar, classes: &[u32]) -> Referrers {
    let hit = |sc: &SimpleContext| classes.contains(&sc.nat_class.0);
    let mut out = Referrers::default();
    for (i, e) in g.entries.iter().enumerate() {
        if e.allomorphs
            .iter()
            .flat_map(|a| a.environments.iter())
            .any(|env| environment_pattern_hits(env, &hit))
        {
            out.entries.insert(i as u32);
        }
    }
    for (i, r) in g.mrules.iter().enumerate() {
        let hit_here = match r {
            MorphRuleDef::AffixProcess(a) => {
                a.allomorphs.iter().any(|x| affix_allomorph_hits(x, &hit))
            }
            MorphRuleDef::Realizational(a) => {
                a.allomorphs.iter().any(|x| affix_allomorph_hits(x, &hit))
            }
            MorphRuleDef::Compounding(c) => c.subrules.iter().any(|s| {
                s.head_lhs.iter().any(|p| pattern_hits(p, &hit))
                    || s.non_head_lhs.iter().any(|p| pattern_hits(p, &hit))
                    || s.rhs.iter().any(|a| action_hits(a, &hit))
            }),
        };
        if hit_here {
            out.rules.insert(i as u32);
        }
    }
    for (i, r) in g.prules.iter().enumerate() {
        if phon_rule_hits(r, &hit) {
            out.phons.insert(i as u32);
        }
    }
    out
}

fn environment_matches(e: &EnvironmentDef, id: &str) -> bool {
    e.source.as_ref().is_some_and(|s| match &s.guid {
        Some(guid) => guid == id,
        None => s.id.as_deref() == Some(id),
    })
}

/// The owners of every environment object `id` names, and how many environment objects that is.
pub(super) fn environment_referrers(g: &Grammar, id: &str) -> (Referrers, usize) {
    let mut out = Referrers::default();
    let mut matched = 0;
    for (i, e) in g.entries.iter().enumerate() {
        let n = e
            .allomorphs
            .iter()
            .flat_map(|a| a.environments.iter())
            .filter(|env| environment_matches(env, id))
            .count();
        if n > 0 {
            matched += n;
            out.entries.insert(i as u32);
        }
    }
    for (i, r) in g.mrules.iter().enumerate() {
        let Some(allomorphs) = r.affix_allomorphs() else {
            continue;
        };
        let n = allomorphs
            .iter()
            .map(|a| {
                a.environments
                    .iter()
                    .filter(|env| environment_matches(env, id))
                    .count()
                    + a.env_guids.iter().filter(|g| g.as_str() == id).count()
            })
            .sum::<usize>();
        if n > 0 {
            matched += n;
            out.rules.insert(i as u32);
        }
    }
    (out, matched)
}

/// What a feature id names in the grammar's feature systems.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum FeatureKind {
    /// A morphosyntactic-rule (MPR) feature: an exception feature, an inflection class or an entry inflection type.
    Mpr(MprId),
    /// A syntactic feature or one of its values.
    Syntactic(FeatId),
    /// A phonological feature or one of its values: every token set may change.
    Phonological,
    /// A part of speech: refused until the cascade has a category tag.
    Category,
    /// A syntactic feature whose default value the grammar applies to every word.
    Defaulted,
}

pub(super) fn feature_kind(g: &Grammar, id: &str) -> Option<FeatureKind> {
    if let Some(i) = g.mpr_features.iter().position(|f| f.xml_id == id) {
        return MprId::try_from(i).ok().map(FeatureKind::Mpr);
    }
    for (i, f) in g.syn_features.features.iter().enumerate() {
        let feat = FeatId(i as u16);
        if f.xml_id == id {
            return Some(syntactic(g, feat, f));
        }
        if let pg_grammar::model::SynFeatureKind::Symbolic { symbols, .. } = &f.kind {
            if symbols.iter().any(|(sid, _)| sid == id) {
                return Some(if feat == g.syn_features.pos {
                    FeatureKind::Category
                } else {
                    syntactic(g, feat, f)
                });
            }
        }
    }
    let phon = &g.phon_features;
    for flat in (0..phon.len()).map(|i| pg_grammar::featsys::FlatIndex(i as u32)) {
        if phon.feature_xml_id(flat) == id || phon.symbol_index(flat, id).is_some() {
            return Some(FeatureKind::Phonological);
        }
    }
    None
}

fn syntactic(g: &Grammar, feat: FeatId, f: &pg_grammar::model::SynFeature) -> FeatureKind {
    if feat == g.syn_features.pos {
        return FeatureKind::Category;
    }
    match &f.kind {
        pg_grammar::model::SynFeatureKind::Symbolic {
            default_symbol: Some(_),
            ..
        } => FeatureKind::Defaulted,
        _ => FeatureKind::Syntactic(feat),
    }
}

pub(super) fn mentions(fs: &FeatureStruct, feat: FeatId) -> bool {
    fs.entries().iter().any(|(f, v)| {
        *f == feat
            || match v {
                FeatureValue::Complex(inner) => mentions(inner, feat),
                FeatureValue::Symbolic(_) => false,
            }
    })
}

/// Every holder of an MPR set: entries, affix allomorphs, compounding rules and their subrules, and phonological subrules.
pub(super) fn mpr_referrers(g: &Grammar, feature: MprId) -> Referrers {
    let mut out = Referrers::default();
    for (i, e) in g.entries.iter().enumerate() {
        if e.mpr.contains(feature) {
            out.entries.insert(i as u32);
        }
    }
    for (i, r) in g.mrules.iter().enumerate() {
        let hit = match r {
            MorphRuleDef::AffixProcess(a) => a.allomorphs.iter().any(|x| affix_mpr(x, feature)),
            MorphRuleDef::Realizational(a) => a.allomorphs.iter().any(|x| affix_mpr(x, feature)),
            MorphRuleDef::Compounding(c) => {
                c.head_prod_restrictions_mpr.contains(feature)
                    || c.non_head_prod_restrictions_mpr.contains(feature)
                    || c.output_prod_restrictions_mpr.contains(feature)
                    || c.subrules.iter().any(|s| {
                        s.required_mpr.contains(feature)
                            || s.excluded_mpr.contains(feature)
                            || s.out_mpr.contains(feature)
                    })
            }
        };
        if hit {
            out.rules.insert(i as u32);
        }
    }
    for (i, r) in g.prules.iter().enumerate() {
        if let PhonRuleDef::Rewrite(r) = r {
            if r.subrules
                .iter()
                .any(|s| s.required_mpr.contains(feature) || s.excluded_mpr.contains(feature))
            {
                out.phons.insert(i as u32);
            }
        }
    }
    out
}

fn affix_mpr(a: &AffixAllomorphDef, feature: MprId) -> bool {
    a.required_mpr.contains(feature)
        || a.excluded_mpr.contains(feature)
        || a.out_mpr.contains(feature)
}

/// Whether a compounding rule's non-head requirement (or an allowed affix rule of a flagged
/// compounding rule) names `feat`, so deleting it widens the rule's non-head set unseen by the
/// Baseline.
#[cfg(test)]
pub(crate) fn non_head_names(g: &Grammar, feat: FeatId) -> bool {
    non_head_names_inner(g, feat)
}

#[cfg(not(test))]
pub(super) fn non_head_names(g: &Grammar, feat: FeatId) -> bool {
    non_head_names_inner(g, feat)
}

fn non_head_names_inner(g: &Grammar, feat: FeatId) -> bool {
    g.mrules.iter().enumerate().any(|(i, r)| {
        let MorphRuleDef::Compounding(c) = r else {
            return false;
        };
        if mentions(g.fs_interner.get(c.non_head_required_syn_fs), feat) {
            return true;
        }
        if !c.inflect_before_compounding && !c.derive_before_compounding {
            return false;
        }
        super::super::lex::strata_listing(g, pg_grammar::model::MRuleId(i as u32))
            .into_iter()
            .any(|si| {
                pg_rules::morph::affixed_non_head::allowed_rule_ids(
                    g,
                    c,
                    pg_grammar::model::StratumId(si as u8),
                )
                .into_iter()
                .any(|aff_id| {
                    matches!(
                        &g.mrules[aff_id.0 as usize],
                        MorphRuleDef::AffixProcess(def)
                            if mentions(g.fs_interner.get(def.required_syn_fs), feat)
                                || mentions(g.fs_interner.get(def.out_syn_fs), feat)
                    )
                })
            })
    })
}

/// Whether a requirement that gates which roots can head a compound rule names `feat`: an affix, realizational or head requirement (recursively).
pub(super) fn gate_names(g: &Grammar, feat: FeatId) -> bool {
    g.mrules.iter().any(|r| {
        let fs = match r {
            MorphRuleDef::AffixProcess(a) => a.required_syn_fs,
            MorphRuleDef::Realizational(a) => a.required_syn_fs,
            MorphRuleDef::Compounding(c) => c.head_required_syn_fs,
        };
        mentions(g.fs_interner.get(fs), feat)
    })
}

/// Every holder of a syntactic feature structure: entries, affix and compounding rules and their allomorphs, stem names (through the entries and rules that name them) and templates.
pub(super) fn syntactic_referrers(g: &Grammar, feat: FeatId) -> Referrers {
    let in_fs = |fs: FsId| mentions(g.fs_interner.get(fs), feat);
    let mut out = Referrers::default();
    let stem_names: BTreeSet<u32> = g
        .stem_names
        .iter()
        .enumerate()
        .filter(|(_, s)| s.regions.iter().any(|&r| in_fs(r)))
        .map(|(i, _)| i as u32)
        .collect();
    for (i, e) in g.entries.iter().enumerate() {
        if in_fs(e.syn_fs)
            || e.allomorphs
                .iter()
                .any(|a| a.stem_name.is_some_and(|s| stem_names.contains(&s.0)))
        {
            out.entries.insert(i as u32);
        }
    }
    for (i, r) in g.mrules.iter().enumerate() {
        let hit = match r {
            MorphRuleDef::AffixProcess(a) => {
                in_fs(a.required_syn_fs)
                    || in_fs(a.out_syn_fs)
                    || a.obligatory_features.contains(&feat)
                    || a.required_stem_name
                        .is_some_and(|s| stem_names.contains(&s.0))
                    || a.allomorphs.iter().any(|x| in_fs(x.required_syn_fs))
            }
            MorphRuleDef::Realizational(a) => {
                in_fs(a.required_syn_fs)
                    || in_fs(a.real_fs)
                    || a.allomorphs.iter().any(|x| in_fs(x.required_syn_fs))
            }
            MorphRuleDef::Compounding(c) => {
                in_fs(c.head_required_syn_fs)
                    || in_fs(c.non_head_required_syn_fs)
                    || in_fs(c.out_syn_fs)
                    || c.obligatory_features.contains(&feat)
            }
        };
        if hit {
            out.rules.insert(i as u32);
        }
    }
    out.template = g.templates.iter().any(|t| in_fs(t.required_syn_fs));
    out
}
