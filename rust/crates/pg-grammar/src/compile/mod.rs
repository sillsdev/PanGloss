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

mod affixes;
mod chardef;
pub(crate) mod compounding;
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
pub mod options;
mod reachability;
mod reduplication;
pub(crate) mod roles;
mod rules;
mod strata;
mod substrate;
mod templates;
#[cfg(feature = "test-support")]
pub mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod variant_source_tests;
mod warnings;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use hashbrown::HashMap;

use pg_featstruct::{FeatureStruct, Interner};

use crate::chardef::{CharDefId, CharDefTable};
use crate::featsys::PhonFeatureSystem;
use crate::model::*;
use crate::GrammarError;

use pg_snapshot::{
    ConversionIssue, ImportWarningCode, InventoryDelta, InventoryKey, IssueClass,
    SelectionRecorder, Snapshot, SourceInventoryStatus, SourceRef,
};

pub use environment::{
    environment_side_elements, EnvironmentResolution, EnvironmentResolutionStatus,
    EnvironmentSideElement,
};
use gates::GateOutcomes;
pub use gates::{AllomorphGateEffect, AllomorphGateKind, AllomorphGateOutcome};
pub use hc_xml_export::export_hc_xml;
pub use hc_xml_export::refusal::{HcXmlExportError, HcXmlRefusal, HC_XML_REFUSAL_CODES};
use inventory::{Lineage, LineageTarget};
pub use issues::{CompileOutput, CompiledAllomorphOrder, CompiledMapping};
use issues::{ConversionError, SubstrateReport};
pub use lineage::{
    compiled_outputs, AllomorphConditioning, CompiledOutput, CompiledOutputKind, CompiledOutputs,
};
pub use options::{CompileOptions, SemanticLossPolicy};

/// C# `Morpher`'s constructor default for `MaxStemCount`, which `HCParser.LoadParser` keeps when `<HC><MaxRoots>` is absent.
const DEFAULT_MAX_STEM_COUNT: u32 = 2;

/// `HCParser.LoadParser` settings copied onto `Grammar` for `pg_parse::Morpher`, each always authored because each has a FieldWorks default.
pub(crate) const MORPHER_SETTINGS: &[&str] = &[
    "maxStemCount",
    "alwaysEnforceFinalTemplates",
    "mergeEquivalentAnalyses",
    "guessRoots",
];

/// Compile a `pg-snapshot` `Snapshot` into a runnable `Grammar`, returning any non-fatal
/// warnings alongside it (dangling references, unsupported Phase-B constructs, dropped
/// allomorphs/entries — see the module doc). A handful of hard limits inherited from
/// `mod@crate::load` (symbolic-feature or MPR identity space exhaustion) surface as `Err`, and so
/// does [`SemanticLossPolicy::Refuse`]'s own fatal-conversion-issue check — see
/// [`compile_project_with`], which this is a thin, source-compatible wrapper over.
pub fn compile_project(
    snapshot: &Snapshot,
) -> Result<(Grammar, Vec<pg_snapshot::Warning>), GrammarError> {
    let out = compile_project_with(snapshot, CompileOptions::default())?;
    Ok((out.grammar, out.warnings))
}

/// As [`compile_project`], but also returns the conversion-loss measurement derived from the same
/// recorder -- a violated recorder invariant is a bug in this compiler's own bookkeeping, so it
/// panics naming the violation rather than returning a measurement that cannot be trusted.
///
/// Discards the provisional-definition report and uses
/// [`SemanticLossPolicy::MeasureOnly`] so fatal conversion issues remain visible in the measured
/// result without refusing the compilation.
pub fn compile_project_measured(
    snapshot: &Snapshot,
) -> Result<
    (
        Grammar,
        Vec<pg_snapshot::Warning>,
        pg_snapshot::InventoryDelta,
    ),
    GrammarError,
> {
    let out = compile_project_with(
        snapshot,
        CompileOptions {
            semantic_loss: SemanticLossPolicy::MeasureOnly,
        },
    )?;
    Ok((out.grammar, out.warnings, out.inventory))
}

/// Compiles under an explicit [`CompileOptions`], returning every conversion issue (import-stage,
/// every owner's own recorder issue, and this compile's substrate issues) alongside the `Grammar`.
/// Provisional definitions apply to every project; every warning producer records
/// its own coded issue at the point where it decides to warn.
///
/// The issue collector starts from `snapshot.conversion_provenance` (import-stage issues, plus a
/// synthesized fatal `issues::SOURCE_PROVENANCE_UNKNOWN` issue when the source provenance itself
/// is unresolved) before any compiler owner runs, so a graph-to-snapshot failure is never dropped
/// just because this compile stage found nothing wrong of its own. Under
/// [`SemanticLossPolicy::Refuse`], any fatal issue in that combined collection refuses the compile
/// with [`GrammarError::Conversion`]; under [`SemanticLossPolicy::MeasureOnly`] every issue is
/// still returned, but never refused -- reserved for the structural inventory gate, never a
/// production entry point.
pub fn compile_project_with(
    snapshot: &Snapshot,
    options: CompileOptions,
) -> Result<CompileOutput, GrammarError> {
    compile_project_with_options_and_import_warnings(snapshot, options, std::iter::empty())
}

/// Compile a FieldWorks snapshot and merge importer warnings into the compiler's warning set.
/// Importer warnings come first so their linguist-facing wording wins when the compiler reports
/// the same code and source subjects.
pub fn compile_project_with_import_warnings(
    snapshot: &Snapshot,
    import_warnings: impl IntoIterator<Item = pg_snapshot::Warning>,
) -> Result<(Grammar, Vec<pg_snapshot::Warning>), GrammarError> {
    let output = compile_project_with_options_and_import_warnings(
        snapshot,
        CompileOptions::default(),
        import_warnings,
    )?;
    Ok((output.grammar, output.warnings))
}

/// Compile with explicit options and importer warnings, preserving the full compiler report.
/// Importer wording wins when the compiler reports the same code and source subjects.
pub fn compile_project_with_options_and_import_warnings(
    snapshot: &Snapshot,
    options: CompileOptions,
    import_warnings: impl IntoIterator<Item = pg_snapshot::Warning>,
) -> Result<CompileOutput, GrammarError> {
    compile_project_inner(snapshot, options, import_warnings, false)
}

/// As [`compile_project_with_options_and_import_warnings`], for callers that read only `grammar`, `warnings`, `substrate` and `issues`: the facts-only inventory, load decisions and lineage publication are never built, so those `CompileOutput` fields (and a refusal's facts fields) come back empty. The `Grammar`, the warnings and any refusal are the same.
pub fn compile_project_grammar_only_with_import_warnings(
    snapshot: &Snapshot,
    options: CompileOptions,
    import_warnings: impl IntoIterator<Item = pg_snapshot::Warning>,
) -> Result<CompileOutput, GrammarError> {
    compile_project_inner(snapshot, options, import_warnings, true)
}

/// Turns a selection-recorder invariant failure into a [`GrammarError::Semantic`] that names the lexical entry (headword and guid) owning the offending key, so a bookkeeping gap in one entry never panics the whole compile.
pub(crate) fn check_recorder_invariants(
    snapshot: &Snapshot,
    recorder: &SelectionRecorder,
) -> Result<(), GrammarError> {
    let Err(violation) = recorder.check_invariants() else {
        return Ok(());
    };
    let owner = snapshot
        .lexicon
        .entries
        .iter()
        .find(|entry| {
            violation.contains(entry.guid.as_str())
                || entry.msas.iter().any(|msa| violation.contains(msa.guid()))
        })
        .map(|entry| {
            let name = entry_headword(entry, None).unwrap_or("unnamed entry");
            format!("lexical entry '{name}' ({})", entry.guid)
        })
        .unwrap_or_else(|| "an unidentified source object".to_string());
    Err(GrammarError::Semantic(format!(
        "selection recorder invariant violated for {owner}: {violation}"
    )))
}

