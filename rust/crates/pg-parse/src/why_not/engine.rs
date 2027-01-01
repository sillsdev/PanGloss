//! The why-not search: a restricted traced reparse per morph sequence, then the first failure classified from the trace.

use pg_featstruct::{FeatureStruct, FeatureValue};
use pg_grammar_model::model::{
    AllomorphId, AllomorphOwner, CoOccurrenceAdjacency, EnvironmentSource, Grammar, MRuleId,
    MorphRuleDef, MorphemeId, SynFeatureKind,
};
use pg_rules::trace::{
    FailureContext, FailureReason, PartialParseCause, RejectionEvidence, TraceHandle, TraceNode,
    TraceObject, TraceSource, TraceType, TreeTraceSink,
};
use pg_rules::word::Word;

use super::{
    AcceptedAnalysis, AuthoredAnalysis, EnvContext, FailureEnvironment, FailureKind, FailureObject,
    FailureSlot, FeatureDiff, FirstFailure, MorphRef, ObjectType, Progress, Provenance, Stop,
    StopReason, WhyNotOutcome,
};
use crate::identity::AnalysisIdentity;
use crate::pins::{build_morpheme_owners, parse_word_pinned_traced, resolve_pins, MorphemeOwner};
use crate::{MatchedListedStem, Morpher, RefusedListedStemGuess, UnsegmentableAt};

mod derivation;
mod environment;
mod gates;
mod naming;
pub(super) mod pins;
#[cfg(test)]
mod test_support;
mod trace_walk;

use pins::{analysis_sequence, matches_pins, Pin, ResolvedSequence};
use trace_walk::{collect_failed, collect_nodes, other_stop};

pub(super) struct Searcher<'a> {
    g: &'a Grammar,
    morpher: &'a Morpher,
    owners: Vec<Option<MorphemeOwner>>,
}

impl<'a> Searcher<'a> {
    pub(super) fn new(g: &'a Grammar, morpher: &'a Morpher) -> Self {
        Self {
            g,
            morpher,
            owners: build_morpheme_owners(g),
        }
    }

