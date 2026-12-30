//! Response entry builders for the read-only `constrain` serve op.

use std::collections::{BTreeMap, HashSet};

use pg_grammar::model::{
    CompoundingRuleDef, CompoundingSubruleDef, Grammar, MRuleId, MorphRuleDef, OutputAction,
    PartRef,
};
use pg_lexicon::CanonicalFeature;

use crate::envelope::ErrorBody;
use crate::ops::constrain::types::{
    CompoundNonHeadSide, ConstrainMorphemeEntry, ConstrainMorphemeKind, ConstrainSlotEntry,
};
use crate::ops::constrain::walker::{GrammarIndex, RulePlacement, SlotPlacement, SlotRef};
use crate::ops::templates::{
    affix_kind, class_name, clean_text, collect_forms, constraint, extract_inflection_features,
    slot_zone, SlotZone,
};

pub(super) fn build_slot_entries(grammar: &Grammar, slots: &[SlotRef]) -> Vec<ConstrainSlotEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &(t_idx, s_idx) in slots {
        if !seen.insert((t_idx, s_idx)) {
            continue;
        }
        let (Some(tmpl), Some(slot)) = (
            grammar.templates.get(t_idx),
            grammar
                .templates
                .get(t_idx)
                .and_then(|t| t.slots.get(s_idx)),
        ) else {
            continue;
        };
        out.push(ConstrainSlotEntry {
            guid: slot.source_guid.clone(),
            name: clean_text(slot.name.as_deref()),
            zone: slot_zone(slot.zone),
            optional: slot.optional,
            template_guid: tmpl.source_guid.clone(),
        });
    }
    out.sort_by(|a, b| {
        a.template_guid
            .cmp(&b.template_guid)
            .then_with(|| a.guid.cmp(&b.guid))
            .then_with(|| a.name.cmp(&b.name))
    });
    out
}

fn subrule_non_head_side(sr: &CompoundingSubruleDef) -> Option<CompoundNonHeadSide> {
    let mut first: Option<CompoundNonHeadSide> = None;
    let mut saw_second = false;
    let mut saw_head = false;
    let mut saw_non_head = false;
    for action in &sr.rhs {
        let part = match action {
            OutputAction::Copy(p) | OutputAction::Modify(p, _) => *p,
            OutputAction::InsertSegments { .. } | OutputAction::InsertContext(_) => continue,
        };
        match part {
            PartRef::Head(_) => {
                saw_head = true;
                match first {
                    None => first = Some(CompoundNonHeadSide::Right),
                    Some(CompoundNonHeadSide::Left) => saw_second = true,
                    Some(CompoundNonHeadSide::Right) if saw_second => return None,
                    Some(CompoundNonHeadSide::Right) => {}
                }
            }
            PartRef::NonHead(_) => {
                saw_non_head = true;
                match first {
                    None => first = Some(CompoundNonHeadSide::Left),
                    Some(CompoundNonHeadSide::Right) => saw_second = true,
                    Some(CompoundNonHeadSide::Left) if saw_second => return None,
                    Some(CompoundNonHeadSide::Left) => {}
                }
            }
            PartRef::Input(_) => return None,
        }
    }
    if saw_head && saw_non_head {
        first
    } else {
        None
    }
}

fn compound_non_head_side(def: &CompoundingRuleDef) -> Option<CompoundNonHeadSide> {
    let (first, rest) = def.subrules.split_first()?;
    let side = subrule_non_head_side(first)?;
    rest.iter()
        .all(|sr| subrule_non_head_side(sr) == Some(side))
        .then_some(side)
}