fn compile_project_inner(
    snapshot: &Snapshot,
    options: CompileOptions,
    import_warnings: impl IntoIterator<Item = pg_snapshot::Warning>,
    lean: bool,
) -> Result<CompileOutput, GrammarError> {
    require_default_vernacular_ws(snapshot)?;
    let mut external_issues: Vec<ConversionIssue> =
        snapshot.conversion_provenance.import_issues.clone();
    let provenance_error = snapshot
        .conversion_provenance
        .validate()
        .err()
        .map(|error| format!("invalid conversion provenance: {error:?}"));
    if provenance_error.is_some()
        || snapshot.conversion_provenance.source_inventory_status == SourceInventoryStatus::Unknown
    {
        external_issues.push(ConversionIssue {
            code: issues::SOURCE_PROVENANCE_UNKNOWN,
            class: IssueClass::AmbiguousSource,
            source: None,
            fatal: true,
            message: provenance_error.unwrap_or_else(|| "conversion provenance is unknown; cannot certify this conversion's completeness".to_string()),
        });
    }
    let mut issues = external_issues.clone();

    let (
        grammar,
        recorder,
        substrate,
        substrate_issues,
        owner_warnings,
        environment_resolutions,
        allomorph_gates,
    ) = compile_project_recording_with(snapshot, lean)?;
    check_recorder_invariants(snapshot, &recorder)?;
    let (recorded_inventory, recorded_issues, load_decisions) =
        recorder.finish_with_load_decisions();
    let (compiled_outputs, allomorph_output_ids, compiled_mappings, compiled_allomorph_order) =
        if lean {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        } else {
            let compiled_outputs = lineage::compiled_outputs(&grammar);
            let allomorph_output_ids = (0..grammar.allomorph_owners.len())
                .map(|index| compiled_outputs.allomorph(AllomorphId(index as u32)))
                .collect();
            let (compiled_mappings, compiled_allomorph_order) =
                lineage::publish(snapshot, &grammar, &compiled_outputs, &load_decisions);
            (
                compiled_outputs.outputs().to_vec(),
                allomorph_output_ids,
                compiled_mappings,
                compiled_allomorph_order,
            )
        };
    issues.extend(recorded_issues.iter().cloned());
    issues.extend(substrate_issues.iter().cloned());
    let mut warnings: Vec<_> = import_warnings.into_iter().collect();
    warnings.extend(warnings::from_import_issues(
        snapshot,
        &external_issues,
        &warnings,
    ));
    warnings.extend(warnings::from_import_issues(
        snapshot,
        &recorded_issues,
        &owner_warnings,
    ));
    warnings.extend(owner_warnings);
    warnings.extend(warnings::from_issues(snapshot, &substrate_issues));
    warnings::add_open_targets(snapshot, &mut warnings);
    let warnings = warnings::deduplicate(warnings);
    let inventory = InventoryDelta::from_stage(recorded_inventory, recorded_issues);

    let refuses = options.semantic_loss == SemanticLossPolicy::Refuse
        && issues.iter().any(|issue| issue.fatal);
    if refuses {
        return Err(ConversionError {
            issues,
            warnings,
            substrate,
            inventory,
            load_decisions,
            environment_resolutions,
            compiled_outputs,
            compiled_mappings,
            compiled_allomorph_order,
            allomorph_gates,
        }
        .into());
    }

    Ok(CompileOutput {
        grammar,
        issues,
        warnings,
        substrate,
        inventory,
        load_decisions,
        environment_resolutions,
        compiled_outputs,
        allomorph_output_ids,
        compiled_mappings,
        compiled_allomorph_order,
        allomorph_gates,
    })
}

/// What `compile_project_recording_with` yields: the grammar, recording seams, and owner-published warning subjects.
pub(crate) type CompiledProject = (
    Grammar,
    SelectionRecorder,
    SubstrateReport,
    Vec<ConversionIssue>,
    Vec<pg_snapshot::Warning>,
    Vec<EnvironmentResolution>,
    Vec<AllomorphGateOutcome>,
);

/// Each category and inflection class mapped to its descendants, self included, as the compiler expands them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct DescendantClosures {
    /// Category guid to the guids of itself and every subcategory below it.
    pub categories: BTreeMap<String, Vec<String>>,
    /// Inflection-class guid to the guids of itself and every subclass below it.
    pub inflection_classes: BTreeMap<String, Vec<String>>,
}

/// The descendant expansion the compiler uses for required-side references, read without compiling.
pub fn descendant_closures(snapshot: &Snapshot) -> Result<DescendantClosures, GrammarError> {
    let mut recorder = SelectionRecorder::for_stage(pg_snapshot::LoadPipelineStage::Compile);
    let mpr = mpr::build(snapshot, &mut recorder)?;
    let (_, pos) = features::build_syn_features(snapshot, &mut recorder)?;
    let categories = pos
        .guids()
        .map(|guid| (guid.to_string(), pos.descendant_guids(guid)))
        .collect();
    let inflection_classes = mpr
        .infl_class_guids()
        .map(|guid| (guid.to_string(), mpr.infl_class_descendant_guids(guid)))
        .collect();
    Ok(DescendantClosures {
        categories,
        inflection_classes,
    })
}

/// As [`compile_project`], but also returns the [`SelectionRecorder`], [`SubstrateReport`], and
/// substrate-only issues and owner warnings -- the seams the measured API and [`compile_project_with`]
/// read. Recording happens before
/// `reachability::compact_mrules`/`trim_unreachable_morpheme_coocurrence`/`natclass::compact_to_referenced`
/// run, so `represented` is a pre-compaction claim, not a claim about the returned `Grammar` after
/// compaction.
#[cfg(test)]
pub(crate) fn compile_project_recording(
    snapshot: &Snapshot,
) -> Result<CompiledProject, GrammarError> {
    compile_project_recording_with(snapshot, false)
}

