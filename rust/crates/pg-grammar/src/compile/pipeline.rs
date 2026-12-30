//! The compile pipeline: builds every table in dependency order, runs the owners over the snapshot, assembles the `Grammar`, and compacts what nothing references.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use hashbrown::HashMap;

use pg_featstruct::{FeatureStruct, Interner};
use pg_snapshot::{ConversionIssue, InventoryKey, SelectionRecorder, Snapshot};

use crate::model::*;
use crate::GrammarError;

use super::acc::Acc;
use super::ctx::Ctx;
use super::entry::CompiledProject;
use super::gates::GateOutcomes;
use super::inventory::{self, Lineage};
use super::options::CompileDetail;
use super::pending_refusal::resolve_pending_rule_refusals;
use super::{
    affixes, chardef, co_occurrence, compounding, environment, features, lexicon, mpr, msa_merge,
    natclass, reachability, rules, strata_assign, substrate, templates, DEFAULT_MAX_STEM_COUNT,
    MORPHER_SETTINGS,
};

/// As [`compile_project_recording_with`] at full detail, for the tests that read the recorder.
#[cfg(test)]
pub(crate) fn compile_project_recording(
    snapshot: &Snapshot,
) -> Result<CompiledProject, GrammarError> {
    compile_project_recording_with(snapshot, CompileDetail::Full, false)
}

/// Compile with the full or the grammar-only recorder; `represented` is recorded before reachability compaction, so it is a pre-compaction claim.
pub(crate) fn compile_project_recording_with(
    snapshot: &Snapshot,
    detail: CompileDetail,
    include_wfi_glosses: bool,
) -> Result<CompiledProject, GrammarError> {
    let lean = detail == CompileDetail::GrammarOnly;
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
        &char_table,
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

    // Strata come from the `Strata` parser parameter when one is set (`strata_assign`); the setting is recorded as selected before any owner runs.
    let strata_config = strata_assign::StrataConfig::select(snapshot, &ctx);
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
    co_occurrence::resolve_co_occurrence(snapshot, &ctx, &mut acc);
    environment::record_unattempted(snapshot, &ctx);
    let strata = strata_assign::assign(
        strata_config,
        snapshot,
        &ctx,
        &mut acc,
        &prules,
        strata_assign::StratumMembers {
            table: table_id,
            morphology_prules,
            clitic_prules,
            morphology_mrules,
            clitic_mrules,
            morphology_templates,
            morphology_entries,
            clitic_entries,
        },
    );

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

    let default_analysis_ws = snapshot
        .project
        .analysis_writing_systems
        .first()
        .map(String::as_str);
    let sense_glosses: BTreeMap<String, String> = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| {
            entry.senses.iter().filter_map(|sense| {
                sense.msa.as_ref()?;
                let gloss =
                    super::snapshot_text::best_ws(&sense.gloss, default_analysis_ws)?.trim();
                (!gloss.is_empty()).then(|| (sense.guid.clone(), gloss.to_string()))
            })
        })
        .collect();
    let default_vernacular_ws = snapshot
        .project
        .vernacular_writing_systems
        .first()
        .map(String::as_str);
    let entry_citation_forms: BTreeMap<String, String> = snapshot
        .lexicon
        .entries
        .iter()
        .filter_map(|entry| {
            let citation =
                super::snapshot_text::best_ws(&entry.citation_form, default_vernacular_ws)?.trim();
            (!citation.is_empty()).then(|| (entry.guid.clone(), citation.to_string()))
        })
        .collect();
    let lexicon_catalog = build_lexicon_catalog(
        snapshot,
        default_analysis_ws,
        default_vernacular_ws,
        include_wfi_glosses,
    );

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
        sense_glosses,
        entry_citation_forms,
        lexicon_catalog: Some(lexicon_catalog),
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

    Ok(CompiledProject {
        grammar,
        recorder,
        substrate: substrate_report,
        substrate_issues,
        owner_warnings,
        environment_resolutions,
        allomorph_gates,
    })
}

