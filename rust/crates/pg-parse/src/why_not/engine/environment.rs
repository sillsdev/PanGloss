//! Failures that name an authored environment or a co-occurrence rule: the environment that did not match and the exclusion or requirement between morphemes.

use super::naming::unique_guid;
use super::*;

impl Searcher<'_> {
    pub(super) fn environment_failure(
        &self,
        input: &str,
        word: &Word,
        context: Option<&FailureContext>,
        pins: &[Pin],
    ) -> Option<FirstFailure> {
        let Some(RejectionEvidence::Environments {
            object,
            constraint_owner,
            start,
            end,
            alternatives,
        }) = context?.evidence.as_ref()
        else {
            return None;
        };
        let (TraceObject::Allomorph(object), TraceObject::Allomorph(owner)) =
            (*object, *constraint_owner)
        else {
            return None;
        };
        let allomorph_id = self.g.allomorph_xml_key(owner)?.to_string();
        let morpheme = self.morpheme_of_allomorph(object)?;
        let table = &self.g.char_tables[self.g.strata[word.stratum.0 as usize].table.0 as usize];
        // The span is in interior indices; the shape's left anchor shifts them by one.
        let (start, end) = (*start as usize + 1, *end as usize + 1);
        let left = crate::surface::to_plain_string_range(table, &word.shape, false, 0..start);
        let right = crate::surface::to_plain_string_range(
            table,
            &word.shape,
            false,
            end + 1..word.shape.len(),
        );
        let failed: Vec<FailureEnvironment> = alternatives
            .iter()
            .map(|alt| {
                let index = u32::try_from(alt.index).ok();
                let source = self
                    .environment_source(owner, index)
                    .filter(|s| s.guid.is_some());
                FailureEnvironment {
                    allomorph_id: allomorph_id.clone(),
                    guid: source.and_then(|s| s.guid.clone()),
                    text: source.and_then(|s| s.text.clone()),
                    index,
                }
            })
            .collect();
        self.morpheme_name(morpheme)?;
        let subject = if self.is_snapshot_morpheme(morpheme) {
            self.snapshot_label(morpheme, Some(object))
        } else {
            format!("allomorph {allomorph_id} of {}", self.label(morpheme))
        };
        let synthesized =
            crate::surface::to_plain_string_range(table, &word.shape, false, 0..word.shape.len());
        let texts: Vec<&str> = failed.iter().filter_map(|e| e.text.as_deref()).collect();
        let env_note = match texts.as_slice() {
            [] => String::new(),
            [one] => format!(" (environment {one})"),
            many => format!(" (none of the environments {} is met)", many.join(", ")),
        };
        let plain = if synthesized == input {
            format!(
                "{subject} is not allowed where it surfaces, between \"{left}\" and \"{right}\"{env_note}"
            )
        } else {
            format!(
                "{subject} is not allowed in the synthesized form \"{synthesized}\" (the word asked about is \"{input}\"), between \"{left}\" and \"{right}\"{env_note}"
            )
        };
        Some(FirstFailure {
            kind: FailureKind::EnvironmentUnmet,
            plain,
            position: self.position_of_allomorph(object, pins, word),
            hc_reason: Some("Environments".to_string()),
            provenance: Provenance::HcReported,
            object: Some(FailureObject {
                kind: ObjectType::Allomorph,
                id: Some(allomorph_id.clone()),
                guid: self.form_guid(owner),
                name: None,
            }),
            morphs: vec![self.morph_ref(morpheme, Some(object))?],
            members: Vec::new(),
            context: Some(EnvContext::derived(left, right)),
            environment: Some(match failed.as_slice() {
                [only] => only.clone(),
                _ => FailureEnvironment {
                    allomorph_id,
                    guid: None,
                    text: None,
                    index: None,
                },
            }),
            environments: if failed.len() > 1 { failed } else { Vec::new() },
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    pub(super) fn co_occurrence_failure(
        &self,
        word: &Word,
        reason: FailureReason,
        context: Option<&FailureContext>,
        pins: &[Pin],
    ) -> Option<FirstFailure> {
        let Some(RejectionEvidence::CoOccurrence {
            object,
            others,
            actual,
            ..
        }) = context?.evidence.as_ref()
        else {
            return None;
        };
        let word_seq = self.morpher.allomorphs_in_morph_order(word);
        let partner = || others.iter().find(|o| actual.contains(o));
        let (primary, other, position, labels) = match *object {
            TraceObject::Allomorph(a) => {
                let TraceObject::Allomorph(b) = *partner()? else {
                    return None;
                };
                let (ma, mb) = (
                    self.morpheme_of_allomorph(a)?,
                    self.morpheme_of_allomorph(b)?,
                );
                (
                    self.morph_ref(ma, Some(a))?,
                    self.morph_ref(mb, Some(b))?,
                    self.position_of_allomorph(a, pins, word),
                    (self.label_with(ma, Some(a)), self.label_with(mb, Some(b))),
                )
            }
            TraceObject::Morpheme(m) => {
                let TraceObject::Morpheme(n) = *partner()? else {
                    return None;
                };
                let in_word = |x: MorphemeId| {
                    word_seq
                        .iter()
                        .find(|r| r.morpheme == x)
                        .map(|r| r.allomorph)
                };
                (
                    self.morph_ref(m, in_word(m))?,
                    self.morph_ref(n, in_word(n))?,
                    word_seq.iter().position(|r| r.morpheme == m),
                    (
                        self.label_with(m, in_word(m)),
                        self.label_with(n, in_word(n)),
                    ),
                )
            }
            TraceObject::MorphRule(_) => return None,
        };
        let plain = format!("{} forbids {}", labels.0, labels.1);
        let in_word = |x: MorphemeId| {
            word_seq
                .iter()
                .find(|r| r.morpheme == x)
                .map(|r| r.allomorph)
        };
        let member = |o: &TraceObject| match *o {
            TraceObject::Allomorph(a) => self.morph_ref(self.morpheme_of_allomorph(a)?, Some(a)),
            TraceObject::Morpheme(m) => self.morph_ref(m, in_word(m)),
            TraceObject::MorphRule(_) => None,
        };
        let members: Option<Vec<MorphRef>> = std::iter::once(object)
            .chain(others.iter())
            .map(member)
            .collect();
        Some(FirstFailure {
            kind: FailureKind::AdhocProhibition,
            plain,
            position: position.filter(|&p| p < pins.len()),
            hc_reason: Some(format!("{reason:?}")),
            provenance: Provenance::HcReported,
            // A co-occurrence rule has no id in grammar.xml, so the object is typed and its id absent; `morphs[0]` is the rule's owner.
            object: Some(FailureObject {
                kind: ObjectType::Rule,
                id: None,
                guid: self.prohibition_guid(*object, others, false),
                name: None,
            }),
            morphs: vec![primary, other],
            members: members?,
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    /// The FieldWorks guid of the co-occurrence rule (exclusion, or requirement when `require`) whose primary is `primary` and whose members are `others`; `None` on HC XML.
    pub(super) fn prohibition_guid(
        &self,
        primary: TraceObject,
        others: &[TraceObject],
        require: bool,
    ) -> Option<String> {
        match primary {
            TraceObject::Allomorph(a) => {
                let want: Vec<AllomorphId> = others
                    .iter()
                    .filter_map(|o| match o {
                        TraceObject::Allomorph(x) => Some(*x),
                        _ => None,
                    })
                    .collect();
                let rules = match *self.g.allomorph_owners.get(a.0 as usize)? {
                    AllomorphOwner::Root(le, i) => {
                        &self
                            .g
                            .entries
                            .get(le.0 as usize)?
                            .allomorphs
                            .get(i as usize)?
                            .co_occurrence
                    }
                    AllomorphOwner::Affix(rule, i) => {
                        &self
                            .g
                            .mrules
                            .get(rule.0 as usize)?
                            .affix_allomorphs()?
                            .get(i as usize)?
                            .co_occurrence
                    }
                };
                unique_guid(
                    rules
                        .iter()
                        .filter(|r| r.require == require && same_set(&r.others, &want))
                        .map(|r| r.source_guid.as_deref()),
                )
            }
            TraceObject::Morpheme(m) => {
                let want: Vec<MorphemeId> = others
                    .iter()
                    .filter_map(|o| match o {
                        TraceObject::Morpheme(x) => Some(*x),
                        _ => None,
                    })
                    .collect();
                unique_guid(
                    self.g
                        .morphemes
                        .get(m.0 as usize)?
                        .co_occurrence
                        .iter()
                        .filter(|r| r.require == require && same_set(&r.others, &want))
                        .map(|r| r.source_guid.as_deref()),
                )
            }
            TraceObject::MorphRule(_) => None,
        }
    }

    /// The failure of a `require` co-occurrence rule: the rule's owner is named, the partners the candidate does not provide are in `morphs` after it.
    pub(super) fn required_co_occurrence_failure(
        &self,
        word: &Word,
        reason: FailureReason,
        context: Option<&FailureContext>,
        pins: &[Pin],
    ) -> Option<FirstFailure> {
        let Some(RejectionEvidence::CoOccurrence {
            object,
            others,
            actual,
            adjacency,
            ..
        }) = context?.evidence.as_ref()
        else {
            return None;
        };
        let word_seq = self.morpher.allomorphs_in_morph_order(word);
        let in_word = |x: MorphemeId| {
            word_seq
                .iter()
                .find(|r| r.morpheme == x)
                .map(|r| r.allomorph)
        };
        let member = |o: &TraceObject| -> Option<(MorphRef, String)> {
            match *o {
                TraceObject::Allomorph(a) => {
                    let m = self.morpheme_of_allomorph(a)?;
                    Some((self.morph_ref(m, Some(a))?, self.label_with(m, Some(a))))
                }
                TraceObject::Morpheme(m) => Some((
                    self.morph_ref(m, in_word(m))?,
                    self.label_with(m, in_word(m)),
                )),
                TraceObject::MorphRule(_) => None,
            }
        };
        let (primary, primary_label) = member(object)?;
        let position = match *object {
            TraceObject::Allomorph(a) => self.position_of_allomorph(a, pins, word),
            TraceObject::Morpheme(m) => word_seq.iter().position(|r| r.morpheme == m),
            TraceObject::MorphRule(_) => None,
        };
        let missing: Vec<&TraceObject> = others.iter().filter(|o| !actual.contains(o)).collect();
        let named: Vec<&TraceObject> = if missing.is_empty() {
            others.iter().collect()
        } else {
            missing.clone()
        };
        let partners: Vec<(MorphRef, String)> = named
            .iter()
            .map(|o| member(o))
            .collect::<Option<Vec<_>>>()?;
        let members: Vec<MorphRef> = std::iter::once(object)
            .chain(others.iter())
            .map(|o| member(o).map(|(m, _)| m))
            .collect::<Option<Vec<_>>>()?;
        let place = match adjacency {
            CoOccurrenceAdjacency::Anywhere => "",
            CoOccurrenceAdjacency::SomewhereToLeft => " somewhere to its left",
            CoOccurrenceAdjacency::AdjacentToLeft => " immediately to its left",
            CoOccurrenceAdjacency::SomewhereToRight => " somewhere to its right",
            CoOccurrenceAdjacency::AdjacentToRight => " immediately to its right",
        };
        let labels: Vec<&str> = partners.iter().map(|(_, l)| l.as_str()).collect();
        let tail = if missing.is_empty() {
            "which the word has, but not placed that way"
        } else {
            "which the candidate does not provide"
        };
        let plain = format!(
            "{primary_label} requires {}{place}, {tail}",
            labels.join(" and ")
        );
        let mut morphs = vec![primary];
        morphs.extend(partners.into_iter().map(|(m, _)| m));
        Some(FirstFailure {
            kind: FailureKind::RequiredCoOccurrence,
            plain,
            position: position.filter(|&p| p < pins.len()),
            hc_reason: Some(format!("{reason:?}")),
            provenance: Provenance::HcReported,
            // As for a prohibition, a co-occurrence rule has no id in grammar.xml: typed, id absent; `morphs[0]` is the rule's owner.
            object: Some(FailureObject {
                kind: ObjectType::Rule,
                id: None,
                guid: self.prohibition_guid(*object, others, true),
                name: None,
            }),
            morphs,
            members,
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        })
    }
}

/// Whether two member lists hold the same members, in any order.
pub(super) fn same_set<T: Ord + Copy>(a: &[T], b: &[T]) -> bool {
    let sorted = |x: &[T]| {
        let mut v = x.to_vec();
        v.sort_unstable();
        v.dedup();
        v
    };
    sorted(a) == sorted(b)
}