/// Compile with the full recorder or the grammar-only recorder (see [`SelectionRecorder::lean_for_stage`]).
pub(crate) fn compile_project_recording_with(
    snapshot: &Snapshot,
    lean: bool,
) -> Result<CompiledProject, GrammarError> {
    let stage = pg_snapshot::LoadPipelineStage::Compile;
    let mut recorder = if lean {
        SelectionRecorder::lean_for_stage(stage)
    } else {
        SelectionRecorder::for_stage(stage)
    };
    let mut lineage = Lineage::default();
    if !lean {
        inventory::seed_authored_from_snapshot(&mut recorder, snapshot);
    }

    // --- MPR feature groups: inflection classes, exception features, lexEntryInflTypes --------
    let mpr = mpr::build(snapshot, &mut recorder)?;

    // --- POS + syntactic feature system (POS = feature 0; head = feature 1, always present) ---
    let (syn, pos) = features::build_syn_features(snapshot, &mut recorder)?;

    // --- phonological feature system -----------------------------------------------------------
    let phon_features = features::build_phon_features(snapshot, &mut recorder)?;

    // --- text usage: owners publish literal text they already selected, for substrate inference -
    let mut substrate_issues: Vec<ConversionIssue> = Vec::new();
    lexicon::collect_text_uses(snapshot, &mut recorder);
    affixes::collect_text_uses(snapshot, &mut recorder);

    // Authored definitions take precedence over provisional definitions.
    let raw = chardef::build_raw(snapshot, &phon_features, &mut recorder)?;
    let authored_boundary_reps: hashbrown::HashSet<String> = snapshot
        .phonology
        .boundary_markers
        .iter()
        .flat_map(|b| {
            chardef::boundary_representations(
                b,
                snapshot
                    .project
                    .vernacular_writing_systems
                    .first()
                    .map(String::as_str),
            )
        })
        .map(|representation| crate::nfd::nfd(&representation))
        .collect();
    let substrate::SubstrateCompletion {
        raw: completed_raw,
        report: substrate_report,
        issues: complete_issues,
    } = substrate::complete(
        recorder.text_uses(),
        &snapshot.project.exemplar_characters,
        &authored_boundary_reps,
        raw,
        &phon_features,
    );
    substrate_issues.extend(complete_issues);
    let chardef::CharDefBuild {
        table: mut char_table,
        phoneme_of,
        boundary_of,
        null_bdry,
        morph_bdry,
        duplicate_skipped,
    } = chardef::finalize(snapshot, completed_raw, &phon_features, &mut recorder)?;
    let table_id = TableId(0);
    for definition in substrate_report
        .inferred_segments
        .iter()
        .chain(&substrate_report.inferred_boundaries)
    {
        let id = char_table
            .lookup_nfd(&crate::nfd::nfd(&definition.representation))
            .expect("provisional definition was finalized");
        char_table.mark_provisional(id);
    }

    // --- natural classes (+ synthetic "Any") ----------------------------------------------------
    let natclass::NatClassBuild {
        defs: natural_classes,
        by_guid: natclass_by_guid,
        by_name: natclass_by_name,
        any: any_nc,
        last_unnamed: natclass_last_unnamed,
        dropped: dropped_classes,
    } = natclass::build(
        snapshot,
        &phon_features,
        &phoneme_of,
        &duplicate_skipped,
        &mut recorder,
        &mut lineage,
    );

    // --- grammar-tier FS interner: the empty FS is interned first (FsId 0) ---------------------
    let mut fs_interner: Interner<FeatureStruct> = Interner::with_capacity(64);
    let empty = fs_interner.intern(FeatureStruct::EMPTY);
    debug_assert_eq!(empty, pg_featstruct::FsId(0));

    // --- stem names ------------------------------------------------------------------------------
    let (stem_names, stem_name_by_guid) =
        features::build_stem_names(snapshot, &syn, &pos, &mut fs_interner, &mut recorder);

    let mut env_by_guid = HashMap::new();
    for e in &snapshot.phonology.environments {
        env_by_guid.insert(e.guid.as_str(), e);
    }

    // Every reference to a skipped or unloadable definition, or to a dropped class, is a skip-caused loss.
    let mut skipped_references = duplicate_skipped.clone();
    skipped_references.extend(dropped_classes);
    // HCLoader.cs 2744-2756: a phoneme without a representation, or a boundary marker left out, has no `m_charDefs` entry either.
    skipped_references.extend(
        snapshot
            .phonology
            .phonemes
            .iter()
            .filter(|p| !phoneme_of.contains_key(&p.guid))
            .map(|p| p.guid.clone()),
    );
    skipped_references.extend(
        snapshot
            .phonology
            .boundary_markers
            .iter()
            .filter(|b| !boundary_of.contains_key(&b.guid))
            .map(|b| b.guid.clone()),
    );
    let msa_merge = msa_merge::MsaMerge::new(snapshot)?;
    let ctx = Ctx {
        snapshot,
        phon: &phon_features,
        table: &char_table,
        table_id,
        natclass_by_guid: &natclass_by_guid,
        natclass_by_name: &natclass_by_name,
        natural_class_defs: &natural_classes,
        any_nc,
        null_bdry,
        morph_bdry,
        phoneme_of: &phoneme_of,
        boundary_of: &boundary_of,
        duplicate_skipped: &skipped_references,
        skip_reference_pending: std::cell::Cell::new(false),
        dropped_nodes: RefCell::new(Vec::new()),
        syn: &syn,
        pos: &pos,
        stem_name_by_guid: &stem_name_by_guid,
        mpr: &mpr,
        env_by_guid: &env_by_guid,
        default_vernacular_ws: snapshot.project.vernacular_writing_systems.first().cloned(),
        default_analysis_ws: snapshot.project.analysis_writing_systems.first().cloned(),
        recorder: RefCell::new(recorder),
        environment_resolutions: RefCell::new(BTreeMap::new()),
        owner_warnings: RefCell::new(Vec::new()),
        lineage: RefCell::new(lineage),
        pending_rule_refusals: RefCell::new(Vec::new()),
        allomorph_gates: RefCell::new(GateOutcomes::default()),
        msa_merge: &msa_merge,
    };

    let mut acc = Acc {
        fs_interner,
        mrules: Vec::new(),
        morphemes: Vec::new(),
        allomorph_owners: Vec::new(),
        allomorph_sources: Vec::new(),
        templates: Vec::new(),
        entries: Vec::new(),
        allomorph_guid_index: HashMap::new(),
        allomorph_key_counts: HashMap::new(),
        circumfix_half_guids: HashSet::new(),
        msa_guid_index: HashMap::new(),
        slot_rules: HashMap::new(),
    };

    // Strata: Morphology (unordered), Clitics (unordered), Surface (linear), then reshaped by the `Strata` parser parameter when one is set (`strata::create`).
    let strata_text = snapshot
        .morphology
        .parser_parameters
        .strata
        .as_deref()
        .filter(|s| !s.trim().is_empty());
    let strata_key =
        InventoryKey::setting(pg_snapshot::InventoryKind::StrataConfiguration, "Strata");
    if strata_text.is_some() {
        ctx.considered(strata_key.clone());
        ctx.selected(strata_key.clone());
    }
    {
        let not_on_clitics_key =
            InventoryKey::setting(pg_snapshot::InventoryKind::ParserSetting, "notOnClitics");
        ctx.considered(not_on_clitics_key.clone());
        ctx.selected(not_on_clitics_key.clone());
        ctx.represented(not_on_clitics_key);
        let no_default_compounding_key = InventoryKey::setting(
            pg_snapshot::InventoryKind::ParserSetting,
            "noDefaultCompounding",
        );
        ctx.considered(no_default_compounding_key.clone());
        ctx.selected(no_default_compounding_key.clone());
        ctx.represented(no_default_compounding_key);
        let deletion_reapplications_key = InventoryKey::setting(
            pg_snapshot::InventoryKind::ParserSetting,
            "deletionReapplications",
        );
        ctx.considered(deletion_reapplications_key.clone());
        ctx.selected(deletion_reapplications_key.clone());
        ctx.represented(deletion_reapplications_key);
        let merge_msas_key =
            InventoryKey::setting(pg_snapshot::InventoryKind::ParserSetting, "mergeMsas");
        ctx.considered(merge_msas_key.clone());
        ctx.selected(merge_msas_key.clone());
        ctx.represented(merge_msas_key);
        for setting in MORPHER_SETTINGS {
            let key = InventoryKey::setting(pg_snapshot::InventoryKind::ParserSetting, *setting);
            ctx.considered(key.clone());
            ctx.selected(key.clone());
            ctx.represented(key);
        }
    }
    // --- compound rules (defaults if none authored) ----------------------------------------------
    let mut morphology_mrules: Vec<MRuleId> = Vec::new();
    compounding::build(snapshot, &ctx, &mut acc, &mut morphology_mrules)?;

    // --- lexicon: stems + variants + affix rules -------------------------------------------------
    let mut clitic_mrules: Vec<MRuleId> = Vec::new();
    let mut morphology_entries: Vec<LexEntryId> = Vec::new();
    let mut clitic_entries: Vec<LexEntryId> = Vec::new();
    lexicon::build(
        &ctx,
        &mut acc,
        &mut morphology_mrules,
        &mut clitic_mrules,
        &mut morphology_entries,
        &mut clitic_entries,
    )?;

    // --- affix templates (+ null-affix synthesis for irregular-form slots) ---------------------
    let morphology_templates = templates::build(snapshot, &ctx, &mut acc)?;
    templates::record_unconsidered_slots(snapshot, &ctx);

    // --- phonological rules ----------------------------------------------------------------------
    let (prules, morphology_prules, clitic_prules, skipped_prules) = rules::build(snapshot, &ctx)?;
    rules::record_unreferenced_feature_constraints(snapshot, &ctx);

    // Ad-hoc co-occurrence rules: post-hoc, run after every entry/rule is loaded so the guid -> registry maps are fully populated. A morpheme is registered under the MSA it was built from (`source_msa_guid`), so a variant entry's copy sits beside its main entry's, as HCLoader's `m_morphemes[msa]`; synthetic morphemes with no MSA fall back to their `xml_key`.
    for (i, m) in acc.morphemes.iter().enumerate() {
        let guid = m.source_msa_guid.as_ref().unwrap_or(&m.xml_key);
        acc.msa_guid_index
            .entry(guid.clone())
            .or_default()
            .push(MorphemeId(i as u32));
    }
    strata_assign_co_occurrence(snapshot, &ctx, &mut acc);
    environment::record_unattempted(snapshot, &ctx);
    let mut strata = vec![
        StratumDef {
            name: Some("Morphology".to_string()),
            table: table_id,
            mrule_order: MorphRuleOrder::Unordered,
            prules: morphology_prules,
            mrules: morphology_mrules,
            templates: morphology_templates,
            entries: morphology_entries,
        },
        StratumDef {
            name: Some("Clitics".to_string()),
            table: table_id,
            mrule_order: MorphRuleOrder::Unordered,
            prules: clitic_prules,
            mrules: clitic_mrules,
            templates: Vec::new(),
            entries: clitic_entries,
        },
        StratumDef {
            name: Some("Surface".to_string()),
            table: table_id,
            mrule_order: MorphRuleOrder::Linear,
            prules: Vec::new(),
            mrules: Vec::new(),
            templates: Vec::new(),
            entries: Vec::new(),
        },
    ];
    if let Some(text) = strata_text {
        let groups = strata::parse(text);
        let named = strata::Named {
            snapshot,
            prules: &prules,
            mrules: &acc.mrules,
            templates: &acc.templates,
            entries: &acc.entries,
        };
        let (rebuilt, unknown) = strata::create(strata, &groups, &named, &mut acc.morphemes);
        strata = rebuilt;
        if unknown.is_empty() {
            ctx.represented(strata_key);
        } else {
            ctx.reject(
                strata_key,
                ImportWarningCode::StrataUnknownRule,
                IssueClass::UnrepresentableForHc,
                format!("Unknown rule in Strata: {}.", unknown.join(", ")),
            );
        }
    }

    // The recorder and lineage must leave `ctx` before `Grammar` takes ownership of what `ctx` borrows.
    let owner_warnings = ctx.owner_warnings.into_inner();
    let environment_resolutions = ctx
        .environment_resolutions
        .into_inner()
        .into_values()
        .collect();
    let mut recorder = ctx.recorder.into_inner();
    let lineage = ctx.lineage.into_inner();
    let pending_rule_refusals = ctx.pending_rule_refusals.into_inner();
    let allomorph_gates = ctx.allomorph_gates.into_inner().into_outcomes();

    // `IsTemplateRule` post-pass, exactly mirroring `crate::load::load`'s own post-pass.
    let mut is_template_rule = vec![false; acc.mrules.len()];
    for t in &acc.templates {
        for slot in &t.slots {
            for &mid in &slot.rules {
                is_template_rule[mid.0 as usize] = true;
            }
        }
    }
    for (mid, flag) in is_template_rule.into_iter().enumerate() {
        if let MorphRuleDef::AffixProcess(def) = &mut acc.mrules[mid] {
            def.is_template_rule = flag;
        }
    }

    let mut grammar = Grammar {
        name: Some(snapshot.project.name.clone()),
        phon_features,
        char_tables: vec![char_table],
        syn_features: syn,
        fs_interner: acc.fs_interner,
        mpr_names: mpr.mpr_names,
        mpr_features: mpr.mpr_features,
        mpr_groups: mpr.mpr_groups,
        stem_names,
        families: Vec::new(),
        natural_classes,
        morphemes: acc.morphemes,
        allomorph_owners: acc.allomorph_owners,
        allomorph_sources: acc.allomorph_sources,
        prules,
        skipped_prules,
        skipped_class_members: Vec::new(),
        skipped_pattern_nodes: Vec::new(),
        skipped_allomorph_parts: Vec::new(),
        rejected_kinds: Default::default(),
        unplaced_environments: Default::default(),
        class_names_collide: false,
        mrules: acc.mrules,
        templates: acc.templates,
        entries: acc.entries,
        strata,
        deletion_reapplications: snapshot
            .morphology
            .parser_parameters
            .deletion_reapplications,
        max_stem_count: snapshot
            .morphology
            .parser_parameters
            .max_roots
            .unwrap_or(DEFAULT_MAX_STEM_COUNT),
        always_enforce_final_templates: snapshot.morphology.parser_parameters.make_partials_final,
        merge_equivalent_analyses: snapshot.morphology.parser_parameters.merge_analyses,
        representative_msas: msa_merge.into_representatives(),
        sense_msas: snapshot
            .lexicon
            .entries
            .iter()
            .flat_map(|entry| {
                entry.senses.iter().filter_map(|sense| {
                    Some((
                        sense.guid.clone(),
                        (entry.guid.clone(), sense.msa.as_ref()?.clone()),
                    ))
                })
            })
            .collect(),
        guess_roots: snapshot.morphology.parser_parameters.guess_roots,
    };

    // Mrule + morpheme-co-occurrence reachability compaction (see `reachability::compact_mrules`'s own doc); runs before the natural-class compaction below so an orphan rule's class is correctly treated as unreferenced too.
    let (removed_mrules, removed_allomorph_cooccurrence) =
        reachability::compact_mrules(&mut grammar);
    resolve_pending_rule_refusals(&mut recorder, pending_rule_refusals, &removed_mrules);
    let removed_cooccurrence = reachability::trim_unreachable_morpheme_coocurrence(&mut grammar);

    // `pg-fwdata` extracts every declared natural class unconditionally, so compact to only those actually referenced now that every other compile step has had its chance to resolve one (see `natclass::compact_to_referenced`'s own doc).
    let removed_natclasses =
        natclass::compact_to_referenced(&mut grammar, any_nc, natclass_last_unnamed);

    // Revokes exactly what the four finalizers above report they dropped, via the lineage every owner published at push time -- see `inventory::finalize`'s own doc.
    inventory::finalize(
        snapshot,
        &mut recorder,
        &lineage,
        removed_mrules,
        removed_allomorph_cooccurrence,
        removed_cooccurrence,
        removed_natclasses,
    );

    grammar.rejected_kinds = recorder.rejected_kinds().clone();
    grammar.unplaced_environments = environment::unplaced_environments(snapshot, &grammar);
    grammar.class_names_collide = natclass::source_names_collide(snapshot);

    grammar.shrink_to_fit();
    grammar.final_template_prune_facts()?;

    Ok((
        grammar,
        recorder,
        substrate_report,
        substrate_issues,
        owner_warnings,
        environment_resolutions,
        allomorph_gates,
    ))
}

