use pg_snapshot::{ConversionIssue, ImportWarningCode, Snapshot, Warning};

use super::issue_codes;

pub(super) fn from_issues(snapshot: &Snapshot, issues: &[ConversionIssue]) -> Vec<Warning> {
    issues
        .iter()
        .map(|issue| from_issue(snapshot, issue))
        .collect()
}

pub(super) fn from_import_issues(
    snapshot: &Snapshot,
    issues: &[ConversionIssue],
    imported: &[Warning],
) -> Vec<Warning> {
    issues
        .iter()
        .filter(|issue| {
            if issue.source.is_none()
                && issue.code == ImportWarningCode::FwdataInvalidParserParameter
            {
                return !imported.iter().any(|warning| {
                    warning.code == issue.code.wire()
                        && warning.subjects.iter().any(|subject| {
                            subject.status == pg_snapshot::FwSubjectStatus::ProjectSettings
                        })
                });
            }
            !issue.source.as_ref().is_some_and(|source| {
                let id =
                    pg_snapshot::canonical_guid(&source.id).unwrap_or_else(|| source.id.clone());
                imported.iter().any(|warning| {
                    warning.code == issue.code.wire()
                        && warning.subjects.iter().any(|subject| {
                            subject.class == source.kind
                                && subject.guid.as_deref() == Some(id.as_str())
                        })
                })
            })
        })
        .map(|issue| from_issue(snapshot, issue))
        .collect()
}

pub(super) fn deduplicate(warnings: impl IntoIterator<Item = Warning>) -> Vec<Warning> {
    let mut unique = Vec::new();
    for warning in warnings {
        if unique.iter().any(|existing| same_fact(existing, &warning)) {
            // Preserve the caller's preferred wording while retaining stable first-seen order.
        } else {
            unique.push(warning);
        }
    }
    unique
}

