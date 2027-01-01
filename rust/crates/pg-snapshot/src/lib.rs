//! `pg-snapshot`: PanGloss's owned, versioned JSON project-snapshot format.
//!
//! This is the interchange contract between `pg-fwdata` (which reads FieldWorks `.fwdata`
//! project files) and `pg_grammar::compile` (which turns a snapshot into a runnable `Grammar`) —
//! see `docs/fwdata-import-plan.md` §2-§3 for the overall architecture and §6 for how this crate
//! (T1) fits into the task breakdown. It is deliberately **not** a mirror of FieldWorks/LCM
//! class names: fields are named for what they mean in this pipeline, and every cross-reference
//! is a FieldWorks GUID (lowercase-hyphenated string) rather than the session-scoped `Hvo`
//! integers the legacy HC-XML export used (those drift across FieldWorks sessions and are
//! therefore unusable as a durable interchange key).
//!
//! Every section's fields are documented at the LCM-property level in `docs/snapshot-format.md`
//! (authored alongside this crate) and, closer to the metal, on each field below with a
//! `HCLoader.cs` line reference for how FieldWorks' own HermitCrab exporter reads it.
//!
//! # Envelope and versioning
//!
//! Every snapshot JSON document is wrapped in a versioned envelope:
//! ```json
//! { "schema": "pangloss.snapshot", "schemaVersion": 4, "project": { ... }, ... }
//! ```
//! A document whose `schema`/`schemaVersion` don't match what this build understands is refused with a
//! specific `SnapshotError` variant — never a generic parse failure, pinned by
//! `from_json_rejects_wrong_format_tag`/`from_json_rejects_unsupported_version`.
//!
//! # Determinism
//!
//! `Snapshot::to_json` always pretty-prints with two-space indentation and struct fields in
//! their Rust declaration order (serde's default, unmodified). Every collection in this format
//! is a plain `Vec` — **construction order is preserved on the wire**; nothing is sorted or
//! reordered by this crate. Where the source data has a meaningful order (affix template slots,
//! rule application order, allomorph disjunctive-ordering, ...) that order is the snapshot's
//! order; where the source data is an unordered LCM collection, the snapshot's order is simply
//! whatever order the producer (`pg-fwdata`) encountered it in, which is itself deterministic
//! across imports of the same `.fwdata` file (`docs/fwdata-import-plan.md` §5.3). Two
//! `Snapshot`s built with the same field values in the same order always serialize to
//! byte-identical JSON.
//!
//! # Validation
//!
//! `Snapshot::validate` is a light, warning-only check for dangling GUID references (see the
//! `validate` module doc for exactly what is and isn't checked), returning `Vec<Warning>` rather
//! than a `Result` — real FieldWorks projects contain stale references, and this pipeline must
//! tolerate them (`docs/fwdata-import-plan.md` §1).
#![forbid(unsafe_code)]

pub mod common;
pub mod conversion;
pub mod feature;
pub mod fieldworks_paths;
pub mod lexicon;
pub mod morphology;
pub mod phonology;
pub mod project;
pub mod validate;
mod warning;

pub use common::{Guid, WsForm};
pub use conversion::{
    ConversionInventory, ConversionIssue, ConversionProvenance, InventoryDelta, InventoryIdentity,
    InventoryKey, InventoryKind, IssueClass, LoadDecision, LoadDecisionDraft, LoadDisposition,
    LoadPipelineStage, LoadReasonCode, ProvenanceError, RawSourceCensus, RawSourceObject,
    SelectionRecorder, SourceInventoryStatus, SourceRef, CONVERSION_PROVENANCE_SCHEMA_VERSION,
};
pub use feature::{
    ClosedFeature, ComplexFeature, FeatureStructure, FeatureStructureType, FeatureSystem,
    FeatureSystems, FeatureValue, FeatureValueKind, FeatureValueSymbol,
};
pub use lexicon::{
    AffixProcess, Allomorph, EntryRef, EqualMsas, LexEntry, Lexicon, Msa, RefType, RuleMapping,
    SemanticDomain, Sense,
};
pub use morphology::{
    ActiveParser, AdhocProhibition, AdhocProhibitionGroup, Adjacency, AffixRuleMaxApplications,
    AffixSlot, AffixTemplate, CompoundConstituentRequirement, CompoundOutcome, CompoundRule,
    CompoundRuleBeforeCompounding, CompoundRuleMaxApplications, ExceptionFeature, InflectionClass,
    LexEntryInflType, MorphType, Morphology, ParserParameters, PartOfSpeech, StemName,
    XAmpleParameters,
};
pub use phonology::{
    BoundaryMarker, Environment, FeatureConstraint, MetathesisRule, NaturalClass, PhonContext,
    Phoneme, PhonologicalRule, Phonology, RewriteRhs, RewriteRule, RuleDirection,
};
pub use project::{Direction, Project, WritingSystem};
pub use warning::{
    canonical_guid, DiagnosticLevel, FwClass, FwObjectRef, FwOpenTarget, FwSubjectStatus,
    ImportWarningCode, Warning,
};

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The `"schema"` id every valid snapshot document carries.
pub const SCHEMA: &str = "pangloss.snapshot";
/// The envelope version this build of `pg-snapshot` reads and writes.
pub const SCHEMA_VERSION: u32 = 4;

