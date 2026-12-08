//! Builds one `AffixProcessRuleDef` per (entry, MSA) pair from concatenative, `MoAffixProcess`-style, and circumfix-cross-product allomorphs.

use pg_snapshot::lexicon::{Allomorph, LexEntry, Msa, RuleMapping};
use pg_snapshot::morphology::MorphType;
use pg_snapshot::phonology::PhonContext;
use pg_snapshot::ImportWarningCode;
use pg_snapshot::{
    ConversionIssue, InventoryKey, InventoryKind, IssueClass, SelectionRecorder, Snapshot,
    SourceRef,
};

use crate::model::{
    AffixAllomorphDef, AffixProcessRuleDef, AllomorphId, AllomorphOwner, EnvironmentDef,
    EnvironmentSource, MRuleId, MorphRuleDef, MorphemeId, MorphemeInfo, OutputAction, PartRef,
    PartialMorphemeReason, Pattern, PatternNode, ReduplicationHint, SimpleContext,
    SourceMorphPlacement, StratumId,
};

use super::environment;
use super::gates::{
    AllomorphGateEffect as Effect, AllomorphGateKind as Kind, AllomorphGateOutcome,
};
use super::inventory::LineageTarget;
use super::reduplication;
use super::roles;
use super::{Acc, Ctx};

/// Which concatenative shape an affix morph type implies; `None` for a type this compiler does not build a rule for (circumfix, bare clitic/particle, phrase-shaped).
#[derive(Copy, Clone)]
pub(crate) enum Shape {
    Prefix,
    Suffix,
    Infix,
}

pub(crate) fn shape_of(mt: MorphType) -> Option<Shape> {
    match mt {
        // Proclitic patterns like a prefix, enclitic like a suffix; clitic-ness lives in stratum placement (`lexicon::build`), not in the allomorph pattern shape.
        MorphType::Prefix | MorphType::PrefixingInterfix | MorphType::Proclitic => {
            Some(Shape::Prefix)
        }
        MorphType::Suffix | MorphType::SuffixingInterfix | MorphType::Enclitic => {
            Some(Shape::Suffix)
        }
        MorphType::Infix | MorphType::InfixingInterfix => Some(Shape::Infix),
        // Bare Clitic/Particle/Phrase are never rule forms; they are stem forms (clitic-stratum lex entries).
        _ => None,
    }
}

