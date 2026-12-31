//! Root lookup: the root-allomorph search and the lexical lookup of an analysis word's candidate roots.

use std::sync::Mutex;

use super::*;

/// How lexical lookup and synthesis handle functionally equivalent single-allomorph roots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EquivRootMode {
    /// Collapse non-canonical equivalent roots during lookup and expand accepted readings post-synthesis.
    Merge,
    /// Visit non-canonical equivalent roots for a recorder while suspending their extra work so steps match `Merge`.
    ObserveSuspended,
    /// Visit every root normally (tree trace, stats, filter, overlay, or alternative-yield census).
    Off,
}

impl Morpher {
    pub(super) fn search_roots(
        &self,
        stratum: StratumId,
        shape: &pg_shape::Shape,
        stats: Option<&pg_rules::stats::StatsCollector>,
        search_cache: &Mutex<crate::root_search_cache::RootSearchCache>,
    ) -> Vec<ResolvedRoot> {
        let mut roots = Vec::new();
        {
            let _root_index_time = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::RootIndex,
                    stratum,
                    0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            let cached = search_cache
                .lock()
                .expect("root cache poisoned")
                .get(stratum, shape);
            let raw = if let Some(cached) = cached {
                cached
            } else {
                let budget = pg_fst::work::active_budget();
                let before = budget.as_ref().map_or(0, |b| b.used());
                let raw = self.root_index.search(&self.g, stratum, shape);
                let search_work = budget.as_ref().map_or(0, |b| b.used() - before);
                search_cache.lock().expect("root cache poisoned").insert(
                    stratum,
                    shape,
                    &raw,
                    search_work,
                );
                raw
            };
            for (allo, entry) in raw {
                let authored_id = &self.g.entries[entry.0 as usize].authored_id;
                if !self
                    .overlay
                    .as_ref()
                    .is_some_and(|overlay| overlay.suppresses(authored_id))
                {
                    roots.push(ResolvedRoot::Grammar(allo, entry));
                }
            }
        }
        if let Some(overlay) = &self.overlay {
            if let Some(stats) = stats {
                stats.record_overlay_attempt(stratum, OverlayPhase::Search, shape.len() as u64);
            }
            let _overlay_time =
                stats.map(|stats| stats.time_overlay(stratum, OverlayPhase::Search));
            roots.extend(
                overlay
                    .search(&self.g, stratum, shape)
                    .into_iter()
                    .map(ResolvedRoot::Supplied),
            );
        }
        roots
    }