    /// The outcome for one concrete sequence.
    pub(super) fn search(&self, word: &str, seq: &ResolvedSequence) -> WhyNotOutcome {
        let morphemes: Vec<MorphemeId> = seq.pins.iter().map(|p| p.morpheme).collect();
        let roots: Vec<usize> = morphemes
            .iter()
            .enumerate()
            .filter(|(_, m)| matches!(self.owners[m.0 as usize], Some(MorphemeOwner::LexEntry(_))))
            .map(|(i, _)| i)
            .collect();
        let root_index =
            match roots[..] {
                [one] => one,
                [] => {
                    return stop(
                        StopReason::NoRoot,
                        "no position names a lexical entry, so there is no root to pin",
                    )
                }
                _ => return stop(
                    StopReason::CompoundingUnsupported,
                    "several positions name lexical entries (compounding); only one root is pinned",
                ),
            };
        let Some(pins) = resolve_pins(&self.owners, &morphemes, root_index as i32) else {
            return stop(
                StopReason::UnsupportedMorpheme,
                "a pinned morpheme is neither a lexical entry nor an affix rule",
            );
        };
        let sink = TreeTraceSink::with_failure_context();
        let opts = self.morpher.project_parse_options();
        let outcome = parse_word_pinned_traced(self.g, self.morpher, &pins, word, &opts, &sink);
        if outcome.timed_out {
            return WhyNotOutcome::Unknown(StopReason::Deadline.into());
        }
        if outcome.capped || outcome.capture_capped || outcome.word_mem_capped {
            return WhyNotOutcome::Unknown(StopReason::WorkCap.into());
        }
        if outcome.invalid_shape {
            return WhyNotOutcome::Unknown(Stop {
                reason: StopReason::WordNotSegmentable,
                note: Some(
                    "the word cannot be segmented with the grammar's character table".to_string(),
                ),
                unsegmentable_at: outcome
                    .invalid_shape_position
                    .and_then(|pos| UnsegmentableAt::from_sent_and_nfd_char_index(word, pos)),
            });
        }

        let mut same_morphemes_other_order = false;
        let mut same_order_other_allomorphs = false;
        for analysis in &outcome.structured {
            let (found, found_root) = analysis_sequence(analysis);
            if matches_pins(&found, &seq.pins, root_index, found_root) {
                let used = found
                    .iter()
                    .filter_map(|&(m, a)| self.morph_ref(MorphemeId(m), Some(AllomorphId(a))))
                    .collect::<Vec<_>>();
                if used.len() == found.len() {
                    let Ok(identity) = AnalysisIdentity::project(analysis, self.g) else {
                        return stop(
                            StopReason::FailureNotExpressible,
                            "the accepted derivation uses a part of speech without a grammar id",
                        );
                    };
                    return WhyNotOutcome::Accepted(Box::new(AcceptedAnalysis {
                        analysis: AuthoredAnalysis {
                            morphs: used.clone(),
                            root_index: found_root,
                            category: identity.category,
                            guessed: analysis.guessed,
                        },
                        used,
                    }));
                }
                return stop(
                    StopReason::FailureNotExpressible,
                    "the accepted derivation uses a morph without a grammar id",
                );
            }
            let in_order = found.len() == seq.pins.len()
                && found_root == root_index as i32
                && found
                    .iter()
                    .zip(&seq.pins)
                    .all(|(&(m, _), p)| m == p.morpheme.0);
            if in_order {
                same_order_other_allomorphs = true;
                continue;
            }
            let mut a: Vec<u32> = found.iter().map(|p| p.0).collect();
            let mut b: Vec<u32> = morphemes.iter().map(|m| m.0).collect();
            a.sort_unstable();
            b.sort_unstable();
            same_morphemes_other_order |= a == b;
        }

        if self.is_pattern_entry(pins.root_entry, &seq.pins[root_index])
            && !outcome.refused_listed_stem_guesses.is_empty()
        {
            return self
                .listed_stem_guess_refused(root_index, &outcome.refused_listed_stem_guesses);
        }

        let mut failures = Vec::new();
        if let Some(root) = sink.root() {
            collect_failed(&sink, root, &mut failures);
        }

        let pinned: Vec<&TraceNode> = failures
            .iter()
            .filter(|n| {
                n.output.as_ref().is_some_and(|w| {
                    let seq_in_word = word_application_sequence(w);
                    matches_pins(&seq_in_word, &seq.pins, root_index, root_index as i32)
                })
            })
            .collect();

        if let Some(outcome) = self.classify_pinned(word, &pinned, &seq.pins, root_index) {
            return outcome;
        }
        if let Some(outcome) = self.classify_synthesis_block(&failures, &seq.pins) {
            return outcome;
        }
        if let Some(failure) = self.classify_derivation_stage(&sink, &seq.pins, root_index) {
            return WhyNotOutcome::Rejected(Box::new(failure));
        }
        let parses_otherwise = same_order_other_allomorphs || same_morphemes_other_order;
        if let Some(what) = other_stop(&sink).filter(|_| !parses_otherwise) {
            let culprit = self
                .synthesis_pattern_misses(&sink, &seq.pins)
                .map(|named| format!("; synthesis_pattern_no_match: {named}"))
                .unwrap_or_default();
            return stop(
                StopReason::UnclassifiedFailure,
                &format!("the trace shows {what}, which this engine does not name{culprit}"),
            );
        }
        let plain = if same_order_other_allomorphs {
            "the word parses with these morphemes in this order, but with other allomorphs than the pinned ones"
        } else if same_morphemes_other_order {
            "the word parses with these morphemes, but not in this order"
        } else {
            "no derivation of the word uses these morphs in this order"
        };
        WhyNotOutcome::Rejected(Box::new(FirstFailure {
            kind: FailureKind::NoMorphMatch,
            plain: plain.to_string(),
            position: None,
            hc_reason: None,
            provenance: Provenance::Derived,
            object: None,
            morphs: seq
                .pins
                .iter()
                .filter_map(|p| self.morph_ref(p.morpheme, p.single_allomorph()))
                .collect(),
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        }))
    }

    fn is_pattern_entry(&self, entry: pg_grammar_model::model::LexEntryId, pin: &Pin) -> bool {
        self.g.entries.get(entry.0 as usize).is_some_and(|e| {
            e.allomorphs
                .iter()
                .any(|a| a.is_pattern && pin.allows_allomorph(a.id))
        })
    }

