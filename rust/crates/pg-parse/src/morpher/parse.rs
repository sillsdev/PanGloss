//! The parse entry points and the search they drive: segment, analyze, look up, synthesize, filter.

use super::options::{ParseOptions, ParseRun, ReadingReports, RunSink, Settle, SettleRank};
use super::outcome::{
    empty_outcome, GuessRefusalReason, ParseOutcome, RefusedListedStemGuess, WildcardReport,
};
use super::trace::{consume_parser_work, record_cut, record_stratum_cut};
use super::wildcard_order::{FloorOnly, Pair};
use super::*;
use pg_rules::replay::ReplayPolicy;
use pg_rules::stratum::AnalysisSwitches;

type ParseSelection<'a> = (
    Option<&'a dyn Fn(LexEntryId) -> bool>,
    Option<pg_rules::stratum::RuleFilter<'a>>,
    Option<Settle<'a>>,
);

impl Morpher {
    /// Parse one surface word (C# `Morpher.ParseWord`, guessRoot = false), a thin wrapper over `Self::parse_word_opts`.
    pub fn parse_word(&self, word: &str) -> ParseOutcome {
        self.parse_word_opts(word, &ParseOptions::default())
    }

    /// `Morpher.ParseWord`'s full per-call surface, including the `guessRoot` parameter; `Self::parse_word_run` with no hooks.
    pub fn parse_word_opts(&self, word: &str, opts: &ParseOptions) -> ParseOutcome {
        self.parse_word_run(word, opts, &ParseRun::default()).0
    }

    /// A stats collector sized to this parser's grammar, for `ParseRun::stats`; read `rows()`, `prune_rows()` and `gate_rows()` after the parse.
    pub fn stats_collector(&self) -> pg_rules::stats::StatsCollector {
        pg_rules::stats::StatsCollector::new(&self.g)
    }
    /// A fresh word allowance using this parser's work, time and retained-memory limits.
    pub fn word_budget(&self) -> pg_rules::stratum::WordBudget {
        pg_rules::stratum::WordBudget::new(self.work_cap)
            .with_timeout(self.word_timeout)
            .with_retained_cap(self.capture_cap)
            .with_word_cap(self.word_mem_cap)
            .with_memo_cap(self.memo_cap_bytes)
    }

    /// The one full parse entry: `Self::parse_word_opts` plus the hooks in `run`, with the per-reading reports `opts` asks for (each parallel to `structured`); every trace call here must be guarded by `trace.is_tracing()`, since `NoopSink` panics otherwise.
    pub fn parse_word_run(
        &self,
        word: &str,
        opts: &ParseOptions,
        run: &ParseRun<'_>,
    ) -> (ParseOutcome, ReadingReports) {
        let noop = NoopSink;
        let observed;
        let trace: &dyn TraceSink = match run.sink {
            Some(RunSink::Trace(trace)) => trace,
            Some(RunSink::Observer(recorder)) => {
                observed = ObservationTrace(recorder);
                &observed
            }
            None => &noop,
        };
        let selection = (run.lex_entry_filter, run.rule_filter, run.settle);
        let stats = run.stats;
        let meter = pg_cost::Meter::start();
        let fresh_budget = run.budget.is_none().then(|| self.word_budget());
        let budget = run.budget.or(fresh_budget.as_ref()).expect("word budget");
        let work_before = budget.work_steps();
        let partials = (opts.partials != 0).then(|| pg_rules::partials::enter(opts.partials));
        let (mut outcome, reports) =
            self.parse_word_unmetered(word, opts, trace, selection, stats, budget);
        outcome.cost =
            meter.map(|meter| meter.finish(outcome.work_steps.saturating_sub(work_before)));
        if let Some(scope) = partials {
            let rejections = scope.finish();
            if outcome.analyses.is_empty() {
                outcome.partials = rejections
                    .into_iter()
                    .map(crate::PartialAnalysis::from_rejection)
                    .collect();
            }
        }
        (outcome, reports)
    }

