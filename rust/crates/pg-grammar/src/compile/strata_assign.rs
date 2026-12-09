//! Strata assignment: the Morphology, Clitics and Surface strata every compile starts from, reshaped by the `Strata` parser parameter when one is set.

use pg_snapshot::{ImportWarningCode, InventoryKey, IssueClass, Snapshot};

use crate::model::*;

use super::acc::Acc;
use super::ctx::Ctx;
use super::strata;

/// The `Strata` parser parameter, when the project sets one.
pub(super) struct StrataConfig<'a> {
    text: Option<&'a str>,
    key: InventoryKey,
}

impl<'a> StrataConfig<'a> {
    /// Reads the parameter and records it as considered and selected when it is set.
    pub(super) fn select(snapshot: &'a Snapshot, ctx: &Ctx) -> Self {
        let text = snapshot
            .morphology
            .parser_parameters
            .strata
            .as_deref()
            .filter(|s| !s.trim().is_empty());
        let key = InventoryKey::setting(pg_snapshot::InventoryKind::StrataConfiguration, "Strata");
        if text.is_some() {
            ctx.considered(key.clone());
            ctx.selected(key.clone());
        }
        StrataConfig { text, key }
    }
}

/// What each default stratum holds before the `Strata` parameter reshapes them.
pub(super) struct StratumMembers {
    pub table: TableId,
    pub morphology_prules: Vec<PRuleId>,
    pub clitic_prules: Vec<PRuleId>,
    pub morphology_mrules: Vec<MRuleId>,
    pub clitic_mrules: Vec<MRuleId>,
    pub morphology_templates: Vec<TemplateId>,
    pub morphology_entries: Vec<LexEntryId>,
    pub clitic_entries: Vec<LexEntryId>,
}

/// Morphology (unordered), Clitics (unordered), Surface (linear), then reshaped by the `Strata` parser parameter when one is set (`strata::create`).
pub(super) fn assign(
    config: StrataConfig<'_>,
    snapshot: &Snapshot,
    ctx: &Ctx,
    acc: &mut Acc,
    prules: &[PhonRuleDef],
    members: StratumMembers,
) -> Vec<StratumDef> {
    let StratumMembers {
        table,
        morphology_prules,
        clitic_prules,
        morphology_mrules,
        clitic_mrules,
        morphology_templates,
        morphology_entries,
        clitic_entries,
    } = members;
    let mut strata = vec![
        StratumDef {
            name: Some("Morphology".to_string()),
            table,
            mrule_order: MorphRuleOrder::Unordered,
            prules: morphology_prules,
            mrules: morphology_mrules,
            templates: morphology_templates,
            entries: morphology_entries,
        },
        StratumDef {
            name: Some("Clitics".to_string()),
            table,
            mrule_order: MorphRuleOrder::Unordered,
            prules: clitic_prules,
            mrules: clitic_mrules,
            templates: Vec::new(),
            entries: clitic_entries,
        },
        StratumDef {
            name: Some("Surface".to_string()),
            table,
            mrule_order: MorphRuleOrder::Linear,
            prules: Vec::new(),
            mrules: Vec::new(),
            templates: Vec::new(),
            entries: Vec::new(),
        },
    ];
    if let Some(text) = config.text {
        let groups = strata::parse(text);
        let named = strata::Named {
            snapshot,
            prules,
            mrules: &acc.mrules,
            templates: &acc.templates,
            entries: &acc.entries,
        };
        let (rebuilt, unknown) = strata::create(strata, &groups, &named, &mut acc.morphemes);
        strata = rebuilt;
        if unknown.is_empty() {
            ctx.represented(config.key);
        } else {
            ctx.reject(
                config.key,
                ImportWarningCode::StrataUnknownRule,
                IssueClass::UnrepresentableForHc,
                format!("Unknown rule in Strata: {}.", unknown.join(", ")),
            );
        }
    }
    strata
}
