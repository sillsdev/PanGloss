//! Stems, variants, root allomorphs, and the per-entry dispatch into affix rules; mirrors HCLoader's `LexEntry`-per-MSA fan-out, so an LCM entry with two stem MSAs becomes two `Grammar` lexical entries sharing the same root-allomorph list.

use hashbrown::HashMap;
use pg_snapshot::ImportWarningCode;

use pg_snapshot::lexicon::{Allomorph, EntryRef, LexEntry, Msa, Sense};
use pg_snapshot::morphology::{LexEntryInflType, MorphType};
use pg_snapshot::{
    InventoryKey, InventoryKind, IssueClass, SelectionRecorder, Snapshot, SourceRef,
};

use crate::model::{
    LexEntryDef, LexEntryId, MRuleId, PartialMorphemeReason, RootAllomorphDef, StratumId,
};
use crate::GrammarError;

use super::acc::Acc;
use super::ctx::Ctx;
use super::gates::{AllomorphGateEffect, AllomorphGateKind, AllomorphGateOutcome};
use super::snapshot_text::{
    best_ws, default_ws_form, entry_headword, format_form, source_form_text,
};
use super::{affixes, roles};

/// Whether `entry` has no senses of its own, so its `EntryRef::Variant`s get walked for a main-entry link.
pub(crate) fn entry_yields_variant_refs(entry: &LexEntry) -> bool {
    entry.senses.is_empty()
}