/// Errors from `Snapshot::from_json`.
#[derive(Debug, Error)]
pub enum SnapshotError {
    /// The document isn't well-formed JSON, or doesn't match the `Snapshot` shape (missing/mistyped required fields).
    #[error("invalid snapshot JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The document parsed, but its `"format"` tag isn't the one this crate understands.
    #[error("unrecognized snapshot format {found:?}; expected {SCHEMA:?}")]
    UnknownFormat { found: String },
    /// The document parsed and matched the format tag, but its `"schemaVersion"` is one this build doesn't know how to read.
    #[error("this snapshot is format {found}; this build reads format {SCHEMA_VERSION}; re-run `pangloss import` from the FieldWorks project to write a new one")]
    UnsupportedVersion { found: u32 },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotEnvelope {
    schema: String,
    schema_version: u32,
}

fn check_envelope(envelope: SnapshotEnvelope) -> Result<(), SnapshotError> {
    if envelope.schema != SCHEMA {
        return Err(SnapshotError::UnknownFormat {
            found: envelope.schema,
        });
    }
    if envelope.schema_version != SCHEMA_VERSION {
        return Err(SnapshotError::UnsupportedVersion {
            found: envelope.schema_version,
        });
    }
    Ok(())
}

/// A complete PanGloss project snapshot: the versioned envelope plus every section described in
/// `docs/fwdata-import-plan.md` §3 / `docs/snapshot-format.md`.
///
/// Field declaration order below is exactly the order `Snapshot::to_json` emits keys in
/// (serde_json's struct default), and is deliberately envelope-first: `schema`/`schemaVersion` are the
/// first two keys of every emitted document. `conversion_provenance` is last and is excluded from
/// [`Snapshot::grammar_hash`]'s semantic projection — see that method's doc.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub schema: String,
    pub schema_version: u32,
    pub project: Project,
    pub feature_systems: FeatureSystems,
    pub phonology: Phonology,
    pub morphology: Morphology,
    pub lexicon: Lexicon,
    /// Optional human-approved `WfiGloss` entries keyed by wordform surface form.
    /// Excluded from `Snapshot::grammar_hash` so `grammarId` never changes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wfi_glosses: BTreeMap<String, Vec<String>>,
    /// Optional FieldWorks `CmSemanticDomain` lookup table keyed by domain GUID, containing
    /// domains referenced by senses and their hierarchy ancestors.
    /// Excluded from `Snapshot::grammar_hash` so `grammarId` never changes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub semantic_domains: BTreeMap<Guid, SemanticDomain>,
    /// Optional sense-to-domain GUID references (`LexSense.SemanticDomains`), keyed by sense
    /// GUID (`BTreeMap` sorted by sense GUID, each `Vec<Guid>` in document order). Excluded from
    /// `Snapshot::grammar_hash` so `grammarId` never changes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sense_semantic_domains: BTreeMap<Guid, Vec<Guid>>,
    #[serde(default)]
    pub conversion_provenance: ConversionProvenance,
}

