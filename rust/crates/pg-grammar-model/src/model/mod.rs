//! Immutable grammar runtime tables (plan §5.5) — the compile target of the XML loader and
//! the input to every downstream crate (pg-fst pattern compile, pg-rules, pg-parse).
//!
//! Faithful to the object model `XmlLanguageLoader.cs` constructs, flattened to id-indexed
//! tables: every cross-reference is a dense `u32`/`u16` newtype into a `Vec` on `Grammar`.
//! Ordering matters everywhere and mirrors the C# loader exactly: strata in document order,
//! a stratum's rules in the order of its `morphologicalRules`/`phonologicalRules` id-list
//! attributes (ids not found are silently skipped, as C# `TryGetValue` does), subrules in
//! document order, template slots in document order.
//!
//! ## v1 implemented surface (everything else must lint `Unsupported`, plan §8 layer 6)
//! Verified against all three reference grammars (Indonesian / Amharic / Sena), which contain
//! **zero** of: `RealizationalRule`, `StemName`, `Family` (with entries),
//! `MorphemeCoOccurrenceRule`, `AllomorphCoOccurrenceRule`, `FootFeatures`. `FootFeatures`
//! (language-level) lints as unsupported-v1 → managed fallback (the plan's pre-agreed §5.7 cut
//! line), never a silent wrong parse. Also linted: >63 symbols in any symbolic feature, `AlphaVariable` in an allomorph environment (C# would throw KeyNotFound there too —
//! the per-environment variable scope is always empty in `LoadAllomorphEnvironment`).
//!
//! `MetathesisRule` (phase 2, W4), `MorphemeCoOccurrenceRule`/`AllomorphCoOccurrenceRule`
//! (phase 2, W6): ported. `StemName`/`Family`/`RealizationalRule` (phase 2, W5, the
//! "realizational cluster"): ported — see `StemNameDef`, `FamilyDef`,
//! `RealizationalRuleDef` and `pg_rules::{validity, morph, stratum}`. No reference grammar
//! uses any of these five (still zero occurrences in Indonesian/Amharic/Sena), but they are
//! real, loadable, unlinted surface now.

mod display_name;
pub(crate) mod dump;
pub mod grammar;
pub mod ids;
pub mod lexicon;
pub mod morph_rules;
pub mod mpr_group;
#[cfg(test)]
mod mpr_set_tests;
pub mod partial_facts;
pub mod patterns;
pub mod phon_rules;
pub mod skipped;
pub mod syn_features;
pub mod templates;

pub use crate::mpr::{MprId, MprIds, MprSet};
pub use crate::syn_pos::{PosDisplayInfo, PosInfo, SynFeatureSystem};
pub use grammar::{AllomorphKeyError, AllomorphOwner, Grammar, MorphRuleOrder, StratumDef};
pub use ids::{
    AllomorphId, FamilyId, LexEntryId, MRuleId, MorphemeId, MprFeatureDef, NatClassId, PRuleId,
    StemNameId, StratumId, TableId, TemplateId, VarId,
};
pub use lexicon::{
    FamilyDef, LexEntryDef, PartialMorphemeIdentity, PartialMorphemeReason, RootAllomorphDef,
    StemNameDef,
};
pub use morph_rules::{
    AffixAllomorphDef, AffixProcessRuleDef, AllomorphCoOccurrenceRuleDef, AllomorphSource,
    CoOccurrenceAdjacency, CompoundingRuleDef, CompoundingSubruleDef, MorphRuleDef,
    MorphemeCoOccurrenceRuleDef, MorphemeInfo, MorphemeOwner, OutputAction, RealizationalRuleDef,
    ReduplicationHint, SourceMorphPlacement,
};
pub use mpr_group::{MprGroup, MprGroupMatchType, MprGroupOutput};
pub use patterns::{
    AlphaVar, AnchorSide, EnvironmentDef, EnvironmentSource, NaturalClass, NaturalClassKind,
    PartRef, Pattern, PatternNode, SegmentedText, SimpleContext, VarTable,
};
pub use phon_rules::{
    Dir, MetathesisRuleDef, PhonRuleDef, RewriteMode, RewriteRuleDef, RewriteSubruleDef,
    SkippedPhonRule,
};
pub use skipped::{
    SkippedAllomorphPart, SkippedClassMember, SkippedCompoundOption, SkippedPatternNode,
};
pub use syn_features::{SynFeature, SynFeatureKind};
pub use templates::{AffixTemplateDef, SlotDef, TemplateSlotZone};

pub(super) fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}
