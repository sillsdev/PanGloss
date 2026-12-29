//! Generation, `Morpher.GenerateWords`: the synthesis-only counterpart to `parse_word`, its budget and its seeds.

use super::options::{ParseOptions, ParseRun};
use super::*;
use pg_featstruct::FsId;
use pg_grammar_model::chardef::CharDefTable;

/// How a generation seed takes its morphemes.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Queueing {
    /// Outermost first, a realizational rule in its listed place with its own features.
    Outermost,
    /// The suffix side read forwards, the prefix side backwards, and a realizational rule left out.
    Earlier,
}

/// What bounds one call's seeds and how they queue.
struct SeedRun {
    timeout: Option<Duration>,
    cancel: Option<pg_fst::work::CancelFlag>,
    queueing: Queueing,
}

/// Words of a traced pass: each plain spelling with the spellings the trace shows for it.
pub(super) type TracedWords =
    std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// The deadline, cancel, and shared parse-back step budget of one generation from an analysis.
pub(super) struct AnalysisStop {
    clock: pg_fst::work::WorkBudget,
    cancel: Option<pg_fst::work::CancelFlag>,
    parse_back_remaining: Cell<usize>,
    parse_back_stop: Cell<Option<TracedStopReason>>,
}

impl AnalysisStop {
    fn new(
        clock: pg_fst::work::WorkBudget,
        cancel: Option<pg_fst::work::CancelFlag>,
        work_cap: usize,
    ) -> Self {
        Self {
            clock,
            cancel,
            parse_back_remaining: Cell::new(work_cap),
            parse_back_stop: Cell::new(None),
        }
    }

    pub(super) fn reached(&self) -> Option<TracedStopReason> {
        if self.clock.stopped() {
            if self.clock.cancelled() {
                Some(TracedStopReason::Cancelled)
            } else {
                Some(TracedStopReason::Deadline)
            }
        } else {
            self.parse_back_stop.get()
        }
    }
}

/// Shared instrumentation and hard limits for bounded synthesis across multiple derivations.
pub struct SynthesisBudget {
    work: pg_rules::stratum::WordBudget,
    candidate_cap: usize,
    candidates: Cell<usize>,
    candidates_capped: Cell<bool>,
}

impl SynthesisBudget {
    pub fn new(work_cap: usize, candidate_cap: usize, timeout: Duration) -> Self {
        Self {
            work: pg_rules::stratum::WordBudget::without_reserve(work_cap)
                .with_timeout(Some(timeout)),
            candidate_cap,
            candidates: Cell::new(0),
            candidates_capped: Cell::new(false),
        }
    }
    pub fn with_cancel(mut self, flag: Option<pg_fst::work::CancelFlag>) -> Self {
        self.work = self.work.with_cancel(flag);
        self
    }
    pub(super) fn admit_candidate(&self) -> bool {
        if self.candidates.get() >= self.candidate_cap {
            self.candidates_capped.set(true);
            return false;
        }
        self.candidates.set(self.candidates.get() + 1);
        true
    }
    pub fn work_steps(&self) -> usize {
        self.work.work_steps()
    }
    pub fn candidates(&self) -> usize {
        self.candidates.get()
    }
    pub fn work_capped(&self) -> bool {
        self.work.capped()
    }
    pub fn candidate_capped(&self) -> bool {
        self.candidates_capped.get()
    }
    pub fn timed_out(&self) -> bool {
        self.work.timed_out()
    }
    pub fn cancelled(&self) -> bool {
        self.work.cancelled()
    }
}

/// Why `Morpher::generate_words_bounded` stopped before visiting every seed chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerateWordsStopReason {
    /// The exact root/allomorph seed product is larger than the owner's finite allowance.
    SeedProductExceedsBudget { limit: usize },
    /// Lazy traversal or synthesis exhausted the shared generation allowance.
    WorkLimitReached { limit: usize },
    /// The configured per-word generation deadline expired.
    TimedOut,
}

/// Generated surfaces together with whether every authored seed chain was examined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateWordsOutcome {
    pub surfaces: Vec<String>,
    pub stop_reason: Option<GenerateWordsStopReason>,
    /// Seed choices admitted before synthesis, including root and non-head allomorph selections.
    pub seed_choices: usize,
    /// Work charged to the one generation allowance across seed selection and synthesis.
    pub work_units: usize,
}

impl std::fmt::Display for GenerateWordsStopReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SeedProductExceedsBudget { limit } => write!(
                f,
                "allomorph seed product exceeds the finite {limit}-unit generation allowance"
            ),
            Self::WorkLimitReached { limit } => {
                write!(f, "generation reached its {limit}-unit work allowance")
            }
            Self::TimedOut => write!(f, "generation reached its configured deadline"),
        }
    }
}

/// One "other morpheme" in `Morpher::generate_words`'s direct API: an entry or an affix/realizational rule, never a bare `CompoundingRule` (not a `Morpheme` in C#).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenMorpheme {
    /// A known morphological rule to unapply (`AffixProcessRule`/`RealizationalAffixProcessRule`).
    Rule(MRuleId),
    /// A bare compounding non-head root entry; its owning `CompoundingRule` is discovered by the synthesis confirmation gate, not specified here (see `Word::trail`).
    NonHead(LexEntryId),
}

/// One resolved slot of a `permute_rules` permutation: a known rule, or a specific non-head root allomorph — every allomorph of a `NonHead` entry is tried.
#[derive(Clone, Copy, Debug)]
pub(super) enum PermItem {
    Rule(MRuleId),
    NonHead(AllomorphId),
}