impl Snapshot {
    /// Build a new snapshot with the current `SCHEMA`/`SCHEMA_VERSION` envelope
    /// already filled in — the normal way to construct one (rather than setting `schema`/
    /// `schemaVersion` by hand).
    pub fn new(
        project: Project,
        feature_systems: FeatureSystems,
        phonology: Phonology,
        morphology: Morphology,
        lexicon: Lexicon,
    ) -> Self {
        Snapshot {
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses: BTreeMap::new(),
            semantic_domains: BTreeMap::new(),
            sense_semantic_domains: BTreeMap::new(),
            conversion_provenance: ConversionProvenance::synthetic(),
        }
    }

    /// Parse a snapshot from JSON text, rejecting any document whose envelope doesn't match
    /// this crate's `SCHEMA`/`SCHEMA_VERSION`.
    pub fn from_json(json: &str) -> Result<Self, SnapshotError> {
        let envelope: SnapshotEnvelope = serde_json::from_str(json)?;
        check_envelope(envelope)?;
        Ok(serde_json::from_str(json)?)
    }

    /// Parse a snapshot from an already-parsed JSON value, rejecting any document whose envelope
    /// doesn't match this crate's `SCHEMA`/`SCHEMA_VERSION`.
    pub fn from_value(value: serde_json::Value) -> Result<Self, SnapshotError> {
        let envelope = SnapshotEnvelope::deserialize(&value)?;
        check_envelope(envelope)?;
        Ok(serde_json::from_value(value)?)
    }