/// Ad-hoc co-occurrence rules resolved against the now-complete `acc.allomorph_guid_index`/`acc.msa_guid_index` registries; a dangling reference is a warning, never a hard failure.
fn strata_assign_co_occurrence(snapshot: &Snapshot, ctx: &Ctx, acc: &mut Acc) {
    use pg_snapshot::morphology::AdhocProhibition;
    use pg_snapshot::morphology::Adjacency as SnapAdjacency;
    use pg_snapshot::InventoryKind::{AllomorphCoOccurrence, MorphemeCoOccurrence};

    fn adjacency(a: SnapAdjacency) -> CoOccurrenceAdjacency {
        match a {
            SnapAdjacency::Anywhere => CoOccurrenceAdjacency::Anywhere,
            SnapAdjacency::SomewhereToLeft => CoOccurrenceAdjacency::SomewhereToLeft,
            SnapAdjacency::SomewhereToRight => CoOccurrenceAdjacency::SomewhereToRight,
            SnapAdjacency::AdjacentToLeft => CoOccurrenceAdjacency::AdjacentToLeft,
            SnapAdjacency::AdjacentToRight => CoOccurrenceAdjacency::AdjacentToRight,
        }
    }

    // A morpheme owned by an affix mrule might still be pruned as unreachable dead code by reachability compaction; a stem-entry morpheme never is.
    let mut morpheme_owning_mrule: HashMap<u32, MRuleId> = HashMap::new();
    for (i, def) in acc.mrules.iter().enumerate() {
        let morpheme = match def {
            MorphRuleDef::AffixProcess(d) => d.morpheme,
            MorphRuleDef::Realizational(d) => d.morpheme,
            MorphRuleDef::Compounding(_) => continue,
        };
        morpheme_owning_mrule.insert(morpheme.0, MRuleId(i as u32));
    }

    for rule in &snapshot.morphology.adhoc_prohibitions {
        match rule {
            AdhocProhibition::Allomorph {
                guid,
                disabled,
                primary,
                others,
                adjacency: adj,
            } => {
                let key = InventoryKey::object(AllomorphCoOccurrence, guid.clone());
                ctx.considered(key.clone());
                if *disabled {
                    ctx.record_load_decision(pg_snapshot::LoadDecisionDraft {
                        subject: key,
                        pipeline_stage: pg_snapshot::LoadPipelineStage::Compile,
                        context_key: String::new(),
                        disposition: pg_snapshot::LoadDisposition::NotConsidered,
                        loaded: None,
                        reason_code: pg_snapshot::LoadReasonCode::Disabled,
                        effective_value_json: None,
                        issue_code: None,
                    });
                    continue;
                }
                ctx.selected(key.clone());
                let Some(primary_ids) = acc
                    .allomorph_guid_index
                    .get(primary)
                    .filter(|copies| !copies.is_empty())
                    .cloned()
                else {
                    ctx.reject(
                        key,
                        ImportWarningCode::AdhocProhibitionUnresolved,
                        IssueClass::InvalidSource,
                        format!(
                            "ad-hoc allomorph prohibition: primary allomorph {primary:?} does not \
                             resolve; skipped"
                        ),
                    );
                    continue;
                };
                let mut other_copies: Vec<Vec<AllomorphId>> = Vec::with_capacity(others.len());
                let mut unresolved = Vec::new();
                for o in others {
                    match acc.allomorph_guid_index.get(o) {
                        Some(copies) if !copies.is_empty() => other_copies.push(copies.clone()),
                        _ => unresolved.push(o.clone()),
                    }
                }
                if unresolved
                    .iter()
                    .any(|o| acc.circumfix_half_guids.contains(o))
                {
                    // HCLoader finds no `m_allomorphs` entry for a circumfix half and silently emits no rule; warn and drop instead of refusing.
                    ctx.reject(
                        key,
                        ImportWarningCode::AdhocProhibitionUnresolved,
                        IssueClass::InvalidSource,
                        format!(
                            "ad-hoc allomorph prohibition: 'others' names circumfix half \
                             {unresolved:?}, which HCLoader does not register; skipped"
                        ),
                    );
                    continue;
                }
                if !unresolved.is_empty() {
                    // primary_id resolved, so dropping this would silently permit a combination it was authored to prohibit.
                    let message = format!(
                        "ad-hoc allomorph prohibition on active allomorph {primary:?}: \
                         'others' target(s) {unresolved:?} do not resolve; refusing rather \
                         than silently dropping a prohibition on a real allomorph"
                    );
                    // A root-owned copy always survives reachability compaction, so there is nothing to defer. Otherwise every copy is affix-owned and the refusal is fatal while ANY of their mrules survives.
                    let affix_mrules: Vec<MRuleId> = primary_ids
                        .iter()
                        .filter_map(|id| match acc.allomorph_owners[id.0 as usize] {
                            AllomorphOwner::Root(..) => None,
                            AllomorphOwner::Affix(mr, _) => Some(mr),
                        })
                        .collect();
                    if affix_mrules.len() < primary_ids.len() {
                        ctx.refuse(
                            key,
                            ImportWarningCode::AdhocProhibitionUnresolved,
                            IssueClass::InvalidSource,
                            message,
                        );
                    } else {
                        ctx.defer_cooccurrence_refusal(
                            key,
                            ImportWarningCode::AdhocProhibitionUnresolved,
                            IssueClass::InvalidSource,
                            message,
                            affix_mrules,
                        );
                    }
                    continue;
                }
                if other_copies.is_empty() {
                    ctx.reject(
                        key,
                        ImportWarningCode::AdhocProhibitionUnresolved,
                        IssueClass::InvalidSource,
                        "ad-hoc allomorph prohibition: 'others' is empty, nothing to prohibit",
                    );
                    continue;
                }
                // HCLoader.LoadAllomorphCoOccurrenceRules: one Exclude rule per choice of one copy for each 'others' form, attached to every copy of the primary.
                for others_ids in copy_cross_product(&other_copies) {
                    for &primary_id in &primary_ids {
                        let index = allomorph_co_occurrence_len(acc, primary_id);
                        ctx.represent_via(
                            LineageTarget::AllomorphCoOccurrence(primary_id.0, index),
                            key.clone(),
                        );
                        let def = AllomorphCoOccurrenceRuleDef {
                            require: false,
                            others: others_ids.clone(),
                            adjacency: adjacency(*adj),
                            source_guid: Some(guid.clone()),
                        };
                        match acc.allomorph_owners[primary_id.0 as usize] {
                            AllomorphOwner::Root(le, idx) => {
                                acc.entries[le.0 as usize].allomorphs[idx as usize]
                                    .co_occurrence
                                    .push(def);
                            }
                            AllomorphOwner::Affix(mr, idx) => {
                                match &mut acc.mrules[mr.0 as usize] {
                                    MorphRuleDef::AffixProcess(d) => {
                                        d.allomorphs[idx as usize].co_occurrence.push(def)
                                    }
                                    MorphRuleDef::Realizational(d) => {
                                        d.allomorphs[idx as usize].co_occurrence.push(def)
                                    }
                                    MorphRuleDef::Compounding(_) => {}
                                }
                            }
                        }
                    }
                }
            }
            AdhocProhibition::Morpheme {
                guid,
                disabled,
                primary,
                others,
                adjacency: adj,
            } => {
                let key = InventoryKey::object(MorphemeCoOccurrence, guid.clone());
                ctx.considered(key.clone());
                if *disabled {
                    ctx.record_load_decision(pg_snapshot::LoadDecisionDraft {
                        subject: key,
                        pipeline_stage: pg_snapshot::LoadPipelineStage::Compile,
                        context_key: String::new(),
                        disposition: pg_snapshot::LoadDisposition::NotConsidered,
                        loaded: None,
                        reason_code: pg_snapshot::LoadReasonCode::Disabled,
                        effective_value_json: None,
                        issue_code: None,
                    });
                    continue;
                }
                ctx.selected(key.clone());
                // HCLoader.cs:2265-2268: the key morpheme and the others, as their representatives.
                let primary = ctx.msa_merge.representative_guid(primary);
                let Some(primary_ids) = acc
                    .msa_guid_index
                    .get(primary)
                    .filter(|copies| !copies.is_empty())
                    .cloned()
                else {
                    ctx.reject(
                        key,
                        ImportWarningCode::AdhocProhibitionUnresolved,
                        IssueClass::InvalidSource,
                        format!(
                            "ad-hoc morpheme prohibition: primary morpheme {primary:?} does not \
                             resolve; skipped"
                        ),
                    );
                    continue;
                };
                let mut other_copies: Vec<Vec<MorphemeId>> = Vec::with_capacity(others.len());
                let mut unresolved = Vec::new();
                for o in ctx.msa_merge.unique_guids(others) {
                    match acc.msa_guid_index.get(o) {
                        Some(copies) if !copies.is_empty() => other_copies.push(copies.clone()),
                        _ => unresolved.push(o.to_string()),
                    }
                }
                if !unresolved.is_empty() {
                    // primary_ids resolved, so dropping this would silently permit a combination it was authored to prohibit.
                    let message = format!(
                        "ad-hoc morpheme prohibition on active morpheme {primary:?}: \
                         'others' target(s) {unresolved:?} do not resolve; refusing rather \
                         than silently dropping a prohibition on a real morpheme"
                    );
                    // A stem-entry morpheme always survives reachability compaction, so there is nothing to defer. Otherwise every copy is affix-owned and the refusal is fatal while ANY of their mrules survives.
                    let affix_mrules: Vec<MRuleId> = primary_ids
                        .iter()
                        .filter_map(|id| morpheme_owning_mrule.get(&id.0).copied())
                        .collect();
                    if affix_mrules.len() < primary_ids.len() {
                        ctx.refuse(
                            key,
                            ImportWarningCode::AdhocProhibitionUnresolved,
                            IssueClass::InvalidSource,
                            message,
                        );
                    } else {
                        ctx.defer_cooccurrence_refusal(
                            key,
                            ImportWarningCode::AdhocProhibitionUnresolved,
                            IssueClass::InvalidSource,
                            message,
                            affix_mrules,
                        );
                    }
                    continue;
                }
                if other_copies.is_empty() {
                    ctx.reject(
                        key,
                        ImportWarningCode::AdhocProhibitionUnresolved,
                        IssueClass::InvalidSource,
                        "ad-hoc morpheme prohibition: 'others' is empty, nothing to prohibit",
                    );
                    continue;
                }
                // HCLoader.LoadMorphemeCoOccurrenceRules: one Exclude rule per choice of one copy for each 'others' MSA, attached to every copy of the primary.
                for others_ids in copy_cross_product(&other_copies) {
                    for &primary_id in &primary_ids {
                        let index = acc.morphemes[primary_id.0 as usize].co_occurrence.len();
                        ctx.represent_via(
                            LineageTarget::MorphemeCoOccurrence(primary_id.0, index),
                            key.clone(),
                        );
                        acc.morphemes[primary_id.0 as usize].co_occurrence.push(
                            MorphemeCoOccurrenceRuleDef {
                                require: false,
                                others: others_ids.clone(),
                                adjacency: adjacency(*adj),
                                source_guid: Some(guid.clone()),
                            },
                        );
                    }
                }
            }
        }
    }
}