pub(super) fn build_morpheme_entries(
    idx: &GrammarIndex<'_>,
    items: &[RulePlacement],
    compact: bool,
) -> Result<Vec<ConstrainMorphemeEntry>, ErrorBody> {
    let g = idx.grammar;
    let mut by_rule: BTreeMap<u32, Option<SlotPlacement>> = BTreeMap::new();
    for (mrid, sp) in items {
        by_rule
            .entry(mrid.0)
            .and_modify(|existing| {
                if existing.is_none() && sp.is_some() {
                    *existing = sp.clone();
                }
            })
            .or_insert_with(|| sp.clone());
    }

    let mut out = Vec::new();
    for (raw_id, sp) in by_rule {
        let mrid = MRuleId(raw_id);
        let Some(def) = g.mrules.get(raw_id as usize) else {
            continue;
        };
        let rule_id = idx.cache.identities.morph_rule(mrid).key.clone();
        let stratum = idx.rule_stratum(mrid).map(|s| s as u32);
        let (slot_guid, slot_name, slot_z) = if let Some(p) = &sp {
            let slot = g
                .templates
                .get(p.template_idx)
                .and_then(|t| t.slots.get(p.slot_idx));
            (
                slot.and_then(|s| s.source_guid.clone()),
                slot.and_then(|s| clean_text(s.name.as_deref())),
                slot_zone(p.zone),
            )
        } else {
            (None, None, SlotZone::Unspecified)
        };

        match def {
            MorphRuleDef::Compounding(d) => {
                let out_pos = constraint(g, g.fs_interner.get(d.out_syn_fs))?
                    .pos
                    .into_iter()
                    .next();
                let non_head_pos = constraint(g, g.fs_interner.get(d.non_head_required_syn_fs))?
                    .pos
                    .into_iter()
                    .next();
                let non_head_side = compound_non_head_side(d);
                out.push(ConstrainMorphemeEntry {
                    kind: ConstrainMorphemeKind::Compound,
                    rule_id,
                    entry_guid: None,
                    sense_guid: None,
                    msa_guid: None,
                    msa_class: None,
                    zone: SlotZone::Unspecified,
                    slot_guid: None,
                    slot: clean_text(d.name.as_deref()),
                    side: None,
                    forms: (!compact).then(Vec::new),
                    gloss: if compact {
                        None
                    } else {
                        clean_text(d.name.as_deref())
                    },
                    features: (!compact).then(Vec::new),
                    stratum,
                    out_pos,
                    non_head_pos,
                    non_head_side,
                });
            }
            MorphRuleDef::AffixProcess(d) => {
                let Some(info) = g.morphemes.get(d.morpheme.0 as usize) else {
                    continue;
                };
                if idx.is_synthetic_null_affix(info) {
                    continue;
                }
                let side = affix_kind(g, &d.allomorphs).or_else(|| match slot_z {
                    SlotZone::Prefix => Some("prefix".to_string()),
                    SlotZone::Suffix => Some("suffix".to_string()),
                    SlotZone::Unspecified => Some("affix".to_string()),
                });
                let zone = match (slot_z, side.as_deref()) {
                    (SlotZone::Unspecified, Some("prefix")) => SlotZone::Prefix,
                    (SlotZone::Unspecified, Some("suffix")) => SlotZone::Suffix,
                    (z, _) => z,
                };
                let out_pos = constraint(g, g.fs_interner.get(d.out_syn_fs))?
                    .pos
                    .into_iter()
                    .next();
                let (forms, features, sense_guid, gloss) = if compact {
                    (None, None, None, None)
                } else {
                    let mut features: Vec<CanonicalFeature> = Vec::new();
                    for fs_id in [d.required_syn_fs, d.out_syn_fs] {
                        extract_inflection_features(g, g.fs_interner.get(fs_id), &mut features)?;
                    }
                    let (sense_guid, gloss) = idx.cache.first_sense_and_gloss(info);
                    (
                        Some(collect_forms(g, &d.allomorphs)),
                        Some(features),
                        sense_guid,
                        gloss,
                    )
                };
                out.push(ConstrainMorphemeEntry {
                    kind: ConstrainMorphemeKind::Affix,
                    rule_id,
                    entry_guid: info.owner.as_ref().map(|o| o.entry_guid.clone()),
                    sense_guid,
                    msa_guid: info.source_msa_guid.clone(),
                    msa_class: info.source_msa_class.and_then(class_name),
                    zone,
                    slot_guid,
                    slot: slot_name,
                    side,
                    forms,
                    gloss,
                    features,
                    stratum,
                    out_pos,
                    non_head_pos: None,
                    non_head_side: None,
                });
            }
            MorphRuleDef::Realizational(d) => {
                let Some(info) = g.morphemes.get(d.morpheme.0 as usize) else {
                    continue;
                };
                if idx.is_synthetic_null_affix(info) {
                    continue;
                }
                let side = affix_kind(g, &d.allomorphs).or_else(|| match slot_z {
                    SlotZone::Prefix => Some("prefix".to_string()),
                    SlotZone::Suffix => Some("suffix".to_string()),
                    SlotZone::Unspecified => Some("affix".to_string()),
                });
                let zone = match (slot_z, side.as_deref()) {
                    (SlotZone::Unspecified, Some("prefix")) => SlotZone::Prefix,
                    (SlotZone::Unspecified, Some("suffix")) => SlotZone::Suffix,
                    (z, _) => z,
                };
                let (forms, features, sense_guid, gloss) = if compact {
                    (None, None, None, None)
                } else {
                    let mut features: Vec<CanonicalFeature> = Vec::new();
                    for fs_id in [d.required_syn_fs, d.real_fs] {
                        extract_inflection_features(g, g.fs_interner.get(fs_id), &mut features)?;
                    }
                    let (sense_guid, gloss) = idx.cache.first_sense_and_gloss(info);
                    (
                        Some(collect_forms(g, &d.allomorphs)),
                        Some(features),
                        sense_guid,
                        gloss,
                    )
                };
                out.push(ConstrainMorphemeEntry {
                    kind: ConstrainMorphemeKind::Affix,
                    rule_id,
                    entry_guid: info.owner.as_ref().map(|o| o.entry_guid.clone()),
                    sense_guid,
                    msa_guid: info.source_msa_guid.clone(),
                    msa_class: info.source_msa_class.and_then(class_name),
                    zone,
                    slot_guid,
                    slot: slot_name,
                    side,
                    forms,
                    gloss,
                    features,
                    stratum,
                    out_pos: None,
                    non_head_pos: None,
                    non_head_side: None,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        a.stratum
            .cmp(&b.stratum)
            .then_with(|| a.rule_id.cmp(&b.rule_id))
    });
    Ok(out)
}
