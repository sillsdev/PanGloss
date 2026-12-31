use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, Write};

use pg_grammar::model::{
    AllomorphId, Grammar, LexEntryId, MRuleId, MprId, MprSet, StemNameId, StratumId, TemplateId,
};
use pg_parse::ParseOutcome;
use pg_rules::observations::{CompoundMember, CutCause, Decision, MprGateOwner, TemplateClause};
use pg_rules::trace::TraceHandle;
use pg_rules::word::Word;
use serde::Deserialize;
use serde_json::{json, Value};

use super::lineage::{self, Lineage, Parent};
use super::target::{self, Occurrence, Projection, Relation, Target};
use super::{error, is_guid, Row, Status, Tally, TargetSelector};

mod capture;
mod emit;
mod identity;
mod taxonomy;

use capture::*;
use emit::*;
pub(super) use identity::Group;
use identity::*;
pub(crate) use identity::{Identity, SlotBindings};
pub(super) use taxonomy::TUPLES;
use taxonomy::*;

struct StagedEvidence {
    pub(super) bytes: Vec<u8>,
    pub(super) mappings: BTreeSet<(String, String)>,
}

struct DeferredWitness {
    pub(super) evidence: StagedEvidence,
    pub(super) parent: Parent,
    pub(super) join: Option<TraceHandle>,
    pub(super) event: bool,
    pub(super) reason: Option<&'static str>,
    pub(super) exact_terminal: bool,
}

struct Capture {
    pub(super) evidence: Evidence,
    pub(super) tally: Tally,
    pub(super) seen: usize,
    pub(super) seen_events: usize,
    pub(super) kept: usize,
    pub(super) kept_events: usize,
    pub(super) lineage: Lineage,
    pub(super) matched: Vec<usize>,
    pub(super) match_count: usize,
    pub(super) uncertain_output: bool,
    pub(super) ambiguous_output: bool,
    pub(super) priority_kept: [bool; 4],
    pub(super) stops_kept: BTreeSet<&'static str>,
    pub(super) analysis_stops_kept: BTreeSet<&'static str>,
    pub(super) compound_stops: usize,
    pub(super) deferred: Vec<DeferredWitness>,
    pub(super) deferred_bytes: usize,
    pub(super) deferred_events: usize,
    pub(super) exact_terminal: bool,
    pub(super) retained_terminal: bool,
    pub(super) uncertain_terminal: bool,
    pub(super) lineage_lost: bool,
    pub(super) reasons: BTreeMap<&'static str, usize>,
    /// Whether a path cut by each `CutCause` was offered to the row, so a stopped row without one records the cause once.
    pub(super) cuts: [bool; 3],
}

pub(super) struct Recorder<'a> {
    pub(super) identity: &'a Identity<'a>,
    pub(super) row: usize,
    pub(super) paths: usize,
    pub(super) events: usize,
    pub(super) target: Option<Result<Target<'a>, &'static str>>,
    capture: RefCell<Capture>,
}

impl<'a> Recorder<'a> {
    pub(super) fn new(
        identity: &'a Identity<'a>,
        row: usize,
        paths: usize,
        depth: usize,
        events: usize,
        bytes: usize,
        selector: Option<&'a TargetSelector>,
    ) -> Self {
        Self {
            identity,
            row,
            paths,
            events,
            target: selector.map(|selector| Target::bind(identity, selector)),
            capture: RefCell::new(Capture {
                evidence: Evidence {
                    bytes: Vec::new(),
                    mappings: BTreeSet::new(),
                    limit: bytes,
                },
                tally: Tally::default(),
                seen: 0,
                seen_events: 0,
                kept: 0,
                kept_events: 0,
                lineage: Lineage::new(depth, bytes),
                matched: Vec::new(),
                match_count: 0,
                uncertain_output: false,
                ambiguous_output: false,
                priority_kept: [false; 4],
                stops_kept: BTreeSet::new(),
                analysis_stops_kept: BTreeSet::new(),
                compound_stops: 0,
                cuts: [false; 3],
                deferred: Vec::new(),
                deferred_bytes: 0,
                deferred_events: 0,
                exact_terminal: false,
                retained_terminal: false,
                uncertain_terminal: false,
                lineage_lost: false,
                reasons: BTreeMap::new(),
            }),
        }
    }