pub(super) fn from_issue(snapshot: &Snapshot, issue: &ConversionIssue) -> Warning {
    if issue.code == issue_codes::ENVIRONMENT_INVALID {
        if let Some(source) = issue
            .source
            .as_ref()
            .filter(|source| source.kind == pg_snapshot::FwClass::PhEnvironment)
        {
            if let Some(environment) = snapshot
                .phonology
                .environments
                .iter()
                .find(|environment| environment.guid == source.id)
            {
                let name = if environment.name.is_empty() {
                    environment.representation.clone()
                } else {
                    environment.name.clone()
                };
                let mut warning = Warning::from_conversion_issue(issue);
                warning.message = issue
                    .message
                    .strip_prefix("environment validation failed: ")
                    .map(|cause| {
                        format!(
                            "Phonological environment '{name}' is invalid: {}.",
                            cause.trim_end_matches('.')
                        )
                    })
                    .unwrap_or_else(|| {
                        format!(
                            "Phonological environment '{name}' is invalid; check its expression."
                        )
                    });
                warning.set_primary_subject_name(name.clone());
                warning.subjects[0].field = Some("StringRepresentation".into());
                if !warning.message.contains(&environment.representation) {
                    warning
                        .message
                        .push_str(&format!(" Expression: {:?}.", environment.representation));
                }
                for entry in &snapshot.lexicon.entries {
                    for allo in &entry.allomorphs {
                        if allo.environments.contains(&environment.guid)
                            || allo.positions.contains(&environment.guid)
                        {
                            let form =
                                super::best_ws(&allo.forms, None).unwrap_or("unnamed allomorph");
                            let headword =
                                super::entry_headword(entry, None).unwrap_or("unnamed entry");
                            warning.message.push_str(&format!(
                                " Ignored for allomorph '{form}' of entry '{headword}'."
                            ));
                            warning.subjects.push(
                                pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::MoForm)
                                    .guid(&allo.guid)
                                    .name(form)
                                    .field(if allo.positions.contains(&environment.guid) {
                                        "Position"
                                    } else {
                                        "PhoneEnv"
                                    }),
                            );
                            warning.subjects.push(
                                pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::LexEntry)
                                    .guid(&entry.guid)
                                    .name(headword),
                            );
                        }
                    }
                }
                return warning;
            }
        }
    }

    let mut warning = Warning::from_conversion_issue(issue);
    if issue.code == ImportWarningCode::RuleNodeDropped {
        // The rule's own dropped nodes are distinct facts: the ordinal in the message keeps the deduplicator from merging them.
        let ordinal = issue
            .message
            .split_once("dropped node ")
            .and_then(|(_, rest)| rest.split_once(':'))
            .map(|(n, _)| n.to_string());
        if let (Some(subject), Some(n)) = (warning.subjects.first_mut(), ordinal) {
            *subject = subject.clone().field(format!("dropped node {n}"));
        }
    }
    if matches!(
        issue.code,
        ImportWarningCode::FeatureConstraintUnresolved
            | ImportWarningCode::FeatureConstraintPhonFeatureUnresolved
    ) {
        if let Some(subject) = warning.subjects.first_mut() {
            *subject = subject.clone().source_class("PhFeatureConstraint");
            if issue.code == ImportWarningCode::FeatureConstraintUnresolved {
                *subject = subject.clone().unresolved_reference();
            } else {
                *subject = subject.clone().field("Feature");
            }
        }
    }
    if issue.code == ImportWarningCode::InvalidSourceMissingGuid {
        if let Some(subject) = warning.subjects.first_mut() {
            subject.guid = None;
        }
    }
    if issue.source.is_none()
        && matches!(
            issue.code,
            ImportWarningCode::SourceProvenanceUnknown
                | ImportWarningCode::StrataUnknownRule
                | ImportWarningCode::BoundaryMorphMarkerUnresolved
                | ImportWarningCode::FwdataInvalidParserParameter
        )
    {
        let mut subject = pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::Project)
            .name(snapshot.project.name.clone())
            .project_settings();
        if issue.code == ImportWarningCode::StrataUnknownRule {
            subject = subject.field("Strata");
        }
        warning.subjects.push(subject);
    }
    if let Some(source) = issue.source.as_ref() {
        let inferred_segment = matches!(
            issue.code,
            ImportWarningCode::ProvisionalLetter | ImportWarningCode::ProvisionalBoundary
        );
        let name = if inferred_segment {
            source.id.strip_prefix("inferred:").map(str::to_string)
        } else {
            name_for_source(snapshot, source)
                .filter(|name| !name.trim().is_empty())
                .or_else(|| {
                    Some(
                        pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                            source.kind,
                        )
                        .to_string(),
                    )
                })
        };
        if let Some(name) = name {
            warning.set_primary_subject_name(name.clone());
            if inferred_segment {
                if let Some(subject) = warning.subjects.first_mut() {
                    subject.guid = None;
                }
            }
            match issue.code.clone() {
                ImportWarningCode::MsaBuildFailed => {
                    warning.message = format!(
                        "Grammatical analysis for '{name}' could not be imported; check its part of speech and features."
                    );
                }
                ImportWarningCode::MruleUnreachableCompacted => {
                    let kind = match source.kind {
                        pg_snapshot::FwClass::MoForm => "Affix allomorph",
                        _ => "Inflectional affix",
                    };
                    warning.message = format!(
                        "{kind} '{name}' is never used: no enabled affix template includes it."
                    );
                }
                ImportWarningCode::CooccurrenceTargetUnreachable => {
                    warning.message = format!(
                        "Ad hoc rule for '{name}' is never used: an affix it refers to is never used."
                    );
                }
                ImportWarningCode::NaturalClassUnreferencedCompacted => {
                    warning.message =
                        format!("Natural class '{name}' is not used by any rule or environment.");
                }
                ImportWarningCode::AllomorphMorphTypeUnsupportedAsRuleForm => {
                    warning.message =
                        format!("'{name}' is loaded through its separate parts, not as one form.");
                }
                ImportWarningCode::PhonemeNoRepresentation => {
                    warning.message = format!("Phoneme '{name}' has no grapheme representation.");
                }
                ImportWarningCode::PhonemeNfdCollision => {
                    warning.message = match other_phoneme_name_for_collision(snapshot, source) {
                        Some(other_name) => format!(
                            "Phoneme '{name}' has a representation that collides with phoneme '{other_name}'."
                        ),
                        None => format!(
                            "Phoneme '{name}' has a representation that collides with an earlier phoneme or boundary marker."
                        ),
                    };
                }
                ImportWarningCode::PhonemeFeatureUnresolved => {
                    warning.message = format!(
                        "Phoneme '{name}' refers to a phonological feature or value that is not defined."
                    );
                }
                ImportWarningCode::PhonemeComplexFeatureUnsupported => {
                    warning.message = format!(
                        "Phoneme '{name}' has a complex feature value that the importer cannot represent."
                    );
                }
                ImportWarningCode::PhonComplexFeatureUnsupported => {
                    warning.message = format!(
                        "Complex phonological feature '{name}' is not supported and was ignored."
                    );
                }
                ImportWarningCode::NatclassSegmentsMemberUnresolved => {
                    warning.message =
                        format!("Natural class '{name}' refers to a phoneme that is not defined.");
                }
                ImportWarningCode::NatclassFeatureConstraintUnresolved => {
                    warning.message = format!(
                        "Natural class '{name}' refers to a phonological feature or value that is not defined."
                    );
                }
                ImportWarningCode::NatclassComplexFeatureUnsupported => {
                    warning.message = format!(
                        "Natural class '{name}' has a complex phonological feature value that the importer cannot represent."
                    );
                }
                ImportWarningCode::MsaNoAllomorphs => {
                    warning.message = format!("Lexical entry '{name}' has no usable allomorphs.");
                }
                ImportWarningCode::MsaNoRuleFormAllomorphs => {
                    warning.message = format!(
                        "Grammatical analysis '{name}' has no affix form PanGloss can load."
                    );
                }
                ImportWarningCode::StemNameBuildFailed => {
                    warning.message = format!(
                        "Stem allomorph label '{name}' could not be loaded; inspect its Feature Sets."
                    );
                }
                ImportWarningCode::AllomorphMorphTypeUnsupported => {
                    warning.message = format!(
                        "Allomorph '{name}' has a morph type that cannot be loaded as an affix rule."
                    );
                }
                ImportWarningCode::AllomorphNotRuleForm => {
                    let allomorph_name = if name.trim().is_empty() {
                        pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                            pg_snapshot::FwClass::MoForm,
                        )
                    } else {
                        name.as_str()
                    };
                    warning.set_primary_subject_name(allomorph_name.to_string());
                    let entry = snapshot.lexicon.entries.iter().find(|entry| {
                        entry
                            .allomorphs
                            .iter()
                            .any(|allomorph| allomorph.guid == source.id)
                    });
                    if let Some(entry) = entry {
                        let entry_source = pg_snapshot::SourceRef {
                            kind: pg_snapshot::FwClass::LexEntry,
                            id: entry.guid.clone(),
                        };
                        let entry_name = name_for_source(snapshot, &entry_source)
                            .filter(|entry_name| !entry_name.trim().is_empty())
                            .unwrap_or_else(|| {
                                pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                                    pg_snapshot::FwClass::LexEntry,
                                )
                                .to_string()
                            });
                        warning.subjects.push(
                            pg_snapshot::FwObjectRef::new(pg_snapshot::FwClass::LexEntry)
                                .guid(entry.guid.clone())
                                .name(entry_name.clone()),
                        );
                        warning.message = format!(
                            "Affix allomorph in lexical entry '{entry_name}' cannot be used in this affix analysis: {}", issue.message
                        );
                    } else {
                        warning.message = format!(
                            "Affix allomorph '{allomorph_name}' cannot be used in this affix analysis: {}", issue.message
                        );
                    }
                }
                ImportWarningCode::AllomorphReduplicationInvalid => {
                    warning.message = format!(
                        "Allomorph '{name}' has an invalid reduplication pattern and was skipped."
                    );
                }
                ImportWarningCode::AllomorphProcessBuildFailed => {
                    warning.message = format!(
                        "Affix allomorph '{name}' could not be imported; check its input and output mappings."
                    );
                }
                ImportWarningCode::AllomorphInflectionClassUnresolved => {
                    warning.message = format!(
                        "Allomorph '{name}' refers to an inflection class that is not defined."
                    );
                }
                ImportWarningCode::AllomorphFeatureBuildFailed => {
                    warning.message = format!(
                        "Allomorph '{name}' has morphosyntactic features that cannot be imported."
                    );
                }
                ImportWarningCode::AllomorphEnvironmentBuildFailed => {
                    warning.message = format!(
                        "Allomorph '{name}' could not be built in one of its phonological environments."
                    );
                }
                ImportWarningCode::CircumfixEnvironmentCombinationSkipped => {
                    warning.message = format!(
                        "Circumfix half '{name}' has an environment combination that could not be loaded."
                    );
                }
                ImportWarningCode::CompoundRuleBuildFailed => {
                    warning.message = format!(
                        "Compound rule '{name}' could not be built; check its constituent categories."
                    );
                }
                ImportWarningCode::RuleBuildFailed => {
                    warning.message = format!(
                        "Phonological rule '{name}' could not be loaded; check its structural description and change."
                    );
                }
                ImportWarningCode::TemplateBuildFailed => {
                    warning.message = format!(
                        "Affix template '{name}' could not be loaded; check its slots and inflectional affixes."
                    );
                }
                ImportWarningCode::TemplateNoSlots => {
                    warning.message = format!(
                        "Affix template '{name}' cannot be loaded: {}",
                        issue.message
                    );
                }
                ImportWarningCode::TemplateSlotNoRules => {
                    warning.message = template_slot_no_rules_message(snapshot, source, &name);
                }
                ImportWarningCode::NullAffixMprUnresolved => {
                    warning.message = format!(
                        "Entry inflection type '{name}' refers to a morphophonological restriction that is not defined."
                    );
                }
                ImportWarningCode::NullAffixSynFsFailed => {
                    warning.message = format!(
                        "Entry inflection type '{name}' has inflection features that could not be loaded."
                    );
                }
                ImportWarningCode::NullAffixSegmentFailed => {
                    warning.message = format!(
                        "Entry inflection type '{name}' cannot be used to build its null-affix form: {}", issue.message
                    );
                }
                ImportWarningCode::AllomorphUnsegmentable => {
                    warning.message = format!(
                        "Allomorph '{name}' could not be segmented with this project's phonemes: {}", issue.message
                    );
                }
                ImportWarningCode::CircumfixMissingHalf => {
                    if source.kind != pg_snapshot::FwClass::LexEntry {
                        warning.message = format!(
                            "Circumfix half '{name}' is missing its matching prefix or suffix form."
                        );
                    }
                }
                issue_codes::ENVIRONMENT_UNRESOLVED
                    if source.kind == pg_snapshot::FwClass::MoForm =>
                {
                    warning.message = format!(
                        "Allomorph '{name}' refers to a phonological environment that is not defined."
                    );
                }
                ImportWarningCode::SubstrateUnsegmentableForm => {
                    warning.message = format!(
                        "Allomorph '{name}' contains a character that is not defined as a phoneme or boundary marker."
                    );
                }
                ImportWarningCode::SubstratePositionUnmapped => {
                    warning.message = format!(
                        "Allomorph '{name}' contains a character sequence that does not match a project phoneme or boundary marker."
                    );
                }
                ImportWarningCode::MigrationInferredSegmentWithFeatureRule => {
                    warning.message = format!(
                        "Character '{name}' is used in an allomorph but is not a project phoneme. Add it in {} before assigning its phonological feature values.",
                        pg_snapshot::fieldworks_paths::GRAMMAR_PHONEMES
                    );
                }
                _ => {}
            }
        }
    }
    warning
}