/// Builds the `MorphRuleDef::AffixProcess` for one (entry, MSA) pair; returns `None` if it ends up with zero loadable allomorphs (never an error — every dropped allomorph is a pushed warning instead). `allos` is the caller's pre-partitioned allomorph bucket for this stratum.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_affix_rule(
    entry: &LexEntry,
    allos: &[&Allomorph],
    msa: &Msa,
    gloss: Option<String>,
    stratum: StratumId,
    ctx: &Ctx,
    acc: &mut Acc,
) -> Option<MRuleId> {
    let mut rule_form_allos: Vec<&Allomorph> = Vec::new();
    for &allo in allos {
        if is_valid_rule_form(allo, ctx) {
            ctx.selected(InventoryKey::object(
                InventoryKind::Allomorph,
                allo.guid.clone(),
            ));
            rule_form_allos.push(allo);
        }
    }
    if rule_form_allos.is_empty() {
        for allo in allos {
            record_unbuilt_gates(allo, ctx);
        }
        return None;
    }

    let msa_key = InventoryKey::object(InventoryKind::Msa, msa.guid().to_string());
    ctx.selected(msa_key.clone());

    let mrule_id = MRuleId(acc.mrules.len() as u32);

    let (required_syn_fs, out_syn_fs, partial_reason, msa_guid) = match msa {
        Msa::Derivational {
            guid,
            from_part_of_speech,
            to_part_of_speech,
            from_features,
            to_features,
            ..
        } => {
            let req_pos = from_part_of_speech
                .as_deref()
                .map(|p| ctx.pos.bits_with_descendants(std::iter::once(p)));
            let req = match super::features::build_syn_fs(ctx.syn, req_pos, from_features.as_ref())
            {
                Ok(fs) => acc.fs_interner.intern(fs),
                Err(_) => {
                    ctx.reject(
                        msa_key.clone(),
                        ImportWarningCode::MsaBuildFailed,
                        IssueClass::UnrepresentableForHc,
                        "Grammatical analysis could not be imported; check its part of speech and features.",
                    );
                    return None;
                }
            };
            let out_pos = to_part_of_speech
                .as_deref()
                .and_then(|p| ctx.pos.bits_single(p));
            let out = match super::features::build_syn_fs(ctx.syn, out_pos, to_features.as_ref()) {
                Ok(fs) => acc.fs_interner.intern(fs),
                Err(_) => {
                    ctx.reject(
                        msa_key.clone(),
                        ImportWarningCode::MsaBuildFailed,
                        IssueClass::UnrepresentableForHc,
                        "Grammatical analysis could not be imported; check its part of speech and features.",
                    );
                    return None;
                }
            };
            (req, out, None, guid.clone())
        }
        Msa::Inflectional {
            guid,
            part_of_speech,
            slots,
            features,
            ..
        } => {
            let req_pos = part_of_speech
                .as_deref()
                .map(|p| ctx.pos.bits_with_descendants(std::iter::once(p)));
            let req = match super::features::build_syn_fs(ctx.syn, req_pos, features.as_ref()) {
                Ok(fs) => acc.fs_interner.intern(fs),
                Err(_) => {
                    ctx.reject(
                        msa_key.clone(),
                        ImportWarningCode::MsaBuildFailed,
                        IssueClass::UnrepresentableForHc,
                        "Grammatical analysis could not be imported; check its part of speech and features.",
                    );
                    return None;
                }
            };
            let empty = acc.fs_interner.intern(pg_featstruct::FeatureStruct::EMPTY);
            (
                req,
                empty,
                slots
                    .is_empty()
                    .then_some(PartialMorphemeReason::InflectionalAffixWithoutTemplateSlot),
                guid.clone(),
            )
        }
        Msa::Unclassified {
            guid,
            part_of_speech,
        } => {
            let req_pos = part_of_speech
                .as_deref()
                .map(|p| ctx.pos.bits_with_descendants(std::iter::once(p)));
            let req = match super::features::build_syn_fs(ctx.syn, req_pos, None) {
                Ok(fs) => acc.fs_interner.intern(fs),
                Err(_) => {
                    ctx.reject(
                        msa_key.clone(),
                        ImportWarningCode::MsaBuildFailed,
                        IssueClass::UnrepresentableForHc,
                        "Grammatical analysis could not be imported; check its part of speech and features.",
                    );
                    return None;
                }
            };
            let empty = acc.fs_interner.intern(pg_featstruct::FeatureStruct::EMPTY);
            (
                req,
                empty,
                Some(PartialMorphemeReason::UnclassifiedAffix),
                guid.clone(),
            )
        }
        Msa::Stem {
            guid,
            from_parts_of_speech,
            ..
        } => {
            // A stem MSA reached through the rule path (clitic/mixed affix forms): required FS is just the attachment POS list, nothing else.
            let req_pos = if from_parts_of_speech.is_empty() {
                None
            } else {
                Some(
                    ctx.pos
                        .bits_with_descendants(from_parts_of_speech.iter().map(String::as_str)),
                )
            };
            let req = match super::features::build_syn_fs(ctx.syn, req_pos, None) {
                Ok(fs) => acc.fs_interner.intern(fs),
                Err(_) => {
                    ctx.reject(
                        msa_key.clone(),
                        ImportWarningCode::MsaBuildFailed,
                        IssueClass::UnrepresentableForHc,
                        "Grammatical analysis could not be imported; check its part of speech and features.",
                    );
                    return None;
                }
            };
            let empty = acc.fs_interner.intern(pg_featstruct::FeatureStruct::EMPTY);
            (req, empty, None, guid.clone())
        }
    };

    // Required MPR features: exception features, for every affix-rule kind.
    let required_mpr = match msa {
        Msa::Derivational {
            from_exception_features,
            from_inflection_class,
            ..
        } => {
            let mut set = crate::model::MprSet::EMPTY;
            for f in from_exception_features {
                let attachment = InventoryKey::attachment(
                    InventoryKind::RuleFeature,
                    msa_guid.clone(),
                    f.clone(),
                    roles::REQUIRED,
                );
                let resolved = ctx.mpr.exception_feature(f);
                ctx.record_attachment(
                    attachment,
                    resolved.is_some(),
                    ImportWarningCode::MsaExceptionFeatureUnresolved,
                    IssueClass::InvalidSource,
                    format!("MSA {msa_guid:?}: exception feature {f:?} does not resolve"),
                );
                if let Some(s) = resolved {
                    set = set.union(&s);
                }
            }
            if let Some(ic) = from_inflection_class {
                let attachment = InventoryKey::attachment(
                    InventoryKind::InflectionClass,
                    msa_guid.clone(),
                    ic.clone(),
                    roles::REQUIRED,
                );
                let resolved = ctx.mpr.infl_class_with_descendants(ic);
                ctx.record_attachment(
                    attachment,
                    resolved.is_some(),
                    ImportWarningCode::MsaInflectionClassUnresolved,
                    IssueClass::InvalidSource,
                    format!("MSA {msa_guid:?}: inflection class {ic:?} does not resolve"),
                );
                if let Some(s) = resolved {
                    set = set.union(&s);
                }
            }
            set
        }
        Msa::Inflectional {
            exception_features, ..
        } => {
            let mut set = crate::model::MprSet::EMPTY;
            for f in exception_features {
                let attachment = InventoryKey::attachment(
                    InventoryKind::RuleFeature,
                    msa_guid.clone(),
                    f.clone(),
                    roles::REQUIRED,
                );
                let resolved = ctx.mpr.exception_feature(f);
                ctx.record_attachment(
                    attachment,
                    resolved.is_some(),
                    ImportWarningCode::MsaExceptionFeatureUnresolved,
                    IssueClass::InvalidSource,
                    format!("MSA {msa_guid:?}: exception feature {f:?} does not resolve"),
                );
                if let Some(s) = resolved {
                    set = set.union(&s);
                }
            }
            set
        }
        _ => crate::model::MprSet::EMPTY,
    };
    let out_mpr = match msa {
        Msa::Derivational {
            to_exception_features,
            to_inflection_class,
            ..
        } => {
            let mut set = crate::model::MprSet::EMPTY;
            for f in to_exception_features {
                let attachment = InventoryKey::attachment(
                    InventoryKind::RuleFeature,
                    msa_guid.clone(),
                    f.clone(),
                    roles::OUT,
                );
                let resolved = ctx.mpr.exception_feature(f);
                ctx.record_attachment(
                    attachment,
                    resolved.is_some(),
                    ImportWarningCode::MsaExceptionFeatureUnresolved,
                    IssueClass::InvalidSource,
                    format!("MSA {msa_guid:?}: exception feature {f:?} does not resolve"),
                );
                if let Some(s) = resolved {
                    set = set.union(&s);
                }
            }
            if let Some(ic) = to_inflection_class {
                let attachment = InventoryKey::attachment(
                    InventoryKind::InflectionClass,
                    msa_guid.clone(),
                    ic.clone(),
                    roles::OUT,
                );
                let resolved = ctx.mpr.infl_class_single(ic);
                ctx.record_attachment(
                    attachment,
                    resolved.is_some(),
                    ImportWarningCode::MsaInflectionClassUnresolved,
                    IssueClass::InvalidSource,
                    format!("MSA {msa_guid:?}: inflection class {ic:?} does not resolve"),
                );
                if let Some(s) = resolved {
                    set = set.union(&s);
                }
            }
            set
        }
        _ => crate::model::MprSet::EMPTY,
    };

    let required_stem_name = match msa {
        Msa::Derivational {
            from_stem_name: Some(sn),
            ..
        } => {
            let attachment = InventoryKey::attachment(
                InventoryKind::StemName,
                msa_guid.clone(),
                sn.clone(),
                roles::REQUIRED,
            );
            let id = ctx.stem_name_by_guid.get(sn).copied();
            ctx.record_attachment(
                attachment,
                id.is_some(),
                ImportWarningCode::MsaStemNameUnresolved,
                IssueClass::InvalidSource,
                format!("MSA {msa_guid:?}: stem name {sn:?} does not resolve"),
            );
            id
        }
        _ => None,
    };

    // A circumfix's allomorph set is the cross-product of its halves, not one def per stored form, so it is built from the whole bucket rather than per-allomorph.
    let pending_start = ctx.pending_rule_refusals.borrow().len();
    let built: Vec<(Vec<String>, SourceMorphPlacement, AffixAllomorphDef)> = if entry
        .lexeme_morph_type
        == MorphType::Circumfix
    {
        build_circumfix_allomorphs(
            entry,
            &rule_form_allos,
            msa,
            &required_mpr,
            &out_mpr,
            mrule_id,
            ctx,
            acc,
        )
    } else {
        rule_form_allos
            .iter()
            .flat_map(|allo| {
                let placement = match shape_of(allo.morph_type) {
                    Some(Shape::Infix) => SourceMorphPlacement::InsertBeforeLast,
                    _ => SourceMorphPlacement::Append,
                };
                build_affix_allomorphs_for(allo, msa, &required_mpr, &out_mpr, mrule_id, ctx, acc)
                    .into_iter()
                    .map(|def| (vec![allo.guid.clone()], placement, def))
                    .collect::<Vec<_>>()
            })
            .collect()
    };

    for allo in allos {
        let was_built = built
            .iter()
            .any(|(sources, _, _)| sources.contains(&allo.guid));
        if !was_built {
            record_unbuilt_gates(allo, ctx);
        }
    }

    let mut allomorphs = Vec::new();
    for (source_guids, placement, def) in built {
        let allo_id = AllomorphId(acc.allomorph_owners.len() as u32);
        acc.allomorph_owners
            .push(AllomorphOwner::Affix(mrule_id, allomorphs.len() as u16));
        for guid in &source_guids {
            ctx.represent_via(
                LineageTarget::MRule(mrule_id.0),
                InventoryKey::object(InventoryKind::Allomorph, guid.clone()),
            );
        }
        let source_guids_key = source_guids.join("+");
        acc.allomorph_sources.push(crate::model::AllomorphSource {
            form_texts: source_guids
                .iter()
                .map(|guid| {
                    entry
                        .allomorphs
                        .iter()
                        .find(|a| a.guid == *guid)
                        .and_then(|a| {
                            super::source_form_text(a, ctx.default_vernacular_ws.as_deref())
                        })
                })
                .collect(),
            form_guids: source_guids.into_iter().map(Some).collect(),
            omitted: false,
            placement,
        });
        // HCLoader registers one allomorph per (MSA, environment) pass in `m_allomorphs` (HCLoader.cs:1167-1178), so every built pass is a copy. A circumfix registers every pairing under its lexeme form (HCLoader.cs:1100-1122), never under a half.
        let index_guid = if entry.lexeme_morph_type == MorphType::Circumfix {
            entry.allomorphs.last().map(|lexeme| lexeme.guid.as_str())
        } else {
            acc.allomorph_sources
                .last()
                .and_then(|source| source.form_guids.first())
                .and_then(Option::as_deref)
        };
        if let Some(guid) = index_guid {
            let guid = guid.to_string();
            acc.allomorph_guid_index
                .entry(guid)
                .or_default()
                .push(allo_id);
        }
        let xml_key = acc.snapshot_allomorph_key(&source_guids_key);
        allomorphs.push(AffixAllomorphDef {
            id: allo_id,
            xml_key,
            ..def
        });
    }
    if allomorphs.is_empty() {
        ctx.abandon_rule_refusals_since(
            pending_start,
            "owning rule produced no loadable allomorphs",
        );
        ctx.reject(
            msa_key,
            ImportWarningCode::MsaNoRuleFormAllomorphs,
            IssueClass::UnrepresentableForHc,
            "affix rule has zero loadable allomorphs",
        );
        return None;
    }

    let morpheme = MorphemeId(acc.morphemes.len() as u32);
    acc.morphemes.push(MorphemeInfo {
        xml_key: msa_guid.clone(),
        source_msa_guid: Some(msa_guid.clone()),
        source_msa_class: Some(msa.fw_class()),
        source_infl_type_guid: None,
        owner: Some(crate::model::MorphemeOwner {
            entry_guid: entry.guid.clone(),
            keys_by_infl_type: false,
        }),
        morph_id: None,
        gloss,
        stratum,
        properties: Vec::new(),
        co_occurrence: Vec::new(),
    });

    let max_apps = ctx
        .snapshot
        .morphology
        .parser_parameters
        .affix_rule_max_applications
        .iter()
        .find(|m| m.msa.eq_ignore_ascii_case(&msa_guid))
        // FieldWorks' HCLoader clamps to 1..=10; a hand-authored snapshot gets the same bound.
        .map_or(1, |m| m.max_applications.clamp(1, 10) as u16);
    acc.mrules
        .push(MorphRuleDef::AffixProcess(AffixProcessRuleDef {
            morpheme,
            name: entry.citation_form.first().map(|f| f.form.clone()),
            blockable: true,
            partial_reason,
            max_apps,
            required_syn_fs,
            out_syn_fs,
            obligatory_features: Vec::new(),
            required_stem_name,
            allomorphs,
            is_template_rule: false,
            is_clitic_rule: None,
        }));

    // Slot -> rule registry: only `Msa::Inflectional` MSAs declare template slots.
    if let Msa::Inflectional { slots, .. } = msa {
        for slot in slots {
            acc.slot_rules
                .entry(slot.clone())
                .or_default()
                .push(mrule_id);
        }
    }

    ctx.represent_via(LineageTarget::MRule(mrule_id.0), msa_key);
    Some(mrule_id)
}