fn ws_forms_to_map(forms: &[pg_snapshot::WsForm]) -> BTreeMap<String, String> {
    use unicode_normalization::UnicodeNormalization;
    let mut map = BTreeMap::new();
    for wf in forms {
        let ws = wf.ws.trim();
        let form = wf.form.trim();
        if !ws.is_empty() && !form.is_empty() {
            map.entry(ws.to_string())
                .or_insert_with(|| form.nfc().collect());
        }
    }
    map
}

fn collect_catalog_pos(
    nodes: &[pg_snapshot::PartOfSpeech],
    ws: &str,
    out: &mut BTreeMap<String, crate::catalog::CatalogPos>,
) {
    use unicode_normalization::UnicodeNormalization;
    for pos in nodes {
        let mut abbr = BTreeMap::new();
        let mut name = BTreeMap::new();
        let a = pos.abbreviation.trim();
        if !a.is_empty() {
            abbr.insert(ws.to_string(), a.nfc().collect());
        }
        let n = pos.name.trim();
        if !n.is_empty() {
            name.insert(ws.to_string(), n.nfc().collect());
        }
        out.insert(
            pos.guid.clone(),
            crate::catalog::CatalogPos {
                abbr,
                name,
                catalog_source_id: pos.catalog_source_id.clone(),
            },
        );
        collect_catalog_pos(&pos.children, ws, out);
    }
}

/// The entry's `LexemeFormOA`: `AlternateFormsOS` come first and it is last, so none when it is absent or rejected.
fn lexeme_allomorph<'a>(
    snapshot: &Snapshot,
    entry: &'a pg_snapshot::LexEntry,
) -> Option<&'a pg_snapshot::Allomorph> {
    let missing = snapshot.lexicon.missing_lexeme_forms.contains(&entry.guid);
    entry.allomorphs.last().filter(|_| !missing)
}

fn trim_nfc_str(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.trim().nfc().collect()
}

fn collect_infl_class_labels(
    nodes: &[pg_snapshot::morphology::InflectionClass],
    out: &mut BTreeMap<String, crate::catalog::CatalogLabel>,
) {
    for ic in nodes {
        out.insert(
            ic.guid.clone(),
            crate::catalog::CatalogLabel {
                name: trim_nfc_str(&ic.name),
                abbr: trim_nfc_str(&ic.abbreviation),
            },
        );
        collect_infl_class_labels(&ic.children, out);
    }
}

fn collect_pos_infl_labels(
    nodes: &[pg_snapshot::PartOfSpeech],
    out: &mut BTreeMap<String, crate::catalog::CatalogLabel>,
) {
    for pos in nodes {
        collect_infl_class_labels(&pos.inflection_classes, out);
        collect_pos_infl_labels(&pos.children, out);
    }
}

fn collect_ms_feature_labels(
    fs: &pg_snapshot::feature::FeatureSystem,
    defs: &mut BTreeMap<String, crate::catalog::CatalogLabel>,
    values: &mut BTreeMap<String, crate::catalog::CatalogLabel>,
) {
    for cf in &fs.closed_features {
        defs.insert(
            cf.guid.clone(),
            crate::catalog::CatalogLabel {
                name: trim_nfc_str(&cf.name),
                abbr: trim_nfc_str(&cf.abbreviation),
            },
        );
        for v in &cf.values {
            values.insert(
                v.guid.clone(),
                crate::catalog::CatalogLabel {
                    name: trim_nfc_str(&v.name),
                    abbr: trim_nfc_str(&v.abbreviation),
                },
            );
        }
    }
    for cf in &fs.complex_features {
        defs.insert(
            cf.guid.clone(),
            crate::catalog::CatalogLabel {
                name: trim_nfc_str(&cf.name),
                abbr: trim_nfc_str(&cf.abbreviation),
            },
        );
    }
}