fn template_slot_no_rules_message(
    snapshot: &Snapshot,
    source: &pg_snapshot::SourceRef,
    slot_name: &str,
) -> String {
    fn collect_names<'a>(
        parts: &'a [pg_snapshot::morphology::PartOfSpeech],
        slot_id: &str,
        names: &mut Vec<&'a str>,
    ) {
        for pos in parts {
            for template in &pos.affix_templates {
                if !template.disabled
                    && template
                        .prefix_slots
                        .iter()
                        .chain(&template.suffix_slots)
                        .any(|slot_guid| slot_guid == slot_id)
                {
                    names.push(&template.name);
                }
            }
            collect_names(&pos.children, slot_id, names);
        }
    }
    let mut template_names = Vec::new();
    collect_names(
        &snapshot.morphology.parts_of_speech,
        &source.id,
        &mut template_names,
    );
    template_names.sort_unstable();
    template_names.dedup();

    let templates = match template_names.as_slice() {
        [] => "an affix template".to_owned(),
        [one] => format!("affix template '{one}'"),
        [first, second] => format!("affix templates '{first}' and '{second}'"),
        many => format!(
            "affix templates {} and '{last}'",
            many[..many.len() - 1]
                .iter()
                .map(|name| format!("'{name}'"))
                .collect::<Vec<_>>()
                .join(", "),
            last = many[many.len() - 1]
        ),
    };
    format!(
        "Incomplete affix slot '{slot_name}' in {templates}: it has no loaded inflectional affixes, so parsing skips it."
    )
}

