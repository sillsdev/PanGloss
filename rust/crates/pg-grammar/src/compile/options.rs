//! Controls what a compile refuses, how much it builds, and which importer warnings it carries.

/// Whether an incomplete (semantically lossy) conversion may still produce a `Grammar`, for
/// measurement, or must be refused outright. `MeasureOnly` exists only for the structural
/// inventory gate; see [`CompileOptions`] for who must use `Refuse`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SemanticLossPolicy {
    #[default]
    Refuse,
    MeasureOnly,
}

/// How much a compile builds. `GrammarOnly` is for callers that read only `grammar`, `warnings`, `substrate` and `issues`: the facts-only inventory, load decisions and lineage publication are skipped, so those `CompileOutput` fields come back empty. The `Grammar`, the warnings and any refusal are the same as at `Full`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CompileDetail {
    #[default]
    Full,
    GrammarOnly,
}

/// Conversion policy for `compile_project`; provisional definitions are unconditional.
///
/// The issue collector starts from `snapshot.conversion_provenance` (import-stage issues, plus a synthesized fatal `issues::SOURCE_PROVENANCE_UNKNOWN` issue when the source provenance itself is unresolved) before any compiler owner runs, so a graph-to-snapshot failure is never dropped just because this compile stage found nothing wrong of its own. Under [`SemanticLossPolicy::Refuse`], any fatal issue in that combined collection refuses the compile with `GrammarError::Conversion`; under [`SemanticLossPolicy::MeasureOnly`] every issue is still returned, never refused, which only the structural inventory gate uses. Dangling references, unsupported constructs and dropped allomorphs or entries are warnings in `CompileOutput`; a hard limit inherited from the XML loader (symbolic-feature or MPR identity space exhaustion) and a violated recorder invariant are `Err`.
#[derive(Debug, Clone, Default)]
pub struct CompileOptions {
    pub semantic_loss: SemanticLossPolicy,
    pub detail: CompileDetail,
    /// Importer warnings merged into the compile's warning set; they come first, so their linguist-facing wording wins when the compiler reports the same code and source subjects.
    pub import_warnings: Vec<pg_snapshot::Warning>,
    /// Copy human-approved `WfiGloss` entries from the snapshot into `CatalogLexicon`.
    /// Defaults to `false` so unpublished wordform glosses never enter compiled artifacts implicitly.
    pub include_wfi_glosses: bool,
}

impl CompileOptions {
    /// Measure a lossy conversion instead of refusing it, at full detail.
    pub fn measure_only() -> Self {
        CompileOptions {
            semantic_loss: SemanticLossPolicy::MeasureOnly,
            ..Default::default()
        }
    }

    /// Build the grammar without the facts-only outputs, carrying `import_warnings`.
    pub fn grammar_only(import_warnings: Vec<pg_snapshot::Warning>) -> Self {
        CompileOptions {
            detail: CompileDetail::GrammarOnly,
            import_warnings,
            ..Default::default()
        }
    }

    /// Carry `import_warnings` into the compile's warning set.
    pub fn with_import_warnings(mut self, import_warnings: Vec<pg_snapshot::Warning>) -> Self {
        self.import_warnings = import_warnings;
        self
    }

    /// Include human-approved `WfiGloss` entries in the compiled `CatalogLexicon`.
    pub fn with_wfi_glosses(mut self, include_wfi_glosses: bool) -> Self {
        self.include_wfi_glosses = include_wfi_glosses;
        self
    }

    /// Return the stable JSON projection used to identify these options in a facts artifact.
    /// Keeping policy tags here lets production consumers record the compiler configuration
    /// without depending on measurement-only policy details. Only `semantic_loss` is policy: `detail` and the importer warnings do not change which grammar is compiled.
    pub fn canonical_projection_json(&self) -> String {
        let semantic_loss = match self.semantic_loss {
            SemanticLossPolicy::Refuse => "refuse",
            SemanticLossPolicy::MeasureOnly => "measureOnly",
        };
        format!("{{\"semanticLossPolicy\":\"{semantic_loss}\"}}")
    }
}

#[cfg(test)]
mod tests;