/// Whether `mt` is a circumfix's leading half: HCLoader pairs only the exact prefix type (HCLoader.cs:1102).
pub(crate) fn is_circumfix_prefix_half(mt: MorphType) -> bool {
    mt == MorphType::Prefix
}

/// Whether `mt` is a circumfix's trailing half: HCLoader pairs only the exact suffix type (HCLoader.cs:1107).
pub(crate) fn is_circumfix_suffix_half(mt: MorphType) -> bool {
    mt == MorphType::Suffix
}

/// One allomorph per (prefix, prefix-env) x (suffix, suffix-env) combination, HCLoader's own cross product (HCLoader.cs:1060-1332); see retired divergence 039 (docs/divergences/README.md, Retired entries).
#[allow(clippy::too_many_arguments)]
fn build_circumfix_allomorphs(
    entry: &LexEntry,
    allos: &[&Allomorph],
    msa: &Msa,
    required_mpr: &crate::model::MprSet,
    out_mpr: &crate::model::MprSet,
    mrule_id: MRuleId,
    ctx: &Ctx,
    acc: &mut Acc,
) -> Vec<(Vec<String>, SourceMorphPlacement, AffixAllomorphDef)> {
    let halves = |pick: fn(MorphType) -> bool| -> Vec<&Allomorph> {
        allos
            .iter()
            .copied()
            .filter(|a| a.process.is_none() && pick(a.morph_type))
            .collect()
    };
    let prefixes = halves(is_circumfix_prefix_half);
    let suffixes = halves(is_circumfix_suffix_half);
    for half in prefixes.iter().chain(&suffixes) {
        acc.circumfix_half_guids.insert(half.guid.clone());
    }

    if prefixes.is_empty() || suffixes.is_empty() {
        let entry_name = super::entry_headword(entry, ctx.default_vernacular_ws.as_deref())
            .unwrap_or_else(|| {
                crate::grammar_health::import_catalog::fieldworks_missing_name_fallback(
                    pg_snapshot::FwClass::LexEntry,
                )
            });
        let missing_half = if prefixes.is_empty() {
            "prefix"
        } else {
            "suffix"
        };
        let message = format!("Circumfix entry '{entry_name}' is missing its {missing_half} half.");
        for (index, allo) in allos.iter().enumerate() {
            let key = InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone());
            if index == 0 {
                ctx.reject_with_source(
                    key,
                    ImportWarningCode::CircumfixMissingHalf,
                    IssueClass::UnrepresentableForHc,
                    Some(SourceRef {
                        kind: pg_snapshot::FwClass::LexEntry,
                        id: entry.guid.clone(),
                    }),
                    message.clone(),
                );
            } else {
                ctx.reject(
                    key,
                    ImportWarningCode::CircumfixMissingHalf,
                    IssueClass::UnrepresentableForHc,
                    message.clone(),
                );
            }
        }
        return Vec::new();
    }

    let mut out = Vec::new();
    for prefix in &prefixes {
        let prefix_form = super::format_form(
            super::default_ws_form(&prefix.forms, ctx.default_vernacular_ws.as_deref())
                .unwrap_or(""),
        );
        // HCLoader.cs:1055-1069: only the prefix half's classes, and only under an inflectional MSA.
        let (prefix_infl_mpr, mut prefix_outcomes) =
            read_inflection_classes(prefix, allomorph_class_reading(msa), ctx);
        prefix_outcomes.extend(ignored_features(prefix));
        let required_with_prefix = required_mpr.union(&prefix_infl_mpr);
        for suffix in &suffixes {
            let mut suffix_outcomes = ignored_suffix_classes(suffix);
            suffix_outcomes.extend(ignored_features(suffix));
            let expansion = InventoryKey::expansion(
                InventoryKind::Allomorph,
                prefix.guid.clone(),
                vec![suffix.guid.clone()],
                roles::CIRCUMFIX_CROSS_PRODUCT,
            );
            ctx.synthesized(expansion.clone());
            ctx.considered(expansion.clone());
            ctx.selected(expansion.clone());
            let suffix_form = super::format_form(
                super::default_ws_form(&suffix.forms, ctx.default_vernacular_ws.as_deref())
                    .unwrap_or(""),
            );
            let lead = match insert_segments(&format!("{prefix_form}+"), ctx) {
                Ok(a) => a,
                Err(_) => {
                    ctx.reject_with_source(
                        expansion,
                        ImportWarningCode::AllomorphUnsegmentable,
                        IssueClass::UnrepresentableForHc,
                        Some(SourceRef {
                            kind: pg_snapshot::FwClass::MoForm,
                            id: prefix.guid.clone(),
                        }),
                        format!(
                            "Circumfix prefix form '{prefix_form}' could not be segmented and was skipped."
                        ),
                    );
                    continue;
                }
            };
            let trail = match insert_segments(&format!("+{suffix_form}"), ctx) {
                Ok(a) => a,
                Err(_) => {
                    ctx.reject_with_source(
                        expansion,
                        ImportWarningCode::AllomorphUnsegmentable,
                        IssueClass::UnrepresentableForHc,
                        Some(SourceRef {
                            kind: pg_snapshot::FwClass::MoForm,
                            id: suffix.guid.clone(),
                        }),
                        format!(
                            "Circumfix suffix form '{suffix_form}' could not be segmented and was skipped."
                        ),
                    );
                    continue;
                }
            };
            ctx.represent_via(LineageTarget::MRule(mrule_id.0), expansion);
            // The suffix half is built into this pairing too, not just claimed via the prefix's own returned guid.
            ctx.represent_via(
                LineageTarget::MRule(mrule_id.0),
                InventoryKey::object(InventoryKind::Allomorph, suffix.guid.clone()),
            );

            // `GetAffixAllomorphEnvironments` (HCLoader.cs:1167-1170): `positions` chained onto `environments`, one pass per resolved environment plus a trailing blank pass if the list was empty or any entry failed.
            let prefix_env_guids: Vec<&str> = prefix
                .environments
                .iter()
                .chain(&prefix.positions)
                .map(String::as_str)
                .collect();
            let prefix_passes =
                resolve_environments(&prefix_env_guids, &prefix.guid, mrule_id, ctx);
            let suffix_env_guids: Vec<&str> = suffix
                .environments
                .iter()
                .chain(&suffix.positions)
                .map(String::as_str)
                .collect();
            let suffix_passes =
                resolve_environments(&suffix_env_guids, &suffix.guid, mrule_id, ctx);

            for prefix_pass in &prefix_passes {
                for suffix_pass in &suffix_passes {
                    let (lhs_nodes, environments) = match build_circumfix_lhs(
                        prefix_pass.as_ref(),
                        suffix_pass.as_ref(),
                        ctx,
                    ) {
                        Ok(v) => v,
                        Err(_) => {
                            ctx.note(
                                ImportWarningCode::CircumfixEnvironmentCombinationSkipped,
                                IssueClass::UnrepresentableForHc,
                                SourceRef {
                                    kind: pg_snapshot::FwClass::MoForm,
                                    id: prefix.guid.clone(),
                                },
                                format!(
                                    "Circumfix form '{prefix_form}' has an environment combination that could not be built; that combination was skipped."
                                ),
                            );
                            continue;
                        }
                    };
                    for gate in prefix_outcomes.iter().chain(&suffix_outcomes) {
                        ctx.record_gate(gate.clone());
                    }
                    out.push((
                        vec![prefix.guid.clone(), suffix.guid.clone()],
                        SourceMorphPlacement::Append,
                        AffixAllomorphDef {
                            id: AllomorphId(0),
                            xml_key: String::new(),
                            environments,
                            env_guids: pass_env_guids([prefix_pass.as_ref(), suffix_pass.as_ref()]),
                            co_occurrence: Vec::new(),
                            required_syn_fs: acc
                                .fs_interner
                                .intern(pg_featstruct::FeatureStruct::EMPTY),
                            vars: crate::model::VarTable::default(),
                            required_mpr: required_with_prefix.clone(),
                            excluded_mpr: crate::model::MprSet::EMPTY,
                            out_mpr: out_mpr.clone(),
                            redup_hint: ReduplicationHint::Implicit,
                            lhs: vec![Pattern { nodes: lhs_nodes }],
                            // Leading AND trailing insert around one copy: what `pg_foma::emit::classify_affix` reads as `Role::CircumfixPrefix`.
                            rhs: vec![
                                lead.clone(),
                                OutputAction::Copy(PartRef::Input(0)),
                                trail.clone(),
                            ],
                            properties: Vec::new(),
                        },
                    ));
                }
            }
        }
    }
    out
}