pub(super) fn source_for_key(
    snapshot: &Snapshot,
    key: &pg_snapshot::InventoryKey,
) -> Option<pg_snapshot::SourceRef> {
    use pg_snapshot::{InventoryIdentity, InventoryKind};

    let guid = match &key.identity {
        InventoryIdentity::Object { guid } => guid,
        InventoryIdentity::Attachment { owner_guid, .. }
        | InventoryIdentity::Expansion { owner_guid, .. } => {
            return Some(source_for_owner_guid(snapshot, owner_guid));
        }
        InventoryIdentity::Synthetic { .. }
        | InventoryIdentity::Setting { .. }
        | InventoryIdentity::SourceOccurrence { .. } => return None,
    };
    let kind = match key.kind {
        InventoryKind::Entry | InventoryKind::EntryReference => pg_snapshot::FwClass::LexEntry,
        InventoryKind::Sense => pg_snapshot::FwClass::LexSense,
        InventoryKind::Msa => snapshot
            .lexicon
            .entries
            .iter()
            .flat_map(|entry| &entry.msas)
            .find(|msa| msa.guid() == guid)
            .map(pg_snapshot::lexicon::Msa::fw_class)?,
        InventoryKind::Allomorph | InventoryKind::AffixProcess => pg_snapshot::FwClass::MoForm,
        InventoryKind::Environment => pg_snapshot::FwClass::PhEnvironment,
        InventoryKind::Phoneme => pg_snapshot::FwClass::PhPhoneme,
        InventoryKind::BoundaryMarker => pg_snapshot::FwClass::PhBdryMarker,
        InventoryKind::NaturalClass => pg_snapshot::FwClass::PhNaturalClass,
        InventoryKind::FeatureConstraint => pg_snapshot::FwClass::Unknown,
        InventoryKind::FeatureDefinition => {
            let systems = [
                &snapshot.feature_systems.phonological,
                &snapshot.feature_systems.morphosyntactic,
            ];
            systems.iter().find_map(|system| {
                if system
                    .closed_features
                    .iter()
                    .any(|feature| feature.guid == *guid)
                {
                    Some(pg_snapshot::FwClass::FsClosedFeature)
                } else if system
                    .complex_features
                    .iter()
                    .any(|feature| feature.guid == *guid)
                {
                    Some(pg_snapshot::FwClass::FsComplexFeature)
                } else {
                    None
                }
            })?
        }
        InventoryKind::FeatureValue => snapshot
            .feature_systems
            .phonological
            .closed_features
            .iter()
            .chain(&snapshot.feature_systems.morphosyntactic.closed_features)
            .any(|feature| feature.values.iter().any(|value| value.guid == *guid))
            .then_some(pg_snapshot::FwClass::FsSymFeatVal)?,
        InventoryKind::Template => pg_snapshot::FwClass::MoInflAffixTemplate,
        InventoryKind::TemplateSlot => pg_snapshot::FwClass::MoInflAffixSlot,
        InventoryKind::StemName => pg_snapshot::FwClass::MoStemName,
        InventoryKind::InflectionClass => pg_snapshot::FwClass::MoInflClass,
        InventoryKind::CompoundRule => pg_snapshot::FwClass::MoCompoundRule,
        InventoryKind::AllomorphCoOccurrence | InventoryKind::MorphemeCoOccurrence => {
            pg_snapshot::FwClass::MoAdhocProhib
        }
        InventoryKind::PhonologicalRule => {
            snapshot
                .phonology
                .rules
                .iter()
                .find_map(|rule| match rule {
                    pg_snapshot::phonology::PhonologicalRule::Rewrite(rule)
                        if rule.guid == *guid =>
                    {
                        Some(pg_snapshot::FwClass::PhRegularRule)
                    }
                    pg_snapshot::phonology::PhonologicalRule::Metathesis(rule)
                        if rule.guid == *guid =>
                    {
                        Some(pg_snapshot::FwClass::PhMetathesisRule)
                    }
                    _ => None,
                })?
        }
        _ => return None,
    };
    Some(pg_snapshot::SourceRef {
        kind,
        id: guid.clone(),
    })
}

