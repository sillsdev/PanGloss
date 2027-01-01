//! Failures of the pinned derivation before it was a word to validate: whether a word is the pinned derivation, and the family block, empty template slot and stem clash that stop it.

use super::*;

impl Searcher<'_> {
    /// Whether `w` is, rule for rule, the derivation the candidate names: its root is the pinned root and the rules its analysis unapplied (the trail, which synthesis keeps) are exactly the pinned rules, each with its pinned allomorph. A word that fails any part of this is a different derivation and says nothing about the candidate.
    pub(super) fn is_pinned_derivation(&self, w: &Word, pins: &[Pin], root_index: usize) -> bool {
        let Some(root) = w.root_allomorph.filter(|&r| r != AllomorphId::GUESSED) else {
            return false;
        };
        let Some(root_pin) = pins.get(root_index) else {
            return false;
        };
        if self.morpheme_of_allomorph(root) != Some(root_pin.morpheme)
            || !root_pin.allows_allomorph(root)
        {
            return false;
        }
        let mut want: Vec<Pin> = pins
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != root_index)
            .map(|(_, p)| p.clone())
            .collect();
        let (rules, allomorphs) = (w.trail.rules(), w.trail.allomorphs());
        if rules.len() != want.len() || allomorphs.len() != rules.len() {
            return false;
        }
        for (rule, allomorph) in rules.into_iter().zip(allomorphs) {
            let Some(rule_id) = rule else {
                return false;
            };
            let Some(morpheme) = self.morpheme_of_rule(rule_id) else {
                return false;
            };
            let Some(at) = want.iter().position(|p| {
                p.morpheme == morpheme
                    && match allomorph {
                        Some(a) => p.allows_allomorph(a),
                        None => {
                            p.allomorphs.is_empty()
                                || matches!(
                                    self.g.mrules.get(rule_id.0 as usize),
                                    Some(MorphRuleDef::Realizational(def))
                                        if def.allomorphs.len() == 1
                                            && p.allows_allomorph(def.allomorphs[0].id)
                                )
                        }
                    }
            }) else {
                return false;
            };
            want.swap_remove(at);
        }
        true
    }

    /// A failure that stopped the pinned derivation before it was a word to validate: a required template slot the candidate leaves empty, a family member that replaces its output, or a stem the first affix cannot take. Each is named only when the node's own word is the pinned derivation and the grammar shows the object; the one furthest along wins.
    pub(super) fn classify_derivation_stage(
        &self,
        sink: &TreeTraceSink,
        pins: &[Pin],
        root_index: usize,
    ) -> Option<FirstFailure> {
        let mut nodes = Vec::new();
        if let Some(root) = sink.root() {
            collect_nodes(sink, root, &mut nodes);
        }
        let mut block = None;
        let mut slot = None;
        let mut clash = None;
        let mut synth_gate = None;
        for n in &nodes {
            if block.is_none() && n.type_ == TraceType::Blocked {
                block = self.family_block_failure(n, pins, root_index);
            } else if slot.is_none()
                && n.partial_parse_cause == Some(PartialParseCause::ApplicableTemplatesNotApplied)
            {
                slot = self.empty_slot_failure(n, pins, root_index);
            } else if clash.is_none()
                && n.failure_reason == Some(FailureReason::LexicalLookupFeatures)
            {
                clash = self.stem_clash_failure(n, &nodes, pins, root_index);
            } else if synth_gate.is_none() && n.type_ == TraceType::MorphologicalRuleSynthesis {
                synth_gate = self.synthesis_gate_failure(n, pins, root_index);
            }
        }
        block.or(slot).or(clash).or(synth_gate)
    }

    /// The family entry that replaced the pinned derivation's output.
    pub(super) fn family_block_failure(
        &self,
        n: &TraceNode,
        pins: &[Pin],
        root_index: usize,
    ) -> Option<FirstFailure> {
        let original = n.blocked_original.as_ref()?;
        let blocker = n.blocked_by_entry?;
        let TraceSource::MorphRule(rule) = n.source else {
            return None;
        };
        if !self.is_pinned_derivation(original, pins, root_index) {
            return None;
        }
        let root = original.root_allomorph?;
        let AllomorphOwner::Root(root_entry, _) = *self.g.allomorph_owners.get(root.0 as usize)?
        else {
            return None;
        };
        let family = self.g.entries.get(root_entry.0 as usize)?.family?;
        if blocker == root_entry
            || !self
                .g
                .families
                .get(family.0 as usize)?
                .entries
                .contains(&blocker)
        {
            return None;
        }
        let blocker_entry = self.g.entries.get(blocker.0 as usize)?;
        let rule_morpheme = self.morpheme_of_rule(rule)?;
        let root_morpheme = pins.get(root_index)?.morpheme;
        let position = pins.iter().position(|p| p.morpheme == rule_morpheme);
        let plain = format!(
            "{} applied to {} is blocked: {} is in the same family, and HermitCrab replaces the output with it",
            self.label(rule_morpheme),
            self.label_with(root_morpheme, Some(root)),
            self.label(blocker_entry.morpheme),
        );
        Some(FirstFailure {
            kind: FailureKind::OtherGate,
            plain,
            position,
            hc_reason: None,
            provenance: Provenance::Derived,
            object: Some(FailureObject {
                kind: ObjectType::Entry,
                id: Some(self.morpheme_name(blocker_entry.morpheme)?),
                guid: blocker_entry.source_guid.clone(),
                name: None,
            }),
            morphs: vec![
                self.morph_ref(root_morpheme, Some(root))?,
                self.morph_ref(
                    rule_morpheme,
                    pins.get(position?).and_then(Pin::single_allomorph),
                )?,
                self.morph_ref(blocker_entry.morpheme, None)?,
            ],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: Some("family_block".to_string()),
            slot: None,
        })
    }

    /// A required slot of the one template that applied, which no pinned rule can fill.
    pub(super) fn empty_slot_failure(
        &self,
        n: &TraceNode,
        pins: &[Pin],
        root_index: usize,
    ) -> Option<FirstFailure> {
        let input = n.input.as_ref()?;
        let template_id = n.applicable_template?;
        if !self.is_pinned_derivation(input, pins, root_index) {
            return None;
        }
        let template = self.g.templates.get(template_id.0 as usize)?;
        let pinned_rules: Vec<MRuleId> = pins
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != root_index)
            .filter_map(|(_, p)| match self.owners.get(p.morpheme.0 as usize)? {
                Some(MorphemeOwner::MRule(r)) => Some(*r),
                _ => None,
            })
            .collect();
        let index = template.slots.iter().position(|s| {
            !s.rules.is_empty() && !s.optional && !s.rules.iter().any(|r| pinned_rules.contains(r))
        })?;
        let slot = &template.slots[index];
        let slot_name = slot.name.as_deref().filter(|n| !n.is_empty());
        let template_name = template.name.as_deref().filter(|n| !n.is_empty());
        let plain = format!(
            "{} of {} must be filled, and no morph of the candidate belongs to it",
            slot_name.map_or_else(|| format!("slot {index}"), |n| format!("slot \"{n}\"")),
            template_name.map_or_else(
                || "the affix template".to_string(),
                |n| format!("template \"{n}\"")
            ),
        );
        Some(FirstFailure {
            kind: FailureKind::RequiredSlotEmpty,
            plain,
            position: None,
            hc_reason: Some("PartialParse".to_string()),
            provenance: Provenance::HcReported,
            object: Some(FailureObject {
                kind: ObjectType::Template,
                id: None,
                guid: template.source_guid.clone(),
                name: template_name.map(str::to_string),
            }),
            morphs: Vec::new(),
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: Some(FailureSlot {
                index: u32::try_from(index).ok()?,
                name: slot_name.map(str::to_string),
            }),
        })
    }

    /// A root entry whose features the one pinned affix's stem requirement refuses. Named only when that affix is the derivation's only unapplied rule and the lookup's input features are exactly its requirement, so the requirement is the whole of what the entry was tested against.
    pub(super) fn stem_clash_failure(
        &self,
        n: &TraceNode,
        nodes: &[TraceNode],
        pins: &[Pin],
        root_index: usize,
    ) -> Option<FirstFailure> {
        let w = n.output.as_ref()?;
        if !self.is_pinned_derivation(w, pins, root_index) {
            return None;
        }
        let rules = w.trail.rules();
        let [Some(rule)] = rules[..] else {
            return None;
        };
        let required_id = match self.g.mrules.get(rule.0 as usize)? {
            MorphRuleDef::AffixProcess(def) => def.required_syn_fs,
            MorphRuleDef::Realizational(def) => def.required_syn_fs,
            MorphRuleDef::Compounding(_) => return None,
        };
        let required = self.g.fs_interner.get(required_id);
        let root = w.root_allomorph?;
        let AllomorphOwner::Root(root_entry, _) = *self.g.allomorph_owners.get(root.0 as usize)?
        else {
            return None;
        };
        let entry_fs = self
            .g
            .fs_interner
            .get(self.g.entries.get(root_entry.0 as usize)?.syn_fs);
        // The failed word carries the entry's features, so the lookup's own input is found among the lookup nodes: same single rule, features exactly its requirement.
        let looked_up = nodes.iter().any(|l| {
            l.type_ == TraceType::LexicalLookup
                && l.input
                    .as_ref()
                    .is_some_and(|i| i.syn_fs == *required && i.trail.rules() == rules)
        });
        if !looked_up || pg_featstruct::is_unifiable(entry_fs, required) {
            return None;
        }
        let mut features = Vec::new();
        self.feature_clashes(required, entry_fs, "", &mut features);
        let first = features.first()?.clone();
        let rule_morpheme = self.morpheme_of_rule(rule)?;
        let root_morpheme = pins.get(root_index)?.morpheme;
        let position = pins.iter().position(|p| p.morpheme == rule_morpheme)?;
        let plain = format!(
            "{} needs a stem whose {} is {}, but {} has {}",
            self.label(rule_morpheme),
            first.path,
            first.required,
            self.label_with(root_morpheme, Some(root)),
            first.actual,
        );
        Some(FirstFailure {
            kind: FailureKind::FeatureClash,
            plain,
            position: Some(position),
            hc_reason: Some("RequiredSyntacticFeatureStruct".to_string()),
            provenance: Provenance::HcReported,
            object: Some(FailureObject {
                kind: ObjectType::Rule,
                id: Some(self.morpheme_name(rule_morpheme)?),
                guid: super::super::morpheme_guid(self.g, rule_morpheme).and_then(|g| g.msa_guid),
                name: None,
            }),
            morphs: vec![
                self.morph_ref(
                    rule_morpheme,
                    pins.get(position).and_then(Pin::single_allomorph),
                )?,
                self.morph_ref(root_morpheme, Some(root))?,
            ],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features,
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    /// The feature paths where `actual` cannot meet `required`, with each side's symbols by their grammar.xml ids.
    pub(super) fn feature_clashes(
        &self,
        required: &FeatureStruct,
        actual: &FeatureStruct,
        prefix: &str,
        out: &mut Vec<FeatureDiff>,
    ) {
        let system = &self.g.syn_features;
        for (feat, want) in required.entries() {
            let Some(def) = system.features.get(feat.0 as usize) else {
                continue;
            };
            let segment = self.syn_feature_name(*feat);
            let path = if prefix.is_empty() {
                segment
            } else {
                format!("{prefix}/{segment}")
            };
            let have = actual.get(*feat);
            let symbol_names = |bits: pg_featstruct::SymbolBits| {
                let SynFeatureKind::Symbolic { symbols, .. } = &def.kind else {
                    return None;
                };
                Some(
                    symbols
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| bits.get(*i as u32))
                        .map(|(_, (id, _))| id.as_str())
                        .collect::<Vec<_>>()
                        .join("|"),
                )
            };
            match (want, have) {
                (FeatureValue::Symbolic(w), Some(FeatureValue::Symbolic(h))) => {
                    if !w.overlaps(false, *h, false, 0) {
                        if let (Some(required), Some(actual)) = (symbol_names(*w), symbol_names(*h))
                        {
                            out.push(FeatureDiff {
                                path,
                                required,
                                actual,
                            });
                        }
                    }
                }
                (FeatureValue::Symbolic(w), None) => {
                    if let Some(required) = symbol_names(*w) {
                        out.push(FeatureDiff {
                            path,
                            required,
                            actual: "(unspecified)".to_string(),
                        });
                    }
                }
                (FeatureValue::Complex(w), Some(FeatureValue::Complex(h))) => {
                    self.feature_clashes(w, h, &path, out);
                }
                (FeatureValue::Complex(w), None) => {
                    self.feature_clashes(w, &FeatureStruct::EMPTY, &path, out);
                }
                _ => {}
            }
        }
    }
}
