//! The alpha-variable environment refusal.

use super::*;

/// FST emission cannot preserve alpha bindings across environment traversal.
pub const ALPHA_ENVIRONMENT_REFUSAL: &str = "alpha-variable environments are not represented by FST backends; use the full morphological parser";

/// Shared representability decision used by each FST compiler and its capability envelope.
pub fn alpha_environment_refusal(g: &Grammar) -> bool {
    let has_alpha = |pattern: &Option<pg_grammar::model::Pattern>| {
        pattern
            .as_ref()
            .is_some_and(|p| crate::lower::nodes_contain_alpha_context(&p.nodes))
    };
    let environment_has_alpha =
        |env: &pg_grammar::model::EnvironmentDef| has_alpha(&env.left) || has_alpha(&env.right);
    g.prules.iter().any(|rule| match rule {
        PhonRuleDef::Rewrite(rule) => rule
            .subrules
            .iter()
            .any(|s| has_alpha(&s.left_env) || has_alpha(&s.right_env)),
        PhonRuleDef::Metathesis(_) => false,
    }) || g
        .entries
        .iter()
        .flat_map(|entry| &entry.allomorphs)
        .any(|a| a.environments.iter().any(&environment_has_alpha))
        || g.mrules
            .iter()
            .filter_map(|rule| rule.affix_allomorphs())
            .flatten()
            .any(|a| a.environments.iter().any(&environment_has_alpha))
}

pub(super) fn alpha_environment_emit_refusal(g: &Grammar) -> EmitResult {
    EmitResult {
        lexc_source: String::new(),
        report: EmitReport {
            uncovered: Vec::new(),
            counts: EmitCounts {
                entries: g.entries.len(),
                rules: g.mrules.len(),
                ..Default::default()
            },
            tier: FomaTier::CannotRepresent {
                reason: ALPHA_ENVIRONMENT_REFUSAL.to_owned(),
            },
            enum_budget_exceeded: None,
            closure_refusal: None,
            closure_evidence: None,
        },
    }
}
