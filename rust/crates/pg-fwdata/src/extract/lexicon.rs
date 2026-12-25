//! `lexicon` snapshot section — see `docs/snapshot-format.md` §6.

use pg_snapshot::{
    AffixProcess, Allomorph, EntryRef, FeatureSystems, InventoryKey, InventoryKind, IssueClass,
    LexEntry, Lexicon, Morphology, Msa, RefType, RuleMapping, Sense, SourceRef,
};

use super::features::extract_feature_structure;
use super::phonology::{first_code_representation, resolve_phon_context};
use super::{tracked_kind, Ctx};
use crate::morphtype::{self, MorphTypeLookup};
use crate::xml::Record;

pub fn extract_lexicon(
    ctx: &mut Ctx,
    _feature_systems: &FeatureSystems,
    _morphology: &Morphology,
) -> Lexicon {
    let order = ctx.graph.lex_entry_order.clone();
    let entries: Vec<LexEntry> = order
        .iter()
        .filter_map(|guid| extract_entry(ctx, guid))
        .collect();
    let ctx: &Ctx = ctx;
    let msa_equality = entries
        .iter()
        .flat_map(|entry| {
            let guids: Vec<&str> = entry.msas.iter().map(Msa::guid).collect();
            super::msa_equality::equal_msas(ctx, &guids)
        })
        .collect();
    let homograph_numbers = entries
        .iter()
        .filter_map(|entry| {
            let num = ctx.get(&entry.guid)?.node.val_int("HomographNumber")?;
            let pos = u32::try_from(num).ok().filter(|&n| n > 0)?;
            Some((entry.guid.clone(), pos))
        })
        .collect();
    let missing_lexeme_forms = entries
        .iter()
        .filter_map(|entry| {
            let lf_guid = ctx.get(&entry.guid)?.node.objsur_one("LexemeForm");
            let survived = lf_guid
                .as_deref()
                .is_some_and(|lf| entry.allomorphs.iter().any(|a| a.guid == lf));
            (!survived).then(|| entry.guid.clone())
        })
        .collect();
    Lexicon {
        entries,
        msa_equality: Some(msa_equality),
        homograph_numbers,
        missing_lexeme_forms,
    }
}

fn extract_entry(ctx: &mut Ctx, guid: &str) -> Option<LexEntry> {
    let rec = ctx.get(guid)?;
    let key = InventoryKey::object(InventoryKind::Entry, guid.to_string());
    ctx.considered(key.clone());
    ctx.selected(key.clone());
    let citation_form = rec.node.ws_forms("CitationForm");
    let lexeme_form_guid = rec.node.objsur_one("LexemeForm");
    if lexeme_form_guid.is_none() {
        ctx.warn_with_subjects(
            super::codes::MISSING_REQUIRED_FIELD,
            format!("lexicon.entries: entry {guid} has no LexemeForm"),
            [ctx.subject_for_record(rec, Some("LexemeForm"))],
        );
    }
    // Alternates first, lexeme form last (HCLoader.cs:263); this order is disjunctive-ordering-significant, not cosmetic.
    let mut allomorph_refs: Vec<_> = rec
        .node
        .objsur_list("AlternateForms")
        .into_iter()
        .map(|guid| (guid, "AlternateForms"))
        .collect();
    allomorph_refs.extend(lexeme_form_guid.map(|guid| (guid, "LexemeForm")));
    let allomorphs: Vec<Allomorph> = allomorph_refs
        .iter()
        .filter_map(|(g, field)| extract_allomorph(ctx, g, rec, field))
        .collect();
    let lexeme_morph_type = match allomorphs.last() {
        Some(a) => a.morph_type,
        None => {
            ctx.warn_with_subjects(
                super::codes::NO_USABLE_ALLOMORPHS,
                format!(
                    "lexicon.entries: entry {guid} has no usable allomorphs; defaulting \
                     lexemeMorphType to stem"
                ),
                [ctx.subject_for_record(rec, Some("LexemeForm"))],
            );
            ctx.synthesized(key.clone());
            pg_snapshot::MorphType::Stem
        }
    };
    let msas: Vec<Msa> = rec
        .node
        .objsur_list("MorphoSyntaxAnalyses")
        .iter()
        .filter_map(|g| extract_msa(ctx, g, rec))
        .collect();
    // Flattens the whole sense tree (not just direct Senses), pre-order, mirroring C#'s `AllSenses` -- needed so `sense_gloss`'s per-MSA lookup can find a subsense's gloss for its own MSA.
    let senses: Vec<Sense> = extract_senses_recursive(ctx, &rec.node.objsur_list("Senses"));
    let entry_refs: Vec<EntryRef> = rec
        .node
        .objsur_list("EntryRefs")
        .iter()
        .filter_map(|g| extract_entry_ref(ctx, g, rec))
        .collect();
    ctx.represented(key);
    Some(LexEntry {
        guid: guid.to_string(),
        citation_form,
        lexeme_morph_type,
        allomorphs,
        msas,
        senses,
        entry_refs,
    })
}

