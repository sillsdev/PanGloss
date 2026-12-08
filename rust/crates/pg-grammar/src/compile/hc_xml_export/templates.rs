//! Affix templates.

use std::collections::HashMap;
use std::fmt::Write as _;

use pg_snapshot::*;

use super::affix_rules::RuleOut;
use super::text::*;
use super::Exporter;

impl<'a> Exporter<'a> {
    pub(super) fn templates(&mut self, rules: &[RuleOut]) -> String {
        let mut slot_rules: HashMap<&str, Vec<&str>> = HashMap::new();
        for r in rules {
            for s in &r.slots {
                slot_rules
                    .entry(s.as_str())
                    .or_default()
                    .push(r.id.as_str());
            }
        }
        type Registry<'a> = HashMap<&'a str, (&'a str, bool)>;
        type Order<'a> = Vec<(&'a PartOfSpeech, &'a pg_snapshot::AffixTemplate)>;
        fn walk<'a>(items: &'a [PartOfSpeech], registry: &mut Registry<'a>, order: &mut Order<'a>) {
            for pos in items {
                for s in &pos.affix_slots {
                    registry.insert(s.guid.as_str(), (s.name.as_str(), s.optional));
                }
                for t in &pos.affix_templates {
                    order.push((pos, t));
                }
                walk(&pos.children, registry, order);
            }
        }
        let mut registry: Registry<'_> = HashMap::new();
        let mut order: Order<'_> = Vec::new();
        walk(
            &self.s.morphology.parts_of_speech,
            &mut registry,
            &mut order,
        );
        for r in rules {
            for slot in &r.slots {
                if !registry.contains_key(slot.as_str()) {
                    self.refuse(
                        "slot_unknown",
                        format!(
                            "rule {:?} names slot {slot:?} that no part of speech defines",
                            r.id
                        ),
                    );
                }
            }
        }
        let mut out = String::new();
        for (pos, tmpl) in order {
            if tmpl.disabled {
                continue;
            }
            let mut combined: Vec<&str> = tmpl.suffix_slots.iter().map(String::as_str).collect();
            combined.extend(tmpl.prefix_slots.iter().rev().map(String::as_str));
            let mut slots_xml = String::new();
            for slot in combined {
                let Some(&(name, optional)) = registry.get(slot) else {
                    self.refuse(
                        "slot_unknown",
                        format!(
                            "template {:?} names slot {slot:?} that no part of speech defines",
                            tmpl.name
                        ),
                    );
                    continue;
                };
                let Some(rs) = slot_rules.get(slot) else {
                    continue;
                };
                let _ = write!(
                    slots_xml,
                    "<Slot morphologicalRules=\"{}\" optional=\"{optional}\"><Name>{}</Name></Slot>",
                    rs.join(" "),
                    esc(name)
                );
            }
            if slots_xml.is_empty() {
                continue;
            }
            let pos_attr = self.pos_list(
                &[pos.guid.as_str()],
                true,
                &format!("template {:?}", tmpl.name),
            );
            let _ = writeln!(
                out,
                "<AffixTemplate id=\"{}\" requiredPartsOfSpeech=\"{pos_attr}\" final=\"{}\"><Name>{}</Name>{slots_xml}</AffixTemplate>",
                xml_id("tpl", &tmpl.guid),
                tmpl.is_final,
                esc(&tmpl.name)
            );
        }
        if out.is_empty() {
            String::new()
        } else {
            format!("<AffixTemplates>\n{out}</AffixTemplates>\n")
        }
    }
}
