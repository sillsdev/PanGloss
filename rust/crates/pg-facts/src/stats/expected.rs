use std::collections::{BTreeMap, BTreeSet};

use pg_grammar::model::{Grammar, MorphRuleDef};
use pg_grammar::stats_identity::{
    self, IdentityQuality as GrammarIdentityQuality, ObjectIdentity,
    ObjectKind as GrammarObjectKind, OverlayPhase, StatsIdentityCatalog,
};
use pg_snapshot::morphology::MorphType;
use pg_snapshot::Snapshot;

use crate::FactsError;

type SourceBridge = (String, String, String);
pub(super) type AllomorphSourceBridge = (Option<String>, String, bool);

#[derive(Clone)]
pub(super) struct ExpectedObject {
    pub(super) key: String,
    pub(super) kind: pg_stats::ObjectKind,
    pub(super) labels: BTreeSet<String>,
    pub(super) quality: &'static str,
    pub(super) morpheme: Option<(String, String)>,
    pub(super) sources: Vec<SourceBridge>,
}

#[derive(Clone)]
pub(super) struct ExpectedLocator {
    pub(super) key: String,
    pub(super) label: String,
    pub(super) quality: &'static str,
}

pub(super) struct ExpectedDimensions {
    pub(super) morphemes: BTreeMap<String, ExpectedLocator>,
    pub(super) strata: BTreeMap<String, ExpectedLocator>,
    pub(super) allomorphs: BTreeMap<String, ExpectedLocator>,
    pub(super) allomorph_sources: BTreeMap<String, Vec<AllomorphSourceBridge>>,
}

pub(super) fn expected_dimensions(
    grammar: &Grammar,
    snapshot: &Snapshot,
    identities: &StatsIdentityCatalog,
) -> Result<ExpectedDimensions, FactsError> {
    let mut morphemes = BTreeMap::new();
    for index in 0..grammar.morphemes.len() {
        let id = pg_grammar::model::MorphemeId(index as u32);
        let identity = stats_identity::morpheme_identity(grammar, id);
        morphemes.insert(
            identity.key,
            ExpectedLocator {
                label: identity.label,
                quality: quality(identity.quality),
                key: String::new(),
            },
        );
    }
    let guessed =
        stats_identity::morpheme_identity(grammar, pg_grammar::model::MorphemeId::GUESSED);
    morphemes.insert(
        guessed.key,
        ExpectedLocator {
            key: String::new(),
            label: guessed.label,
            quality: quality(guessed.quality),
        },
    );
    for (key, expected) in &mut morphemes {
        expected.key = key.clone();
    }
    let mut strata = BTreeMap::new();
    for index in 0..grammar.strata.len() {
        let identity =
            stats_identity::stratum_identity(grammar, pg_grammar::model::StratumId(index as u8));
        strata.insert(
            identity.key.clone(),
            ExpectedLocator {
                key: identity.key,
                label: identity.label,
                quality: quality(identity.quality),
            },
        );
    }
    let mut allomorphs = BTreeMap::new();
    let mut allomorph_sources = BTreeMap::new();
    let source_form_types: BTreeMap<_, _> = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| {
            entry
                .allomorphs
                .iter()
                .map(|allomorph| (allomorph.guid.as_str(), allomorph.morph_type))
        })
        .collect();
    for index in 0..grammar.allomorph_owners.len() {
        let id = pg_grammar::model::AllomorphId(index as u32);
        let identity = identities.allomorph(id);
        let source = grammar.allomorph_sources.get(index).ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!(
                "compiled allomorph handle {} has no parallel source record",
                id.0
            ))
        })?;
        let mut sources = Vec::new();
        if source.omitted {
            if !source.form_guids.is_empty() {
                return Err(FactsError::StatsRunUnavailable(format!(
                    "omitted allomorph {} also names source forms",
                    id.0
                )));
            }
            sources.push((None, "null_affix".into(), true));
        } else {
            for guid in &source.form_guids {
                let role = match guid.as_deref() {
                    None => "unresolved_source_form".to_string(),
                    Some(guid) => {
                        let morph_type = source_form_types.get(guid).ok_or_else(|| {
                            FactsError::StatsRunUnavailable(format!(
                                "compiled allomorph source {guid:?} is absent from the exact Snapshot"
                            ))
                        })?;
                        morph_type_role(*morph_type).to_string()
                    }
                };
                sources.push((guid.clone(), role, false));
            }
        }
        allomorphs.insert(
            identity.key.clone(),
            ExpectedLocator {
                key: identity.key.clone(),
                label: identity.label,
                quality: quality(identity.quality),
            },
        );
        allomorph_sources.insert(identity.key, sources);
    }
    for (index, rule) in grammar.mrules.iter().enumerate() {
        if let MorphRuleDef::Compounding(compound) = rule {
            for subrule in 0..compound.subrules.len() {
                let identity =
                    identities.compound_subrule(pg_grammar::model::MRuleId(index as u32), subrule);
                allomorphs.insert(
                    identity.key.clone(),
                    ExpectedLocator {
                        key: identity.key.clone(),
                        label: identity.label,
                        quality: quality(identity.quality),
                    },
                );
                allomorph_sources.insert(identity.key, Vec::new());
            }
        }
    }
    let guessed_allomorph = identities.allomorph(pg_grammar::model::AllomorphId::GUESSED);
    allomorphs.insert(
        guessed_allomorph.key.clone(),
        ExpectedLocator {
            key: guessed_allomorph.key.clone(),
            label: guessed_allomorph.label,
            quality: quality(guessed_allomorph.quality),
        },
    );
    allomorph_sources.insert(guessed_allomorph.key, Vec::new());
    Ok(ExpectedDimensions {
        morphemes,
        strata,
        allomorphs,
        allomorph_sources,
    })
}

