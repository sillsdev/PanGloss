//! Phonological rules: rewrite rules placed on the stratum `NotOnClitics` selects. Unsupported active rules produce fatal conversion issues rather than silently changing the cascade.

use pg_grammar_model::self_opaquing::{compute_self_opaquing, Inventory, SpellingFeature};
use pg_snapshot::phonology::{PhonContext, PhonologicalRule, RewriteRhs, RewriteRule};
use pg_snapshot::ImportWarningCode;
use pg_snapshot::{InventoryKey, InventoryKind, IssueClass, Snapshot};

use crate::model::{
    AlphaVar, AnchorSide, Dir, MetathesisRuleDef, PRuleId, Pattern, PatternNode, PhonRuleDef,
    RewriteMode, RewriteRuleDef, RewriteSubruleDef, SimpleContext, TableId, VarTable,
};
use crate::GrammarError;

use super::ctx::Ctx;
use super::roles;

/// Greek-letter alpha-variable names, in assignment order (`HCLoader.VariableNames`).
const VAR_NAMES: [&str; 24] = [
    "\u{3b1}", "\u{3b2}", "\u{3b3}", "\u{3b4}", "\u{3b5}", "\u{3b6}", "\u{3b7}", "\u{3b8}",
    "\u{3b9}", "\u{3ba}", "\u{3bb}", "\u{3bc}", "\u{3bd}", "\u{3be}", "\u{3bf}", "\u{3c0}",
    "\u{3c1}", "\u{3c3}", "\u{3c4}", "\u{3c5}", "\u{3c6}", "\u{3c7}", "\u{3c8}", "\u{3c9}",
];

/// All phonological-rule definitions, plus which of them run on the Morphology vs. Clitics stratum.
type RuleBuild = (
    Vec<PhonRuleDef>,
    Vec<PRuleId>,
    Vec<PRuleId>,
    Vec<pg_grammar_model::model::SkippedPhonRule>,
);

pub(crate) fn build(snapshot: &Snapshot, ctx: &Ctx) -> Result<RuleBuild, GrammarError> {
    let mut prules = Vec::new();
    let mut morphology_prules = Vec::new();
    let mut clitic_prules = Vec::new();
    let mut skipped = Vec::new();

    // `m_notOnClitics` (default true) -> rules run on the morphophonemic (Morphology) stratum; `false` -> the clitic stratum.
    let on_morphology = snapshot.morphology.parser_parameters.not_on_clitics;

    for rule in &snapshot.phonology.rules {
        match rule {
            PhonologicalRule::Rewrite(r) => {
                let key = InventoryKey::object(InventoryKind::PhonologicalRule, r.guid.clone());
                ctx.considered(key.clone());
                ctx.selected(key.clone());
                let built = build_rewrite_rule(r, snapshot, ctx);
                report_dropped_nodes(
                    ctx,
                    pg_snapshot::FwClass::PhRegularRule,
                    &r.guid,
                    built.is_ok(),
                );
                match built {
                    Ok(def) => {
                        let id = PRuleId(prules.len() as u32);
                        prules.push(PhonRuleDef::Rewrite(def));
                        if on_morphology {
                            morphology_prules.push(id);
                        } else {
                            clitic_prules.push(id);
                        }
                        ctx.represented(key);
                    }
                    Err(e) => {
                        skipped.push(pg_grammar_model::model::SkippedPhonRule {
                            guid: r.guid.to_string(),
                            name: Some(r.name.clone()).filter(|n| !n.is_empty()),
                            kind: "rewrite",
                            status: "not_compiled",
                            reason: e.to_string(),
                        });
                        ctx.refuse(
                            key,
                            ImportWarningCode::RuleBuildFailed,
                            IssueClass::UnrepresentableForHc,
                            format!("phonological rule {:?}: {e}; skipped", r.guid),
                        )
                    }
                }
            }
            PhonologicalRule::Metathesis(r) => {
                let key = InventoryKey::object(InventoryKind::PhonologicalRule, r.guid.clone());
                // `HCLoader` loads a metathesis rule only when both switch indices are set.
                if r.left_switch_index == -1 || r.right_switch_index == -1 {
                    skipped.push(pg_grammar_model::model::SkippedPhonRule {
                        guid: r.guid.to_string(),
                        name: Some(r.name.clone()).filter(|n| !n.is_empty()),
                        kind: "metathesis",
                        status: "disabled",
                        reason:
                            "a metathesis rule with an unset switch index is not loaded (HCLoader)"
                                .to_string(),
                    });
                    ctx.not_considered(
                        key,
                        pg_snapshot::LoadReasonCode::ConversionIssue(
                            "metathesisSwitchUnset".to_string(),
                        ),
                    );
                    continue;
                }
                ctx.considered(key.clone());
                ctx.selected(key.clone());
                let built = build_metathesis_rule(r, ctx);
                report_dropped_nodes(
                    ctx,
                    pg_snapshot::FwClass::PhMetathesisRule,
                    &r.guid,
                    built.is_ok(),
                );
                match built {
                    Ok(def) => {
                        let id = PRuleId(prules.len() as u32);
                        prules.push(PhonRuleDef::Metathesis(def));
                        if on_morphology {
                            morphology_prules.push(id);
                        } else {
                            clitic_prules.push(id);
                        }
                        ctx.represented(key);
                    }
                    Err(e) => {
                        skipped.push(pg_grammar_model::model::SkippedPhonRule {
                            guid: r.guid.to_string(),
                            name: Some(r.name.clone()).filter(|n| !n.is_empty()),
                            kind: "metathesis",
                            status: "not_compiled",
                            reason: e.to_string(),
                        });
                        ctx.refuse(
                            key,
                            ImportWarningCode::RuleBuildFailed,
                            IssueClass::UnrepresentableForHc,
                            format!("metathesis rule {:?}: {e}; skipped", r.guid),
                        )
                    }
                }
            }
        }
    }

    Ok((prules, morphology_prules, clitic_prules, skipped))
}