    fn listed_stem_guess_refused(
        &self,
        root_index: usize,
        refused: &[RefusedListedStemGuess],
    ) -> WhyNotOutcome {
        let first = &refused[0];
        let guess = first.guess.replace('\\', "\\\\").replace('"', "\\\"");
        let (plain, object, morphs) = match &first.matched {
            MatchedListedStem::Grammar { allomorph, entry } => {
                let entry_def = &self.g.entries[entry.0 as usize];
                let label = self.label_with(entry_def.morpheme, Some(*allomorph));
                (
                    format!("guessed stem \"{guess}\" was refused because it matches listed stem {label}"),
                    Some(FailureObject {
                        kind: ObjectType::Allomorph,
                        id: self.g.allomorph_xml_key(*allomorph).map(str::to_string),
                        guid: self.form_guid(*allomorph),
                        name: None,
                    }),
                    self.morph_ref(entry_def.morpheme, Some(*allomorph))
                        .into_iter()
                        .collect(),
                )
            }
            MatchedListedStem::Supplied {
                entry_id,
                realization_id,
            } => (
                format!(
                    "guessed stem \"{guess}\" was refused because it matches listed supplied stem {entry_id} [{realization_id}]"
                ),
                Some(FailureObject {
                    kind: ObjectType::Entry,
                    id: Some(entry_id.clone()),
                    guid: None,
                    name: None,
                }),
                Vec::new(),
            ),
        };
        WhyNotOutcome::Rejected(Box::new(FirstFailure {
            kind: FailureKind::ListedStemGuessRefused,
            plain,
            position: Some(root_index),
            hc_reason: None,
            provenance: Provenance::Derived,
            object,
            morphs,
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        }))
    }

    /// The answer drawn from the failing derivations that honour the pins; `None` when there is none.
    fn classify_pinned(
        &self,
        word: &str,
        pinned: &[&TraceNode],
        pins: &[Pin],
        root_index: usize,
    ) -> Option<WhyNotOutcome> {
        if pinned.iter().any(|n| {
            n.failed_allomorph.is_some() && self.failure_position(n, root_index, pins).is_none()
        }) {
            return Some(stop(
                StopReason::UnclassifiedFailure,
                "a pinned derivation fails an allomorph check this engine cannot place in the word, so it cannot say which failure is furthest",
            ));
        }
        let best = self.best_failure(pinned, pins, root_index)?;
        Some(self.classify(word, best, pins, root_index, pinned.len() - 1))
    }

