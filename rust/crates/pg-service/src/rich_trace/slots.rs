//! Resolves which template slot an affix MSA actually filled in a reading or template trace node.

use std::collections::HashMap;

use pg_grammar::model::{Grammar, MRuleId, TemplateId};
use pg_rules::extras::FiredRule;
use pg_rules::trace::{
    TemplateSlotOutcome, TemplateSlotStatus, TraceHandle, TraceSource, TraceType, TreeTraceSink,
};

pub(super) type SlotMap<'a> = HashMap<&'a str, Option<&'a str>>;

fn record_slot_assignment<'a>(map: &mut SlotMap<'a>, msa_guid: &'a str, slot_guid: &'a str) {
    match map.get(msa_guid) {
        None => {
            map.insert(msa_guid, Some(slot_guid));
        }
        Some(Some(existing)) if *existing == slot_guid => {}
        Some(_) => {
            map.insert(msa_guid, None);
        }
    }
}

fn rule_slot_guids(
    grammar: &Grammar,
    tid: TemplateId,
    slot_index: usize,
    rid: MRuleId,
) -> Option<(&str, &str)> {
    let slot_guid = grammar
        .templates
        .get(tid.0 as usize)?
        .slots
        .get(slot_index)?
        .source_guid
        .as_deref()?;
    let mid = grammar.mrules.get(rid.0 as usize)?.morpheme()?;
    let msa_guid = grammar
        .morphemes
        .get(mid.0 as usize)?
        .source_msa_guid
        .as_deref()?;
    Some((msa_guid, slot_guid))
}

pub(super) fn slot_map_from_fired_rules<'a>(
    grammar: &'a Grammar,
    fired: &[FiredRule],
) -> SlotMap<'a> {
    let mut map = SlotMap::new();
    for rule in fired {
        if let FiredRule::Morphological {
            rule: rid,
            slot: Some((tid, slot_index)),
        } = *rule
        {
            if let Some((msa_guid, slot_guid)) =
                rule_slot_guids(grammar, tid, slot_index as usize, rid)
            {
                record_slot_assignment(&mut map, msa_guid, slot_guid);
            }
        }
    }
    map
}

pub(super) fn record_template_node_slots<'a>(
    grammar: &'a Grammar,
    tid: TemplateId,
    slots: &[TemplateSlotOutcome],
    map: &mut SlotMap<'a>,
) {
    for slot in slots {
        if slot.status == TemplateSlotStatus::Applied {
            if let Some(rid) = slot.selected_rule {
                if let Some((msa_guid, slot_guid)) =
                    rule_slot_guids(grammar, tid, slot.slot_index, rid)
                {
                    record_slot_assignment(map, msa_guid, slot_guid);
                }
            }
        }
    }
}

pub(super) fn collect_synthesis_slot_map<'a>(
    grammar: &'a Grammar,
    sink: &TreeTraceSink,
    handle: TraceHandle,
    map: &mut SlotMap<'a>,
) {
    let node = sink.node(handle);
    if node.type_ == TraceType::TemplateSynthesisOutput && node.output.is_some() {
        if let (TraceSource::Template(tid), Some(slots)) = (node.source, &node.template_slots) {
            record_template_node_slots(grammar, tid, slots, map);
        }
    }
    for child in &node.children {
        collect_synthesis_slot_map(grammar, sink, *child, map);
    }
}

pub(super) fn slot_lookup<'a>(map: &SlotMap<'a>, msa_id: Option<&str>) -> Option<&'a str> {
    msa_id.and_then(|id| map.get(id).copied().flatten())
}
