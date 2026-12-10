//! The edit-ball seam: the spellings within `edits` of a word that the screen answers `yes` for, in one run.

use std::time::Duration;

use pg_cascade::screen::{ball_build, BallOutcome, ScreenReason};

use super::outcome::Tokenized;
use super::{Answerer, ScreenSession};
use crate::bounds::Bounds;
use crate::candidates::{lower_nfd, units, Alphabet};

/// Most survivors one ball lists; a larger answer is undecided, not truncated.
const MAX_SURVIVORS: usize = 200_000;

/// The longest survivor, in tape tokens.
const MAX_TOKENS: usize = 512;

/// What the ball screen found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Survivors {
    Words(BallSurvivors),
    /// No candidate is excluded: the stable reason code (`docs/formats/screen.md`).
    Undecided(String),
    /// The request was cancelled or ran out of time.
    Stopped,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BallSurvivors {
    /// NFD survivors in tape-token order, the word itself and its case and diacritic variants included; never the empty string or a shape the character table cannot segment.
    pub words: Vec<String>,
    /// Alphabet units with no tape symbol; candidates using one are not in `words` and stay on the caller's own path.
    pub outside_alphabet: Vec<String>,
}

impl ScreenSession {
    /// Ball survivors; `Undecided` or `Stopped` excludes nothing, so the caller keeps screening candidate by candidate.
    pub(crate) fn survivors(
        &self,
        word: &str,
        edits: u8,
        alphabet: &Alphabet,
        bounds: &Bounds,
        timeout: Duration,
    ) -> Survivors {
        let (Answerer::Screen(screen), Some(analyzer)) = (&self.answerer, &self.analyzer) else {
            return Survivors::Undecided(
                self.refusal
                    .as_ref()
                    .map_or_else(String::new, |r| r.code.clone()),
            );
        };
        let ids = &analyzer.char_ids;
        let tokens = |unit: &str| -> Option<Vec<u32>> {
            unit.chars().map(|c| ids.get(&c).copied()).collect()
        };
        let lower = lower_nfd(word);
        let Some(word_tokens) = units(&lower)
            .into_iter()
            .map(tokens)
            .collect::<Option<Vec<_>>>()
        else {
            return Survivors::Undecided(ScreenReason::TokenOutsideAlphabet.code().to_string());
        };
        let mut letters = Vec::new();
        let mut outside_alphabet = Vec::new();
        for unit in alphabet.unit_list() {
            match tokens(unit) {
                Some(t) => letters.push(t),
                None => outside_alphabet.push(unit.clone()),
            }
        }
        let interrupt = bounds.interrupt_within(timeout);
        let mut stop = |_: u64| interrupt.why().is_some();
        let outcome = {
            let mut guard = screen
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.begin_run(bounds.mem_bytes().map(|b| b as u64));
            let Some(ball) =
                ball_build::edit_ball(&word_tokens, &letters, edits, guard.byte_budget())
            else {
                return Survivors::Undecided(ScreenReason::ByteCap.code().to_string());
            };
            guard.screen_ball(&ball, &mut stop)
        };
        let survivors = match outcome {
            BallOutcome::Stopped => return Survivors::Stopped,
            BallOutcome::Undecided(reason) => {
                return Survivors::Undecided(reason.code().to_string())
            }
            BallOutcome::Survivors(s) => s,
        };
        let Some(strings) = survivors.strings(MAX_SURVIVORS, MAX_TOKENS) else {
            return Survivors::Undecided(ScreenReason::StateCap.code().to_string());
        };
        let by_token: std::collections::HashMap<u32, char> =
            ids.iter().map(|(c, t)| (*t, *c)).collect();
        let words = strings
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.iter().map(|t| by_token[t]).collect::<String>())
            .filter(|w| matches!(self.tokenize(w), Some(Tokenized::Tokens(_))))
            .collect();
        Survivors::Words(BallSurvivors {
            words,
            outside_alphabet,
        })
    }
}