/// Publishes each lex-entry-form allomorph's own selected text (`is_lex_entry_form`/`best_ws`/`format_form`, matching `build_stem_entry`), never an affix-rule form, so a bracket-pattern allomorph cannot spuriously refuse under `Strict`. A root form carrying `[C]`-style pattern syntax is skipped: `build_root_allomorph` segments it with the pattern-aware segmenter, never the phoneme-only one substrate completion uses, so checking it here would misclassify `[`/`]` as an undeclared literal.
pub(crate) fn collect_text_uses(snapshot: &Snapshot, recorder: &mut SelectionRecorder) {
    let default_ws = snapshot
        .project
        .vernacular_writing_systems
        .first()
        .map(String::as_str);
    for entry in &snapshot.lexicon.entries {
        for allo in &entry.allomorphs {
            if !is_lex_entry_form(allo, false) && !is_lex_entry_form(allo, true) {
                continue;
            }
            let Some(form) = default_ws_form(&allo.forms, default_ws) else {
                continue;
            };
            let form = format_form(form);
            super::environment::collect_text_uses(snapshot, &allo.environments, recorder);
            if super::reduplication::is_bracket_form(&form) {
                continue;
            }
            recorder.record_text_use(
                SourceRef {
                    kind: pg_snapshot::FwClass::MoForm,
                    id: allo.guid.clone(),
                },
                &form,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build<'a>(
    ctx: &Ctx<'a>,
    acc: &mut Acc,
    morphology_mrules: &mut Vec<MRuleId>,
    clitic_mrules: &mut Vec<MRuleId>,
    morphology_entries: &mut Vec<LexEntryId>,
    clitic_entries: &mut Vec<LexEntryId>,
) -> Result<(), GrammarError> {
    let snapshot: &'a Snapshot = ctx.snapshot;
    let morphology_forms = lex_entry_form_eligibility(
        &snapshot.lexicon.entries,
        false,
        "lexEntryForm:morphology",
        ctx,
    );
    let clitic_forms =
        lex_entry_form_eligibility(&snapshot.lexicon.entries, true, "lexEntryForm:clitics", ctx);
    let infl_type_by_guid: HashMap<&str, &LexEntryInflType> = snapshot
        .morphology
        .lex_entry_infl_types
        .iter()
        .map(|t| (t.guid.as_str(), t))
        .collect();
    let entry_by_guid: HashMap<&str, &'a LexEntry> = snapshot
        .lexicon
        .entries
        .iter()
        .map(|e| (e.guid.as_str(), e))
        .collect();
    let sense_owner: HashMap<&str, (&'a LexEntry, &'a Sense)> = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|e| e.senses.iter().map(move |s| (s.guid.as_str(), (e, s))))
        .collect();

    for entry in &snapshot.lexicon.entries {
        // Visiting is recorded here; each owner below records its own selection.
        let entry_key = InventoryKey::object(InventoryKind::Entry, entry.guid.clone());
        ctx.considered(entry_key.clone());
        ctx.selected(entry_key.clone());
        ctx.represented(entry_key);
        for allo in &entry.allomorphs {
            ctx.considered(InventoryKey::object(
                InventoryKind::Allomorph,
                allo.guid.clone(),
            ));
        }
        for msa in &entry.msas {
            ctx.considered(InventoryKey::object(
                InventoryKind::Msa,
                msa.guid().to_string(),
            ));
        }
        // A sense is read only for its gloss text (`sense_gloss`); it is never dropped/warned on its own, so it goes straight to represented.
        for sense in &entry.senses {
            let sense_key = InventoryKey::object(InventoryKind::Sense, sense.guid.clone());
            ctx.considered(sense_key.clone());
            ctx.selected(sense_key.clone());
            ctx.represented(sense_key);
        }

        // Form partition: each of an entry's forms lands in the stem or rule bucket for the Morphology or Clitics stratum by morph type; an enclitic form is deliberately in both clitic buckets since HCLoader loads it as both a lex entry and an affix-process rule.
        let clitic = |a: &Allomorph| {
            matches!(
                a.morph_type,
                MorphType::Clitic
                    | MorphType::Enclitic
                    | MorphType::Proclitic
                    | MorphType::Particle
            )
        };
        let affix_allos: Vec<&Allomorph> = entry.allomorphs.iter().filter(|a| !clitic(a)).collect();
        let clitic_affix_allos: Vec<&Allomorph> =
            entry.allomorphs.iter().filter(|a| clitic(a)).collect();
        let stem_form_eligibility = morphology_forms
            .get(entry.guid.as_str())
            .expect("every entry has morphology-form decisions");
        let clitic_form_eligibility = clitic_forms
            .get(entry.guid.as_str())
            .expect("every entry has clitic-form decisions");
        let has_clitic_stem_form = clitic_form_eligibility.iter().any(|eligible| *eligible);
        let has_stem_form = stem_form_eligibility.iter().any(|eligible| *eligible);

        // --- stems: one Grammar LexEntryDef per (entry, Msa::Stem, stratum-bucket) --------------
        let stem_msas = if has_stem_form || has_clitic_stem_form {
            ctx.msa_merge
                .unique(entry.msas.iter().filter(|msa| is_stem(msa)))
        } else {
            Vec::new()
        };
        for msa in stem_msas {
            if let Msa::Stem { .. } = msa {
                if has_stem_form {
                    if let Some(id) = build_stem_entry(
                        entry,
                        msa,
                        None,
                        StratumId(0),
                        stem_form_eligibility,
                        ctx,
                        acc,
                    ) {
                        morphology_entries.push(id);
                    }
                }
                if has_clitic_stem_form {
                    if let Some(id) = build_stem_entry(
                        entry,
                        msa,
                        None,
                        StratumId(1),
                        clitic_form_eligibility,
                        ctx,
                        acc,
                    ) {
                        clitic_entries.push(id);
                    }
                }
            }
        }

        // Affix rules: one MorphRuleDef per (entry, MSA, non-empty rule bucket); every MSA kind participates, and a stem MSA reached through a rule bucket becomes a clitic affix-process rule.
        let rule_site_runs = has_valid_rule_form(entry, &affix_allos, &clitic_affix_allos, ctx);
        let rule_msas = if rule_site_runs {
            ctx.msa_merge.unique(&entry.msas)
        } else {
            entry.msas.iter().collect()
        };
        for msa in rule_msas {
            let gloss = sense_gloss(entry, msa_guid(msa), ctx);
            // An inflectional MSA with slots is reachable only through its template slot(s), never from the stratum's own rule list, since adding it to both would let it apply twice and could make the analysis search space explode.
            let template_only = matches!(msa, Msa::Inflectional { slots, .. } if !slots.is_empty());
            for (bucket, stratum, mrules) in [
                (&affix_allos, StratumId(0), &mut *morphology_mrules),
                (&clitic_affix_allos, StratumId(1), &mut *clitic_mrules),
            ] {
                if bucket.is_empty() {
                    continue;
                }
                if let Some(id) = affixes::build_affix_rule(
                    entry,
                    bucket,
                    msa,
                    gloss.map(str::to_string),
                    stratum,
                    ctx,
                    acc,
                ) {
                    if !template_only {
                        mrules.push(id);
                    }
                }
            }
        }

        // --- variants: entries with no senses of their own; HCLoader treats every entry ref (variant or complex form) as a variant source ------
        if entry_yields_variant_refs(entry) {
            for er in &entry.entry_refs {
                build_variant(
                    entry,
                    er,
                    &entry_by_guid,
                    &sense_owner,
                    &infl_type_by_guid,
                    VariantBuckets {
                        morphology_allos: &affix_allos,
                        clitic_allos: &clitic_affix_allos,
                        morphology_forms: stem_form_eligibility,
                        clitic_forms: clitic_form_eligibility,
                    },
                    VariantSites {
                        stems: has_stem_form || has_clitic_stem_form,
                        rules: rule_site_runs,
                    },
                    ctx,
                    acc,
                    VariantOutputs {
                        morphology_entries: &mut *morphology_entries,
                        clitic_entries: &mut *clitic_entries,
                        morphology_mrules: &mut *morphology_mrules,
                        clitic_mrules: &mut *clitic_mrules,
                    },
                );
            }
        }

        for msa in &entry.msas {
            if ctx.is_lean() {
                break;
            }
            let msa_key = InventoryKey::object(InventoryKind::Msa, msa.guid().to_string());
            if ctx.has_load_decision(&msa_key) {
                continue;
            }
            match ctx.msa_merge.merged_into(msa.guid()) {
                Some(representative) => ctx.record_load_decision(pg_snapshot::LoadDecisionDraft {
                    subject: msa_key,
                    pipeline_stage: pg_snapshot::LoadPipelineStage::Compile,
                    context_key: format!("entry:{}", entry.guid),
                    disposition: pg_snapshot::LoadDisposition::NotConsidered,
                    loaded: None,
                    reason_code: pg_snapshot::LoadReasonCode::MergedMsa,
                    effective_value_json: Some(format!(
                        "{{\"representativeMsa\":\"{representative}\"}}"
                    )),
                    issue_code: None,
                }),
                None => ctx.not_considered_in_context(
                    msa_key,
                    format!("entry:{}", entry.guid),
                    pg_snapshot::LoadReasonCode::NoEligibleAllomorph,
                ),
            }
        }
    }

    Ok(())
}

fn msa_guid(msa: &Msa) -> &str {
    msa.guid()
}

fn is_stem(msa: &Msa) -> bool {
    matches!(msa, Msa::Stem { .. })
}

/// Which of HCLoader's two per-entry sites run for a variant entry, so its main-entry MSAs are merged only where FieldWorks looks them up.
#[derive(Clone, Copy)]
struct VariantSites {
    /// `LoadLexEntries`: the entry has a stem form for either stratum.
    stems: bool,
    /// `LoadMorphologicalRules` past its `HasValidRuleForm` check.
    rules: bool,
}

/// The variant entry's own forms, split into HCLoader's two strata (`LoadLexEntries`/`LoadMorphologicalRules` run once per stratum with that stratum's forms).
struct VariantBuckets<'b> {
    morphology_allos: &'b [&'b Allomorph],
    clitic_allos: &'b [&'b Allomorph],
    morphology_forms: &'b [bool],
    clitic_forms: &'b [bool],
}