    /// Serialize to deterministic, pretty-printed JSON (see the module doc's "Determinism"
    /// section). Serialization of a well-formed `Snapshot` cannot fail in practice (every
    /// field is a plain data type with a total `Serialize` impl); this returns a `String`
    /// directly rather than a `Result` for caller convenience, panicking only if serde_json
    /// itself reports an error (e.g. a `NaN` float, which this format never produces — there
    /// are no floats in this schema at all).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("Snapshot serialization is infallible")
    }

    /// Serialize to deterministic, compact single-line JSON without pretty-print indentation
    /// (see the module doc's "Determinism" section).
    pub fn to_compact_json(&self) -> String {
        serde_json::to_string(self).expect("Snapshot serialization is infallible")
    }

    /// Serialize to deterministic, pretty-printed JSON without `conversionProvenance`.
    pub fn to_json_without_provenance(&self) -> String {
        serde_json::to_string_pretty(&SnapshotWithoutProvenance::from(self))
            .expect("Snapshot serialization is infallible")
    }

    /// Serialize to deterministic, pretty-printed JSON with a minimal `conversionProvenance` stub that compiles and preserves digest completeness.
    pub fn to_json_minimal_provenance(&self) -> String {
        serde_json::to_string_pretty(&SnapshotWithMinimalProvenance::from(self))
            .expect("Snapshot serialization is infallible")
    }

    /// Serialize to compact JSON with a minimal `conversionProvenance` stub that compiles and preserves digest completeness.
    pub fn to_compact_json_minimal_provenance(&self) -> String {
        serde_json::to_string(&SnapshotWithMinimalProvenance::from(self))
            .expect("Snapshot serialization is infallible")
    }

    /// A stable hex digest (SHA-256) of this snapshot's semantic fields: the stats cache's
    /// grammar-change detector and `grammarId`'s semantic part. Hashes every field except
    /// `project.name` (the `.fwdata` file stem), display-only metadata, and
    /// `conversion_provenance`, so renaming a file or changing only import diagnostics never
    /// invalidates the identity the way editing writing systems, exemplars, `feature_systems`,
    /// `phonology`, `morphology`, or `lexicon` does.
    pub fn grammar_hash(&self) -> String {
        sha256_of_json(&GrammarHashInput::from(self))
    }

    /// The identity of the grammar this snapshot holds, as `sha256:<hex>` under `GRAMMAR_DIGEST_SEMANTICS`:
    /// `Snapshot::grammar_hash` (which excludes `project.name`) without
    /// `lexicon.entries[].citation_form`, `lexicon.homograph_numbers`, or
    /// `lexicon.missing_lexeme_forms` when `morphology.parser_parameters.strata` is unset or blank.
    pub fn grammar_digest(&self) -> String {
        format!("sha256:{}", sha256_of_json(&GrammarDigestInput::from(self)))
    }

    /// A stable hex digest (SHA-256) of the writing-system inputs the import reads into this snapshot: the
    /// vernacular and analysis writing-system tags and the default vernacular writing system's exemplar
    /// characters. It is a projection of [`Snapshot::project`], so [`Snapshot::grammar_hash`] already moves with
    /// it; a host reads this digest to see which part of a grammar identity changed.
    pub fn writing_system_digest(&self) -> String {
        use sha2::{Digest, Sha256};
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Input<'a> {
            vernacular_writing_systems: &'a [String],
            analysis_writing_systems: &'a [String],
            exemplar_characters: &'a [String],
        }
        let Project {
            vernacular_writing_systems,
            analysis_writing_systems,
            exemplar_characters,
            ..
        } = &self.project;
        let bytes = serde_json::to_vec(&Input {
            vernacular_writing_systems,
            analysis_writing_systems,
            exemplar_characters,
        })
        .expect("writing-system digest input serializes");
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Returns the ordered semantic domain GUIDs recorded for `sense_guid`, or an empty slice
    /// when none exist.
    pub fn sense_semantic_domain_guids(&self, sense_guid: &str) -> &[Guid] {
        self.sense_semantic_domains
            .get(sense_guid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Resolves the ordered semantic domains recorded for `sense_guid`, skipping any GUID absent
    /// from `semantic_domains`.
    pub fn semantic_domains_for_sense(
        &self,
        sense_guid: &str,
    ) -> impl Iterator<Item = (&str, &SemanticDomain)> {
        self.sense_semantic_domain_guids(sense_guid)
            .iter()
            .filter_map(|guid| {
                self.semantic_domains
                    .get(guid)
                    .map(|domain| (guid.as_str(), domain))
            })
    }

    /// Light structural validation: GUID cross-references that don't resolve within this same
    /// snapshot, reported as `Warning`s (a stable short code alongside human-readable prose).
    /// Never fails/panics; an empty `Vec` means nothing suspicious was found (not that the
    /// snapshot is semantically complete — see the `validate` module doc for scope).
    pub fn validate(&self) -> Vec<Warning> {
        validate::validate(self)
    }
}

/// Names what `Snapshot::grammar_digest` covers; change it whenever equal grammars could stop giving equal digests.
pub const GRAMMAR_DIGEST_SEMANTICS: &str = "snapshot-grammar-sha256-v2";

/// SHA-256 of `value` as pretty JSON, streamed into the hasher so no second copy of the document is built.
fn sha256_of_json(value: &impl Serialize) -> String {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let mut hasher = Sha256::new();
    let mut writer = std::io::BufWriter::new(&mut hasher);
    serde_json::to_writer_pretty(&mut writer, value)
        .expect("grammar digest input serialization is infallible");
    writer.flush().expect("hash writer is infallible");
    drop(writer);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotWithoutProvenance<'a> {
    schema: &'a str,
    schema_version: u32,
    project: &'a Project,
    feature_systems: &'a FeatureSystems,
    phonology: &'a Phonology,
    morphology: &'a Morphology,
    lexicon: &'a Lexicon,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    wfi_glosses: &'a BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    semantic_domains: &'a BTreeMap<Guid, SemanticDomain>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sense_semantic_domains: &'a BTreeMap<Guid, Vec<Guid>>,
}

impl<'a> From<&'a Snapshot> for SnapshotWithoutProvenance<'a> {
    fn from(snapshot: &'a Snapshot) -> Self {
        let Snapshot {
            schema,
            schema_version,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses,
            semantic_domains,
            sense_semantic_domains,
            conversion_provenance: _,
        } = snapshot;
        SnapshotWithoutProvenance {
            schema: schema.as_str(),
            schema_version: *schema_version,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses,
            semantic_domains,
            sense_semantic_domains,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotWithMinimalProvenance<'a> {
    schema: &'a str,
    schema_version: u32,
    project: &'a Project,
    feature_systems: &'a FeatureSystems,
    phonology: &'a Phonology,
    morphology: &'a Morphology,
    lexicon: &'a Lexicon,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    wfi_glosses: &'a BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    semantic_domains: &'a BTreeMap<Guid, SemanticDomain>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    sense_semantic_domains: &'a BTreeMap<Guid, Vec<Guid>>,
    conversion_provenance: ConversionProvenance,
}

impl<'a> From<&'a Snapshot> for SnapshotWithMinimalProvenance<'a> {
    fn from(snapshot: &'a Snapshot) -> Self {
        let Snapshot {
            schema,
            schema_version,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses,
            semantic_domains,
            sense_semantic_domains,
            conversion_provenance,
        } = snapshot;
        SnapshotWithMinimalProvenance {
            schema: schema.as_str(),
            schema_version: *schema_version,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses,
            semantic_domains,
            sense_semantic_domains,
            conversion_provenance: conversion_provenance.minimal_for_compile(),
        }
    }
}

/// `Snapshot`'s exhaustively-destructured semantic-field projection for [`Snapshot::grammar_hash`].
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrammarHashInput<'a> {
    schema: &'a str,
    schema_version: u32,
    project: ProjectHashInput<'a>,
    feature_systems: FeatureSystemsHashInput<'a>,
    phonology: PhonologyHashInput<'a>,
    morphology: MorphologyHashInput<'a>,
    lexicon: LexiconHashInput<'a>,
}