/// Visit `Morpher.PermuteRules`'s allomorph product lazily, preserving selector and allomorph order.
pub(super) fn visit_permute_rules(
    g: &Grammar,
    morphemes: &[GenMorpheme],
    selected: &mut Vec<PermItem>,
    visit: &mut impl FnMut(&[PermItem]) -> bool,
) -> bool {
    let Some((&morpheme, rest)) = morphemes.split_first() else {
        return visit(selected);
    };
    match morpheme {
        GenMorpheme::Rule(id) => {
            selected.push(PermItem::Rule(id));
            let keep_going = visit_permute_rules(g, rest, selected, visit);
            selected.pop();
            keep_going
        }
        GenMorpheme::NonHead(le) => {
            for allomorph in &g.entries[le.0 as usize].allomorphs {
                selected.push(PermItem::NonHead(allomorph.id));
                let keep_going = visit_permute_rules(g, rest, selected, visit);
                selected.pop();
                if !keep_going {
                    return false;
                }
            }
            true
        }
    }
}

/// Which allomorphs a generation may use: the root's, and each requested morpheme's by position. `None` admits every allomorph, which is what `Morpher.GenerateWords` does. A filter only skips seeds; a seed it admits is synthesized exactly as the unfiltered run does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllomorphFilter {
    /// Admitted root allomorphs; `None` admits all.
    pub root: Option<Vec<AllomorphId>>,
    /// Aligned with the `others` slice; a missing or `None` slot admits all. Only a `NonHead` slot is consulted.
    pub others: Vec<Option<Vec<AllomorphId>>>,
}

impl AllomorphFilter {
    pub(super) fn admits_root(&self, allomorph: AllomorphId) -> bool {
        self.root
            .as_ref()
            .is_none_or(|admitted| admitted.contains(&allomorph))
    }

    pub(super) fn admits(&self, selection: &[PermItem]) -> bool {
        selection.iter().enumerate().all(|(index, item)| {
            match (item, self.others.get(index).and_then(Option::as_ref)) {
                (PermItem::NonHead(allomorph), Some(admitted)) => admitted.contains(allomorph),
                _ => true,
            }
        })
    }
}

/// Seed product size; rules add one choice, zero stays zero, and overflow returns `None`.
pub(super) fn generation_seed_product(
    g: &Grammar,
    root: LexEntryId,
    morphemes: &[GenMorpheme],
) -> Option<usize> {
    generation_seed_product_of(g, g.entries[root.0 as usize].allomorphs.len(), morphemes)
}

/// [`generation_seed_product`] for a root with `root_choices` allomorph choices (a supplied root has one).
pub(super) fn generation_seed_product_of(
    g: &Grammar,
    root_choices: usize,
    morphemes: &[GenMorpheme],
) -> Option<usize> {
    if root_choices == 0
        || morphemes.iter().any(|morpheme| {
            matches!(morpheme, GenMorpheme::NonHead(entry) if g.entries[entry.0 as usize].allomorphs.is_empty())
        })
    {
        return Some(0);
    }

    let mut product = root_choices;
    for morpheme in morphemes {
        let choices = match morpheme {
            GenMorpheme::Rule(_) => 1,
            GenMorpheme::NonHead(entry) => g.entries[entry.0 as usize].allomorphs.len(),
        };
        product = product.checked_mul(choices)?;
    }
    Some(product)
}

/// Queues `id` on a generation seed. A realizational rule applies only with a place of its own in the trail and its own features.
pub(super) fn queue_rule(g: &Grammar, seed: &mut Word, id: MRuleId, queueing: Queueing) {
    let MorphRuleDef::Realizational(rule) = &g.mrules[id.0 as usize] else {
        seed.morphological_rule_unapplied(false, Some(id));
        return;
    };
    if queueing == Queueing::Earlier {
        seed.morphological_rule_unapplied(true, Some(id));
        return;
    }
    if let Some(fs) = pg_featstruct::unify(&seed.real_fs, g.fs_interner.get(rule.real_fs)) {
        seed.real_fs = fs;
    }
    seed.morphological_rule_unapplied(false, Some(id));
}

/// The non-root positions of a `len`-morpheme analysis on each side of its root, as `queueing` takes them. The analysis lists morphemes in surface order, so outermost first reads the suffix side backwards (sillsdev/machine#735).
fn sides(len: usize, root_idx: usize, queueing: Queueing) -> (Vec<usize>, Vec<usize>) {
    let mut left: Vec<usize> = (0..root_idx).collect();
    let mut right: Vec<usize> = (root_idx + 1..len).collect();
    match queueing {
        Queueing::Outermost => right.reverse(),
        Queueing::Earlier => left.reverse(),
    }
    (left, right)
}

/// Whether the two queueings differ for `wa`: a side holds two morphemes, or a realizational rule is named.
fn queueing_matters(g: &Grammar, wa: &WordAnalysis, root_idx: usize) -> bool {
    root_idx > 1
        || wa.morpheme_ids.len() - root_idx > 2
        || wa.morpheme_ids.iter().any(|&id| {
            matches!(resolve_morpheme(g, MorphemeId(id)), Some(MorphemeOwner::Rule(rule))
                if matches!(g.mrules[rule.0 as usize], MorphRuleDef::Realizational(_)))
        })
}

/// Which kind of `Morpheme` a grammar-tier `MorphemeId` names; `Compounding` rules are never `Morpheme`s in C#, so they don't resolve here.
pub(super) enum MorphemeOwner {
    Root(LexEntryId),
    Rule(MRuleId),
}

/// Linear scan over `entries` + `mrules`; fine for generation, a rare caller-initiated call, not the per-word hot path.
pub(super) fn resolve_morpheme(g: &Grammar, id: MorphemeId) -> Option<MorphemeOwner> {
    if let Some(idx) = g.entries.iter().position(|e| e.morpheme == id) {
        return Some(MorphemeOwner::Root(LexEntryId(idx as u32)));
    }
    for (idx, r) in g.mrules.iter().enumerate() {
        let m = match r {
            MorphRuleDef::AffixProcess(d) => Some(d.morpheme),
            MorphRuleDef::Realizational(d) => Some(d.morpheme),
            MorphRuleDef::Compounding(_) => None,
        };
        if m == Some(id) {
            return Some(MorphemeOwner::Rule(MRuleId(idx as u32)));
        }
    }
    None
}