fn morph_type_role(morph_type: MorphType) -> &'static str {
    match morph_type {
        MorphType::Stem => "stem",
        MorphType::BoundStem => "bound_stem",
        MorphType::Root => "root",
        MorphType::BoundRoot => "bound_root",
        MorphType::Prefix => "prefix",
        MorphType::Suffix => "suffix",
        MorphType::Infix => "infix",
        MorphType::Circumfix => "circumfix",
        MorphType::Proclitic => "proclitic",
        MorphType::Enclitic => "enclitic",
        MorphType::Clitic => "clitic",
        MorphType::Particle => "particle",
        MorphType::Phrase => "phrase",
        MorphType::DiscontigPhrase => "discontig_phrase",
        MorphType::PrefixingInterfix => "prefixing_interfix",
        MorphType::InfixingInterfix => "infixing_interfix",
        MorphType::SuffixingInterfix => "suffixing_interfix",
        MorphType::Simulfix => "simulfix",
        MorphType::Suprafix => "suprafix",
    }
}

pub(super) fn expected_objects(
    snapshot: &Snapshot,
    grammar: &Grammar,
    catalog: &StatsIdentityCatalog,
) -> Result<BTreeMap<(String, String), ExpectedObject>, FactsError> {
    let mut entries_by_allomorph = BTreeMap::new();
    let mut entry_guids = BTreeSet::new();
    let mut msa_guids = BTreeSet::new();
    for entry in &snapshot.lexicon.entries {
        entry_guids.insert(entry.guid.clone());
        for allomorph in &entry.allomorphs {
            entries_by_allomorph.insert(allomorph.guid.clone(), entry.guid.clone());
        }
        for msa in &entry.msas {
            msa_guids.insert(msa.guid().to_string());
        }
    }
    let compound_guids: BTreeSet<_> = snapshot
        .morphology
        .compound_rules
        .iter()
        .map(|rule| rule.guid().to_string())
        .collect();
    let phon_guids: BTreeSet<_> = snapshot
        .phonology
        .rules
        .iter()
        .map(|rule| match rule {
            pg_snapshot::phonology::PhonologicalRule::Rewrite(rule) => rule.guid.clone(),
            pg_snapshot::phonology::PhonologicalRule::Metathesis(rule) => rule.guid.clone(),
        })
        .collect();
    let allomorph_morph_types: BTreeMap<_, _> = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|entry| {
            entry
                .allomorphs
                .iter()
                .map(|allomorph| (allomorph.guid.clone(), allomorph.morph_type))
        })
        .collect();
    let source_context = SourceContext {
        snapshot,
        grammar,
        msa_guids: &msa_guids,
        entries_by_allomorph: &entries_by_allomorph,
        allomorph_morph_types: &allomorph_morph_types,
    };
    let mut identities = BTreeMap::new();
    let mut add = |identity: ObjectIdentity,
                   morpheme: Option<(String, String)>,
                   sources: Vec<SourceBridge>| {
        let kind = grammar_kind(identity.kind);
        let value = ExpectedObject {
            key: identity.key.clone(),
            kind,
            labels: BTreeSet::from([identity.label]),
            quality: quality(identity.quality),
            morpheme,
            sources,
        };
        merge_expected_object(&mut identities, value)
    };
    for (index, entry) in grammar.entries.iter().enumerate() {
        let id = pg_grammar::model::LexEntryId(index as u32);
        let identity = catalog.lex_entry(id).clone();
        let mut sources = Vec::new();
        if let Some(guid) = entry.source_guid.as_deref() {
            if !entry_guids.contains(guid) {
                return Err(FactsError::StatsRunUnavailable(format!(
                    "compiled entry source {guid:?} is absent from the exact Snapshot"
                )));
            }
            sources.push(("entry".into(), guid.into(), "owner_entry".into()));
        }
        let morpheme_identity = stats_identity::morpheme_identity(grammar, entry.morpheme);
        add(
            identity,
            Some((morpheme_identity.key, morpheme_identity.label)),
            sources,
        )?;
    }
    for (index, rule) in grammar.mrules.iter().enumerate() {
        let id = pg_grammar::model::MRuleId(index as u32);
        let identity = catalog.morph_rule(id).clone();
        let mut sources = Vec::new();
        match rule {
            MorphRuleDef::Compounding(compound) => {
                if let Some(guid) = compound.source_guid.as_deref() {
                    if !compound_guids.contains(guid) {
                        return Err(FactsError::StatsRunUnavailable(format!(
                            "compiled compound source {guid:?} is absent from the exact Snapshot"
                        )));
                    }
                    sources.push(("compoundRule".into(), guid.into(), "compound_rule".into()));
                }
            }
            MorphRuleDef::AffixProcess(def) => append_morpheme_sources(
                &source_context,
                def.morpheme,
                &def.allomorphs,
                &mut sources,
            )?,
            MorphRuleDef::Realizational(def) => append_morpheme_sources(
                &source_context,
                def.morpheme,
                &def.allomorphs,
                &mut sources,
            )?,
        }
        add(identity, None, sources)?;
    }
    for (index, rule) in grammar.prules.iter().enumerate() {
        let id = pg_grammar::model::PRuleId(index as u32);
        let identity = catalog.phon_rule(id).clone();
        let guid = match rule {
            pg_grammar::model::PhonRuleDef::Rewrite(rule) => rule.xml_id.clone(),
            pg_grammar::model::PhonRuleDef::Metathesis(rule) => rule.xml_id.clone(),
        };
        let sources = if phon_guids.contains(&guid) {
            vec![("phonologicalRule".into(), guid, "phonological_rule".into())]
        } else {
            Vec::new()
        };
        add(identity, None, sources)?;
    }
    for index in 0..grammar.strata.len() {
        let identity =
            stats_identity::root_index_identity(grammar, pg_grammar::model::StratumId(index as u8));
        add(identity, None, Vec::new())?;
    }
    add(stats_identity::guesser_identity(grammar), None, Vec::new())?;
    for phase in OverlayPhase::ALL {
        add(
            stats_identity::overlay_identity(grammar, phase),
            None,
            Vec::new(),
        )?;
    }
    Ok(identities)
}