fn resolve_morph_type(
    ctx: &mut Ctx,
    rec: &Record,
    key: &InventoryKey,
    label: &str,
) -> Option<pg_snapshot::MorphType> {
    let Some(mt_guid) = rec.node.objsur_one("MorphType") else {
        let warning = pg_snapshot::Warning::new(
            super::codes::MISSING_REQUIRED_FIELD,
            format!("{label}: {} has no MorphType", rec.guid),
        )
        .with_subject(ctx.subject_for_record(rec, Some("MorphType")));
        ctx.reject_with_warning(
            key.clone(),
            IssueClass::UnrepresentableForHc,
            false,
            Some(SourceRef {
                kind: pg_snapshot::FwClass::from_wire(rec.class),
                id: rec.guid.to_string(),
            }),
            warning,
        );
        return None;
    };
    match morphtype::lookup(&mt_guid) {
        MorphTypeLookup::Known(mt) => Some(mt),
        MorphTypeLookup::Unknown => {
            let name = ctx.best_vernacular(&rec.node.ws_forms("Form"));
            let resolution = ctx.resolve_reference(&mt_guid, "MoMorphType");
            let subjects =
                ctx.subjects_for_reference(&mt_guid, "MoMorphType", resolution, (rec, "MorphType"));
            let mut warning = subjects.into_iter().fold(
                pg_snapshot::Warning::new(
                    super::codes::UNKNOWN_MORPH_TYPE_GUID,
                    format!("Allomorph '{name}' has an unknown morph type and was skipped."),
                ),
                pg_snapshot::Warning::with_subject,
            );
            warning.set_primary_subject_name(name.clone());
            ctx.reject_with_warning(
                key.clone(),
                IssueClass::UnrepresentableForHc,
                false,
                Some(SourceRef {
                    kind: pg_snapshot::FwClass::from_wire(rec.class),
                    id: rec.guid.to_string(),
                }),
                warning,
            );
            None
        }
    }
}