fn source_for_owner_guid(snapshot: &Snapshot, guid: &str) -> pg_snapshot::SourceRef {
    use pg_snapshot::{FwClass, SourceRef};

    let source = |kind| SourceRef {
        kind,
        id: guid.to_string(),
    };
    if snapshot
        .lexicon
        .entries
        .iter()
        .any(|entry| entry.guid == guid)
    {
        return source(FwClass::LexEntry);
    }
    if let Some(msa) = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| &entry.msas)
        .find(|msa| msa.guid() == guid)
    {
        return source(msa.fw_class());
    }
    if snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| &entry.allomorphs)
        .any(|allomorph| allomorph.guid == guid)
    {
        return source(FwClass::MoForm);
    }
    if template_exists(snapshot, guid) {
        return source(FwClass::MoInflAffixTemplate);
    }
    if snapshot
        .morphology
        .compound_rules
        .iter()
        .any(|rule| rule.guid() == guid)
    {
        return source(FwClass::MoCompoundRule);
    }
    if let Some(kind) = snapshot.phonology.rules.iter().find_map(|rule| match rule {
        pg_snapshot::phonology::PhonologicalRule::Rewrite(rule) if rule.guid == guid => {
            Some(FwClass::PhRegularRule)
        }
        pg_snapshot::phonology::PhonologicalRule::Metathesis(rule) if rule.guid == guid => {
            Some(FwClass::PhMetathesisRule)
        }
        _ => None,
    }) {
        return source(kind);
    }

    // Preserve the attachment owner GUID without guessing its class.
    source(FwClass::Unknown)
}