/// Resolves [`PendingRuleRefusal`] severity from the reachability owner's removed-rule facts.
fn resolve_pending_rule_refusals(
    recorder: &mut SelectionRecorder,
    pending: Vec<PendingRuleRefusal>,
    removed_mrules: &[u32],
) {
    for refusal in pending {
        let refusal = if refusal.mrules.iter().all(|m| removed_mrules.contains(&m.0)) {
            refusal.unreachable("owning rule is unreachable after reachability compaction")
        } else {
            refusal
        };
        recorder.rejected(refusal.key, refusal.issue);
    }
}

/// Every way to pick one id from each list, in HCLoader's `Permute` order (first list varies slowest).
fn copy_cross_product<T: Copy>(lists: &[Vec<T>]) -> Vec<Vec<T>> {
    let mut out: Vec<Vec<T>> = vec![Vec::new()];
    for list in lists {
        out = out
            .into_iter()
            .flat_map(|prefix| {
                list.iter().map(move |&id| {
                    let mut next = prefix.clone();
                    next.push(id);
                    next
                })
            })
            .collect();
    }
    out
}

/// The index the about-to-be-pushed co-occurrence rule will occupy on `primary_id`'s own list.
fn allomorph_co_occurrence_len(acc: &Acc, primary_id: AllomorphId) -> usize {
    match acc.allomorph_owners[primary_id.0 as usize] {
        AllomorphOwner::Root(le, idx) => acc.entries[le.0 as usize].allomorphs[idx as usize]
            .co_occurrence
            .len(),
        AllomorphOwner::Affix(mr, idx) => match &acc.mrules[mr.0 as usize] {
            MorphRuleDef::AffixProcess(d) => d.allomorphs[idx as usize].co_occurrence.len(),
            MorphRuleDef::Realizational(d) => d.allomorphs[idx as usize].co_occurrence.len(),
            MorphRuleDef::Compounding(_) => 0,
        },
    }
}

