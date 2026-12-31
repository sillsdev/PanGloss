//! A grammar checker for tests that exercise the analyzer's evidence rules without a session.

use pg_analyzer::{CheckStatus, LimitReason, WordCheck, WordChecker};
use pg_parse::{Morpher, ParseOptions};

pub struct Direct(Morpher);

impl Direct {
    pub fn new(grammar: std::sync::Arc<pg_grammar::model::Grammar>, work_cap: usize) -> Self {
        Self(Morpher::new(grammar, work_cap))
    }
}

impl WordChecker for Direct {
    fn check(&self, word: &str) -> WordCheck {
        let outcome = self.0.parse_word_opts(word, &ParseOptions::default());
        let limits: Vec<LimitReason> = [
            (outcome.capped, LimitReason::Capped),
            (outcome.capture_capped, LimitReason::CaptureCapped),
            (outcome.depth_capped, LimitReason::DepthCapped),
            (outcome.timed_out, LimitReason::TimedOut),
            (outcome.invalid_shape, LimitReason::InvalidShape),
        ]
        .into_iter()
        .filter_map(|(present, reason)| present.then_some(reason))
        .collect();
        let analyses = outcome.structured.len();
        let status = match (analyses, limits.is_empty()) {
            (0, true) => CheckStatus::NoAnalysis,
            (0, false) => CheckStatus::Incomplete,
            _ => CheckStatus::Valid,
        };
        WordCheck {
            status,
            analyses,
            limits,
        }
    }
}