pub(crate) fn record_unreferenced_feature_constraints(snapshot: &Snapshot, ctx: &Ctx) {
    if ctx.is_lean() {
        return;
    }
    for constraint in &snapshot.phonology.feature_constraints {
        let key = InventoryKey::object(InventoryKind::FeatureConstraint, constraint.guid.clone());
        if ctx.has_load_decision(&key) {
            continue;
        }
        ctx.considered(key.clone());
        ctx.not_considered(key, pg_snapshot::LoadReasonCode::Unreferenced);
    }
}

fn dir_mode(d: pg_snapshot::phonology::RuleDirection) -> (Dir, RewriteMode) {
    use pg_snapshot::phonology::RuleDirection as D;
    match d {
        D::LeftToRight => (Dir::LeftToRight, RewriteMode::Iterative),
        D::RightToLeft => (Dir::RightToLeft, RewriteMode::Iterative),
        D::Simultaneous => (Dir::LeftToRight, RewriteMode::Simultaneous),
    }
}

fn build_var_table(guids: &[String], snapshot: &Snapshot, ctx: &Ctx) -> VarTable {
    let mut vars = Vec::new();
    for (i, g) in guids.iter().enumerate() {
        let key = InventoryKey::object(InventoryKind::FeatureConstraint, g.clone());
        ctx.considered(key.clone());
        ctx.selected(key.clone());
        let Some(fc) = snapshot
            .phonology
            .feature_constraints
            .iter()
            .find(|c| &c.guid == g)
        else {
            ctx.refuse(
                key,
                ImportWarningCode::FeatureConstraintUnresolved,
                IssueClass::InvalidSource,
                format!("feature constraint {g:?} does not resolve"),
            );
            continue;
        };
        let Some(flat) = ctx.phon.flat_index(&fc.feature) else {
            ctx.refuse(
                key,
                ImportWarningCode::FeatureConstraintPhonFeatureUnresolved,
                IssueClass::InvalidSource,
                format!(
                    "feature constraint {g:?}: unknown phonological feature {:?}",
                    fc.feature
                ),
            );
            continue;
        };
        let name = VAR_NAMES.get(i).copied().unwrap_or("?").to_string();
        vars.push((g.clone(), name, flat));
        ctx.represented(key);
    }
    VarTable { vars }
}