fn extract_allomorph(ctx: &mut Ctx, guid: &str, owner: &Record, field: &str) -> Option<Allomorph> {
    let label = "lexicon.entries.allomorphs";
    let rec = ctx.get(guid)?;
    if !matches!(
        rec.class,
        "MoStemAllomorph" | "MoAffixAllomorph" | "MoAffixProcess"
    ) {
        ctx.warn_with_subjects(
            super::codes::UNEXPECTED_CLASS,
            format!("{label}: {guid} has unexpected class {}", rec.class),
            [
                ctx.subject_for_record(owner, Some(field)),
                ctx.unresolved_subject(guid, "MoForm", Some(field)),
                ctx.subject_for_record(rec, None),
            ],
        );
        return None;
    }
    let kind = tracked_kind(rec.class)?;
    let key = InventoryKey::object(kind, guid.to_string());
    ctx.considered(key.clone());
    ctx.selected(key.clone());
    let morph_type = resolve_morph_type(ctx, rec, &key, label)?;
    let is_abstract = rec.node.val_bool("IsAbstract").unwrap_or(false);
    let forms = rec.node.ws_forms("Form");
    let environments = rec.node.objsur_list("PhoneEnv");
    for env_guid in &environments {
        record_environment_attachment(ctx, rec, env_guid);
    }
    let positions = if rec.class == "MoAffixAllomorph" {
        rec.node.objsur_list("Position")
    } else {
        Vec::new()
    };
    let stem_name = if rec.class == "MoStemAllomorph" {
        rec.node.objsur_one("StemName")
    } else {
        None
    };
    let inflection_classes = if rec.class != "MoStemAllomorph" {
        rec.node.objsur_list("InflectionClasses")
    } else {
        Vec::new()
    };
    let ms_env_features = if rec.class == "MoAffixAllomorph" {
        rec.node
            .objsur_one("MsEnvFeatures")
            .and_then(|g| extract_feature_structure(ctx, &g, label, rec, "MsEnvFeatures"))
            .filter(|fs| !fs.values.is_empty())
    } else {
        None
    };
    let ms_env_part_of_speech = if rec.class == "MoAffixAllomorph" {
        rec.node.objsur_one("MsEnvPartOfSpeech")
    } else {
        None
    };
    let process = if rec.class == "MoAffixProcess" {
        Some(extract_affix_process(ctx, rec))
    } else {
        None
    };
    ctx.represented(key);
    Some(Allomorph {
        guid: guid.to_string(),
        morph_type,
        is_abstract,
        forms,
        environments,
        positions,
        stem_name,
        inflection_classes,
        ms_env_features,
        ms_env_part_of_speech,
        process,
    })
}

/// Records the allomorph→environment attachment; represented only if the referenced `PhEnvironment` was itself represented, otherwise a fatal dangling reference.
fn record_environment_attachment(ctx: &mut Ctx, allomorph: &Record, env_guid: &str) {
    let attachment = InventoryKey::attachment(
        InventoryKind::Environment,
        allomorph.guid.to_string(),
        env_guid.to_string(),
        "environment",
    );
    ctx.authored(attachment.clone());
    ctx.considered(attachment.clone());
    ctx.selected(attachment.clone());
    let env_object = InventoryKey::object(InventoryKind::Environment, env_guid.to_string());
    if ctx.is_represented(&env_object) {
        ctx.represented(attachment);
    } else {
        let mut subjects = vec![ctx.subject_for_record(allomorph, Some("PhoneEnv"))];
        match ctx.get(env_guid) {
            Some(target) if target.class == "PhEnvironment" => {
                subjects.push(ctx.subject_for_record(target, Some("PhoneEnv")));
            }
            Some(target) => {
                subjects.push(ctx.unresolved_subject(env_guid, "PhEnvironment", Some("PhoneEnv")));
                subjects.push(ctx.subject_for_record(target, None));
            }
            None => {
                subjects.push(ctx.unresolved_subject(env_guid, "PhEnvironment", Some("PhoneEnv")))
            }
        }
        let mut warning = pg_snapshot::Warning::new(
            super::codes::DANGLING_REFERENCE,
            format!(
                "lexicon.entries.allomorphs: allomorph {} environment reference \
                 {env_guid} does not resolve to a represented PhEnvironment",
                allomorph.guid
            ),
        );
        warning.subjects.extend(subjects);
        ctx.reject_with_warning(
            attachment,
            IssueClass::InvalidSource,
            true,
            Some(SourceRef {
                kind: pg_snapshot::FwClass::PhEnvironment,
                id: env_guid.to_string(),
            }),
            warning,
        );
    }
}