impl<'a> From<&'a Snapshot> for GrammarHashInput<'a> {
    fn from(snapshot: &'a Snapshot) -> Self {
        let Snapshot {
            schema,
            schema_version,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses: _,
            semantic_domains: _,
            sense_semantic_domains: _,
            conversion_provenance: _,
        } = snapshot;
        GrammarHashInput {
            schema: schema.as_str(),
            schema_version: *schema_version,
            project: ProjectHashInput::from(project),
            feature_systems: FeatureSystemsHashInput::from(feature_systems),
            phonology: PhonologyHashInput::from(phonology),
            morphology: MorphologyHashInput::from(morphology),
            lexicon: LexiconHashInput::from(lexicon),
        }
    }
}

/// `FeatureSystems` less catalog/gloss metadata so stamping catalog IDs never changes `grammarId`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FeatureSystemsHashInput<'a> {
    phonological: FeatureSystemHashInput<'a>,
    morphosyntactic: FeatureSystemHashInput<'a>,
}

impl<'a> From<&'a FeatureSystems> for FeatureSystemsHashInput<'a> {
    fn from(fs: &'a FeatureSystems) -> Self {
        let FeatureSystems {
            phonological,
            morphosyntactic,
        } = fs;
        FeatureSystemsHashInput {
            phonological: FeatureSystemHashInput::from(phonological),
            morphosyntactic: FeatureSystemHashInput::from(morphosyntactic),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FeatureSystemHashInput<'a> {
    closed_features: Vec<ClosedFeatureHashInput<'a>>,
    complex_features: Vec<ComplexFeatureHashInput<'a>>,
}

impl<'a> From<&'a FeatureSystem> for FeatureSystemHashInput<'a> {
    fn from(fs: &'a FeatureSystem) -> Self {
        let FeatureSystem {
            closed_features,
            complex_features,
            feature_structure_types: _,
        } = fs;
        FeatureSystemHashInput {
            closed_features: closed_features
                .iter()
                .map(ClosedFeatureHashInput::from)
                .collect(),
            complex_features: complex_features
                .iter()
                .map(ComplexFeatureHashInput::from)
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClosedFeatureHashInput<'a> {
    guid: &'a str,
    name: &'a str,
    abbreviation: &'a str,
    values: Vec<FeatureValueSymbolHashInput<'a>>,
}

impl<'a> From<&'a ClosedFeature> for ClosedFeatureHashInput<'a> {
    fn from(f: &'a ClosedFeature) -> Self {
        let ClosedFeature {
            guid,
            name,
            abbreviation,
            catalog_source_id: _,
            gloss_abbreviation: _,
            values,
        } = f;
        ClosedFeatureHashInput {
            guid,
            name,
            abbreviation,
            values: values
                .iter()
                .map(FeatureValueSymbolHashInput::from)
                .collect(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FeatureValueSymbolHashInput<'a> {
    guid: &'a str,
    name: &'a str,
    abbreviation: &'a str,
}

impl<'a> From<&'a FeatureValueSymbol> for FeatureValueSymbolHashInput<'a> {
    fn from(v: &'a FeatureValueSymbol) -> Self {
        let FeatureValueSymbol {
            guid,
            name,
            abbreviation,
            catalog_source_id: _,
            gloss_abbreviation: _,
        } = v;
        FeatureValueSymbolHashInput {
            guid,
            name,
            abbreviation,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ComplexFeatureHashInput<'a> {
    guid: &'a str,
    name: &'a str,
    abbreviation: &'a str,
    feature_type: &'a Option<Guid>,
}

impl<'a> From<&'a ComplexFeature> for ComplexFeatureHashInput<'a> {
    fn from(f: &'a ComplexFeature) -> Self {
        let ComplexFeature {
            guid,
            name,
            abbreviation,
            catalog_source_id: _,
            gloss_abbreviation: _,
            feature_type,
        } = f;
        ComplexFeatureHashInput {
            guid,
            name,
            abbreviation,
            feature_type,
        }
    }
}

/// `Project` less `name` (the `.fwdata` file stem) and display-only `writing_systems`, so file renames and display settings leave grammar hashes unchanged.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectHashInput<'a> {
    vernacular_writing_systems: &'a [String],
    analysis_writing_systems: &'a [String],
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    exemplar_characters: &'a [String],
}

impl<'a> From<&'a Project> for ProjectHashInput<'a> {
    fn from(project: &'a Project) -> Self {
        let Project {
            name: _,
            vernacular_writing_systems,
            analysis_writing_systems,
            exemplar_characters,
            writing_systems: _,
        } = project;
        ProjectHashInput {
            vernacular_writing_systems,
            analysis_writing_systems,
            exemplar_characters,
        }
    }
}

/// `Phonology` less its display-only `descriptions` map, serialized identically to `Phonology` before `descriptions` existed so existing grammar hashes hold.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PhonologyHashInput<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    phoneme_set: &'a Option<Guid>,
    phonemes: &'a [Phoneme],
    boundary_markers: &'a [phonology::BoundaryMarker],
    natural_classes: &'a [phonology::NaturalClass],
    environments: &'a [phonology::Environment],
    rules: &'a [phonology::PhonologicalRule],
    feature_constraints: &'a [phonology::FeatureConstraint],
}

impl<'a> From<&'a Phonology> for PhonologyHashInput<'a> {
    fn from(phonology: &'a Phonology) -> Self {
        let Phonology {
            phoneme_set,
            phonemes,
            boundary_markers,
            natural_classes,
            environments,
            rules,
            feature_constraints,
            descriptions: _,
        } = phonology;
        PhonologyHashInput {
            phoneme_set,
            phonemes,
            boundary_markers,
            natural_classes,
            environments,
            rules,
            feature_constraints,
        }
    }
}