    /// The pinned allomorphs whose input pattern, environments included, did not match during synthesis: the cause a later `PartialParse` leaves unnamed. Each is named by its grammar key.
    fn synthesis_pattern_misses(&self, sink: &TreeTraceSink, pins: &[Pin]) -> Option<String> {
        fn walk(sink: &TreeTraceSink, at: TraceHandle, out: &mut Vec<(MRuleId, usize)>) {
            let node = sink.node(at);
            if node.type_ == TraceType::MorphologicalRuleSynthesis
                && node.failure_reason == Some(FailureReason::Pattern)
            {
                if let (TraceSource::MorphRule(rule), Some(sub)) = (node.source, node.subrule_index)
                {
                    if let Ok(sub) = usize::try_from(sub) {
                        if !out.contains(&(rule, sub)) {
                            out.push((rule, sub));
                        }
                    }
                }
            }
            for &child in &node.children {
                walk(sink, child, out);
            }
        }
        let mut misses = Vec::new();
        if let Some(root) = sink.root() {
            walk(sink, root, &mut misses);
        }
        let named: Vec<String> = misses
            .into_iter()
            .filter_map(|(rule, sub)| {
                let morpheme = self.morpheme_of_rule(rule)?;
                if !pins.iter().any(|p| p.morpheme == morpheme) {
                    return None;
                }
                let MorphRuleDef::AffixProcess(def) = self.g.mrules.get(rule.0 as usize)? else {
                    return None;
                };
                let allomorph = def.allomorphs.get(sub)?.id;
                Some(self.label_with(morpheme, Some(allomorph)))
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        (!named.is_empty()).then(|| {
            format!(
                "the input pattern of {} did not match the stem",
                named.join(", ")
            )
        })
    }

    /// A blocked-allomorph stop from the synthesis loop, whose word lacks the pinned suffix and so is not among the pinned failures.
    fn classify_synthesis_block(
        &self,
        failures: &[TraceNode],
        pins: &[Pin],
    ) -> Option<WhyNotOutcome> {
        failures.iter().find_map(|n| {
            if n.failure_reason != Some(FailureReason::DisjunctiveAllomorph) {
                return None;
            }
            let Some(RejectionEvidence::AllomorphBlocked { blocked, blocker }) =
                n.failure_context.as_ref()?.evidence.as_ref()
            else {
                return None;
            };
            let morpheme = self.morpheme_of_allomorph(*blocked)?;
            pins.iter()
                .any(|p| p.morpheme == morpheme && p.allows_allomorph(*blocked))
                .then(|| {
                    match self.allomorph_blocked_failure(
                        *blocked,
                        *blocker,
                        pins,
                        Provenance::Derived,
                    ) {
                        Some(f) => WhyNotOutcome::Rejected(Box::new(f)),
                        None => stop(
                            StopReason::FailureNotExpressible,
                            "the failure names a morph or allomorph without a grammar id",
                        ),
                    }
                })
        })
    }

    /// The `other_gate` answer for an earlier allomorph that blocks the one the analysis recorded.
    fn allomorph_blocked_failure(
        &self,
        blocked: AllomorphId,
        blocker: AllomorphId,
        pins: &[Pin],
        provenance: Provenance,
    ) -> Option<FirstFailure> {
        let morpheme = self.morpheme_of_allomorph(blocked)?;
        let blocked_id = self.g.allomorph_xml_key(blocked)?.to_string();
        let plain = format!(
            "{} is blocked: the earlier {} also fits here, and HermitCrab uses only the first allomorph that fits",
            self.label_with(morpheme, Some(blocked)),
            self.label_with(morpheme, Some(blocker)),
        );
        Some(FirstFailure {
            kind: FailureKind::OtherGate,
            plain,
            position: pins.iter().position(|p| p.morpheme == morpheme),
            hc_reason: (provenance == Provenance::HcReported)
                .then(|| "DisjunctiveAllomorph".to_string()),
            provenance,
            object: Some(FailureObject {
                kind: ObjectType::Allomorph,
                id: Some(blocked_id),
                guid: self.form_guid(blocked),
                name: None,
            }),
            morphs: vec![
                self.morph_ref(morpheme, Some(blocked))?,
                self.morph_ref(morpheme, Some(blocker))?,
            ],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: Some("disjunctive_allomorph".to_string()),
            slot: None,
        })
    }

    fn classify(
        &self,
        input: &str,
        node: &TraceNode,
        pins: &[Pin],
        root_index: usize,
        others: usize,
    ) -> WhyNotOutcome {
        let reason = node
            .failure_reason
            .expect("collected failures carry a reason");
        let word = node
            .output
            .as_ref()
            .expect("collected failures carry a word");
        let context = node.failure_context.as_ref();
        let outcome = match reason {
            FailureReason::Environments => self.environment_failure(input, word, context, pins),
            FailureReason::AllomorphCoOccurrenceRules
            | FailureReason::MorphemeCoOccurrenceRules => {
                if let Some(RejectionEvidence::CoOccurrence { require: true, .. }) =
                    context.and_then(|c| c.evidence.as_ref())
                {
                    self.required_co_occurrence_failure(word, reason, context, pins)
                } else {
                    self.co_occurrence_failure(word, reason, context, pins)
                }
            }
            FailureReason::DisjunctiveAllomorph => match context.and_then(|c| c.evidence.as_ref()) {
                Some(RejectionEvidence::AllomorphBlocked { blocked, blocker }) => {
                    self.allomorph_blocked_failure(*blocked, *blocker, pins, Provenance::HcReported)
                }
                _ => {
                    return stop(
                        StopReason::UnclassifiedFailure,
                        "the furthest derivation fails the validity check DisjunctiveAllomorph without naming the blocking allomorph",
                    )
                }
            },
            FailureReason::SurfaceFormMismatch => {
                let table =
                    &self.g.char_tables[self.g.strata[word.stratum.0 as usize].table.0 as usize];
                let synthesized = crate::surface::to_plain_string_range(
                    table,
                    &word.shape,
                    false,
                    0..word.shape.len(),
                );
                return stop(
                    StopReason::UnclassifiedFailure,
                    &format!("the pinned morphs synthesize to \"{synthesized}\", not to the word; the surface form comes from every allomorph shape and phonological rule together, so no single grammar object is named"),
                );
            }
            FailureReason::BoundRoot
            | FailureReason::RequiredStemName
            | FailureReason::ExcludedStemName => {
                self.stem_name_failure(word, node, pins, root_index)
            }
            FailureReason::RequiredSyntacticFeatureStruct => {
                self.syn_feature_clash_failure(word, context, pins)
            }
            FailureReason::RequiredMprFeatures | FailureReason::ExcludedMprFeatures => {
                self.mpr_feature_clash_failure(word, reason, context, pins)
            }
            FailureReason::ObligatorySyntacticFeatures => self.obligatory_features_failure(word),
            other => {
                return stop(
                    StopReason::UnclassifiedFailure,
                    &format!("the furthest derivation fails the validity check {other:?}, which this engine does not name"),
                )
            }
        };
        match outcome {
            Some(mut f) => {
                f.alternatives = (others > 0).then_some(others as u32);
                WhyNotOutcome::Rejected(Box::new(f))
            }
            None => stop(
                StopReason::FailureNotExpressible,
                "the failure names a morph or allomorph without a grammar id",
            ),
        }
    }

    /// Index in morph order of the allomorph a failure is about, when the evidence names one.
    fn failure_position(&self, node: &TraceNode, root_index: usize, pins: &[Pin]) -> Option<usize> {
        let word = node.output.as_ref()?;
        match node.failure_reason? {
            FailureReason::RequiredStemName => {
                if node.failed_allomorph.is_none() {
                    if let TraceSource::MorphRule(rule) = node.source {
                        if let Some(m) = self.morpheme_of_rule(rule) {
                            if let Some(pos) = pins.iter().position(|p| p.morpheme == m) {
                                return Some(pos);
                            }
                        }
                    }
                }
                Some(root_index)
            }
            FailureReason::BoundRoot | FailureReason::ExcludedStemName => Some(root_index),
            _ => {
                let from_evidence = node
                    .failure_context
                    .as_ref()
                    .and_then(|c| c.evidence.as_ref())
                    .and_then(|evidence| match evidence {
                        RejectionEvidence::AllomorphBlocked { blocked, .. } => {
                            self.position_of_allomorph(*blocked, pins, word)
                        }
                        RejectionEvidence::Environments { object, .. }
                        | RejectionEvidence::CoOccurrence { object, .. } => match *object {
                            TraceObject::Allomorph(a) => self.position_of_allomorph(a, pins, word),
                            TraceObject::Morpheme(m) => self
                                .morpher
                                .allomorphs_in_morph_order(word)
                                .iter()
                                .position(|r| r.morpheme == m),
                            TraceObject::MorphRule(_) => None,
                        },
                        _ => None,
                    });
                from_evidence.or_else(|| {
                    node.failed_allomorph
                        .and_then(|a| self.position_of_allomorph(a, pins, word))
                })
            }
        }
    }

    /// The furthest-progress failing derivation; the first of equals.
    fn best_failure<'n>(
        &self,
        pinned: &[&'n TraceNode],
        pins: &[Pin],
        root_index: usize,
    ) -> Option<&'n TraceNode> {
        let mut best: Option<(&TraceNode, Progress)> = None;
        for &n in pinned {
            let key = Progress::of_reason(
                self.failure_position(n, root_index, pins),
                n.failure_reason?,
            );
            if best.is_none_or(|(_, k)| key > k) {
                best = Some((n, key));
            }
        }
        best.map(|(n, _)| n)
    }

    fn position_of_allomorph(
        &self,
        allomorph: AllomorphId,
        pins: &[Pin],
        word: &Word,
    ) -> Option<usize> {
        let seq = self.morpher.allomorphs_in_morph_order(word);
        let at = seq.iter().position(|r| r.allomorph == allomorph)?;
        (at < pins.len()).then_some(at)
    }
}

fn word_application_sequence(w: &Word) -> Vec<(u32, u32)> {
    w.applications_in_morph_order()
        .into_iter()
        .map(|m| (m.morpheme.0, m.allomorph.0))
        .collect()
}

fn stop(reason: StopReason, note: &str) -> WhyNotOutcome {
    WhyNotOutcome::Unknown(Stop {
        reason,
        note: Some(note.to_string()),
        unsegmentable_at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::why_not::StopReason;
    use pg_rules::trace::TraceSink;
    use pg_rules::word::MorphRecord;
    use std::sync::Arc;

    fn failed_node(
        sink: &TreeTraceSink,
        w: &Word,
        reason: FailureReason,
        allomorph: Option<AllomorphId>,
    ) -> TraceNode {
        let root = sink.analyze_word(w);
        let h = sink.failed(root, w, reason);
        if let Some(a) = allomorph {
            sink.set_failed_allomorph(h, a);
        }
        sink.node(h)
    }

    /// A word whose morph order is the root entry `eSal` then the suffix rule `mrSufK`.
    struct Rig {
        g: std::sync::Arc<Grammar>,
        word: Word,
        pins: Vec<Pin>,
        suffix: AllomorphId,
        other_root: AllomorphId,
    }

    fn rig() -> Rig {
        let g = load("why-not-environments.xml");
        let sal = &g.entries[entry(&g, "eSal")];
        let (root_a, root_m) = (sal.allomorphs[0].id, sal.morpheme);
        let suffix = rule_allomorph(&g, "mrSufK");
        let suffix_m = rule_morpheme(&g, "mrSufK");
        let other_root = g.entries[entry(&g, "eLos")].allomorphs[0].id;
        let mut word = word();
        word.morphs.push(MorphRecord::new(root_a, root_m, 0));
        word.morphs.push(MorphRecord::new(suffix, suffix_m, 1));
        let pins = vec![
            Pin {
                morpheme: root_m,
                allomorphs: Vec::new(),
            },
            Pin {
                morpheme: suffix_m,
                allomorphs: Vec::new(),
            },
        ];
        Rig {
            g: Arc::new(g),
            word,
            pins,
            suffix,
            other_root,
        }
    }

    #[test]
    fn a_failed_allomorph_without_evidence_is_placed_by_its_slot() {
        let r = rig();
        let morpher = Morpher::new(r.g.clone(), 1_000_000);
        let searcher = Searcher::new(&r.g, &morpher);
        let sink = TreeTraceSink::with_failure_context();
        let node = failed_node(
            &sink,
            &r.word,
            FailureReason::DisjunctiveAllomorph,
            Some(r.suffix),
        );
        assert!(node.failure_context.is_none());
        assert_eq!(searcher.failure_position(&node, 0, &r.pins), Some(1));
        let outcome = searcher
            .classify_pinned("salk", &[&node], &r.pins, 0)
            .unwrap();
        let WhyNotOutcome::Unknown(stop) = outcome else {
            panic!("a disjunctive failure is not named: {outcome:?}")
        };
        let note = stop.note.unwrap();
        assert!(note.contains("DisjunctiveAllomorph"), "{note}");
    }

    #[test]
    fn a_failure_that_cannot_be_placed_hides_a_failure_that_can() {
        let r = rig();
        let morpher = Morpher::new(r.g.clone(), 1_000_000);
        let searcher = Searcher::new(&r.g, &morpher);
        let sink = TreeTraceSink::with_failure_context();
        let unplaced = failed_node(
            &sink,
            &r.word,
            FailureReason::DisjunctiveAllomorph,
            Some(r.other_root),
        );
        assert_eq!(searcher.failure_position(&unplaced, 0, &r.pins), None);
        let placed = failed_node(&sink, &r.word, FailureReason::BoundRoot, None);
        let outcome = searcher
            .classify_pinned("salk", &[&placed, &unplaced], &r.pins, 0)
            .unwrap();
        let WhyNotOutcome::Unknown(stop) = outcome else {
            panic!("an unplaced failure makes the answer unknown: {outcome:?}")
        };
        assert_eq!(stop.reason, StopReason::UnclassifiedFailure);
        assert!(stop.note.unwrap().contains("cannot place"));
    }

    #[test]
    fn refused_listed_stem_guess_is_reported_and_concrete_pinning_is_unchanged() {
        use crate::why_not::{why_not, Candidate, ExpectedMorph, WhyNotRequest};

        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>WhyNotRefuseListedStem</Name>
    <PartsOfSpeech><PartOfSpeech id="posN"><Name>N</Name></PartOfSpeech></PartsOfSpeech>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprBack"><Name>back</Name></MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cL"><Representations><Representation>l</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cU"><Representations><Representation>u</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cI"><Representations><Representation>i</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cApos"><Representations><Representation>'</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="cPlus"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses>
      <FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass>
      <SegmentNaturalClass id="ncStem">
        <Name>Stem</Name>
        <Segment segment="cT" /><Segment segment="cA" /><Segment segment="cL" /><Segment segment="cU" />
      </SegmentNaturalClass>
    </NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRules="mrIn">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrIn" requiredPartsOfSpeech="posN" outputPartOfSpeech="posN">
            <Name>in_suffix</Name>
            <MorphemeId>IN</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subIn">
                <MorphologicalInput excludedMPRFeatures="mprBack">
                  <PhoneticSequence id="stem">
                    <OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny" /></OptionalSegmentSequence>
                  </PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput>
                  <CopyFromInput index="stem" />
                  <InsertSegments><PhoneticShape>+'in</PhoneticShape></InsertSegments>
                </MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="ePattern" partOfSpeech="posN">
            <Allomorphs><Allomorph id="aPattern"><PhoneticShape>[Stem]*</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>pattern</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eTalu" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs><Allomorph id="aTalu"><PhoneticShape>talu</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>TALU</MorphemeId>
            <Gloss>listed</Gloss>
          </LexicalEntry>
          <LexicalEntry id="eMixed" partOfSpeech="posN" ruleFeatures="mprBack">
            <Allomorphs>
              <Allomorph id="aMixedConcrete"><PhoneticShape>talu</PhoneticShape></Allomorph>
              <Allomorph id="aMixedPattern"><PhoneticShape>[Stem]*</PhoneticShape></Allomorph>
            </Allomorphs>
            <MorphemeId>MIXED</MorphemeId>
            <Gloss>mixed</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let g = std::sync::Arc::new(pg_grammar::load(xml).unwrap());
        let cand = |root: &str| Candidate {
            positions: vec![
                vec![ExpectedMorph::new(root)],
                vec![ExpectedMorph::new("mrIn")],
            ],
        };
        let off = crate::EngineConfig::cli()
            .with_guess(Some(true))
            .build(std::sync::Arc::clone(&g));
        let on = crate::EngineConfig::cli()
            .with_guess(Some(true))
            .with_refuse_listed_stem_guesses(true)
            .build(g);

        let accepted = why_not(
            &off,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![cand("ePattern")],
                root_index: None,
            },
        )
        .unwrap();
        assert!(matches!(
            accepted.results[0].outcome,
            WhyNotOutcome::Accepted(ref a) if a.analysis.guessed
        ));

        let refused = why_not(
            &on,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![cand("ePattern")],
                root_index: None,
            },
        )
        .unwrap();
        let WhyNotOutcome::Rejected(f) = &refused.results[0].outcome else {
            panic!("{:?}", refused.results[0].outcome);
        };
        assert_eq!(f.kind, FailureKind::ListedStemGuessRefused);
        assert_eq!(f.position, Some(0));
        assert!(f.plain.contains("talu"), "{}", f.plain);
        assert!(f.plain.contains("eTalu"), "{}", f.plain);
        assert!(f.plain.contains("aTalu"), "{}", f.plain);
        assert_eq!(
            f.object.as_ref().and_then(|o| o.id.as_deref()),
            Some("aTalu")
        );
        assert_eq!(f.morphs[0].morpheme, "eTalu");
        assert_eq!(f.morphs[0].allomorph.as_deref(), Some("aTalu"));

        let concrete_off = why_not(
            &off,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![cand("eTalu")],
                root_index: None,
            },
        )
        .unwrap();
        let concrete_on = why_not(
            &on,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![cand("eTalu")],
                root_index: None,
            },
        )
        .unwrap();
        assert_eq!(concrete_on.results[0], concrete_off.results[0]);