/// `resolve_morpheme` projected to `GenMorpheme`; `None` if `id` cannot be resolved (malformed caller input).
fn resolve_other(g: &Grammar, id: MorphemeId) -> Option<GenMorpheme> {
    match resolve_morpheme(g, id)? {
        MorphemeOwner::Root(le) => Some(GenMorpheme::NonHead(le)),
        MorphemeOwner::Rule(r) => Some(GenMorpheme::Rule(r)),
    }
}

/// Visit merges lazily; `false` stops once synthesis cannot continue.
fn visit_interleavings<T: Clone>(
    left: &[T],
    right: &[T],
    acc: &mut Vec<T>,
    visit: &mut impl FnMut(&[T]) -> bool,
) -> bool {
    if left.is_empty() && right.is_empty() {
        return visit(acc);
    }
    if let Some((head, rest)) = left.split_first() {
        acc.push(head.clone());
        let keep_going = visit_interleavings(rest, right, acc, visit);
        acc.pop();
        if !keep_going {
            return false;
        }
    }
    if let Some((head, rest)) = right.split_first() {
        acc.push(head.clone());
        let keep_going = visit_interleavings(left, rest, acc, visit);
        acc.pop();
        if !keep_going {
            return false;
        }
    }
    true
}

impl Morpher {
    /// The surfaces of `Self::generate_words_bounded`, sorted (only the set is guaranteed); use that method to tell a complete result from a budget-stopped one.
    pub fn generate_words(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
    ) -> Vec<String> {
        self.generate_words_bounded(root, others, real_fs).surfaces
    }

    /// Synthesizes every selected seed chain under one allowance shared by root choices, non-head selection and the synthesis pipeline; an oversized seed product is refused before traversal.
    pub fn generate_words_bounded(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
    ) -> GenerateWordsOutcome {
        self.generate_words_bounded_filtered(root, others, real_fs, &AllomorphFilter::default())
    }

    /// `Self::generate_words_bounded` over only the seeds `filter` admits; the seed product is still the unfiltered one, so the budget check is the same.
    pub fn generate_words_bounded_filtered(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
        filter: &AllomorphFilter,
    ) -> GenerateWordsOutcome {
        let run = SeedRun {
            timeout: self.word_timeout,
            cancel: None,
            queueing: Queueing::Outermost,
        };
        self.generate_words_limited(root, others, real_fs, filter, run)
    }

    fn generate_words_limited(
        &self,
        root: LexEntryId,
        others: &[GenMorpheme],
        real_fs: FeatureStruct,
        filter: &AllomorphFilter,
        run: SeedRun,
    ) -> GenerateWordsOutcome {
        let g = self.g.as_ref();
        let n_allomorphs = g.entries[root.0 as usize].allomorphs.len();
        let limit = self.generation_cap;
        let seed_product = match generation_seed_product(g, root, others) {
            Some(seed_product) if seed_product <= limit => seed_product,
            Some(_) | None => {
                return GenerateWordsOutcome {
                    surfaces: Vec::new(),
                    stop_reason: Some(GenerateWordsStopReason::SeedProductExceedsBudget { limit }),
                    seed_choices: 0,
                    work_units: 0,
                };
            }
        };
        if seed_product == 0 {
            return GenerateWordsOutcome {
                surfaces: Vec::new(),
                stop_reason: None,
                seed_choices: 0,
                work_units: 0,
            };
        }

        let budget = pg_rules::stratum::WordBudget::without_reserve(limit)
            .with_timeout(run.timeout)
            .with_cancel(run.cancel);
        let _work_scope = budget.enter();
        let mut words: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut selected = Vec::with_capacity(others.len());
        let mut seed_choices = 0usize;
        for allo_idx in 0..n_allomorphs {
            if !filter.admits_root(g.entries[root.0 as usize].allomorphs[allo_idx].id) {
                continue;
            }
            let keep_going = visit_permute_rules(g, others, &mut selected, &mut |perm| {
                if !filter.admits(perm) {
                    return true;
                }
                if !pg_fst::work::consume() {
                    return false;
                }
                seed_choices = seed_choices.saturating_add(1);
                let seed =
                    self.build_generation_seed(root, allo_idx, perm, real_fs.clone(), run.queueing);
                let generated = self.synthesis_pipeline_selected_with_policy(
                    seed,
                    &NoopSink,
                    TraceHandle::DUMMY,
                    None,
                    &budget,
                    None,
                    FinalTemplateSynthesisPolicy {
                        always_enforce: self.always_enforce_final_templates,
                    },
                    None,
                );
                self.collect_valid_surfaces(generated, &mut words);
                !budget.capped() && !budget.timed_out()
            });
            if !keep_going {
                break;
            }
        }
        let stop_reason = if budget.timed_out() {
            Some(GenerateWordsStopReason::TimedOut)
        } else if budget.capped() {
            Some(GenerateWordsStopReason::WorkLimitReached { limit })
        } else {
            None
        };
        GenerateWordsOutcome {
            surfaces: words.into_iter().collect(),
            stop_reason,
            seed_choices,
            work_units: budget.work_steps(),
        }
    }

    /// C# `Morpher.GenerateWords(WordAnalysis)`: `Self::generate_words` over every left/right interleaving; a malformed or foreign `WordAnalysis` yields no words.
    pub fn generate_words_from_analysis(&self, wa: &WordAnalysis) -> Vec<String> {
        self.generate_words_from_analysis_bounded(wa, &crate::bounded::RunBounds::default())
            .0
    }

    /// `Self::generate_words_from_analysis` under `bounds`' deadline and cancel, saying what stopped it short; its other members do not act here.
    pub fn generate_words_from_analysis_bounded(
        &self,
        wa: &WordAnalysis,
        bounds: &crate::bounded::RunBounds,
    ) -> (Vec<String>, Option<TracedStopReason>) {
        let stop = AnalysisStop::new(
            pg_fst::work::WorkBudget::new(usize::MAX)
                .with_timeout(bounds.timeout.or(self.word_timeout))
                .with_cancel(bounds.cancel.clone()),
            bounds.cancel.clone(),
            self.work_cap,
        );
        let mut words = std::collections::BTreeSet::new();
        let mut cut = None;
        self.walk_analysis(wa, &stop, &mut words, &mut cut);
        (words.into_iter().collect(), stop.reached().or(cut))
    }