struct VariantOutputs<'o> {
    morphology_entries: &'o mut Vec<LexEntryId>,
    clitic_entries: &'o mut Vec<LexEntryId>,
    morphology_mrules: &'o mut Vec<MRuleId>,
    clitic_mrules: &'o mut Vec<MRuleId>,
}

/// HCLoader's `HasValidRuleForm` gate (HCLoader.cs:530-547) minus `IsValidRuleForm`'s environment conditions; it decides only which MSA lookups `Grammar::representative_msas` records.
fn has_valid_rule_form(
    entry: &LexEntry,
    affix_allos: &[&Allomorph],
    clitic_affix_allos: &[&Allomorph],
    ctx: &Ctx,
) -> bool {
    let rule_form = |allo: &Allomorph| -> bool {
        if let Some(process) = &allo.process {
            return process.input.len() > 1 || process.output.len() > 1;
        }
        let has_text = default_ws_form(&allo.forms, ctx.default_vernacular_ws.as_deref())
            .is_some_and(|form| form.chars().any(|c| c != '\u{25CC}'));
        !allo.is_abstract
            && has_text
            && matches!(
                allo.morph_type,
                MorphType::Proclitic
                    | MorphType::Enclitic
                    | MorphType::Prefix
                    | MorphType::PrefixingInterfix
                    | MorphType::Suffix
                    | MorphType::SuffixingInterfix
                    | MorphType::Infix
                    | MorphType::InfixingInterfix
            )
    };
    if !affix_allos
        .iter()
        .chain(clitic_affix_allos)
        .any(|a| rule_form(a))
    {
        return false;
    }
    let lexeme_form_is_affix = entry.allomorphs.last().is_some_and(|a| a.process.is_none());
    if entry.lexeme_morph_type == MorphType::Circumfix && lexeme_form_is_affix {
        let alternates = &entry.allomorphs[..entry.allomorphs.len() - 1];
        let valid = |mt: MorphType| {
            alternates
                .iter()
                .any(|a| a.morph_type == mt && rule_form(a))
        };
        return valid(MorphType::Prefix) && valid(MorphType::Suffix);
    }
    true
}

fn sense_gloss<'a>(entry: &'a LexEntry, msa: &str, ctx: &Ctx) -> Option<&'a str> {
    entry
        .senses
        .iter()
        .find(|s| s.msa.as_deref() == Some(msa))
        .and_then(|s| best_ws(&s.gloss, ctx.default_analysis_ws.as_deref()))
}

/// Whether an allomorph is a valid "lex entry form" for the given stratum bucket: non-abstract, non-empty, and stem-typed or clitic-typed matching the caller's bucket.
fn is_lex_entry_form(allo: &Allomorph, clitic: bool) -> bool {
    lex_entry_form_reason(allo, clitic).is_none()
}

fn lex_entry_form_eligibility<'a>(
    entries: &'a [LexEntry],
    clitic: bool,
    context_key: &str,
    ctx: &Ctx,
) -> HashMap<&'a str, Vec<bool>> {
    entries
        .iter()
        .map(|entry| {
            let eligible = entry
                .allomorphs
                .iter()
                .map(|allo| match lex_entry_form_reason(allo, clitic) {
                    None => true,
                    Some(reason_code) => {
                        ctx.record_load_decision(pg_snapshot::LoadDecisionDraft {
                            subject: InventoryKey::object(
                                InventoryKind::Allomorph,
                                allo.guid.clone(),
                            ),
                            pipeline_stage: pg_snapshot::LoadPipelineStage::Compile,
                            context_key: context_key.into(),
                            disposition: pg_snapshot::LoadDisposition::NotConsidered,
                            loaded: None,
                            reason_code,
                            effective_value_json: None,
                            issue_code: None,
                        });
                        false
                    }
                })
                .collect();
            (entry.guid.as_str(), eligible)
        })
        .collect()
}

