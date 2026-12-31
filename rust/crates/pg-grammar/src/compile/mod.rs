//! `pg_grammar::compile`: compile a `pg_snapshot::Snapshot` (a PanGloss-owned, FieldWorks-GUID
//! keyed project snapshot, produced by `pg-fwdata`) into a runnable `crate::model::Grammar` —
//! sibling to `mod@crate::load` (which compiles the legacy HermitCrab XML export instead), reusing
//! its internal construction machinery (the `crate::chardef`/`crate::featsys`/`crate::segment`
//! modules, `pg_featstruct::Interner`/`FeatureStructBuilder`) rather than duplicating it.
//!
//! Semantically this is a Rust port of FieldWorks' `HCLoader.cs` — the *front half* of the pipeline
//! is new (LCM-shaped `Snapshot` data, not XML), but the *back half* (patterns, feature structs,
//! char-def tables, the `Grammar` assembly order) is exactly what `mod@crate::load` already builds,
//! so this module leans on the same `crate::model` types and the same
//! `chardef`/`featsys`/`segment` helpers.
//!
//! ## Coverage
//! **Implemented**: feature systems, phonemes/char-def synthesis, stems, environments,
//! inflectional/derivational/unclassified affixes (concatenative and `MoAffixProcess`-style,
//! including reduplication bracket-pattern forms and circumfix cross-products), templates
//! (+ null-affix synthesis for irregular slots), compounding (default + authored), rewrite and
//! metathesis rules, clitics (both as stems and as affix-process rules, with their stratum
//! placement), ad-hoc co-occurrence rules, strata, variants, parser parameters.
//!
//! **Not implemented**: complex phonological features (warned as `PhonComplexFeatureUnsupported`)
//! and variant forms of clitic-typed entries (variants are built for the Morphology bucket only,
//! with no warning). A construct that cannot be converted (an unknown phoneme, natural class or
//! boundary in a pattern, alpha variables in an affix process input) refuses its allomorph or rule
//! with a warning instead of being dropped as `HCLoader` does; see divergence 126.
//!
//! Never panics on real data: dangling snapshot references, malformed environment strings, and
//! unsupported constructs all become warnings (an allomorph/entry/rule is dropped, not the whole
//! grammar), except where the *language itself* is unrepresentable (e.g. >64 parts of speech),
//! which mirrors `mod@crate::load`'s own `GrammarError::Unsupported` hard-stop convention.

mod acc;
mod affixes;
mod chardef;
mod co_occurrence;
pub(crate) mod compounding;
mod ctx;
mod entry;
mod env_merge;
mod environment;
mod features;
mod gates;
mod hc_xml_export;
pub(crate) mod inventory;
pub mod issues;
mod lexicon;
#[cfg(test)]
mod limit_tests;
mod lineage;
mod mpr;
mod msa_merge;
mod natclass;
pub(crate) use natclass::natclass_users;
#[cfg(test)]
mod hc_xml_export_tests;
pub mod options;
mod pending_refusal;
mod pipeline;
#[cfg(test)]
mod proper_noun_tests;
mod reachability;
mod reduplication;
pub(crate) mod roles;
mod rules;
pub(crate) mod snapshot_text;
mod strata;
mod strata_assign;
mod substrate;
mod templates;
#[cfg(feature = "test-support")]
pub mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod variant_source_tests;
mod warnings;
// Left out of wasm, whose exports compile no project; `tools/wasm-package.sh` fails one that holds the table.
#[cfg(not(target_family = "wasm"))]
mod word_forms;
// Left out of wasm so browser bundles carry zero bytes of the compile-time SemOp tables.
#[cfg(not(target_family = "wasm"))]
pub mod sem_ops;

pub use entry::{compile_project, descendant_closures, DescendantClosures};
pub use environment::{
    environment_side_elements, EnvironmentResolution, EnvironmentResolutionStatus,
    EnvironmentSideElement,
};
pub use gates::{AllomorphGateEffect, AllomorphGateKind, AllomorphGateOutcome};
pub use hc_xml_export::export_hc_xml;
pub use hc_xml_export::refusal::{HcXmlExportError, HcXmlRefusal, HC_XML_REFUSAL_CODES};
pub use issues::{CompileOutput, CompiledAllomorphOrder, CompiledMapping};
pub use lineage::{
    compiled_outputs, AllomorphConditioning, CompiledOutput, CompiledOutputKind, CompiledOutputs,
};
pub use options::{CompileDetail, CompileOptions, SemanticLossPolicy};

/// C# `Morpher`'s constructor default for `MaxStemCount`, which `HCParser.LoadParser` keeps when `<HC><MaxRoots>` is absent.
const DEFAULT_MAX_STEM_COUNT: u32 = 2;

/// `HCParser.LoadParser` settings copied onto `Grammar` for `pg_parse::Morpher`, each always authored because each has a FieldWorks default.
pub(crate) const MORPHER_SETTINGS: &[&str] = &[
    "maxStemCount",
    "alwaysEnforceFinalTemplates",
    "mergeEquivalentAnalyses",
    "guessRoots",
];