// Shared read-only context + mutable accumulator (mirrors `crate::load`'s `Ro`/`Acc` split).

/// Read-only tables built once, up front, and shared by every later compilation phase.
pub(crate) struct Ctx<'a> {
    pub snapshot: &'a Snapshot,
    pub phon: &'a PhonFeatureSystem,
    pub table: &'a CharDefTable,
    pub table_id: TableId,
    pub natclass_by_guid: &'a HashMap<String, NatClassId>,
    pub natclass_by_name: &'a HashMap<String, NatClassId>,
    pub natural_class_defs: &'a [NaturalClass],
    pub any_nc: NatClassId,
    pub null_bdry: CharDefId,
    pub morph_bdry: CharDefId,
    pub phoneme_of: &'a HashMap<String, CharDefId>,
    pub boundary_of: &'a HashMap<String, CharDefId>,
    /// Phonemes and boundary markers dropped for a duplicate representation; a loss that names one never refuses the load.
    pub duplicate_skipped: &'a hashbrown::HashSet<String>,
    /// Set when a lookup just failed on a definition skipped for a duplicate representation; the next rejection consumes it and is then not fatal.
    skip_reference_pending: std::cell::Cell<bool>,
    /// Pattern nodes dropped for a skipped reference while the current rule is built; `rules::build` reports them against that rule.
    pub(crate) dropped_nodes: RefCell<Vec<String>>,
    pub syn: &'a SynFeatureSystem,
    pub pos: &'a features::PosTable,
    pub stem_name_by_guid: &'a HashMap<String, StemNameId>,
    pub mpr: &'a mpr::MprTables,
    /// Every declared environment, by guid — resolved lazily wherever an allomorph/MSA references one.
    pub env_by_guid: &'a HashMap<&'a str, &'a pg_snapshot::phonology::Environment>,
    pub environment_resolutions: RefCell<BTreeMap<String, EnvironmentResolution>>,
    pub default_vernacular_ws: Option<String>,
    pub default_analysis_ws: Option<String>,
    /// The snapshot-to-grammar selection recorder every owner below writes its considered/selected/represented/rejected/synthesized calls into; behind a `RefCell` since `Ctx` itself is shared by shared reference everywhere.
    pub recorder: RefCell<SelectionRecorder>,
    /// Rich source facts published by the deciding owner, supplementing the coarse inventory issue.
    pub owner_warnings: RefCell<Vec<pg_snapshot::Warning>>,
    /// Which owner published which `represented` keys, read only by `inventory::finalize`.
    pub lineage: RefCell<Lineage>,
    /// Co-occurrence refusals whose primary is affix-owned, so reachability (running after this
    /// context is done) might still prune the primary's own mrule as dead code -- resolved by
    /// `resolve_pending_rule_refusals` once `removed_mrules` is known.
    pub pending_rule_refusals: RefCell<Vec<PendingRuleRefusal>>,
    /// Per-gate effects the owners that read each allomorph's gates actually applied.
    pub allomorph_gates: RefCell<GateOutcomes>,
    /// Which MSA each loader site loads in an MSA's place under `<HC><MergeMSAs>`.
    pub msa_merge: &'a msa_merge::MsaMerge<'a>,
}

/// A selected constraint issue whose owning rule may be removed by reachability compaction.
pub(crate) struct PendingRuleRefusal {
    key: InventoryKey,
    issue: ConversionIssue,
    /// Every rule that keeps the refusal live; it is dead code only when all of them are removed.
    mrules: Vec<MRuleId>,
}

impl PendingRuleRefusal {
    fn unreachable(mut self, reason: &str) -> Self {
        self.issue.class = IssueClass::UnreachableInGrammar;
        self.issue.fatal = false;
        self.issue.message.push_str("; ");
        self.issue.message.push_str(reason);
        self
    }
}