/// The suffix half's inflection classes are never read by HermitCrab (HCLoader.cs:1055-1069).
fn ignored_suffix_classes(suffix: &Allomorph) -> Vec<AllomorphGateOutcome> {
    suffix
        .inflection_classes
        .iter()
        .enumerate()
        .map(|(ordinal, class)| {
            outcome(
                suffix,
                Kind::InflectionClass,
                ordinal,
                Some(class),
                Effect::Ignored,
                Some("circumfixSuffixClassesNotRead"),
            )
        })
        .collect()
}

/// A circumfix half's authored features are never read (HCLoader.cs:1273-1332 sets no syntactic structure).
fn ignored_features(half: &Allomorph) -> Option<AllomorphGateOutcome> {
    half.ms_env_features.as_ref().map(|_| {
        outcome(
            half,
            Kind::RequiredFeatures,
            0,
            None,
            Effect::Ignored,
            Some("circumfixIgnoresAllomorphGates"),
        )
    })
}

/// `LoadCircumfixAffixProcessAllomorph`'s Lhs/environment split (HCLoader.cs:1276-1323): each conditioned half's inner (stem-adjacent) context becomes literal nodes next to its `PrefixNull`/`SuffixNull`, and only the outer contexts become one `AllomorphEnvironment`.
fn build_circumfix_lhs(
    prefix_env: Option<&ResolvedEnvironmentPass>,
    suffix_env: Option<&ResolvedEnvironmentPass>,
    ctx: &Ctx,
) -> Result<(Vec<PatternNode>, Vec<EnvironmentDef>), String> {
    let mut nodes = Vec::new();
    let mut left_env_pattern = None;
    let mut right_env_pattern = None;
    if prefix_env.is_none() && suffix_env.is_none() {
        nodes.extend(environment::any_plus(ctx));
    } else {
        if let Some(ResolvedEnvironmentPass { resolution, .. }) = prefix_env {
            nodes.push(environment::prefix_null(ctx));
            nodes.extend(raw_pattern_nodes(resolution.right.as_ref()));
            if resolution
                .left_text
                .as_deref()
                .is_some_and(|text| !text.is_empty())
            {
                left_env_pattern = resolution.left.clone();
            }
        }
        nodes.extend(environment::any_star(ctx));
        if let Some(ResolvedEnvironmentPass { resolution, .. }) = suffix_env {
            nodes.extend(raw_pattern_nodes(resolution.left.as_ref()));
            nodes.push(environment::suffix_null(ctx));
            if resolution
                .right_text
                .as_deref()
                .is_some_and(|text| !text.is_empty())
            {
                right_env_pattern = resolution.right.clone();
            }
        }
    }
    let mut environments = Vec::new();
    if left_env_pattern.is_some() || right_env_pattern.is_some() {
        environments.push(EnvironmentDef {
            require: true,
            left: left_env_pattern,
            right: right_env_pattern,
            source: None,
        });
    }
    Ok((nodes, environments))
}

fn raw_pattern_nodes(pattern: Option<&Pattern>) -> Vec<PatternNode> {
    pattern
        .into_iter()
        .flat_map(|pattern| pattern.nodes.iter())
        .filter(|node| !matches!(node, PatternNode::Anchor(_)))
        .cloned()
        .collect()
}

/// Publishes literal text from every affix-shaped allomorph (concatenative, circumfix half, or an `MoAffixProcess`'s `RuleMapping::InsertSegments`); a bracket-pattern form is a pattern, not literal text, so it publishes none.
pub(crate) fn collect_text_uses(snapshot: &Snapshot, recorder: &mut SelectionRecorder) {
    let default_ws = snapshot
        .project
        .vernacular_writing_systems
        .first()
        .map(String::as_str);
    for entry in &snapshot.lexicon.entries {
        for allo in &entry.allomorphs {
            let source = SourceRef {
                kind: pg_snapshot::FwClass::MoForm,
                id: allo.guid.clone(),
            };

            if let Some(process) = &allo.process {
                for step in &process.output {
                    if let RuleMapping::InsertSegments { text } = step {
                        let text = text.trim();
                        if !text.is_empty() {
                            recorder.record_text_use(source.clone(), text);
                        }
                    }
                }
                continue;
            }

            if allo.is_abstract {
                continue;
            }
            let Some(shape) = shape_of(allo.morph_type) else {
                continue;
            };
            if matches!(shape, Shape::Infix) && allo.positions.is_empty() {
                continue;
            }

            let form = literal_form(allo, default_ws);
            if form.trim().is_empty() {
                continue;
            }
            if reduplication::is_bracket_form(&form) {
                continue;
            }
            environment::collect_text_uses(
                snapshot,
                allo.environments.iter().chain(&allo.positions),
                recorder,
            );
            recorder.record_text_use(source, &form);
        }
    }
}

