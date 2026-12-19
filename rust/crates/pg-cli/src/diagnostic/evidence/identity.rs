//! Grammar object identity, slot bindings, and staged evidence buffer encoding.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SlotSource {
    pub(super) slot_guid: String,
    pub(super) compiled_order: usize,
    pub(super) ordinal: usize,
}

#[derive(Default)]
pub(crate) struct SlotBindings(HashMap<String, HashMap<usize, SlotSource>>);

impl SlotBindings {
    pub(crate) fn from_decisions(decisions: &[pg_snapshot::LoadDecision]) -> Self {
        let mut bindings = Self::default();
        for decision in decisions {
            use pg_snapshot::{InventoryIdentity, InventoryKind};
            if decision.subject.kind != InventoryKind::TemplateSlot || decision.loaded != Some(true)
            {
                continue;
            }
            let InventoryIdentity::Attachment {
                owner_guid,
                target_guid,
                ..
            } = &decision.subject.identity
            else {
                continue;
            };
            let Some(source) = decision
                .effective_value_json
                .as_deref()
                .and_then(|json| serde_json::from_str::<SlotSource>(json).ok())
                .filter(|source| source.slot_guid == *target_guid && is_guid(&source.slot_guid))
            else {
                continue;
            };
            bindings
                .0
                .entry(owner_guid.clone())
                .or_default()
                .insert(source.compiled_order, source);
        }
        bindings
    }
}

pub(crate) struct Identity<'a> {
    pub(in crate::diagnostic) grammar: &'a Grammar,
    pub(in crate::diagnostic) metadata: &'a pg_service::rich_trace::TraceMetadata,
    pub(in crate::diagnostic) hash: &'a str,
    pub(in crate::diagnostic) semantics: &'a str,
    pub(super) slots: &'a SlotBindings,
    pub(super) scope: String,
    pub(in crate::diagnostic) senses: HashMap<(&'a str, &'a str), Vec<&'a str>>,
}

impl<'a> Identity<'a> {
    pub(in crate::diagnostic) fn new(
        grammar: &'a Grammar,
        metadata: &'a pg_service::rich_trace::TraceMetadata,
        slots: &'a SlotBindings,
    ) -> Result<Self, String> {
        let hash = metadata
            .grammar_hash
            .as_deref()
            .ok_or_else(|| error("compile", "missing grammar identity"))?;
        let semantics = metadata
            .grammar_hash_semantics
            .as_deref()
            .ok_or_else(|| error("compile", "missing grammar hash semantics"))?;
        Ok(Self {
            grammar,
            metadata,
            hash,
            semantics,
            slots,
            scope: format!("{}:{semantics}:{hash}", pg_service::BUILD_REVISION),
            senses: metadata.diagnostic_senses(grammar),
        })
    }

    pub(in crate::diagnostic) fn source_kind(&self) -> &'static str {
        match self.metadata.source_kind.as_str() {
            "snapshot" => "snapshot",
            "fwdata" => "project",
            "xml" => "xml",
            other => unreachable!("unsupported diagnostic grammar source {other}"),
        }
    }

    pub(in crate::diagnostic) fn entry_has_msa(&self, entry: &str, msa: &str) -> bool {
        self.grammar.morphemes.iter().any(|info| {
            info.owner
                .as_ref()
                .is_some_and(|owner| owner.entry_guid == entry)
                && info.source_msa_guid.as_deref() == Some(msa)
        })
    }

    pub(in crate::diagnostic) fn is_root_binding(&self, entry: &str, msa: &str) -> bool {
        self.grammar.entries.iter().any(|def| {
            let info = &self.grammar.morphemes[def.morpheme.0 as usize];
            info.owner
                .as_ref()
                .is_some_and(|owner| owner.entry_guid == entry)
                && info.source_msa_guid.as_deref() == Some(msa)
        })
    }

    pub(in crate::diagnostic) fn entry_has_sense(&self, entry: &str, sense: &str) -> bool {
        self.senses
            .iter()
            .any(|(&(owner, _), senses)| owner == entry && senses.contains(&sense))
    }

    pub(in crate::diagnostic) fn has_form_parts(
        &self,
        entry: &str,
        msa: &str,
        forms: &[String],
    ) -> bool {
        self.grammar
            .allomorph_sources
            .iter()
            .enumerate()
            .any(|(index, source)| {
                source
                    .form_guids
                    .iter()
                    .map(Option::as_deref)
                    .eq(forms.iter().map(|f| Some(f.as_str())))
                    && target::source_owner(self.grammar, index).is_some_and(|m| {
                        let info = &self.grammar.morphemes[m as usize];
                        info.owner
                            .as_ref()
                            .is_some_and(|owner| owner.entry_guid == entry)
                            && info.source_msa_guid.as_deref() == Some(msa)
                    })
            })
    }

    pub(in crate::diagnostic) fn has_inflection_type(&self, guid: &str) -> bool {
        self.grammar
            .morphemes
            .iter()
            .any(|info| info.source_infl_type_guid.as_deref() == Some(guid))
    }

    pub(super) fn key(&self, kind: &str, address: impl std::fmt::Display) -> String {
        format!("{}:{kind}:{address}", self.scope)
    }
}

