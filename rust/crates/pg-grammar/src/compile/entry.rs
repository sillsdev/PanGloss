//! The one compile entry point, [`compile_project`], and what it assembles around the pipeline: refusal under [`SemanticLossPolicy::Refuse`], the warning set, and the facts-only outputs a grammar-only compile skips.

use std::collections::BTreeMap;

use pg_snapshot::{
    ConversionIssue, InventoryDelta, IssueClass, SelectionRecorder, Snapshot, SourceInventoryStatus,
};

use crate::model::AllomorphId;
use crate::GrammarError;

use super::issues::{self, CompileOutput, ConversionError, SubstrateReport};
use super::options::{CompileDetail, CompileOptions, SemanticLossPolicy};
use super::pipeline::compile_project_recording_with;
use super::snapshot_text::{entry_headword, require_default_vernacular_ws};
use super::{features, lineage, mpr, warnings, AllomorphGateOutcome, EnvironmentResolution};
use crate::model::Grammar;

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

/// Compile a `pg-snapshot` `Snapshot` into a runnable `Grammar` and its conversion report; see [`CompileOptions`] for what the options change.
pub fn compile_project(
    snapshot: &Snapshot,
    options: &CompileOptions,
) -> Result<CompileOutput, GrammarError> {
    let lean = options.detail == CompileDetail::GrammarOnly;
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

    let CompiledProject {
        grammar,
        recorder,
        substrate,
        substrate_issues,
        owner_warnings,
        environment_resolutions,
        allomorph_gates,
    } = compile_project_recording_with(snapshot, options.detail, options.include_wfi_glosses)?;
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
    let mut warnings: Vec<_> = options.import_warnings.clone();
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
pub(crate) struct CompiledProject {
    pub grammar: Grammar,
    pub recorder: SelectionRecorder,
    pub substrate: SubstrateReport,
    pub substrate_issues: Vec<ConversionIssue>,
    pub owner_warnings: Vec<pg_snapshot::Warning>,
    pub environment_resolutions: Vec<EnvironmentResolution>,
    pub allomorph_gates: Vec<AllomorphGateOutcome>,
}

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