fn literal_form(allo: &Allomorph, preferred_ws: Option<&str>) -> String {
    super::format_form(super::default_ws_form(&allo.forms, preferred_ws).unwrap_or(""))
}

/// Checks the selected affix form and reports why a selected allomorph cannot become a rule form.
fn is_valid_rule_form(allo: &Allomorph, ctx: &Ctx) -> bool {
    if let Some(process) = &allo.process {
        if process.input.len() > 1 || process.output.len() > 1 {
            return true;
        }
        let key = InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone());
        ctx.record_load_decision(pg_snapshot::LoadDecisionDraft {
            subject: key,
            pipeline_stage: pg_snapshot::LoadPipelineStage::Compile,
            context_key: "affixProcessArity".into(),
            disposition: pg_snapshot::LoadDisposition::Rejected,
            loaded: Some(false),
            reason_code: pg_snapshot::LoadReasonCode::ConversionIssue(
                "affixProcessUnsupportedArity".into(),
            ),
            effective_value_json: Some(format!(
                "{{\"inputParts\":{},\"outputParts\":{}}}",
                process.input.len(),
                process.output.len()
            )),
            issue_code: None,
        });
        return false;
    }
    if allo.is_abstract {
        return false;
    }
    let key = InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone());
    match allo.morph_type {
        MorphType::Infix | MorphType::InfixingInterfix => {
            if !allo.positions.iter().any(|guid| {
                ctx.env_by_guid.get(guid.as_str()).is_some_and(|env| {
                    ctx.environment_resolution(env).status
                        == environment::EnvironmentResolutionStatus::Valid
                })
            }) {
                // HCLoader's IsValidRuleForm requires a usable insertion position.
                environment::resolve_environment_defs(
                    allo.positions.iter().map(String::as_str),
                    ctx,
                    &allo.guid,
                );
                // `selected` before `reject`, not once for the whole function: the catch-all arm below must stay unselected (see its own comment).
                ctx.selected(key.clone());
                ctx.reject(
                    key,
                    ImportWarningCode::AllomorphNotRuleForm,
                    IssueClass::UnrepresentableForHc,
                    "infix allomorph has no valid position environment",
                );
                false
            } else {
                true
            }
        }
        // Proclitic/Enclitic count as rule forms unconditionally, under the same non-empty/non-abstract gate as prefix/suffix.
        MorphType::Prefix
        | MorphType::PrefixingInterfix
        | MorphType::Suffix
        | MorphType::SuffixingInterfix
        | MorphType::Proclitic
        | MorphType::Enclitic => {
            let form = literal_form(allo, ctx.default_vernacular_ws.as_deref());
            // HCLoader.IsValidRuleForm (HCLoader.cs:571): a bracket pattern other than `[...]` needs a valid phonological environment.
            if !form.trim().is_empty()
                && reduplication::is_bracket_form(&form)
                && !reduplication::is_stem_copy_form(&form)
                && !allo.environments.iter().any(|guid| {
                    ctx.env_by_guid.get(guid.as_str()).is_some_and(|env| {
                        ctx.environment_resolution(env).status
                            == environment::EnvironmentResolutionStatus::Valid
                    })
                })
            {
                ctx.selected(key.clone());
                ctx.reject(
                    key,
                    ImportWarningCode::AllomorphNotRuleForm,
                    IssueClass::UnrepresentableForHc,
                    format!("reduplication pattern {form:?} has no valid phonological environment"),
                );
                return false;
            }
            if form.trim().is_empty() {
                ctx.selected(key.clone());
                ctx.reject(
                    key,
                    ImportWarningCode::AllomorphNotRuleForm,
                    IssueClass::UnrepresentableForHc,
                    "affix allomorph has no non-empty form",
                );
                false
            } else {
                true
            }
        }
        // A circumfix/discontiguous-phrase allomorph is never a valid rule form on its own (a circumfix is built as a prefix/suffix-half cross-product instead); selected then rejected here since neither half-shape check above nor `lexicon.rs`'s stem/clitic bucket ever claims this guid.
        MorphType::Circumfix | MorphType::DiscontigPhrase => {
            ctx.selected(key.clone());
            ctx.reject(
                key,
                ImportWarningCode::AllomorphMorphTypeUnsupportedAsRuleForm,
                IssueClass::UnrepresentableForHc,
                "allomorph morph type is not a valid rule form on its own",
            );
            false
        }
        // HCLoader loads a simulfix or suprafix only as an `MoAffixProcess` (handled at the top); `IsValidRuleForm` has no case for literal text of these types and `IsValidLexEntryForm` wants a stem type, so C# skips it silently. Here it is selected then rejected with a warning, since nothing else claims it.
        MorphType::Simulfix | MorphType::Suprafix => {
            ctx.selected(key.clone());
            ctx.reject(
                key,
                ImportWarningCode::AllomorphMorphTypeUnsupported,
                IssueClass::UnrepresentableForHc,
                format!(
                    "unsupported: {:?} allomorph {:?} is literal text; HermitCrab loads this morph type only as an affix process; skipped",
                    allo.morph_type, allo.guid
                ),
            );
            false
        }
        // Bare Clitic/Particle/Stem/Root/BoundRoot/BoundStem/Phrase are never rule forms for this filter, and no `selected`/`reject` here: `lexicon.rs`'s stem/clitic bucket owns this allomorph guid's selected/represented/rejected identity instead.
        _ => false,
    }
}

/// Whether an MSA reads its allomorphs' inflection classes, and the reason it does not. Only an inflectional MSA does (HCLoader.cs:1094-1123).
fn allomorph_class_reading(msa: &Msa) -> Result<(), &'static str> {
    match msa {
        Msa::Inflectional { .. } => Ok(()),
        Msa::Derivational { .. } => Err("derivationalMsaIgnoresAlloClasses"),
        Msa::Stem { .. } => Err("stemMsaIgnoresAlloClasses"),
        Msa::Unclassified { .. } => Err("unclassifiedMsaIgnoresAlloClasses"),
    }
}

/// Resolves `allo`'s class gates under `reading`; the caller records the outcomes only for a built def.
fn read_inflection_classes(
    allo: &Allomorph,
    reading: Result<(), &'static str>,
    ctx: &Ctx,
) -> (crate::model::MprSet, Vec<AllomorphGateOutcome>) {
    let form = literal_form(allo, ctx.default_vernacular_ws.as_deref());
    let mut set = crate::model::MprSet::EMPTY;
    let mut outcomes = Vec::new();
    for (ordinal, class) in allo.inflection_classes.iter().enumerate() {
        let (effect, reason) = match reading {
            Err(reason) => (Effect::Ignored, Some(reason)),
            Ok(()) => match ctx.mpr.infl_class_with_descendants(class) {
                Some(resolved) => {
                    set = set.union(&resolved);
                    (Effect::Applied, None)
                }
                None => {
                    ctx.note(
                        ImportWarningCode::AllomorphInflectionClassUnresolved,
                        IssueClass::InvalidSource,
                        SourceRef {
                            kind: pg_snapshot::FwClass::MoForm,
                            id: allo.guid.clone(),
                        },
                        format!(
                            "Allomorph '{form}' refers to an inflection class that is not defined."
                        ),
                    );
                    (Effect::Unresolved, None)
                }
            },
        };
        outcomes.push(outcome(
            allo,
            Kind::InflectionClass,
            ordinal,
            Some(class),
            effect,
            reason,
        ));
    }
    (set, outcomes)
}