fn build_rewrite_rule(
    r: &RewriteRule,
    snapshot: &Snapshot,
    ctx: &Ctx,
) -> Result<RewriteRuleDef, String> {
    let (dir, mode) = dir_mode(r.direction);
    let vars = build_var_table(&r.feature_constraint_variables, snapshot, ctx);

    let mut lhs_nodes = Vec::new();
    for c in &r.structural_description {
        lhs_nodes.extend(phon_context_nodes(c, ctx, &vars)?);
    }
    let lhs = Pattern { nodes: lhs_nodes };

    let mut subrules = Vec::new();
    for rhs in &r.right_hand_sides {
        subrules.push(build_subrule(&r.guid, rhs, &lhs, mode, ctx, &vars)?);
    }

    Ok(RewriteRuleDef {
        xml_id: r.guid.clone(),
        name: Some(r.name.clone()),
        mode,
        dir,
        vars,
        lhs,
        subrules,
    })
}

/// `HCLoader.LoadMetathesisRule`: one pattern node per `StrucDesc` context (a word boundary only sets the anchor), with the context at `RightSwitchIndex` as the engine's `left_switch` (HC's "r" group) and the one at `LeftSwitchIndex` as `right_switch` (HC's "l" group).
fn build_metathesis_rule(
    r: &pg_snapshot::phonology::MetathesisRule,
    ctx: &Ctx,
) -> Result<MetathesisRuleDef, String> {
    let vars = VarTable::default();
    let mut nodes = Vec::new();
    if r.structural_description
        .first()
        .is_some_and(left_is_word_boundary)
    {
        nodes.push(PatternNode::Anchor(AnchorSide::Left));
    }
    // `r.*_switch_index` are StrucDesc positions; `at[i]` is that context's pattern-node index.
    let mut at = Vec::with_capacity(r.structural_description.len());
    for c in &r.structural_description {
        let mut built = phon_context_nodes(c, ctx, &vars)?;
        if built.len() > 1 {
            return Err("a structural-description context built more than one pattern node".into());
        }
        // A switch whose node was dropped loses the whole rule (machine #665); an emptied non-boundary context is always such a drop.
        if built.is_empty() && !matches!(c, PhonContext::WordBoundary) {
            ctx.mark_skip_caused();
        }
        at.push(built.pop().map(|node| {
            nodes.push(node);
            (nodes.len() - 1) as u32
        }));
    }
    if r.structural_description
        .last()
        .is_some_and(right_is_word_boundary)
    {
        nodes.push(PatternNode::Anchor(AnchorSide::Right));
    }
    let switch = |index: i32, which: &str| {
        usize::try_from(index)
            .ok()
            .and_then(|i| at.get(i).copied().flatten())
            .ok_or_else(|| format!("{which} switch index {index} names no pattern element"))
    };
    let left_switch = switch(r.right_switch_index, "right")?;
    let right_switch = switch(r.left_switch_index, "left")?;
    if left_switch == right_switch {
        return Err("both switches name the same element".into());
    }
    let dir = match r.direction {
        pg_snapshot::phonology::RuleDirection::RightToLeft => Dir::RightToLeft,
        _ => Dir::LeftToRight,
    };
    Ok(MetathesisRuleDef {
        xml_id: r.guid.clone(),
        name: Some(r.name.clone()),
        dir,
        pattern: Pattern { nodes },
        left_switch,
        right_switch,
    })
}