fn record_feature_structure_labels(
    fs: &pg_snapshot::FeatureStructure,
    all_defs: &BTreeMap<String, crate::catalog::CatalogLabel>,
    all_values: &BTreeMap<String, crate::catalog::CatalogLabel>,
    out_defs: &mut BTreeMap<String, crate::catalog::CatalogLabel>,
    out_values: &mut BTreeMap<String, crate::catalog::CatalogLabel>,
) {
    for fv in &fs.values {
        if let Some(label) = all_defs.get(&fv.feature) {
            out_defs
                .entry(fv.feature.clone())
                .or_insert_with(|| label.clone());
        }
        match &fv.value {
            pg_snapshot::FeatureValueKind::Closed { value } => {
                if let Some(label) = all_values.get(value) {
                    out_values
                        .entry(value.clone())
                        .or_insert_with(|| label.clone());
                }
            }
            pg_snapshot::FeatureValueKind::Complex { value } => {
                record_feature_structure_labels(value, all_defs, all_values, out_defs, out_values);
            }
        }
    }
}

fn build_lexicon_catalog(
    snapshot: &Snapshot,
    default_analysis_ws: Option<&str>,
    default_vernacular_ws: Option<&str>,
    include_wfi_glosses: bool,
) -> crate::catalog::CatalogLexicon {
    use crate::catalog::{
        CatalogAllomorph, CatalogEntry, CatalogLabel, CatalogLexicon, CatalogMsa, CatalogMsaKind,
        CatalogSense,
    };
    use pg_snapshot::Msa;

    let pos_ws = default_analysis_ws.unwrap_or("en");
    let mut parts_of_speech = BTreeMap::new();
    collect_catalog_pos(
        &snapshot.morphology.parts_of_speech,
        pos_ws,
        &mut parts_of_speech,
    );
    let mut all_infl_classes: BTreeMap<String, CatalogLabel> = BTreeMap::new();
    collect_pos_infl_labels(&snapshot.morphology.parts_of_speech, &mut all_infl_classes);
    let mut all_feature_defs: BTreeMap<String, CatalogLabel> = BTreeMap::new();
    let mut all_feature_values: BTreeMap<String, CatalogLabel> = BTreeMap::new();
    collect_ms_feature_labels(
        &snapshot.feature_systems.morphosyntactic,
        &mut all_feature_defs,
        &mut all_feature_values,
    );
    // Keep only labels and deduplicated feature structures referenced by stem MSAs.
    let mut inflection_classes: BTreeMap<String, CatalogLabel> = BTreeMap::new();
    let mut feature_defs: BTreeMap<String, CatalogLabel> = BTreeMap::new();
    let mut feature_values: BTreeMap<String, CatalogLabel> = BTreeMap::new();
    let mut feature_sets: Vec<pg_snapshot::FeatureStructure> = Vec::new();
    let mut feature_set_ids: hashbrown::HashMap<pg_snapshot::FeatureStructure, u32> =
        hashbrown::HashMap::new();

    let mut entries = BTreeMap::new();
    for entry in &snapshot.lexicon.entries {
        let citation_form = ws_forms_to_map(&entry.citation_form);
        let lexeme = lexeme_allomorph(snapshot, entry);
        let lexeme_form = lexeme
            .map(|a| ws_forms_to_map(&a.forms))
            .unwrap_or_default();
        let homograph = snapshot
            .lexicon
            .homograph_numbers
            .get(&entry.guid)
            .copied()
            .filter(|&n| n > 0);
        let allomorphs = entry
            .allomorphs
            .iter()
            .map(|a| CatalogAllomorph {
                id: a.guid.clone(),
                forms: ws_forms_to_map(&a.forms),
                morph_type: a.morph_type,
            })
            .collect();
        let senses = entry
            .senses
            .iter()
            .map(|s| CatalogSense {
                id: s.guid.clone(),
                gloss: ws_forms_to_map(&s.gloss),
                definition: ws_forms_to_map(&s.definition),
                msa_id: s.msa.clone(),
            })
            .collect();
        let msas = entry
            .msas
            .iter()
            .map(|m| match m {
                Msa::Stem {
                    guid,
                    part_of_speech,
                    inflection_class,
                    features,
                    ..
                } => {
                    if let Some(ic_guid) = inflection_class.as_deref() {
                        if let Some(label) = all_infl_classes.get(ic_guid) {
                            inflection_classes
                                .entry(ic_guid.to_string())
                                .or_insert_with(|| label.clone());
                        }
                    }
                    let feature_set =
                        features
                            .as_ref()
                            .filter(|fs| !fs.values.is_empty())
                            .map(|fs| {
                                if let Some(&idx) = feature_set_ids.get(fs) {
                                    return idx;
                                }
                                record_feature_structure_labels(
                                    fs,
                                    &all_feature_defs,
                                    &all_feature_values,
                                    &mut feature_defs,
                                    &mut feature_values,
                                );
                                let idx = u32::try_from(feature_sets.len())
                                    .expect("feature_sets index fits in u32");
                                feature_sets.push(fs.clone());
                                feature_set_ids.insert(fs.clone(), idx);
                                idx
                            });
                    CatalogMsa {
                        id: guid.clone(),
                        kind: CatalogMsaKind::Stem,
                        part_of_speech: part_of_speech.clone(),
                        from_part_of_speech: None,
                        to_part_of_speech: None,
                        sem_ops: None,
                        inflection_class: inflection_class.clone(),
                        feature_set,
                    }
                }
                Msa::Inflectional {
                    guid,
                    part_of_speech,
                    ..
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Inflectional,
                    part_of_speech: part_of_speech.clone(),
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
                Msa::Derivational {
                    guid,
                    from_part_of_speech,
                    to_part_of_speech,
                    ..
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Derivational,
                    part_of_speech: None,
                    from_part_of_speech: from_part_of_speech.clone(),
                    to_part_of_speech: to_part_of_speech.clone(),
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
                Msa::Unclassified {
                    guid,
                    part_of_speech,
                } => CatalogMsa {
                    id: guid.clone(),
                    kind: CatalogMsaKind::Affix,
                    part_of_speech: part_of_speech.clone(),
                    from_part_of_speech: None,
                    to_part_of_speech: None,
                    sem_ops: None,
                    inflection_class: None,
                    feature_set: None,
                },
            })
            .collect();
        let complex_form_links = entry
            .entry_refs
            .iter()
            .filter(|r| r.ref_type() == pg_snapshot::RefType::ComplexForm)
            .map(|r| crate::catalog::CatalogComplexFormLink {
                components: r.component_lexemes().to_vec(),
            })
            .collect();
        let is_abstract = lexeme.is_some_and(|a| a.is_abstract);
        entries.insert(
            entry.guid.clone(),
            CatalogEntry {
                citation_form,
                lexeme_form,
                morph_type: entry.lexeme_morph_type,
                homograph,
                allomorphs,
                senses,
                msas,
                complex_form_links,
                is_abstract,
            },
        );
    }

    #[cfg(not(target_family = "wasm"))]
    let word_forms = super::word_forms::catalog_word_forms(&entries);
    #[cfg(target_family = "wasm")]
    let word_forms = None;
    let wfi_glosses = if include_wfi_glosses {
        snapshot.wfi_glosses.clone()
    } else {
        BTreeMap::new()
    };
    let mut catalog = CatalogLexicon {
        default_analysis_ws: default_analysis_ws.map(str::to_string),
        default_vernacular_ws: default_vernacular_ws.map(str::to_string),
        parts_of_speech,
        entries,
        links_kept: true,
        word_forms,
        translation_revision: None,
        ir_schema_version: None,
        sem_compile_warnings: Vec::new(),
        wfi_glosses,
        inflection_classes,
        feature_defs,
        feature_values,
        feature_sets,
    };
    #[cfg(not(target_family = "wasm"))]
    super::sem_ops::compile_catalog_semantics(snapshot, &mut catalog, default_analysis_ws);
    catalog.translation_revision = Some(catalog.compute_translation_revision());
    catalog
}