/// One gate outcome of `allo`, keyed by its authored position.
fn outcome(
    allo: &Allomorph,
    gate_kind: Kind,
    ordinal: usize,
    target: Option<&String>,
    effect: Effect,
    reason_code: Option<&'static str>,
) -> AllomorphGateOutcome {
    AllomorphGateOutcome {
        allomorph_guid: allo.guid.clone(),
        gate_kind,
        ordinal: ordinal as u32,
        target_guid: target.cloned(),
        effect,
        reason_code,
    }
}

/// Records the class gates a built def applies or skips; called only for a def that was built.
fn record_class_outcomes(outcomes: &[AllomorphGateOutcome], ctx: &Ctx) {
    for gate in outcomes {
        ctx.record_gate(gate.clone());
    }
}

/// Publishes the gates of an allomorph no def was built from. A built allomorph records its gates where they are decided.
fn record_unbuilt_gates(allo: &Allomorph, ctx: &Ctx) {
    let not_represented = Some("allomorphNotRepresented");
    for (ordinal, class) in allo.inflection_classes.iter().enumerate() {
        ctx.record_gate(outcome(
            allo,
            Kind::InflectionClass,
            ordinal,
            Some(class),
            Effect::Ignored,
            not_represented,
        ));
    }
    if allo.ms_env_features.is_some() {
        ctx.record_gate(outcome(
            allo,
            Kind::RequiredFeatures,
            0,
            None,
            Effect::Ignored,
            not_represented,
        ));
    }
}

/// Builds every `AffixAllomorphDef` a single LCM allomorph expands to: one per valid environment (or a single environment-less pass) for a concatenative form, or exactly one for an `MoAffixProcess`. Returns a placeholder with `id` overwritten immediately by the caller.
fn build_affix_allomorphs_for(
    allo: &Allomorph,
    msa: &Msa,
    required_mpr: &crate::model::MprSet,
    out_mpr: &crate::model::MprSet,
    mrule_id: MRuleId,
    ctx: &Ctx,
    acc: &mut Acc,
) -> Vec<AffixAllomorphDef> {
    let form = literal_form(allo, ctx.default_vernacular_ws.as_deref());

    let (allo_infl_mpr, class_outcomes) =
        read_inflection_classes(allo, allomorph_class_reading(msa), ctx);

    if let Some(process) = &allo.process {
        return match build_process_allomorph(
            allo,
            process,
            required_mpr,
            &allo_infl_mpr,
            out_mpr,
            ctx,
            acc,
        ) {
            Ok(def) => {
                record_class_outcomes(&class_outcomes, ctx);
                vec![def]
            }
            Err(_) => {
                ctx.reject(
                    InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone()),
                    ImportWarningCode::AllomorphProcessBuildFailed,
                    IssueClass::UnrepresentableForHc,
                    "Affix allomorph could not be imported; check its input and output mappings.",
                );
                Vec::new()
            }
        };
    }

    let Some(shape) = shape_of(allo.morph_type) else {
        ctx.reject(
            InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone()),
            ImportWarningCode::AllomorphMorphTypeUnsupported,
            IssueClass::UnrepresentableForHc,
            format!(
                "unsupported: morph type of allomorph {:?} not implemented as an affix rule; skipped",
                allo.guid
            ),
        );
        return Vec::new();
    };

    let combined_env_guids: Vec<&str> = allo
        .environments
        .iter()
        .chain(&allo.positions)
        .map(String::as_str)
        .collect();

    // C# reads the form as written (HCLoader.cs:1493), not through `FormatForm`.
    let raw_form = super::default_ws_form(&allo.forms, ctx.default_vernacular_ws.as_deref())
        .unwrap_or("")
        .trim();
    let bracket_form = !matches!(shape, Shape::Infix) && reduplication::is_bracket_form(raw_form);

    let pending_start = ctx.pending_rule_refusals.borrow().len();
    let mut out = Vec::new();
    for pass in resolve_environments(&combined_env_guids, &allo.guid, mrule_id, ctx) {
        let built = if !bracket_form {
            build_concatenative(&form, pass.as_ref(), shape, ctx)
        } else if reduplication::is_stem_copy_form(raw_form) {
            reduplication::build_stem_copy(raw_form, ctx)
                .map(|(lhs, rhs, _)| (lhs, rhs, Vec::new()))
        } else {
            reduplication::validate_form(raw_form, ctx).and_then(|()| {
                let side = |pick: fn(&environment::EnvironmentResolution) -> &Option<String>| {
                    pass.as_ref()
                        .and_then(|pass| pick(&pass.resolution).as_deref())
                        .unwrap_or("")
                };
                let (lhs, rhs, notes) = reduplication::build(
                    raw_form,
                    shape,
                    side(|r| &r.left_text),
                    side(|r| &r.right_text),
                    ctx,
                )?;
                for note in notes {
                    ctx.note(
                        ImportWarningCode::AllomorphReduplicationInvalid,
                        IssueClass::UnrepresentableForHc,
                        SourceRef {
                            kind: pg_snapshot::FwClass::MoForm,
                            id: allo.guid.clone(),
                        },
                        format!("Allomorph '{raw_form}': {note}"),
                    );
                }
                Ok((lhs, rhs, Vec::new()))
            })
        };
        match built {
            Ok((lhs, rhs, environments)) => {
                let required_syn_fs = match &allo.ms_env_features {
                    Some(fs) => match super::features::build_syn_fs(ctx.syn, None, Some(fs)) {
                        Ok(v) => {
                            ctx.record_gate(AllomorphGateOutcome {
                                allomorph_guid: allo.guid.clone(),
                                gate_kind: Kind::RequiredFeatures,
                                ordinal: 0,
                                target_guid: None,
                                effect: Effect::Applied,
                                reason_code: None,
                            });
                            acc.fs_interner.intern(v)
                        }
                        Err(_) => {
                            ctx.record_gate(AllomorphGateOutcome {
                                allomorph_guid: allo.guid.clone(),
                                gate_kind: Kind::RequiredFeatures,
                                ordinal: 0,
                                target_guid: None,
                                effect: Effect::Unresolved,
                                reason_code: None,
                            });
                            ctx.note(
                                ImportWarningCode::AllomorphFeatureBuildFailed,
                                IssueClass::UnrepresentableForHc,
                                SourceRef {
                                    kind: pg_snapshot::FwClass::MoForm,
                                    id: allo.guid.clone(),
                                },
                                format!(
                                    "Allomorph '{form}' has morphosyntactic features that cannot be imported."
                                ),
                            );
                            continue;
                        }
                    },
                    None => acc.fs_interner.intern(pg_featstruct::FeatureStruct::EMPTY),
                };
                out.push(AffixAllomorphDef {
                    id: AllomorphId(0),
                    xml_key: String::new(),
                    environments,
                    env_guids: pass_env_guids([pass.as_ref()]),
                    co_occurrence: Vec::new(),
                    required_syn_fs,
                    vars: crate::model::VarTable::default(),
                    required_mpr: required_mpr.union(&allo_infl_mpr),
                    excluded_mpr: crate::model::MprSet::EMPTY,
                    out_mpr: out_mpr.clone(),
                    // The reduplication branch sets no hint; `[...]` and literal forms set it from the morph type.
                    redup_hint: match allo.morph_type {
                        MorphType::Prefix
                            if !bracket_form || reduplication::is_stem_copy_form(raw_form) =>
                        {
                            ReduplicationHint::Prefix
                        }
                        MorphType::Suffix
                            if !bracket_form || reduplication::is_stem_copy_form(raw_form) =>
                        {
                            ReduplicationHint::Suffix
                        }
                        _ => ReduplicationHint::Implicit,
                    },
                    lhs,
                    rhs,
                    properties: Vec::new(),
                });
            }
            Err(error) if bracket_form => ctx.note(
                ImportWarningCode::AllomorphReduplicationInvalid,
                IssueClass::UnrepresentableForHc,
                SourceRef {
                    kind: pg_snapshot::FwClass::MoForm,
                    id: allo.guid.clone(),
                },
                format!("Allomorph '{raw_form}' has an invalid reduplication pattern ({error}); skipped."),
            ),
            Err(_) => ctx.note(
                ImportWarningCode::AllomorphEnvironmentBuildFailed,
                IssueClass::UnrepresentableForHc,
                SourceRef {
                    kind: pg_snapshot::FwClass::MoForm,
                    id: allo.guid.clone(),
                },
                format!(
                    "Allomorph '{form}' could not be built in one of its phonological environments."
                ),
            ),
        }
    }
    if !out.is_empty() {
        record_class_outcomes(&class_outcomes, ctx);
    }
    // Selected as a rule form but every pass failed to build one: reject it rather than leave it silently unrepresented.
    if out.is_empty() {
        ctx.abandon_rule_refusals_since(
            pending_start,
            "owning allomorph produced no executable definition",
        );
        ctx.reject(
            InventoryKey::object(InventoryKind::Allomorph, allo.guid.clone()),
            ImportWarningCode::AllomorphUnsegmentable,
            IssueClass::UnrepresentableForHc,
            format!(
                "Allomorph '{form}' could not be loaded in any of its phonological environments."
            ),
        );
    }
    out
}