    pub(super) fn input(&mut self, word: &str, request_id: Option<&str>) {
        let capture = self.capture.get_mut();
        if !capture.evidence.group(self.row, |group| {
            if !group.fits(word.len()) {
                group.overflow = true;
                return;
            }
            group.line(
                json!({"type": "input", "row": self.row, "requestId": request_id,
                "input": {"kind": "parse", "spelling": word}}),
            );
        }) {
            capture.tally.bytes_cut = true;
            capture.tally.omitted_inputs += 1;
        }
    }

    pub(super) fn complete(mut self, outcome: &ParseOutcome, work_limited: bool) -> Row {
        let stops: Vec<_> = [
            (work_limited, "work_limit"),
            (outcome.timed_out, "time_limit"),
            (outcome.capture_capped, "search_capture_limit"),
            (outcome.word_mem_capped, "word_memory_limit"),
            (outcome.depth_capped, "depth_limit"),
        ]
        .into_iter()
        .filter_map(|(hit, reason)| hit.then_some(reason))
        .collect();
        let status = if !stops.is_empty() {
            Status::Stopped
        } else if outcome.invalid_shape {
            Status::Invalid
        } else {
            Status::Complete
        };
        let bound = self.target.take();
        let capture = self.capture.get_mut();
        // A ceiling stopped the search; its cause is on record even when no owner saw the abandoned path.
        let stratum = StratumId(self.identity.grammar.strata.len().saturating_sub(1) as u8);
        // `capped` is also set for retention ceilings and fixed depth bounds, so exclude them from budget cuts.
        let retention = outcome.capture_capped || outcome.word_mem_capped;
        let budget_stop = !retention
            && (work_limited || outcome.timed_out || (!outcome.depth_capped && outcome.capped));
        for (cause, stopped) in [
            (CutCause::PathCap, retention),
            (CutCause::Budget, budget_stop),
        ] {
            if stopped && !capture.cuts[cause as usize] {
                capture.retain(
                    self.identity,
                    Limits::new(self.row, self.paths, self.events, bound.is_some()),
                    Witness::Decision {
                        decision: Decision::Cut {
                            cause: CutCause::Unattributed,
                            stratum,
                        },
                        word: None,
                        complete: true,
                    },
                    Parent::Unavailable,
                    bound.as_ref().and_then(|binding| binding.as_ref().ok()),
                );
            }
        }
        capture.finish_deferred(Limits::new(
            self.row,
            self.paths,
            self.events,
            bound.is_some(),
        ));
        let target = match bound {
            None => target::assessment("not_requested", "not_requested", "not_assessed", vec![]),
            Some(Err(message)) => target::unsupported(message),
            Some(Ok(_)) => {
                let mut limitations = Vec::new();
                if matches!(status, Status::Stopped) {
                    limitations.push("search_stopped");
                }
                if capture.uncertain_output {
                    limitations.push("identity_unavailable");
                }
                if capture.ambiguous_output {
                    limitations.push("sense_ambiguous");
                }
                let incomplete = capture.uncertain_output
                    || capture.ambiguous_output
                    || matches!(status, Status::Stopped);
                let membership = if capture.match_count > 0 {
                    "found"
                } else if incomplete {
                    "unknown"
                } else {
                    "absent"
                };
                if capture.lineage_lost {
                    limitations.push("lineage_lost");
                }
                if capture.uncertain_terminal {
                    limitations.push("owner_unobserved");
                }
                if capture.exact_terminal && !capture.retained_terminal {
                    limitations.push("witness_truncated");
                }
                let coverage_incomplete =
                    incomplete || capture.uncertain_terminal || capture.lineage_lost;
                let status = match membership {
                    "absent"
                        if coverage_incomplete
                            || (capture.exact_terminal && !capture.retained_terminal) =>
                    {
                        "unknown"
                    }
                    "absent" if capture.retained_terminal => "rejected",
                    status => status,
                };
                let mut result = target::assessment(
                    status,
                    membership,
                    if coverage_incomplete {
                        "incomplete"
                    } else {
                        "exhausted"
                    },
                    limitations,
                );
                result["matchCount"] = json!({"value": capture.match_count,
                    "accuracy": if incomplete {"lowerBound"} else {"exact"}});
                result["matchedOutputIds"] = json!(capture.matched);
                result
            }
        };
        let capture = self.capture.into_inner();
        debug_assert!(
            unexplained_paths(&capture.evidence.bytes).is_empty(),
            "every retained path is accepted or names the event that stopped or observed it: {:?}",
            unexplained_paths(&capture.evidence.bytes)
        );
        let mut tally = capture.tally;
        tally.bytes = capture.evidence.bytes.len();
        Row {
            ordinal: self.row,
            evidence: capture.evidence.bytes,
            target,
            status,
            stops,
            work: outcome.work_steps,
            outputs: outcome.structured.len(),
            tally,
            reason_counts: capture.reasons,
        }
    }
}

