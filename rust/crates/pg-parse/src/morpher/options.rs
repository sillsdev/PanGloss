//! The per-call inputs of a parse: `ParseOptions` (plain knobs) and `ParseRun` (borrowed hooks).

use pg_grammar_model::model::LexEntryId;
use pg_rules::observations::Recorder;
use pg_rules::stats::StatsCollector;
use pg_rules::stratum::WordBudget;
use pg_rules::trace::TraceSink;

use super::FiredRule;
use super::ParseSpans;

/// Per-call parse knobs — C#'s per-call `guessRoot` parameter rather than a construction-time
/// flag, because callers toggle it per word. `#[non_exhaustive]`: future per-call knobs land here
/// instead of more `parse_word_*` method variants.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParseOptions {
    /// C#'s `guessRoot`: when true AND the normal (real-lexicon) synthesis pass returns zero
    /// results, retry via the lexical-pattern guesser.
    pub guess_root: bool,
    /// Run the lexical guesser without consulting real or supplied root lookup. Intended for
    /// orchestration after an independently confirmed total lexical miss.
    pub guess_only: bool,
    /// Maximum rejection summaries, zero (disabled) through three.
    pub partials: u8,
    /// Track morph spans through synthesis so `Morpher::parse_word_run` can place each morph on the surface.
    pub morph_spans: bool,
    /// Record each rule synthesis applies so `Morpher::parse_word_run` can name them per reading, in firing order.
    pub rules_fired: bool,
    /// When true and guessing runs, drop any candidate guessed root whose case-sensitive NFD surface form matches a non-pattern, non-suppressed grammar root allomorph or an overlay-supplied root (compared by each concrete segment's first NFD representation with boundaries omitted, or authored text when abstract), recording each refusal in `ParseOutcome::refused_listed_stem_guesses`. Off by default for HermitCrab parity.
    pub refuse_listed_stem_guesses: bool,
}

/// The opt-in per-reading reports of `Morpher::parse_word_run`; a report not asked for is an empty vector, and one asked for is parallel to `ParseOutcome::structured`.
#[derive(Clone, Debug, Default)]
pub struct ReadingReports {
    /// Each reading's morph spans (`None` where no sound span answer exists), under `ParseOptions::morph_spans`.
    pub spans: Vec<Option<ParseSpans>>,
    /// The rules that fired in each reading's derivation, in firing order, under `ParseOptions::rules_fired`.
    pub rules_fired: Vec<Vec<FiredRule>>,
}

impl ParseOptions {
    pub fn with_partials(mut self, limit: u8) -> Self {
        assert!(limit <= 3, "partials must be between zero and three");
        self.partials = limit;
        self
    }

    /// Builder-style setter for `Self::guess_root` — `#[non_exhaustive]` blocks callers outside
    /// this crate from using struct-literal syntax (even with `..Default::default()`), so this is
    /// the public construction path.
    pub fn with_guess_root(mut self, guess_root: bool) -> Self {
        self.guess_root = guess_root;
        self
    }

    pub fn with_morph_spans(mut self, morph_spans: bool) -> Self {
        self.morph_spans = morph_spans;
        self
    }

    pub fn with_rules_fired(mut self, rules_fired: bool) -> Self {
        self.rules_fired = rules_fired;
        self
    }

    pub fn with_guess_only(mut self, guess_only: bool) -> Self {
        self.guess_only = guess_only;
        if guess_only {
            self.guess_root = true;
        }
        self
    }

    pub fn with_refuse_listed_stem_guesses(mut self, refuse: bool) -> Self {
        self.refuse_listed_stem_guesses = refuse;
        self
    }
}

/// The borrowed per-call hooks of `Morpher::parse_word_run`, all optional and all absent by default.
/// They hold references, so unlike `ParseOptions` this cannot be `Copy`; a new hook is a field here,
/// not another `parse_word_*` method.
#[derive(Clone, Copy, Default)]
pub struct ParseRun<'a> {
    pub(super) sink: Option<RunSink<'a>>,
    pub(super) lex_entry_filter: Option<&'a dyn Fn(LexEntryId) -> bool>,
    pub(super) rule_filter: Option<pg_rules::stratum::RuleFilter<'a>>,
    pub(super) stats: Option<&'a StatsCollector>,
    pub(super) budget: Option<&'a WordBudget>,
    pub(super) settle: Option<Settle<'a>>,
}