/// LHS/RHS/environment triple a concatenative shape builds.
type ConcatBuild = (Vec<Pattern>, Vec<OutputAction>, Vec<EnvironmentDef>);

/// The environment GUIDs of the passes an allomorph was built from.
fn pass_env_guids<'a>(
    passes: impl IntoIterator<Item = Option<&'a ResolvedEnvironmentPass>>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for source in passes
        .into_iter()
        .flatten()
        .filter_map(|p| p.source.as_ref())
    {
        if let Some(guid) = source.guid.clone().or_else(|| source.id.clone()) {
            if !out.contains(&guid) {
                out.push(guid);
            }
        }
    }
    out
}

struct ResolvedEnvironmentPass {
    resolution: environment::EnvironmentResolution,
    source: Option<EnvironmentSource>,
}

fn build_concatenative(
    form: &str,
    pass: Option<&ResolvedEnvironmentPass>,
    shape: Shape,
    ctx: &Ctx,
) -> Result<ConcatBuild, String> {
    let resolution = pass.map(|pass| &pass.resolution);
    let left_str = resolution
        .and_then(|resolved| resolved.left_text.as_deref())
        .unwrap_or("");
    let right_str = resolution
        .and_then(|resolved| resolved.right_text.as_deref())
        .unwrap_or("");
    let source = pass.and_then(|pass| pass.source.clone());
    match shape {
        Shape::Suffix => {
            let mut nodes = Vec::new();
            if left_str.is_empty() {
                nodes.extend(environment::any_plus(ctx));
            } else {
                if left_str.starts_with('#') {
                    nodes.push(environment::prefix_null(ctx));
                } else {
                    nodes.extend(environment::any_star(ctx));
                }
                nodes.extend(raw_pattern_nodes(
                    resolution.and_then(|resolved| resolved.left.as_ref()),
                ));
                nodes.push(environment::suffix_null(ctx));
            }
            let lhs = vec![Pattern { nodes }];
            let insert = format!("+{form}");
            let rhs = vec![
                OutputAction::Copy(PartRef::Input(0)),
                insert_segments(&insert, ctx)?,
            ];
            let mut environments = Vec::new();
            if !right_str.is_empty() {
                if let Some(p) = resolution.and_then(|resolved| resolved.right.clone()) {
                    environments.push(EnvironmentDef {
                        require: true,
                        left: None,
                        right: Some(p),
                        source: source.clone(),
                    });
                }
            }
            Ok((lhs, rhs, environments))
        }
        Shape::Prefix => {
            let mut nodes = Vec::new();
            if right_str.is_empty() {
                nodes.extend(environment::any_plus(ctx));
            } else {
                nodes.push(environment::prefix_null(ctx));
                nodes.extend(raw_pattern_nodes(
                    resolution.and_then(|resolved| resolved.right.as_ref()),
                ));
                if right_str.ends_with('#') {
                    nodes.push(environment::suffix_null(ctx));
                } else {
                    nodes.extend(environment::any_star(ctx));
                }
            }
            let lhs = vec![Pattern { nodes }];
            let insert = format!("{form}+");
            let rhs = vec![
                insert_segments(&insert, ctx)?,
                OutputAction::Copy(PartRef::Input(0)),
            ];
            let mut environments = Vec::new();
            if !left_str.is_empty() {
                if let Some(p) = resolution.and_then(|resolved| resolved.left.clone()) {
                    environments.push(EnvironmentDef {
                        require: true,
                        left: Some(p),
                        right: None,
                        source: source.clone(),
                    });
                }
            }
            Ok((lhs, rhs, environments))
        }
        Shape::Infix => {
            let mut left_nodes = if left_str.starts_with('#') {
                vec![environment::prefix_null(ctx)]
            } else {
                environment::any_star(ctx)
            };
            left_nodes.extend(raw_pattern_nodes(
                resolution.and_then(|resolved| resolved.left.as_ref()),
            ));
            let mut right_nodes =
                raw_pattern_nodes(resolution.and_then(|resolved| resolved.right.as_ref()));
            if right_str.ends_with('#') {
                right_nodes.push(environment::suffix_null(ctx));
            } else {
                right_nodes.extend(environment::any_star(ctx));
            }
            let lhs = vec![
                Pattern { nodes: left_nodes },
                Pattern { nodes: right_nodes },
            ];
            let insert = format!("+{form}+");
            let rhs = vec![
                OutputAction::Copy(PartRef::Input(0)),
                insert_segments(&insert, ctx)?,
                OutputAction::Copy(PartRef::Input(1)),
            ];
            Ok((lhs, rhs, Vec::new()))
        }
    }
}

pub(super) fn insert_segments(text: &str, ctx: &Ctx) -> Result<OutputAction, String> {
    let shape = crate::segment::segment_load(ctx.table, text).map_err(|e| e.to_string())?;
    Ok(OutputAction::InsertSegments {
        table: ctx.table_id,
        shape: crate::model::SegmentedText {
            text: text.to_string(),
            shape,
        },
    })
}

/// Defers environment issues so unreachable owners retain their nonfatal classification.
fn defer_environment_issue(
    ctx: &Ctx,
    mrule: MRuleId,
    key: InventoryKey,
    code: pg_snapshot::ImportWarningCode,
    class: IssueClass,
    source: Option<SourceRef>,
    message: impl Into<String>,
) {
    let fatal = code != ImportWarningCode::EnvironmentInvalid;
    ctx.defer_rule_refusal(
        key,
        ConversionIssue {
            code,
            class,
            source,
            fatal,
            message: message.into(),
        },
        vec![mrule],
    );
}

