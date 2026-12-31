//! What a caller asks of a load: how much to import and how much to build.

use pg_grammar::compile::{CompileDetail, SemanticLossPolicy};

/// How much of a FieldWorks project the importer keeps. Ignored for sources that are not imported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImportDetail {
    /// Provenance without the import-stage inventory sets and load decisions: enough to compile a grammar, about a fifth less peak heap on a large project.
    #[default]
    Lean,
    /// The full provenance, which the facts export and frozen stats identities read.
    Full,
}

/// The knobs of one [`load`](crate::load). The default is what a plain parse wants: a lean import and a grammar-only compile that refuses a lossy conversion.
#[derive(Debug, Clone, Copy)]
pub struct LoadOptions {
    /// `Full` only for callers that read the [`CompileRecord`](crate::CompileRecord); the grammar and warnings are the same either way.
    pub detail: CompileDetail,
    pub import: ImportDetail,
    pub semantic_loss: SemanticLossPolicy,
    /// When loading a [`Source::Path`](crate::Source::Path), keep the raw file bytes in [`Loaded::source_bytes`](crate::Loaded::source_bytes) for source-identity hashing, and re-read a FieldWorks path after import to refuse if it changed mid-load.
    pub capture_source_bytes: bool,
    /// Include human-approved `WfiGloss` entries in the compiled lexicon catalog (default `false`).
    pub include_wfi_glosses: bool,
    /// Retain and extract FieldWorks `WfiAnalysis`/`WfiMorphBundle` stored analyses (default `false`).
    pub include_stored_analyses: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            detail: CompileDetail::GrammarOnly,
            import: ImportDetail::Lean,
            semantic_loss: SemanticLossPolicy::Refuse,
            capture_source_bytes: false,
            include_wfi_glosses: false,
            include_stored_analyses: false,
        }
    }
}