pub(super) fn lex_entry_form_reason(
    allo: &Allomorph,
    clitic: bool,
) -> Option<pg_snapshot::LoadReasonCode> {
    if allo.is_abstract {
        return Some(pg_snapshot::LoadReasonCode::Abstract);
    }
    if allo.forms.is_empty() || !allo.forms.iter().any(|form| !form.form.trim().is_empty()) {
        return Some(pg_snapshot::LoadReasonCode::EmptyForm);
    }
    let eligible = if clitic {
        matches!(
            allo.morph_type,
            MorphType::Clitic | MorphType::Enclitic | MorphType::Proclitic | MorphType::Particle
        )
    } else {
        matches!(
            allo.morph_type,
            MorphType::Root
                | MorphType::Stem
                | MorphType::BoundRoot
                | MorphType::BoundStem
                | MorphType::Phrase
        )
    };
    (!eligible).then_some(pg_snapshot::LoadReasonCode::MorphTypeNotInBucket)
}

#[allow(clippy::too_many_arguments)]
fn build_stem_entry(
    entry: &LexEntry,
    msa: &Msa,
    infl_type: Option<&LexEntryInflType>,
    stratum: StratumId,
    eligible_allomorphs: &[bool],
    ctx: &Ctx,
    acc: &mut Acc,
) -> Option<LexEntryId> {
    let Msa::Stem {
        guid,
        part_of_speech,
        inflection_class,
        features,
        exception_features,
        ..
    } = msa
    else {
        return None;
    };

    let msa_key = InventoryKey::object(InventoryKind::Msa, guid.clone());
    ctx.selected(msa_key.clone());
    let pos_bits = part_of_speech
        .as_deref()
        .and_then(|p| ctx.pos.bits_single(p));
    let syn_fs = match super::features::build_syn_fs(ctx.syn, pos_bits, features.as_ref()) {
        Ok(fs) => acc.fs_interner.intern(fs),
        Err(e) => {
            ctx.reject(
                msa_key,
                ImportWarningCode::MsaBuildFailed,
                IssueClass::UnrepresentableForHc,
                format!("MSA {guid:?}: {e}; entry skipped"),
            );
            return None;
        }
    };
    let partial_reason = part_of_speech
        .is_none()
        .then_some(PartialMorphemeReason::StemWithoutCategory);

    // Explicit inflection class, else the owning POS's default walked up the ownership chain.
    let infl_class_guid = effective_inflection_class(guid, inflection_class, part_of_speech, ctx);
    let mut mpr = crate::model::MprSet::EMPTY;
    if let Some(ic) = &infl_class_guid {
        let attachment = InventoryKey::attachment(
            InventoryKind::InflectionClass,
            guid.clone(),
            ic.clone(),
            roles::REQUIRED,
        );
        let resolved = ctx.mpr.infl_class_single(ic);
        ctx.record_attachment(
            attachment,
            resolved.is_some(),
            ImportWarningCode::MsaInflectionClassUnresolved,
            IssueClass::InvalidSource,
            format!("MSA {guid:?}: inflection class {ic:?} does not resolve"),
        );
        if let Some(s) = resolved {
            mpr = mpr.union(&s);
        }
    }
    for f in exception_features {
        let attachment = InventoryKey::attachment(
            InventoryKind::RuleFeature,
            guid.clone(),
            f.clone(),
            roles::REQUIRED,
        );
        let resolved = ctx.mpr.exception_feature(f);
        ctx.record_attachment(
            attachment,
            resolved.is_some(),
            ImportWarningCode::MsaExceptionFeatureUnresolved,
            IssueClass::InvalidSource,
            format!("MSA {guid:?}: exception feature {f:?} does not resolve"),
        );
        if let Some(s) = resolved {
            mpr = mpr.union(&s);
        }
    }
    if let Some(it) = infl_type {
        let attachment = InventoryKey::attachment(
            InventoryKind::RuleFeature,
            guid.clone(),
            it.guid.clone(),
            roles::INFL_TYPE,
        );
        let resolved = ctx.mpr.lex_entry_infl_type(&it.guid);
        ctx.record_attachment(
            attachment,
            resolved.is_some(),
            ImportWarningCode::MsaLexEntryInflTypeUnresolved,
            IssueClass::InvalidSource,
            format!(
                "lexEntryInflType {:?} does not resolve in the MPR registry",
                it.guid
            ),
        );
        if let Some(s) = resolved {
            mpr = mpr.union(&s);
        }
    }

    let lex_id = LexEntryId(acc.entries.len() as u32);
    let mut allomorphs = Vec::new();
    for (allo, eligible) in entry.allomorphs.iter().zip(eligible_allomorphs) {
        if !eligible {
            continue;
        }
        let allo_key = InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone());
        ctx.selected(allo_key.clone());
        match build_root_allomorph(allo, ctx) {
            Ok(def) => {
                let allo_id = crate::model::AllomorphId(acc.allomorph_owners.len() as u32);
                acc.allomorph_owners
                    .push(crate::model::AllomorphOwner::Root(
                        lex_id,
                        allomorphs.len() as u16,
                    ));
                acc.allomorph_sources.push(crate::model::AllomorphSource {
                    form_guids: vec![Some(allo.guid.clone())],
                    form_texts: vec![source_form_text(allo, ctx.default_vernacular_ws.as_deref())],
                    omitted: false,
                    placement: crate::model::SourceMorphPlacement::Append,
                });
                acc.allomorph_guid_index
                    .entry(allo.guid.clone())
                    .or_default()
                    .push(allo_id);
                let xml_key = acc.snapshot_allomorph_key(&allo.guid);
                allomorphs.push(RootAllomorphDef {
                    id: allo_id,
                    xml_key,
                    ..def
                });
                ctx.represented(allo_key);
            }
            Err(e) => ctx.reject(
                allo_key,
                ImportWarningCode::AllomorphUnsegmentable,
                IssueClass::UnrepresentableForHc,
                format!("allomorph {:?}: {e}; skipped", allo.guid),
            ),
        }
    }
    if allomorphs.is_empty() {
        let entry_name = entry_headword(entry, ctx.default_vernacular_ws.as_deref())
            .unwrap_or("unnamed lexical entry");
        ctx.reject_with_source(
            msa_key,
            ImportWarningCode::MsaNoAllomorphs,
            IssueClass::UnrepresentableForHc,
            Some(pg_snapshot::SourceRef {
                kind: pg_snapshot::FwClass::LexEntry,
                id: entry.guid.clone(),
            }),
            format!("Lexical entry '{entry_name}' has no loadable allomorphs."),
        );
        return None;
    }
    ctx.represented(msa_key);

    acc.entries.push(LexEntryDef {
        authored_id: entry.guid.clone(),
        source_guid: Some(entry.guid.clone()),
        morpheme: crate::model::MorphemeId(acc.morphemes.len() as u32),
        syn_fs,
        mpr,
        partial_reason,
        allomorphs,
        family: None,
        lexeme_morph_type: Some(entry.lexeme_morph_type),
    });
    acc.morphemes.push(crate::model::MorphemeInfo {
        xml_key: guid.clone(),
        source_msa_guid: Some(guid.clone()),
        source_msa_class: Some(msa.fw_class()),
        source_infl_type_guid: infl_type.map(|it| it.guid.clone()),
        owner: Some(crate::model::MorphemeOwner {
            entry_guid: entry.guid.clone(),
            keys_by_infl_type: false,
        }),
        morph_id: None,
        gloss: sense_gloss(entry, guid, ctx).map(str::to_string),
        stratum,
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });
    Some(lex_id)
}