fn merge_expected_object(
    identities: &mut BTreeMap<(String, String), ExpectedObject>,
    mut incoming: ExpectedObject,
) -> Result<(), FactsError> {
    let map_key = (incoming.kind.as_str().to_string(), incoming.key.clone());
    let Some(existing) = identities.get_mut(&map_key) else {
        incoming.sources.sort();
        incoming.sources.dedup();
        identities.insert(map_key, incoming);
        return Ok(());
    };

    if existing.quality != incoming.quality || existing.morpheme != incoming.morpheme {
        return Err(FactsError::StatsRunUnavailable(format!(
            "compiled objects share stats identity {:?} but disagree on identity quality or morpheme owner",
            incoming.key
        )));
    }
    existing.labels.append(&mut incoming.labels);
    existing.sources.append(&mut incoming.sources);
    existing.sources.sort();
    existing.sources.dedup();
    Ok(())
}

struct SourceContext<'a> {
    snapshot: &'a Snapshot,
    grammar: &'a Grammar,
    msa_guids: &'a BTreeSet<String>,
    entries_by_allomorph: &'a BTreeMap<String, String>,
    allomorph_morph_types: &'a BTreeMap<String, MorphType>,
}

fn append_morpheme_sources(
    context: &SourceContext<'_>,
    morpheme_id: pg_grammar::model::MorphemeId,
    rule_allomorphs: &[pg_grammar::model::AffixAllomorphDef],
    sources: &mut Vec<SourceBridge>,
) -> Result<(), FactsError> {
    let morpheme = &context.grammar.morphemes[morpheme_id.0 as usize];
    if let Some(guid) = morpheme.source_msa_guid.as_deref() {
        if !context.msa_guids.contains(guid) {
            return Err(FactsError::StatsRunUnavailable(format!(
                "compiled MSA source {guid:?} is absent from the exact Snapshot"
            )));
        }
        sources.push(("msa".into(), guid.into(), "morpheme_msa".into()));
        for entry in &context.snapshot.lexicon.entries {
            if entry.msas.iter().any(|msa| msa.guid() == guid) {
                sources.push(("entry".into(), entry.guid.clone(), "msa_owner_entry".into()));
            }
        }
    }
    for rule_allomorph in rule_allomorphs {
        if let Some(source) = context
            .grammar
            .allomorph_sources
            .get(rule_allomorph.id.0 as usize)
        {
            for guid in source.form_guids.iter().flatten() {
                if !context.allomorph_morph_types.contains_key(guid) {
                    return Err(FactsError::StatsRunUnavailable(format!(
                        "compiled allomorph source {guid:?} is absent from the exact Snapshot"
                    )));
                }
                if let Some(entry_guid) = context.entries_by_allomorph.get(guid) {
                    sources.push((
                        "entry".into(),
                        entry_guid.clone(),
                        "source_form_owner_entry".into(),
                    ));
                }
            }
        }
    }
    sources.sort();
    sources.dedup();
    Ok(())
}

