//! Bounded per-row witness retention, deduplication, and priority eviction.
use super::*;

pub(super) struct Limits {
    pub(super) row: usize,
    pub(super) paths: usize,
    pub(super) events: usize,
    pub(super) target_requested: bool,
}

impl Limits {
    pub(super) fn new(row: usize, paths: usize, events: usize, target_requested: bool) -> Self {
        Self {
            row,
            paths,
            events,
            target_requested,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct OutputWitness<'a> {
    pub(super) projection: &'a Projection<'a>,
    pub(super) relation: Option<Relation>,
    pub(super) ordinal: usize,
    pub(super) output_retained: bool,
}

/// How many compounding non-head stops a row's capture keeps; a default-compounding grammar would otherwise spend every path on them.
pub(super) const COMPOUND_STOP_QUOTA: usize = 4;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Priority {
    Exact,
    Lookup,
    TemplateStop,
    /// The first rejection of each reason on either side, which a quarter of the budget is held back for so the observations that precede it cannot crowd every stop out of a saturated row.
    FirstStop,
}

pub(super) enum Witness<'a> {
    Decision {
        decision: Decision<'a>,
        word: Option<&'a Word>,
        complete: bool,
    },
    Merge {
        word: &'a Word,
        into: Option<TraceHandle>,
        analysis: bool,
    },
    Output(OutputWitness<'a>),
}

impl Capture {
    pub(super) fn retain(
        &mut self,
        id: &Identity<'_>,
        limits: Limits,
        witness: Witness<'_>,
        parent: Parent,
        target: Option<&Target<'_>>,
    ) {
        let event = !matches!(witness, Witness::Output(_));
        if let Witness::Decision {
            decision: Decision::Cut { cause, .. },
            ..
        } = &witness
        {
            self.cuts[*cause as usize] = true;
        }
        let compound_stop = matches!(
            &witness,
            Witness::Decision {
                decision: Decision::CompoundNonHeadNotRoot { .. }
                    | Decision::CompoundPattern { reject: false, .. }
                    | Decision::CompoundNonHeadProductivity { .. },
                ..
            }
        );
        if compound_stop {
            self.compound_stops += 1;
            if self.compound_stops > COMPOUND_STOP_QUOTA {
                self.tally.paths_cut = true;
                self.tally.events_cut = true;
                self.omit(event);
                return;
            }
        }
        let order = self.seen;
        self.seen = order.saturating_add(1);
        self.seen_events = self.seen_events.saturating_add(usize::from(event));
        self.tally.paths_cut |= self.seen > limits.paths;
        self.tally.events_cut |= self.seen_events > limits.events;
        let path_id = order.saturating_mul(2).saturating_add(1);
        let uncovered = match (&witness, target) {
            (
                Witness::Decision {
                    decision:
                        Decision::RequiredSlotUnfilled {
                            template,
                            analysis: true,
                            ..
                        },
                    ..
                },
                Some(target),
            ) => target.uncoverable(id, *template),
            _ => None,
        };
        let mut selection = None;
        let mut decision_rejected = false;
        let mut complete_word = false;
        let mut evidence = match &witness {
            Witness::Decision {
                word,
                complete,
                decision,
            } => {
                complete_word = *complete;
                decision_rejected = decision_tuple(decision)[1] == "reject";
                if target.is_some() {
                    selection =
                        match *decision {
                            Decision::LookupFeatures { candidate, .. }
                            | Decision::LookupMpr { candidate, .. }
                            | Decision::LookupStemName { candidate, .. }
                            | Decision::LookupCompleted {
                                root: Some(candidate),
                                ..
                            } => target::source_owner(id.grammar, candidate.0 as usize).map(
                                |morpheme| Projection {
                                    occurrences: vec![Occurrence::of(
                                        id.grammar, candidate, morpheme,
                                    )],
                                    root: Some(0),
                                    order_known: true,
                                },
                            ),
                            _ => word.map(|word| Projection::word(id, word)),
                        };
                }
                selection.as_ref()
            }
            Witness::Merge { word, .. } => {
                if target.is_some() {
                    selection = Some(Projection::word(id, word));
                }
                selection.as_ref()
            }
            Witness::Output(output) => Some(output.projection),
        };
        let (relation, bound, incompatible) = if let Some(target) = target {
            let relation = match &witness {
                Witness::Output(output) => output.relation,
                Witness::Decision {
                    word: Some(word),
                    complete: true,
                    ..
                } => evidence.map(|projection| target.output(id, projection, &word.syn_fs)),
                _ => None,
            };
            let mut bound = Vec::new();
            let mut incompatible = Vec::new();
            if let Some(projection) = evidence.take().filter(|projection| projection.order_known) {
                if complete_word || matches!(witness, Witness::Output(_)) {
                    for (index, &actual) in
                        projection.occurrences.iter().take(target.len()).enumerate()
                    {
                        match target.occurrence(id, index, actual) {
                            Relation::Exact => bound.push((index, actual)),
                            Relation::Different => incompatible.push(index),
                            _ => {}
                        }
                    }
                } else if let Some(root) = projection.root {
                    let actual = projection.occurrences[root];
                    match target.occurrence(id, target.root(), actual) {
                        Relation::Exact => bound.push((target.root(), actual)),
                        Relation::Different => incompatible.push(target.root()),
                        _ => {}
                    }
                    for (at, &actual) in projection.occurrences.iter().enumerate() {
                        if at == root {
                            continue;
                        }
                        let mut positions = (0..target.len())
                            .filter(|&index| index != target.root())
                            .filter(|&index| {
                                target.occurrence(id, index, actual) != Relation::Different
                            });
                        let Some(index) = positions.next() else {
                            continue;
                        };
                        if positions.next().is_none()
                            && target.occurrence(id, index, actual) == Relation::Exact
                            && projection.occurrences.iter().enumerate().all(
                                |(other, &occurrence)| {
                                    other == at
                                        || other == root
                                        || target.occurrence(id, index, occurrence)
                                            == Relation::Different
                                },
                            )
                        {
                            bound.push((index, actual));
                        }
                    }
                    bound.sort_by_key(|&(index, _)| index);
                }
            }
            (relation, bound, incompatible)
        } else {
            (None, Vec::new(), Vec::new())
        };
        let exact_terminal = decision_rejected
            && (relation == Some(Relation::Exact) || uncovered.is_some_and(|proof| proof.named));
        let priority = if exact_terminal
            || matches!(witness, Witness::Output(output) if output.relation == Some(Relation::Exact))
        {
            Some(Priority::Exact)
        } else if target.is_some() && !bound.is_empty() && incompatible.is_empty() {
            match witness {
                Witness::Decision {
                    decision:
                        Decision::LookupCompleted {
                            materialized: 1, ..
                        },
                    ..
                } => Some(Priority::Lookup),
                Witness::Decision {
                    decision: Decision::ApplicableTemplatesNotApplied { .. },
                    ..
                } => Some(Priority::TemplateStop),
                _ => None,
            }
        } else {
            None
        };
        let stop = match &witness {
            Witness::Decision { decision, .. } => {
                let tuple = decision_tuple(decision);
                (tuple[0] != "none" && tuple[1] == "reject").then_some((tuple[0], tuple[3]))
            }
            _ => None,
        };
        let stop_reason = stop.map(|(_, reason)| reason);
        let analysis_stop = stop.is_some_and(|(side, _)| side == "analysis");
        let kept_set = if analysis_stop {
            &self.analysis_stops_kept
        } else {
            &self.stops_kept
        };
        let priority = priority.or_else(|| {
            stop_reason
                .filter(|reason| !kept_set.contains(reason))
                .map(|_| Priority::FirstStop)
        });
        let stops_kept = self.stops_kept.len();
        let analysis_kept = self.analysis_stops_kept.len();
        let reserve = |limit: usize| {
            [Priority::Exact, Priority::Lookup, Priority::TemplateStop]
                .into_iter()
                .filter(|kind| {
                    target.is_some()
                        && (*kind != Priority::TemplateStop || !id.grammar.templates.is_empty())
                })
                .take(if limit >= 4 { 3 } else { 1 })
                .filter(|kind| priority != Some(*kind) && !self.priority_kept[*kind as usize])
                .count()
                + if priority == Some(Priority::FirstStop) && !analysis_stop {
                    0
                } else {
                    (limit / 4).saturating_sub(stops_kept)
                }
                + if priority == Some(Priority::FirstStop) && analysis_stop {
                    0
                } else {
                    (limit / 8).saturating_sub(analysis_kept)
                }
        };
        let reserved = self.kept >= limits.paths - reserve(limits.paths)
            || (event && self.kept_events >= limits.events - reserve(limits.events));
        let capped = self.kept >= limits.paths || (event && self.kept_events >= limits.events);
        let can_defer = reserved
            && !capped
            && self.kept + self.deferred.len() < limits.paths
            && (!event || self.kept_events + self.deferred_events < limits.events);
        self.exact_terminal |= exact_terminal;
        let known_empty = uncovered.is_some()
            || matches!(
                witness,
                Witness::Decision {
                    decision: Decision::LookupCompleted {
                        no_matches: true,
                        ..
                    } | Decision::RootNotViable { .. }
                        | Decision::InvalidShape { .. },
                    ..
                }
            );
        if target.is_some() && incompatible.is_empty() && !known_empty {
            self.uncertain_terminal |= decision_rejected
                && !matches!(relation, Some(Relation::Exact | Relation::Different));
            self.lineage_lost |= matches!(witness, Witness::Merge { .. });
        }
        let relation_name = if !limits.target_requested {
            "not_requested"
        } else {
            match relation {
                Some(Relation::Exact) => "exact",
                Some(Relation::Different) => "different",
                Some(_) => "unknown",
                None if !incompatible.is_empty() => "different",
                None if !bound.is_empty() => "compatible_partial",
                None => "unknown",
            }
        };
        let join = match &witness {
            Witness::Merge { into, .. } => *into,
            _ => None,
        };
        let plan = self.lineage.plan(parent, join, false);
        self.tally.depth_cut |= plan.depth_cut;
        self.tally.bytes_cut |= matches!(parent, Parent::Path(TraceHandle::OMITTED_OBSERVATION))
            || join == Some(TraceHandle::OMITTED_OBSERVATION);
        if (capped || (reserved && !can_defer)) && self.tally.bytes_cut {
            self.omit(event);
            return;
        }
        let mut reason = None;
        let mut encode = |plan: &lineage::Plan| {
            self.evidence.stage(limits.row, |group| {
                self.lineage.write(group, plan, limits.target_requested);
                let bindings = bound.iter().map(|&(index, morph)| {
                    json!({"index": index, "identity": output_morph(group, id, morph)})
                }).collect();
                let target = lineage::path_target(relation_name, bindings, incompatible.clone());
                let route = route(group, id, &witness);
                let (outcome, output_id, output_status, merge_status) = match &witness {
                    Witness::Output(output) => (
                        "accepted",
                        Some(output.ordinal),
                        if output.output_retained {
                            "retained"
                        } else {
                            "omitted"
                        },
                        "not_applicable",
                    ),
                    Witness::Merge { .. } => (
                        "merged",
                        None,
                        "not_applicable",
                        if plan.join.is_some() {
                            "retained"
                        } else if join.is_some() {
                            "omitted"
                        } else {
                            "unavailable"
                        },
                    ),
                    Witness::Decision { .. } if decision_rejected => {
                        ("rejected", None, "not_applicable", "not_applicable")
                    }
                    Witness::Decision { decision, .. } if decision_tuple(decision)[1] == "cut" => {
                        ("cut", None, "not_applicable", "not_applicable")
                    }
                    Witness::Decision { .. } => {
                        ("observed", None, "not_applicable", "not_applicable")
                    }
                };
                group.line(lineage::path(
                    limits.row,
                    path_id,
                    plan.parent.clone(),
                    plan.status,
                    plan.depth,
                    outcome,
                    output_id,
                    output_status,
                    (!matches!(witness, Witness::Output(_))).then_some(order),
                    plan.join,
                    merge_status,
                    target,
                    route,
                ));
                reason = match &witness {
                    Witness::Decision { decision, .. } => record_event(
                        group,
                        id,
                        path_id,
                        plan.parent.clone(),
                        order,
                        decision,
                        uncovered.map(|proof| proof.slot),
                    ),
                    Witness::Merge { word, analysis, .. } => {
                        let owner = group.structural(id, "stratum", word.stratum.0);
                        let tuple = if *analysis {
                            MERGE_ANALYSIS
                        } else {
                            MERGE_SYNTHESIS
                        };
                        event_line(
                            group,
                            path_id,
                            plan.parent.clone(),
                            order,
                            tuple,
                            vec![subject(owner, "subject")],
                            json!({"status": if plan.join.is_some() {"captured"} else {"partial"},
                                "retainedPathId": plan.join, "selectorPreserved": null}),
                        );
                        Some(tuple[3])
                    }
                    Witness::Output(_) => None,
                };
            })
        };
        let (plan, staged) = if let Some(staged) = encode(&plan) {
            (plan, staged)
        } else {
            self.tally.bytes_cut = true;
            if capped || (reserved && !can_defer) {
                self.omit(event);
                return;
            }
            let shallow = self.lineage.plan(parent, join, true);
            let Some(staged) = encode(&shallow) else {
                self.omit(event);
                return;
            };
            (shallow, staged)
        };
        if reserved || capped {
            // A compounding stop never waits for a reserved slot: those are for the stops it would otherwise push out.
            if can_defer
                && !compound_stop
                && staged.bytes.len() <= self.evidence.limit - self.deferred_bytes
            {
                self.deferred_bytes += staged.bytes.len();
                self.deferred_events += usize::from(event);
                self.deferred.push(DeferredWitness {
                    evidence: staged,
                    parent,
                    join,
                    event,
                    reason,
                    exact_terminal,
                });
            } else {
                self.tally.bytes_cut |= can_defer && !compound_stop;
                self.omit(event);
            }
            return;
        }
        self.keep(staged, plan, event, reason, exact_terminal);
        if let Some(priority) = priority {
            self.priority_kept[priority as usize] = true;
        }
        if let Some(reason) = stop_reason {
            if analysis_stop {
                self.analysis_stops_kept.insert(reason);
            } else {
                self.stops_kept.insert(reason);
            }
        }
    }

    pub(super) fn keep(
        &mut self,
        staged: StagedEvidence,
        plan: lineage::Plan,
        event: bool,
        reason: Option<&'static str>,
        exact_terminal: bool,
    ) {
        self.evidence.commit(staged);
        self.lineage.commit(plan);
        self.kept += 1;
        self.kept_events += usize::from(event);
        self.retained_terminal |= exact_terminal;
        if let Some(reason) = reason {
            *self.reasons.entry(reason).or_default() += 1;
        }
    }

    pub(super) fn finish_deferred(&mut self, limits: Limits) {
        for deferred in std::mem::take(&mut self.deferred) {
            let encode = |plan: &lineage::Plan| {
                let mut staged = self.evidence.stage(limits.row, |group| {
                    self.lineage.write(group, plan, limits.target_requested);
                    for line in deferred
                        .evidence
                        .bytes
                        .split(|&byte| byte == b'\n')
                        .filter(|line| !line.is_empty())
                    {
                        let mut record: Value =
                            serde_json::from_slice(line).expect("staged diagnostic record");
                        match record["type"].as_str() {
                            Some("mapping") => {
                                let object = &record["object"];
                                let identity = (
                                    object["kind"].as_str().unwrap().to_owned(),
                                    object["key"].as_str().unwrap().to_owned(),
                                );
                                if group.previous.contains(&identity) {
                                    continue;
                                }
                            }
                            Some("path") if record["outcome"] == "intermediate" => continue,
                            Some("path") => {
                                record["parentPathId"] = plan.parent.clone();
                                record["parentStatus"] = json!(plan.status);
                                if deferred.join.is_some() {
                                    record["mergedIntoPathId"] = json!(plan.join);
                                    record["mergeStatus"] = json!(if plan.join.is_some() {
                                        "retained"
                                    } else {
                                        "omitted"
                                    });
                                }
                            }
                            Some("event") => {
                                record["parentPathId"] = plan.parent.clone();
                                if deferred.join.is_some() {
                                    record["operands"]["retainedPathId"] = json!(plan.join);
                                    record["operands"]["status"] = json!(if plan.join.is_some() {
                                        "captured"
                                    } else {
                                        "partial"
                                    });
                                }
                            }
                            _ => unreachable!("unexpected staged witness record"),
                        }
                        group.line(record);
                    }
                })?;
                staged.mappings.clone_from(&deferred.evidence.mappings);
                Some(staged)
            };
            let plan = self.lineage.plan(deferred.parent, deferred.join, false);
            self.tally.depth_cut |= plan.depth_cut;
            let staged = encode(&plan);
            self.tally.bytes_cut |= staged.is_none();
            if self.kept >= limits.paths || (deferred.event && self.kept_events >= limits.events) {
                self.omit(deferred.event);
                continue;
            }
            let (plan, staged) = match staged {
                Some(staged) => (plan, staged),
                None => {
                    let shallow = self.lineage.plan(deferred.parent, deferred.join, true);
                    let Some(staged) = encode(&shallow) else {
                        self.omit(deferred.event);
                        continue;
                    };
                    (shallow, staged)
                }
            };
            self.keep(
                staged,
                plan,
                deferred.event,
                deferred.reason,
                deferred.exact_terminal,
            );
        }
    }

    pub(super) fn omit(&mut self, event: bool) {
        self.tally.omitted_paths = self.tally.omitted_paths.saturating_add(1);
        self.tally.omitted_events = self.tally.omitted_events.saturating_add(usize::from(event));
    }
}