    fn walk_analysis(
        &self,
        wa: &WordAnalysis,
        stop: &AnalysisStop,
        words: &mut std::collections::BTreeSet<String>,
        cut: &mut Option<TracedStopReason>,
    ) {
        if wa.morpheme_ids.is_empty() {
            return;
        }
        if wa.root_morpheme_index < 0 || wa.root_morpheme_index as usize >= wa.morpheme_ids.len() {
            return;
        }
        if let Some(plan) = &wa.compound_plan {
            self.generate_compound_plan(wa, plan, stop, words, cut);
            return;
        }
        let root_idx = wa.root_morpheme_index as usize;
        // The earlier order goes first and alone, so a stop in the second takes none of its words.
        self.walk_orders(wa, root_idx, Queueing::Earlier, stop, words, cut);
        if !queueing_matters(&self.g, wa, root_idx) {
            return;
        }
        let mut outermost = std::collections::BTreeSet::new();
        self.walk_orders(wa, root_idx, Queueing::Outermost, stop, &mut outermost, cut);
        *words = self.settle_orders(wa, std::mem::take(words), outermost, stop);
    }

    /// The words of both orders that parse back to `wa`, when the outermost order adds any; otherwise, or when none does, `earlier`.
    fn settle_orders(
        &self,
        wa: &WordAnalysis,
        earlier: std::collections::BTreeSet<String>,
        outermost: std::collections::BTreeSet<String>,
        stop: &AnalysisStop,
    ) -> std::collections::BTreeSet<String> {
        if outermost.is_subset(&earlier) {
            return earlier;
        }
        let kept: std::collections::BTreeSet<String> = earlier
            .union(&outermost)
            .filter(|word| self.may_parse_back(word, wa, stop))
            .cloned()
            .collect();
        if kept.is_empty() {
            earlier
        } else {
            kept
        }
    }

    /// Whether `word` may parse to the morphemes and root of `wa`: `false` only after a complete parse without them.
    fn may_parse_back(&self, word: &str, wa: &WordAnalysis, stop: &AnalysisStop) -> bool {
        if stop.reached().is_some() {
            return true;
        }
        let remaining = stop.parse_back_remaining.get();
        if remaining == 0 {
            stop.parse_back_stop.set(Some(TracedStopReason::WorkLimit {
                limit: self.work_cap,
            }));
            return true;
        }
        let budget = self.bounded_word_budget(&crate::bounded::RunBounds {
            work_steps: Some(remaining),
            timeout: stop.clock.remaining(),
            cancel: stop.cancel.clone(),
            ..Default::default()
        });
        let run = ParseRun {
            budget: Some(&budget),
            ..Default::default()
        };
        let opts = ParseOptions::default().with_guess_root(wa.guessed);
        let outcome = self.parse_word_run(word, &opts, &run).0;
        stop.parse_back_remaining
            .set(remaining.saturating_sub(outcome.work_steps));
        if outcome.capped {
            stop.parse_back_stop.set(Some(TracedStopReason::WorkLimit {
                limit: self.work_cap,
            }));
        } else if outcome.word_mem_capped {
            stop.parse_back_stop
                .set(Some(TracedStopReason::MemoryLimit));
        }
        outcome.capped
            || outcome.timed_out
            || outcome.word_mem_capped
            || outcome.structured.iter().any(|found| {
                found.morpheme_ids == wa.morpheme_ids
                    && found.root_morpheme_index == wa.root_morpheme_index
            })
    }

    /// Every interleaving of the two sides as `queueing` takes them.
    fn walk_orders(
        &self,
        wa: &WordAnalysis,
        root_idx: usize,
        queueing: Queueing,
        stop: &AnalysisStop,
        words: &mut std::collections::BTreeSet<String>,
        cut: &mut Option<TracedStopReason>,
    ) {
        let g = self.g.as_ref();
        if wa
            .morpheme_roots
            .iter()
            .enumerate()
            .any(|(i, root)| i != root_idx && root.is_some())
        {
            self.generate_analysis_with_runtime_non_heads(wa, root_idx, queueing, stop, words, cut);
            return;
        }
        let (left, right) = sides(wa.morpheme_ids.len(), root_idx, queueing);
        let resolve = |i: usize| resolve_other(g, MorphemeId(wa.morpheme_ids[i]));
        let (Some(left), Some(right)) = (
            left.into_iter().map(resolve).collect::<Option<Vec<_>>>(),
            right.into_iter().map(resolve).collect::<Option<Vec<_>>>(),
        ) else {
            return;
        };

        visit_interleavings(&left, &right, &mut Vec::new(), &mut |others| {
            if stop.reached().is_some() {
                return false;
            }
            if let Some(root) = &wa.supplied_root {
                let Some(mut seed) = self.supplied_root_seed(root.to_data()) else {
                    return true;
                };
                for other in others {
                    self.queue_other_morpheme(&mut seed, *other, queueing);
                }
                self.synthesize_until(seed, stop, words, cut);
            } else {
                let Some(MorphemeOwner::Root(root_entry)) =
                    resolve_morpheme(g, MorphemeId(wa.morpheme_ids[root_idx]))
                else {
                    return true;
                };
                let run = SeedRun {
                    timeout: stop.clock.remaining(),
                    cancel: stop.cancel.clone(),
                    queueing,
                };
                let outcome = self.generate_words_limited(
                    root_entry,
                    others,
                    FeatureStruct::EMPTY,
                    &AllomorphFilter::default(),
                    run,
                );
                words.extend(outcome.surfaces);
                if let Some(reason) = outcome.stop_reason {
                    cut.get_or_insert(match reason {
                        GenerateWordsStopReason::SeedProductExceedsBudget { limit } => {
                            TracedStopReason::SeedProductExceedsBudget { limit }
                        }
                        GenerateWordsStopReason::WorkLimitReached { limit } => {
                            TracedStopReason::WorkLimit { limit }
                        }
                        GenerateWordsStopReason::TimedOut => TracedStopReason::Deadline,
                    });
                }
            }
            true
        });
    }

