//! The validity check on a synthesised word: the synthesis pipeline, the final match and the surface filter.

use super::*;

impl Morpher {
    /// Folds the candidate through every stratum deepest→surface, deduping by `WordKey`; the budget here is timeout-less since generation has no per-word deadline.
    pub(super) fn synthesis_pipeline(&self, syn_word: Word) -> Vec<Word> {
        let sink = NoopSink;
        let budget = pg_rules::stratum::WordBudget::without_reserve(self.generation_cap);
        self.synthesis_pipeline_selected_with_policy(
            syn_word,
            &sink,
            TraceHandle::DUMMY,
            None,
            &budget,
            None,
            FinalTemplateSynthesisPolicy {
                always_enforce: self.always_enforce_final_templates,
            },
            None,
        )
    }

    /// `Self::synthesis_pipeline`'s traced sibling; the callee reassigns each word's trace cursor per rule so a multi-rule synthesis renders as a followable sequence.
    pub(super) fn synthesis_pipeline_traced(
        &self,
        syn_word: Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        budget: &pg_rules::stratum::WordBudget,
        stats: Option<&pg_rules::stats::StatsCollector>,
        policy: FinalTemplateSynthesisPolicy,
    ) -> Vec<Word> {
        self.synthesis_pipeline_selected_with_policy(
            syn_word, trace, parent, None, budget, stats, policy, None,
        )
    }