fn build_subrule(
    rule_guid: &str,
    rhs: &RewriteRhs,
    lhs: &Pattern,
    mode: RewriteMode,
    ctx: &Ctx,
    vars: &VarTable,
) -> Result<RewriteSubruleDef, String> {
    let required_pos = if rhs.required_parts_of_speech.is_empty() {
        None
    } else {
        Some(
            ctx.pos
                .bits_with_descendants(rhs.required_parts_of_speech.iter().map(String::as_str)),
        )
    };

    let mut required_mpr = crate::model::MprSet::EMPTY;
    for f in &rhs.required_rule_features {
        let attachment = InventoryKey::attachment(
            InventoryKind::RuleFeature,
            rule_guid.to_string(),
            f.clone(),
            roles::REQUIRED,
        );
        let resolved = ctx.mpr.rule_feature(f);
        ctx.record_attachment(
            attachment,
            resolved.is_some(),
            ImportWarningCode::RuleFeatureUnresolved,
            IssueClass::InvalidSource,
            format!("rule feature {f:?} does not resolve"),
        );
        if let Some(s) = resolved {
            required_mpr = required_mpr.union(&s);
        }
    }
    let mut excluded_mpr = crate::model::MprSet::EMPTY;
    for f in &rhs.excluded_rule_features {
        let attachment = InventoryKey::attachment(
            InventoryKind::RuleFeature,
            rule_guid.to_string(),
            f.clone(),
            roles::EXCLUDED,
        );
        let resolved = ctx.mpr.rule_feature(f);
        ctx.record_attachment(
            attachment,
            resolved.is_some(),
            ImportWarningCode::RuleFeatureUnresolved,
            IssueClass::InvalidSource,
            format!("rule feature {f:?} does not resolve"),
        );
        if let Some(s) = resolved {
            excluded_mpr = excluded_mpr.union(&s);
        }
    }

    let mut rhs_nodes = Vec::new();
    for c in &rhs.structural_change {
        rhs_nodes.extend(phon_context_nodes(c, ctx, vars)?);
    }
    let rhs_pattern = Pattern { nodes: rhs_nodes };

    let left_env = match &rhs.left_context {
        None => None,
        Some(c) => {
            let mut nodes = Vec::new();
            if left_is_word_boundary(c) {
                nodes.push(PatternNode::Anchor(AnchorSide::Left));
            }
            nodes.extend(phon_context_nodes(c, ctx, vars)?);
            Some(Pattern { nodes })
        }
    };
    let right_env = match &rhs.right_context {
        None => None,
        Some(c) => {
            let mut nodes = phon_context_nodes(c, ctx, vars)?;
            if right_is_word_boundary(c) {
                nodes.push(PatternNode::Anchor(AnchorSide::Right));
            }
            Some(Pattern { nodes })
        }
    };

    let self_opaquing = compute_self_opaquing(
        Inventory {
            phon: ctx.phon,
            tables: std::slice::from_ref(ctx.table),
            table: TableId(0),
            natural_classes: ctx.natural_class_defs,
            spelling: SpellingFeature::FeaturelessSegments,
        },
        mode,
        lhs,
        &rhs_pattern,
        left_env.as_ref(),
        right_env.as_ref(),
    );

    Ok(RewriteSubruleDef {
        required_pos,
        required_mpr,
        excluded_mpr,
        rhs: rhs_pattern,
        left_env,
        right_env,
        self_opaquing,
    })
}

fn left_is_word_boundary(pc: &PhonContext) -> bool {
    match pc {
        PhonContext::WordBoundary => true,
        PhonContext::Sequence { members } => {
            matches!(members.first(), Some(PhonContext::WordBoundary))
        }
        _ => false,
    }
}

fn right_is_word_boundary(pc: &PhonContext) -> bool {
    match pc {
        PhonContext::WordBoundary => true,
        PhonContext::Sequence { members } => {
            matches!(members.last(), Some(PhonContext::WordBoundary))
        }
        _ => false,
    }
}