impl Recorder<'_> {
    fn is_saturated_inner(&self, capture: &Capture) -> bool {
        self.target.is_none() && (capture.kept >= self.paths || capture.kept_events >= self.events)
    }

    fn retain(&self, witness: Witness<'_>, parent: Parent) {
        self.capture.borrow_mut().retain(
            self.identity,
            Limits::new(self.row, self.paths, self.events, self.target.is_some()),
            witness,
            parent,
            self.target
                .as_ref()
                .and_then(|binding| binding.as_ref().ok()),
        );
    }
}

fn word_parent(word: &Word) -> Parent {
    word.trace.map_or(Parent::Unavailable, Parent::Path)
}

impl pg_rules::observations::Recorder for Recorder<'_> {
    fn wants_every_split(&self) -> bool {
        self.target.is_some()
    }

    fn wants_required_mpr_observations(&self) -> bool {
        true
    }

    fn wants_compound_stops(&self) -> bool {
        let capture = self.capture.borrow();
        capture.compound_stops < COMPOUND_STOP_QUOTA && !self.is_saturated_inner(&capture)
    }

    fn is_saturated(&self) -> bool {
        self.is_saturated_inner(&self.capture.borrow())
    }

    fn note_skipped_replay(&self) {
        let mut capture = self.capture.borrow_mut();
        if capture.kept >= self.paths {
            capture.tally.paths_cut = true;
        }
        if capture.kept_events >= self.events {
            capture.tally.events_cut = true;
        }
        capture.tally.omitted_lower_bound = true;
    }

    fn record(&self, decision: Decision<'_>) {
        let parent = if matches!(decision, Decision::InvalidShape { .. }) {
            Parent::Root
        } else {
            Parent::Unavailable
        };
        self.retain(
            Witness::Decision {
                decision,
                word: None,
                complete: false,
            },
            parent,
        );
    }

    fn advance(&self, parent: Option<TraceHandle>) -> Option<TraceHandle> {
        let mut capture = self.capture.borrow_mut();
        if self.target.is_none() && capture.kept >= self.paths {
            return None;
        }
        capture
            .lineage
            .advance(parent.map_or(Parent::Root, Parent::Path))
    }

    fn record_at(&self, word: &Word, decision: Decision<'_>) {
        self.retain(
            Witness::Decision {
                decision,
                word: Some(word),
                complete: false,
            },
            word_parent(word),
        );
    }

    fn record_terminal(&self, word: &Word, decision: Decision<'_>) {
        self.retain(
            Witness::Decision {
                decision,
                word: Some(word),
                complete: true,
            },
            word_parent(word),
        );
    }

    fn merged(&self, discarded: &Word, retained: Option<TraceHandle>, analysis: bool) {
        self.retain(
            Witness::Merge {
                word: discarded,
                into: retained,
                analysis,
            },
            word_parent(discarded),
        );
    }

    fn accepted(&self, word: &Word, ordinal: usize, surface: &str) {
        let mut capture = self.capture.borrow_mut();
        let projection = Projection::word(self.identity, word);
        let target = self.target.as_ref().and_then(|target| target.as_ref().ok());
        let relation = target.map(|target| target.output(self.identity, &projection, &word.syn_fs));
        let exact = relation == Some(Relation::Exact);
        capture.match_count += usize::from(exact);
        capture.uncertain_output |= relation == Some(Relation::Unknown);
        capture.ambiguous_output |= relation == Some(Relation::AmbiguousSense);
        let output_retained = capture.evidence.group(self.row, |group| {
            let minimum = surface
                .len()
                .saturating_add(18usize.saturating_mul(projection.occurrences.len()));
            if !group.fits(minimum) {
                group.overflow = true;
                return;
            }
            let morphs: Vec<_> = projection
                .occurrences
                .iter()
                .copied()
                .map(|morph| output_morph(group, self.identity, morph))
                .collect();
            let features = syntactic_projection(group, self.identity, &word.syn_fs, false);
            let exact_projection = projection.order_known
                && projection.root.is_some()
                && projection
                    .occurrences
                    .iter()
                    .all(|morph| morph.fully_authored());
            group.line(
                json!({"type": "output", "row": self.row, "outputId": ordinal,
                "surface": surface, "rootIndex": projection.root, "morphs": morphs,
                "features": features, "projection": if exact_projection {"exact"} else {"partial"},
                "expectedSurfaceMatch": null}),
            );
        });
        if output_retained {
            if exact && capture.matched.len() < 16 {
                capture.matched.push(ordinal);
            }
        } else {
            capture.tally.bytes_cut = true;
            capture.tally.omitted_outputs += 1;
        }
        capture.retain(
            self.identity,
            Limits::new(self.row, self.paths, self.events, self.target.is_some()),
            Witness::Output(OutputWitness {
                projection: &projection,
                relation,
                ordinal,
                output_retained,
            }),
            word_parent(word),
            target,
        );
    }

    fn unobserved_terminal(&self, word: &Word) {
        let Some(Ok(target)) = &self.target else {
            return;
        };
        let projection = Projection::word(self.identity, word);
        let different = projection.root.is_some_and(|root| {
            target.occurrence(self.identity, target.root(), projection.occurrences[root])
                == Relation::Different
        });
        self.capture.borrow_mut().uncertain_terminal |= !different;
    }
}