impl Ctx<'_> {
    pub(crate) fn environment_resolution(
        &self,
        env: &pg_snapshot::phonology::Environment,
    ) -> EnvironmentResolution {
        if let Some(result) = self.environment_resolutions.borrow().get(&env.guid) {
            return result.clone();
        }
        let result =
            environment::resolve_environment_expression(&env.guid, &env.representation, self);
        if let Some(token) = result
            .class_tokens
            .iter()
            .find(|token| token.natural_class_index.is_none())
        {
            self.owner_warnings.borrow_mut().push(
                pg_snapshot::Warning::new(
                    ImportWarningCode::EnvironmentMissingNaturalClass,
                    format!(
                        "Environment {:?} names nonexistent natural class {}; the entire environment is discarded, as in FieldWorks and C# HermitCrab.",
                        env.representation, token.token_text
                    ),
                )
                .with_subject(
                    pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::PhEnvironment)
                        .guid(env.guid.clone())
                        .name(env.representation.clone())
                        .field("StringRepresentation"),
                ),
            );
        }
        self.environment_resolutions
            .borrow_mut()
            .insert(env.guid.clone(), result.clone());
        result
    }

    fn abandon_rule_refusals_since(&self, start: usize, reason: &str) {
        let pending: Vec<_> = self
            .pending_rule_refusals
            .borrow_mut()
            .drain(start..)
            .collect();
        let mut recorder = self.recorder.borrow_mut();
        for refusal in pending {
            let refusal = refusal.unreachable(reason);
            recorder.rejected(refusal.key, refusal.issue);
        }
    }

    /// Records an attachment/expansion/setting `key` as sourced (object identities are seeded once in `inventory::seed_authored_from_snapshot` instead).
    pub(crate) fn authored(&self, key: InventoryKey) {
        self.recorder.borrow_mut().authored(key);
    }

    pub(crate) fn considered(&self, key: InventoryKey) {
        self.recorder.borrow_mut().considered(key);
    }

    pub(crate) fn selected(&self, key: InventoryKey) {
        self.recorder.borrow_mut().selected(key);
    }

    pub(crate) fn represented(&self, key: InventoryKey) {
        self.recorder.borrow_mut().represented(key);
    }

    pub(crate) fn represented_with_effective_value(
        &self,
        key: InventoryKey,
        effective_value_json: String,
    ) {
        self.recorder
            .borrow_mut()
            .represented_with_effective_value(key, effective_value_json);
    }

    pub(crate) fn synthesized(&self, key: InventoryKey) {
        self.recorder.borrow_mut().synthesized(key);
    }

    pub(crate) fn record_load_decision(&self, draft: pg_snapshot::LoadDecisionDraft) {
        self.recorder.borrow_mut().record_load_decision(draft);
    }

    /// Whether this compile is grammar-only, so loops whose sole effect is recording inventory can be skipped.
    pub(crate) fn is_lean(&self) -> bool {
        self.recorder.borrow().is_lean()
    }

    pub(crate) fn has_load_decision(&self, key: &InventoryKey) -> bool {
        self.recorder
            .borrow()
            .has_load_decision(key, pg_snapshot::LoadPipelineStage::Compile)
    }

    pub(crate) fn not_considered(&self, key: InventoryKey, reason: pg_snapshot::LoadReasonCode) {
        self.not_considered_in_context(key, String::new(), reason);
    }

    pub(crate) fn not_considered_in_context(
        &self,
        key: InventoryKey,
        context: String,
        reason: pg_snapshot::LoadReasonCode,
    ) {
        self.recorder
            .borrow_mut()
            .not_considered(key, context, reason);
    }

    /// As [`Ctx::represented`], but also publishes `key` into the lineage under `target`, so a
    /// later reachability/reference compaction pass that removes `target` can revoke it by name.
    pub(crate) fn represent_via(&self, target: LineageTarget, key: InventoryKey) {
        inventory::represent_via(
            &mut self.recorder.borrow_mut(),
            &mut self.lineage.borrow_mut(),
            target,
            key,
        );
    }

    /// Records a nonfatal issue at the selected inventory owner.
    pub(crate) fn reject(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        msg: impl Into<String>,
    ) {
        self.reject_with_source(key, code, class, None, msg);
    }

    pub(crate) fn reject_with_subjects(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        warning: pg_snapshot::Warning,
    ) {
        assert_eq!(warning.code, code.wire());
        self.reject(key, code, class, warning.message.clone());
        self.owner_warnings.borrow_mut().push(warning);
    }

    pub(crate) fn reject_with_source(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        source: Option<pg_snapshot::SourceRef>,
        msg: impl Into<String>,
    ) {
        self.record_rejection(key, code, class, source, msg.into(), false);
    }

    /// The message for a reference to `guid` that did not resolve; flags the next rejection as skip-caused when `guid` was skipped for a duplicate representation.
    pub(crate) fn unresolved_reference(&self, what: &str, guid: &str) -> String {
        if self.duplicate_skipped.contains(guid) {
            self.skip_reference_pending.set(true);
        }
        format!("unknown {what} {guid:?}")
    }

    /// Marks the next rejection as skip-caused, for a loss the caller derived from nodes already dropped for a skip.
    pub(crate) fn mark_skip_caused(&self) {
        self.skip_reference_pending.set(true);
    }

    /// Whether `guid` names a definition skipped for a duplicate representation, or a natural class dropped because of one.
    pub(crate) fn is_skipped_reference(&self, guid: &str) -> bool {
        self.duplicate_skipped.contains(guid)
    }

    fn record_rejection(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        source: Option<pg_snapshot::SourceRef>,
        message: String,
        fatal: bool,
    ) {
        let source = source.or_else(|| warnings::source_for_key(self.snapshot, &key));
        let caused_by_skip = self.skip_reference_pending.take();
        let fatal = fatal && !caused_by_skip;
        self.recorder.borrow_mut().rejected(
            key,
            ConversionIssue {
                code,
                class,
                source,
                fatal,
                message,
            },
        );
    }

    /// Publishes one gate effect; see [`GateOutcomes::record`] for how several reads combine.
    pub(crate) fn record_gate(&self, outcome: AllomorphGateOutcome) {
        self.allomorph_gates.borrow_mut().record(outcome);
    }

    pub(crate) fn note(
        &self,
        code: ImportWarningCode,
        class: IssueClass,
        source: SourceRef,
        msg: impl Into<String>,
    ) {
        inventory::note(&mut self.recorder.borrow_mut(), code, class, source, msg);
    }

    /// As [`Ctx::reject`], but fatal -- for a construct attached to something already active, where dropping it would change what the grammar accepts. Fatal refusals are reported through the structured issue result.
    pub(crate) fn refuse(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        msg: impl Into<String>,
    ) {
        self.refuse_with_source(key, code, class, None, msg);
    }

    pub(crate) fn refuse_with_source(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        source: Option<pg_snapshot::SourceRef>,
        msg: impl Into<String>,
    ) {
        self.record_rejection(key, code, class, source, msg.into(), true);
    }

    /// As [`Ctx::refuse`], but for a co-occurrence primary that is affix-owned: reachability
    /// compaction (which runs after this `Ctx` is gone) might still prune the primary's own mrule
    /// as dead code, so the fatal/non-fatal call is deferred to
    /// `resolve_pending_rule_refusals` rather than decided here.
    pub(crate) fn defer_cooccurrence_refusal(
        &self,
        key: InventoryKey,
        code: ImportWarningCode,
        class: IssueClass,
        message: String,
        mrules: Vec<MRuleId>,
    ) {
        let source = warnings::source_for_key(self.snapshot, &key);
        self.defer_rule_refusal(
            key,
            ConversionIssue {
                code,
                class,
                source,
                fatal: true,
                message,
            },
            mrules,
        );
    }

    pub(crate) fn defer_rule_refusal(
        &self,
        key: InventoryKey,
        issue: ConversionIssue,
        mrules: Vec<MRuleId>,
    ) {
        self.pending_rule_refusals
            .borrow_mut()
            .push(PendingRuleRefusal { key, issue, mrules });
    }

    /// The `authored → considered → selected → represented|rejected` sequence every attachment-resolution site repeats; `resolved` picks the branch.
    pub(crate) fn record_attachment(
        &self,
        key: InventoryKey,
        resolved: bool,
        code: ImportWarningCode,
        class: IssueClass,
        msg: impl Into<String>,
    ) {
        self.authored(key.clone());
        self.considered(key.clone());
        self.selected(key.clone());
        if resolved {
            self.represented(key);
        } else {
            self.reject(key, code, class, msg);
        }
    }
}