/// `Morphology` less its display-only `descriptions` map, serialized identically to `Morphology` before `descriptions` existed so existing `grammarId` hashes hold.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MorphologyHashInput<'a> {
    parts_of_speech: &'a [PartOfSpeech],
    compound_rules: &'a [morphology::CompoundRule],
    adhoc_prohibitions: &'a [morphology::AdhocProhibition],
    #[serde(skip_serializing_if = "Option::is_none")]
    adhoc_prohibition_groups: &'a Option<Vec<morphology::AdhocProhibitionGroup>>,
    exception_features: &'a [morphology::ExceptionFeature],
    lex_entry_infl_types: &'a [morphology::LexEntryInflType],
    parser_parameters: &'a morphology::ParserParameters,
}

impl<'a> From<&'a Morphology> for MorphologyHashInput<'a> {
    fn from(morphology: &'a Morphology) -> Self {
        let Morphology {
            parts_of_speech,
            compound_rules,
            adhoc_prohibitions,
            adhoc_prohibition_groups,
            exception_features,
            lex_entry_infl_types,
            parser_parameters,
            descriptions: _,
        } = morphology;
        MorphologyHashInput {
            parts_of_speech,
            compound_rules,
            adhoc_prohibitions,
            adhoc_prohibition_groups,
            exception_features,
            lex_entry_infl_types,
            parser_parameters,
        }
    }
}

/// `Lexicon` less its display-only `homograph_numbers` and `missing_lexeme_forms` metadata, serialized identically to `Lexicon` before those fields existed so existing `grammarId` hashes hold.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LexiconHashInput<'a> {
    entries: &'a [lexicon::LexEntry],
    #[serde(skip_serializing_if = "Option::is_none")]
    msa_equality: &'a Option<Vec<lexicon::EqualMsas>>,
}