/// A staged record group commits only when its full encoded size, including new mappings, fits.
pub(super) struct Evidence {
    pub(super) bytes: Vec<u8>,
    pub(super) mappings: BTreeSet<(String, String)>,
    pub(super) limit: usize,
}

pub(in crate::diagnostic) struct Group<'a> {
    pub(super) bytes: &'a mut Vec<u8>,
    pub(super) previous: &'a BTreeSet<(String, String)>,
    pub(super) mappings: BTreeSet<(String, String)>,
    pub(super) limit: usize,
    pub(in crate::diagnostic) row: usize,
    pub(super) overflow: bool,
}

impl Write for Group<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            self.overflow = true;
            return Err(io::Error::other("diagnostic byte limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Group<'_> {
    pub(super) fn fits(&self, bytes: usize) -> bool {
        !self.overflow && bytes <= self.limit - self.bytes.len()
    }

    pub(in crate::diagnostic) fn line(&mut self, value: Value) {
        if !self.overflow && serde_json::to_writer(&mut *self, &value).is_ok() {
            let _ = self.write_all(b"\n");
        }
    }

    pub(super) fn mapping(
        &mut self,
        kind: &str,
        key: &str,
        quality: &str,
        binding: &str,
        sources: Vec<Value>,
        address: Option<Value>,
    ) -> Value {
        let identity = (kind.to_owned(), key.to_owned());
        if !self.previous.contains(&identity) && self.mappings.insert(identity) {
            let mut object = json!({"kind": kind, "key": key, "quality": quality,
                "bindingStatus": binding, "sources": sources});
            if let Some(address) = address {
                object["address"] = address;
            }
            self.line(json!({"type": "mapping", "row": self.row, "object": object}));
        }
        json!({"kind": kind, "key": key})
    }

    pub(super) fn authored(&mut self, kind: &str, guid: &str) -> Value {
        self.mapping(
            kind,
            guid,
            "authored",
            "exact",
            vec![source(kind, guid, "authored", 0)],
            None,
        )
    }

    pub(super) fn structural(
        &mut self,
        id: &Identity<'_>,
        kind: &str,
        address: impl std::fmt::Display,
    ) -> Value {
        self.mapping(
            kind,
            &id.key(kind, address),
            "synthetic",
            "structural",
            Vec::new(),
            None,
        )
    }

    pub(super) fn compiled_object(
        &mut self,
        id: &Identity<'_>,
        kind: &str,
        address: impl std::fmt::Display,
        authored_id: Option<&str>,
    ) -> Value {
        if let Some(guid) = authored_id.filter(|guid| id.source_kind() != "xml" && is_guid(guid)) {
            return self.authored(kind, guid);
        }
        self.mapping(
            kind,
            &id.key(kind, address),
            if id.source_kind() == "xml" {
                "xml"
            } else {
                "unavailable"
            },
            "unavailable",
            Vec::new(),
            None,
        )
    }

    pub(super) fn stem_name(&mut self, id: &Identity<'_>, stem: StemNameId) -> Value {
        let def = &id.grammar.stem_names[stem.0 as usize];
        self.compiled_object(id, "stem_name", stem.0, Some(&def.xml_id))
    }

    pub(super) fn rule(&mut self, id: &Identity<'_>, rule: MRuleId) -> Value {
        let msa = id.grammar.mrules[rule.0 as usize]
            .morpheme()
            .and_then(|m| {
                id.grammar.morphemes[m.0 as usize]
                    .source_msa_guid
                    .as_deref()
            })
            .filter(|guid| is_guid(guid));
        let sources = msa
            .map(|guid| source("msa", guid, "msa", 0))
            .into_iter()
            .collect();
        self.mapping(
            "rule",
            &id.key("rule", rule.0),
            if msa.is_some() {
                "compiled"
            } else if id.source_kind() == "xml" {
                "xml"
            } else {
                "unavailable"
            },
            if msa.is_some() {
                "exact"
            } else {
                "unavailable"
            },
            sources,
            None,
        )
    }

    pub(super) fn phon_rule(
        &mut self,
        id: &Identity<'_>,
        rule: pg_grammar::model::PRuleId,
    ) -> Value {
        use pg_grammar::model::PhonRuleDef;
        let source = match &id.grammar.prules[rule.0 as usize] {
            PhonRuleDef::Rewrite(def) => &def.xml_id,
            PhonRuleDef::Metathesis(def) => &def.xml_id,
        };
        let address = id.key("rule", format_args!("phonology:{}", rule.0));
        if id.source_kind() != "xml" && is_guid(source) {
            self.authored("rule", source)
        } else {
            self.mapping(
                "rule",
                &address,
                if id.source_kind() == "xml" {
                    "xml"
                } else {
                    "unavailable"
                },
                "unavailable",
                Vec::new(),
                None,
            )
        }
    }

    pub(super) fn subrule(
        &mut self,
        id: &Identity<'_>,
        domain: &str,
        rule: u32,
        index: usize,
        rule_ref: &Value,
    ) -> Value {
        self.mapping(
            "subrule",
            &id.key("subrule", format_args!("{domain}:{rule}:{index}")),
            if id.source_kind() == "xml" {
                "xml"
            } else {
                "unavailable"
            },
            "unavailable",
            Vec::new(),
            Some(json!({"ruleKey": rule_ref["key"], "compiledSubruleIndex": index})),
        )
    }

    pub(super) fn environment(
        &mut self,
        id: &Identity<'_>,
        allomorph: AllomorphId,
        index: usize,
    ) -> Value {
        use pg_grammar::model::AllomorphOwner;
        let grammar = id.grammar;
        let environment = match grammar.allomorph_owners.get(allomorph.0 as usize) {
            Some(&AllomorphOwner::Root(entry, allo)) => grammar.entries[entry.0 as usize]
                .allomorphs[allo as usize]
                .environments
                .get(index),
            Some(&AllomorphOwner::Affix(rule, allo)) => grammar.mrules[rule.0 as usize]
                .affix_allomorphs()
                .and_then(|allomorphs| allomorphs[allo as usize].environments.get(index)),
            None => None,
        };
        let source = environment
            .and_then(|env| env.source.as_ref())
            .and_then(|source| source.id.as_deref());
        if let Some(guid) = source.filter(|s| id.source_kind() != "xml" && is_guid(s)) {
            return self.authored("environment", guid);
        }
        self.mapping(
            "environment",
            &id.key("environment", format_args!("{}:{index}", allomorph.0)),
            if id.source_kind() == "xml" {
                "xml"
            } else {
                "unavailable"
            },
            "unavailable",
            Vec::new(),
            None,
        )
    }

    pub(super) fn mpr_feature(&mut self, id: &Identity<'_>, feature: MprId) -> Value {
        let def = id.grammar.mpr_features.get(feature.0 as usize);
        let object = self.compiled_object(
            id,
            "feature",
            format_args!("mpr:{}", feature.0),
            def.map(|f| f.xml_id.as_str()),
        );
        json!({"domain": "mpr", "path": [object], "values": []})
    }

    pub(super) fn mpr_set(
        &mut self,
        id: &Identity<'_>,
        features: &MprSet,
        mut project: impl FnMut(usize, Value) -> Value,
    ) -> Vec<Value> {
        let mut values = Vec::new();
        for (index, feature) in features.iter().enumerate() {
            if !self.fits(40usize.saturating_mul(index + 1)) {
                self.overflow = true;
                break;
            }
            let value = self.mpr_feature(id, feature);
            values.push(project(index, value));
        }
        values
    }

    pub(super) fn entry(&mut self, id: &Identity<'_>, entry: LexEntryId) -> Value {
        let entry_def = &id.grammar.entries[entry.0 as usize];
        self.compiled_object(id, "entry", entry.0, entry_def.source_guid.as_deref())
    }

    pub(super) fn template(&mut self, id: &Identity<'_>, template: TemplateId) -> Value {
        let def = &id.grammar.templates[template.0 as usize];
        self.compiled_object(id, "template", template.0, def.source_guid.as_deref())
    }

    pub(super) fn slot(
        &mut self,
        id: &Identity<'_>,
        template: TemplateId,
        index: usize,
        template_ref: &Value,
    ) -> Value {
        let guid = id.grammar.templates[template.0 as usize]
            .source_guid
            .as_deref();
        let slot = guid
            .and_then(|guid| id.slots.0.get(guid))
            .and_then(|slots| slots.get(&index));
        let (quality, binding, sources) = slot.map_or_else(
            || {
                (
                    if id.source_kind() == "xml" {
                        "xml"
                    } else {
                        "unavailable"
                    },
                    "unavailable",
                    Vec::new(),
                )
            },
            |slot| {
                (
                    "compiled",
                    "exact",
                    vec![source("slot", &slot.slot_guid, "slot", slot.ordinal)],
                )
            },
        );
        self.mapping(
            "slot",
            &id.key("slot", format_args!("{}:{index}", template.0)),
            quality,
            binding,
            sources,
            Some(json!({"templateKey": template_ref["key"], "compiledSlotIndex": index})),
        )
    }

    pub(super) fn allomorph(&mut self, id: &Identity<'_>, allomorph: AllomorphId) -> Value {
        let grammar = id.grammar;
        let Some(owner) = grammar.allomorph_owners.get(allomorph.0 as usize) else {
            return self.mapping(
                "allomorph",
                &id.key("allomorph", allomorph.0),
                "unavailable",
                "unavailable",
                Vec::new(),
                None,
            );
        };
        let sources: Vec<_> = grammar
            .allomorph_sources
            .get(allomorph.0 as usize)
            .into_iter()
            .flat_map(|source| source.form_guids.iter().enumerate())
            .filter_map(|(ordinal, guid)| {
                guid.as_deref()
                    .filter(|guid| is_guid(guid))
                    .map(|guid| source("form", guid, "form_part", ordinal))
            })
            .collect();
        let subject_sources = sources.len();
        let morpheme = match *owner {
            pg_grammar::model::AllomorphOwner::Root(entry, _) => {
                Some(grammar.entries[entry.0 as usize].morpheme)
            }
            pg_grammar::model::AllomorphOwner::Affix(rule, _) => {
                grammar.mrules[rule.0 as usize].morpheme()
            }
        };
        let mut sources = sources;
        if let Some(info) = morpheme.and_then(|morphp| grammar.morphemes.get(morphp.0 as usize)) {
            if let Some(owner) = info.owner.as_ref().filter(|o| is_guid(&o.entry_guid)) {
                sources.push(source("entry", &owner.entry_guid, "owning_entry", 0));
            }
            if let Some(guid) = info.source_msa_guid.as_deref().filter(|guid| is_guid(guid)) {
                sources.push(source("msa", guid, "msa", 0));
            }
            if let Some(guid) = info
                .source_infl_type_guid
                .as_deref()
                .filter(|guid| is_guid(guid))
            {
                sources.push(source("inflection_type", guid, "inflection_type", 0));
            }
        }
        let (quality, binding) = match subject_sources {
            0 if id.source_kind() == "xml" => ("xml", "unavailable"),
            0 => ("unavailable", "unavailable"),
            1 => ("compiled", "exact"),
            _ => ("compiled", "multiple"),
        };
        self.mapping(
            "allomorph",
            &id.key("allomorph", allomorph.0),
            quality,
            binding,
            sources,
            None,
        )
    }
}

pub(super) fn source(kind: &str, guid: &str, relation: &str, ordinal: usize) -> Value {
    json!({"kind": kind, "guid": guid, "relation": relation, "ordinal": ordinal})
}

impl Evidence {
    pub(super) fn stage(
        &self,
        row: usize,
        build: impl FnOnce(&mut Group<'_>),
    ) -> Option<StagedEvidence> {
        let mut bytes = Vec::new();
        let mut group = Group {
            bytes: &mut bytes,
            previous: &self.mappings,
            mappings: BTreeSet::new(),
            limit: self.limit - self.bytes.len(),
            row,
            overflow: false,
        };
        build(&mut group);
        let mappings = (!group.overflow).then_some(group.mappings)?;
        Some(StagedEvidence { bytes, mappings })
    }

    pub(super) fn commit(&mut self, mut staged: StagedEvidence) {
        self.bytes.append(&mut staged.bytes);
        self.mappings.append(&mut staged.mappings);
    }

    pub(super) fn group(&mut self, row: usize, build: impl FnOnce(&mut Group<'_>)) -> bool {
        let Some(staged) = self.stage(row, build) else {
            return false;
        };
        self.commit(staged);
        true
    }
}