/// Everything the compiler appends to as it walks the snapshot's strata-worth of content.
pub(crate) struct Acc {
    pub fs_interner: Interner<FeatureStruct>,
    pub mrules: Vec<MorphRuleDef>,
    pub morphemes: Vec<MorphemeInfo>,
    pub allomorph_owners: Vec<AllomorphOwner>,
    pub allomorph_sources: Vec<AllomorphSource>,
    pub templates: Vec<AffixTemplateDef>,
    pub entries: Vec<LexEntryDef>,
    /// Allomorph guid -> every registry id compiled for it (one per stem MSA copy of its entry, as HCLoader's `m_allomorphs` lists), for ad-hoc allomorph-prohibition resolution.
    pub allomorph_guid_index: HashMap<String, Vec<AllomorphId>>,
    /// Allomorphs already keyed per form-guid base, so `snapshot_allomorph_key` can number repeats.
    pub allomorph_key_counts: HashMap<String, u32>,
    /// Prefix and suffix half guids of circumfix entries: HCLoader registers only the lexeme form, so a prohibition naming a half finds nothing and emits no rule.
    pub circumfix_half_guids: HashSet<String>,
    /// MSA guid -> every morpheme registry id built from it (the main entry's, and one per variant entry, clitic stem/rule copy or infl-type copy), for ad-hoc morpheme-prohibition resolution.
    /// Rebuilt from `morphemes[*].source_msa_guid` right before the ad-hoc pass runs (see
    /// `compile_project`); unpopulated (and unused) before then.
    pub msa_guid_index: HashMap<String, Vec<MorphemeId>>,
    /// Affix-template slot guid -> every loaded inflectional-affix rule whose MSA declared that
    /// slot (`MoInflAffMsa.SlotsRC`), in the order those rules were built. Populated by
    /// `affixes::build_affix_rule` while building each `Msa::Inflectional` rule; consumed by
    /// `templates::build` once every entry/MSA has been processed (mirrors HCLoader's own
    /// `slot.Affixes` reverse-reference walk, HCLoader.cs:1704).
    pub slot_rules: HashMap<String, Vec<MRuleId>>,
}

/// The best available string for a `WsForm` list: prefer `preferred_ws`, else the first entry, as `BestAnalysisAlternative`/`BestVernacularAlternative` do. Allomorph forms use `default_ws_form`, which has no fallback.
pub(crate) fn best_ws<'a>(
    forms: &'a [pg_snapshot::WsForm],
    preferred_ws: Option<&str>,
) -> Option<&'a str> {
    if let Some(ws) = preferred_ws {
        if let Some(f) = forms.iter().find(|f| f.ws == ws) {
            return Some(&f.form);
        }
    }
    forms.first().map(|f| f.form.as_str())
}

/// The form in the project's default vernacular writing system only, as HCLoader reads
/// `VernacularDefaultWritingSystem.Text`; `None` when that alternative is absent, never another writing system.
pub(crate) fn default_ws_form<'a>(
    forms: &'a [pg_snapshot::WsForm],
    default_ws: Option<&str>,
) -> Option<&'a str> {
    let ws = default_ws?;
    forms.iter().find(|f| f.ws == ws).map(|f| f.form.as_str())
}

// A snapshot with forms but no vernacular writing system would silently lose every one, so it is refused.
fn require_default_vernacular_ws(snapshot: &Snapshot) -> Result<(), GrammarError> {
    if snapshot.project.vernacular_writing_systems.is_empty()
        && (!snapshot.phonology.phonemes.is_empty()
            || snapshot
                .lexicon
                .entries
                .iter()
                .any(|e| !e.allomorphs.is_empty()))
    {
        return Err(GrammarError::Semantic(
            "the project declares no vernacular writing system (CurVernWss), so no allomorph form or phoneme representation can be read; FieldWorks projects always have one"
                .to_string(),
        ));
    }
    Ok(())
}

/// Every representation in `default_ws` only, as HCLoader reads a phoneme's `VernacularDefaultWritingSystem`; empty when none.
pub(crate) fn default_ws_forms<'a>(
    forms: &'a [pg_snapshot::WsForm],
    default_ws: Option<&str>,
) -> Vec<&'a str> {
    let Some(ws) = default_ws else {
        return Vec::new();
    };
    forms
        .iter()
        .filter(|f| f.ws == ws)
        .map(|f| f.form.as_str())
        .collect()
}

/// FieldWorks' headword: the citation form, else the lexeme form (always the last allomorph).
pub(crate) fn entry_headword<'a>(
    entry: &'a pg_snapshot::lexicon::LexEntry,
    preferred_ws: Option<&str>,
) -> Option<&'a str> {
    let non_empty = |form: &&str| !form.trim().is_empty();
    best_ws(&entry.citation_form, preferred_ws)
        .filter(non_empty)
        .or_else(|| {
            let lexeme_form = entry.allomorphs.last()?;
            best_ws(&lexeme_form.forms, preferred_ws).filter(non_empty)
        })
}

/// Boundary-marker representations (`BestVernacularAlternative`): every one tagged with `preferred_ws` (there may be several — multiple `PhCode`s in
/// the same writing system, e.g. Sena's `m`/`n` phoneme). Falls back to every representation if
/// none matches (tolerant — see `Ctx::default_vernacular_ws`'s doc).
pub(crate) fn ws_forms<'a>(
    forms: &'a [pg_snapshot::WsForm],
    preferred_ws: Option<&str>,
) -> Vec<&'a str> {
    if let Some(ws) = preferred_ws {
        let matched: Vec<&str> = forms
            .iter()
            .filter(|f| f.ws == ws)
            .map(|f| f.form.as_str())
            .collect();
        if !matched.is_empty() {
            return matched;
        }
    }
    forms.iter().map(|f| f.form.as_str()).collect()
}

/// An allomorph's authored form for a human reader, marked as an affix by its morph type (`ta-`, `-ak`, `-x-`); `None` when blank.
pub(crate) fn source_form_text(
    allo: &pg_snapshot::lexicon::Allomorph,
    preferred_ws: Option<&str>,
) -> Option<String> {
    let text = best_ws(&allo.forms, preferred_ws)?.trim();
    if text.is_empty() {
        return None;
    }
    Some(match affixes::shape_of(allo.morph_type) {
        Some(affixes::Shape::Prefix) => format!("{text}-"),
        Some(affixes::Shape::Suffix) => format!("-{text}"),
        Some(affixes::Shape::Infix) => format!("-{text}-"),
        None => text.to_string(),
    })
}

/// `HCLoader.FormatForm` (HCLoader.cs:2573-2576): trim, then replace every space with `.`.
pub(crate) fn format_form(s: &str) -> String {
    s.trim().replace(' ', ".")
}

impl Acc {
    /// The `xml_key` of a snapshot-built allomorph: its source form guid(s) plus how many allomorphs this build already keyed under those guids. A form builds one allomorph per environment pass and a variant entry repeats its main entry's forms, so the guid alone is not unique; the count follows compile order, so the key does not depend on registry ids that reachability compaction later renumbers. Opaque outside one compiled grammar.
    pub(super) fn snapshot_allomorph_key(&mut self, form_guids: &str) -> String {
        let n = self
            .allomorph_key_counts
            .entry(form_guids.to_string())
            .or_insert(0);
        let key = format!("{form_guids}#{n}");
        *n += 1;
        key
    }
}