    /// `Self::synthesis_pipeline_traced`'s selector-restricted sibling; a rejected stratum passes the word through unchanged, and confirmation consumes the independent work allowance.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn synthesis_pipeline_selected(
        &self,
        syn_word: Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
        budget: &pg_rules::stratum::WordBudget,
        stats: Option<&pg_rules::stats::StatsCollector>,
        work_budget: Option<&SynthesisBudget>,
    ) -> Vec<Word> {
        self.synthesis_pipeline_selected_with_policy(
            syn_word,
            trace,
            parent,
            rule_filter,
            budget,
            stats,
            FinalTemplateSynthesisPolicy {
                always_enforce: self.always_enforce_final_templates,
            },
            work_budget,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn synthesis_pipeline_selected_with_policy(
        &self,
        syn_word: Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        rule_filter: Option<pg_rules::stratum::RuleFilter>,
        budget: &pg_rules::stratum::WordBudget,
        stats: Option<&pg_rules::stats::StatsCollector>,
        policy: FinalTemplateSynthesisPolicy,
        work_budget: Option<&SynthesisBudget>,
    ) -> Vec<Word> {
        let _work_scope = budget.enter();
        let g = self.g.as_ref();
        let n = g.strata.len();
        let mut cur: WordSet = WordSet::default();
        cur.insert(syn_word);
        let recorder = trace.mode().recorder();
        for s in 0..n {
            if cur.is_empty() {
                break; // PipelineRuleCascade stops once the working set empties (cs:20).
            }
            let stratum_ref = pg_rules::stratum::RuleRef::Stratum(StratumId(s as u8));
            let admitted = rule_filter.is_none_or(|f| f(stratum_ref));
            let mut next: WordSet = WordSet::default();
            for w in cur.iter() {
                if !consume_parser_work(
                    stats,
                    ParserWork::StratumTransition,
                    StratumId(s as u8),
                    Direction::Synthesis,
                ) {
                    record_cut(recorder, budget, w);
                    break;
                }
                if !admitted {
                    // SynthesisStratumRule.cs:51: `return input.ToEnumerable();` — pass through.
                    next.insert_with(w.dedup_key(), || w.clone());
                    continue;
                }
                let node_parent = w.trace.unwrap_or(parent);
                for o in pg_rules::stratum::synthesize_stratum_traced_with_policy(
                    g,
                    StratumId(s as u8),
                    w.clone(),
                    &self.cache,
                    budget,
                    policy,
                    rule_filter,
                    stats,
                    trace,
                    node_parent,
                ) {
                    if work_budget.is_some_and(|budget| !budget.admit_candidate()) {
                        if let Some(recorder) = recorder {
                            recorder.record_terminal(
                                &o,
                                Decision::Cut {
                                    cause: pg_rules::observations::CutCause::PathCap,
                                    stratum: o.stratum,
                                },
                            );
                        }
                        return Vec::new();
                    }
                    if let Some(recorder) = recorder {
                        insert_candidate(&mut next, o, false, Some(recorder));
                    } else {
                        next.insert(o);
                    }
                }
            }
            cur = next;
        }
        cur.into_vec()
    }

    /// Mirrors C#'s `Morpher.IsWordValid`: every rule re-applied, every obligatory feature present, every allomorph passing its own gates.
    pub(super) fn is_word_valid(&self, w: &Word) -> bool {
        let sink = NoopSink;
        self.is_word_valid_traced(w, &sink, TraceHandle::DUMMY)
    }

    /// The implementation `Self::is_word_valid` also uses; owns only the two morpher-level failure clauses.
    /// Pinned by `partial_parse_is_reported_when_an_unapplied_rule_never_confirms`.
    pub(super) fn is_word_valid_traced(
        &self,
        w: &Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
    ) -> bool {
        self.is_word_valid_traced_with_stats(w, trace, parent, None)
    }

    pub(super) fn is_word_valid_traced_with_stats(
        &self,
        w: &Word,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> bool {
        let parent = w.trace.unwrap_or(parent);
        if w.mrule_app_index != -1 {
            if w.collect_partials() {
                pg_rules::partials::record_pending_rule(w.mrule_app_index as usize, w.stratum);
            }
            // partial parse — not every unapplied rule was confirmed
            let trace_mode = trace.mode();
            if trace_mode.is_tree() {
                if trace.captures_details() {
                    trace.failed_partial_parse(
                        parent,
                        w,
                        pg_rules::trace::PartialParseCause::RemainingAnalyzedRules,
                    );
                } else {
                    trace.failed(parent, w, FailureReason::PartialParse);
                }
            } else if let Some(recorder) = trace_mode.recorder() {
                recorder.record_at(
                    w,
                    Decision::RemainingAnalyzedRules {
                        stratum: w.stratum,
                        remaining: w.mrule_app_index as usize + 1,
                    },
                );
            }
            return false;
        }
        for &f in &w.obligatory {
            if !contains_feature(&w.syn_fs, f) {
                if w.collect_partials() {
                    pg_rules::partials::record(
                        pg_rules::partials::FailureKind::RootGate,
                        pg_rules::partials::RejectingObject::Stratum(w.stratum),
                    );
                }
                if let Some(recorder) = trace.mode().recorder() {
                    pg_rules::observations::record_terminal_or_cut(
                        recorder,
                        w,
                        Decision::ValidityRejected {
                            stratum: w.stratum,
                            allomorph: None,
                        },
                    );
                } else if trace.is_tracing() {
                    let event = trace.failed(parent, w, FailureReason::ObligatorySyntacticFeatures);
                    if trace.captures_failure_context() {
                        trace.set_failure_context(
                            event,
                            pg_rules::trace::FailureContext {
                                required: Some(format!("obligatory feature {f:?}")),
                                actual: Some(format!("{:?}", w.syn_fs)),
                                environment: None,
                                ..Default::default()
                            },
                        );
                    }
                }
                return false;
            }
        }
        pg_rules::validity::allomorphs_valid_cached_traced_with_stats(
            &self.g,
            w,
            &self.cache,
            trace,
            parent,
            stats,
        )
    }

    /// Mirrors C#'s `Morpher.IsMatch`; call sites `&&` this after `Self::is_word_valid_traced` in that order, which decides which `Failed` node fires.
    pub(super) fn is_match_traced(
        &self,
        w: &Word,
        word: &str,
        trace: &dyn TraceSink,
        parent: TraceHandle,
        stats: Option<&StatsCollector>,
    ) -> bool {
        let parent = w.trace.unwrap_or(parent);
        let g = self.g.as_ref();
        let n = g.strata.len();
        let surface_table = &g.char_tables[g.strata[n - 1].table.0 as usize];
        let ok = {
            let _owner = stats.map(|stats| {
                stats.time_parser(
                    ParserWork::SurfaceMatch,
                    StratumId((n - 1) as u8),
                    Direction::Synthesis,
                )
            });
            surface::is_match(surface_table, &w.shape, word)
        };
        if w.collect_partials() && !ok {
            pg_rules::partials::record(
                pg_rules::partials::FailureKind::SurfaceMismatch,
                pg_rules::partials::RejectingObject::Stratum(w.stratum),
            );
        }
        let trace_mode = trace.mode();
        if trace_mode.is_tree() {
            if ok {
                trace.successful(parent, w);
            } else {
                let event = trace.failed(parent, w, FailureReason::SurfaceFormMismatch);
                if trace.captures_failure_context() {
                    trace.set_failure_context(
                        event,
                        pg_rules::trace::FailureContext {
                            required: Some(word.to_owned()),
                            actual: Some(surface::to_regex_display(surface_table, &w.shape)),
                            environment: None,
                            ..Default::default()
                        },
                    );
                }
            }
        } else if !ok {
            if let Some(recorder) = trace_mode.recorder() {
                pg_rules::observations::record_terminal_or_cut(
                    recorder,
                    w,
                    Decision::SurfaceMismatch {
                        table: g.strata[n - 1].table,
                        requested: word,
                        morphs: &w.morphs,
                        built: &|limit| {
                            surface::to_regex_display_bounded(surface_table, &w.shape, limit)
                        },
                    },
                );
            }
        }
        ok
    }

    /// The morpheme keys of an analysis trail, in reverse unapplication order.
    pub(super) fn morpheme_ids_of(&self, rules: &[Option<MRuleId>]) -> Vec<String> {
        rules
            .iter()
            .rev()
            .flatten()
            .filter_map(|id| self.g.mrules[id.0 as usize].morpheme())
            .map(|id| self.g.morphemes[id.0 as usize].xml_key.clone())
            .collect()
    }

    pub(super) fn prepare_partial_seed(&self, aw: &Word, trail: &pg_rules::trail::Trail) {
        let rules = trail.rules();
        let ids = self.morpheme_ids_of(&rules);
        pg_rules::partials::set_seed(
            pg_rules::partials::Seed::new(
                ids,
                surface::to_plain_string(
                    &self.g.char_tables[self.g.strata[aw.stratum.0 as usize].table.0 as usize],
                    &aw.shape,
                    false,
                ),
            )
            .with_rules(rules),
        );
    }
}