/// Builds a root allomorph and publishes what became of its stem-name gate, if it has one.
fn build_root_allomorph(allo: &Allomorph, ctx: &Ctx) -> Result<RootAllomorphDef, String> {
    let built = build_root_allomorph_shape(allo, ctx);
    if let Some(stem_name) = &allo.stem_name {
        let (effect, reason_code) = match &built {
            Ok(_) if ctx.stem_name_by_guid.contains_key(stem_name) => {
                (AllomorphGateEffect::Applied, None)
            }
            Ok(_) => (AllomorphGateEffect::Unresolved, None),
            Err(_) => (
                AllomorphGateEffect::Ignored,
                Some("allomorphNotRepresented"),
            ),
        };
        ctx.record_gate(AllomorphGateOutcome {
            allomorph_guid: allo.guid.clone(),
            gate_kind: AllomorphGateKind::StemName,
            ordinal: 0,
            target_guid: Some(stem_name.clone()),
            effect,
            reason_code,
        });
    }
    built
}

/// Uses the pattern-aware segmenter since a root form may carry a lexical lookup pattern (`[C]`-style underspecified segments).
fn build_root_allomorph_shape(allo: &Allomorph, ctx: &Ctx) -> Result<RootAllomorphDef, String> {
    let form = default_ws_form(&allo.forms, ctx.default_vernacular_ws.as_deref()).unwrap_or("");
    let form = format_form(form);
    let shape = crate::segment::segment_with_patterns(ctx.table, natural_class_defs(ctx), &form)
        .map_err(|e| e.to_string())?;
    if shape
        .interior()
        .all(|(_, k, _, _)| k == pg_shape::NodeKind::Boundary)
    {
        return Err(format!("root allomorph shape {form:?} is all boundaries"));
    }

    let environments = super::environment::resolve_environment_defs(
        allo.environments.iter().map(String::as_str),
        ctx,
        &allo.guid,
    );

    let stem_name = allo
        .stem_name
        .as_deref()
        .and_then(|sn| ctx.stem_name_by_guid.get(sn).copied());

    let is_bound = matches!(allo.morph_type, MorphType::BoundRoot | MorphType::BoundStem);

    let is_pattern = shape.interior().any(|(_, kind, _, flags)| {
        flags.is_iterative() || (flags.is_optional() && kind != pg_shape::NodeKind::Boundary)
    });

    Ok(RootAllomorphDef {
        id: crate::model::AllomorphId(0),
        xml_key: String::new(),
        shape: crate::model::SegmentedText { text: form, shape },
        is_bound,
        environments,
        co_occurrence: Vec::new(),
        properties: Vec::new(),
        stem_name,
        is_pattern,
    })
}