fn template_exists(snapshot: &Snapshot, guid: &str) -> bool {
    fn find(pos: &pg_snapshot::morphology::PartOfSpeech, guid: &str) -> bool {
        pos.affix_templates
            .iter()
            .any(|template| template.guid == guid)
            || pos.children.iter().any(|child| find(child, guid))
    }

    snapshot
        .morphology
        .parts_of_speech
        .iter()
        .any(|pos| find(pos, guid))
}

fn name_for_source(snapshot: &Snapshot, source: &pg_snapshot::SourceRef) -> Option<String> {
    match source.kind {
        pg_snapshot::FwClass::MoForm => snapshot
            .lexicon
            .entries
            .iter()
            .flat_map(|entry| &entry.allomorphs)
            .find(|allomorph| allomorph.guid == source.id)
            .and_then(|allomorph| {
                super::best_ws(
                    &allomorph.forms,
                    snapshot
                        .project
                        .vernacular_writing_systems
                        .first()
                        .map(String::as_str),
                )
                .map(str::to_string)
            }),
        pg_snapshot::FwClass::LexEntry => snapshot
            .lexicon
            .entries
            .iter()
            .find(|entry| entry.guid == source.id)
            .and_then(|entry| {
                super::entry_headword(
                    entry,
                    snapshot
                        .project
                        .vernacular_writing_systems
                        .first()
                        .map(String::as_str),
                )
                .map(str::to_string)
            }),
        pg_snapshot::FwClass::PhEnvironment => snapshot
            .phonology
            .environments
            .iter()
            .find(|environment| environment.guid == source.id)
            .map(|environment| {
                if environment.name.is_empty() {
                    environment.representation.clone()
                } else {
                    environment.name.clone()
                }
            }),
        pg_snapshot::FwClass::PhRegularRule => {
            snapshot.phonology.rules.iter().find_map(|rule| match rule {
                pg_snapshot::phonology::PhonologicalRule::Rewrite(rule)
                    if rule.guid == source.id =>
                {
                    Some(rule.name.clone())
                }
                _ => None,
            })
        }
        pg_snapshot::FwClass::PhMetathesisRule => {
            snapshot.phonology.rules.iter().find_map(|rule| match rule {
                pg_snapshot::phonology::PhonologicalRule::Metathesis(rule)
                    if rule.guid == source.id =>
                {
                    Some(rule.name.clone())
                }
                _ => None,
            })
        }
        pg_snapshot::FwClass::PhPhoneme => snapshot
            .phonology
            .phonemes
            .iter()
            .find(|phoneme| phoneme.guid == source.id)
            .map(|phoneme| {
                if phoneme.name.is_empty() {
                    super::best_ws(
                        &phoneme.representations,
                        snapshot
                            .project
                            .vernacular_writing_systems
                            .first()
                            .map(String::as_str),
                    )
                    .unwrap_or_else(|| {
                        pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                            pg_snapshot::FwClass::PhPhoneme,
                        )
                    })
                    .to_string()
                } else {
                    phoneme.name.clone()
                }
            }),
        pg_snapshot::FwClass::PhBdryMarker => snapshot
            .phonology
            .boundary_markers
            .iter()
            .find(|marker| marker.guid == source.id)
            .map(|marker| {
                if marker.name.is_empty() {
                    super::best_ws(
                        &marker.representations,
                        snapshot
                            .project
                            .vernacular_writing_systems
                            .first()
                            .map(String::as_str),
                    )
                    .unwrap_or_else(|| {
                        pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                            pg_snapshot::FwClass::PhBdryMarker,
                        )
                    })
                    .to_string()
                } else {
                    marker.name.clone()
                }
            }),
        pg_snapshot::FwClass::PhNaturalClass => snapshot.phonology.natural_classes.iter().find_map(
            |natural_class| match natural_class {
                pg_snapshot::phonology::NaturalClass::Segments {
                    guid,
                    name,
                    display_name,
                    ..
                }
                | pg_snapshot::phonology::NaturalClass::Features {
                    guid,
                    name,
                    display_name,
                    ..
                } if guid == &source.id => {
                    // FieldWorks' Name first; the abbreviation is what environments cite.
                    Some(
                        display_name
                            .clone()
                            .or_else(|| Some(name.clone()).filter(|name| !name.is_empty()))
                            .unwrap_or_else(|| {
                                pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                                    pg_snapshot::FwClass::PhNaturalClass,
                                )
                                .to_string()
                            }),
                    )
                }
                _ => None,
            },
        ),
        pg_snapshot::FwClass::MoStemMsa
        | pg_snapshot::FwClass::MoInflAffMsa
        | pg_snapshot::FwClass::MoDerivAffMsa
        | pg_snapshot::FwClass::MoUnclassifiedAffixMsa => {
            snapshot.lexicon.entries.iter().find_map(|entry| {
                entry
                    .msas
                    .iter()
                    .find(|msa| msa.guid() == source.id && msa.fw_class() == source.kind)
                    .and_then(|_| {
                        super::entry_headword(
                            entry,
                            snapshot
                                .project
                                .vernacular_writing_systems
                                .first()
                                .map(String::as_str),
                        )
                        .map(str::to_string)
                    })
            })
        }
        pg_snapshot::FwClass::MoInflAffixTemplate => template_name(snapshot, &source.id, true),
        pg_snapshot::FwClass::MoInflAffixSlot => template_name(snapshot, &source.id, false),
        pg_snapshot::FwClass::MoStemName => snapshot
            .morphology
            .parts_of_speech
            .iter()
            .find_map(|pos| stem_name(pos, &source.id)),
        pg_snapshot::FwClass::LexEntryInflType => snapshot
            .morphology
            .lex_entry_infl_types
            .iter()
            .find(|infl_type| infl_type.guid == source.id)
            .map(|infl_type| infl_type.name.clone()),
        pg_snapshot::FwClass::FsComplexFeature => snapshot
            .feature_systems
            .phonological
            .complex_features
            .iter()
            .find(|feature| feature.guid == source.id)
            .map(|feature| feature.name.clone()),
        pg_snapshot::FwClass::FsClosedFeature => snapshot
            .feature_systems
            .phonological
            .closed_features
            .iter()
            .chain(&snapshot.feature_systems.morphosyntactic.closed_features)
            .find(|feature| feature.guid == source.id)
            .map(|feature| feature.name.clone()),
        pg_snapshot::FwClass::FsSymFeatVal => snapshot
            .feature_systems
            .phonological
            .closed_features
            .iter()
            .chain(&snapshot.feature_systems.morphosyntactic.closed_features)
            .flat_map(|feature| &feature.values)
            .find(|value| value.guid == source.id)
            .map(|value| value.name.clone()),
        pg_snapshot::FwClass::MoInflClass => snapshot
            .morphology
            .parts_of_speech
            .iter()
            .find_map(|pos| inflection_class(pos, &source.id)),
        pg_snapshot::FwClass::MoAdhocProhib => adhoc_prohibition_name(snapshot, &source.id),
        pg_snapshot::FwClass::MoCompoundRule => snapshot
            .morphology
            .compound_rules
            .iter()
            .find(|rule| rule.guid() == source.id)
            .map(|rule| match rule {
                pg_snapshot::morphology::CompoundRule::Endocentric { name, .. }
                | pg_snapshot::morphology::CompoundRule::Exocentric { name, .. } => name.clone(),
            }),
        _ => None,
    }
}

