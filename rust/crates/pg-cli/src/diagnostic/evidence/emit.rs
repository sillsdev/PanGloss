//! JSONL event emission, morph projection, route extraction, and formatting.
use super::*;

pub(super) fn output_morph(
    group: &mut Group<'_>,
    id: &Identity<'_>,
    morph: Occurrence<'_>,
) -> Value {
    match morph {
        Occurrence::Guessed => json!({"kind": "guessed"}),
        Occurrence::Unavailable(allo) => {
            let allomorph = group.allomorph(id, allo);
            json!({"kind": "unavailable", "allomorph": allomorph})
        }
        Occurrence::StructuralZero(infl) => {
            let inflection_type = group.authored("inflection_type", infl);
            json!({"kind": "structural_zero", "inflectionType": inflection_type})
        }
        Occurrence::Authored {
            entry,
            msa,
            forms,
            inflection_type,
        } => authored_morph(
            group,
            id,
            entry,
            msa,
            forms
                .iter()
                .flatten()
                .filter(|guid| is_guid(guid))
                .map(String::as_str),
            inflection_type,
        ),
    }
}

pub(super) fn syntactic_projection(
    group: &mut Group<'_>,
    id: &Identity<'_>,
    fs: &pg_featstruct::FeatureStruct,
    compiled: bool,
) -> Vec<Value> {
    use pg_featstruct::FeatureValue;
    use pg_grammar::model::SynFeatureKind;

    fn walk(
        group: &mut Group<'_>,
        id: &Identity<'_>,
        fs: &pg_featstruct::FeatureStruct,
        mode: bool,
        path: &mut Vec<Value>,
        result: &mut Vec<Value>,
    ) {
        for (feature, value) in fs.entries() {
            let def = &id.grammar.syn_features.features[feature.0 as usize];
            if !mode && (!is_guid(&def.xml_id) || id.source_kind() == "xml") {
                continue;
            }
            path.push(group.compiled_object(
                id,
                "feature",
                format_args!("syntactic:{}", feature.0),
                Some(&def.xml_id),
            ));
            match (value, &def.kind) {
                (FeatureValue::Complex(nested), _) => walk(group, id, nested, mode, path, result),
                (FeatureValue::Symbolic(bits), SynFeatureKind::Symbolic { symbols, .. }) => {
                    let values: Vec<_> = symbols
                        .iter()
                        .enumerate()
                        .filter(|(bit, _)| bits.raw() & (1 << bit) != 0)
                        .map(|(bit, (guid, _))| {
                            group.compiled_object(
                                id,
                                "value",
                                (u32::from(feature.0) << 16) | bit as u32,
                                Some(guid),
                            )
                        })
                        .collect();
                    result.push(json!({"domain": "syntactic", "path": path, "values": values}));
                }
                _ => {}
            }
            path.pop();
            if group.overflow {
                break;
            }
        }
    }

    let mut result = Vec::new();
    let fs = if compiled {
        fs
    } else {
        let Some(FeatureValue::Complex(head)) =
            id.grammar.syn_features.head.and_then(|head| fs.get(head))
        else {
            return result;
        };
        head
    };
    walk(group, id, fs, compiled, &mut Vec::new(), &mut result);
    result
}

pub(super) fn authored_morph<'a>(
    group: &mut Group<'_>,
    id: &Identity<'_>,
    entry: &str,
    msa: &str,
    forms: impl IntoIterator<Item = &'a str>,
    infl: Option<&str>,
) -> Value {
    let senses = id
        .senses
        .get(&(entry, msa))
        .map(Vec::as_slice)
        .unwrap_or_default();
    if !group.fits(39usize.saturating_mul(senses.len())) {
        group.overflow = true;
        return Value::Null;
    }
    let entry = group.authored("entry", entry);
    let msa = group.authored("msa", msa);
    let forms: Vec<_> = forms
        .into_iter()
        .map(|guid| group.authored("form", guid))
        .collect();
    let resolution = match senses.len() {
        0 => "unavailable",
        1 => "unique_association",
        _ => "shared_msa",
    };
    let mut value = json!({"kind": "authored", "entry": entry, "msa": msa, "forms": forms,
        "senseResolution": resolution, "associatedSenseGuids": senses});
    if let Some(infl) = infl {
        value["inflectionType"] = group.authored("inflection_type", infl);
    }
    value
}