fn extract_affix_process(ctx: &mut Ctx, rec: &Record) -> AffixProcess {
    let label = "lexicon.entries.allomorphs.process";
    let input_guids = rec.node.objsur_list("Input");
    let input = input_guids
        .iter()
        .filter_map(|g| resolve_phon_context(ctx, g, label, rec, "Input"))
        .collect();
    let output = rec
        .node
        .objsur_list("Output")
        .into_iter()
        .filter_map(|g| extract_rule_mapping(ctx, &g, &input_guids, label, rec))
        .collect();
    AffixProcess { input, output }
}

/// `part` fields are 1-based positions into the owning `MoAffixProcess.InputOS` list, found here by position in `input_guids`.
fn extract_rule_mapping(
    ctx: &mut Ctx,
    guid: &str,
    input_guids: &[String],
    label: &str,
    owner: &Record,
) -> Option<RuleMapping> {
    let rec = ctx.get(guid)?;
    let part_index = |ctx: &mut Ctx, content_guid: &str| -> Option<u32> {
        match input_guids.iter().position(|g| g == content_guid) {
            Some(i) => Some((i + 1) as u32),
            None => {
                let mut subjects = vec![ctx.subject_for_record(rec, Some("Content"))];
                match ctx.get(content_guid) {
                    Some(target) => subjects.push(ctx.subject_for_record(target, Some("Content"))),
                    None => subjects.push(ctx.unresolved_subject(
                        content_guid,
                        "PhonContext",
                        Some("Content"),
                    )),
                }
                ctx.warn_with_subjects(
                    super::codes::REFERENCE_NOT_IN_SCOPE,
                    format!(
                        "{label}: {guid} references {content_guid}, which is not a member of \
                         this affix process's Input list"
                    ),
                    subjects,
                );
                None
            }
        }
    };
    match rec.class {
        "MoInsertNC" => {
            let natural_class = rec.node.objsur_one("Content")?;
            Some(RuleMapping::InsertNaturalClass { natural_class })
        }
        "MoCopyFromInput" => {
            let content_guid = rec.node.objsur_one("Content")?;
            let part = part_index(ctx, &content_guid)?;
            Some(RuleMapping::CopyFromInput { part })
        }
        "MoInsertPhones" => {
            let terms = rec.node.objsur_list("Content");
            // HCLoader adds no step for an empty Content list, and rejects the whole process when any unit has no representation (HCLoader.cs:1437-1452); an empty text here makes the compiler reject it.
            if terms.is_empty() {
                return None;
            }
            let mut text = String::new();
            for term_guid in terms {
                match first_code_representation(ctx, &term_guid) {
                    Some(s) => text.push_str(&s),
                    None => {
                        let mut subjects = vec![ctx.subject_for_record(rec, Some("Content"))];
                        match ctx.get(&term_guid) {
                            Some(target)
                                if matches!(target.class, "PhPhoneme" | "PhBdryMarker") =>
                            {
                                subjects.push(ctx.subject_for_record(target, Some("Content")));
                            }
                            Some(target) => {
                                subjects.push(ctx.unresolved_subject(
                                    &term_guid,
                                    "PhPhoneme",
                                    Some("Content"),
                                ));
                                subjects.push(ctx.subject_for_record(target, None));
                            }
                            None => subjects.push(ctx.unresolved_subject(
                                &term_guid,
                                "PhPhoneme",
                                Some("Content"),
                            )),
                        }
                        ctx.warn_with_subjects(
                            super::codes::EMPTY_REPRESENTATION,
                            format!(
                                "{label}: {guid} could not resolve a representation for terminal \
                                 unit {term_guid}"
                            ),
                            subjects,
                        );
                        text.clear();
                        break;
                    }
                }
            }
            Some(RuleMapping::InsertSegments { text })
        }
        "MoModifyFromInput" => {
            let content_guid = rec.node.objsur_one("Content")?;
            let part = part_index(ctx, &content_guid)?;
            let natural_class = rec.node.objsur_one("Modification")?;
            Some(RuleMapping::ModifyFromInput {
                part,
                natural_class,
            })
        }
        other => {
            ctx.warn_with_subjects(
                super::codes::UNEXPECTED_CLASS,
                format!("{label}: {guid} has unexpected class {other}"),
                [
                    ctx.subject_for_record(owner, Some("Output")),
                    ctx.unresolved_subject(guid, "MoRuleMapping", Some("Output")),
                    ctx.subject_for_record(rec, None),
                ],
            );
            None
        }
    }
}