fn other_phoneme_name_for_collision(
    snapshot: &Snapshot,
    source: &pg_snapshot::SourceRef,
) -> Option<String> {
    let current_index = snapshot
        .phonology
        .phonemes
        .iter()
        .position(|phoneme| phoneme.guid == source.id)?;
    let current = &snapshot.phonology.phonemes[current_index];
    let preferred_ws = snapshot
        .project
        .vernacular_writing_systems
        .first()
        .map(String::as_str);
    let current_representations = super::default_ws_forms(&current.representations, preferred_ws);
    snapshot.phonology.phonemes[..current_index]
        .iter()
        .find(|previous| {
            let previous_representations =
                super::default_ws_forms(&previous.representations, preferred_ws);
            previous_representations.iter().any(|representation| {
                current_representations
                    .iter()
                    .any(|current| crate::nfd::nfd(current) == crate::nfd::nfd(representation))
            })
        })
        .map(|previous| {
            if previous.name.trim().is_empty() {
                super::best_ws(&previous.representations, preferred_ws)
                    .unwrap_or_else(|| {
                        pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                            pg_snapshot::FwClass::PhPhoneme,
                        )
                    })
                    .to_string()
            } else {
                previous.name.clone()
            }
        })
}

fn stem_name(pos: &pg_snapshot::morphology::PartOfSpeech, guid: &str) -> Option<String> {
    pos.stem_names
        .iter()
        .find(|stem_name| stem_name.guid == guid)
        .map(|stem_name| stem_name.name.clone())
        .or_else(|| pos.children.iter().find_map(|child| stem_name(child, guid)))
}

fn inflection_class(pos: &pg_snapshot::morphology::PartOfSpeech, guid: &str) -> Option<String> {
    pos.inflection_classes
        .iter()
        .find(|class| class.guid == guid)
        .map(|class| class.name.clone())
        .or_else(|| {
            pos.children
                .iter()
                .find_map(|child| inflection_class(child, guid))
        })
}