    // Ordinary observers and partials keep merging so work steps match ordinary parses, mirroring `gate_heads`/`gate_roots`.
    pub(super) fn equiv_root_mode(
        &self,
        tree_tracing: bool,
        recorder: Option<&dyn pg_rules::observations::Recorder>,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        stats: Option<&pg_rules::stats::StatsCollector>,
    ) -> EquivRootMode {
        if tree_tracing
            || lex_entry_filter.is_some()
            || stats.is_some()
            || self.overlay.is_some()
            || alt_yield::enabled()
        {
            EquivRootMode::Off
        } else if recorder
            .is_some_and(|r| r.wants_every_split() || r.wants_required_mpr_observations())
        {
            EquivRootMode::ObserveSuspended
        } else {
            EquivRootMode::Merge
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lexical_lookup_filtered(
        &self,
        aw: &Word,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        trace: &dyn TraceSink,
        trace_mode: pg_rules::trace::TraceMode<'_>,
        parent: TraceHandle,
        stats: Option<&pg_rules::stats::StatsCollector>,
        search_cache: &Mutex<crate::root_search_cache::RootSearchCache>,
        budget: &pg_rules::stratum::WordBudget,
    ) -> Vec<Word> {
        let node_parent = aw.trace.unwrap_or(parent);
        let (lookup, recorder) = match trace_mode {
            pg_rules::trace::TraceMode::Tree => (
                Some(trace.lexical_lookup(node_parent, aw.stratum, aw)),
                None,
            ),
            pg_rules::trace::TraceMode::Observe(recorder) => (None, Some(recorder)),
            pg_rules::trace::TraceMode::Off => (None, None),
        };
        let g = self.g.as_ref();
        if let Some(stats) = stats {
            stats.record_root_index_attempt(aw.stratum, aw.shape.len() as u64);
        }
        let matched = self.search_roots(aw.stratum, &aw.shape, stats, search_cache);
        let no_matches = matched.is_empty();
        if aw.collect_partials() && no_matches {
            pg_rules::partials::record(
                pg_rules::partials::FailureKind::NoRoot,
                pg_rules::partials::RejectingObject::Stratum(aw.stratum),
            );
        }
        let equiv_mode = self.equiv_root_mode(lookup.is_some(), recorder, lex_entry_filter, stats);
        let mut out = Vec::new();
        // C# `SearchRootAllomorphs(..).Distinct()`: a matched allomorph is proposed once.
        let mut seen: Vec<(LexEntryId, pg_grammar_model::model::AllomorphId)> = Vec::new();
        for root in &matched {
            let _owner = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::RootIndex,
                    aw.stratum,
                    0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            if !pg_fst::work::consume() {
                break;
            }
            let ResolvedRoot::Grammar(matched_allo, le) = root else {
                continue;
            };
            let is_equiv_member = self
                .cache
                .facts()
                .equiv_root_canonical(*matched_allo)
                .is_some();
            if equiv_mode == EquivRootMode::Merge && is_equiv_member {
                continue;
            }
            // Charge nothing to the primary budget when observing a non-canonical equivalent root.
            let _free = (equiv_mode == EquivRootMode::ObserveSuspended && is_equiv_member)
                .then(pg_fst::work::active_budget)
                .flatten()
                .map(|budget| budget.suspend_counted());
            let le = *le;
            if lex_entry_filter.is_some_and(|f| !f(le)) {
                continue;
            }
            if seen.contains(&(le, *matched_allo)) {
                continue;
            }
            seen.push((le, *matched_allo));
            let entry = &g.entries[le.0 as usize];
            let Some((allo_idx, allo)) = entry
                .allomorphs
                .iter()
                .enumerate()
                .find(|(_, a)| a.id == *matched_allo)
            else {
                continue;
            };
            let _entry_owner = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::LexEntry,
                    aw.stratum,
                    le.0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            if !pg_fst::work::consume() {
                break;
            }
            let _time_lex = stats.map(|stats| {
                stats.time_enter(
                    pg_rules::stats::ObjectKind::LexEntry,
                    aw.stratum,
                    le.0,
                    allo_idx as u32 + 1,
                    pg_rules::stats::Direction::Analysis,
                )
            });
            if !pg_fst::work::consume() {
                break;
            }
            // Lookup fails when the root is not applicable to the input (stratum or syntactic features): no synthesis is attempted.
            let root_stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
            if !root_applies(root_stratum, g.fs_interner.get(entry.syn_fs), aw) {
                if aw.collect_partials() {
                    pg_rules::partials::record(
                        pg_rules::partials::FailureKind::RootGate,
                        pg_rules::partials::RejectingObject::Root(le),
                    );
                }
                if lookup.is_some() {
                    let mut trace_word = aw.clone_without_alternatives();
                    self.set_root_allomorph(&mut trace_word, le, allo.id, &allo.shape.text);
                    // The Failed trace follows a SynthesizeWord trace, as in C#.
                    let synthesis = trace.synthesize_word(node_parent, &trace_word);
                    trace.failed(synthesis, &trace_word, FailureReason::LexicalLookupFeatures);
                } else if let Some(recorder) = recorder {
                    recorder.record_at(
                        aw,
                        Decision::LookupFeatures {
                            entry: le,
                            candidate: allo.id,
                            required: g.fs_interner.get(entry.syn_fs),
                            actual: &aw.syn_fs,
                        },
                    );
                }
                continue;
            }
            if let Some(stats) = stats {
                // +1: index 0 must not collide with the `ALLOMORPH_NONE` sentinel.
                stats.record_lex_entry_attempt(aw.stratum, le, allo_idx as u32 + 1);
            }
            // The clone drops alternatives and records `aw` as its source — the boundary `expand_alternatives` walks back from.
            let mut nw = aw.clone_without_alternatives();
            nw.source = Some(Rc::new(aw.clone()));
            self.set_root_allomorph(&mut nw, le, allo.id, &allo.shape.text);
            if let Some(recorder) = recorder {
                nw.trace = recorder.advance(aw.trace);
            }
            out.push(nw);
        }
        for root in matched {
            let _owner = stats.map(|stats| match &root {
                ResolvedRoot::Supplied(_) => {
                    stats.time_overlay(aw.stratum, OverlayPhase::Materialize)
                }
                ResolvedRoot::Grammar(..) => stats.time_enter(
                    pg_rules::stats::ObjectKind::RootIndex,
                    aw.stratum,
                    0,
                    pg_rules::stats::ALLOMORPH_NONE,
                    pg_rules::stats::Direction::Analysis,
                ),
            });
            if !pg_fst::work::consume() {
                break;
            }
            let ResolvedRoot::Supplied(root) = root else {
                continue;
            };
            if !root_applies(root.stratum, &root.syn_fs, aw) {
                continue;
            }
            let table = &g.char_tables[g.strata[root.stratum.0 as usize].table.0 as usize];
            let Ok(shape) = segment_with_features(g, table, &root.lexical_spelling) else {
                continue;
            };
            if let Some(stats) = stats {
                stats.record_overlay_attempt(
                    aw.stratum,
                    OverlayPhase::Materialize,
                    shape.len() as u64,
                );
            }
            let nw = supplied_word(aw, root, shape);
            out.push(nw);
        }
        if let Some(lookup) = lookup.filter(|_| trace.captures_details()) {
            trace.complete_lexical_lookup(
                lookup,
                pg_rules::trace::LookupResult {
                    mode: pg_rules::trace::LookupMode::Lexicon,
                    match_count: out.len(),
                },
            );
        }
        if let Some(recorder) = recorder {
            if !budget.search_stopped() {
                recorder.record_at(
                    aw,
                    Decision::LookupCompleted {
                        stratum: aw.stratum,
                        materialized: out.len(),
                        root: if out.len() == 1 {
                            out[0].root_allomorph
                        } else {
                            None
                        },
                        no_matches,
                    },
                );
            } else {
                record_cut(Some(recorder), budget, aw);
            }
        }
        out
    }

    /// `Word.SetRootAllomorph`: shape is re-segmented with phonological features because `RootAllomorphDef.shape` is feature-less.
    pub(super) fn set_root_allomorph(
        &self,
        w: &mut Word,
        le: LexEntryId,
        allo: pg_grammar_model::model::AllomorphId,
        text: &str,
    ) {
        let g = self.g.as_ref();
        let entry = &g.entries[le.0 as usize];
        let root_stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
        let table = &g.char_tables[g.strata[root_stratum.0 as usize].table.0 as usize];
        let root_shape = segment_with_features(g, table, text).unwrap_or_else(|_| {
            entry
                .allomorphs
                .iter()
                .find(|a| a.id == allo)
                .map(|a| a.shape.shape.clone())
                .unwrap()
        });
        w.shape = root_shape;
        w.stratum = root_stratum;
        w.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
        w.mpr = entry.mpr.clone();
        w.flags.set_is_partial(entry.is_partial());
        w.root_allomorph = Some(allo);
        // MarkMorph(shape, rootAllomorph, RootMorphID): the root is the base morph at order 0.
        w.set_root_runtime_id(None);
        w.morphs = vec![MorphRecord::new(allo, entry.morpheme, 0)];
    }

    /// Whether root lookup can find anything for `aw`, asked without spending the word's work, touching its root search cache or recording a statistic. It may answer true for a word lookup then finds nothing for, never false for one it finds a root for. Its steps are outside the work measure but bounded by the word's deadline and an allowance of their own: one root search per shape of the last stratum that something folds into once the search is large, while `answers` has room.
    pub(super) fn has_root(
        &self,
        aw: &Word,
        lex_entry_filter: Option<&dyn Fn(LexEntryId) -> bool>,
        answers: &std::cell::RefCell<crate::root_answers::RootAnswers>,
    ) -> bool {
        if self.overlay.is_some() {
            return true;
        }
        if let Some(known) = answers.borrow().get(aw.stratum, &aw.shape) {
            return known;
        }
        // Bounded by the deadline and an allowance of its own; a bound hit answers yes and keeps nothing.
        let left = answers.borrow().steps_left();
        if left == 0 {
            return true;
        }
        let deadline = pg_fst::work::active_budget().and_then(|b| b.deadline());
        let check = pg_fst::work::WorkBudget::new(left).with_deadline(deadline);
        let found = {
            let _scope = check.enter();
            self.root_index
                .search(&self.g, aw.stratum, &aw.shape)
                .into_iter()
                .any(|(_, entry)| lex_entry_filter.is_none_or(|passes| passes(entry)))
        };
        answers.borrow_mut().spend_steps(check.used());
        if check.stopped() {
            return true;
        }
        answers.borrow_mut().insert(aw.stratum, &aw.shape, found);
        found
    }

    /// `no_root`: charged to the last rule applied on `aw`'s trail, or to the stratum's root lookup when none applied.
    pub(super) fn record_no_root(
        &self,
        stats: Option<&pg_rules::stats::StatsCollector>,
        aw: &Word,
    ) {
        let Some(stats) = stats else { return };
        if let Some(Some(id)) = aw.trail.last_rule() {
            if let Some(stratum) = self.mrule_stratum(id) {
                stats.record_no_root_mrule(stratum, id);
                return;
            }
        }
        stats.record_no_root_root_index(aw.stratum);
    }

    /// `surface_mismatch`: `vw` passed validity but its rendered surface did not match the input word.
    pub(super) fn record_surface_mismatch(
        &self,
        stats: Option<&pg_rules::stats::StatsCollector>,
        vw: &Word,
    ) {
        let Some(stats) = stats else { return };
        if let Some((le, allo_idx)) = self.root_lex_entry(vw) {
            stats.record_surface_mismatch(vw.stratum, le, allo_idx);
        }
    }

    /// Commit the carried rules and root lexical entry on a surviving analysis.
    pub(super) fn commit_uses(&self, stats: Option<&pg_rules::stats::StatsCollector>, vw: &Word) {
        let Some(stats) = stats else { return };
        let mut seen: Vec<MRuleId> = Vec::new();
        for id in vw.trail.rules().iter().flatten() {
            if seen.contains(id) {
                continue;
            }
            seen.push(*id);
            if let Some(stratum) = self.mrule_stratum(*id) {
                stats.record_use_mrule(stratum, *id);
            }
        }
        let mut seen_prules = Vec::new();
        for &(stratum, id) in vw.applied_phonological_rules() {
            let applied_rule = (stratum, id);
            if seen_prules.contains(&applied_rule) {
                continue;
            }
            seen_prules.push(applied_rule);
            stats.record_use_prule(stratum, id);
        }
        if let Some((le, allo_idx)) = self.root_lex_entry(vw) {
            stats.record_use_lex_entry(vw.stratum, le, allo_idx);
        }
    }

    /// The grammar-resident `(LexEntryId, 1-based allomorph index)` behind `w.root_allomorph`, matching `Self::lexical_lookup_filtered`'s shift; `None` for a guessed or supplied root, which has no `LexEntry` row.
    fn root_lex_entry(&self, w: &Word) -> Option<(LexEntryId, u32)> {
        let id = w.root_allomorph?;
        if id == AllomorphId::GUESSED {
            return None;
        }
        match self.g.allomorph_owners[id.0 as usize] {
            AllomorphOwner::Root(le, idx) => Some((le, idx as u32 + 1)),
            AllomorphOwner::Affix(..) => None,
        }
    }

    /// The stratum owning `id`, by linear scan; stats-gated callers only, not the per-word hot path.
    fn mrule_stratum(&self, id: MRuleId) -> Option<StratumId> {
        let g = self.g.as_ref();
        for (si, sd) in g.strata.iter().enumerate() {
            if sd.mrules.contains(&id) {
                return Some(StratumId(si as u8));
            }
            for &tid in &sd.templates {
                for slot in &g.templates[tid.0 as usize].slots {
                    if slot.rules.contains(&id) {
                        return Some(StratumId(si as u8));
                    }
                }
            }
        }
        None
    }
    /// First non-pattern, non-suppressed grammar or overlay-supplied root whose concrete segment first-rep NFD form (or authored text when abstract) equals `guess_text` in case-sensitive NFD.
    pub(super) fn matching_listed_stem(
        &self,
        guess_shape: &pg_shape::Shape,
        guess_stratum: StratumId,
        guess_text: &str,
    ) -> Option<crate::MatchedListedStem> {
        use unicode_normalization::UnicodeNormalization;

        let g = self.g.as_ref();
        let guess_table = g.strata[guess_stratum.0 as usize].table;
        let guess_nfd: String = guess_text.nfd().collect();
        for s in 0..g.strata.len() {
            let stratum = StratumId(s as u8);
            let table_id = g.strata[s].table;
            let table = &g.char_tables[table_id.0 as usize];
            let resegmented;
            let query_shape = if table_id == guess_table {
                guess_shape
            } else {
                let Ok(shape) = segment_with_features(g, table, guess_text) else {
                    continue;
                };
                resegmented = shape;
                &resegmented
            };
            let query_canonical = shape_first_reps_nfd(table, query_shape);
            if let Some(overlay) = self.overlay.as_deref() {
                for root in overlay.search(g, stratum, query_shape) {
                    let root_canonical = segment_with_features(g, table, &root.lexical_spelling)
                        .ok()
                        .and_then(|shape| shape_first_reps_nfd(table, &shape));
                    let matched = match (query_canonical.as_deref(), root_canonical.as_deref()) {
                        (Some(q), Some(r)) => q == r,
                        _ => root.lexical_spelling.nfd().eq(guess_nfd.chars()),
                    };
                    if matched {
                        return Some(crate::MatchedListedStem::Supplied {
                            entry_id: root.entry_id,
                            realization_id: root.realization_id,
                        });
                    }
                }
            }
            for (allo_id, entry_id) in self.root_index.search(g, stratum, query_shape) {
                let entry = &g.entries[entry_id.0 as usize];
                if !entry.is_root_morph() {
                    continue;
                }
                if self
                    .overlay
                    .as_deref()
                    .is_some_and(|overlay| overlay.suppresses(&entry.authored_id))
                {
                    continue;
                }
                let Some(allo) = entry.allomorphs.iter().find(|a| a.id == allo_id) else {
                    continue;
                };
                if allo.is_pattern {
                    continue;
                }
                let allo_canonical = shape_first_reps_nfd(table, &allo.shape.shape);
                let matched = match (query_canonical.as_deref(), allo_canonical.as_deref()) {
                    (Some(q), Some(a)) => q == a,
                    _ => allo.shape.text.nfd().eq(guess_nfd.chars()),
                };
                if matched {
                    return Some(crate::MatchedListedStem::Grammar {
                        allomorph: allo_id,
                        entry: entry_id,
                    });
                }
            }
        }
        None
    }
}

/// Renders concrete `Segment` nodes via each char-def's own first NFD representation, bypassing feature unification so featureless stored shapes never collapse.
fn shape_first_reps_nfd(
    table: &pg_grammar_model::chardef::CharDefTable,
    shape: &pg_shape::Shape,
) -> Option<String> {
    let mut out = String::new();
    for i in 0..shape.len() {
        if shape.kind(i) != pg_shape::NodeKind::Segment {
            continue;
        }
        let cd = shape.char_def(i);
        if cd == pg_shape::NO_CHAR_DEF || (cd as usize) >= table.len() {
            return None;
        }
        let first = table
            .get(pg_grammar_model::chardef::CharDefId(cd))
            .representations_nfd()
            .first()?;
        out.push_str(first);
    }
    Some(out)
}

#[cfg(test)]
mod root_cache_tests;
#[cfg(test)]
mod tests;

/// Whether a root in `root_stratum` with `root_syn_fs` applies to `aw`: shared across grammar lookup, supplied lookup, and wildcard guessing.
pub(crate) fn root_applies(
    root_stratum: StratumId,
    root_syn_fs: &pg_featstruct::FeatureStruct,
    aw: &Word,
) -> bool {
    root_stratum == aw.stratum && pg_featstruct::is_unifiable(root_syn_fs, &aw.syn_fs)
}

/// The analysis word `aw` rerooted on the supplied `root`, whose stem is `shape`: what a real root's materialisation and a wildcard root's both produce.
pub(crate) fn supplied_word(
    aw: &Word,
    root: pg_rules::word::SuppliedRootData,
    shape: pg_shape::Shape,
) -> Word {
    // The clone drops alternatives and records `aw` as its source, the boundary `expand_alternatives` walks back from.
    let mut nw = aw.clone_without_alternatives();
    nw.source = Some(Rc::new(aw.clone()));
    nw.shape = shape;
    nw.stratum = root.stratum;
    nw.syn_fs = root.syn_fs.clone();
    nw.mpr = root.mpr.clone();
    nw.flags.set_is_partial(false);
    nw.root_allomorph = Some(AllomorphId::GUESSED);
    nw.set_root_runtime_id(Some(root.realization_id.clone()));
    nw.morphs = vec![
        MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
            .with_runtime_root(RuntimeRoot::Supplied(root)),
    ];
    nw
}