/// How a wildcard guessing parse ranks the stems it finds, so it can stop once enough of them can no longer be outranked.
/// A lower score ranks first. `order` with an analysis word's morpheme floor is the order its pairs are tried in: the parser sorts each stem's classes by it, and it must be at most the score of every reading of that pair. `lower_bound(floor)` must be at most the score of every reading of every analysis word, whose readings all have at least `floor` morphemes; a stem is settled only when its score is strictly below the bound of every pair still to be tried.
pub trait SettleRank: Sync {
    /// The score of one reading of `stem` (as the engine spells it) under the wildcard root `realization_id`; `morpheme_ids` are the reading's grammar morpheme ids in surface order, as `WordAnalysis::morpheme_ids`.
    fn score(&self, stem: &str, realization_id: &str, morpheme_ids: &[u32]) -> f64;
    /// The order `stem` is tried in under the wildcard root `realization_id`, for a reading with `floor` morphemes; lower first.
    fn order(&self, stem: &str, realization_id: &str, floor: usize) -> f64;
    /// A bound no `order` of a pair whose analysis word has at least `floor` morphemes goes below.
    fn order_bound(&self, floor: usize) -> f64;
    /// A bound no reading with at least `floor` morphemes goes below.
    fn lower_bound(&self, floor: usize) -> f64;
}

/// A stop count and the order it is judged in.
#[derive(Clone, Copy)]
pub(super) struct Settle<'a> {
    pub(super) count: usize,
    pub(super) rank: &'a dyn SettleRank,
}

/// Where the search reports its steps: the legacy tree trace or a decision observer, never both.
#[derive(Clone, Copy)]
pub(super) enum RunSink<'a> {
    Trace(&'a dyn TraceSink),
    Observer(&'a dyn Recorder),
}

impl<'a> ParseRun<'a> {
    /// Emit the legacy tree trace (the root and the rule cascade's descendant nodes); replaces an observer.
    pub fn trace(mut self, trace: &'a dyn TraceSink) -> Self {
        self.sink = Some(RunSink::Trace(trace));
        self
    }

    /// Report each decision to `recorder`; replaces a tree trace.
    pub fn observer(mut self, recorder: &'a dyn Recorder) -> Self {
        self.sink = Some(RunSink::Observer(recorder));
        self
    }

    /// Restrict the search as C#'s `LexEntrySelector`/`RuleSelector` do, as per-call parameters
    /// rather than mutable parser state. `None` for either leaves that side unrestricted.
    pub fn select(
        mut self,
        lex_entry_filter: Option<&'a dyn Fn(LexEntryId) -> bool>,
        rule_filter: Option<pg_rules::stratum::RuleFilter<'a>>,
    ) -> Self {
        self.lex_entry_filter = lex_entry_filter;
        self.rule_filter = rule_filter;
        self
    }

    /// Count this parse's work into `stats` (`Morpher::stats_collector`); every other parse pays nothing for it.
    pub fn stats(mut self, stats: &'a StatsCollector) -> Self {
        self.stats = Some(stats);
        self
    }

    /// A wildcard guessing parse tries its (analysis word, class) pairs in the order of `rank`, lowest score first, and stops once `count` distinct stems can no longer be outranked: each scores strictly
    /// below the bound on every pair still to be tried, so none of those can rank above it. A tie is never settled.
    /// Only a stem the overlay's `offering` filter accepts counts. A `count` of 0 orders the pairs and never stops early. Per call, so one wildcard parser serves every `limit`.
    pub fn settle(mut self, count: usize, rank: &'a dyn SettleRank) -> Self {
        self.settle = Some(Settle { count, rank });
        self
    }

    /// Spend `budget` (`Morpher::word_budget`) instead of a fresh allowance, so several parses share one word's
    /// work, deadline and cancel flag. The outcome's work count is then cumulative within `budget`, and the
    /// caller reads `WordBudget::work_limit_reached` and `WordBudget::cancelled` from it.
    pub fn budget(mut self, budget: &'a WordBudget) -> Self {
        self.budget = Some(budget);
        self
    }
}