    /// One seed's synthesis under the generation cap and the request's `stop`.
    pub(super) fn synthesize_until(
        &self,
        seed: Word,
        stop: &AnalysisStop,
        words: &mut std::collections::BTreeSet<String>,
        cut: &mut Option<TracedStopReason>,
    ) {
        let limit = self.generation_cap;
        let budget = pg_rules::stratum::WordBudget::without_reserve(limit)
            .with_timeout(stop.clock.remaining())
            .with_cancel(stop.cancel.clone());
        let _work_scope = budget.enter();
        let generated = self.synthesis_pipeline_selected_with_policy(
            seed,
            &NoopSink,
            TraceHandle::DUMMY,
            None,
            &budget,
            None,
            FinalTemplateSynthesisPolicy {
                always_enforce: self.always_enforce_final_templates,
            },
            None,
        );
        self.collect_valid_surfaces(generated, words);
        if budget.capped() {
            cut.get_or_insert(TracedStopReason::WorkLimit { limit });
        }
    }

    /// Synthesizes one structured analysis through the rule pipeline, recording each applied phonological rule's input and output words.
    pub fn generate_words_from_analysis_traced(
        &self,
        wa: &WordAnalysis,
        trace: &TreeTraceSink,
    ) -> Result<TracedSynthesisOutcome, String> {
        if wa.morpheme_ids.is_empty()
            || wa.root_morpheme_index < 0
            || wa.root_morpheme_index as usize >= wa.morpheme_ids.len()
        {
            return Err("stored analysis has no valid root morpheme".to_string());
        }
        if let Some(plan) = &wa.compound_plan {
            return self.generate_compound_plan_traced(wa, plan, trace);
        }
        let g = self.g.as_ref();
        let root_idx = wa.root_morpheme_index as usize;
        let root_morpheme = MorphemeId(wa.morpheme_ids[root_idx]);
        let root_allomorph = wa
            .morph_occurrences
            .iter()
            .find(|occurrence| occurrence.morpheme_id == root_morpheme.0)
            .map(|occurrence| AllomorphId(occurrence.allomorph_id));
        let Some(root_allomorph) = root_allomorph else {
            return Err("stored analysis has no root allomorph occurrence".to_string());
        };
        let Some(MorphemeOwner::Root(root_entry)) = resolve_morpheme(g, root_morpheme) else {
            return Err("stored analysis root does not resolve to a lexical entry".to_string());
        };
        let Some(AllomorphOwner::Root(owner_entry, _)) =
            g.allomorph_owners.get(root_allomorph.0 as usize).copied()
        else {
            return Err(
                "stored analysis root allomorph does not resolve to a lexical entry".to_string(),
            );
        };
        if owner_entry != root_entry {
            return Err(
                "stored analysis root allomorph belongs to a different lexical entry".to_string(),
            );
        }

        let exact_other = |index: usize| -> Option<PermItem> {
            let morpheme = MorphemeId(wa.morpheme_ids[index]);
            match resolve_morpheme(g, morpheme)? {
                MorphemeOwner::Rule(rule) => Some(PermItem::Rule(rule)),
                MorphemeOwner::Root(_) => {
                    let allomorph = wa
                        .morph_occurrences
                        .iter()
                        .find(|occurrence| occurrence.morpheme_id == morpheme.0)?
                        .allomorph_id;
                    let id = AllomorphId(allomorph);
                    matches!(
                        g.allomorph_owners.get(id.0 as usize),
                        Some(AllomorphOwner::Root(_, _))
                    )
                    .then_some(PermItem::NonHead(id))
                }
            }
        };
        if (0..wa.morpheme_ids.len()).any(|i| i != root_idx && exact_other(i).is_none()) {
            return Err(
                "stored analysis has a non-root morpheme without its exact allomorph".to_string(),
            );
        }
        let root = if trace.is_tracing() {
            trace.generate_words()
        } else {
            TraceHandle::DUMMY
        };
        let mut renderer_notes = std::collections::BTreeSet::new();
        let clock = AnalysisStop::new(
            pg_fst::work::WorkBudget::new(usize::MAX).with_timeout(self.word_timeout),
            None,
            self.work_cap,
        );
        let (mut capped, mut timed_out) = (false, false);
        // Plain spelling to the trace's spellings of it, one map per order.
        let mut passes: [TracedWords; 2] = Default::default();
        let orders = [Queueing::Earlier, Queueing::Outermost];
        let wanted = 1 + usize::from(queueing_matters(g, wa, root_idx));
        for (queueing, found) in orders.into_iter().zip(&mut passes).take(wanted) {
            let budget = pg_rules::stratum::WordBudget::without_reserve(self.work_cap)
                .with_timeout(clock.clock.remaining());
            let mut permutation_count = 0usize;
            let (left, right) = sides(wa.morpheme_ids.len(), root_idx, queueing);
            let left: Vec<PermItem> = left.into_iter().filter_map(exact_other).collect();
            let right: Vec<PermItem> = right.into_iter().filter_map(exact_other).collect();
            visit_interleavings(&left, &right, &mut Vec::new(), &mut |permutation| {
                if budget.capped() || budget.timed_out() {
                    return false;
                }
                if permutation_count >= self.work_cap {
                    capped = true;
                    return false;
                }
                permutation_count = permutation_count.saturating_add(1);
                let mut seed = self.build_allomorph_seed(root_allomorph, FeatureStruct::EMPTY);
                for item in permutation {
                    match *item {
                        PermItem::Rule(id) => {
                            queue_rule(g, &mut seed, id, queueing);
                        }
                        PermItem::NonHead(allomorph) => {
                            seed.morphological_rule_unapplied(false, None);
                            seed.non_head_unapplied(
                                self.build_allomorph_seed(allomorph, FeatureStruct::EMPTY),
                            );
                        }
                    }
                }
                let generated = self.synthesis_pipeline_traced(
                    seed,
                    trace,
                    root,
                    &budget,
                    None,
                    FinalTemplateSynthesisPolicy {
                        always_enforce: self.always_enforce_final_templates,
                    },
                );
                self.collect_valid_traced_surfaces(generated, trace, found, &mut renderer_notes);
                !budget.capped() && !budget.timed_out()
            });
            capped |= budget.capped();
            timed_out |= budget.timed_out();
        }
        let [mut earlier, outermost] = passes;
        let plain = |found: &TracedWords| found.keys().cloned().collect();
        let kept = self.settle_orders(wa, plain(&earlier), plain(&outermost), &clock);
        for (word, spellings) in outermost {
            earlier.entry(word).or_default().extend(spellings);
        }
        let words: std::collections::BTreeSet<String> = kept
            .iter()
            .filter_map(|word| earlier.get(word))
            .flatten()
            .cloned()
            .collect();
        let incomplete_reason = if capped {
            Some("synthesis work cap reached")
        } else if timed_out {
            Some("synthesis timed out")
        } else {
            match clock.reached() {
                Some(TracedStopReason::WorkLimit { .. }) => Some("synthesis work cap reached"),
                Some(TracedStopReason::MemoryLimit) => Some("synthesis memory limit reached"),
                Some(TracedStopReason::Cancelled) => Some("synthesis cancelled"),
                Some(TracedStopReason::Deadline) => Some("synthesis timed out"),
                Some(_) => Some("synthesis stopped early"),
                None => None,
            }
        };
        Ok(TracedSynthesisOutcome {
            surfaces: words.into_iter().collect(),
            incomplete_reason,
            renderer_notes: renderer_notes.into_iter().collect(),
        })
    }