/// The part-of-speech route the path was trying, read from the template it entered or declined, the entry it looked up, or the word's own features; `null` while the word is unconstrained.
pub(super) fn route(group: &mut Group<'_>, id: &Identity<'_>, witness: &Witness<'_>) -> Value {
    use pg_featstruct::FeatureValue;
    use pg_grammar::model::SynFeatureKind;

    let grammar = id.grammar;
    let pos = grammar.syn_features.pos;
    let bits_of = |fs: &pg_featstruct::FeatureStruct| match fs.get(pos) {
        Some(FeatureValue::Symbolic(bits)) => Some(bits.raw()),
        _ => None,
    };
    let bits = match witness {
        Witness::Decision {
            decision:
                Decision::RequiredSlotUnfilled { template, .. }
                | Decision::OptionalSlotSkipped { template, .. }
                | Decision::TemplateIneligible { template, .. },
            ..
        } => bits_of(
            grammar
                .fs_interner
                .get(grammar.templates[template.0 as usize].required_syn_fs),
        ),
        Witness::Decision {
            decision: Decision::LookupFeatures { entry, .. },
            ..
        } => bits_of(
            grammar
                .fs_interner
                .get(grammar.entries[entry.0 as usize].syn_fs),
        ),
        Witness::Decision {
            word: Some(word), ..
        }
        | Witness::Merge { word, .. } => bits_of(&word.syn_fs),
        _ => None,
    };
    let (Some(bits), SynFeatureKind::Symbolic { symbols, .. }) =
        (bits, &grammar.syn_features.features[pos.0 as usize].kind)
    else {
        return Value::Null;
    };
    // Every symbol allowed is no route at all.
    if bits == pg_featstruct::full_mask(symbols.len() as u32) || bits == 0 {
        return Value::Null;
    }
    let mut names = Vec::new();
    let mut values = Vec::new();
    for (bit, (guid, name)) in symbols.iter().enumerate() {
        if bits & (1 << bit) != 0 {
            names.push(json!(name));
            values.push(group.compiled_object(
                id,
                "value",
                (u32::from(pos.0) << 16) | bit as u32,
                Some(guid),
            ));
        }
    }
    json!({"names": names, "values": values})
}

pub(super) fn subject(mut object: Value, role: &str) -> Value {
    object["role"] = json!(role);
    object
}

/// Whether every evaluated environment was a required one the morph did not meet.
pub(super) fn all_unmet(alternatives: &[pg_rules::trace::EnvironmentResult]) -> bool {
    !alternatives.is_empty() && alternatives.iter().all(|result| result.unmet.is_some())
}

