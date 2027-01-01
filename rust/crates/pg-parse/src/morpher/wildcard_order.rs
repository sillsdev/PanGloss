//! The order a wildcard guessing parse tries its (analysis word, class) pairs in, and the work of reaching an analysis word.

use super::*;
use crate::guess;
use crate::morpher::options::{ParseOptions, SettleRank};
use crate::morpher::trace::{consume_parser_work, record_cut};
use pg_rules::observations::Recorder;
use pg_rules::stats::{Direction, ParserWork};

/// One lane's next pair: its score, the analysis word and the lane in it. Ordered by score, then analysis word, then lane, so the order is the same on every run.
#[derive(Clone, Copy, Debug)]
pub(super) struct Pair {
    pub(super) score: f64,
    pub(super) aw: usize,
    pub(super) lane: usize,
}

impl PartialEq for Pair {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
impl Eq for Pair {}
impl PartialOrd for Pair {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Pair {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.score
            .total_cmp(&other.score)
            .then(self.aw.cmp(&other.aw))
            .then(self.lane.cmp(&other.lane))
    }
}

/// The order of a parse that is not given a ranking: fewest morphemes first.
pub(super) struct FloorOnly;

impl SettleRank for FloorOnly {
    fn score(&self, _: &str, _: &str, ids: &[u32]) -> f64 {
        ids.len() as f64
    }
    fn order(&self, _: &str, _: &str, floor: usize) -> f64 {
        floor as f64
    }
    fn order_bound(&self, floor: usize) -> f64 {
        floor as f64
    }
    fn lower_bound(&self, floor: usize) -> f64 {
        floor as f64
    }
}

impl Morpher {
    /// What a guessing parse does on first reaching an analysis word: spend its work, record the attempt, and make the lexical patterns' guesses (tried before the word's wildcard pairs). `None` when the work ran out.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reach_analysis_word(
        &self,
        aw: &Word,
        word: &str,
        opts: &ParseOptions,
        wildcards: Option<&crate::overlay::Wildcards>,
        (trace, root): (&dyn TraceSink, TraceHandle),
        (stats, recorder, budget): (
            Option<&pg_rules::stats::StatsCollector>,
            Option<&dyn Recorder>,
            &pg_rules::stratum::WordBudget,
        ),
    ) -> Option<Vec<Word>> {
        if opts.partials != 0 {
            self.prepare_partial_seed(aw, &aw.trail);
        }
        if !consume_parser_work(
            stats,
            ParserWork::CandidateExpansion,
            aw.stratum,
            Direction::Analysis,
        ) {
            record_cut(recorder, budget, aw);
            return None;
        }
        if let Some(stats) = stats {
            stats.record_guesser_attempt(aw.stratum, aw.shape.len() as u64);
        }
        // `HC_ALT_YIELD=1`: this canonical's stashed alternatives count (docs/research/alt-yield.md).
        alt_yield::record_canonical(aw.alternatives.len());
        // C#'s `.Distinct()` here is a documented no-op (fresh clones, no `Equals` override), so consuming `guess::lexical_guess`'s output directly is faithful.
        let _guesser_time = stats.map(|stats| {
            stats.time_enter(
                pg_rules::stats::ObjectKind::Guesser,
                aw.stratum,
                0,
                pg_rules::stats::ALLOMORPH_NONE,
                pg_rules::stats::Direction::Analysis,
            )
        });
        Some(if self.lexical_patterns.is_empty() {
            Vec::new()
        } else {
            guess::lexical_guess(
                self.g.as_ref(),
                &self.lexical_patterns,
                aw,
                wildcards.map_or(guess::GuessSpelling::recover_underspecified(word), |_| {
                    guess::GuessSpelling::as_typed(word)
                }),
                trace,
                root,
            )
        })
    }
}