    /// The shared implementation, run without the cost meter; `Self::parse_word_run` wraps it with one.
    fn parse_word_unmetered(
        &self,
        word: &str,
        opts: &ParseOptions,
        trace: &dyn TraceSink,
        selection: ParseSelection<'_>,
        stats: Option<&pg_rules::stats::StatsCollector>,
        budget: &pg_rules::stratum::WordBudget,
    ) -> (ParseOutcome, ReadingReports) {
        let (lex_entry_filter, rule_filter, settle) = selection;
        let g = self.g.as_ref();
        let n = g.strata.len();
        if n == 0 {
            return (empty_outcome(false), ReadingReports::default());
        }
        let surface_stratum = StratumId((n - 1) as u8);
        let surface_table = &g.char_tables[g.strata[surface_stratum.0 as usize].table.0 as usize];

        let values = pg_rules::shared_values::SharedValues::default();
        let _work_scope = budget.enter();
        for _ in word.chars() {
            if !budget.analysis_unit() {
                // The word is not yet segmented, so no path exists to hang the cut on; the row itself is cut.
                if let (Some(recorder), Some(cause)) = (trace.mode().recorder(), budget.cut_cause())
                {
                    recorder.record(Decision::Cut {
                        cause,
                        stratum: surface_stratum,
                    });
                }
                let mut outcome = empty_outcome(false);
                outcome.capped = budget.capped();
                outcome.capture_capped = budget.capture_capped();
                outcome.word_mem_capped = budget.word_capped();
                outcome.memo_capped = budget.memo_capped();
                outcome.memo_overflow = budget.memo_overflow();
                outcome.timed_out = budget.timed_out();
                outcome.work_steps = budget.work_steps();
                return (outcome, ReadingReports::default());
            }
        }

        let trace_mode = trace.mode();
        let tree_tracing = trace_mode.is_tree();
        let recorder = trace_mode.recorder();
        // 1. Segment the surface word against the surface stratum's table (Morpher.cs:115).
        let shape =
            match segment_with_features(g, surface_table, word) {
                Ok(s) => s,
                Err(err) => {
                    if let Some(recorder) = recorder {
                        recorder.record(Decision::InvalidShape {
                            table: g.strata[surface_stratum.0 as usize].table,
                            spelling: word,
                        });
                    }
                    let mut outcome = empty_outcome(true);
                    outcome.invalid_shape_position = Some(
                        pg_rules::shape_feat::nfd_error_position(surface_table, word, &err),
                    );
                    outcome.capped = budget.capped();
                    outcome.capture_capped = budget.capture_capped();
                    outcome.word_mem_capped = budget.word_capped();
                    outcome.memo_capped = budget.memo_capped();
                    outcome.memo_overflow = budget.memo_overflow();
                    outcome.timed_out = budget.timed_out();
                    outcome.work_steps = budget.work_steps();
                    return (outcome, ReadingReports::default());
                }
            };
        let mut input = Word::new(shape, surface_stratum);
        input.set_collect_partials(opts.partials != 0);
        input.set_track_spans(opts.morph_spans);
        input.set_track_rules(opts.rules_fired);
        let search_cache = Mutex::new(crate::root_search_cache::RootSearchCache::new(
            pg_fst::work::active_budget(),
        ));

        // `input.trace` carries the handle through every clone, so gates below find their ancestor via `w.trace`.
        let root = if tree_tracing {
            let h = trace.analyze_word(&input);
            input.trace = Some(h);
            h
        } else {
            if let Some(recorder) = recorder {
                input.trace = recorder.advance(None);
            }
            TraceHandle::DUMMY
        };

        // PORT-CORRESPONDENCE: `AnalysisStratumRule.Apply` merges only when `MergeEquivalentAnalyses && !IsTracing`.
        let cfg = AnalyzerConfig {
            merge_equivalent: self.merge_equivalent_analyses && !tree_tracing,
            max_unapplications: 0,
            max_stem_count: self.max_stem_count,
            remove_redundant_deletion_unapplications: self.remove_redundant_deletion_unapplications,
            switches: AnalysisSwitches {
                deletion_tails: self.deletion_tails_hold(),
                ..self.switches
            },
        };
        let gate_common = !tree_tracing
            && !recorder.is_some_and(|recorder| recorder.wants_every_split())
            && !(opts.guess_root && self.guess_sources_present());
        // Closure lives here because `pg-parse` owns `RootAllomorphIndex` and `pg-rules` cannot depend on `pg-parse`.
        let compound_memos = pg_rules::stratum::CompoundMemos::new(self.compound_rows);
        let surface_max_segs = (gate_common && self.cache.min_surface_len().enabled())
            .then(|| self.cache.min_surface_len().surface_max_segs(word));
        let lookup = MorpherLookup {
            morpher: self,
            search_cache: &search_cache,
            // A trace and a recorder that explains failures see every split, and guessed roots are in no table. Other recorders and partials keep the gate, so they cost what an ordinary parse does.
            gate_heads: gate_common && self.head_gate_enabled,
            // Partials and ordinary observers keep the gate like `gate_heads`, so work steps match; recorders that observe lookup MPR failures disable it.
            gate_roots: gate_common
                && self.required_root_gate_enabled
                && !recorder.is_some_and(|recorder| recorder.wants_required_mpr_observations()),
            guess_roots_active: opts.guess_root && self.guess_sources_present(),
            surface_max_segs,
        };
        let filter: NonHeadRootFilter = &lookup;
        // One set per analysed stratum, in the order the strata ran.
        let mut results: Vec<Canonicals> = Vec::new();
        // Stratum 0 is analysed last and its outputs feed no other stratum, so a word of it that no root matches is never read again. Not where something does read such a word: a trace, the root guesser, and the alternative-yield diagnostic.
        let early_lookup = self.early_root_check_from.is_some()
            && !tree_tracing
            && !opts.guess_only
            && !(opts.guess_root && self.guess_sources_present())
            && !alt_yield::enabled();
        // Within this call the check depends only on shape and stratum, and many states of a word share a shape.
        let root_answers = std::cell::RefCell::new(crate::root_answers::RootAnswers::new(
            StratumId(0),
            pg_fst::work::active_budget(),
        ));
        let has_root = |created: &Word| self.has_root(created, lex_entry_filter, &root_answers);
        // The stratum's candidates: the surface word first, then the previous admitted stratum's outputs, which are the last set of `results`. A word's key holds its stratum and every output of a stratum carries that stratum, so a stratum's outputs never meet an earlier stratum's and each stratum's set dedups on its own.
        let census = pg_rules::branch_census::enabled();
        let census_t0 =
            census.then(|| (pg_rules::branch_census::Timer::start(), budget.work_steps()));
        for s in (0..n).rev() {
            // A rejected stratum must not reassign `inputs`: the next stratum still gets the same candidates, and the rejected one contributes nothing to `results`.
            let stratum_ref = pg_rules::stratum::RuleRef::Stratum(StratumId(s as u8));
            if rule_filter.is_some_and(|f| !f(stratum_ref)) {
                continue;
            }
            if budget.analysis_exhausted() {
                record_stratum_cut(recorder, budget, StratumId(s as u8));
                break;
            }
            let inputs = results.last();
            let mut outputs = Canonicals::default();
            for at in 0..inputs.map_or(1, Canonicals::len) {
                if budget.analysis_exhausted() {
                    record_stratum_cut(recorder, budget, StratumId(s as u8));
                    break;
                }
                if !consume_parser_work(
                    stats,
                    ParserWork::StratumTransition,
                    StratumId(s as u8),
                    Direction::Analysis,
                ) {
                    record_stratum_cut(recorder, budget, StratumId(s as u8));
                    break;
                }
                if census {
                    pg_rules::branch_census::record_transition_work(1);
                }
                let w = match inputs {
                    Some(inputs) => inputs.word(at),
                    None => input.clone(),
                };
                // `w.trace.unwrap_or(root)` is the resolved-cursor idiom used throughout; an untraced parse pays nothing since `tree_tracing` is false.
                let node_parent = w.trace.unwrap_or(root);
                let enforce = self.always_enforce_final_templates
                    || (self.prune_final_templates
                        && self.final_template_facts.default_prune_enabled()[s]);
                let partial_aware =
                    self.prune_final_templates && !self.always_enforce_final_templates;
                let reach_of = |s: usize| self.partial_aware_reach[s].filter(|_| partial_aware);
                let owe_partial_of = |s: usize| {
                    partial_aware
                        && self.can_owe_partial
                        && !self.final_template_facts.default_prune_enabled()[s]
                };
                let policy = FinalTemplateAnalysisPolicy {
                    enforce,
                    all_templates_final: self.final_template_facts.all_templates_final()[s],
                    refine: reach_of(s).is_some(),
                    partial_pos_reach: reach_of(s).unwrap_or(0),
                    clear_entry_state: s + 1 < n
                        && (reach_of(s + 1).is_some() || owe_partial_of(s + 1)),
                    owe_partial: owe_partial_of(s),
                };
                let res = pg_rules::stratum::analyze_last_stratum(
                    g,
                    StratumId(s as u8),
                    w,
                    &cfg,
                    Some(filter),
                    rule_filter,
                    Some(&self.cache),
                    budget,
                    &values,
                    Some(&compound_memos),
                    policy,
                    stats,
                    trace,
                    node_parent,
                    self.early_root_check_from
                        .filter(|_| early_lookup && s == 0)
                        .map(|from_words| pg_rules::stratum::RootGate {
                            has_root: &has_root,
                            from_words,
                        }),
                );
                assert!(
                    res.words
                        .strata()
                        .all(|stratum| stratum == StratumId(s as u8)),
                    "a stratum's output carries that stratum"
                );
                if outputs.is_empty() {
                    // The first candidate's outputs are already a deduped set in output order, so they are taken as they stand, buffer and index.
                    outputs = res.words;
                    continue;
                }
                // With stats, a word another candidate already gave adds its applied phonological rules to the held word's.
                if let Some(recorder) = recorder {
                    outputs.absorb_observed(res.words, stats.is_some(), recorder);
                } else {
                    outputs.absorb(res.words, stats.is_some());
                }
            }
            if outputs.is_empty() {
                break;
            }
            let prior_capacity = results.capacity();
            results.push(outputs);
            if results.capacity() != prior_capacity {
                pg_cost::discount_bytes(
                    results.capacity() * std::mem::size_of::<pg_fst::work::WordMemory>(),
                );
            }
        }
        if let Some((t0, work0)) = census_t0 {
            pg_rules::branch_census::record_analysis_phase(
                (budget.work_steps() - work0) as u64,
                t0.ns(),
            );
        }

        // Per analysis candidate: lexical lookup → synthesis pipeline → filter (C# `Morpher.Synthesize`).
        let mut candidates_generated: usize = 0;
        let mut matches: WordSet = WordSet::default();
        if !opts.guess_only {
            for aw in results.iter().flat_map(Canonicals::words) {
                if aw.flags.needs_partial() {
                    continue;
                }
                let aw = &aw;
                if opts.partials != 0 {
                    self.prepare_partial_seed(aw, &aw.trail);
                }
                let dispatch_ok = {
                    let _owner = stats.map(|stats| {
                        stats.time_enter(
                            pg_rules::stats::ObjectKind::RootIndex,
                            aw.stratum,
                            0,
                            pg_rules::stats::ALLOMORPH_NONE,
                            pg_rules::stats::Direction::Analysis,
                        )
                    });
                    pg_fst::work::consume()
                };
                if !dispatch_ok {
                    record_cut(recorder, budget, aw);
                    break;
                }
                // `HC_ALT_YIELD=1`: this canonical's stashed alternatives count (docs/research/alt-yield.md).
                alt_yield::record_canonical(aw.alternatives.len());
                let census_node = census.then(|| {
                    (
                        pg_rules::branch_census::node(aw),
                        pg_rules::branch_census::Timer::start(),
                        budget.work_steps(),
                    )
                });
                let looked_up = self.lexical_lookup_filtered(
                    aw,
                    lex_entry_filter,
                    trace,
                    trace_mode,
                    root,
                    stats,
                    &search_cache,
                    budget,
                );
                if looked_up.is_empty() {
                    self.record_no_root(stats, aw);
                }
                let census_syn = census_node.map(|(node, t0, work0)| {
                    pg_rules::branch_census::charge_lookup(
                        node,
                        aw.stratum,
                        &aw.shape,
                        !looked_up.is_empty(),
                        (budget.work_steps() - work0) as u64,
                        t0.ns(),
                    );
                    (
                        node,
                        pg_rules::branch_census::Timer::start(),
                        budget.work_steps(),
                    )
                });
                let mut aw_matched = false;
                let equiv_mode =
                    self.equiv_root_mode(tree_tracing, recorder, lex_entry_filter, stats);
                for syn_word in looked_up {
                    // Charge nothing to the primary budget when observing a non-canonical equivalent root.
                    let _free = (equiv_mode == lookup::EquivRootMode::ObserveSuspended
                        && syn_word.root_allomorph.is_some_and(|allo| {
                            self.cache.facts().equiv_root_canonical(allo).is_some()
                        }))
                    .then(|| ReplayPolicy::Counted.suspend())
                    .flatten();
                    if !consume_parser_work(
                        stats,
                        ParserWork::CandidateExpansion,
                        syn_word.stratum,
                        Direction::Synthesis,
                    ) {
                        record_cut(recorder, budget, &syn_word);
                        break;
                    }
                    // Recovers the shape-equivalent candidates `merge_equivalent` folded away; skipping this loses real analyses whenever merging is on (the default).
                    let expanded = recorder.map_or_else(
                        || syn_word.expand_alternatives(),
                        |recorder| syn_word.expand_alternatives_observed(recorder),
                    );
                    alt_yield::record_expansion(expanded.len());
                    for alt in expanded {
                        if opts.partials != 0 {
                            self.prepare_partial_seed(aw, &alt.trail);
                        }
                        if !consume_parser_work(
                            stats,
                            ParserWork::CandidateExpansion,
                            alt.stratum,
                            Direction::Synthesis,
                        ) {
                            record_cut(recorder, budget, &alt);
                            break;
                        }
                        if !tree_tracing
                            && surface_max_segs.is_some_and(|cap| {
                                self.cache.min_surface_len().exceeds_candidate(&alt, cap)
                            })
                        {
                            if let Some(recorder) = recorder {
                                recorder.unobserved_terminal(&alt);
                            }
                            continue;
                        }
                        if !tree_tracing
                            && self.lookup_replay.as_ref().is_some_and(|replay| {
                                !replay.is_feasible(
                                    g,
                                    self.cache.facts(),
                                    self.cache.immutable_syn(),
                                    self.cache.switches().allo_req_syn_prune,
                                    &alt,
                                    stats,
                                    recorder,
                                )
                            })
                        {
                            if budget.search_stopped() {
                                record_cut(recorder, budget, &alt);
                            } else if let Some(recorder) = recorder {
                                recorder.unobserved_terminal(&alt);
                            }
                            continue;
                        }
                        let seed = recorder.map(|_| alt.clone());
                        let produced = self.synthesis_pipeline_selected_with_policy(
                            alt,
                            trace,
                            root,
                            rule_filter,
                            budget,
                            stats,
                            FinalTemplateSynthesisPolicy {
                                always_enforce: self.always_enforce_final_templates,
                            },
                            None,
                        );
                        if let Some(seed) = seed.filter(|_| produced.is_empty()) {
                            if budget.search_stopped() {
                                record_cut(recorder, budget, &seed);
                            }
                        }
                        for vw in produced {
                            if pg_fst::work::stopped() {
                                record_cut(recorder, budget, &vw);
                                break;
                            }
                            candidates_generated += 1;
                            if !self.is_word_valid_traced_with_stats(&vw, trace, root, stats) {
                                if pg_fst::work::stopped() {
                                    record_cut(recorder, budget, &vw);
                                }
                                continue;
                            }
                            if !self.is_match_traced(&vw, word, trace, root, stats) {
                                self.record_surface_mismatch(stats, &vw);
                                continue;
                            }
                            if pg_fst::work::stopped() {
                                record_cut(recorder, budget, &vw);
                                break;
                            }
                            self.commit_uses(stats, &vw);
                            if alt_yield::enabled() {
                                if let Ok(id) = AnalysisIdentity::project(
                                    &self.structured_analysis(&vw, false),
                                    g,
                                ) {
                                    alt_yield::record_identity(id);
                                }
                            }
                            aw_matched = true;
                            insert_candidate(&mut matches, vw, stats.is_some(), recorder);
                        }
                    }
                }
                if let Some((node, t0, work0)) = census_syn {
                    pg_rules::branch_census::charge_synthesis(
                        node,
                        (budget.work_steps() - work0) as u64,
                        t0.ns(),
                        aw_matched,
                    );
                }
            }
        }

        // Guess branch: only on a total miss of the normal path, only when the caller opted in, and only when a lexical pattern exists to guess from (without one C#'s `LexicalGuess` yields nothing); reuses `results.values()` with no re-analysis.
        let mut wildcard_report = WildcardReport::default();
        let mut refused_listed_stem_guesses: Vec<RefusedListedStemGuess> = Vec::new();
        let (ordered_matches, guessed): (Vec<Word>, bool) = if opts.guess_root
            && matches.is_empty()
            && self.guess_sources_present()
        {
            let mut guess_matches: Vec<Word> = Vec::new();
            let wildcards = self
                .overlay
                .as_deref()
                .map(SuppliedRootOverlay::wildcards)
                .filter(|w| !w.roots.is_empty());
            // The analysis words, fewest morphemes first when there are wildcards, so a cap leaves the likeliest readings tried.
            let mut all: Vec<(usize, Word)> = results
                .iter()
                .flat_map(Canonicals::words)
                .filter(|w| !w.flags.needs_partial())
                .map(|w| {
                    (
                        if wildcards.is_some() {
                            self.morpheme_floor(&w)
                        } else {
                            0
                        },
                        w,
                    )
                })
                .collect();
            if wildcards.is_some() {
                all.sort_by_key(|(floor, _)| *floor);
            }
            let rank: &dyn SettleRank = settle.map_or(&FloorOnly, |s| s.rank);
            let settle_count = settle.map_or(0, |s| s.count);
            // A wildcard stem is settled once its best reading scores strictly below the bound on every (analysis word, class) pair still to be tried (`SettleRank`), so nothing later outranks it and a tie is never settled. `found` holds the best score seen per stem the caller offers. It counts stems, not (stem, class) pairs: one stem in five classes is one choice to offer, and counting it five times stopped the search before any segmenting stem was tried (#1256). Once enough stems are settled, the other classes of the settled stems are still tried, so each is offered with all its classes.
            let stem_filter = wildcards.and_then(|w| w.stem_filter.as_ref());
            let mut found: std::collections::HashMap<String, f64> = Default::default();
            let mut settled_early = false;
            let mut draining = false;
            // `found` changed or the bound moved since the settled count was last taken.
            let mut settled_stale = true;
            let mut settled_bound = f64::NAN;
            let mut settled_count = 0usize;
            let mut wildcard_tried = 0usize;
            let mut hidden_tried = 0usize;
            let mut wildcard_not_tried = 0usize;
            let mut wildcard_unwritable = 0usize;
            let mut wildcard_hidden_left_out = false;
            // Wildcard syntheses are tried in the order of the score each would have with the fewest morphemes its analysis word allows (`SettleRank::score`): one lane per (analysis word, stem text) holds its classes best first under that score, and a heap merges the lanes, so the likeliest (word, class) pairs come first whichever analysis word they sit on. An analysis word's lanes are built when the bound on all its pairs reaches the heap's best.
            let mut guesses: Vec<Option<guess::WildcardGuess>> = Vec::new();
            guesses.resize_with(all.len(), || None);
            let mut touched = vec![false; all.len()];
            let mut built = 0usize;
            let mut plain_at = 0usize;
            let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<Pair>> =
                Default::default();
            // Authored guesses of an analysis word just reached, tried before its wildcard pairs.
            let mut pending: std::collections::VecDeque<(usize, Word)> = Default::default();
            let mut current_key: Option<(String, String)>;
            'words: loop {
                let mut wildcard_step: Option<bool> = None;
                let (aw_i, synthesis_word) = if let Some((aw_i, word)) = pending.pop_front() {
                    current_key = None;
                    (aw_i, word)
                } else if let Some(wild) = wildcards {
                    while let Some((floor, aw)) = all.get(built) {
                        let best = heap.peek().map(|top| top.0.score);
                        if best.is_some_and(|best| best < rank.order_bound(*floor)) {
                            break;
                        }
                        let mut guess = guess::WildcardGuess::new(
                            g,
                            &wild.roots,
                            aw,
                            word,
                            wild.hidden_stem.as_ref(),
                            trace,
                            root,
                        );
                        guess.order_classes(rank, *floor);
                        for lane in 0..guess.lanes() {
                            if let Some(score) = guess.lane_head(lane, rank, *floor) {
                                heap.push(std::cmp::Reverse(Pair {
                                    score,
                                    aw: built,
                                    lane,
                                }));
                            }
                        }
                        // An analysis word with no class to try still gets its authored guesses.
                        if (0..guess.lanes()).all(|lane| guess.lane_remaining(lane) == 0) {
                            touched[built] = true;
                            wildcard_unwritable += guess.unwritable;
                            wildcard_hidden_left_out |= guess.hidden_left_out;
                            let Some(words) = self.reach_analysis_word(
                                aw,
                                word,
                                opts,
                                wildcards,
                                (trace, root),
                                (stats, recorder, budget),
                            ) else {
                                break 'words;
                            };
                            pending.extend(words.into_iter().map(|w| (built, w)));
                        }
                        guesses[built] = Some(guess);
                        built += 1;
                        if !pending.is_empty() {
                            continue 'words;
                        }
                    }
                    let Some(top) = heap.peek().map(|top| top.0) else {
                        break;
                    };
                    if !touched[top.aw] {
                        touched[top.aw] = true;
                        let guess = guesses[top.aw].as_ref().expect("built");
                        wildcard_unwritable += guess.unwritable;
                        wildcard_hidden_left_out |= guess.hidden_left_out;
                        let Some(words) = self.reach_analysis_word(
                            &all[top.aw].1,
                            word,
                            opts,
                            wildcards,
                            (trace, root),
                            (stats, recorder, budget),
                        ) else {
                            break;
                        };
                        pending.extend(words.into_iter().map(|w| (top.aw, w)));
                        continue;
                    }
                    if settle_count > 0 && !draining && found.len() >= settle_count {
                        // The least morphemes any pair still to be tried can have.
                        let floor = heap
                            .iter()
                            .map(|pair| all[pair.0.aw].0)
                            .chain(all.get(built).map(|(floor, _)| *floor))
                            .min()
                            .unwrap_or(0);
                        let bound = rank.lower_bound(floor);
                        if settled_stale || settled_bound != bound {
                            settled_bound = bound;
                            settled_count = found.values().filter(|&&s| s < bound).count();
                            settled_stale = false;
                        }
                        if settled_count >= settle_count {
                            settled_early = true;
                            draining = true;
                        }
                    }
                    heap.pop();
                    let guess = guesses[top.aw].as_mut().expect("built");
                    if draining && !found.contains_key(guess.lane_stem(top.lane)) {
                        continue;
                    }
                    let cap = wild.max_synthesis;
                    if guess.lane_hidden(top.lane) {
                        // Stems that keep hidden segments have a budget of their own, so they never cost the visible stems their tries.
                        if hidden_tried >= cap {
                            wildcard_not_tried += guess.lane_remaining(top.lane);
                            continue;
                        }
                    } else if wildcard_tried >= cap {
                        wildcard_not_tried += guess.lane_remaining(top.lane);
                        for rest in heap.iter() {
                            let rest = rest.0;
                            wildcard_not_tried += guesses[rest.aw]
                                .as_ref()
                                .map_or(0, |gs| gs.lane_remaining(rest.lane));
                        }
                        for (_, rest) in &all[built..] {
                            wildcard_not_tried += wild
                                .roots
                                .iter()
                                .filter(|r| guess::WildcardGuess::applies(r, rest))
                                .count();
                        }
                        break 'words;
                    }
                    let Some(word) = guess.lane_next(top.lane) else {
                        continue;
                    };
                    wildcard_step = Some(guess.last_hidden);
                    current_key = guess.last.clone();
                    if let Some(score) = guess.lane_head(top.lane, rank, all[top.aw].0) {
                        debug_assert!(score >= top.score, "classes must not lower a lane's score");
                        heap.push(std::cmp::Reverse(Pair { score, ..top }));
                    }
                    (top.aw, word)
                } else {
                    // No wildcards: the analysis words in order, each one's authored guesses.
                    let Some(next) = (plain_at < all.len()).then_some(plain_at) else {
                        break;
                    };
                    plain_at += 1;
                    touched[next] = true;
                    let Some(words) = self.reach_analysis_word(
                        &all[next].1,
                        word,
                        opts,
                        wildcards,
                        (trace, root),
                        (stats, recorder, budget),
                    ) else {
                        break;
                    };
                    pending.extend(words.into_iter().map(|w| (next, w)));
                    continue;
                };
                let aw = &all[aw_i].1;
                let floor = all[aw_i].0;
                if opts.refuse_listed_stem_guesses {
                    use unicode_normalization::UnicodeNormalization;

                    let guess_text = match synthesis_word.root_runtime() {
                        Some(RuntimeRoot::Guessed(root)) => root.text.as_str(),
                        Some(RuntimeRoot::Supplied(root)) => root.lexical_spelling.as_str(),
                        None => "",
                    };
                    let listed = self.matching_listed_stem(
                        &synthesis_word.shape,
                        synthesis_word.stratum,
                        guess_text,
                    );
                    if pg_fst::work::stopped() {
                        record_cut(recorder, budget, &synthesis_word);
                        break 'words;
                    }
                    if let Some(matched) = listed {
                        if !refused_listed_stem_guesses
                            .iter()
                            .any(|r| r.guess.nfd().eq(guess_text.nfd()) && r.matched == matched)
                        {
                            refused_listed_stem_guesses.push(RefusedListedStemGuess {
                                guess: guess_text.to_owned(),
                                matched,
                                stratum: aw.stratum,
                                reason: GuessRefusalReason::MatchesListedStem,
                            });
                        }
                        continue 'words;
                    }
                }
                if let Some(hidden) = wildcard_step {
                    if hidden {
                        hidden_tried += 1;
                    } else {
                        wildcard_tried += 1;
                    }
                }
                if !consume_parser_work(
                    stats,
                    ParserWork::CandidateExpansion,
                    synthesis_word.stratum,
                    Direction::Synthesis,
                ) {
                    record_cut(recorder, budget, &synthesis_word);
                    // The rest of this analysis word is given up, and the search goes on to the next one.
                    pending.retain(|(i, _)| *i != aw_i);
                    heap.retain(|pair| pair.0.aw != aw_i);
                    continue 'words;
                }
                let expanded = recorder.map_or_else(
                    || synthesis_word.expand_alternatives(),
                    |recorder| synthesis_word.expand_alternatives_observed(recorder),
                );
                alt_yield::record_expansion(expanded.len());
                for alt in expanded {
                    if opts.partials != 0 {
                        self.prepare_partial_seed(aw, &alt.trail);
                    }
                    if !consume_parser_work(
                        stats,
                        ParserWork::CandidateExpansion,
                        alt.stratum,
                        Direction::Synthesis,
                    ) {
                        record_cut(recorder, budget, &alt);
                        break;
                    }
                    let seed = recorder.map(|_| alt.clone());
                    let produced = self.synthesis_pipeline_traced(
                        alt,
                        trace,
                        root,
                        budget,
                        stats,
                        FinalTemplateSynthesisPolicy {
                            always_enforce: self.always_enforce_final_templates,
                        },
                    );
                    if let Some(seed) = seed.filter(|_| produced.is_empty()) {
                        if budget.search_stopped() {
                            record_cut(recorder, budget, &seed);
                        }
                    }
                    for vw in produced {
                        if pg_fst::work::stopped() {
                            record_cut(recorder, budget, &vw);
                            break;
                        }
                        candidates_generated += 1;
                        if self.is_word_valid_traced_with_stats(&vw, trace, root, stats)
                            && self.is_match_traced(&vw, word, trace, root, stats)
                        {
                            if alt_yield::enabled() {
                                if let Ok(id) = AnalysisIdentity::project(
                                    &self.structured_analysis(&vw, true),
                                    g,
                                ) {
                                    alt_yield::record_identity(id);
                                }
                            }
                            if pg_fst::work::stopped() {
                                record_cut(recorder, budget, &vw);
                                break;
                            }
                            // No dedup here, unlike the normal path: a plain `Vec`, not a `WordKey`-deduped `WordSet`.
                            if let Some(settle) = settle {
                                if let Some((stem, realization_id)) = current_key
                                    .as_ref()
                                    .filter(|(stem, _)| stem_filter.is_none_or(|f| f.offers(stem)))
                                {
                                    let morpheme_ids: Vec<u32> = self
                                        .allomorphs_in_morph_order(&vw)
                                        .iter()
                                        .map(|m| m.morpheme.0)
                                        .collect();
                                    debug_assert!(
                                            morpheme_ids.len() >= floor,
                                            "a reading has fewer morphemes than its analysis word's floor"
                                        );
                                    let score =
                                        settle.rank.score(stem, realization_id, &morpheme_ids);
                                    settled_stale = true;
                                    found
                                        .entry(stem.clone())
                                        .and_modify(|best| *best = best.min(score))
                                        .or_insert(score);
                                }
                            }
                            guess_matches.push(vw);
                        } else if pg_fst::work::stopped() {
                            record_cut(recorder, budget, &vw);
                        }
                    }
                }
            }
            // Descending by morph count; a stable sort deliberately strengthens C#'s unstable `List.Sort` into deterministic tie order.
            guess_matches.sort_by_key(|w| std::cmp::Reverse(w.morphs.len()));
            let guessed = !guess_matches.is_empty();
            wildcard_report = WildcardReport {
                tried: wildcard_tried,
                not_tried: wildcard_not_tried,
                unwritable: wildcard_unwritable,
                hidden_left_out: wildcard_hidden_left_out,
                settled_early,
            };
            (guess_matches, guessed)
        } else {
            let mut out = matches.into_vec();
            if self.equiv_root_mode(tree_tracing, recorder, lex_entry_filter, stats)
                == lookup::EquivRootMode::Merge
            {
                self.expand_equiv_roots(&mut out);
            }
            (out, false)
        };