    /// `Self::generate_words_from_analysis` for runtime-rooted non-root slots, which have no `LexEntryId` to permute; replays the single recorded derivation instead.
    #[allow(clippy::too_many_arguments)]
    fn generate_analysis_with_runtime_non_heads(
        &self,
        wa: &WordAnalysis,
        root_idx: usize,
        queueing: Queueing,
        stop: &AnalysisStop,
        words: &mut std::collections::BTreeSet<String>,
        cut: &mut Option<TracedStopReason>,
    ) {
        let g = self.g.as_ref();
        let mut seed = if let Some(root) = wa.morpheme_roots.get(root_idx).and_then(Option::as_ref)
        {
            let Some(word) = self.supplied_root_seed(root.to_data()) else {
                return;
            };
            word
        } else {
            let Some(MorphemeOwner::Root(entry)) =
                resolve_morpheme(g, MorphemeId(wa.morpheme_ids[root_idx]))
            else {
                return;
            };
            self.build_root_seed(entry, 0, FeatureStruct::EMPTY)
        };

        let (left, right) = sides(wa.morpheme_ids.len(), root_idx, queueing);
        for i in left.into_iter().chain(right) {
            if let Some(root) = wa.morpheme_roots.get(i).and_then(Option::as_ref) {
                let Some(non_head) = self.supplied_root_seed(root.to_data()) else {
                    return;
                };
                seed.morphological_rule_unapplied(false, None);
                seed.non_head_unapplied(non_head);
            } else {
                let Some(other) = resolve_other(g, MorphemeId(wa.morpheme_ids[i])) else {
                    return;
                };
                self.queue_other_morpheme(&mut seed, other, queueing);
            }
        }
        self.synthesize_until(seed, stop, words, cut);
    }

    /// Seeds a `Word` on a runtime-supplied root (a `GUESSED` sentinel morph); `None` if segmentation fails, which callers treat as contributing nothing.
    pub(super) fn supplied_root_seed(
        &self,
        data: pg_rules::word::SuppliedRootData,
    ) -> Option<Word> {
        let g = self.g.as_ref();
        let table = &g.char_tables[g.strata[data.stratum.0 as usize].table.0 as usize];
        let shape = segment_with_features(g, table, &data.lexical_spelling).ok()?;
        let mut w = Word::new(shape, data.stratum);
        w.syn_fs = data.syn_fs.clone();
        w.mpr = data.mpr.clone();
        w.root_allomorph = Some(AllomorphId::GUESSED);
        w.set_root_runtime_id(Some(data.realization_id.clone()));
        w.morphs = vec![
            MorphRecord::new(AllomorphId::GUESSED, MorphemeId::GUESSED, 0)
                .with_runtime_root(RuntimeRoot::Supplied(data)),
        ];
        Some(w)
    }

    /// Queues one resolved "other morpheme" onto a generation seed; a non-head takes a wildcard (`None`) trail slot so synthesis discovers its owning rule.
    fn queue_other_morpheme(&self, seed: &mut Word, other: GenMorpheme, queueing: Queueing) {
        match other {
            GenMorpheme::Rule(id) => {
                queue_rule(&self.g, seed, id, queueing);
            }
            GenMorpheme::NonHead(le) => {
                seed.morphological_rule_unapplied(false, None);
                seed.non_head_unapplied(self.build_root_seed(le, 0, FeatureStruct::EMPTY));
            }
        }
    }

    /// Keeps every `Self::is_word_valid` survivor's rendered surface; generation has no surface-match gate.
    fn collect_valid_surfaces(
        &self,
        generated: Vec<Word>,
        out: &mut std::collections::BTreeSet<String>,
    ) {
        for w in generated {
            if self.is_word_valid(&w) {
                out.insert(self.written_surface_of(&w));
            }
        }
    }

    pub(super) fn collect_valid_traced_surfaces(
        &self,
        generated: Vec<Word>,
        trace: &TreeTraceSink,
        out: &mut TracedWords,
        renderer_notes: &mut std::collections::BTreeSet<String>,
    ) {
        for word in generated {
            if !self.is_word_valid(&word) {
                continue;
            }
            let (surface, notes) = diagnostic_surface(&self.g, &word, trace);
            out.entry(self.written_surface_of(&word))
                .or_default()
                .insert(surface);
            renderer_notes.extend(notes);
        }
    }