/// Reports every node dropped while building the rule `guid`: one warning per node, against the rule. A rule that was itself dropped (`kept` false) reports only that drop, so its nodes are not warned about separately.
fn report_dropped_nodes(ctx: &Ctx, kind: pg_snapshot::FwClass, guid: &str, kept: bool) {
    let dropped = ctx.dropped_nodes.take();
    if !kept {
        return;
    }
    for (index, msg) in dropped.into_iter().enumerate() {
        ctx.note(
            ImportWarningCode::RuleNodeDropped,
            IssueClass::AmbiguousSource,
            pg_snapshot::SourceRef {
                kind,
                id: guid.to_string(),
            },
            format!(
                "phonological rule {guid:?}, dropped node {}: {msg}",
                index + 1
            ),
        );
    }
}

/// A reference that did not resolve drops just its node, whatever the cause: a skipped or unloadable definition, or one that was never defined (HCLoader.cs `LoadPatternNode` 2367-2437 returns false; `LoadRewriteRule` 2074-2145 and `LoadMetathesisRule` 2178-2198 omit it). ADR 0018.
fn unresolved_node(ctx: &Ctx, what: &str, guid: &str) -> Result<Vec<PatternNode>, String> {
    let why = if ctx.is_skipped_reference(guid) {
        "was not loaded"
    } else {
        "does not resolve"
    };
    ctx.dropped_nodes.borrow_mut().push(format!(
        "the pattern node naming {what} {guid:?} is left out because the {what} {why}"
    ));
    Ok(Vec::new())
}

/// `LoadPatternNode`'s recursive dispatch, alpha-variable-aware version used by rewrite rules -- unlike `super::affixes::phon_context_nodes`, since `MoAffixProcess` input carries no variable scope in LCM.
fn phon_context_nodes(
    pc: &PhonContext,
    ctx: &Ctx,
    vars: &VarTable,
) -> Result<Vec<PatternNode>, String> {
    match pc {
        PhonContext::Sequence { members } => {
            let mut out = Vec::new();
            for m in members {
                out.extend(phon_context_nodes(m, ctx, vars)?);
            }
            Ok(out)
        }
        PhonContext::Iteration { min, max, member } => {
            let children = phon_context_nodes(member, ctx, vars)?;
            if children.is_empty() {
                // HCLoader.cs 2380-2386: an iteration over an unloadable member is itself unloadable.
                return Ok(Vec::new());
            }
            Ok(vec![PatternNode::Quantifier {
                min: (*min).max(0) as u32,
                max: if *max < 0 { None } else { Some(*max as u32) },
                children,
            }])
        }
        PhonContext::Segment { phoneme } => match ctx.phoneme_of.get(phoneme).copied() {
            Some(cd) => Ok(vec![PatternNode::CharDef(cd)]),
            None => unresolved_node(ctx, "phoneme", phoneme),
        },
        PhonContext::NaturalClass {
            natural_class,
            plus_variables,
            minus_variables,
        } => {
            let Some(nc) = ctx.natclass_by_guid.get(natural_class).copied() else {
                return unresolved_node(ctx, "natural class", natural_class);
            };
            let mut alpha = Vec::new();
            for g in plus_variables {
                alpha.push(resolve_alpha(g, true, vars)?);
            }
            for g in minus_variables {
                alpha.push(resolve_alpha(g, false, vars)?);
            }
            Ok(vec![PatternNode::Context(SimpleContext {
                nat_class: nc,
                vars: alpha,
            })])
        }
        PhonContext::Boundary { marker } => match ctx.boundary_of.get(marker).copied() {
            Some(cd) => Ok(vec![PatternNode::CharDef(cd)]),
            None => unresolved_node(ctx, "boundary marker", marker),
        },
        PhonContext::WordBoundary => Ok(Vec::new()),
        PhonContext::Variable => Err(
            "PhVariable is only valid inside a MoAffixProcess input, not a rewrite-rule pattern"
                .to_string(),
        ),
    }
}

fn resolve_alpha(guid: &str, plus: bool, vars: &VarTable) -> Result<AlphaVar, String> {
    let var = vars
        .by_xml_id(guid)
        .ok_or_else(|| format!("feature constraint {guid:?} not in this rule's variable scope"))?;
    let feature = vars.vars[var.0 as usize].2;
    Ok(AlphaVar { feature, var, plus })
}