pub(super) fn record_event(
    group: &mut Group<'_>,
    id: &Identity<'_>,
    path_id: usize,
    parent: Value,
    order: usize,
    &decision: &Decision<'_>,
    uncoverable_slot: Option<usize>,
) -> Option<&'static str> {
    let mut candidates = Vec::new();
    let (owner, also, operands) = match decision {
        Decision::InvalidShape { table, spelling } => {
            if !group.fits(spelling.len()) {
                group.overflow = true;
                return None;
            }
            (
                group.structural(id, "character_table", table.0),
                None,
                json!({"status": "partial", "requested": spelling, "built": null}),
            )
        }
        Decision::LookupCompleted {
            stratum,
            materialized,
            root,
            ..
        } => {
            let root = root.map(|root| group.allomorph(id, root));
            let candidate = root.clone().map(|root| subject(root, "candidate"));
            (
                group.structural(id, "stratum", stratum.0),
                candidate,
                json!({"status": "captured", "materializedCount": materialized, "root": root}),
            )
        }
        Decision::LookupFeatures {
            entry,
            candidate,
            required,
            actual,
        } => {
            let required = syntactic_projection(group, id, required, true).into_iter()
                .enumerate().map(|(order, feature)| {
                    json!({"feature": feature, "polarity": "required", "order": order, "group": null})
                }).collect::<Vec<_>>();
            let actual = syntactic_projection(group, id, actual, true);
            (
                group.entry(id, entry),
                Some(subject(group.allomorph(id, candidate), "candidate")),
                json!({"status": "captured", "required": required, "actual": actual}),
            )
        }
        Decision::LookupMpr {
            candidate,
            allomorph,
            tested,
            actual,
            excluded,
            group: bucket,
        } => {
            let owner = group.allomorph(id, allomorph);
            let candidate = group.allomorph(id, candidate);
            let polarity = if excluded { "excluded" } else { "required" };
            let required = group.mpr_set(id, tested, |order, feature| {
                json!({"feature": feature, "polarity": polarity, "order": order, "group": bucket})
            });
            let actual = group.mpr_set(id, actual, |_, feature| feature);
            (
                owner,
                Some(subject(candidate, "candidate")),
                json!({"status": "captured", "required": required, "actual": actual,
                    "actualBasis": if excluded { "root_lower_bound" } else { "root_upper_bound" }}),
            )
        }
        Decision::LookupStemName {
            candidate,
            rule,
            required,
            actual,
        } => {
            let owner = group.rule(id, rule);
            let candidate = group.allomorph(id, candidate);
            let required = group.stem_name(id, required);
            let actual = actual
                .map(|stem| group.stem_name(id, stem))
                .into_iter()
                .collect::<Vec<_>>();
            (
                owner,
                Some(subject(candidate, "candidate")),
                json!({"status": "captured", "required": [required], "actual": actual, "polarity": "required"}),
            )
        }
        Decision::RootNotViable { stratum } => (
            group.structural(id, "stratum", stratum.0),
            None,
            json!({"status": "unavailable", "materializedCount": null, "root": null}),
        ),
        Decision::RequiredSlotUnfilled { template, slot, .. } => {
            let slot = uncoverable_slot.unwrap_or(slot);
            let template_ref = group.template(id, template);
            let slot = group.slot(id, template, slot, &template_ref);
            (
                slot.clone(),
                Some(subject(template_ref.clone(), "tested_template")),
                json!({"status": "captured", "template": template_ref, "slot": slot,
                    "eligibleTemplates": null, "clause": "required_slot"}),
            )
        }
        Decision::ApplicableTemplatesNotApplied { stratum, template } => {
            let template = template.map(|template| group.template(id, template));
            let also = template
                .as_ref()
                .map(|template| subject(template.clone(), "tested_template"));
            (
                group.structural(id, "stratum", stratum.0),
                also,
                json!({"status": "partial", "template": template, "slot": null,
                    "eligibleTemplates": template.as_ref().map(|t| [t]), "clause": "applicable"}),
            )
        }
        Decision::NonfinalTemplateLast { stratum } => (
            group.structural(id, "stratum", stratum.0),
            None,
            json!({"status": "partial", "template": null, "slot": null, "eligibleTemplates": null, "clause": "finality"}),
        ),
        Decision::RemainingRulesInStratum { stratum } => (
            group.structural(id, "stratum", stratum.0),
            None,
            json!({"status": "partial", "required": 0, "actual": null}),
        ),
        Decision::RemainingAnalyzedRules { stratum, remaining } => (
            group.structural(id, "stratum", stratum.0),
            None,
            json!({"status": "captured", "required": 0, "actual": remaining}),
        ),
        Decision::TemplateIneligible {
            template, clause, ..
        } => {
            let template = group.template(id, template);
            let clause = match clause {
                TemplateClause::Syntactic => "syntactic",
                TemplateClause::PartialRoot => "partial_root",
                TemplateClause::FinalPolicy => "final_policy",
            };
            (
                template.clone(),
                None,
                json!({"status": "captured", "template": template,
                "slot": null, "eligibleTemplates": null, "clause": clause}),
            )
        }
        Decision::Cut { stratum, .. } => (
            group.structural(id, "stratum", stratum.0),
            None,
            json!({"status": "captured"}),
        ),
        Decision::ValidityRejected { stratum, allomorph } => (
            match allomorph.filter(|&allomorph| allomorph != AllomorphId::GUESSED) {
                Some(allomorph) => group.allomorph(id, allomorph),
                None => group.structural(id, "stratum", stratum.0),
            },
            None,
            json!({"status": "partial"}),
        ),
        Decision::OptionalSlotSkipped { template, slot, .. } => {
            let template_ref = group.template(id, template);
            let slot = group.slot(id, template, slot, &template_ref);
            (
                slot.clone(),
                Some(subject(template_ref.clone(), "tested_template")),
                json!({"status": "captured", "template": template_ref, "slot": slot,
                    "eligibleTemplates": null, "clause": "optional_slot"}),
            )
        }
        Decision::FinalTemplatePolicy { rule, .. } => (
            group.rule(id, rule),
            None,
            json!({"status": "partial", "template": null,
                "slot": null, "eligibleTemplates": null, "clause": "finality"}),
        ),
        Decision::Environment {
            constraint_owner,
            allomorph,
            span,
            alternatives,
        } => {
            let owner = group.allomorph(id, constraint_owner);
            let also = (allomorph != constraint_owner)
                .then(|| subject(group.allomorph(id, allomorph), "candidate"));
            let polarity = alternatives
                .first()
                .filter(|first| {
                    alternatives
                        .iter()
                        .all(|result| result.require == first.require)
                })
                .map(|result| {
                    if result.require {
                        "required"
                    } else {
                        "excluded"
                    }
                });
            if all_unmet(alternatives) {
                let unmet = alternatives
                    .iter()
                    .map(|result| {
                        let side = match result.unmet {
                            Some(pg_rules::trace::EnvironmentSide::Left) => "left",
                            Some(pg_rules::trace::EnvironmentSide::Right) => "right",
                            _ => "both",
                        };
                        json!({"environment": group.environment(id, constraint_owner, result.index),
                            "side": side})
                    })
                    .collect::<Vec<_>>();
                let operands = json!({"status": "captured", "unmet": unmet,
                    "span": {"start": span.0, "endExclusive": u64::from(span.1) + 1,
                        "unit": "interior_segment"}});
                (owner, also, operands)
            } else {
                let alternatives = alternatives
                    .iter()
                    .map(|result| group.environment(id, constraint_owner, result.index))
                    .collect::<Vec<_>>();
                (
                    owner,
                    also,
                    json!({"status": "captured", "alternatives": alternatives,
                "span": {"start": span.0, "endExclusive": u64::from(span.1) + 1,
                    "unit": "interior_segment"}, "polarity": polarity}),
                )
            }
        }
        Decision::RewriteNoOutput { rule, .. } => (
            group.phon_rule(id, rule),
            None,
            json!({"status": "unavailable", "requested": null, "built": null}),
        ),
        Decision::MorphPatternNoMatch {
            allomorph, table, ..
        } => (
            group.allomorph(id, allomorph),
            Some(subject(
                group.structural(id, "character_table", table.0),
                "constraint_owner",
            )),
            json!({"status": "unavailable", "requested": null, "built": null}),
        ),
        Decision::CompoundNonHeadNotRoot {
            rule,
            subrule,
            table,
            count,
            examples,
        } => {
            let rule_ref = group.rule(id, rule);
            let site = group.subrule(id, "morphology", rule.0, subrule, &rule_ref);
            let spelled: Vec<String> = examples
                .iter()
                .map(|shape| {
                    pg_parse::surface::to_regex_display(
                        &id.grammar.char_tables[table.0 as usize],
                        shape,
                    )
                })
                .collect();
            if !group.fits(spelled.iter().map(String::len).sum::<usize>()) {
                group.overflow = true;
                return None;
            }
            (
                rule_ref,
                Some(subject(site, "constraint_owner")),
                json!({"status": "captured", "requested": null,
                    "built": {"value": spelled.first(), "kind": "pattern"},
                    "occurrences": count, "examples": spelled}),
            )
        }
        Decision::CompoundPattern {
            rule,
            subrule,
            table,
            shape,
            ..
        } => {
            let rule_ref = group.rule(id, rule);
            let site = group.subrule(id, "morphology", rule.0, subrule, &rule_ref);
            let spelled = pg_parse::surface::to_regex_display(
                &id.grammar.char_tables[table.0 as usize],
                shape,
            );
            if !group.fits(spelled.len()) {
                group.overflow = true;
                return None;
            }
            (
                rule_ref,
                Some(subject(site, "constraint_owner")),
                json!({"status": "captured", "requested": null,
                    "built": {"value": spelled, "kind": "pattern"}}),
            )
        }
        Decision::CompoundSyntactic {
            rule,
            required,
            actual,
            ..
        } => {
            let required = syntactic_projection(group, id, required, true)
                .into_iter()
                .enumerate()
                .map(|(order, feature)| {
                    json!({"feature": feature, "polarity": "required", "order": order, "group": null})
                })
                .collect::<Vec<_>>();
            let actual = syntactic_projection(group, id, actual, true);
            (
                group.rule(id, rule),
                None,
                json!({"status": "captured", "required": required, "actual": actual}),
            )
        }
        Decision::CompoundHeadProductivity {
            rule,
            required,
            actual,
        }
        | Decision::CompoundNonHeadProductivity {
            rule,
            required,
            actual,
            ..
        } => {
            let rule_ref = group.rule(id, rule);
            let site = match decision {
                Decision::CompoundNonHeadProductivity { subrule, .. } => Some(subject(
                    group.subrule(id, "morphology", rule.0, subrule, &rule_ref),
                    "constraint_owner",
                )),
                _ => None,
            };
            let required = group.mpr_set(id, required, |order, feature| {
                json!({"feature": feature, "polarity": "required", "order": order, "group": null})
            });
            let actual = group.mpr_set(id, actual, |_, feature| feature);
            (
                rule_ref,
                site,
                json!({"status": "captured", "required": required, "actual": actual}),
            )
        }
        Decision::MprGate {
            owner,
            tested,
            actual,
            excluded,
            group: bucket,
        } => {
            let owner = match owner {
                MprGateOwner::Allomorph(allo) => group.allomorph(id, allo),
                MprGateOwner::CompoundSubrule { rule, subrule } => {
                    let rule_ref = group.rule(id, rule);
                    group.subrule(id, "morphology", rule.0, subrule, &rule_ref)
                }
                MprGateOwner::RewriteSubrule { rule, subrule } => {
                    let rule_ref = group.phon_rule(id, rule);
                    group.subrule(id, "phonology", rule.0, subrule, &rule_ref)
                }
            };
            let polarity = if excluded { "excluded" } else { "required" };
            let required = group.mpr_set(id, tested, |order, feature| {
                json!({"feature": feature, "polarity": polarity, "order": order, "group": bucket})
            });
            let actual = group.mpr_set(id, actual, |_, feature| feature);
            (
                owner,
                None,
                json!({"status": "captured", "required": required, "actual": actual}),
            )
        }
        Decision::BoundRoot { allomorph } => (
            group.allomorph(id, allomorph),
            None,
            json!({"status": "captured"}),
        ),
        Decision::AllomorphBlocked { blocked, blocker }
        | Decision::AllomorphBlockedAtSynthesis { blocked, blocker } => (
            group.allomorph(id, blocked),
            Some(subject(group.allomorph(id, blocker), "blocker")),
            json!({"status": "captured"}),
        ),
        Decision::SurfaceMismatch {
            table,
            requested,
            morphs,
            built,
        } => {
            let owner = group.structural(id, "character_table", table.0);
            if !group.fits(64usize.saturating_mul(morphs.len())) {
                group.overflow = true;
                return None;
            }
            let mut ordered: Vec<_> = morphs.iter().collect();
            ordered.sort_by_key(|morph| morph.order);
            let mut seen = BTreeSet::new();
            for morph in ordered {
                if seen.insert(morph.allomorph) {
                    candidates.push(subject(group.allomorph(id, morph.allomorph), "candidate"));
                }
                if group.overflow {
                    return None;
                }
            }
            if !group.fits(requested.len()) {
                group.overflow = true;
                return None;
            }
            let Some(built) = built(group.limit - group.bytes.len() - requested.len()) else {
                group.overflow = true;
                return None;
            };
            (
                owner,
                None,
                json!({"status": "captured",
                "requested": requested, "built": {"value": built, "kind": "pattern"}}),
            )
        }
    };
    let tuple = if uncoverable_slot.is_some() {
        SLOT_UNCOVERABLE
    } else {
        decision_tuple(&decision)
    };
    let mut object_refs = vec![subject(owner, "subject")];
    object_refs.extend(also);
    object_refs.append(&mut candidates);
    event_line(group, path_id, parent, order, tuple, object_refs, operands);
    Some(tuple[3])
}

pub(super) fn event_line(
    group: &mut Group<'_>,
    path_id: usize,
    parent: Value,
    order: usize,
    [direction, kind, stage, reason, operand_kind]: Tuple,
    object_refs: Vec<Value>,
    mut operands: Value,
) {
    operands["kind"] = json!(operand_kind);
    group.line(json!({
        "type": "event", "row": group.row, "eventId": order, "pathId": path_id, "parentPathId": parent,
        "evaluationOrder": order, "direction": direction, "kind": kind, "stage": stage,
        "reason": reason, "objectRefs": object_refs, "operands": operands
    }));
}