fn grammar_kind(kind: GrammarObjectKind) -> pg_stats::ObjectKind {
    match kind {
        GrammarObjectKind::MorphRule => pg_stats::ObjectKind::MorphRule,
        GrammarObjectKind::PhonRule => pg_stats::ObjectKind::PhonRule,
        GrammarObjectKind::LexEntry => pg_stats::ObjectKind::LexEntry,
        GrammarObjectKind::RootIndex => pg_stats::ObjectKind::RootIndex,
        GrammarObjectKind::Guesser => pg_stats::ObjectKind::Guesser,
        GrammarObjectKind::Overlay => pg_stats::ObjectKind::Overlay,
        GrammarObjectKind::Parser => pg_stats::ObjectKind::Parser,
    }
}

fn quality(quality: GrammarIdentityQuality) -> &'static str {
    match quality {
        GrammarIdentityQuality::Authored => "authored",
        GrammarIdentityQuality::Structural => "structural",
        GrammarIdentityQuality::Synthetic => "synthetic",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_compiled_rule_identities_merge_labels_and_authoritative_sources() {
        let mut identities = BTreeMap::new();
        let key = ("morph_rule".to_string(), "msa-guid".to_string());
        merge_expected_object(
            &mut identities,
            ExpectedObject {
                key: key.1.clone(),
                kind: pg_stats::ObjectKind::MorphRule,
                labels: BTreeSet::from(["z-form".to_string()]),
                quality: "authored",
                morpheme: None,
                sources: vec![("msa".into(), "msa-guid".into(), "morpheme_msa".into())],
            },
        )
        .unwrap();
        merge_expected_object(
            &mut identities,
            ExpectedObject {
                key: key.1.clone(),
                kind: pg_stats::ObjectKind::MorphRule,
                labels: BTreeSet::from(["a-form".to_string()]),
                quality: "authored",
                morpheme: None,
                sources: vec![
                    ("msa".into(), "msa-guid".into(), "morpheme_msa".into()),
                    (
                        "entry".into(),
                        "entry-guid".into(),
                        "source_form_owner_entry".into(),
                    ),
                ],
            },
        )
        .unwrap();

        let merged = &identities[&key];
        assert_eq!(
            merged.labels,
            BTreeSet::from(["a-form".into(), "z-form".into()])
        );
        assert_eq!(
            merged.sources,
            vec![
                (
                    "entry".into(),
                    "entry-guid".into(),
                    "source_form_owner_entry".into()
                ),
                ("msa".into(), "msa-guid".into(), "morpheme_msa".into()),
            ]
        );
    }
}
