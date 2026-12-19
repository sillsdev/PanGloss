//! Affix templates and their slots.

use pg_featstruct::FsId;

use super::MRuleId;

/// `<AffixTemplate>` → C# `AffixTemplate`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct AffixTemplateDef {
    /// Original FieldWorks `MoInflAffixTemplate.Guid` for snapshot compilation.
    pub source_guid: Option<String>,
    pub name: Option<String>,
    pub is_final: bool,
    /// POS-only requirement FS (empty FS if attribute absent).
    pub required_syn_fs: FsId,
    pub slots: Vec<SlotDef>,
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum TemplateSlotZone {
    Prefix,
    Suffix,
    LegacyUnspecified,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SlotDef {
    /// Original FieldWorks `MoInflAffixSlot.Guid` for snapshot compilation; `None` for HC XML, whose slots have no id.
    pub source_guid: Option<String>,
    pub name: Option<String>,
    pub optional: bool,
    pub zone: TemplateSlotZone,
    /// Rules in the slot's `morphologicalRules` id-list order (missing ids skipped, as C#).
    /// `AffixProcess`, `Compounding`, or `Realizational` rules (C# DTD comment: "refers to one or
    /// more MorphologicalRule or RealizationalRule IDs" — resolved through the same `local_mr` map
    /// as every other rule reference, so no loader-side distinction is needed here).
    pub rules: Vec<MRuleId>,
}