impl<'a> From<&'a Lexicon> for LexiconHashInput<'a> {
    fn from(lexicon: &'a Lexicon) -> Self {
        let Lexicon {
            entries,
            msa_equality,
            homograph_numbers: _,
            missing_lexeme_forms: _,
        } = lexicon;
        LexiconHashInput {
            entries,
            msa_equality,
        }
    }
}

/// `Snapshot` projection for `Snapshot::grammar_digest` that leaves out `Strata`-only entry-name inputs unless `Strata` is set.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GrammarDigestInput<'a> {
    schema: &'a str,
    schema_version: u32,
    project: ProjectHashInput<'a>,
    feature_systems: FeatureSystemsHashInput<'a>,
    phonology: PhonologyHashInput<'a>,
    morphology: MorphologyHashInput<'a>,
    lexicon: LexiconDigestInput<'a>,
}

impl<'a> From<&'a Snapshot> for GrammarDigestInput<'a> {
    fn from(snapshot: &'a Snapshot) -> Self {
        let Snapshot {
            schema,
            schema_version,
            project,
            feature_systems,
            phonology,
            morphology,
            lexicon,
            wfi_glosses: _,
            semantic_domains: _,
            sense_semantic_domains: _,
            conversion_provenance: _,
        } = snapshot;
        // Named `Strata` lookups match entry short names and affix-rule names using `citation_form`, `homograph_numbers`, and `missing_lexeme_forms`.
        let has_strata = morphology
            .parser_parameters
            .strata
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        GrammarDigestInput {
            schema: schema.as_str(),
            schema_version: *schema_version,
            project: ProjectHashInput::from(project),
            feature_systems: FeatureSystemsHashInput::from(feature_systems),
            phonology: PhonologyHashInput::from(phonology),
            morphology: MorphologyHashInput::from(morphology),
            lexicon: LexiconDigestInput::from_lexicon(lexicon, has_strata),
        }
    }
}

/// `Lexicon` projection for `Snapshot::grammar_digest`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LexiconDigestInput<'a> {
    entries: Vec<LexEntryDigestInput<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    msa_equality: &'a Option<Vec<lexicon::EqualMsas>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    homograph_numbers: Option<&'a BTreeMap<Guid, u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    missing_lexeme_forms: Option<&'a BTreeSet<Guid>>,
}

impl<'a> LexiconDigestInput<'a> {
    fn from_lexicon(lexicon: &'a Lexicon, has_strata: bool) -> Self {
        let Lexicon {
            entries,
            msa_equality,
            homograph_numbers,
            missing_lexeme_forms,
        } = lexicon;
        LexiconDigestInput {
            entries: entries
                .iter()
                .map(|entry| LexEntryDigestInput::from_entry(entry, has_strata))
                .collect(),
            msa_equality,
            homograph_numbers: (has_strata && !homograph_numbers.is_empty())
                .then_some(homograph_numbers),
            missing_lexeme_forms: (has_strata && !missing_lexeme_forms.is_empty())
                .then_some(missing_lexeme_forms),
        }
    }
}

/// `LexEntry` projection omitting `citation_form` when `include_citation_form` is false.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LexEntryDigestInput<'a> {
    guid: &'a str,
    #[serde(skip_serializing_if = "<[WsForm]>::is_empty")]
    citation_form: &'a [WsForm],
    lexeme_morph_type: morphology::MorphType,
    allomorphs: &'a [lexicon::Allomorph],
    msas: &'a [lexicon::Msa],
    senses: &'a [lexicon::Sense],
    #[serde(skip_serializing_if = "<[lexicon::EntryRef]>::is_empty")]
    entry_refs: &'a [lexicon::EntryRef],
}

impl<'a> LexEntryDigestInput<'a> {
    fn from_entry(entry: &'a lexicon::LexEntry, include_citation_form: bool) -> Self {
        let lexicon::LexEntry {
            guid,
            citation_form,
            lexeme_morph_type,
            allomorphs,
            msas,
            senses,
            entry_refs,
        } = entry;
        LexEntryDigestInput {
            guid,
            citation_form: if include_citation_form {
                citation_form.as_slice()
            } else {
                &[]
            },
            lexeme_morph_type: *lexeme_morph_type,
            allomorphs,
            msas,
            senses,
            entry_refs,
        }
    }
}

#[cfg(test)]
mod tests;