        let mixed_concrete_cand = Candidate {
            positions: vec![
                vec![ExpectedMorph {
                    morpheme: "eMixed".to_string(),
                    allomorph: Some("aMixedConcrete".to_string()),
                    guid: None,
                }],
                vec![ExpectedMorph::new("mrIn")],
            ],
        };
        let mixed_concrete_off = why_not(
            &off,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![mixed_concrete_cand.clone()],
                root_index: None,
            },
        )
        .unwrap();
        let mixed_concrete_on = why_not(
            &on,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![mixed_concrete_cand],
                root_index: None,
            },
        )
        .unwrap();
        assert_eq!(mixed_concrete_on.results[0], mixed_concrete_off.results[0]);
        assert!(!matches!(
            mixed_concrete_on.results[0].outcome,
            WhyNotOutcome::Rejected(ref f) if f.kind == FailureKind::ListedStemGuessRefused
        ));

        let mixed_pattern = why_not(
            &on,
            &WhyNotRequest {
                word: "talu'in",
                candidates: vec![cand("eMixed")],
                root_index: None,
            },
        )
        .unwrap();
        assert!(matches!(
            mixed_pattern.results[0].outcome,
            WhyNotOutcome::Rejected(ref f) if f.kind == FailureKind::ListedStemGuessRefused
        ));
    }
}