fn extract_msa(ctx: &mut Ctx, guid: &str, owner: &Record) -> Option<Msa> {
    let label = "lexicon.entries.msas";
    let rec = ctx.get(guid)?;
    let key = tracked_kind(rec.class).map(|kind| InventoryKey::object(kind, guid.to_string()));
    if let Some(key) = &key {
        ctx.considered(key.clone());
        ctx.selected(key.clone());
    }
    let msa = match rec.class {
        "MoStemMsa" => {
            let features = rec
                .node
                .objsur_one("MsFeatures")
                .and_then(|g| extract_feature_structure(ctx, &g, label, rec, "MsFeatures"))
                .filter(|fs| !fs.values.is_empty());
            Some(Msa::Stem {
                guid: guid.to_string(),
                part_of_speech: rec.node.objsur_one("PartOfSpeech"),
                inflection_class: rec.node.objsur_one("InflectionClass"),
                features,
                exception_features: rec.node.objsur_list("ProdRestrict"),
                from_parts_of_speech: rec.node.objsur_list("FromPartsOfSpeech"),
                slots: rec.node.objsur_list("Slots"),
            })
        }
        "MoInflAffMsa" => {
            let features = rec
                .node
                .objsur_one("InflFeats")
                .and_then(|g| extract_feature_structure(ctx, &g, label, rec, "InflFeats"))
                .filter(|fs| !fs.values.is_empty());
            Some(Msa::Inflectional {
                guid: guid.to_string(),
                part_of_speech: rec.node.objsur_one("PartOfSpeech"),
                slots: rec.node.objsur_list("Slots"),
                features,
                exception_features: rec.node.objsur_list("FromProdRestrict"),
            })
        }
        "MoDerivAffMsa" => {
            let from_features = rec
                .node
                .objsur_one("FromMsFeatures")
                .and_then(|g| extract_feature_structure(ctx, &g, label, rec, "FromMsFeatures"))
                .filter(|fs| !fs.values.is_empty());
            let to_features = rec
                .node
                .objsur_one("ToMsFeatures")
                .and_then(|g| extract_feature_structure(ctx, &g, label, rec, "ToMsFeatures"))
                .filter(|fs| !fs.values.is_empty());
            Some(Msa::Derivational {
                guid: guid.to_string(),
                from_part_of_speech: rec.node.objsur_one("FromPartOfSpeech"),
                to_part_of_speech: rec.node.objsur_one("ToPartOfSpeech"),
                from_features,
                to_features,
                from_inflection_class: rec.node.objsur_one("FromInflectionClass"),
                to_inflection_class: rec.node.objsur_one("ToInflectionClass"),
                from_exception_features: rec.node.objsur_list("FromProdRestrict"),
                to_exception_features: rec.node.objsur_list("ToProdRestrict"),
                from_stem_name: rec.node.objsur_one("FromStemName"),
            })
        }
        "MoUnclassifiedAffixMsa" => Some(Msa::Unclassified {
            guid: guid.to_string(),
            part_of_speech: rec.node.objsur_one("PartOfSpeech"),
        }),
        other => {
            ctx.warn_with_subjects(
                super::codes::UNEXPECTED_CLASS,
                format!("{label}: {guid} has unexpected class {other}"),
                [
                    ctx.subject_for_record(owner, Some("MorphoSyntaxAnalyses")),
                    ctx.unresolved_subject(
                        guid,
                        "MoMorphSynAnalysis",
                        Some("MorphoSyntaxAnalyses"),
                    ),
                    ctx.subject_for_record(rec, None),
                ],
            );
            None
        }
    };
    if msa.is_some() {
        if let Some(key) = key {
            ctx.represented(key);
        }
    }
    msa
}