/// Natural classes are only needed by `build_root_allomorph`'s pattern-language segmentation; exposed via a tiny accessor since `Ctx` does not carry the definitions slice directly.
fn natural_class_defs<'a>(ctx: &Ctx<'a>) -> &'a [crate::model::NaturalClass] {
    ctx.natural_class_defs
}

/// A variant entry (no senses of its own) borrows its own allomorphs but the referenced main entry/sense's stem MSA, gloss, and inflection features; a non-`Stem` main-entry MSA instead goes through `build_variant_affix_rule`, producing a second, distinct `AffixProcessRule` rather than a merged allomorph list on the pre-existing rule.
#[allow(clippy::too_many_arguments)]
fn build_variant<'a>(
    variant_entry: &LexEntry,
    entry_ref: &EntryRef,
    entry_by_guid: &HashMap<&str, &'a LexEntry>,
    sense_owner: &HashMap<&str, (&'a LexEntry, &'a Sense)>,
    infl_type_by_guid: &HashMap<&str, &LexEntryInflType>,
    buckets: VariantBuckets,
    sites: VariantSites,
    ctx: &Ctx<'a>,
    acc: &mut Acc,
    out: VariantOutputs,
) {
    let er_guid = entry_ref.guid();
    let component_lexemes = entry_ref.component_lexemes();
    let variant_entry_types = entry_ref.variant_entry_types();
    // The entry ref itself, distinct from the entries/allomorphs/MSAs it draws from below.
    let er_key = InventoryKey::object(InventoryKind::EntryReference, er_guid.to_string());
    ctx.considered(er_key.clone());
    ctx.selected(er_key.clone());
    ctx.represented(er_key);

    let infl_types = get_infl_types(variant_entry_types, infl_type_by_guid);

    for component in component_lexemes {
        // HCLoader.cs:652/662 (stems) and 910/916 (rules) map a main entry's MSAs through `UniqueMSAs`, a sense's through `RepresentativeMSA`.
        let merged = |run: bool, msas: Vec<&'a Msa>| {
            if run {
                ctx.msa_merge.unique(msas)
            } else {
                msas
            }
        };
        type Pairs<'a> = Vec<(&'a LexEntry, &'a Msa)>;
        let (stem_msas, rule_msas): (Pairs<'a>, Pairs<'a>) =
            if let Some(&e) = entry_by_guid.get(component.as_str()) {
                let stems = merged(sites.stems, e.msas.iter().filter(|m| is_stem(m)).collect());
                let rules = merged(sites.rules, e.msas.iter().collect());
                (
                    stems.into_iter().map(|m| (e, m)).collect(),
                    rules.into_iter().map(|m| (e, m)).collect(),
                )
            } else if let Some(&(e, sense)) = sense_owner.get(component.as_str()) {
                let sense_msa: Vec<&'a Msa> = e
                    .msas
                    .iter()
                    .filter(|m| Some(m.guid()) == sense.msa.as_deref())
                    .collect();
                let stems = merged(
                    sites.stems,
                    sense_msa.iter().copied().filter(|m| is_stem(m)).collect(),
                );
                let rules = merged(sites.rules, sense_msa);
                (
                    stems.into_iter().map(|m| (e, m)).collect(),
                    rules.into_iter().map(|m| (e, m)).collect(),
                )
            } else {
                let attachment = InventoryKey::attachment(
                    InventoryKind::Entry,
                    variant_entry.guid.clone(),
                    component.clone(),
                    roles::VARIANT_COMPONENT,
                );
                ctx.record_attachment(
                    attachment,
                    false,
                    ImportWarningCode::VariantComponentUnresolved,
                    IssueClass::InvalidSource,
                    format!(
                "variant entry {:?}: component {component:?} does not resolve to an entry or sense",
                variant_entry.guid
            ),
                );
                (Vec::new(), Vec::new())
            };

        // Stem MSAs: one variant LexEntryDef per (stratum, infl_type, msa), for each stratum that has a stem form of the variant entry.
        for (stratum, eligible_allomorphs, entries) in [
            (
                StratumId(0),
                buckets.morphology_forms,
                &mut *out.morphology_entries,
            ),
            (StratumId(1), buckets.clitic_forms, &mut *out.clitic_entries),
        ] {
            if !eligible_allomorphs.iter().any(|eligible| *eligible) {
                continue;
            }
            for &infl_type in &infl_types {
                for &(main_entry, msa) in &stem_msas {
                    if let Some(id) = build_variant_stem_entry(
                        variant_entry,
                        main_entry,
                        msa,
                        infl_type,
                        stratum,
                        eligible_allomorphs,
                        ctx,
                        acc,
                    ) {
                        entries.push(id);
                    }
                }
            }
        }

        // Non-stem MSAs: a second affix-process rule per stratum using the variant's own forms (see this fn's doc), not infl_type-sensitive, so this runs once per (main_entry, msa), independent of the infl_type loop above.
        for (stratum, allos, mrules) in [
            (
                StratumId(0),
                buckets.morphology_allos,
                &mut *out.morphology_mrules,
            ),
            (StratumId(1), buckets.clitic_allos, &mut *out.clitic_mrules),
        ] {
            if allos.is_empty() {
                continue;
            }
            for &(main_entry, msa) in &rule_msas {
                if let Some(id) = build_variant_affix_rule(
                    variant_entry,
                    main_entry,
                    msa,
                    allos,
                    stratum,
                    ctx,
                    acc,
                ) {
                    let template_only =
                        matches!(msa, Msa::Inflectional { slots, .. } if !slots.is_empty());
                    if !template_only {
                        mrules.push(id);
                    }
                }
            }
        }
    }
}