        // Both `analyses` and `structured` follow `ordered_matches`: deterministic first-seen order (C# `HashSet<Word>` semantics at MaxDegreeOfParallelism 1; its parallel path has no defined order), or descending morph count for guesses (#64).
        let mut analyses: Vec<(String, String)> = Vec::with_capacity(ordered_matches.len());
        let mut structured: Vec<WordAnalysis> = Vec::with_capacity(ordered_matches.len());
        for (output, w) in ordered_matches.iter().enumerate() {
            let analysis = (self.morpheme_join(w), self.surface_of(w));
            if let Some(recorder) = recorder {
                recorder.accepted(w, output, &analysis.1);
            }
            analyses.push(analysis);
            structured.push(self.structured_analysis(w, guessed));
        }
        let spans: Vec<Option<ParseSpans>> = if opts.morph_spans {
            ordered_matches
                .iter()
                .zip(&structured)
                .map(|(w, analysis)| self.parse_spans(w, analysis))
                .collect()
        } else {
            Vec::new()
        };
        let rules_fired: Vec<Vec<FiredRule>> = if opts.rules_fired {
            ordered_matches
                .iter()
                .map(|w| w.fired_rules().to_vec())
                .collect()
        } else {
            Vec::new()
        };
        let reports = ReadingReports { spans, rules_fired };