fn adhoc_prohibition_name(snapshot: &Snapshot, guid: &str) -> Option<String> {
    let primary =
        snapshot.morphology.adhoc_prohibitions.iter().find_map(
            |prohibition| match prohibition {
                pg_snapshot::morphology::AdhocProhibition::Allomorph {
                    guid: prohibition_guid,
                    primary,
                    ..
                }
                | pg_snapshot::morphology::AdhocProhibition::Morpheme {
                    guid: prohibition_guid,
                    primary,
                    ..
                } if prohibition_guid == guid => Some(primary.as_str()),
                _ => None,
            },
        )?;
    snapshot.lexicon.entries.iter().find_map(|entry| {
        let refers_to_primary = entry
            .allomorphs
            .iter()
            .any(|allomorph| allomorph.guid == primary)
            || entry.msas.iter().any(|msa| msa.guid() == primary);
        refers_to_primary.then(|| {
            super::entry_headword(
                entry,
                snapshot
                    .project
                    .vernacular_writing_systems
                    .first()
                    .map(String::as_str),
            )
            .map(str::to_string)
        })?
    })
}

fn template_name(snapshot: &Snapshot, guid: &str, want_template: bool) -> Option<String> {
    fn find(
        pos: &pg_snapshot::morphology::PartOfSpeech,
        guid: &str,
        want_template: bool,
    ) -> Option<String> {
        for template in &pos.affix_templates {
            if want_template && template.guid == guid {
                return Some(if template.name.trim().is_empty() {
                    pg_snapshot::warning_metadata::fieldworks_missing_name_fallback(
                        pg_snapshot::FwClass::MoInflAffixTemplate,
                    )
                    .to_string()
                } else {
                    template.name.clone()
                });
            }
            if !want_template {
                for slot_guid in template.prefix_slots.iter().chain(&template.suffix_slots) {
                    if slot_guid == guid {
                        return pos
                            .affix_slots
                            .iter()
                            .find(|slot| slot.guid == guid)
                            .map(|slot| slot.name.clone());
                    }
                }
            }
        }
        pos.children
            .iter()
            .find_map(|child| find(child, guid, want_template))
    }
    snapshot
        .morphology
        .parts_of_speech
        .iter()
        .find_map(|pos| find(pos, guid, want_template))
}

fn same_fact(left: &Warning, right: &Warning) -> bool {
    left.same_fact_as(right)
}

/// Gives each subject FieldWorks cannot open by its class alone the tool and GUID that does.
pub(super) fn add_open_targets(snapshot: &Snapshot, warnings: &mut [Warning]) {
    use crate::grammar_health_presentation::tool;
    use pg_snapshot::FwClass;
    let phoneme_set = snapshot.phonology.phoneme_set.as_deref();
    for subject in warnings
        .iter_mut()
        .flat_map(|warning| warning.subjects.iter_mut())
    {
        if subject.status != pg_snapshot::FwSubjectStatus::Object || subject.opens_in.is_some() {
            continue;
        }
        let target = match subject.class {
            FwClass::PhBdryMarker => phoneme_set.map(|set| (tool::PHONEMES, set)),
            FwClass::PhPhoneme if subject.guid.is_none() => {
                phoneme_set.map(|set| (tool::PHONEMES, set))
            }
            FwClass::FsClosedFeature | FwClass::FsComplexFeature | FwClass::FsSymFeatVal => {
                subject.guid.as_deref().and_then(|guid| {
                    feature_tool(snapshot, guid).map(|feature_tool| (feature_tool, guid))
                })
            }
            _ => None,
        };
        if let Some((tool, guid)) = target {
            let guid = guid.to_string();
            *subject = subject.clone().opens_in(tool, guid);
        }
    }
}

/// Phonological and inflection features are edited in different FieldWorks tools.
fn feature_tool(snapshot: &Snapshot, guid: &str) -> Option<&'static str> {
    use crate::grammar_health_presentation::tool;
    let owns = |system: &pg_snapshot::feature::FeatureSystem| {
        system.closed_features.iter().any(|feature| {
            feature.guid == guid || feature.values.iter().any(|value| value.guid == guid)
        }) || system
            .complex_features
            .iter()
            .any(|feature| feature.guid == guid)
    };
    let systems = &snapshot.feature_systems;
    if owns(&systems.phonological) {
        Some(tool::PHONOLOGICAL_FEATURES)
    } else if owns(&systems.morphosyntactic) {
        Some(tool::INFLECTION_FEATURES)
    } else {
        None
    }
}