/// The non-stem counterpart of `build_variant_stem_entry`: builds a second `AffixProcessRule` for `msa` using `variant_entry`'s own rule-form allomorphs, passing `variant_entry` (not `main_entry`) as `build_affix_rule`'s `entry` argument.
fn build_variant_affix_rule(
    variant_entry: &LexEntry,
    main_entry: &LexEntry,
    msa: &Msa,
    variant_affix_allos: &[&Allomorph],
    stratum: StratumId,
    ctx: &Ctx,
    acc: &mut Acc,
) -> Option<MRuleId> {
    let gloss = sense_gloss(main_entry, msa_guid(msa), ctx).map(str::to_string);
    affixes::build_affix_rule(
        variant_entry,
        variant_affix_allos,
        msa,
        gloss,
        stratum,
        ctx,
        acc,
    )
}

pub(super) fn get_infl_types<'a>(
    variant_entry_types: &[String],
    infl_type_by_guid: &HashMap<&str, &'a LexEntryInflType>,
) -> Vec<Option<&'a LexEntryInflType>> {
    if variant_entry_types.is_empty() {
        return vec![None];
    }
    let mut out = Vec::new();
    let mut normal_found = false;
    for t in variant_entry_types {
        if let Some(&it) = infl_type_by_guid.get(t.as_str()) {
            out.push(Some(it));
        } else if !normal_found {
            out.push(None);
            normal_found = true;
        }
    }
    if out.is_empty() {
        out.push(None);
    }
    out
}