        search_cache.lock().expect("root cache poisoned").finish();
        let outcome = ParseOutcome {
            partials: Vec::new(),
            analyses,
            structured,
            capped: budget.capped() || budget.depth_capped(),
            capture_capped: budget.capture_capped(),
            word_mem_capped: budget.word_capped(),
            depth_capped: budget.depth_capped(),
            memo_capped: budget.memo_capped(),
            memo_overflow: budget.memo_overflow(),
            invalid_shape: false,
            invalid_shape_position: None,
            work_steps: budget.work_steps(),
            timed_out: budget.timed_out(),
            guessed,
            candidates_generated,
            cost: None,
            wildcard: wildcard_report,
            refused_listed_stem_guesses,
        };
        (outcome, reports)
    }

    // Replays each accepted canonical reading for its skipped functionally equivalent root allomorphs.
    fn expand_equiv_roots(&self, words: &mut Vec<Word>) {
        let facts = self.cache.facts();
        let g = self.g.as_ref();
        let mut extras = Vec::new();
        for w in words.iter() {
            let Some(canon) = w.root_allomorph else {
                continue;
            };
            let members = facts.equiv_root_members(canon);
            if members.is_empty() {
                continue;
            }
            for &eq_allo in members {
                let AllomorphOwner::Root(eq_le, _) = g.allomorph_owners[eq_allo.0 as usize] else {
                    continue;
                };
                let eq_morpheme = g.entries[eq_le.0 as usize].morpheme;
                let mut cloned = w.clone();
                cloned.root_allomorph = Some(eq_allo);
                for m in &mut cloned.morphs {
                    if m.allomorph == canon && m.application == 0 && m.runtime_root.is_none() {
                        m.allomorph = eq_allo;
                        m.morpheme = eq_morpheme;
                    }
                }
                extras.push(cloned);
            }
        }
        words.extend(extras);
    }
}

#[cfg(test)]
mod partial_tests;
#[cfg(test)]
mod run_tests;