    /// The seed `Word` for one `visit_permute_rules` selection: the root at `allo_idx` with each selected rule or non-head allomorph queued, in selector order.
    pub(super) fn build_generation_seed(
        &self,
        root: LexEntryId,
        allo_idx: usize,
        perm: &[PermItem],
        real_fs: FeatureStruct,
        queueing: Queueing,
    ) -> Word {
        let seed = self.build_root_seed(root, allo_idx, real_fs);
        self.queue_generation_items(seed, perm, queueing)
    }

    /// `seed` with each selected rule or non-head queued, in selector order.
    pub(super) fn queue_generation_items(
        &self,
        mut seed: Word,
        perm: &[PermItem],
        queueing: Queueing,
    ) -> Word {
        let g = self.g.as_ref();
        for item in perm {
            match *item {
                PermItem::Rule(id) => {
                    queue_rule(g, &mut seed, id, queueing);
                }
                PermItem::NonHead(allo_id) => {
                    // The non-head gets a fresh empty realizational FS, never the outer `real_fs` this call was given.
                    seed.morphological_rule_unapplied(false, None);
                    let nh = self.build_allomorph_seed(allo_id, FeatureStruct::EMPTY);
                    seed.non_head_unapplied(nh);
                }
            }
        }
        seed
    }

    /// A fresh root-level seed `Word` at `allo_idx`; explicit (unlike `pg_rules::morph::seed_from_entry`'s always-primary allomorph) because generation tries every allomorph.
    pub(crate) fn build_root_seed(
        &self,
        le: LexEntryId,
        allo_idx: usize,
        real_fs: FeatureStruct,
    ) -> Word {
        let g = self.g.as_ref();
        let entry = &g.entries[le.0 as usize];
        let allo = &entry.allomorphs[allo_idx];
        let stratum = g.morphemes[entry.morpheme.0 as usize].stratum;
        let table = &g.char_tables[g.strata[stratum.0 as usize].table.0 as usize];
        let shape = segment_with_features(g, table, &allo.shape.text)
            .unwrap_or_else(|_| allo.shape.shape.clone());
        let mut w = Word::new(shape, stratum);
        w.syn_fs = g.fs_interner.get(entry.syn_fs).clone();
        w.mpr = entry.mpr.clone();
        w.flags.set_is_partial(entry.is_partial());
        w.root_allomorph = Some(allo.id);
        w.real_fs = real_fs;
        w.morphs = vec![MorphRecord::new(allo.id, entry.morpheme, 0)];
        w
    }

    /// `Self::build_root_seed` for an `AllomorphId` already known to be a root allomorph, resolved via `Grammar::allomorph_owners`.
    pub(super) fn build_allomorph_seed(
        &self,
        allo_id: AllomorphId,
        real_fs: FeatureStruct,
    ) -> Word {
        let g = self.g.as_ref();
        let AllomorphOwner::Root(le, idx) = g.allomorph_owners[allo_id.0 as usize] else {
            unreachable!(
                "PermItem::NonHead is only ever built from a root allomorph (permute_rules)"
            )
        };
        self.build_root_seed(le, idx as usize, real_fs)
    }

    /// `Self::surface_of`'s sibling for generation output: the plain first-matching-representation renderer, not the bracket-alternation one.
    pub(crate) fn generated_surface_of(&self, w: &Word) -> String {
        let g = self.g.as_ref();
        let table = &g.char_tables[g.strata[w.stratum.0 as usize].table.0 as usize];
        surface::to_plain_string(table, &w.shape, false)
    }

    /// The table generated words are written with: the surface stratum's, as C# `GenerateWords` uses, whatever stratum a word stopped in.
    pub(super) fn surface_table(&self) -> &CharDefTable {
        let g = self.g.as_ref();
        let surface = g.strata.last().expect("a word has a stratum");
        &g.char_tables[surface.table.0 as usize]
    }

    /// A generated word's spelling.
    pub(super) fn written_surface_of(&self, w: &Word) -> String {
        surface::to_plain_string(self.surface_table(), &w.shape, false)
    }

    /// Applies `stratum`'s ordered phonological rules to `surface_nfd` under `budget`, returning plain surface text when complete.
    pub fn apply_phonological_stratum_bounded(
        &self,
        stratum: StratumId,
        surface_nfd: &str,
        mpr: &MprSet,
        budget: &SynthesisBudget,
    ) -> Option<String> {
        let g = self.g.as_ref();
        let sd = g.strata.get(stratum.0 as usize)?;
        if sd.prules.is_empty() {
            return None;
        }
        let table = &g.char_tables[sd.table.0 as usize];
        let shape = segment_with_features(g, table, surface_nfd).ok()?;
        let mut word = Word::new(shape, stratum);
        word.mpr = mpr.clone();
        let sink = NoopSink;
        let outcome =
            pg_rules::stratum::phonological_stratum::synthesize_phonological_stratum_traced(
                g,
                stratum,
                word,
                &self.cache,
                &budget.work,
                None,
                &sink,
                TraceHandle::DUMMY,
            );
        if outcome.capped || outcome.timed_out {
            return None;
        }
        let out = outcome.output?;
        Some(surface::to_plain_string(table, &out.shape, false))
    }

