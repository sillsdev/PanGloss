//! Ad-hoc co-occurrence resolution: the allomorph and morpheme prohibitions authored in the project, resolved against the registries once every entry and rule is loaded.

use hashbrown::HashMap;

use pg_snapshot::{ImportWarningCode, InventoryKey, IssueClass, Snapshot};

use crate::model::*;

use super::acc::Acc;
use super::ctx::Ctx;
use super::inventory::LineageTarget;

/// Ad-hoc co-occurrence rules resolved against the now-complete `acc.allomorph_guid_index`/`acc.msa_guid_index` registries; a dangling reference is a warning, never a hard failure.
pub(super) fn resolve_co_occurrence(snapshot: &Snapshot, ctx: &Ctx, acc: &mut Acc) {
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