fn resolve_environments(
    guids: &[&str],
    allo_guid: &str,
    mrule_id: MRuleId,
    ctx: &Ctx,
) -> Vec<Option<ResolvedEnvironmentPass>> {
    let mut out = Vec::new();
    let mut has_blank = guids.is_empty();
    for g in guids {
        let attachment = InventoryKey::attachment(
            InventoryKind::Environment,
            allo_guid.to_string(),
            g.to_string(),
            roles::ENVIRONMENT,
        );
        ctx.authored(attachment.clone());
        ctx.considered(attachment.clone());
        let Some(env) = ctx.env_by_guid.get(g) else {
            ctx.selected(attachment.clone());
            defer_environment_issue(
                ctx,
                mrule_id,
                attachment,
                ImportWarningCode::EnvironmentInvalid,
                IssueClass::InvalidSource,
                Some(SourceRef {
                    kind: pg_snapshot::FwClass::MoForm,
                    id: allo_guid.to_string(),
                }),
                format!("environment {g:?} does not resolve"),
            );
            has_blank = true;
            continue;
        };
        ctx.selected(attachment.clone());
        let env_object = InventoryKey::object(InventoryKind::Environment, env.guid.clone());
        ctx.considered(env_object.clone());
        ctx.selected(env_object.clone());
        let resolution = ctx.environment_resolution(env);
        if resolution.status == environment::EnvironmentResolutionStatus::Invalid {
            let cause = resolution
                .error
                .clone()
                .unwrap_or_else(|| "invalid environment".into());
            let source = Some(SourceRef {
                kind: pg_snapshot::FwClass::PhEnvironment,
                id: env.guid.clone(),
            });
            defer_environment_issue(
                ctx,
                mrule_id,
                attachment,
                ImportWarningCode::EnvironmentInvalid,
                IssueClass::InvalidSource,
                source.clone(),
                format!("environment validation failed: {cause}"),
            );
            defer_environment_issue(
                ctx,
                mrule_id,
                env_object,
                ImportWarningCode::EnvironmentInvalid,
                IssueClass::InvalidSource,
                source,
                "environment representation failed validation",
            );
            has_blank = true;
            continue;
        }
        out.push(Some(ResolvedEnvironmentPass {
            resolution,
            source: Some(environment::snapshot_environment_source(env)),
        }));
        ctx.represented(attachment);
        ctx.represented(env_object);
    }
    if has_blank {
        out.push(None);
    }
    out
}

/// A direct transcription of the snapshot's `AffixProcess.input`/`.output`; no environment cross-product (a process allomorph carries no phone-environment/position data in LCM).
fn build_process_allomorph(
    allo: &Allomorph,
    process: &pg_snapshot::lexicon::AffixProcess,
    required_mpr: &crate::model::MprSet,
    allo_infl_mpr: &crate::model::MprSet,
    out_mpr: &crate::model::MprSet,
    ctx: &Ctx,
    acc: &mut Acc,
) -> Result<AffixAllomorphDef, String> {
    let mut lhs = Vec::with_capacity(process.input.len());
    for part in &process.input {
        let nodes = match part {
            PhonContext::Variable => environment::any_star(ctx),
            other => phon_context_nodes(other, ctx)?,
        };
        // HCLoader erases a word boundary inside a sequence but rejects a part left with no nodes (HCLoader.cs:1407, 2397).
        if nodes.is_empty() {
            return Err("input part has no pattern nodes".to_string());
        }
        lhs.push(Pattern { nodes });
    }

    let mut rhs = Vec::with_capacity(process.output.len());
    for step in &process.output {
        rhs.push(match step {
            RuleMapping::InsertNaturalClass { natural_class } => {
                let nc = ctx
                    .natclass_by_guid
                    .get(natural_class)
                    .copied()
                    .ok_or_else(|| ctx.unresolved_reference("natural class", natural_class))?;
                OutputAction::InsertContext(SimpleContext {
                    nat_class: nc,
                    vars: Vec::new(),
                })
            }
            RuleMapping::CopyFromInput { part } => {
                if *part == 0 || *part as usize > process.input.len() {
                    return Err(format!("CopyFromInput part {part} out of range"));
                }
                OutputAction::Copy(PartRef::Input((*part - 1) as u16))
            }
            RuleMapping::InsertSegments { text } => {
                if text.trim().is_empty() {
                    return Err("insert-phones step has no representation".to_string());
                }
                insert_segments(text.trim(), ctx)?
            }
            RuleMapping::ModifyFromInput {
                part,
                natural_class,
            } => {
                if *part == 0 || *part as usize > process.input.len() {
                    return Err(format!("ModifyFromInput part {part} out of range"));
                }
                let nc = ctx
                    .natclass_by_guid
                    .get(natural_class)
                    .copied()
                    .ok_or_else(|| ctx.unresolved_reference("natural class", natural_class))?;
                OutputAction::Modify(
                    PartRef::Input((*part - 1) as u16),
                    SimpleContext {
                        nat_class: nc,
                        vars: Vec::new(),
                    },
                )
            }
        });
    }

    let redup_hint = match allo.morph_type {
        MorphType::Prefix => ReduplicationHint::Prefix,
        MorphType::Suffix => ReduplicationHint::Suffix,
        _ => ReduplicationHint::Implicit,
    };

    Ok(AffixAllomorphDef {
        env_guids: Vec::new(),
        id: AllomorphId(0),
        xml_key: String::new(),
        environments: Vec::new(),
        co_occurrence: Vec::new(),
        required_syn_fs: acc.fs_interner.intern(pg_featstruct::FeatureStruct::EMPTY),
        vars: crate::model::VarTable::default(),
        required_mpr: required_mpr.union(allo_infl_mpr),
        excluded_mpr: crate::model::MprSet::EMPTY,
        out_mpr: out_mpr.clone(),
        redup_hint,
        lhs,
        rhs,
        properties: Vec::new(),
    })
}

/// Recursive dispatch over the phonological-context tree shape shared by rewrite rules and `MoAffixProcess` input parts.
pub(crate) fn phon_context_nodes(
    pc: &PhonContext,
    ctx: &Ctx,
) -> Result<Vec<crate::model::PatternNode>, String> {
    use crate::model::PatternNode;
    match pc {
        PhonContext::Sequence { members } => {
            let mut out = Vec::new();
            for m in members {
                out.extend(phon_context_nodes(m, ctx)?);
            }
            Ok(out)
        }
        PhonContext::Iteration { min, max, member } => {
            let children = phon_context_nodes(member, ctx)?;
            // A failed member drops out of a sequence in HCLoader; only the top-level check rejects.
            if children.is_empty() {
                return Ok(Vec::new());
            }
            Ok(vec![PatternNode::Quantifier {
                min: (*min).max(0) as u32,
                max: if *max < 0 { None } else { Some(*max as u32) },
                children,
            }])
        }
        PhonContext::Segment { phoneme } => {
            let cd = ctx
                .phoneme_of
                .get(phoneme)
                .copied()
                .ok_or_else(|| ctx.unresolved_reference("phoneme", phoneme))?;
            Ok(vec![PatternNode::CharDef(cd)])
        }
        PhonContext::NaturalClass {
            natural_class,
            plus_variables,
            minus_variables,
        } => {
            if !plus_variables.is_empty() || !minus_variables.is_empty() {
                return Err(
                    "alpha-variable natural-class constraints outside a rewrite rule are not \
                     supported"
                        .to_string(),
                );
            }
            let nc = ctx
                .natclass_by_guid
                .get(natural_class)
                .copied()
                .ok_or_else(|| ctx.unresolved_reference("natural class", natural_class))?;
            Ok(vec![PatternNode::Context(SimpleContext {
                nat_class: nc,
                vars: Vec::new(),
            })])
        }
        PhonContext::Boundary { marker } => {
            let cd = ctx
                .boundary_of
                .get(marker)
                .copied()
                .ok_or_else(|| ctx.unresolved_reference("boundary marker", marker))?;
            Ok(vec![PatternNode::CharDef(cd)])
        }
        PhonContext::WordBoundary => Ok(Vec::new()),
        PhonContext::Variable => Ok(environment::any_star(ctx)),
    }
}