/// The ids of retained paths that are neither accepted nor tied to an event of their own: the evidence of one row must have none.
pub(crate) fn unexplained_paths(evidence: &[u8]) -> Vec<u64> {
    let records: Vec<Value> = evidence
        .split(|&byte| byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect();
    records
        .iter()
        .filter(|record| record["type"] == "path")
        .filter(|path| !matches!(path["outcome"].as_str(), Some("intermediate" | "accepted")))
        .filter(|path| {
            let stop = &path["firstRejectEventId"];
            !records.iter().any(|event| {
                event["type"] == "event"
                    && event["eventId"] == *stop
                    && event["pathId"] == path["pathId"]
            })
        })
        .filter_map(|path| path["pathId"].as_u64())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_rules::observations::Recorder as _;

    fn test_metadata() -> pg_service::rich_trace::TraceMetadata {
        pg_service::rich_trace::TraceMetadata {
            grammar_hash: Some("0".repeat(64)),
            grammar_hash_semantics: Some("test".into()),
            source_kind: "xml".into(),
            ..Default::default()
        }
    }

    fn test_grammar() -> Grammar {
        pg_grammar::load(include_str!(
            "../../../pg-parse/tests/data/trace-compound-nonhead.xml"
        ))
        .expect("fixture grammar")
    }

    fn dummy_selector() -> TargetSelector {
        serde_json::from_value(json!({
            "rootIndex": 0,
            "morphs": [{"kind": "unavailable"}]
        }))
        .unwrap()
    }

    #[test]
    fn wants_every_split_follows_target_presence() {
        let grammar = test_grammar();
        let metadata = test_metadata();
        let slots = SlotBindings::default();
        let identity = Identity::new(&grammar, &metadata, &slots).unwrap();
        let untargeted = Recorder::new(&identity, 0, 4, 8, 8, 16_384, None);
        assert!(!untargeted.wants_every_split());
        let selector = dummy_selector();
        let targeted = Recorder::new(&identity, 0, 4, 8, 8, 16_384, Some(&selector));
        assert!(targeted.wants_every_split());
    }

    #[test]
    fn retain_short_circuits_post_saturation_without_setting_bytes_cut() {
        let grammar = test_grammar();
        let metadata = test_metadata();
        let slots = SlotBindings::default();
        let identity = Identity::new(&grammar, &metadata, &slots).unwrap();
        // Byte cap holds one encoded witness comfortably, while a second would approach/exceed it.
        let recorder = Recorder::new(&identity, 0, 1, 8, 1, 1024, None);
        let decision = Decision::RootNotViable {
            stratum: StratumId(0),
        };
        assert!(!recorder.is_saturated());
        recorder.record(decision);
        assert!(recorder.is_saturated());
        assert!(!recorder.capture.borrow().tally.bytes_cut);
        // Subsequent witnesses short-circuit before staging/byte checks and never flip bytes_cut.
        for _ in 0..20 {
            recorder.record(decision);
        }
        let capture = recorder.capture.borrow();
        assert_eq!(capture.kept, 1);
        assert_eq!(capture.tally.omitted_paths, 20);
        assert_eq!(capture.tally.omitted_events, 20);
        assert!(!capture.tally.bytes_cut);
        assert!(capture.tally.paths_cut);
        assert!(capture.tally.events_cut);
        // Advance also stops allocating lineage nodes once kept >= paths for an untargeted row.
        drop(capture);
        assert!(recorder.advance(None).is_none());
        assert_eq!(
            recorder.capture.borrow().tally.json()["omittedPaths"]["accuracy"],
            "exact"
        );
    }

    #[test]
    fn skipped_replay_marks_truncated_by_and_lower_bound_accuracy() {
        let grammar = test_grammar();
        let metadata = test_metadata();
        let slots = SlotBindings::default();
        let identity = Identity::new(&grammar, &metadata, &slots).unwrap();
        let recorder = Recorder::new(&identity, 0, 1, 8, 1, 1024, None);
        let decision = Decision::RootNotViable {
            stratum: StratumId(0),
        };
        recorder.record(decision);
        assert!(recorder.is_saturated());
        // Before any replay is skipped or another decision arrives, truncatedBy is still empty.
        let before = recorder.capture.borrow().tally.json();
        assert_eq!(before["truncatedBy"], json!([]));
        assert_eq!(before["omittedPaths"]["accuracy"], "exact");
        assert_eq!(before["omittedEvents"]["accuracy"], "exact");
        // Skipping a replay marks active limits in truncatedBy and switches omission accuracy to lowerBound.
        recorder.note_skipped_replay();
        let after = recorder.capture.borrow().tally.json();
        assert_eq!(after["truncatedBy"], json!(["paths", "events"]));
        assert_eq!(after["omittedPaths"]["accuracy"], "lowerBound");
        assert_eq!(after["omittedEvents"]["accuracy"], "lowerBound");
        assert_eq!(after["omittedOutputs"]["accuracy"], "exact");
        assert_eq!(after["omittedInputs"]["accuracy"], "exact");
    }

    #[test]
    fn is_saturated_stays_false_while_reserved_slots_remain_or_targeted() {
        let grammar = test_grammar();
        let metadata = test_metadata();
        let slots = SlotBindings::default();
        let identity = Identity::new(&grammar, &metadata, &slots).unwrap();
        let recorder = Recorder::new(&identity, 0, 8, 8, 8, 16_384, None);
        let stop = Decision::RootNotViable {
            stratum: StratumId(0),
        };
        // First fills the analysis stop slot; the rest leave the 2 non-analysis reserved slots open.
        for _ in 0..8 {
            recorder.record(stop);
        }
        assert!(recorder.capture.borrow().kept < 8);
        assert!(!recorder.is_saturated());
        // A targeted recorder never reports saturated so terminal/merge flags keep updating.
        let selector = dummy_selector();
        let targeted = Recorder::new(&identity, 0, 1, 8, 1, 16_384, Some(&selector));
        targeted.record(stop);
        assert_eq!(targeted.capture.borrow().kept, 1);
        assert!(!targeted.is_saturated());
    }
}