/// The variant-entry counterpart of `build_stem_entry`: allomorphs come from `variant_entry`, everything else from `main_entry`'s MSA plus the `infl_type`'s gloss and inflection-feature merge.
#[allow(clippy::too_many_arguments)]
fn build_variant_stem_entry(
    variant_entry: &LexEntry,
    main_entry: &LexEntry,
    msa: &Msa,
    infl_type: Option<&LexEntryInflType>,
    stratum: StratumId,
    eligible_allomorphs: &[bool],
    ctx: &Ctx,
    acc: &mut Acc,
) -> Option<LexEntryId> {
    let Msa::Stem {
        guid,
        part_of_speech,
        inflection_class,
        features,
        exception_features,
        ..
    } = msa
    else {
        return None;
    };

    let pos_bits = part_of_speech
        .as_deref()
        .and_then(|p| ctx.pos.bits_single(p));

    // Merge MsFeatures with the inflType's own InflFeats: a plain value-list concatenation mirrors `FeatureStruct.Add` closely enough for the non-conflicting case every reference grammar exercises.
    let mut merged_ms_features = features.clone();
    if let Some(it) = infl_type {
        if let Some(inflfs) = &it.inflection_features {
            if !inflfs.values.is_empty() {
                let base = merged_ms_features.get_or_insert_with(Default::default);
                base.values.extend(inflfs.values.iter().cloned());
            }
        }
    }

    let variant_key = InventoryKey::expansion(
        InventoryKind::Entry,
        variant_entry.guid.clone(),
        vec![guid.clone()],
        roles::VARIANT,
    );
    ctx.synthesized(variant_key.clone());
    ctx.considered(variant_key.clone());
    ctx.selected(variant_key.clone());

    let syn_fs = match super::features::build_syn_fs(ctx.syn, pos_bits, merged_ms_features.as_ref())
    {
        Ok(fs) => acc.fs_interner.intern(fs),
        Err(e) => {
            ctx.reject(
                variant_key,
                ImportWarningCode::MsaBuildFailed,
                IssueClass::UnrepresentableForHc,
                format!("MSA {guid:?}: {e}; variant entry skipped"),
            );
            return None;
        }
    };
    let partial_reason = part_of_speech
        .is_none()
        .then_some(PartialMorphemeReason::StemWithoutCategory);

    let infl_class_guid = effective_inflection_class(guid, inflection_class, part_of_speech, ctx);
    let mut mpr = crate::model::MprSet::EMPTY;
    if let Some(ic) = &infl_class_guid {
        if let Some(s) = ctx.mpr.infl_class_single(ic) {
            mpr = mpr.union(&s);
        }
    }
    for f in exception_features {
        if let Some(s) = ctx.mpr.exception_feature(f) {
            mpr = mpr.union(&s);
        }
    }
    if let Some(it) = infl_type {
        if let Some(s) = ctx.mpr.lex_entry_infl_type(&it.guid) {
            mpr = mpr.union(&s);
        }
    }

    let lex_id = LexEntryId(acc.entries.len() as u32);
    let mut allomorphs = Vec::new();
    for (allo, eligible) in variant_entry.allomorphs.iter().zip(eligible_allomorphs) {
        if !eligible {
            continue;
        }
        let allo_key = InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone());
        ctx.selected(allo_key.clone());
        match build_root_allomorph(allo, ctx) {
            Ok(def) => {
                let allo_id = crate::model::AllomorphId(acc.allomorph_owners.len() as u32);
                acc.allomorph_owners
                    .push(crate::model::AllomorphOwner::Root(
                        lex_id,
                        allomorphs.len() as u16,
                    ));
                acc.allomorph_sources.push(crate::model::AllomorphSource {
                    form_guids: vec![Some(allo.guid.clone())],
                    form_texts: vec![source_form_text(allo, ctx.default_vernacular_ws.as_deref())],
                    omitted: false,
                    placement: crate::model::SourceMorphPlacement::Append,
                });
                acc.allomorph_guid_index
                    .entry(allo.guid.clone())
                    .or_default()
                    .push(allo_id);
                let xml_key = acc.snapshot_allomorph_key(&allo.guid);
                allomorphs.push(RootAllomorphDef {
                    id: allo_id,
                    xml_key,
                    ..def
                });
                ctx.represented(allo_key);
            }
            Err(e) => ctx.reject(
                allo_key,
                ImportWarningCode::AllomorphUnsegmentable,
                IssueClass::UnrepresentableForHc,
                format!("allomorph {:?}: {e}; skipped", allo.guid),
            ),
        }
    }
    if allomorphs.is_empty() {
        let variant_name = entry_headword(variant_entry, ctx.default_vernacular_ws.as_deref())
            .unwrap_or("unnamed variant entry");
        ctx.reject_with_source(
            variant_key,
            ImportWarningCode::MsaNoAllomorphs,
            IssueClass::UnrepresentableForHc,
            Some(pg_snapshot::SourceRef {
                kind: pg_snapshot::FwClass::LexEntry,
                id: variant_entry.guid.clone(),
            }),
            format!("Lexical entry '{variant_name}' has no loadable allomorphs."),
        );
        return None;
    }
    ctx.represented(variant_key);
    // FieldWorks' `LoadLexEntryOfVariant` builds the variant on the main entry's MSA whether or not the main entry has a loadable stem allomorph, so the MSA is selected here: `build_stem_entry` (which normally selects it) is skipped for a main entry whose stem allomorphs are all abstract.
    let main_msa_key = InventoryKey::object(InventoryKind::Msa, guid.clone());
    ctx.selected(main_msa_key.clone());
    ctx.represented(main_msa_key);

    // Gloss: `inflType.GlossPrepend` (unless the literal "***" sentinel) + base gloss + `GlossAppend`.
    let base_gloss = sense_gloss(main_entry, guid, ctx).unwrap_or("");
    let mut gloss = String::new();
    if let Some(it) = infl_type {
        if it.gloss_prepend != "***" {
            gloss.push_str(&it.gloss_prepend);
        }
    }
    gloss.push_str(base_gloss);
    if let Some(it) = infl_type {
        if it.gloss_append != "***" {
            gloss.push_str(&it.gloss_append);
        }
    }

    acc.entries.push(LexEntryDef {
        authored_id: variant_entry.guid.clone(),
        source_guid: Some(variant_entry.guid.clone()),
        morpheme: crate::model::MorphemeId(acc.morphemes.len() as u32),
        syn_fs,
        mpr,
        partial_reason,
        allomorphs,
        family: None,
        lexeme_morph_type: Some(variant_entry.lexeme_morph_type),
    });
    acc.morphemes.push(crate::model::MorphemeInfo {
        xml_key: format!("{}#{}", variant_entry.guid, guid),
        source_msa_guid: Some(guid.clone()),
        source_msa_class: Some(msa.fw_class()),
        source_infl_type_guid: infl_type.map(|it| it.guid.clone()),
        owner: Some(crate::model::MorphemeOwner {
            entry_guid: variant_entry.guid.clone(),
            keys_by_infl_type: true,
        }),
        morph_id: None,
        gloss: (!gloss.is_empty()).then_some(gloss),
        stratum,
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });
    Some(lex_id)
}

fn effective_inflection_class(
    msa_guid: &str,
    explicit: &Option<String>,
    part_of_speech: &Option<String>,
    ctx: &Ctx,
) -> Option<String> {
    if let Some(guid) = explicit {
        return Some(guid.clone());
    }
    let guid = part_of_speech
        .as_deref()
        .and_then(|pos| ctx.pos.default_inflection_class(pos));
    if let Some(class_guid) = &guid {
        ctx.record_load_decision(pg_snapshot::LoadDecisionDraft {
            subject: InventoryKey::object(InventoryKind::Msa, msa_guid.to_string()),
            pipeline_stage: pg_snapshot::LoadPipelineStage::Compile,
            context_key: "ancestorDefaultInflectionClass".into(),
            disposition: pg_snapshot::LoadDisposition::Defaulted,
            loaded: Some(true),
            reason_code: pg_snapshot::LoadReasonCode::AncestorDefaultInflectionClass,
            effective_value_json: Some(format!("{{\"classGuid\":\"{class_guid}\"}}")),
            issue_code: None,
        });
    }
    guid
}