/// Flattens top-level sense guids and every transitively-owned subsense into one pre-order `Vec<Sense>`, mirroring HCLoader's recursive `AllSenses`.
fn extract_senses_recursive(ctx: &mut Ctx, guids: &[String]) -> Vec<Sense> {
    let mut out = Vec::new();
    for g in guids {
        let Some(rec) = ctx.get(g) else { continue };
        let sub_guids = rec.node.objsur_list("Senses");
        if let Some(sense) = extract_sense(ctx, g) {
            out.push(sense);
        }
        out.extend(extract_senses_recursive(ctx, &sub_guids));
    }
    out
}

fn extract_sense(ctx: &mut Ctx, guid: &str) -> Option<Sense> {
    let rec = ctx.get(guid)?;
    if rec.class != "LexSense" {
        return None;
    }
    let key = InventoryKey::object(InventoryKind::Sense, guid.to_string());
    ctx.considered(key.clone());
    ctx.selected(key.clone());
    let sense = Sense {
        guid: guid.to_string(),
        gloss: rec.node.ws_forms("Gloss"),
        definition: rec.node.ws_forms("Definition"),
        msa: rec.node.objsur_one("MorphoSyntaxAnalysis"),
    };
    ctx.represented(key);
    Some(sense)
}

fn extract_entry_ref(ctx: &mut Ctx, guid: &str, owner: &Record) -> Option<EntryRef> {
    let rec = ctx.require_from(
        guid,
        "LexEntryRef",
        "lexicon.entries.entryRefs",
        owner,
        "EntryRefs",
    )?;
    let key = InventoryKey::object(InventoryKind::EntryReference, guid.to_string());
    ctx.considered(key.clone());
    ctx.selected(key.clone());
    let component_lexemes = rec.node.objsur_list("ComponentLexemes");
    let variant_entry_types = rec.node.objsur_list("VariantEntryTypes");
    let complex_entry_types = rec.node.objsur_list("ComplexEntryTypes");
    let ref_type = match rec.node.val_int("RefType") {
        Some(0) | None => RefType::Variant,
        Some(1) => RefType::ComplexForm,
        other => {
            let warning = pg_snapshot::Warning::new(
                super::codes::UNRECOGNIZED_ENUM_VALUE,
                format!(
                    "lexicon.entries.entryRefs: {guid} has unexpected RefType {other:?}, defaulting to variant"
                ),
            )
            .with_subject(ctx.subject_for_record(rec, Some("RefType")));
            ctx.note_with_warning(
                IssueClass::InvalidSource,
                Some(SourceRef {
                    kind: pg_snapshot::FwClass::from_wire("LexEntryRef"),
                    id: guid.to_string(),
                }),
                warning,
            );
            RefType::Variant
        }
    };
    ctx.represented(key);
    // `variant` wins when both, or neither, type list is populated -- see docs/snapshot-format.md §6.
    // An empty-typed `Variant` is the more common shape for an otherwise-unclassified `LexEntryRef` in real data.
    if !complex_entry_types.is_empty() && variant_entry_types.is_empty() {
        Some(EntryRef::ComplexForm {
            guid: guid.to_string(),
            ref_type,
            component_lexemes,
            complex_entry_types,
        })
    } else {
        Some(EntryRef::Variant {
            guid: guid.to_string(),
            ref_type,
            component_lexemes,
            variant_entry_types,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::extract::extract;
    use crate::xml::parse_fwdata_reader;

    fn extract_xml(entries_xml: &str) -> pg_snapshot::Snapshot {
        let xml = format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<languageproject version="7000072">
  <rt class="LangProject" guid="00000000-0000-0000-0000-000000000001">
    <Name><AUni ws="en">Test</AUni></Name>
    <CurAnalysisWss><Uni>en</Uni></CurAnalysisWss>
    <CurVernWss><Uni>fx</Uni></CurVernWss>
    <LexDb><objsur guid="00000000-0000-0000-0000-000000000002" t="o" /></LexDb>
  </rt>
  <rt class="LexDb" guid="00000000-0000-0000-0000-000000000002" />
  {entries_xml}
</languageproject>"#
        );
        let graph = parse_fwdata_reader(xml.as_bytes()).expect("parse fwdata");
        extract(&graph, "Test").expect("extract snapshot").0
    }

    fn stem_allomorph(guid: &str, form: &str) -> String {
        format!(
            r#"<rt class="MoStemAllomorph" guid="{guid}">
  <MorphType><objsur guid="d7f713e8-e8cf-11d3-9764-00c04f186933" t="r" /></MorphType>
  <Form><AUni ws="fx">{form}</AUni></Form>
</rt>"#
        )
    }

    #[test]
    fn homograph_number_extracts_positive_values_only() {
        let xml = [
            stem_allomorph("00000000-0000-0000-0000-00000000010a", "pos"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000101">
  <HomographNumber val="3" />
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000010a" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
            stem_allomorph("00000000-0000-0000-0000-00000000020a", "zero"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000201">
  <HomographNumber val="0" />
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000020a" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
            stem_allomorph("00000000-0000-0000-0000-00000000030a", "neg"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000301">
  <HomographNumber val="-2" />
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000030a" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
            stem_allomorph("00000000-0000-0000-0000-00000000040a", "missing"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000401">
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000040a" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
            stem_allomorph("00000000-0000-0000-0000-00000000050a", "bad"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000501">
  <HomographNumber val="not-an-int" />
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000050a" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
        ]
        .join("\n");

        let snap = extract_xml(&xml);
        assert_eq!(
            snap.lexicon
                .homograph_numbers
                .get("00000000-0000-0000-0000-000000000101"),
            Some(&3)
        );
        assert_eq!(snap.lexicon.homograph_numbers.len(), 1);
    }

    #[test]
    fn missing_lexeme_forms_records_absent_and_rejected_lexeme_form_entries() {
        let xml = [
            // Surviving LexemeFormOA.
            stem_allomorph("00000000-0000-0000-0000-00000000060a", "good"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000601">
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000060a" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
            // Absent LexemeFormOA, surviving AlternateFormsOS.
            stem_allomorph("00000000-0000-0000-0000-00000000070a", "alt-only"),
            r#"<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000701">
  <AlternateForms><objsur guid="00000000-0000-0000-0000-00000000070a" t="o" /></AlternateForms>
</rt>"#
                .to_string(),
            // Rejected LexemeFormOA (missing MorphType), surviving AlternateFormsOS.
            stem_allomorph("00000000-0000-0000-0000-00000000080a", "alt-kept"),
            r#"<rt class="MoStemAllomorph" guid="00000000-0000-0000-0000-00000000080b">
  <Form><AUni ws="fx">rejected</AUni></Form>
</rt>
<rt class="LexEntry" guid="00000000-0000-0000-0000-000000000801">
  <AlternateForms><objsur guid="00000000-0000-0000-0000-00000000080a" t="o" /></AlternateForms>
  <LexemeForm><objsur guid="00000000-0000-0000-0000-00000000080b" t="o" /></LexemeForm>
</rt>"#
                .to_string(),
        ]
        .join("\n");

        let snap = extract_xml(&xml);
        assert!(!snap
            .lexicon
            .missing_lexeme_forms
            .contains("00000000-0000-0000-0000-000000000601"));
        assert!(snap
            .lexicon
            .missing_lexeme_forms
            .contains("00000000-0000-0000-0000-000000000701"));
        assert!(snap
            .lexicon
            .missing_lexeme_forms
            .contains("00000000-0000-0000-0000-000000000801"));
    }
}