    /// Synthesizes one official `(entry, allo_idx)` root with `rules` queued outermost-first under `budget`, returning valid rendered surface strings.
    pub fn synthesize_official_root_bounded(
        &self,
        entry: LexEntryId,
        allo_idx: usize,
        rules: &[MRuleId],
        budget: &SynthesisBudget,
    ) -> Vec<String> {
        let g = self.g.as_ref();
        let Some(lex) = g.entries.get(entry.0 as usize) else {
            return Vec::new();
        };
        if allo_idx >= lex.allomorphs.len() {
            return Vec::new();
        }
        let mut word = self.build_root_seed(entry, allo_idx, FeatureStruct::EMPTY);
        for &rule in rules {
            if rule.0 as usize >= g.mrules.len() {
                return Vec::new();
            }
            queue_rule(g, &mut word, rule, Queueing::Outermost);
        }
        let sink = NoopSink;
        let generated = self.synthesis_pipeline_selected(
            word,
            &sink,
            TraceHandle::DUMMY,
            None,
            &budget.work,
            None,
            Some(budget),
        );
        let mut out = std::collections::BTreeSet::new();
        self.collect_valid_surfaces(generated, &mut out);
        out.into_iter().collect()
    }

    /// Synthesizes a supplied root using an already-resolved `FeatureStruct` (no `fs_interner` mutation needed).
    pub fn synthesize_supplied_stem_bounded(
        &self,
        shape_text: &str,
        syn_fs: &FeatureStruct,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
        budget: &SynthesisBudget,
    ) -> Vec<String> {
        let g = self.g.as_ref();
        if stratum.0 as usize >= g.strata.len() {
            return Vec::new();
        }
        let realization_id = format!("predict:{shape_text}");
        let supplied = pg_rules::word::SuppliedRootData {
            entry_id: realization_id.clone(),
            realization_id,
            authority: pg_rules::word::SuppliedAuthorityData::Supplied,
            lexical_spelling: shape_text.to_string(),
            gloss: String::new(),
            syn_fs: syn_fs.clone(),
            mpr: mpr.clone(),
            stratum,
        };
        let Some(mut word) = self.supplied_root_seed(supplied) else {
            return Vec::new();
        };
        for &rule in rules {
            if rule.0 as usize >= g.mrules.len() {
                return Vec::new();
            }
            queue_rule(g, &mut word, rule, Queueing::Outermost);
        }
        let sink = NoopSink;
        let generated = self.synthesis_pipeline_selected(
            word,
            &sink,
            TraceHandle::DUMMY,
            None,
            &budget.work,
            None,
            Some(budget),
        );
        let mut out = std::collections::BTreeSet::new();
        self.collect_valid_surfaces(generated, &mut out);
        out.into_iter().collect()
    }

    /// Synthesizes a supplied root whose grammatical class is resolved, replaying a whole multi-rule derivation; bounding is the caller's.
    pub fn synthesize_resolved_stem(
        &self,
        shape_text: &str,
        syn_fs: FsId,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
    ) -> Vec<String> {
        self.synthesize_resolved_stem_impl(shape_text, syn_fs, mpr, stratum, rules, None)
    }

    /// `Self::synthesize_resolved_stem` under a caller-owned `SynthesisBudget`, which reports which limit truncated the run.
    pub fn synthesize_resolved_stem_bounded(
        &self,
        shape_text: &str,
        syn_fs: FsId,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
        budget: &SynthesisBudget,
    ) -> Vec<String> {
        self.synthesize_resolved_stem_impl(shape_text, syn_fs, mpr, stratum, rules, Some(budget))
    }

    fn synthesize_resolved_stem_impl(
        &self,
        shape_text: &str,
        syn_fs: FsId,
        mpr: &MprSet,
        stratum: StratumId,
        rules: &[MRuleId],
        work_budget: Option<&SynthesisBudget>,
    ) -> Vec<String> {
        let g = self.g.as_ref();
        if stratum.0 as usize >= g.strata.len() {
            return Vec::new();
        }
        let realization_id = format!("classification:{shape_text}");
        let supplied = pg_rules::word::SuppliedRootData {
            entry_id: realization_id.clone(),
            realization_id,
            authority: pg_rules::word::SuppliedAuthorityData::Supplied,
            lexical_spelling: shape_text.to_string(),
            gloss: String::new(),
            syn_fs: g.fs_interner.get(syn_fs).clone(),
            mpr: mpr.clone(),
            stratum,
        };
        let Some(mut word) = self.supplied_root_seed(supplied) else {
            return Vec::new();
        };
        for &rule in rules {
            if rule.0 as usize >= g.mrules.len() {
                return Vec::new();
            }
            queue_rule(g, &mut word, rule, Queueing::Outermost);
        }
        let generated = if let Some(work) = work_budget {
            let sink = NoopSink;
            self.synthesis_pipeline_selected(
                word,
                &sink,
                TraceHandle::DUMMY,
                None,
                &work.work,
                None,
                Some(work),
            )
        } else {
            self.synthesis_pipeline(word)
        };
        let mut out = std::collections::BTreeSet::new();
        self.collect_valid_surfaces(generated, &mut out);
        out.into_iter().collect()
    }
}

pub(super) fn insert_candidate(
    candidates: &mut WordSet,
    candidate: Word,
    collect_stats: bool,
    recorder: Option<&dyn pg_rules::observations::Recorder>,
) {
    let key = candidate.dedup_key();
    if let Some(recorder) = recorder {
        let Some(at) = candidates.position(&key) else {
            candidates.insert_with(key, || candidate);
            return;
        };
        recorder.merged(&candidate, candidates.get(at).trace, false);
        if !collect_stats {
            return;
        }
    }
    let Some(at) = candidates.position(&key).filter(|_| collect_stats) else {
        candidates.insert_with(key, || candidate);
        return;
    };
    let stored = candidates.get_mut(at);
    for rule in candidate.applied_phonological_rules() {
        if !stored.applied_phonological_rules().contains(rule) {
            stored.applied_phonological_rules_mut().push(*rule);
        }
    }
}

/// C# `Morpher.ContainsFeature`: true if the feature is present at the top level or inside any nested feature value.
pub(super) fn contains_feature(fs: &FeatureStruct, feat: FeatId) -> bool {
    if fs.get(feat).is_some() {
        return true;
    }
    fs.entries().iter().any(|(_, v)| match v {
        FeatureValue::Complex(inner) => contains_feature(inner, feat),
        FeatureValue::Symbolic(_) => false,
    })
}
