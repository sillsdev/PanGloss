//! Affix templates.

use std::collections::HashMap;
use std::fmt::Write as _;

use pg_snapshot::*;

use super::affix_rules::RuleOut;
use super::text::*;
use super::Exporter;

impl<'a> Exporter<'a> {
    /// Which irregular-inflection types fill each slot of an enabled template.
    pub(super) fn fill_slot_infl_types(&mut self) {
        fn walk<'a>(items: &'a [PartOfSpeech], slots: &mut Vec<&'a str>) {
            for pos in items {
                for t in pos.affix_templates.iter().filter(|t| !t.disabled) {
                    slots.extend(
                        t.prefix_slots
                            .iter()
                            .chain(&t.suffix_slots)
                            .map(String::as_str),
                    );
                }
                walk(&pos.children, slots);
            }
        }
        let mut slots = Vec::new();
        walk(&self.s.morphology.parts_of_speech, &mut slots);
        for slot in slots {
            let types: Vec<&LexEntryInflType> = self
                .s
                .morphology
                .lex_entry_infl_types
                .iter()
                .filter(|t| t.slots.iter().any(|s| s == slot))
                .collect();
            if !types.is_empty() {
                self.slot_infl_types.insert(slot, types);
            }
        }
    }

    /// The MPR ids an ordinary affix in `slots` excludes, so it does not apply to an irregular form.
    pub(super) fn excluded_infl_types(&mut self, slots: &[String], what: &str) -> String {
        let guids: Vec<String> = slots
            .iter()
            .filter_map(|s| self.slot_infl_types.get(s.as_str()))
            .flatten()
            .map(|t| t.guid.clone())
            .collect();
        let mut ids: Vec<String> = Vec::new();
        for id in self.mpr_list(&guids, what).split_whitespace() {
            if !ids.iter().any(|seen| seen == id) {
                ids.push(id.to_string());
            }
        }
        ids.join(" ")
    }

    /// The rule that fills a required slot for an irregular form by inserting only the null boundary.
    fn null_affix_rule(&mut self, t: &LexEntryInflType, is_prefix: bool) -> (String, String) {
        let what = format!("irregular inflection type {:?}", t.name);
        let n = self.next_seq();
        let id = self.unique_id(format!("mr_null_{n}"));
        let required = self.mpr_list(std::slice::from_ref(&t.guid), &what);
        let head = self.msa_features(&t.inflection_features, "OutputHeadFeatures", &what);
        let copy = format!("<CopyFromInput index=\"stem_{n}\" />");
        let insert = |text: &str| {
            format!("<InsertSegments><PhoneticShape>{text}</PhoneticShape></InsertSegments>")
        };
        let output = if is_prefix {
            insert("^0+") + &copy
        } else {
            copy + &insert("+^0")
        };
        let xml = format!(
            "<MorphologicalRule id=\"{id}\"><Name>Null</Name><MorphologicalSubrules><MorphologicalSubrule id=\"sub_{n}\"><MorphologicalInput requiredMPRFeatures=\"{required}\"><PhoneticSequence id=\"stem_{n}\">{}</PhoneticSequence></MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules>{head}</MorphologicalRule>\n",
            Self::any_plus()
        );
        (id, xml)
    }

    /// The templates, and the null rules their required slots add.
    pub(super) fn templates(&mut self, rules: &[RuleOut]) -> (String, String) {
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
        let mut null_rules = String::new();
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
                let mut rs: Vec<String> = rs.iter().map(|r| r.to_string()).collect();
                if !optional {
                    let is_prefix = tmpl.prefix_slots.iter().any(|s| s == slot);
                    for t in self.slot_infl_types.get(slot).cloned().unwrap_or_default() {
                        let (id, xml) = self.null_affix_rule(t, is_prefix);
                        rs.push(id);
                        null_rules.push_str(&xml);
                    }
                }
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
            (String::new(), null_rules)
        } else {
            (
                format!("<AffixTemplates>\n{out}</AffixTemplates>\n"),
                null_rules,
            )
        }
    }
}
